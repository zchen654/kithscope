//! Native widgets for generic workflows; full rows and documents never enter QuickJS.
use crate::presentation::{TextStyle, Typeset};
use crate::{appearance as theme, presentation, resource_workflow as workflow, workspace};
use nsh_base::{
    DataTable, DataTableApi, DataTableColumn, DataTableContextMenu, DataTablePress, DataTableRange,
    DataTableRows, DataTableSelection, DataTableSort, DataTableSortDirection, Editor, EditorApi,
    EditorSearch, MenuEvent, button, data_table, diff_view, editor, menu,
};
use nsh_core::{
    element::{input, overlay, set_clipboard},
    prelude::*,
};

#[derive(Clone, Copy)]
struct Widgets {
    editor: ComponentRef<Editor>,
    table: ComponentRef<DataTable>,
    table_region: ElementRef,
    table_focus_revision: Signal<u32>,
    workspace_width: Signal<f32>,
    active: Signal<bool>,
    resource_find: ElementRef,
    document_find: ElementRef,
    draft_find: ElementRef,
}

/// Retained native resource state shared by the TSX shell and Rust widgets.
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ResourceWorkflowHostProps {
    /// Whether this resource workspace is the selected route.
    pub active: Prop<bool>,
    /// Ordered, bounded presentation intent; document text remains native.
    pub command: Prop<Option<workflow::ResourceWorkflowCommand>>,
    /// Presentation children inheriting the original resource owner.
    pub children: Prop<Children>,
}
#[expect(
    clippy::large_enum_variant,
    reason = "NSH derives the event's TypeScript interface from its payloads and has no JsValue implementation for Box<T>"
)]
#[derive(Clone, Debug, PartialEq, Event)]
pub enum ResourceWorkflowHostEvent {
    /// Bounded catalogue, facts and workflow state for presentation.
    Change(workflow::ResourceWorkflowView),
    /// Latest background totals and observation times for the sidebar.
    Counts(Vec<workflow::TypeCountView>),
    /// One completed count. An absent value removes the previous badge.
    Count {
        id: u32,
        count: Option<workflow::TypeCountView>,
    },
}

/// Owns accepted connections, retained investigations and native editor identity.
#[component]
pub fn ResourceWorkflowHost(
    props: ResourceWorkflowHostProps,
    cx: Scope<ResourceWorkflowHostEvent>,
) -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("generic workflow belongs in Workspace");
    let controller = use_context::<workflow::Controller>().expect("workspace workflow owner");
    let operations = use_context::<crate::resource_operations::Controller>();
    let widgets = Widgets {
        editor: component_ref::<Editor>(),
        table: component_ref::<DataTable>(),
        table_region: element_ref(),
        table_focus_revision: signal(0),
        workspace_width: signal(1056.),
        active: signal(false),
        resource_find: element_ref(),
        document_find: element_ref(),
        draft_find: element_ref(),
    };
    let last_command = stored(None::<u32>);
    provide_context(controller);
    provide_context(widgets);
    effect(move || {
        c.kube_view.get();
        let connection = if c.live_mode.get() {
            c.kube_service.with(|s| s.accepted_connection())
        } else {
            None
        };
        controller.accept_connection(connection);
    });
    effect(move || {
        let active = props.active.get() && !c.settings_open.get() && !c.connections_open.get();
        if widgets.active.get_untracked() != active {
            widgets.active.set(active);
            controller.visibility(active);
        }
        // Model updates can repeat the same presentation prop. Reannouncing a
        // route runs the shell's focus handoff and blurs a live native editor.
        let generic = props.active.get();
        if c.generic_route.get_untracked() != generic {
            c.generic_route.set(generic);
        }
    });
    // The Pods Overview names under Needs attention; Recent warnings leaves
    // their warnings out. The Deployments list keeps the last Pods named.
    effect(move || {
        if c.resource_kind.get() != kithscope_kube::Kind::Pods {
            return;
        }
        let pods = c
            .snapshot
            .get()
            .issues
            .iter()
            .map(|(row, _)| row.uid.to_string())
            .collect();
        untracked(|| controller.name_pods(pods));
    });
    // The inspector's usage history, read only while this route is shown.
    let history = c.history.workflow;
    history.follow(c, move || {
        widgets
            .active
            .get()
            .then(|| controller.history_request())
            .flatten()
    });
    let previous_counts = stored(None::<u64>);
    effect(move || {
        let (revision, kind) = controller.count_revision();
        let previous = previous_counts.replace(Some(revision));
        if let Some(id) = kind
            && previous == Some(revision.wrapping_sub(1))
        {
            cx.emit(ResourceWorkflowHostEvent::Count {
                id,
                count: controller.sidebar_count(id),
            });
        } else {
            // A newly mounted host, a scope reset or batched changes need the
            // current snapshot. Single completions only update their own badge.
            cx.emit(ResourceWorkflowHostEvent::Counts(
                controller.sidebar_counts(),
            ));
        }
    });
    effect(move || {
        let mut model = controller.view();
        model.inspector_width =
            crate::inspector_width(c.inspector_width.get(), widgets.workspace_width.get(), 360.);
        crate::usage_history::mark(&mut model.detail, history.shown.with(Option::is_some));
        cx.emit(ResourceWorkflowHostEvent::Change(model));
    });
    let dismissible_inspector = computed(move || {
        let current = controller.view();
        widgets.active.get()
            && current.inspector
            && current.active_page.is_none()
            && !current.editing
    });
    effect(move || {
        widgets.table_focus_revision.get();
        // Bind only while the preview is open, after the table's own focus keys.
        // A later Select/Menu overlay still owns its innermost Escape first.
        if dismissible_inspector.get() {
            on_key_with(
                "escape",
                KeyOptions {
                    when: nsh_core::keymap::When::NotEditing,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if dismissible_inspector.get_untracked() {
                        intent(controller, workflow::ResourceWorkflowAction::CloseInspector);
                        widgets.focus_table();
                    }
                },
            );
        }
    });
    effect(move || {
        if widgets.active.get() {
            for key in ["mod+k", "mod+f"] {
                on_key_with(
                    key,
                    KeyOptions {
                        when: nsh_core::keymap::When::Auto,
                        repeat: false,
                        ..Default::default()
                    },
                    move |_| {
                        let current = controller.view();
                        if key == "mod+f" && current.editing {
                            widgets.draft_find.focus();
                        } else if key == "mod+f"
                            && (current.inspector || current.active_page.is_some())
                            && matches!(current.section.as_str(), "document" | "events")
                        {
                            widgets.document_find.focus();
                        } else if key == "mod+k"
                            && !current.editing
                            && current.active_page.is_none()
                            && current.section != "data"
                        {
                            widgets.resource_find.focus();
                        }
                    },
                );
            }
        }
    });
    effect(move || {
        if let Some(mut command) = props.command.get() {
            if last_command
                .get()
                .is_some_and(|sequence| sequence >= command.sequence)
            {
                return;
            }
            last_command.replace(Some(command.sequence));
            // Native Editor input can precede its queued Change event. Safety decisions
            // always sample the mounted editor synchronously, on the original base.
            if matches!(
                command.action,
                workflow::ResourceWorkflowAction::ReviewEdit
                    | workflow::ResourceWorkflowAction::ApplyEdit
                    | workflow::ResourceWorkflowAction::SetFormat
                    | workflow::ResourceWorkflowAction::ReloadEdit
                    | workflow::ResourceWorkflowAction::CloseEdit
            ) && controller.view().editing
                && !controller.view().review
                && let Some(api) = widgets.editor.api::<EditorApi>()
            {
                controller.edit_changed(controller.edit_generation(), api.value());
            }
            if command.action == workflow::ResourceWorkflowAction::Operate {
                let label = command.value.clone().unwrap_or_default();
                if let (Some(ops), Some((connection, target))) =
                    (operations, controller.operation_current())
                    && let Some(action) = crate::resource_operations::actions(&target.resource)
                        .into_iter()
                        .find(|a| a.named(&label))
                {
                    ops.begin(c, connection, target, action);
                }
                return;
            }
            // Overview's warnings follow the Pods and Deployments scope.
            if command.action == workflow::ResourceWorkflowAction::WatchOverview
                && command.namespaces.is_none()
            {
                command.namespaces = Some(
                    c.spaces
                        .with_untracked(|s| s.iter().map(ToString::to_string).collect()),
                );
            }
            // New resource from the Pods or Deployments lists starts in the
            // namespace those lists are scoped to.
            if command.action == workflow::ResourceWorkflowAction::NewResource
                && command.namespaces.is_none()
                && command.value.as_deref() == Some("native")
            {
                command.namespaces = c
                    .spaces
                    .with_untracked(|s| (s.len() == 1).then(|| vec![s[0].to_string()]));
            }
            let restore_table = widgets.active.get()
                && command.action == workflow::ResourceWorkflowAction::CloseInspector
                && !controller.view().editing
                && controller.view().active_page.is_none();
            controller.dispatch(command);
            if restore_table {
                widgets.focus_table();
            }
        }
    });
    view().flex_1().min_w(px(0.)).child(props.children)
}

