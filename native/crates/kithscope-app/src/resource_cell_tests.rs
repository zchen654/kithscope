//! Retained production-cell bindings on the real NSH table/component engine.
//! Direct component presses do not establish native pointer picking or service guards.
use crate::resource_cell::{self, CellAction, CellMetadata};
use crate::test_wait::StateWait;
use nsh_base::{DataTableColumn, DataTableRows, DataTableSelection, button, data_table};
use nsh_core::{EventKind, EventPayload, MountItem, NodeId, Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

static SERIAL: Mutex<()> = Mutex::new(());
static CREATED: AtomicU64 = AtomicU64::new(0);
static CLEANED: AtomicU64 = AtomicU64::new(0);

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|error| error.into_inner())
}

fn scopes() -> (u64, u64) {
    (
        CREATED.load(Ordering::Relaxed),
        CLEANED.load(Ordering::Relaxed),
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum MetadataMode {
    #[default]
    Matching,
    Missing,
    Mismatched,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Fixture {
    replacement: bool,
    renamed: bool,
    recovered: bool,
    selected: bool,
    active: bool,
    logs_allowed: bool,
    metadata: MetadataMode,
}

fn uid(state: Fixture) -> &'static str {
    if state.replacement { "uid-b" } else { "uid-a" }
}

fn name(state: Fixture) -> &'static str {
    if state.renamed {
        "renamed-pod"
    } else {
        "same-pod"
    }
}

fn control(
    label: &'static str,
    state: Signal<Fixture>,
    change: fn(&mut Fixture),
) -> impl IntoElement {
    button()
        .accessibility_label(label)
        .on_press(move || state.update(change))
        .child(text(label))
}

fn columns() -> Vec<DataTableColumn> {
    [
        ("name", 240.),
        ("status", 180.),
        ("logs", 48.),
        ("actions", 48.),
    ]
    .into_iter()
    .map(|(key, width)| {
        let mut column = DataTableColumn::default();
        column.key = key.into();
        column.title = Some(key.into());
        column.width = Some(px(width));
        column.resizable = Some(false);
        column.movable = Some(false);
        column
    })
    .collect()
}

fn cell_table_fixture(compact: bool) -> impl IntoElement {
    // Match the app's accent context without loading/saving user preferences.
    provide_context(signal(crate::appearance::Settings::default()));
    let state = signal(Fixture {
        active: true,
        logs_allowed: true,
        ..Default::default()
    });
    let calls = signal(0_u32);
    let last = signal(String::from("none"));
    view()
        .w_full()
        .h_full()
        .child(control("Replace Pod UID", state, |s| s.replacement = true))
        .child(control("Rename Pod", state, |s| s.renamed = true))
        .child(control("Toggle selection", state, |s| {
            s.selected = !s.selected
        }))
        .child(control("Toggle recovered", state, |s| {
            s.recovered = !s.recovered
        }))
        .child(control("Remove metadata", state, |s| {
            s.metadata = MetadataMode::Missing
        }))
        .child(control("Mismatch metadata", state, |s| {
            s.metadata = MetadataMode::Mismatched
        }))
        .child(control("Restore metadata", state, |s| {
            s.metadata = MetadataMode::Matching
        }))
        .child(control("Disable logs", state, |s| s.logs_allowed = false))
        .child(control("Deactivate row", state, |s| s.active = false))
        .child(control("Activate row", state, |s| s.active = true))
        .child(text(move || {
            format!("Calls {}: {}", calls.get(), last.get())
        }))
        .child(
            data_table()
                .flex_1()
                .columns(columns())
                .data(move || {
                    let state = state.get();
                    if !state.active {
                        return DataTableRows::new(0);
                    }
                    DataTableRows::new(1)
                        .texts("name", [name(state)])
                        .texts("status", ["Running"])
                        .texts("logs", [uid(state)])
                        .texts("actions", [uid(state)])
                })
                .row_count(move || Some(u32::from(state.get().active)))
                .selection(move || {
                    let mut selection = DataTableSelection::default();
                    selection.row = state.get().selected.then_some(0);
                    Some(selection)
                })
                .render_cell_reactive(move |value| {
                    CREATED.fetch_add(1, Ordering::Relaxed);
                    cleanup(|| {
                        CLEANED.fetch_add(1, Ordering::Relaxed);
                    });
                    let metadata = computed(move || {
                        let state = state.get();
                        if state.metadata == MetadataMode::Missing {
                            return None;
                        }
                        Some(CellMetadata {
                            uid: if state.metadata == MetadataMode::Mismatched {
                                String::from("unrelated-uid")
                            } else {
                                uid(state).to_owned()
                            },
                            name: name(state).to_owned(),
                            recovered: state.recovered,
                            logs_allowed: state.logs_allowed,
                        })
                    });
                    let on_action = move |kind, uid| {
                        calls.set(calls.get() + 1);
                        last.set(format!(
                            "{}:{uid}",
                            match kind {
                                CellAction::Logs => "logs",
                                CellAction::Details => "details",
                            }
                        ));
                    };
                    if compact {
                        crate::resource_cell_compact::render(value, metadata, on_action)
                    } else {
                        resource_cell::render(value, metadata, on_action)
                    }
                }),
        )
}

#[component]
fn FullShapeCellTableFixture() -> impl IntoElement {
    cell_table_fixture(false)
}

#[component]
fn CompactCellTableFixture() -> impl IntoElement {
    cell_table_fixture(true)
}

#[derive(Default)]
struct Mounted {
    live: HashSet<NodeId>,
    deleted: HashSet<NodeId>,
    labels: HashMap<NodeId, Option<String>>,
    disabled: HashMap<NodeId, bool>,
}

impl Mounted {
    fn id(&self, label: &str) -> NodeId {
        let found: Vec<_> = self
            .labels
            .iter()
            .filter_map(|(id, value)| (value.as_deref() == Some(label)).then_some(*id))
            .collect();
        assert_eq!(found.len(), 1, "one mounted node labelled {label}");
        found[0]
    }

    fn disabled_without_label(&self, id: NodeId) {
        assert!(self.live.contains(&id));
        assert!(!self.deleted.contains(&id));
        assert_eq!(self.labels.get(&id), Some(&None));
        assert_eq!(self.disabled.get(&id), Some(&true));
    }
}

fn start(compact: bool) -> (Headless, Arc<Mutex<Mounted>>) {
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(900.), px(800.)),
        environment: nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            ..Default::default()
        },
        ..EngineConfig::new(if compact {
            crate::test_window::root::<CompactCellTableFixture>()
        } else {
            crate::test_window::root::<FullShapeCellTableFixture>()
        })
    })
    .unwrap();
    let mounted = Arc::new(Mutex::new(Mounted::default()));
    let observed = mounted.clone();
    app.observe(move |_, batch| {
        let mut observed = observed.lock().unwrap();
        for item in &batch.items {
            match item {
                MountItem::Create { id, .. } => {
                    observed.live.insert(*id);
                }
                MountItem::Delete { id } => {
                    observed.live.remove(id);
                    observed.deleted.insert(*id);
                    observed.labels.remove(id);
                    observed.disabled.remove(id);
                }
                MountItem::ViewProps { id, props } => {
                    observed.labels.insert(
                        *id,
                        props.accessibility.label.as_ref().map(ToString::to_string),
                    );
                    observed
                        .disabled
                        .insert(*id, props.accessibility.state.disabled);
                }
                MountItem::AccessibilityLabel { id, label } => {
                    observed
                        .labels
                        .insert(*id, label.as_ref().map(ToString::to_string));
                }
                _ => {}
            }
        }
    });
    app.first_render().unwrap();
    app.wait_state("label:Logs for same-pod").unwrap();
    app.wait_state("label:Details for same-pod").unwrap();
    (app, mounted)
}

