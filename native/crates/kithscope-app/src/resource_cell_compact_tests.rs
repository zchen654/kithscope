//! Actual NSH single-slot component checks; no native picking/memory claim.
use crate::resource_cell::{CellAction, CellMetadata};
use crate::test_wait::StateWait;
use nsh_base::{DataTableCell, button};
use nsh_core::{EventKind, EventPayload, MountItem, NodeId, Size, element::Root, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    Text,
    Status,
    #[default]
    Logs,
    Details,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Slot {
    kind: Kind,
    inactive: bool,
    replacement: bool,
    renamed: bool,
    selected: bool,
    missing: bool,
    mismatched: bool,
    denied: bool,
}
fn uid(slot: Slot) -> &'static str {
    if slot.replacement { "uid-b" } else { "uid-a" }
}
fn name(slot: Slot) -> &'static str {
    if slot.renamed {
        "renamed-pod"
    } else {
        "same-pod"
    }
}
fn control(label: &'static str, slot: Signal<Slot>, change: fn(&mut Slot)) -> impl IntoElement {
    button()
        .accessibility_label(label)
        .on_press(move || slot.update(change))
        .child(text(label))
}

fn slot_fixture(compact: bool) -> impl IntoElement {
    provide_context(signal(crate::appearance::Settings::default()));
    let slot = signal(Slot::default());
    let clock = signal(10_000_u64);
    let mut pod = kithscope_core::fixtures(1, 1, 10_000).remove(0);
    pod.status = String::from("Running");
    pod.ready = true;
    pod.restarts = 1;
    pod.last_restart = Some(10_000);
    let pod = stored(pod);
    let value = computed(move || {
        let slot = slot.get();
        if slot.inactive {
            return None;
        }
        let mut cell = DataTableCell::default();
        cell.key = match slot.kind {
            Kind::Text => "name",
            Kind::Status => "status",
            Kind::Logs => "logs",
            Kind::Details => "actions",
        }
        .into();
        cell.text = match slot.kind {
            Kind::Text => name(slot),
            Kind::Status => "Running",
            _ => uid(slot),
        }
        .into();
        cell.selected = slot.selected;
        Some(cell)
    });
    let metadata = computed(move || {
        let slot = slot.get();
        if slot.missing {
            return None;
        }
        Some(CellMetadata {
            uid: if slot.mismatched {
                "wrong-uid"
            } else {
                uid(slot)
            }
            .into(),
            name: name(slot).into(),
            recovered: pod.with(|pod| {
                pod.attention(clock.get()) == Some(kithscope_core::Attention::Recovered)
            }),
            logs_allowed: !slot.denied,
        })
    });
    let calls = signal(0_u32);
    let last = signal(String::from("none"));
    let on_action = move |kind, uid| {
        calls.set(calls.get() + 1);
        last.set(format!(
            "{}:{uid}",
            if kind == CellAction::Logs {
                "logs"
            } else {
                "details"
            }
        ));
    };
    let rendered = if compact {
        crate::resource_cell_compact::render(value, metadata, on_action)
    } else {
        crate::resource_cell::render(value, metadata, on_action)
    };
    view()
        .w_full()
        .h_full()
        .children(
            [
                ("Use text", Kind::Text),
                ("Use status", Kind::Status),
                ("Use logs", Kind::Logs),
                ("Use details", Kind::Details),
            ]
            .into_iter()
            .map(move |(label, kind)| {
                button()
                    .accessibility_label(label)
                    .on_press(move || slot.update(|s| s.kind = kind))
                    .child(text(label))
            }),
        )
        .child(control("Replace UID", slot, |s| s.replacement = true))
        .child(control("Rename", slot, |s| s.renamed = true))
        .child(control("Toggle selection", slot, |s| {
            s.selected = !s.selected
        }))
        .child(control("Toggle inactive", slot, |s| {
            s.inactive = !s.inactive
        }))
        .child(control("Missing metadata", slot, |s| s.missing = true))
        .child(control("Mismatched metadata", slot, |s| {
            s.missing = false;
            s.mismatched = true;
        }))
        .child(control("Restore metadata", slot, |s| {
            s.missing = false;
            s.mismatched = false;
            s.denied = false;
        }))
        .child(control("Deny logs", slot, |s| s.denied = true))
        .child(
            button()
                .accessibility_label("Expire recovery")
                .on_press(move || clock.set(10_000 + kithscope_core::RECOVERY_SECONDS + 1))
                .child(text("Expire recovery")),
        )
        .child(
            button()
                .accessibility_label("Restore recovery")
                .on_press(move || clock.set(10_000))
                .child(text("Restore recovery")),
        )
        .child(text(move || {
            format!("Calls {}: {}", calls.get(), last.get())
        }))
        .child(
            view()
                .label("Test cell slot")
                .w(px(600.))
                .h(px(32.))
                .child(rendered),
        )
}
#[component]
fn CompactSlot() -> impl IntoElement {
    slot_fixture(true)
}
#[component]
fn AllShapesSlot() -> impl IntoElement {
    slot_fixture(false)
}

