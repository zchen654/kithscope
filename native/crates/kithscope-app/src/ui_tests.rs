//! Runs the shipped TSX app on NSH's engine and mount model without a native window.
//! These are interaction regressions, not proof of AppKit rendering/IME/VoiceOver.
use crate::test_wait::StateWait;
use nsh_core::{Size, prelude::*};
use nsh_testing::Headless;
use std::time::Duration;

fn start() -> Headless {
    let mut app = crate::tsx::tests::start_profile(
        Size::new(px(1440.0), px(900.0)),
        nsh_core::platform::ColorScheme::Light,
    );
    app.press("label:Pods").unwrap();
    app.wait_state("text:checkout-api-000000-a7f9c")
        .expect("first virtualized row mounted");
    app
}

#[test]
fn pods_attention_and_search_flow_runs_on_real_ui() {
    let mut app = start();
    app.press("text:Needs attention")
        .expect("toggle attention filter");
    app.wait_state("text:1250")
        .expect("five attention cases in every forty fixtures");
    app.press("label:All").expect("return to full list");
    app.wait_state("text:10000").unwrap();
    app.type_text("label:Search pods", "checkout-api-000040")
        .expect("type local query");
    app.wait_state("text:1")
        .expect("query narrows to one fixture");
    app.wait_state("text:checkout-api-000040-a7f9c")
        .expect("new matching row is mounted");
    app.wait_for_gone("text:checkout-api-000000-a7f9c", Duration::from_secs(2))
        .expect("old scope row is removed");
}

#[test]
fn pods_empty_search_is_distinct_from_initial_loading() {
    let mut app = start();
    app.type_text("label:Search pods", "does-not-exist-unique")
        .unwrap();
    app.wait_state("text:0")
        .expect("empty result count published");
    app.wait_for_gone("text:checkout-api-000000-a7f9c", Duration::from_secs(2))
        .expect("stale row removed");
    assert!(app.shows("Developer fixtures"));
}

#[test]
fn actual_tsx_legacy_row_double_click_retains_resource_page() {
    // Exercise the production embedded TSX root and native DataTable gesture,
    // rather than the expand button or a direct page-controller command.
    for (destination, kind) in [("Pods", "Pod"), ("Deployments", "Deployment")] {
        let mut app = crate::tsx::tests::start();
        app.press(&format!("label:{destination}")).unwrap();
        let search = format!("label:Search {}", destination.to_ascii_lowercase());
        // Overview names the same Pods, so wait for the list itself.
        app.wait_state(&search).unwrap();
        app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
        app.type_text(&search, "checkout-api-00000").unwrap();
        app.wait_state("text:checkout-api-000002-a7f9c").unwrap();
        app.press("text:checkout-api-000000-a7f9c").unwrap();
        app.wait_state(&format!("label:{kind} details")).unwrap();
        assert!(
            !app.screen()
                .matches(&format!(
                    "label:Work tab {kind} · checkout-api-000000-a7f9c"
                ))
                .unwrap(),
            "One row click must preview without retaining a resource tab"
        );
        // The 0.5 headless driver routes every row through the shared table
        // hit layer and counts clicks by that view. Start a fresh gesture so
        // A's earlier press cannot become the first click of B's double-click.
        app.wait(Duration::from_millis(600)).unwrap();
        // Double-click B while A was the last published preview. Do not wait
        // for a B selection snapshot between presses: the retained target must
        // come from the accepted displayed row, not the previous selected row.
        app.press("text:checkout-api-000002-a7f9c").unwrap();
        app.press("text:checkout-api-000002-a7f9c").unwrap();
        app.wait_state(&format!(
            "label:Work tab {kind} · checkout-api-000002-a7f9c"
        ))
        .expect("Double-click retains the original resource in a work tab");
        assert!(
            !app.screen()
                .matches(&format!(
                    "label:Work tab {kind} · checkout-api-000000-a7f9c"
                ))
                .unwrap(),
            "A double click on B must not retain the previous preview A"
        );
        app.wait_state("label:Resource overview").unwrap();
        app.wait_for_gone(&format!("label:{kind} details"), Duration::from_secs(2))
            .expect("Retaining a resource clears its transient inspector");
        app.wait_state(&format!("text:{kind} · Developer fixtures / team-0002"))
            .unwrap();
        app.press(&format!("label:{destination}")).unwrap();
        app.wait_for_gone(&format!("label:{kind} details"), Duration::from_secs(2))
            .expect("Returning to the list does not resurrect its preview");
        assert_eq!(
            app.screen().input_text(&search).unwrap(),
            Some("checkout-api-00000"),
            "Retaining and returning preserves the list query"
        );
        app.press_key("escape")
            .expect("Return focus from the sidebar navigation button to the table");
        app.press_key("enter").unwrap();
        app.wait_state(&format!("label:{kind} details")).unwrap();
        app.wait_state(&format!(
            "label:{kind} details >> text:checkout-api-000002-a7f9c"
        ))
        .expect("The returned list preserves B as its selected original row");
        app.press_key("escape").unwrap();
        app.wait_for_gone(&format!("label:{kind} details"), Duration::from_secs(2))
            .unwrap();
        app.clear(&search).unwrap();
        app.type_text(&search, "checkout-api-000040").unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.press(&format!(
            "label:Work tab {kind} · checkout-api-000002-a7f9c"
        ))
        .unwrap();
        app.wait_state(&format!("text:{kind} · Developer fixtures / team-0002"))
            .expect("Browsing another row does not retarget the retained page");
        app.press(&format!("label:Close {kind} · checkout-api-000002-a7f9c"))
            .unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.wait_for_gone(&format!("label:{kind} details"), Duration::from_secs(2))
            .expect("Closing the retained page leaves the searched list unpreviewed");
        assert_eq!(
            app.screen().input_text(&search).unwrap(),
            Some("checkout-api-000040")
        );
    }
}