impl Widgets {
    fn focus_table(self) {
        self.table_region.focus();
        if let Some(table) = self.table.api::<DataTableApi>() {
            table.focus();
        }
        // DataTable registers its selection Escape when focus returns. Rebind
        // the app's still-open preview dismissal after that native key owner.
        nsh_core::element::after_answer(move || {
            self.table_focus_revision
                .set(self.table_focus_revision.get_untracked().wrapping_add(1));
        });
    }
}

/// Retained, resizable generic preview; its overlay never changes table geometry.
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ResourceWorkflowInspectorProps {
    /// TSX detail content keeps its section and native widgets while rows change.
    pub children: Prop<Children>,
}
/// App-owned native inspector geometry, keyboard resize and supporting motion.
#[component]
pub fn ResourceWorkflowInspector(props: ResourceWorkflowInspectorProps) -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let workspace = use_context::<workspace::State>().expect("workspace");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    let width = workspace.inspector_width;
    let drag = stored(width.get_untracked());
    let open = computed(move || {
        let v = c.view();
        widgets.active.get() && v.inspector && v.active_page.is_none() && !v.editing
    });
    let motion = crate::surface_motion::SurfaceMotion::new(
        move || open.get(),
        workspace.settings,
        presentation::motion::SURFACE_MS,
        presentation::motion::INSPECTOR_TRAVEL,
    );
    view()
        .absolute()
        .right(px(8.))
        // Below the 48pt scope header, so its tools stay reachable.
        .top(px(presentation::space::HEADER + 8.))
        .bottom(px(8.))
        .w(move || {
            px(crate::inspector_width(
                width.get(),
                widgets.workspace_width.get(),
                360.,
            ))
        })
        .style_when(move || !motion.present.get(), |s| s.invisible())
        .accessibility_elements_hidden(move || !open.get())
        .pointer_events(move || {
            if open.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .bind_opacity(&motion.opacity)
        .bind_translate_x(&motion.offset)
        .bg(theme::raised)
        .rounded(px(14.))
        .border_1()
        .border_color(theme::line)
        .overflow_hidden()
        .app_class("shadow-xl")
        .child(props.children)
        .child(crate::details_resize(
            width,
            widgets.workspace_width,
            drag,
            360.,
        ))
}

fn intent(c: workflow::Controller, action: workflow::ResourceWorkflowAction) {
    c.native_command(workflow::ResourceWorkflowCommand {
        action,
        ..Default::default()
    });
}
fn control(
    label: impl Fn() -> &'static str + Copy + 'static,
    f: impl Fn() + 'static,
) -> impl Element {
    button()
        .app_class(presentation::control_class)
        .accessibility_label(move || {
            Some(SharedString::from(if label() == "Copy" {
                "Copy full document"
            } else {
                label()
            }))
        })
        .h(px(30.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::border)
        .bg(theme::background)
        .hover(|s| s.bg(theme::hover))
        .on_press(f)
        .child(presentation::control_content(0.).child(text(label).typeset(TextStyle::Caption)))
}
/// The generic list's columns: Name, Namespace, Status, CPU/Memory, then the
/// kind's own columns (`kithscope_kube::columns`), a custom kind's printer
/// columns, or one Details summary, then Age and the row's "…". The last
/// growing column takes the remaining width, so the rows reach the table's
/// edge without a horizontal scroller.
fn columns(
    width: f32,
    namespaced: bool,
    health: bool,
    usage: bool,
    kind: Option<&'static kithscope_kube::columns::Kind>,
    printer: Option<&kithscope_kube::columns::custom::Printer>,
) -> Vec<DataTableColumn> {
    use kithscope_kube::columns::{AGE, Align, MIN_WIDTH};
    let name = if kind.is_some_and(kithscope_kube::columns::generated_names) {
        120.
    } else {
        (width * 0.23).clamp(160., 240.)
    };
    let namespace = if namespaced { 140. } else { 0. };
    let status = if health { 120. } else { 0. };
    let (cpu, memory) = if usage { (80., 104.) } else { (0., 0.) };
    // The 3pt attention lane and a little slack keep the last column from
    // triggering a horizontal scroller.
    let room = width - name - namespace - status - cpu - memory - AGE.width - 38. - 20. - 8.;
    let printed: Vec<kithscope_kube::columns::Column> = printer
        .map(|p| p.columns.iter().map(|c| c.layout()).collect())
        .unwrap_or_default();
    let own = match kind {
        Some(k) => fit(k.columns, room),
        None if !printed.is_empty() => fit(&printed, room),
        None => Vec::new(),
    };
    let mut defs: Vec<(String, String, f32, bool, Align)> = vec![
        (
            "/metadata/name".into(),
            "Name".into(),
            name,
            true,
            Align::Start,
        ),
        (
            "/metadata/namespace".into(),
            "Namespace".into(),
            namespace,
            true,
            Align::Start,
        ),
        (
            "health".into(),
            "Status".into(),
            status,
            false,
            Align::Start,
        ),
        ("cpu".into(), "CPU".into(), cpu, false, Align::End),
        ("memory".into(), "Memory".into(), memory, false, Align::End),
    ];
    if let Some(kind) = kind {
        for (column, width) in kind.columns.iter().zip(own) {
            defs.push((
                column.key.into(),
                column.title.into(),
                width,
                column.sortable,
                column.align,
            ));
        }
    } else if let Some(printer) = printer.filter(|_| !printed.is_empty()) {
        for (column, width) in printer.columns.iter().zip(own) {
            defs.push((
                column.key.clone(),
                column.title.clone(),
                width,
                true,
                column.align(),
            ));
        }
    } else {
        defs.push((
            "summary".into(),
            "Details".into(),
            room.max(180.),
            false,
            Align::Start,
        ));
    }
    defs.push((
        AGE.key.into(),
        AGE.title.into(),
        AGE.width,
        AGE.sortable,
        AGE.align,
    ));
    // The row's "…": the same actions as right-click and Shift+F10.
    defs.push(("actions".into(), String::new(), 38., false, Align::Start));
    defs.push(("scrollbar".into(), String::new(), 20., false, Align::Start));
    defs.into_iter()
        .map(|(key, title, width, sortable, align)| {
            let fixed = matches!(key.as_str(), "actions" | "scrollbar");
            let mut c = DataTableColumn::default();
            c.title = Some(title.into());
            c.width = Some(Points(width));
            c.sortable = sortable && width > 0.;
            c.resizable = Some(width > 0. && !fixed);
            c.movable = Some(false);
            c.min_width = Some(px(if width == 0. {
                0.
            } else if key == "actions" {
                38.
            } else if key == "scrollbar" {
                20.
            } else {
                MIN_WIDTH.min(width)
            }));
            if width == 0. || fixed {
                c.max_width = Some(px(width));
                if width == 0. {
                    c.cell_class = Some("p-0 hidden".into());
                    c.header_class = Some("p-0 hidden".into());
                }
            }
            if align == Align::End {
                c.align = nsh_base::DataTableAlign::End;
            }
            if key == "/metadata/name" {
                // The same 20pt name spine as the Pods and Deployments tables.
                c.cell_class = Some("px-[20px]".into());
                c.header_class = Some("px-[20px]".into());
            }
            c.key = key.into();
            c
        })
        .collect()
}
/// A column's (minimum, title, preferred) widths: [`MIN_WIDTH`]; wide enough
/// for its title and sort control; and its own width, never under its title.
fn column_widths(c: &kithscope_kube::columns::Column) -> [f32; 3] {
    use kithscope_kube::columns::MIN_WIDTH;
    // Measured in a 1440pt window: up to 7pt a character at the header's
    // size, 20pt of padding and 16pt for the sort control and its gap.
    let title = c.title.chars().count() as f32 * 7. + 20. + if c.sortable { 16. } else { 0. };
    // A narrow column (a count, a short word such as an Event's Warning)
    // keeps its width while wide text columns give way.
    let title = title.max(c.width.min(84.));
    let preferred = c.width.max(title);
    let minimum = MIN_WIDTH.min(preferred);
    [minimum, title.clamp(minimum, preferred), preferred]
}

/// Widths for a kind's columns in `room` points: preferred widths with the
/// rest given to the last growing column; otherwise shrunk towards each
/// title's width, so wide columns give way first; then the least important
/// columns shrink towards the minimum first; otherwise the least important
/// columns are hidden (width 0).
fn fit(columns: &[kithscope_kube::columns::Column], room: f32) -> Vec<f32> {
    let mut shown: Vec<bool> = vec![true; columns.len()];
    let total = |shown: &[bool], stage: usize| {
        columns
            .iter()
            .zip(shown)
            .filter(|(_, s)| **s)
            .map(|(c, _)| column_widths(c)[stage])
            .sum::<f32>()
    };
    while total(&shown, 0) > room && shown.iter().filter(|s| **s).count() > 1 {
        // The least important shown column, the later one on a tie.
        let Some(drop) = (0..columns.len())
            .filter(|&i| shown[i])
            .max_by_key(|&i| (columns[i].priority, i))
        else {
            break;
        };
        shown[drop] = false;
    }
    let [titled, preferred] = [1, 2].map(|stage| total(&shown, stage));
    let mut widths: Vec<f32> = columns
        .iter()
        .zip(&shown)
        .map(|(c, s)| {
            let [_, title, wide] = column_widths(c);
            if !*s {
                0.
            } else if room >= preferred {
                wide
            } else if room >= titled {
                // Every column gives way by its share of the room above titles.
                title + (wide - title) * ((room - titled) / (preferred - titled))
            } else {
                title
            }
        })
        .collect();
    // Below the titles, the least important columns shrink first, the later
    // one on a tie, as they hide.
    let mut short = titled - room;
    let mut order: Vec<usize> = (0..columns.len()).filter(|&i| shown[i]).collect();
    order.sort_by_key(|&i| std::cmp::Reverse((columns[i].priority, i)));
    for i in order {
        if short <= 0. {
            break;
        }
        let give = (widths[i] - column_widths(&columns[i])[0]).min(short);
        widths[i] -= give;
        short -= give;
    }
    if room > preferred {
        let grow = (0..columns.len())
            .rev()
            .find(|&i| shown[i] && columns[i].grow)
            .or_else(|| (0..columns.len()).rev().find(|&i| shown[i]));
        if let Some(i) = grow {
            widths[i] += room - preferred;
        }
    }
    widths
}

/// A per-kind cell's tone, read from the row the table shows in its slot and
/// only while that row's text there still matches the cell: a newer
/// projection never lends its tone to an older cell's text.
fn cell_tone(
    c: workflow::Controller,
    keys: Memo<Option<Vec<&'static str>>>,
    cell: Memo<Option<nsh_base::DataTableCell>>,
) -> Memo<Option<kithscope_kube::columns::CellTone>> {
    computed(move || {
        let value = cell.get()?;
        let index =
            keys.with(|keys| keys.as_ref()?.iter().position(|k| *k == value.key.as_str()))?;
        let page = c.rows();
        let row = page
            .rows
            .get((value.row as usize).checked_sub(page.offset)?)?;
        if row.cells.get(index)?.as_str() != value.text.as_str() {
            return None;
        }
        row.tones.get(index).copied().flatten()
    })
}
/// A cell's text colour: muted when missing, else its tone's.
fn cell_color(
    missing: bool,
    tone: Memo<Option<kithscope_kube::columns::CellTone>>,
) -> impl Fn() -> nsh_core::element::AdaptiveColor + 'static {
    move || match (missing, tone.get()) {
        (true, _) => theme::muted(),
        (false, Some(kithscope_kube::columns::CellTone::Warning)) => theme::warning(),
        (false, Some(kithscope_kube::columns::CellTone::Danger)) => theme::danger(),
        (false, None) => theme::text(),
    }
}
/// Generic cells read like the native list: body type, status as a dot and
/// words in the shared tone, and a per-kind cell that warns in its tone.
fn generic_cell(
    cell: Memo<Option<nsh_base::DataTableCell>>,
    tone: Memo<Option<kithscope_kube::columns::CellTone>>,
) -> AnyElement {
    view()
        .h_full()
        .w_full()
        .min_w(px(0.))
        .flex_row()
        .items_center()
        .child(dynamic(move || {
            let value = cell.get()?;
            Some(if value.key.as_str() == "actions" {
                // Presses reach the table's row-press handler (cells are
                // pointer-inert); the glyph only shows where the menu lives.
                view()
                    .w_full()
                    .flex_row()
                    .justify_center()
                    .text_color(theme::muted)
                    .child(presentation::icon("ellipsis"))
                    .into_element()
            } else if value.key.as_str() == "health" {
                if value.text.as_str() == "—" {
                    presentation::caption("—").into_element()
                } else {
                    presentation::status_text(
                        value.text.clone(),
                        presentation::status_tone(&value.text),
                    )
                    .into_element()
                }
            } else if matches!(value.key.as_str(), "cpu" | "memory")
                || kithscope_kube::columns::end_aligned(value.key.as_str())
            {
                view()
                    .w_full()
                    .min_w(px(0.))
                    .flex_row()
                    .justify_end()
                    .child(
                        text(value.text.clone())
                            .typeset(TextStyle::Body)
                            .tabular_nums()
                            .text_color(cell_color(value.text.as_str() == "—", tone))
                            // Without these a value wider than its column
                            // overflows to the left and is clipped there
                            // ("· 8.0 GiB") instead of ending in an ellipsis.
                            .min_w(px(0.))
                            .flex_shrink(1.)
                            .truncate(),
                    )
                    .into_element()
            } else {
                text(value.text.clone())
                    .typeset(TextStyle::Body)
                    .text_color(cell_color(
                        value.text.as_str() == kithscope_kube::columns::MISSING,
                        tone,
                    ))
                    .min_w(px(0.))
                    .flex_shrink(1.)
                    .truncate()
                    .into_element()
            })
        }))
        .into_element()
}

/// Native resource search with the workspace search shortcut and bounded query
/// text; borderless inside the TSX `ScopeBar`, like the Pods search.
#[component]
pub fn ResourceWorkflowSearch() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    view()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .text_color(theme::muted)
        .child(crate::input_focus::dismiss_outside(widgets.resource_find))
        .child(presentation::icon("search"))
        .child(
            input()
                .element_ref(&widgets.resource_find)
                .label("Search resources")
                .placeholder(move || {
                    c.view().selected_resource.map_or_else(
                        || "Search resources…  ⌘K".to_owned(),
                        |r| format!("Search {}…  ⌘K", r.plural),
                    )
                })
                .h(px(26.))
                .flex_1()
                .typeset(TextStyle::Caption)
                .text_color(theme::text)
                .placeholder_color(move || nsh_core::element::color(theme::muted()))
                .value(move || c.view().search)
                .on_change(move |value: &str| {
                    let v = c.view();
                    let next: String = value.chars().take(1024).collect();
                    if widgets.active.get()
                        && !v.editing
                        && v.active_page.is_none()
                        && v.search != next
                    {
                        c.native_command(workflow::ResourceWorkflowCommand {
                            action: workflow::ResourceWorkflowAction::SetSearch,
                            text: Some(next),
                            ..Default::default()
                        });
                    }
                }),
        )
}