#[derive(Default)]
struct Mounts {
    live: HashSet<NodeId>,
    deleted: HashSet<NodeId>,
    parent: HashMap<NodeId, NodeId>,
    labels: HashMap<NodeId, Option<String>>,
    disabled: HashMap<NodeId, bool>,
    buttons: HashSet<NodeId>,
}
impl Mounts {
    fn id(&self, label: &str) -> NodeId {
        let found: Vec<_> = self
            .labels
            .iter()
            .filter_map(|(id, value)| (value.as_deref() == Some(label)).then_some(*id))
            .collect();
        assert_eq!(found.len(), 1, "one node labelled {label}");
        found[0]
    }
    fn slot(&self) -> HashSet<NodeId> {
        let root = self.id("Test cell slot");
        self.live
            .iter()
            .copied()
            .filter(|id| {
                let mut current = *id;
                while let Some(parent) = self.parent.get(&current) {
                    if *parent == root {
                        return true;
                    }
                    current = *parent;
                }
                false
            })
            .collect()
    }
    fn disabled_action(&self, id: NodeId) {
        assert!(self.live.contains(&id));
        assert!(!self.deleted.contains(&id));
        assert_eq!(self.labels.get(&id), Some(&None));
        assert_eq!(self.disabled.get(&id), Some(&true));
    }
}
fn start<C: Component<Props = ()>>() -> (Headless, Arc<Mutex<Mounts>>) {
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(900.), px(900.)),
        ..EngineConfig::new(Root::of::<C>())
    })
    .unwrap();
    let mounts = Arc::new(Mutex::new(Mounts::default()));
    let observed = mounts.clone();
    app.observe(move |_, batch| {
        let mut mounts = observed.lock().unwrap();
        for item in &batch.items {
            match item {
                MountItem::Create { id, .. } => {
                    mounts.live.insert(*id);
                }
                MountItem::Insert { parent, child, .. } => {
                    mounts.parent.insert(*child, *parent);
                }
                MountItem::Remove { id } => {
                    mounts.parent.remove(id);
                }
                MountItem::Delete { id } => {
                    mounts.live.remove(id);
                    mounts.deleted.insert(*id);
                    mounts.parent.remove(id);
                    mounts.labels.remove(id);
                    mounts.disabled.remove(id);
                    mounts.buttons.remove(id);
                }
                MountItem::ViewProps { id, props } => {
                    mounts.labels.insert(
                        *id,
                        props.accessibility.label.as_ref().map(ToString::to_string),
                    );
                    mounts
                        .disabled
                        .insert(*id, props.accessibility.state.disabled);
                    if props.accessibility.role == AccessibilityRole::Button {
                        mounts.buttons.insert(*id);
                    } else {
                        mounts.buttons.remove(id);
                    }
                }
                MountItem::AccessibilityLabel { id, label } => {
                    mounts
                        .labels
                        .insert(*id, label.as_ref().map(ToString::to_string));
                }
                _ => {}
            }
        }
    });
    app.first_render().unwrap();
    app.wait_state("label:Logs for same-pod").unwrap();
    (app, mounts)
}
fn press_old(app: &mut Headless, id: NodeId) {
    // Component late-action regression, deliberately bypassing disabled/hidden
    // targeting. It is not a claim of native coordinate picking.
    app.engine().control().dispatch_event(
        id,
        EventKind::Press,
        EventPayload::Press(PressEvent::default()),
    );
    assert!(app.settle());
}