#[test]
fn inspector_bounds_keep_a_readable_minimum_without_exceeding_narrow_workspace() {
    assert_eq!(super::bounded_inspector_width(410.0, 1200.0), 410.0);
    assert_eq!(super::bounded_inspector_width(1000.0, 1200.0), 660.0);
    assert_eq!(super::bounded_inspector_width(100.0, 1200.0), 320.0);
    assert_eq!(super::bounded_inspector_width(410.0, 400.0), 220.0);
}

#[test]
fn keyboard_selection_opens_independent_resizable_details_and_logs() {
    let mut app = start();
    app.press_key("escape")
        .expect("return keyboard to resource table");
    app.press_key("down").expect("select first table row");
    app.wait_state("label:Pod details")
        .expect("selected pod inspector");
    app.wait_state("label:Resize details, 440 points").unwrap();
    app.drag(
        "label:Resize details, 440 points",
        nsh_core::Point::new(px(-100.0), px(0.0)),
        nsh_testing::DragOptions::default(),
    )
    .expect("drag inspector edge left to widen it");
    app.wait_state("label:Resize details, 540 points")
        .expect("resize publishes width");
    app.set_viewport(Size::new(px(614.0), px(900.0)))
        .expect("narrow native workspace");
    app.wait_state("label:Resize details, 217 points")
        .expect("55 percent cap wins over minimum on a narrow window");
    app.set_viewport(Size::new(px(1440.0), px(900.0))).unwrap();
    app.wait_state("label:Resize details, 540 points")
        .expect("preferred width survives window resizing");
    app.press("Open sample logs")
        .expect("open logs for selected pod");
    app.wait_state("text:Logs · payments / checkout-api-000000-a7f9c")
        .expect("session preserves selected identity");
    app.press("label:Developer fixtures").unwrap();
    app.press("label:Manage connections").unwrap();
    app.press("Live updates")
        .expect("start resource updates alongside logs");
    app.press_key("escape")
        .expect("close sample controls before resizing");
    app.wait(Duration::from_millis(250)).unwrap();
    app.drag(
        "label:Resize details, 540 points",
        nsh_core::Point::new(px(60.0), px(0.0)),
        nsh_testing::DragOptions::default(),
    )
    .expect("resize while resource and log snapshots publish");
    app.wait_state("label:Resize details, 480 points").unwrap();
    app.type_text("label:Namespaces", "pay")
        .expect("search namespace suggestions without committing scope");
    app.press_key("escape")
        .expect("close namespace popup first");
    app.wait_state("label:Pod details")
        .expect("popup Escape preserves inspector");
    app.press("Close").expect("close inspector only");
    app.wait_for_gone("label:Pod details", Duration::from_secs(2))
        .unwrap();
    app.wait_state("text:Logs · payments / checkout-api-000000-a7f9c")
        .expect("closing details preserves log dock");
}

#[test]
fn focused_resize_keys_respect_text_editing_and_bounds() {
    let mut app = start();
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press("label:Resize details with keyboard")
        .expect("focus the actual resize control");
    app.press_key("left").unwrap();
    app.wait_state("label:Resize details, 450 points").unwrap();
    app.press_key("right").unwrap();
    app.wait_state("label:Resize details, 440 points").unwrap();
    app.press_key("home").unwrap();
    app.wait_state("label:Resize details, 320 points").unwrap();
    app.press_key("end").unwrap();
    app.wait_state("label:Resize details, 658 points").unwrap();
    app.type_text("label:Namespaces", "pay").unwrap();
    app.press_key("left")
        .expect("input owns arrow keys while editing");
    app.wait_state("label:Resize details, 658 points")
        .expect("editing never resizes the inspector");
    app.press_key("escape").unwrap();
    app.wait_state("label:Pod details").unwrap();
}

#[test]
fn resource_search_shortcuts_focus_the_real_input() {
    let mut app = start();
    app.press("All").unwrap();
    app.press_key("mod+k").unwrap();
    app.press_key("x").unwrap();
    assert_eq!(
        app.screen().input_text("label:Search pods").unwrap(),
        Some("x")
    );
    app.press("All").unwrap();
    app.press_key("mod+f").unwrap();
    app.press_key("y").unwrap();
    assert_eq!(
        app.screen().input_text("label:Search pods").unwrap(),
        Some("xy")
    );
}