/// Bounded virtual native resource table with UID-checked selection.
#[component]
pub fn ResourceWorkflowTable() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let workspace = use_context::<workspace::State>().expect("workspace");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    let browsing = computed(move || {
        let v = c.view();
        widgets.active.get() && v.active_page.is_none() && !v.editing
    });
    let table_ref = widgets.table_region;
    let table = widgets.table;
    let displayed = stored(std::sync::Arc::new(workflow::RowPage::default()));
    crate::node_usage::poll_list(c, workspace.generic_route);
    // Age and the relative cells advance while the list is shown, re-formatted
    // from the snapshot held; a hidden list does not tick.
    c.follow_clock(move || workspace.generic_route.get() && browsing.get());
    // So do the shown Events cards' times, in the inspector or on a page.
    c.follow_events_clock(move || workspace.generic_route.get());
    // Columns change only when metrics start or stop answering, not per sample.
    let usage_shown = computed(move || c.usage_cells(&[]).is_some());
    let kind_columns = move || {
        c.view()
            .selected_resource
            .and_then(|r| kithscope_kube::columns::for_kind(&r.group, &r.kind))
    };
    // The audited kind's column keys, by which a cell finds its tone.
    let kind_keys = computed(move || {
        kind_columns().map(|k| k.columns.iter().map(|c| c.key).collect::<Vec<_>>())
    });
    let list_columns = move || {
        let view = c.view();
        let resource = view.selected_resource;
        columns(
            widgets.workspace_width.get(),
            resource.as_ref().is_none_or(|r| r.namespaced),
            resource
                .as_ref()
                .is_none_or(|r| kithscope_kube::backend::reports_health(&r.group, &r.kind)),
            usage_shown.get(),
            resource
                .as_ref()
                .and_then(|r| kithscope_kube::columns::for_kind(&r.group, &r.kind)),
            c.rows().printer.as_deref(),
        )
    };
    // Where the row's "…" column sits among the current columns.
    let actions_column = stored(None::<usize>);
    // Which column set the table shows: one per audited kind, a custom kind's
    // printer columns (one per definition read), else Details.
    let layout = computed(move || {
        kind_columns().map_or_else(
            || {
                c.rows()
                    .printer
                    .as_ref()
                    .map_or(0, |p| std::sync::Arc::as_ptr(p) as usize)
            },
            |k| k as *const kithscope_kube::columns::Kind as usize,
        )
    });
    // Only an absolute row of this exact query/data snapshot may await publication.
    let pending_selection = signal(None::<(u32, u64, u64)>);
    let settled = stored(None::<u64>);
    let focused = signal(false);
    table_ref.on_focus_in(move || {
        focused.set(true);
        if let Some(api) = table.api::<DataTableApi>() {
            api.focus();
        }
    });
    table_ref.on_focus_out(move || {
        focused.set(false);
        if let Some(api) = table.api::<DataTableApi>() {
            api.blur();
        }
    });
    let menu_open = signal(false);
    let menu_point = signal(Point::<Points>::default());
    let menu_target = stored(None::<(u32, u64)>);
    let capture = move |row: u32| {
        // Use the projection published to the native DataTable, not a newer worker
        // result which has not yet reached its data binding.
        let page = displayed.get();
        let current = c.rows();
        if page.revision != current.revision || page.generation != current.generation {
            return None;
        }
        let target = (row as usize)
            .checked_sub(page.offset)
            .and_then(|i| page.rows.get(i));
        target.map(|r| (r.id, page.revision))
    };
    let cancel_pending_projection = move || {
        if pending_selection.get_untracked().is_some() {
            pending_selection.set(None);
            c.native_command(workflow::ResourceWorkflowCommand {
                action: workflow::ResourceWorkflowAction::RowPage,
                offset: Some(displayed.get().offset as u32),
                ..Default::default()
            });
        }
    };
    let select_absolute = move |row: u32| {
        let page = displayed.get();
        let current = c.rows();
        if !browsing.get()
            || page.revision != current.revision
            || page.generation != current.generation
            || row as usize >= page.total
        {
            return;
        }
        if let Some((id, revision)) = capture(row) {
            cancel_pending_projection();
            c.select_row(id, revision);
        } else {
            pending_selection.set(Some((row, page.generation, page.source_revision)));
            // Do not leave the preceding resource actionable under a new highlight.
            c.clear_selection();
            c.native_command(workflow::ResourceWorkflowCommand {
                action: workflow::ResourceWorkflowAction::RowPage,
                offset: Some(row),
                ..Default::default()
            });
            widgets.focus_table();
        }
    };
    effect(move || {
        let Some(expected @ (row, generation, source_revision)) = pending_selection.get() else {
            return;
        };
        let page = c.rows();
        if !browsing.get()
            || page.generation != generation
            || page.source_revision != source_revision
            || row as usize >= page.total
        {
            pending_selection.set(None);
            if let Some(api) = table.api::<DataTableApi>() {
                api.select(None);
            }
            return;
        }
        if (row as usize)
            .checked_sub(page.offset)
            .and_then(|index| page.rows.get(index))
            .is_none()
        {
            return;
        }
        let revision = page.revision;
        nsh_core::element::after_answer(move || {
            let current = c.rows();
            let published = displayed.get();
            if pending_selection.get_untracked() != Some(expected)
                || !browsing.get()
                || current.generation != generation
                || current.source_revision != source_revision
                || current.revision != revision
                || published.revision != revision
                || published.generation != generation
                || published.source_revision != source_revision
            {
                return;
            }
            if let Some(selected) = (row as usize)
                .checked_sub(published.offset)
                .and_then(|index| published.rows.get(index))
            {
                pending_selection.set(None);
                c.select_row(selected.id, revision);
            }
        });
    });
    effect(move || {
        let page = c.rows();
        if !browsing.get()
            || page.revision == 0
            || c.view().loading
            || settled.get() == Some(page.generation)
        {
            return;
        }
        let generation = page.generation;
        let offset = page.offset as u32;
        // Restore after the native row count/data props have received this answer.
        // Old visible-range events cannot overwrite a saved per-type offset.
        nsh_core::element::after_answer(move || {
            let current = c.rows();
            if current.generation != generation || !browsing.get() {
                return;
            }
            settled.replace(Some(generation));
            if current.total > 0
                && let Some(api) = table.api::<DataTableApi>()
            {
                api.scroll_to_row(offset, Some(false));
            }
        });
    });
    let valid = move || {
        menu_target.get().is_some_and(|(id, revision)| {
            let page = c.rows();
            browsing.get() && page.revision == revision && page.rows.iter().any(|r| r.id == id)
        })
    };
    let can_retain = move || {
        valid()
            && menu_target.get().is_some_and(|(id, _)| {
                c.rows()
                    .rows
                    .iter()
                    .any(|r| r.id == id && r.target.is_some())
            })
    };
    let choose = move |action| {
        if valid()
            && let Some((id, revision)) = menu_target.get()
        {
            cancel_pending_projection();
            c.select_row(id, revision);
            intent(c, action);
        }
        menu_open.set(false);
    };
    // A new page re-numbers its rows. An open row menu follows its resource by
    // UID across a watch update and closes only when that resource has left the
    // page (or browsing ends); its times advancing in place do nothing.
    let page_scope = computed(move || (c.rows().revision, browsing.get()));
    let menu_page = stored(std::sync::Arc::new(workflow::RowPage::default()));
    effect(move || {
        let (_, browsing_now) = page_scope.get();
        let page = c.rows();
        let previous = menu_page.get();
        menu_page.replace(page.clone());
        let kept = menu_target
            .get()
            .filter(|_| browsing_now && menu_open.get_untracked())
            .and_then(|(id, _)| previous.rows.iter().find(|r| r.id == id))
            .filter(|row| !row.uid.is_empty())
            .and_then(|row| page.rows.iter().find(|r| r.uid == row.uid))
            .map(|row| (row.id, page.revision));
        if kept.is_none() {
            menu_open.set(false);
        }
        menu_target.replace(kept);
    });
    effect(move || {
        // A resource's Ports holding the keyboard (⌥⌘F) take Return instead.
        if focused.get() && browsing.get() && !workspace.ports_keyboard.get() {
            on_key_with(
                "enter",
                KeyOptions {
                    when: nsh_core::keymap::When::NotEditing,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if pending_selection.get_untracked().is_some() {
                        return;
                    }
                    let page = displayed.get();
                    let current = c.rows();
                    if let Some(id) = c.view().selected_row
                        && page.revision == current.revision
                        && page.generation == current.generation
                        && page.rows.iter().any(|row| row.id == id)
                    {
                        c.select_row(id, page.revision);
                    }
                },
            );
            on_key_with(
                "shift+f10",
                KeyOptions {
                    when: nsh_core::keymap::When::NotEditing,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    let page = c.rows();
                    if let Some(id) = c.view().selected_row {
                        menu_target.replace(Some((id, page.revision)));
                        // Keyboard invocation anchors at the table, without reconstructing identity.
                        let point = menu_point;
                        let open = menu_open;
                        spawn(async move {
                            if let Some(bounds) = table_ref.measure().await
                                && valid()
                            {
                                point.set(Point::new(
                                    bounds.page.x + px(28.),
                                    bounds.page.y + px(45.),
                                ));
                                open.set(true);
                            }
                        });
                    }
                },
            );
        }
    });
    view()
        .flex_1()
        .min_h(px(0.))
        .element_ref(&table_ref)
        .focusable(true)
        .label("Generic resource table workspace")
        .on_layout(move |bounds: &Bounds<Points>| widgets.workspace_width.set(bounds.size.width.0))
        // NSH keeps a header title by column position, so a kind whose
        // columns differ gets a fresh table (its widths are its own anyway).
        .child(dynamic(move || {
            layout.get();
            Some(nsh_core::element::untracked(move || {
                data_table()
                    .component_ref(&table)
                    .flex_1()
                    .row_height(move || px(crate::presentation::ROW_HEIGHT))
                    .header_height(px(32.))
                    .classes(move || presentation::table_classes_for(c.inspector_open()))
                    .render_cell_reactive(move |cell| {
                        generic_cell(cell, cell_tone(c, kind_keys, cell))
                    })
                    .accessibility_label("Generic resources")
                    .columns(move || {
                        let defs = list_columns();
                        actions_column
                            .replace(defs.iter().position(|c| c.key.as_str() == "actions"));
                        defs
                    })
                    .column_selectable(false)
                    .data(move || {
                        let page = c.rows();
                        displayed.replace(page.clone());
                        let mut rows = DataTableRows::new(page.rows.len())
                            .texts("/metadata/name", page.rows.iter().map(|r| r.name.clone()))
                            .texts(
                                "/metadata/namespace",
                                page.rows.iter().map(|r| r.namespace.clone()),
                            )
                            .texts("health", page.rows.iter().map(|r| r.health.clone()))
                            .texts("summary", page.rows.iter().map(|r| r.summary.clone()))
                            .texts(
                                kithscope_kube::columns::AGE.key,
                                page.rows.iter().map(|r| {
                                    r.created.map_or_else(
                                        || kithscope_kube::columns::MISSING.into(),
                                        // Formatted at the page's instant, as its cells are.
                                        |t| presentation::age_at(t.max(0) as u64, page.now),
                                    )
                                }),
                            );
                        // Rows follow the column set, not every view change.
                        layout.get();
                        let cell = |i: usize| {
                            page.rows.iter().map(move |r| {
                                r.cells
                                    .get(i)
                                    .cloned()
                                    .unwrap_or_else(|| kithscope_kube::columns::MISSING.into())
                            })
                        };
                        if let Some(kind) = nsh_core::element::untracked(kind_columns) {
                            for (i, column) in kind.columns.iter().enumerate() {
                                rows = rows.texts(column.key, cell(i));
                            }
                        } else if let Some(printer) = &page.printer {
                            for (i, column) in printer.columns.iter().enumerate() {
                                rows = rows.texts(&column.key, cell(i));
                            }
                        }
                        match c.usage_cells(&page.rows) {
                            Some((cpu, memory)) => rows.texts("cpu", cpu).texts("memory", memory),
                            None => rows,
                        }
                    })
                    // The row whose menu is open keeps an
                    // inset accent outline, distinct from the selection fill.
                    .row_classes(move || {
                        let open = menu_open.get().then(|| menu_target.get()).flatten();
                        let ring: SharedString = format!(
                            "ring-2 ring-inset ring-[{}]",
                            presentation::hex(theme::primary())
                        )
                        .into();
                        c.rows()
                            .rows
                            .iter()
                            .map(|r| {
                                if open.is_some_and(|(id, _)| id == r.id) {
                                    ring.clone()
                                } else {
                                    SharedString::from("")
                                }
                            })
                            .collect::<Vec<_>>()
                    })
                    .data_start(move || c.rows().offset as u32)
                    .row_count(move || Some(c.rows().total as u32))
                    .loading(move || c.view().loading)
                    .selection(move || {
                        let page = c.rows();
                        if let Some((row, generation, source_revision)) = pending_selection.get()
                            && browsing.get()
                            && page.generation == generation
                            && page.source_revision == source_revision
                            && (row as usize) < page.total
                        {
                            let mut selection = DataTableSelection::default();
                            selection.row = Some(row);
                            return Some(selection);
                        }
                        let selected = c.view().selected_row?;
                        let i = page.rows.iter().position(|r| r.id == selected)?;
                        let mut s = DataTableSelection::default();
                        s.row = Some((page.offset + i) as u32);
                        Some(s)
                    })
                    .sort(move || {
                        let v = c.view();
                        if v.sort.is_empty() {
                            return None;
                        }
                        let mut sort = DataTableSort::default();
                        sort.key = v.sort.into();
                        sort.direction = if v.descending {
                            DataTableSortDirection::Descending
                        } else {
                            DataTableSortDirection::Ascending
                        };
                        Some(sort)
                    })
                    .on_sort_change(move |sort: &Option<DataTableSort>| {
                        if browsing.get() {
                            c.native_command(workflow::ResourceWorkflowCommand {
                                action: workflow::ResourceWorkflowAction::SetSort,
                                value: sort.as_ref().map(|s| s.key.to_string()),
                                enabled: Some(sort.as_ref().is_some_and(|s| {
                                    s.direction == DataTableSortDirection::Descending
                                })),
                                ..Default::default()
                            });
                        }
                    })
                    .on_visible_rows_change(move |range: &DataTableRange| {
                        if browsing.get() && settled.get() == Some(c.rows().generation) {
                            if let Some((row, _, _)) = pending_selection.get_untracked()
                                && (row < range.start || row >= range.end)
                            {
                                return;
                            }
                            c.native_command(workflow::ResourceWorkflowCommand {
                                action: workflow::ResourceWorkflowAction::RowPage,
                                offset: Some(range.start),
                                ..Default::default()
                            });
                        }
                    })
                    .on_row_press(move |event: &DataTablePress| {
                        if browsing.get()
                            && event.column.is_some()
                            && event.column.map(|c| c as usize) == actions_column.get()
                            && let Some(target) = capture(event.row)
                        {
                            // Anchor the actions menu under the row's "…" cell.
                            let row_height = crate::presentation::ROW_HEIGHT;
                            let first = c.view().row_offset;
                            let y =
                                32. + (event.row.saturating_sub(first) as f32 + 1.) * row_height;
                            let x = (widgets.workspace_width.get_untracked() - 24.).max(0.);
                            menu_target.replace(Some(target));
                            menu_point.set(Point::new(px(x), px(y)));
                            menu_open.set(true);
                            return;
                        }
                        if browsing.get()
                            && let Some((id, revision)) = capture(event.row)
                        {
                            cancel_pending_projection();
                            c.select_row(id, revision);
                            if event.clicks == 2 {
                                intent(c, workflow::ResourceWorkflowAction::OpenSelected);
                            } else {
                                // Row activation leaves a previously edited scope/search
                                // field and gives physical keyboard focus to this table.
                                widgets.focus_table();
                            }
                        }
                    })
                    .on_selection_change(move |selection: &Option<DataTableSelection>| {
                        if browsing.get() {
                            if let Some(row) = selection.and_then(|s| s.row) {
                                select_absolute(row);
                            } else {
                                pending_selection.set(None);
                                // A virtualized page that simply does not hold the
                                // selected row reports no selection too; only clear
                                // when the published page does hold it.
                                let page = c.rows();
                                let shifted = c
                                    .view()
                                    .selected_row
                                    .is_some_and(|id| !page.rows.iter().any(|r| r.id == id));
                                if !shifted {
                                    c.clear_selection();
                                }
                            }
                        }
                    })
                    .on_context_menu(move |event: &DataTableContextMenu| {
                        if browsing.get()
                            && let Some(row) = event.row
                            && let Some(target) = capture(row)
                        {
                            menu_target.replace(Some(target));
                            menu_point.set(Point::new(event.x, event.y));
                            menu_open.set(true);
                        }
                    })
                    .empty(
                        view()
                            .p(px(28.))
                            .gap(px(8.))
                            .child(
                                text(move || {
                                    let v = c.view();
                                    if v.connection == "Disconnected" {
                                        "No cluster connected"
                                    } else if v.state == "Failed" {
                                        "Resources unavailable"
                                    } else if !v.search.is_empty() {
                                        "No matching resources"
                                    } else {
                                        "No resources in this scope"
                                    }
                                })
                                .typeset(TextStyle::Section)
                                .text_color(theme::text),
                            )
                            .child(presentation::caption(move || c.view().message)),
                    )
                    .into_element()
            }))
        }))
        .child(
            overlay()
                .anchor_point(move || menu_point.get())
                .focusable(false)
                .child(
                    menu()
                        .open(move || Some(menu_open.get()))
                        .popup_style(presentation::popup_style)
                        .trigger(
                            view()
                                .w(px(0.))
                                .h(px(0.))
                                .focusable(false)
                                .accessibility_elements_hidden(true),
                        )
                        .on_open_change(move |event: &MenuEvent| {
                            if let MenuEvent::OpenChange(open, _) = event {
                                menu_open.set(*open);
                            }
                        })
                        .child(
                            view()
                                .w(px(240.))
                                .child(
                                    presentation::menu_action("Inspect resource", move || {
                                        choose(workflow::ResourceWorkflowAction::SelectRow)
                                    })
                                    .disabled(move || !valid()),
                                )
                                .child(
                                    presentation::menu_action("Open resource in tab", move || {
                                        choose(workflow::ResourceWorkflowAction::OpenSelected)
                                    })
                                    .disabled(move || !can_retain()),
                                )
                                .child(
                                    presentation::menu_action("View YAML", move || {
                                        if valid()
                                            && let Some((id, revision)) = menu_target.get()
                                        {
                                            c.select_row(id, revision);
                                            c.native_command(workflow::ResourceWorkflowCommand {
                                                action:
                                                    workflow::ResourceWorkflowAction::SelectSection,
                                                value: Some("document".into()),
                                                ..Default::default()
                                            });
                                        }
                                        menu_open.set(false);
                                    })
                                    .disabled(move || !can_retain()),
                                )
                                .child(dynamic(move || {
                                    let (id, revision) = menu_target.get()?;
                                    let (_, target) = c.operation_row(id, revision)?;
                                    if !target.resource.group.is_empty()
                                        || target.resource.plural != "pods"
                                    {
                                        return None;
                                    }
                                    let shells = use_context::<crate::pod_shell::Controller>()?;
                                    let workspace = use_context::<workspace::State>()?;
                                    Some(
                                        presentation::menu_action("Shell", move || {
                                            if valid()
                                                && let Some((connection, target)) =
                                                    c.operation_row(id, revision)
                                            {
                                                shells.open_dynamic(workspace, connection, target);
                                            }
                                            menu_open.set(false);
                                        })
                                        .disabled(move || !valid()),
                                    )
                                }))
                                .child(dynamic(move || {
                                    // Workload logs: every Pod the workload owns.
                                    let (id, revision) = menu_target.get()?;
                                    let (_, target) = c.operation_row(id, revision)?;
                                    if !crate::workload_logs::supported(
                                        &target.resource.api_version(),
                                        &target.resource.kind,
                                    ) {
                                        return None;
                                    }
                                    let workspace = use_context::<workspace::State>()?;
                                    Some(
                                        presentation::menu_action("Logs", move || {
                                            if valid()
                                                && let Some((connection, target)) =
                                                    c.operation_row(id, revision)
                                            {
                                                open_workload_logs(
                                                    workspace, c, connection, &target,
                                                );
                                            }
                                            menu_open.set(false);
                                        })
                                        .disabled(move || !valid()),
                                    )
                                }))
                                .child(dynamic(move || {
                                    let ops =
                                        use_context::<crate::resource_operations::Controller>()?;
                                    if !valid() {
                                        return None;
                                    }
                                    let (id, revision) = menu_target.get()?;
                                    let (_, target) = c.operation_row(id, revision)?;
                                    let entries =
                                        crate::resource_operations::actions(&target.resource);
                                    let suspended = c.operation_row_suspended(id, revision);
                                    let workspace = use_context::<workspace::State>()?;
                                    Some(view().child(entries.into_iter().map(move |action| {
                                        presentation::menu_action(
                                            action.label(suspended),
                                            move || {
                                                if valid()
                                                    && let Some((id, revision)) = menu_target.get()
                                                    && let Some((connection, target)) =
                                                        c.operation_row(id, revision)
                                                {
                                                    ops.begin(
                                                        workspace, connection, target, action,
                                                    );
                                                }
                                                menu_open.set(false);
                                            },
                                        )
                                        .disabled(move || !valid())
                                    })))
                                }))
                                .child(
                                    presentation::menu_action("Copy resource name", move || {
                                        if valid()
                                            && let Some((id, revision)) = menu_target.get()
                                            && let Some((_, target)) = c.operation_row(id, revision)
                                        {
                                            drop(set_clipboard(target.name));
                                        }
                                        menu_open.set(false);
                                    })
                                    .disabled(move || !valid()),
                                ),
                        ),
                ),
        )
}