#[test]
fn compact_action_retains_identity_across_uid_selection_metadata_and_inactive_slot() {
    let (mut app, mounts) = start::<CompactSlot>();
    let action = mounts.lock().unwrap().id("Logs for same-pod");
    let nodes = mounts.lock().unwrap().slot();
    press_old(&mut app, action);
    app.wait_state("text:Calls 1: logs:uid-a").unwrap();
    app.press("label:Replace UID").unwrap();
    press_old(&mut app, action);
    app.wait_state("text:Calls 2: logs:uid-b").unwrap();
    app.press("label:Rename").unwrap();
    app.wait_state("label:Logs for renamed-pod").unwrap();
    app.press("label:Toggle selection").unwrap();
    assert_eq!(mounts.lock().unwrap().id("Logs for renamed-pod"), action);
    assert_eq!(mounts.lock().unwrap().slot(), nodes);
    for control in ["Missing metadata", "Mismatched metadata", "Deny logs"] {
        app.press(&format!("label:{control}")).unwrap();
        mounts.lock().unwrap().disabled_action(action);
        press_old(&mut app, action);
        assert!(app.shows("Calls 2: logs:uid-b"));
        assert_eq!(mounts.lock().unwrap().slot(), nodes);
        app.press("label:Restore metadata").unwrap();
        app.wait_state("label:Logs for renamed-pod").unwrap();
    }
    app.press("label:Toggle inactive").unwrap();
    mounts.lock().unwrap().disabled_action(action);
    // A new requested key while value=None must not change the retained shape.
    app.press("label:Use status").unwrap();
    assert_eq!(mounts.lock().unwrap().slot(), nodes);
    press_old(&mut app, action);
    assert!(app.shows("Calls 2: logs:uid-b"));
    app.press("label:Use logs").unwrap();
    app.press("label:Toggle inactive").unwrap();
    app.wait_state("label:Logs for renamed-pod").unwrap();
    assert_eq!(mounts.lock().unwrap().id("Logs for renamed-pod"), action);
    assert_eq!(mounts.lock().unwrap().slot(), nodes);
    press_old(&mut app, action);
    app.wait_state("text:Calls 3: logs:uid-b").unwrap();
}

#[test]
fn compact_status_recovery_expiry_updates_leaves_without_remounting_running_text() {
    let (mut app, mounts) = start::<CompactSlot>();
    app.press("label:Use status").unwrap();
    app.wait_state("label:Recently recovered").unwrap();
    let indicator = mounts.lock().unwrap().id("Recently recovered");
    let nodes = mounts.lock().unwrap().slot();
    for control in [
        "Expire recovery",
        "Restore recovery",
        "Toggle selection",
        "Replace UID",
    ] {
        app.press(&format!("label:{control}")).unwrap();
        assert!(app.shows("Running"));
        assert_eq!(mounts.lock().unwrap().slot(), nodes);
        if control == "Expire recovery" {
            assert!(!app.screen().matches("label:Recently recovered").unwrap());
            assert_eq!(
                mounts
                    .lock()
                    .unwrap()
                    .labels
                    .get(&indicator)
                    .and_then(|s| s.as_deref()),
                Some("")
            );
        } else {
            assert_eq!(mounts.lock().unwrap().id("Recently recovered"), indicator);
        }
    }
}

#[test]
fn compact_remaps_slot_shapes_removes_old_actions_and_mounts_less_than_all_shapes() {
    let (mut compact, mounts) = start::<CompactSlot>();
    let (mut baseline, all_mounts) = start::<AllShapesSlot>();
    let first_action = mounts.lock().unwrap().id("Logs for same-pod");
    let mut obsolete = first_action;
    for (control, expected_buttons) in [
        ("Use text", 0),
        ("Use status", 0),
        ("Use logs", 1),
        ("Use details", 1),
        ("Use text", 0),
    ] {
        compact.press(&format!("label:{control}")).unwrap();
        baseline.press(&format!("label:{control}")).unwrap();
        let compact_nodes = mounts.lock().unwrap().slot();
        let baseline_nodes = all_mounts.lock().unwrap().slot();
        eprintln!(
            "compact-cell shape={control} mounted_nodes={} all_shapes_nodes={}",
            compact_nodes.len(),
            baseline_nodes.len()
        );
        assert!(
            compact_nodes.len() < baseline_nodes.len(),
            "{control}: compact={} baseline={}",
            compact_nodes.len(),
            baseline_nodes.len()
        );
        let current_buttons = {
            let mounts = mounts.lock().unwrap();
            compact_nodes
                .intersection(&mounts.buttons)
                .copied()
                .collect::<Vec<_>>()
        };
        assert_eq!(current_buttons.len(), expected_buttons);
        assert!(mounts.lock().unwrap().deleted.contains(&obsolete));
        press_old(&mut compact, obsolete);
        assert!(compact.shows("Calls 0: none"));
        match control {
            "Use text" => {
                assert!(compact.shows("same-pod"));
                assert!(!compact.shows("Running"));
            }
            "Use status" => {
                assert!(compact.shows("Running"));
                assert!(
                    compact
                        .screen()
                        .matches("label:Recently recovered")
                        .unwrap()
                );
            }
            "Use logs" => {
                obsolete = mounts.lock().unwrap().id("Logs for same-pod");
                assert_ne!(obsolete, first_action);
            }
            "Use details" => {
                obsolete = mounts.lock().unwrap().id("Details for same-pod");
            }
            _ => unreachable!(),
        }
    }
}