#[test]
fn fixture_workloads_are_explicit_and_idle_by_default() {
    assert_eq!(super::fixture_workload(""), (false, false));
    assert_eq!(super::fixture_workload("unknown"), (false, false));
    assert_eq!(super::fixture_workload("updates"), (true, false));
    assert_eq!(super::fixture_workload("logs"), (false, true));
    assert_eq!(super::fixture_workload("combined"), (true, true));
}

#[test]
fn table_keyboard_selects_beyond_the_published_page_by_identity() {
    let mut app = start();
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press_key("end")
        .expect("select beyond the 200-row projection");
    app.wait_state("text:payment-worker-009999-a7f9c")
        .expect("details resolve last globally ordered UID");
    app.press_key("home").unwrap();
    app.wait_state("text:checkout-api-000000-a7f9c")
        .expect("return to first UID rather than a stale page offset");
}

#[test]
fn repeated_header_search_and_log_navigation_restores_table_keys() {
    let mut app = start();
    for _ in 0..3 {
        app.press("All").unwrap();
        app.press_key("mod+k").unwrap();
        app.press_key("tab").unwrap();
        app.press_key("escape").unwrap();
        app.press_key("down").unwrap();
        app.wait_state("label:Pod details")
            .expect("Down still belongs to the table after returning from header controls");
        app.press_key("home").unwrap();
        app.press("Open sample logs").unwrap();
        app.wait_state("text:Logs · payments / checkout-api-000000-a7f9c")
            .unwrap();
        app.press("Close logs").unwrap();
        app.wait_for_gone(
            "text:Logs · payments / checkout-api-000000-a7f9c",
            Duration::from_secs(2),
        )
        .unwrap();
        app.press("Close").unwrap();
        app.wait_for_gone("label:Pod details", Duration::from_secs(2))
            .unwrap();
    }
}

#[test]
fn enter_reopens_selected_details_only_with_real_table_focus() {
    let mut app = start();
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details").unwrap();
    for refocus in [false, true] {
        app.press("Close").unwrap();
        app.wait_for_gone("label:Pod details", Duration::from_secs(2))
            .unwrap();
        if refocus {
            app.press_key(crate::tsx::tests::REFOCUS_TABLE).unwrap();
        }
        app.press_key("enter")
            .expect("activate existing selection without changing the row");
        app.wait_state("label:Pod details")
            .expect("same selected row reopens");
    }
    app.press("Close").unwrap();
    app.wait_for_gone("label:Pod details", Duration::from_secs(2))
        .unwrap();
    app.press_key("mod+k").unwrap();
    app.press_key("tab").unwrap();
    app.press_key("enter")
        .expect("Enter belongs to the focused header button");
    app.wait(Duration::from_millis(100)).unwrap();
    assert!(!app.screen().matches("label:Pod details").unwrap());
}

/// Opens the inspector through the row menu, as a user does.
fn inspect(app: &mut Headless, name: &str) {
    app.press(&format!("label:Actions for {name}")).unwrap();
    app.press("label:Inspect resource").unwrap();
}
fn start_demo() -> Headless {
    crate::tsx::tests::start_demo()
}