/// The generic list's namespace scope, drawn like the Pods namespace picker
/// inside the joined TSX `ScopeBar`: a field (any permitted namespace, or up to
/// 32 comma-separated names), an Apply check while the typed scope differs, and
/// a suggestions chevron. Typing never commits scope; Enter or Apply does.
#[component]
pub fn ResourceWorkflowScope() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    let spaces = signal(Vec::<SharedString>::new());
    effect(move || {
        let scope = c
            .view()
            .namespaces
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>();
        if spaces.get_untracked() != scope {
            spaces.set(scope);
        }
    });
    crate::namespace::namespace_picker_named(
        spaces,
        move || {
            c.native_command(workflow::ResourceWorkflowCommand {
                action: workflow::ResourceWorkflowAction::SetNamespaces,
                namespaces: Some(spaces.get().iter().map(ToString::to_string).collect()),
                ..Default::default()
            })
        },
        || {},
        move || {
            let v = c.view();
            widgets.active.get() && !v.editing && v.active_page.is_none()
        },
        "Resource namespaces",
        "Resource namespace scope",
        "Resource namespace suggestions",
    )
}

/// Selectable native syntax document with bounded pages and full-document copy.
#[component]
pub fn ResourceWorkflowDocument() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    let find = signal(String::new());
    let identity = computed(move || {
        let d = c.document();
        (d.generation, d.offset, d.format)
    });
    view()
        .flex_1()
        .min_h(px(0.))
        .gap(px(5.))
        .child(
            view()
                .flex_row()
                .gap(px(6.))
                .px(px(12.))
                .child(
                    input()
                        .app_class(presentation::field_class)
                        .element_ref(&widgets.document_find)
                        .label("Find in resource document")
                        .placeholder("Find in document")
                        .h(px(28.))
                        .flex_1()
                        .value(find)
                        .on_change(move |value: &str| find.set(value.chars().take(1024).collect())),
                )
                .child(control(
                    || "Copy",
                    move || {
                        drop(set_clipboard(c.document_text()));
                    },
                )),
        )
        .child(dynamic(move || {
            let _identity = identity.get();
            editor()
                .flex_1()
                .value(move || Some(SharedString::from(c.document().text)))
                .language(move || Some(SharedString::from(c.document().format)))
                .read_only(true)
                .soft_wrap(true)
                .line_numbers(true)
                .font_size(Points(12.))
                .line_height(Points(19.))
                .search(move || Some(EditorSearch::new(find.get())))
                .accessibility_label("Generic resource document")
        }))
}