fn late_press(app: &mut Headless, id: NodeId) {
    // Deliberately bypass disabled targeting to model an already delivered
    // callback. The renderer must re-read current metadata before dispatch.
    app.engine().control().dispatch_event(
        id,
        EventKind::Press,
        EventPayload::Press(PressEvent::default()),
    );
    assert!(app.settle());
}

#[test]
fn same_name_uid_replacement_and_selection_retain_button_nodes_and_current_callbacks() {
    let _serial = serial();
    for compact in [false, true] {
        eprintln!(
            "RESOURCE_CELL_TABLE case=uid_and_selection renderer={}",
            if compact { "compact" } else { "full-shape" }
        );
        assert_uid_and_selection_bindings(compact);
    }
}

fn assert_uid_and_selection_bindings(compact: bool) {
    let (mut app, mounted) = start(compact);
    let logs = mounted.lock().unwrap().id("Logs for same-pod");
    let details = mounted.lock().unwrap().id("Details for same-pod");
    let row = app.screen().press_target("text:same-pod").unwrap().unwrap();
    let baseline = scopes();
    late_press(&mut app, logs);
    app.wait_state("text:Calls 1: logs:uid-a").unwrap();
    app.press("label:Replace Pod UID").unwrap();
    assert_eq!(mounted.lock().unwrap().id("Logs for same-pod"), logs);
    assert_eq!(mounted.lock().unwrap().id("Details for same-pod"), details);
    late_press(&mut app, logs);
    app.wait_state("text:Calls 2: logs:uid-b").unwrap();
    late_press(&mut app, details);
    app.wait_state("text:Calls 3: details:uid-b").unwrap();

    // Same-name replacement keeps the correct labels; a later rename also
    // proves labels bind to current metadata rather than the first Pod.
    app.press("label:Rename Pod").unwrap();
    app.wait_state("label:Logs for renamed-pod").unwrap();
    app.wait_state("label:Details for renamed-pod").unwrap();
    assert_eq!(mounted.lock().unwrap().id("Logs for renamed-pod"), logs);
    assert_eq!(
        mounted.lock().unwrap().id("Details for renamed-pod"),
        details
    );
    for selected in [true, false] {
        app.press("label:Toggle selection").unwrap();
        assert_eq!(
            app.screen()
                .accessibility_state(&format!("view:{row}"))
                .unwrap()
                .selected,
            selected
        );
        assert_eq!(mounted.lock().unwrap().id("Logs for renamed-pod"), logs);
        assert_eq!(
            mounted.lock().unwrap().id("Details for renamed-pod"),
            details
        );
        assert_eq!(scopes(), baseline);
    }
    late_press(&mut app, logs);
    app.wait_state("text:Calls 4: logs:uid-b").unwrap();
    assert_eq!(scopes(), baseline);
}

