//! One supported action definition for row overflow, secondary click and keyboard.
//! Its frozen row/UID is checked again at selection, never replaced by a new row.
use crate::{appearance as theme, presentation::*, workspace::State};
use kithscope_core::PodRow;
use nsh_base::{MenuEvent, menu, menu_separator};
use nsh_core::{
    element::{overlay, set_clipboard_text},
    prelude::*,
};

#[derive(Clone, Copy)]
pub(crate) struct PageRequest(pub Signal<Option<PodRow>>);
/// Opens a related original (parent Pod UID, related target) in a work tab,
/// on the parent's captured connection.
#[derive(Clone, Copy)]
pub(crate) struct RelatedRequest(pub Signal<Option<(String, kithscope_kube::Target)>>);
#[derive(Clone)]
struct Target {
    row: PodRow,
    kind: kithscope_kube::Kind,
    live: Option<kithscope_kube::Target>,
}
#[derive(Clone, Copy)]
pub(crate) struct Controller {
    open: Signal<bool>,
    return_focus: Signal<bool>,
    point: Signal<Point<Points>>,
    target: Stored<Option<Target>>,
    serial: Signal<u64>,
}
impl Controller {
    /// The UID whose row menu is open (reactive on open/close), so the table can
    /// mark that row distinctly from selection (UI_DESIGN.md).
    pub fn menu_uid(self) -> Option<String> {
        if !self.open.get() {
            return None;
        }
        self.target.with(|t| t.as_ref().map(|t| t.row.uid.clone()))
    }
    pub fn new(c: State) -> Self {
        let result = Self {
            open: signal(false),
            return_focus: signal(false),
            point: signal(Point::default()),
            target: stored(None),
            serial: signal(0),
        };
        let scope = computed(move || c.kube_view.with(|v| (v.epoch, v.generation)));
        effect(move || {
            let _scope = (
                scope.get(),
                c.resource_kind.get(),
                c.query_text.get(),
                c.spaces.get(),
                c.status_filter.get(),
                c.settings_open.get(),
                c.connections_open.get(),
                c.overview_open.get(),
                c.generic_route.get(),
                c.edit.open.get(),
            );
            result.open.set(false);
            result.return_focus.set(false);
            result.target.replace(None);
            result.serial.update(|s| *s += 1);
        });
        let focused = signal(false);
        c.table_region_ref.on_focus_in(move || focused.set(true));
        c.table_region_ref.on_focus_out(move || focused.set(false));
        c.search_ref.on_focus_in(move || {
            result.open.set(false);
            result.return_focus.set(false);
        });
        on_key_with(
            "shift+f10",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..Default::default()
            },
            move |_| {
                if !focused.get_untracked()
                    || result.open.get_untracked()
                    || c.generic_route.get_untracked()
                    || c.overview_open.get_untracked()
                    || c.settings_open.get_untracked()
                    || c.connections_open.get_untracked()
                    || c.edit.open.get_untracked()
                {
                    return;
                }
                if let Some(index) = c.snapshot.with_untracked(|s| s.selected_index) {
                    result.show(c, index as u32, None);
                }
            },
        );
        result
    }
    pub fn show(self, c: State, row: u32, point: Option<Point<Points>>) {
        let shown = c.snapshot.get_untracked();
        let Some(pod) = (row as usize)
            .checked_sub(shown.start)
            .and_then(|i| shown.page.get(i))
            .cloned()
        else {
            return;
        };
        if !c.service.with(|s| s.select_row(row as usize, &shown)) {
            return;
        }
        let live = if c.live_mode.get_untracked() {
            let Some(target) = c.kube_view.with_untracked(|v| {
                v.targets
                    .iter()
                    .find(|t| t.uid == pod.uid && t.kind == c.resource_kind.get_untracked())
                    .cloned()
            }) else {
                return;
            };
            if c.kube_service
                .with(|s| s.edit_connection(&target))
                .is_none()
            {
                return;
            }
            Some(target)
        } else {
            None
        };
        self.target.replace(Some(Target {
            row: pod,
            kind: c.resource_kind.get_untracked(),
            live,
        }));
        self.return_focus.set(true);
        self.serial.update(|s| *s += 1);
        let serial = self.serial.get_untracked();
        if let Some(point) = point {
            self.point.set(point);
            self.open.set(true);
            return;
        }
        c.owner.run(|| {
            spawn(async move {
                let Some(bounds) = c.table_region_ref.measure().await else {
                    return;
                };
                if self.serial.get_untracked() != serial || !self.valid(c) {
                    return;
                }
                let visible = c
                    .table_ref
                    .api::<nsh_base::DataTableApi>()
                    .map_or(0, |t| t.visible_rows().start);
                let height = crate::presentation::ROW_HEIGHT;
                self.point.set(Point::new(
                    bounds.page.x + bounds.frame.size.width - px(30.),
                    bounds.page.y + px(32. + row.saturating_sub(visible) as f32 * height),
                ));
                self.open.set(true);
            })
        });
    }
    fn select_target(self, c: State) -> bool {
        if !self.valid(c) {
            return false;
        }
        let Some(target) = self.target.get() else {
            return false;
        };
        let shown = c.snapshot.get_untracked();
        let Some(index) = shown.page.iter().position(|p| p.uid == target.row.uid) else {
            return false;
        };
        c.service
            .with(|s| s.select_row(shown.start + index, &shown))
    }
    fn valid(self, c: State) -> bool {
        // Publish each frozen target even when reopening during an exit animation.
        let _ = self.serial.get();
        let Some(target) = self.target.get() else {
            return false;
        };
        let shown = c.snapshot.get();
        target.kind == c.resource_kind.get()
            && c.service.with(|s| s.current_snapshot(&shown))
            && shown.page.iter().any(|row| row.uid == target.row.uid)
            && target
                .live
                .as_ref()
                .is_none_or(|t| c.kube_service.with(|s| s.edit_connection(t)).is_some())
    }
}
fn item(
    label: &'static str,
    enabled: impl Fn() -> bool + Copy + 'static,
    choose: impl Fn() + 'static,
) -> impl IntoElement {
    crate::presentation::menu_action(label, choose).disabled(move || !enabled())
}
pub(crate) fn surface(c: State, controller: Controller) -> impl IntoElement {
    let requests = use_context::<PageRequest>().expect("resource actions belong in Workspace");
    let valid = move || controller.valid(c);
    overlay()
        .anchor_point(move || controller.point.get())
        .focusable(false)
        .child(
            menu()
                .open(move || Some(controller.open.get()))
                .popup_class(popup_motion_class)
                .popup_starting_class(crate::presentation::popup_entrance_class)
                .popup_ending_class(move || {
                    if controller.return_focus.get() {
                        crate::presentation::popup_exit_class()
                    } else {
                        Some("opacity-0 transition-none".into())
                    }
                })
                .popup_style(popup_style)
                .offset(px(3.))
                .margin(px(8.))
                // A zero-size anchor: never a focus stop or an element of its own.
                .trigger(
                    view()
                        .w(px(0.))
                        .h(px(0.))
                        .focusable(false)
                        .accessibility_elements_hidden(true),
                )
                .on_open_change(move |event: &MenuEvent| {
                    if let MenuEvent::OpenChange(open, reason) = event {
                        if !*open && *reason == nsh_base::OpenChangeReason::PressOutside {
                            controller.return_focus.set(false);
                        }
                        controller.open.set(*open);
                    }
                })
                .on_close(move || {
                    if let Some(table) = c.table_ref.api::<nsh_base::DataTableApi>() {
                        table.clear_menu_target();
                    }
                    if controller.return_focus.get_untracked()
                        && !c.edit.open.get_untracked()
                        && !c.generic_route.get_untracked()
                        && !c.overview_open.get_untracked()
                        && !c.settings_open.get_untracked()
                        && !c.connections_open.get_untracked()
                    {
                        controller.select_target(c);
                        c.focus_table();
                    }
                })
                .child(
                    nsh_core::element::scroll()
                        .max_h(px(420.))
                        .w(px(240.))
                        .child(
                            view()
                                .gap(px(2.))
                                .child(
                                    caption(move || {
                                        let _ = controller.serial.get();
                                        controller
                                            .target
                                            .get()
                                            .map_or(String::new(), |t| t.row.name)
                                    })
                                    .px(px(10.))
                                    .py(px(6.))
                                    .truncate(),
                                )
                                .child(item("Inspect resource", valid, move || {
                                    if controller.select_target(c) {
                                        c.details.set(true);
                                    }
                                }))
                                .child(item("Forward port", valid, move || {
                                    // Inspect it with its Ports under the keyboard:
                                    // they take the focus, not the list.
                                    controller.return_focus.set(false);
                                    if controller.select_target(c) {
                                        c.details.set(true);
                                        if let Some(forwards) =
                                            use_context::<crate::forwards::Controller>()
                                            && let Some(target) = controller.target.get()
                                        {
                                            forwards.request_keyboard(target.row.uid);
                                        }
                                    }
                                }))
                                .child(item("Open in tab", valid, move || {
                                    if controller.select_target(c)
                                        && let Some(target) = controller.target.get()
                                    {
                                        requests.0.set(Some(target.row));
                                    }
                                }))
                                .child(item(
                                    "Edit",
                                    move || {
                                        valid()
                                            && controller.target.with(|t| {
                                                t.as_ref().is_some_and(|t| t.live.is_some())
                                            })
                                    },
                                    move || {
                                        if valid()
                                            && let Some(target) =
                                                controller.target.get().and_then(|t| t.live)
                                        {
                                            c.edit.begin(c, target);
                                        }
                                    },
                                ))
                                .child(dynamic(move || {
                                    let _ = controller.serial.get();
                                    let live = controller.target.get()?.live?;
                                    let workflow =
                                        use_context::<crate::resource_workflow::Controller>()?;
                                    let operations =
                                        use_context::<crate::resource_operations::Controller>()?;
                                    let (_, target) = workflow.operation_legacy(&live)?;
                                    let entries =
                                        crate::resource_operations::actions(&target.resource);
                                    Some(view().child(entries.into_iter().map(move |action| {
                                        item(action.menu_label(), valid, move || {
                                            if valid()
                                                && let Some(live) =
                                                    controller.target.get().and_then(|t| t.live)
                                                && let Some((connection, target)) =
                                                    workflow.operation_legacy(&live)
                                            {
                                                operations.begin(c, connection, target, action);
                                            }
                                        })
                                    })))
                                }))
                                .child(dynamic(move || {
                                    let _ = controller.serial.get();
                                    let target = controller.target.get()?;
                                    if target.kind != kithscope_kube::Kind::Deployments
                                        || target.live.is_none()
                                    {
                                        return None;
                                    }
                                    // Every Pod the Deployment owns, in one reader.
                                    Some(
                                        view()
                                            .child(
                                                menu_separator()
                                                    .h(px(1.))
                                                    .my(px(4.))
                                                    .bg(theme::line),
                                            )
                                            .child(item("Logs", valid, move || {
                                                if controller.select_target(c)
                                                    && let Some(target) = controller.target.get()
                                                {
                                                    controller.return_focus.set(false);
                                                    c.open_workload_logs(target.row);
                                                }
                                            })),
                                    )
                                }))
                                .child(dynamic(move || {
                                    let _ = controller.serial.get();
                                    let target = controller.target.get()?;
                                    if target.kind != kithscope_kube::Kind::Pods {
                                        return None;
                                    }
                                    let command = if target.live.is_some() {
                                        item("Current logs", valid, move || {
                                            if controller.select_target(c)
                                                && let Some(target) = controller.target.get()
                                            {
                                                // Same UID/container validation as the row
                                                // Logs action. The reader names its source
                                                // and offers the other containers directly.
                                                controller.return_focus.set(false);
                                                c.open_logs(target.row);
                                            }
                                        })
                                        .into_element()
                                    } else {
                                        item("Open sample logs", valid, move || {
                                            if valid()
                                                && let Some(target) = controller.target.get()
                                            {
                                                c.open_logs(target.row);
                                            }
                                        })
                                        .into_element()
                                    };
                                    // A container that restarted: read the run before it.
                                    let previous = target
                                        .live
                                        .is_some()
                                        .then(|| target.row.previous_container.clone())
                                        .flatten()
                                        .map(|container| {
                                            item("Previous logs", valid, move || {
                                                if controller.select_target(c)
                                                    && let Some(target) = controller.target.get()
                                                {
                                                    controller.return_focus.set(false);
                                                    c.open_container_logs(
                                                        target.row,
                                                        container.clone(),
                                                        true,
                                                    );
                                                }
                                            })
                                        });
                                    Some(
                                        view()
                                            .child(
                                                menu_separator()
                                                    .h(px(1.))
                                                    .my(px(4.))
                                                    .bg(theme::line),
                                            )
                                            .child(command)
                                            .child(previous),
                                    )
                                }))
                                .child(dynamic(move || {
                                    let _ = controller.serial.get();
                                    let target = controller.target.get()?;
                                    let shells = use_context::<crate::pod_shell::Controller>()?;
                                    (target.kind == kithscope_kube::Kind::Pods
                                        && target.live.is_some())
                                    .then(|| {
                                        // Attach only where a running container keeps
                                        // stdin open.
                                        let attach = target.row.attachable.then(|| {
                                            item("Attach", valid, move || {
                                                if valid()
                                                    && let Some(target) = controller.target.get()
                                                {
                                                    controller.return_focus.set(false);
                                                    shells.attach_row(c, &target.row, None);
                                                }
                                            })
                                        });
                                        view()
                                            .child(item("Shell", valid, move || {
                                                if valid()
                                                    && let Some(target) = controller.target.get()
                                                {
                                                    controller.return_focus.set(false);
                                                    shells.open_row(c, &target.row, None);
                                                }
                                            }))
                                            .child(attach)
                                    })
                                }))
                                .child(menu_separator().h(px(1.)).my(px(4.)).bg(theme::line))
                                .child(item("Copy resource name", valid, move || {
                                    if valid()
                                        && let Some(target) = controller.target.get()
                                    {
                                        drop(set_clipboard_text(target.row.name));
                                    }
                                }))
                                .child(item("Copy namespace", valid, move || {
                                    if valid()
                                        && let Some(target) = controller.target.get()
                                    {
                                        drop(set_clipboard_text(target.row.namespace));
                                    }
                                })),
                        ),
                ),
        )
}