/// Selectable bounded key content, without document chrome or editor gutters.
/// The revealed payload stays in the Rust owner and native text view.
#[component]
pub fn ResourceDataValue() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    nsh_core::element::scroll()
        .flex_1()
        .min_h(px(0.))
        .label("Revealed data value")
        .child(
            view().w_full().py(px(4.)).child(
                text(move || {
                    let view = c.view();
                    if view.section == "data" && view.data_key_visible {
                        c.document().text
                    } else {
                        String::new()
                    }
                })
                .typeset(TextStyle::Code)
                .text_color(theme::text)
                .selectable(true),
            ),
        )
}

/// Copies only the deliberately revealed key, without sending its value to TSX.
#[component]
pub fn ResourceDataCopy() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    button()
        .app_class(presentation::control_class)
        .accessibility_label("Copy value")
        .h(px(26.))
        .px(px(8.))
        .text_color(theme::text)
        .on_press(move || {
            let view = c.view();
            if view.section == "data" && view.data_key_visible {
                drop(set_clipboard(c.document_text()));
            }
        })
        .child(
            presentation::control_content(5.)
                .child(presentation::icon("copy"))
                .child(text("Copy value").typeset(TextStyle::Caption)),
        )
}

/// Native editable document bound to an immutable original resource base.
#[component]
pub fn ResourceWorkflowEditor() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    let find = signal(String::new());
    let generation = computed(move || c.edit_generation());
    view()
        .flex_1()
        .min_h(px(0.))
        .gap(px(5.))
        .child(
            input()
                .app_class(presentation::field_class)
                .element_ref(&widgets.draft_find)
                .label("Find in resource draft")
                .placeholder("Find in document")
                .h(px(28.))
                .value(find)
                .on_change(move |value: &str| find.set(value.chars().take(1024).collect())),
        )
        .child(dynamic(move || {
            let generation = generation.get();
            editor()
                .component_ref(&widgets.editor)
                .flex_1()
                .value(move || Some(SharedString::from(c.edit_text())))
                .language(move || Some(SharedString::from(c.view().document_format)))
                .read_only(move || c.view().busy || c.view().review)
                .line_numbers(true)
                .font_size(Points(12.))
                .line_height(Points(19.))
                .accessibility_label("Generic resource draft")
                .search(move || Some(EditorSearch::new(find.get())))
                .on_change(move |value: &SharedString| {
                    c.edit_changed(generation, value.to_string())
                })
        }))
        .child(dynamic(move || {
            (!c.retained_text().is_empty()).then(|| {
                view()
                    .h(px(150.))
                    .gap(px(4.))
                    .child(text("Retained local draft before reload").typeset(TextStyle::Caption))
                    .child(
                        editor()
                            .flex_1()
                            .read_only(true)
                            .line_numbers(true)
                            .language(move || Some(SharedString::from(c.view().document_format)))
                            .value(move || Some(SharedString::from(c.retained_text())))
                            .accessibility_label("Retained generic local draft"),
                    )
            })
        }))
}