#[test]
fn demo_pods_inline_logs_keep_target_while_scope_changes() {
    let mut app = start_demo();
    app.press("label:Logs for checkout-api-7d8f5c-9fpx3")
        .expect("inline logs works without prior selection");
    app.wait_state("text:Logs · payments / checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.type_text("label:Namespaces", "team-1999").unwrap();
    app.press_key("enter").unwrap();
    // An empty namespace, not a filter: the list says so plainly.
    app.wait_state("text:No pods").unwrap();
    assert!(app.shows("Logs · payments / checkout-api-7d8f5c-9fpx3"));
    app.press("label:Close logs").unwrap();
    app.wait_for_gone(
        "text:Logs · payments / checkout-api-7d8f5c-9fpx3",
        Duration::from_secs(2),
    )
    .unwrap();
}
#[test]
fn appearance_controls_preserve_scope_and_update_selected_states() {
    let mut app = start_demo();
    app.press("label:Settings").unwrap();
    app.press("label:Appearance Dark").unwrap();
    // Dracula is a dark theme: its card appears once the gallery shows dark themes.
    app.wait_state("label:Theme Dracula").unwrap();
    app.press("label:Theme Dracula").unwrap();
    app.wait_state("text:Dracula").unwrap();
    for value in ["Light", "System"] {
        let option = format!("label:Appearance {value}");
        app.press(&option).unwrap();
        assert!(app.screen().selected(&option).unwrap());
    }
    app.press_key("escape").unwrap();
    assert!(app.shows("api-gateway-6f9c7b-x2h8n"));
    app.press("Needs attention").unwrap();
    app.wait_for_gone("text:api-gateway-6f9c7b-x2h8n", Duration::from_secs(2))
        .unwrap();
    assert!(app.shows("checkout-api-7d8f5c-9fpx3"));
}
#[test]
fn fixture_details_expose_container_events_and_yaml_without_invented_metrics() {
    let mut app = start_demo();
    inspect(&mut app, "checkout-api-7d8f5c-9fpx3");
    app.wait_state("text:Container keeps restarting").unwrap();
    app.wait_state("text:registry.example.com/checkout:1.8.2 · ports 8080")
        .unwrap();
    app.press("label:YAML").unwrap();
    app.wait_for_gone("text:Container keeps restarting", Duration::from_secs(2))
        .unwrap();
    app.press("label:Events").unwrap();
    app.wait_state("text:Events · newest first").unwrap();
    app.press("label:Overview >> nth=1").unwrap();
    app.wait_state("text:Container keeps restarting").unwrap();
}

#[test]
fn table_shortcuts_open_the_selected_fixture_tabs_and_log_target() {
    let mut app = start_demo();
    inspect(&mut app, "checkout-api-7d8f5c-9fpx3");
    app.wait_state("text:Container keeps restarting").unwrap();
    app.press_key("e").unwrap();
    app.wait_state("text:Events · newest first").unwrap();
    app.press_key("y").unwrap();
    assert!(app.screen().selected("label:YAML").unwrap());
    app.press_key("l").unwrap();
    app.wait_state("text:Logs · payments / checkout-api-7d8f5c-9fpx3")
        .unwrap();
}

#[test]
fn responsive_columns_keep_the_correct_headers_after_narrowing_and_restoring() {
    let mut app = start_demo();
    assert!(app.shows("CPU"));
    assert!(app.shows("Age"));
    app.set_viewport(Size::new(px(1060.), px(760.))).unwrap();
    app.wait_for_gone("text:CPU", Duration::from_secs(2))
        .unwrap();
    assert!(
        app.shows("Age"),
        "age values retain their Age header after CPU is collapsed"
    );
    assert!(!app.shows("CPU"));
    assert!(!app.shows("Memory"));
    app.set_viewport(Size::new(px(1440.), px(900.))).unwrap();
    app.wait_state("text:CPU").unwrap();
    app.wait_state("text:Memory").unwrap();
    assert!(app.shows("CPU"));
    assert!(app.shows("Memory"));
    assert!(app.shows("Age"));
}

#[test]
fn settings_shortcuts_and_pods_navigation_never_edit_a_hidden_list() {
    let mut app = start_demo();
    app.press_key("mod+,").unwrap();
    app.wait_state("label:Settings page").unwrap();
    app.press_key("mod+f").unwrap();
    app.wait_for_gone("label:Settings page", Duration::from_secs(2))
        .unwrap();
    app.press_key("x").unwrap();
    assert_eq!(
        app.screen().input_text("label:Search pods").unwrap(),
        Some("x")
    );
    app.press("label:Settings").unwrap();
    app.press("label:Close settings").unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_for_gone("label:Settings page", Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        app.screen().input_text("label:Search pods").unwrap(),
        Some("x")
    );
}

#[test]
fn visible_log_search_and_resource_search_shortcuts_route_to_distinct_inputs() {
    let mut app = start_demo();
    app.press("label:Logs for checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.wait_state("text:Logs · payments / checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.press_key("mod+f").unwrap();
    app.press_key("m").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("m")
    );
    assert_eq!(
        app.screen().input_text("label:Search pods").unwrap(),
        Some("")
    );
    app.press_key("mod+k").unwrap();
    app.press_key("a").unwrap();
    assert_eq!(
        app.screen().input_text("label:Search pods").unwrap(),
        Some("a")
    );
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("m")
    );
}