#[test]
fn missing_mismatched_and_inactive_metadata_clear_actions_and_reject_late_presses() {
    let _serial = serial();
    for compact in [false, true] {
        eprintln!(
            "RESOURCE_CELL_TABLE case=metadata_and_inactive renderer={}",
            if compact { "compact" } else { "full-shape" }
        );
        assert_metadata_and_inactive_guards(compact);
    }
}

fn assert_metadata_and_inactive_guards(compact: bool) {
    let (mut app, mounted) = start(compact);
    let logs = mounted.lock().unwrap().id("Logs for same-pod");
    let details = mounted.lock().unwrap().id("Details for same-pod");
    let baseline = scopes();
    for control in ["Remove metadata", "Mismatch metadata", "Deactivate row"] {
        app.press(&format!("label:{control}")).unwrap();
        for id in [logs, details] {
            mounted.lock().unwrap().disabled_without_label(id);
            late_press(&mut app, id);
        }
        assert!(app.shows("Calls 0: none"));
        assert_eq!(scopes(), baseline);
        // Restore a valid source between failures so every guard transition
        // must actively remove an enabled action, including value=None with
        // otherwise valid metadata after the row is deactivated.
        app.press("label:Restore metadata").unwrap();
        app.press("label:Activate row").unwrap();
        app.wait_state("label:Logs for same-pod").unwrap();
        assert_eq!(mounted.lock().unwrap().id("Logs for same-pod"), logs);
        assert_eq!(mounted.lock().unwrap().id("Details for same-pod"), details);
    }
    app.press("label:Disable logs").unwrap();
    mounted.lock().unwrap().disabled_without_label(logs);
    late_press(&mut app, logs);
    assert!(app.shows("Calls 0: none"));
    assert_eq!(mounted.lock().unwrap().id("Details for same-pod"), details);
    late_press(&mut app, details);
    app.wait_state("text:Calls 1: details:uid-a").unwrap();
    assert_eq!(scopes(), baseline);
}

#[test]
fn recovered_metadata_updates_with_unchanged_status_and_retained_renderer_owners() {
    let _serial = serial();
    for compact in [false, true] {
        eprintln!(
            "RESOURCE_CELL_TABLE case=recovery renderer={}",
            if compact { "compact" } else { "full-shape" }
        );
        assert_recovery_bindings(compact);
    }
}

fn assert_recovery_bindings(compact: bool) {
    let (mut app, mounted) = start(compact);
    let baseline = scopes();
    assert!(app.shows("Running"));
    assert!(!app.screen().matches("label:Recently recovered").unwrap());
    app.press("label:Toggle recovered").unwrap();
    app.wait_state("label:Recently recovered").unwrap();
    let indicator = mounted.lock().unwrap().id("Recently recovered");
    for recovered in [false, true, false] {
        app.press("label:Toggle recovered").unwrap();
        assert!(app.shows("Running"));
        assert_eq!(
            app.screen().matches("label:Recently recovered").unwrap(),
            recovered
        );
        if recovered {
            assert_eq!(mounted.lock().unwrap().id("Recently recovered"), indicator);
        } else {
            let mounted = mounted.lock().unwrap();
            assert!(mounted.live.contains(&indicator));
            assert!(!mounted.deleted.contains(&indicator));
            assert_eq!(
                mounted
                    .labels
                    .get(&indicator)
                    .and_then(|value| value.as_deref()),
                Some("")
            );
        }
        assert_eq!(scopes(), baseline);
    }
}