/// Native change review and exact submitted document.
#[component]
pub fn ResourceWorkflowDiff() -> impl IntoElement {
    let c = use_context::<workflow::Controller>().expect("workflow host");
    let widgets = use_context::<Widgets>().expect("workflow widgets");
    let exact = signal(false);
    let find = signal(String::new());
    view()
        .flex_1()
        .min_h(px(0.))
        .gap(px(6.))
        .child(
            control(
                move || {
                    if exact.get() {
                        "Show changes"
                    } else {
                        "Show exact request"
                    }
                },
                move || exact.set(!exact.get()),
            )
            .self_start(),
        )
        .child(
            input()
                .app_class(presentation::field_class)
                .element_ref(&widgets.draft_find)
                .label("Find in exact submitted document")
                .placeholder("Find in document")
                .h(px(28.))
                .value(find)
                .on_focus(move || exact.set(true))
                .on_change(move |value: &str| {
                    exact.set(true);
                    find.set(value.chars().take(1024).collect());
                }),
        )
        .child(
            view()
                .label("Generic resource change review")
                .flex_1()
                .child(dynamic(move || {
                    if exact.get() {
                        editor()
                            .flex_1()
                            .read_only(true)
                            .line_numbers(true)
                            .language("json")
                            .value(move || {
                                Some(SharedString::from(
                                    c.review_text().map_or(String::new(), |r| r.request),
                                ))
                            })
                            .search(move || Some(EditorSearch::new(find.get())))
                            .accessibility_label("Exact generic submitted document")
                            .into_element()
                    } else {
                        view()
                            .flex_1()
                            .min_h(px(0.))
                            .child(
                                view()
                                    .flex_row()
                                    .py(px(4.))
                                    .border_b_1()
                                    .border_color(theme::border)
                                    .child(
                                        text("Before")
                                            .typeset(TextStyle::Caption)
                                            .flex_1()
                                            .px(px(8.)),
                                    )
                                    .child(
                                        text("After · server dry-run")
                                            .typeset(TextStyle::Caption)
                                            .flex_1()
                                            .px(px(8.)),
                                    ),
                            )
                            .child(
                                diff_view()
                                    .flex_1()
                                    .old_value(move || {
                                        Some(SharedString::from(
                                            c.review_text().map_or(String::new(), |r| r.before),
                                        ))
                                    })
                                    .new_value(move || {
                                        Some(SharedString::from(
                                            c.review_text().map_or(String::new(), |r| r.after),
                                        ))
                                    })
                                    .language(move || {
                                        Some(SharedString::from(c.view().document_format))
                                    })
                                    .indicators(nsh_base::DiffIndicators::Classic)
                                    .line_numbers(true)
                                    .context_lines(3)
                                    .font_size(Points(12.))
                                    .line_height(Points(19.)),
                            )
                            .into_element()
                    }
                })),
        )
}