#[test]
fn actual_tsx_log_reader_survives_hidden_different_pod_and_releases_on_close() {
    use nsh_core::{MountItem, NodeId};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct LogMounts {
        workspaces: Vec<NodeId>,
        readers: Vec<NodeId>,
        deleted: Vec<NodeId>,
        state: Value,
    }
    let mut app = crate::tsx::tests::start();
    let mounts = Arc::new(Mutex::new(LogMounts::default()));
    let observed = mounts.clone();
    app.observe(move |_, batch| {
        let mut mounted = observed.lock().unwrap();
        for item in &batch.items {
            match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some("Log workspace") =>
                {
                    if !mounted.workspaces.contains(id) {
                        mounted.workspaces.push(*id);
                    }
                }
                MountItem::Component { id, name }
                    if name.as_ref() == crate::log_reader::TEST_PROBE =>
                {
                    mounted.readers.push(*id);
                    mounted.state = Value::Null;
                }
                MountItem::ComponentProps { id, props } if mounted.readers.last() == Some(id) => {
                    for (name, value) in props {
                        if name.as_ref() == "state" {
                            mounted.state = value.clone().unwrap_or(Value::Null);
                        }
                    }
                }
                MountItem::Delete { id }
                    if mounted.workspaces.contains(id) || mounted.readers.contains(id) =>
                {
                    mounted.deleted.push(*id);
                }
                _ => {}
            }
        }
    });
    let page = || mounts.lock().unwrap().state.clone();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
    app.press("text:checkout-api-000000-a7f9c").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press("Open sample logs").unwrap();
    app.wait_until("first original reader page", Duration::from_secs(3), |_| {
        page()["text"].as_str().is_some_and(|text| !text.is_empty())
    })
    .unwrap();
    let first = page();
    let (workspace_id, reader_id) = {
        let mounted = mounts.lock().unwrap();
        (mounted.workspaces[0], mounted.readers[0])
    };
    app.engine().control().dispatch_event(
        reader_id,
        nsh_core::EventKind::NativeEvent,
        nsh_core::EventPayload::Native {
            name: "selection".into(),
            data: json!({"generation":first["generation"],"reset":first["reset"],"value":{"start":0,"end":20}}),
        },
    );
    app.wait_until(
        "current reader selection pauses follow",
        crate::test_wait::STATE_GUARD,
        |s| s.selected("label:Pause or follow logs") == Ok(false),
    )
    .unwrap();
    app.press("label:Settings").unwrap();
    app.wait_for_gone("label:Log workspace", Duration::from_secs(2))
        .unwrap();
    app.press("label:Close settings").unwrap();
    app.press("text:checkout-api-000002-a7f9c").unwrap();
    app.wait_state("label:Pod details >> text:checkout-api-000002-a7f9c")
        .unwrap();
    // The inspector starts below the scope header, so with the
    // log dock open its last action can sit below the fold; scroll to it.
    let _ = app.scroll("label:Open sample logs", px(400.));
    app.press("Open sample logs").unwrap();
    app.wait_state("text:Logs · team-0002 / checkout-api-000002-a7f9c")
        .unwrap();
    app.wait_until(
        "different original source resets reader",
        Duration::from_secs(3),
        |_| {
            let next = page();
            next["generation"] != first["generation"]
                && next["text"].as_str().is_some_and(|text| !text.is_empty())
        },
    )
    .unwrap();
    {
        let mounted = mounts.lock().unwrap();
        assert_eq!(
            mounted.workspaces,
            [workspace_id],
            "Different Pod preserves the dock surface"
        );
        assert_eq!(
            mounted.readers,
            [reader_id],
            "Different Pod preserves the native reader"
        );
        assert!(
            mounted.deleted.is_empty(),
            "Settings/source change does not delete the reader owner"
        );
    }
    assert_ne!(page()["reset"], first["reset"]);
    assert!(app.screen().selected("label:Pause or follow logs").unwrap());
    // A delivered selection from A cannot freeze or pause the retained B reader.
    let before_stale = page();
    app.engine().control().dispatch_event(
        reader_id,
        nsh_core::EventKind::NativeEvent,
        nsh_core::EventPayload::Native {
            name: "selection".into(),
            data: json!({"generation":first["generation"],"reset":first["reset"],"value":{"start":0,"end":20}}),
        },
    );
    app.wait_until(
        "the new source continues publishing after the stale selection",
        crate::test_wait::STATE_GUARD,
        |screen| {
            let current = page();
            current["generation"] == before_stale["generation"]
                && current["text"] != before_stale["text"]
                && screen.selected("label:Pause or follow logs") == Ok(true)
        },
    )
    .unwrap();
    app.press("label:Close logs").unwrap();
    app.wait_for_gone("label:Log workspace", Duration::from_secs(2))
        .unwrap();
    let mounted = mounts.lock().unwrap();
    assert!(mounted.deleted.contains(&workspace_id));
    assert!(mounted.deleted.contains(&reader_id));
}

#[test]
fn readonly_log_reader_keeps_selected_page_until_explicit_follow_or_search() {
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    let mut app = start_demo();
    let reader = Arc::new(Mutex::new((None::<nsh_core::NodeId>, Value::Null)));
    let observed = reader.clone();
    // Track lifecycle independently of latest props: identical replacement text
    // must not hide destruction/recreation of the persistent native component.
    let lifecycle = Arc::new(Mutex::new((
        Vec::<nsh_core::NodeId>::new(),
        Vec::<nsh_core::NodeId>::new(),
    )));
    let observed_lifecycle = lifecycle.clone();
    app.observe(move |_, batch| {
        let mut state = observed.lock().unwrap();
        let mut lifecycle = observed_lifecycle.lock().unwrap();
        for item in &batch.items {
            match item {
                nsh_core::MountItem::Component { id, name }
                    if name.as_ref() == crate::log_reader::TEST_PROBE =>
                {
                    state.0 = Some(*id);
                    lifecycle.0.push(*id);
                }
                nsh_core::MountItem::Delete { id } if lifecycle.0.contains(id) => {
                    lifecycle.1.push(*id);
                }
                nsh_core::MountItem::ComponentProps { id, props } if Some(*id) == state.0 => {
                    for (name, value) in props {
                        if name.as_ref() == "state" {
                            state.1 = value.clone().unwrap_or(Value::Null);
                        }
                    }
                }
                _ => {}
            }
        }
    });
    let page = || reader.lock().unwrap().1.clone();
    app.press("label:Logs for checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.wait_until(
        "native reader receives a bounded nonempty page",
        Duration::from_secs(3),
        |_| page()["text"].as_str().is_some_and(|t| !t.is_empty()),
    )
    .unwrap();
    app.wait_state("label:Retained log text").unwrap();
    let reader_id = reader
        .lock()
        .unwrap()
        .0
        .expect("mounted reader observation probe");
    assert!(page()["text"].as_str().unwrap().len() <= 32 * 1024);
    let emit = |app: &mut Headless, name: &str, identity: &Value, value: Value| {
        // Exercise the production native event handler and actual mount props.
        // Native selection and scroll restoration are exercised in the Mac comparison.
        app.engine().control().dispatch_event(
            reader_id,
            nsh_core::EventKind::NativeEvent,
            nsh_core::EventPayload::Native {
                name: name.into(),
                data: json!({
                    "generation":identity["generation"],"reset":identity["reset"],"value":value
                }),
            },
        );
    };
    let initial = page();
    // A caret is not a selection and must not pause streaming.
    emit(&mut app, "selection", &initial, json!({"start":0,"end":0}));
    app.press("label:Wrap logs").unwrap();
    assert!(app.screen().selected("label:Pause or follow logs").unwrap());
    emit(&mut app, "selection", &page(), json!({"start":0,"end":20}));
    app.wait_state("text:Resume live").unwrap();
    assert!(!app.screen().selected("label:Pause or follow logs").unwrap());
    let selected_page = page()["text"].as_str().unwrap().to_owned();
    let metadata = |screen: &nsh_testing::Screen| {
        screen
            .texts()
            .into_iter()
            .find(|text| text.contains("fixture tail"))
            .map(str::to_owned)
    };
    let before = metadata(app.screen()).unwrap();
    app.wait_until(
        "ingestion continues while selected",
        Duration::from_secs(3),
        |screen| metadata(screen).is_some_and(|current| current != before),
    )
    .unwrap();
    assert_eq!(page()["text"], selected_page);
    let selected_identity = page();
    for expanded in [true, false] {
        app.press("role:button[Expand or collapse logs]").unwrap();
        app.wait_until("log expansion state", crate::test_wait::STATE_GUARD, |s| {
            s.selected("role:button[Expand or collapse logs]") == Ok(expanded)
        })
        .unwrap();
        assert_eq!(reader.lock().unwrap().0, Some(reader_id));
        assert_eq!(
            page(),
            selected_identity,
            "presentation changes retain the atomic reader state"
        );
    }
    // Application preferences may update leaf styles, but must not recreate
    // the reader or reset a selected page behind the Settings route.
    app.press("label:Settings").unwrap();
    app.wait_state("label:Settings page").unwrap();
    let reduce_motion = app
        .screen()
        .accessibility_state("label:Reduce motion")
        .unwrap()
        .checked;
    app.press("label:Reduce motion").unwrap();
    assert_eq!(
        app.screen()
            .accessibility_state("label:Reduce motion")
            .unwrap()
            .checked,
        Some(if reduce_motion == Some(nsh_core::Checked::True) {
            nsh_core::Checked::False
        } else {
            nsh_core::Checked::True
        }),
        "the actual Settings control changed the preference"
    );
    app.press("label:Close settings").unwrap();
    app.wait_for_gone("label:Settings page", Duration::from_secs(2))
        .unwrap();
    app.wait_state("text:Logs · payments / checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.wait_until(
        "selected reader has compact status feedback",
        Duration::from_secs(2),
        |s| s.texts().iter().any(|t| t.contains("selection frozen")),
    )
    .unwrap();
    assert_eq!(reader.lock().unwrap().0, Some(reader_id));
    assert_eq!(
        page(),
        selected_identity,
        "Settings round trip retains selected text, source generation, reset and follow context"
    );
    assert!(!app.screen().selected("label:Pause or follow logs").unwrap());
    app.press("label:Settings").unwrap();
    app.press("label:Appearance Dark").unwrap();
    // Dracula is a dark theme: its card appears once the gallery shows dark themes.
    app.wait_state("label:Theme Dracula").unwrap();
    app.press("label:Theme Dracula").unwrap();
    app.press("label:Close settings").unwrap();
    app.wait_until(
        "selected reader has compact status feedback",
        Duration::from_secs(2),
        |s| s.texts().iter().any(|t| t.contains("selection frozen")),
    )
    .unwrap();
    assert_eq!(reader.lock().unwrap().0, Some(reader_id));
    let recolored = page();
    for field in ["generation", "reset", "text", "follow", "wrap"] {
        assert_eq!(
            recolored[field], selected_identity[field],
            "changing the palette preserves reader ownership and selection state"
        );
    }
    {
        let lifecycle = lifecycle.lock().unwrap();
        assert_eq!(
            lifecycle.0.as_slice(),
            &[reader_id],
            "preference changes must not mount a replacement native reader"
        );
        assert!(
            lifecycle.1.is_empty(),
            "preference changes must not delete the retained native reader"
        );
    }
    app.press("label:Pause or follow logs").unwrap();
    app.wait_until("Follow releases freeze", Duration::from_secs(3), |_| {
        page()["text"].as_str().is_some_and(|t| t != selected_page)
    })
    .unwrap();
    assert!(app.screen().selected("label:Pause or follow logs").unwrap());
    assert_ne!(page()["reset"], selected_identity["reset"]);
    // Delayed callbacks from the selected page and an obsolete source cannot
    // pause the current reader or refreeze it after explicit Follow.
    emit(
        &mut app,
        "selection",
        &selected_identity,
        json!({"start":0,"end":20}),
    );
    let mut obsolete = page();
    obsolete["generation"] = json!(u64::MAX);
    emit(
        &mut app,
        "selection",
        &obsolete,
        json!({"start":0,"end":20}),
    );
    app.press("label:Wrap logs").unwrap();
    assert!(app.screen().selected("label:Pause or follow logs").unwrap());
    let before_pause = page();
    app.press("label:Pause or follow logs").unwrap();
    assert_eq!(
        page()["reset"],
        before_pause["reset"],
        "Pause preserves the native anchor"
    );
    app.press("label:Pause or follow logs").unwrap();
    emit(&mut app, "selection", &page(), json!({"start":0,"end":20}));
    app.wait_state("text:Resume live").unwrap();
    app.type_text("label:Find in logs", "kithscope-no-log-match-unique")
        .unwrap();
    app.wait_until(
        "search releases freeze and returns an empty result",
        Duration::from_secs(3),
        |_| page()["text"].as_str() == Some(""),
    )
    .unwrap();
    assert!(!app.screen().selected("label:Pause or follow logs").unwrap());
    app.clear("label:Find in logs").unwrap();
    app.press("label:Pause or follow logs").unwrap();
    app.wait_until("fixture page restored", Duration::from_secs(3), |_| {
        page()["text"].as_str().is_some_and(|t| !t.is_empty())
    })
    .unwrap();
    emit(&mut app, "selection", &page(), json!({"start":0,"end":20}));
    app.wait_state("text:Resume live").unwrap();
    let hidden_identity = page();
    // Moving the reader to its work tab and back to the dock keeps it.
    app.press("label:/^Work tab Logs/").unwrap();
    app.wait_state("label:Close logs").unwrap();
    app.press("label:Work tab Pods").unwrap();
    app.wait_state("label:Logs for checkout-api-7d8f5c-9fpx3")
        .unwrap();
    assert_eq!(
        page(),
        hidden_identity,
        "dock/tab moves preserve the selected page and source"
    );
    app.press("label:Logs for checkout-api-7d8f5c-9fpx3")
        .unwrap();
    emit(
        &mut app,
        "selection",
        &hidden_identity,
        json!({"start":0,"end":20}),
    );
    app.wait_until(
        "explicit same-Pod reopen gets a fresh log generation",
        Duration::from_secs(3),
        |_| page()["generation"] != hidden_identity["generation"],
    )
    .unwrap();
    assert!(app.screen().selected("label:Pause or follow logs").unwrap());
    assert_eq!(page()["follow"], true);
    app.press("role:button[Expand or collapse logs]").unwrap();
    app.wait_until("logs expanded", crate::test_wait::STATE_GUARD, |s| {
        s.selected("role:button[Expand or collapse logs]") == Ok(true)
    })
    .unwrap();
    emit(&mut app, "focus", &page(), json!(true));
    // A press no longer takes the focus from the search field (NSH 0.7), and
    // only macOS releases a field it hides: Tab leaves it first, as hiding
    // the reader under Connections does in the app.
    app.press_key("tab").unwrap();
    app.press("label:Developer fixtures").unwrap();
    app.press("label:Manage connections").unwrap();
    app.wait_state("text:Kubeconfig files").unwrap();
    // A queued Escape from the occluded native reader must not change its
    // presentation or focus the table behind the Connections page.
    emit(&mut app, "escape", &page(), Value::Null);
    app.press_key("escape").unwrap();
    app.wait_for_gone("text:Kubeconfig files", Duration::from_secs(2))
        .unwrap();
    app.wait_until("logs expanded", crate::test_wait::STATE_GUARD, |s| {
        s.selected("role:button[Expand or collapse logs]") == Ok(true)
    })
    .unwrap();
    assert_ne!(page()["generation"], hidden_identity["generation"]);
    app.press("label:Close logs").unwrap();
}