/// Workload logs for a captured generic workload: every Pod it owns, on the
/// connection that captured it, shown in its expanded tab. The row menu and
/// the detail action share it.
fn open_workload_logs(
    workspace: workspace::State,
    workflow: workflow::Controller,
    connection: kithscope_kube::Connection,
    target: &kithscope_kube::dynamic::ResourceTarget,
) {
    if !crate::workload_logs::supported(&target.resource.api_version(), &target.resource.kind) {
        return;
    }
    let Some(namespace) = target.namespace.clone() else {
        return;
    };
    let origin = kithscope_kube::sessions::SessionResource {
        stamp: target.stamp.clone(),
        api_version: target.resource.api_version(),
        kind: target.resource.kind.clone(),
        namespace,
        name: target.name.clone(),
        uid: target.uid.clone(),
    };
    if workspace.open_captured_workload_logs(connection, origin) {
        workspace.logs_expanded.set(true);
        workflow.logs_opened();
    }
}

/// Logs for the workload a generic inspector or resource page shows: the
/// same session as its row menu's Logs.
#[component]
pub fn WorkloadLogsAction() -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("workspace action");
    let workflow = use_context::<workflow::Controller>().expect("resource owner");
    dynamic(move || {
        let (_, target) = workflow.operation_current()?;
        let kind = target.resource.kind.clone();
        if !crate::workload_logs::supported(&target.resource.api_version(), &kind)
            || target.namespace.is_none()
            || target.uid.is_empty()
        {
            return None;
        }
        Some(
            view()
                .px(px(16.))
                .py(px(8.))
                .items_start()
                .flex_shrink_0()
                .child(
                    button()
                        .app_class(presentation::outlined_control_class)
                        .h(px(30.))
                        .px(px(8.))
                        .accessibility_label(format!("Logs for this {kind}"))
                        .disabled(move || {
                            !c.generic_route.get()
                                || c.settings_open.get()
                                || c.connections_open.get()
                                || workflow.view().editing
                                || workflow.operation_current().is_none()
                        })
                        .on_press(move || {
                            if c.generic_route.get_untracked()
                                && !c.settings_open.get_untracked()
                                && let Some((connection, target)) = workflow.operation_current()
                            {
                                open_workload_logs(c, workflow, connection, &target);
                            }
                        })
                        .child(
                            presentation::control_content(6.)
                                .child(presentation::icon("logs"))
                                .child(text("Logs").typeset(TextStyle::Caption)),
                        ),
                ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn layout(
        width: f32,
        kind: Option<&'static kithscope_kube::columns::Kind>,
    ) -> Vec<(String, f32)> {
        columns(width, true, false, false, kind, None)
            .into_iter()
            .map(|c| (c.key.to_string(), c.width.map_or(0., |w| w.0)))
            .collect()
    }
    fn shown(layout: &[(String, f32)]) -> Vec<&str> {
        layout
            .iter()
            .filter(|(_, w)| *w > 0.)
            .map(|(k, _)| k.as_str())
            .collect()
    }
    #[test]
    fn kinds_without_columns_keep_details_then_age_and_actions() {
        let config = layout(1100., None);
        assert_eq!(
            shown(&config),
            [
                "/metadata/name",
                "/metadata/namespace",
                "summary",
                "age",
                "actions",
                "scrollbar"
            ]
        );
    }
    #[test]
    fn kind_columns_fill_the_width_shrink_then_drop_the_least_important() {
        let service = kithscope_kube::columns::for_kind("", "Service");
        for width in [760., 900., 1140., 1600.] {
            let l = layout(width, service);
            let total: f32 = l.iter().map(|(_, w)| w).sum();
            assert!(
                total <= width - 3.,
                "{width}: {total} fits without a horizontal scroller"
            );
            assert_eq!(l.iter().filter(|(k, _)| k == "age").count(), 1);
            assert_eq!(l.last().map(|(k, _)| k.as_str()), Some("scrollbar"));
        }
        let wide = layout(1600., service);
        assert_eq!(
            shown(&wide),
            [
                "/metadata/name",
                "/metadata/namespace",
                "/spec/type",
                "cluster-ip",
                "external",
                "ports",
                "selector",
                "age",
                "actions",
                "scrollbar"
            ]
        );
        assert!(
            (wide.iter().map(|(_, w)| w).sum::<f32>() - (1600. - 8.)).abs() < 1.,
            "the growing column takes the rest"
        );
        let narrow = layout(700., service);
        let narrow = shown(&narrow);
        assert!(narrow.contains(&"/spec/type") && narrow.contains(&"ports"));
        assert!(
            !narrow.contains(&"selector"),
            "the least important column goes first: {narrow:?}"
        );
        assert!(
            fit(service.unwrap().columns, 300.)
                .iter()
                .all(|w| *w == 0. || *w >= kithscope_kube::columns::MIN_WIDTH)
        );
    }
    #[test]
    fn events_give_their_own_columns_the_room_a_generated_name_would_take() {
        // A 1280pt window leaves the Events table about 1036pt.
        let kind = kithscope_kube::columns::for_kind("", "Event");
        let l = layout(1036., kind);
        let width = |key: &str| l.iter().find(|(k, _)| k == key).unwrap().1;
        assert_eq!(width("/metadata/name"), 120.);
        // A short word such as Warning keeps its whole column; the wide text
        // columns give way.
        assert_eq!(width("/type"), 80., "{l:?}");
        assert!(width("event-message") >= 150., "{l:?}");
        assert!(width("/reason") >= 100., "{l:?}");
        // Other kinds keep the wider Name.
        let pods = layout(1036., kithscope_kube::columns::for_kind("", "Service"));
        assert!(pods.iter().find(|(k, _)| k == "/metadata/name").unwrap().1 > 200.);
    }
    #[test]
    fn count_headers_keep_their_titles_in_a_laptop_window() {
        // A 1440pt window leaves the DaemonSet table about 1196pt.
        let kind = kithscope_kube::columns::for_kind("apps", "DaemonSet");
        let l: Vec<(String, f32)> = columns(1196., true, true, true, kind, None)
            .into_iter()
            .map(|c| (c.key.to_string(), c.width.map_or(0., |w| w.0)))
            .collect();
        let width = |key: &str| l.iter().find(|(k, _)| k == key).unwrap().1;
        // "Up-to-date" and "Available" with their sort controls.
        assert!(width("up-to-date") >= 104., "{l:?}");
        assert!(width("available") >= 97., "{l:?}");
        assert!(width("ready") >= 71., "{l:?}");
        let total: f32 = l.iter().map(|(_, w)| w).sum();
        assert!(total <= 1196. - 3., "{total}");
    }
    #[test]
    fn printer_columns_replace_details_fit_and_drop_wide_columns_first() {
        let definition = serde_json::json!({"kind":"CustomResourceDefinition","spec":{"group":"sample.io","names":{"kind":"Widget"},"versions":[{"name":"v1","additionalPrinterColumns":[
            {"name":"Replicas","type":"integer","jsonPath":".spec.replicas"},
            {"name":"Message","type":"string","jsonPath":".status.message","priority":1},
            {"name":"Ready","type":"string","jsonPath":".status.conditions[?(@.type==\"Ready\")].status"}]}]}});
        let printer = kithscope_kube::columns::custom::Printer::from_definition(
            &definition,
            "sample.io",
            "Widget",
            "v1",
        )
        .unwrap();
        for width in [700., 1100., 1600.] {
            let all = columns(width, true, true, false, None, Some(&printer));
            let keys: Vec<_> = all.iter().map(|c| c.key.to_string()).collect();
            assert!(!keys.contains(&"summary".to_owned()), "no Details");
            assert_eq!(keys.iter().filter(|k| k.as_str() == "age").count(), 1);
            let total: f32 = all.iter().map(|c| c.width.map_or(0., |w| w.0)).sum();
            assert!(total <= width - 3., "{width}: {total}");
        }
        let wide = columns(1600., true, true, false, None, Some(&printer));
        let titles: Vec<_> = wide
            .iter()
            .filter(|c| c.width.is_some_and(|w| w.0 > 0.))
            .filter_map(|c| c.title.as_ref().map(|t| t.to_string()))
            .collect();
        assert!(titles.ends_with(&[
            "Replicas".into(),
            "Message".into(),
            "Ready".into(),
            "Age".into(),
            String::new(),
            String::new()
        ]));
        let replicas = wide
            .iter()
            .find(|c| c.key.as_str() == "integer:.spec.replicas")
            .unwrap();
        assert!(replicas.sortable && replicas.align == nsh_base::DataTableAlign::End);
        let narrow = columns(640., true, true, false, None, Some(&printer));
        let message = narrow
            .iter()
            .find(|c| c.key.as_str() == "string:.status.message")
            .unwrap();
        assert_eq!(
            message.width.map(|w| w.0),
            Some(0.),
            "the wide column hides first"
        );
    }
}