#[test]
fn log_dock_resize_drag_and_keyboard_preserve_session_and_hide_in_expanded_view() {
    let mut app = start_demo();
    app.press("label:Logs for checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.wait_state("label:Resize log dock, 250 points").unwrap();
    app.drag(
        "label:Resize log dock, 250 points",
        nsh_core::Point::new(px(0.), px(-100.)),
        nsh_testing::DragOptions::default(),
    )
    .unwrap();
    app.wait_state("label:Resize log dock, 350 points").unwrap();
    app.press("label:Resize log dock with keyboard").unwrap();
    app.press_key("up").unwrap();
    app.wait_state("label:Resize log dock, 360 points").unwrap();
    app.press("role:button[Expand or collapse logs]").unwrap();
    app.wait_until("logs expanded", crate::test_wait::STATE_GUARD, |s| {
        s.selected("role:button[Expand or collapse logs]") == Ok(true)
    })
    .unwrap();
    app.wait_for_gone("label:Resize log dock, 360 points", Duration::from_secs(2))
        .unwrap();
    assert!(app.shows("Logs · payments / checkout-api-7d8f5c-9fpx3"));
    app.press("role:button[Expand or collapse logs]").unwrap();
    app.wait_state("label:Resize log dock, 360 points").unwrap();
    assert!(app.shows("Logs · payments / checkout-api-7d8f5c-9fpx3"));
    app.press("label:Close logs").unwrap();
}

#[test]
fn retained_log_export_uses_full_buffer_and_cancel_keeps_session() {
    let mut app = start();
    let reader = crate::owned_cluster_tests::observe_native_reader(&mut app);
    let directory =
        std::env::temp_dir().join(format!("kithscope-export-component-{}", std::process::id()));
    std::fs::create_dir(&directory).expect("isolated export directory");
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    let path = directory.join("retained.txt");
    app.on_pick_save_path(Some(path.clone())).unwrap();
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press("Open sample logs").unwrap();
    app.wait_until("fixture log content", Duration::from_secs(4), |_| {
        reader.text().is_some_and(|text| text.contains("stream=0"))
    })
    .unwrap();
    app.press("label:Stop log stream").unwrap();
    app.type_text("label:Find in logs", "no-such-line-for-export-check")
        .unwrap();
    app.press("label:Export retained logs").unwrap();
    app.wait_until(
        "retained export completion",
        Duration::from_secs(5),
        |screen| {
            screen
                .texts()
                .iter()
                .any(|text| text.starts_with("Exported "))
        },
    )
    .unwrap();
    let exported = std::fs::read_to_string(&path).unwrap();
    assert!(exported.contains("all retained lines, regardless of search"));
    assert!(exported.contains("Generated sample stream 0"));
    assert!(
        exported
            .lines()
            .filter(|line| line.contains("INFO stream=0"))
            .count()
            >= 100
    );
    assert!(!exported.contains("INFO stream=1"));
    assert!(!exported.contains("no-such-line-for-export-check"));
    app.on_pick_save_path(None).unwrap();
    app.press("label:Export retained logs").unwrap();
    app.wait_state("text:Export cancelled.").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), exported);
    assert!(app.shows("Logs · payments / checkout-api-000000-a7f9c"));
}

#[test]
fn normal_start_is_explicit_connection_empty_state_without_sample_rows() {
    let mut app = crate::tsx::tests::start_fresh();
    // No sample data anywhere: a first start asks for a connection.
    app.wait_state("text:Add your first cluster").unwrap();
    app.wait_state("label:Import kubeconfig").unwrap();
    app.wait_state("label:Connect to cloud").unwrap();
    for sample in [
        "Developer fixtures",
        "SAMPLE",
        "Use fixtures",
        "checkout-api-000000-a7f9c",
        "api-gateway-6f9c7b-x2h8n",
        "10000",
    ] {
        assert!(!app.shows(sample), "a normal start shows no {sample}");
    }
    // A disconnected library has no workspace resources behind its filters.
    for label in [
        "Workloads",
        "Deployments",
        "Pods",
        "Overview",
        "Return to workspace",
    ] {
        assert!(!app.screen().matches(&format!("label:{label}")).unwrap());
    }
    app.press("label:Connect to cloud").unwrap();
    app.wait_state("label:No CLI").unwrap();
    app.press("label:No CLI").unwrap();
    app.wait_state("label:Tencent Cloud TKE").unwrap();
    assert!(!app.screen().matches("label:Amazon EKS").unwrap());
    app.press("label:Google Kubernetes Engine").unwrap();
    app.wait_state("label:Desktop client ID").unwrap();
    app.type_text("label:Project ID", "sample-project").unwrap();
    assert!(!app.screen().enabled("label:Continue").unwrap());
    app.press("label:Back").unwrap();
    app.press("label:Existing CLI").unwrap();
    app.wait_state("label:Amazon EKS").unwrap();
    app.press("label:Tencent Cloud TKE").unwrap();
    app.wait_state("label:CLI profile").unwrap();
    app.press("label:Close cloud connection").unwrap();
    app.wait_state("text:Add your first cluster").unwrap();
    assert!(!app.shows("Forget remembered plugin approvals"));
}
