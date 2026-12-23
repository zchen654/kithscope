//! Pods and Deployments stay live together in the actual TSX app, against the
//! owned loopback TLS API. No ambient kubeconfig, cluster or native surface.
use crate::resource_workflow_tests::{Fixture, connect};
use crate::test_wait::StateWait;
use serde_json::json;
use std::time::{Duration, Instant};

/// A live list's first pages (not its watches, nor other one-off reads) for
/// this collection path.
fn lists(fixture: &Fixture, path: &str) -> usize {
    fixture
        .requests()
        .iter()
        .filter(|r| {
            r["method"] == "GET"
                && r["path"].as_str().is_some_and(|p| {
                    let (route, query) = p.split_once('?').unwrap_or((p, ""));
                    route == path && query.split('&').any(|part| part == "limit=250")
                })
        })
        .count()
}
const PODS: &str = "/api/v1/namespaces/test/pods";
const DEPLOYMENTS: &str = "/apis/apps/v1/namespaces/test/deployments";

/// A Pod named apart from the fixture's Deployment, so each list is distinct.
fn legacy_lists() -> Fixture {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"live-pod","namespace":"test","uid":"live-pod-uid","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running"}}));
    fixture
}

/// Waits briefly for a row; a list held by the server would take longer.
fn shown_at_once(app: &mut nsh_testing::Headless, selector: &str) -> Duration {
    let pressed = Instant::now();
    while pressed.elapsed() < Duration::from_millis(1500) {
        app.wait(Duration::from_millis(25)).unwrap();
        if app.screen().matches(selector).unwrap() {
            return pressed.elapsed();
        }
    }
    panic!(
        "{selector} was not shown at once: {:?}",
        app.screen().texts()
    );
}

#[test]
fn switching_between_pods_and_deployments_reuses_both_live_lists() {
    let fixture = legacy_lists();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    app.wait_until("both lists done", Duration::from_secs(15), |_| {
        lists(&fixture, PODS) == 1 && lists(&fixture, DEPLOYMENTS) == 1
    })
    .unwrap();
    // Any list from here on is held for 3 s.
    fixture.control("list-delay.json", &json!(3));
    app.press("label:Deployments").unwrap();
    shown_at_once(&mut app, "text:owned-legacy-resource");
    app.press("label:Pods").unwrap();
    shown_at_once(&mut app, "text:live-pod");
    assert!(
        !app.screen().texts().iter().any(|t| t.contains("Loading")),
        "{:?}",
        app.screen().texts()
    );
    assert_eq!(lists(&fixture, PODS), 1, "no new Pods list on the way back");
    assert_eq!(lists(&fixture, DEPLOYMENTS), 1, "no new Deployments list");
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn both_sidebar_counts_are_live_without_visiting_deployments() {
    let fixture = legacy_lists();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    app.wait_state("label:Pods >> text:1").unwrap();
    app.wait_state("label:Deployments >> text:1").unwrap();
    assert!(!app.screen().matches("label:Search deployments").unwrap());
}

#[test]
fn a_namespace_change_starts_both_lists_and_carries_across_resource_kinds() {
    let fixture = legacy_lists();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.clear("label:Namespaces").unwrap();
    app.type_text("label:Namespaces", "other").unwrap();
    app.press_key("enter").unwrap();
    let pods = "/api/v1/namespaces/other/pods";
    let deployments = "/apis/apps/v1/namespaces/other/deployments";
    app.wait_until(
        "both lists for the new scope",
        Duration::from_secs(15),
        |_| lists(&fixture, pods) == 1 && lists(&fixture, deployments) == 1,
    )
    .unwrap();
    let scope = |app: &nsh_testing::Headless, label| {
        app.screen()
            .accessibility(Some(label))
            .unwrap()
            .and_then(|node| node.value)
    };
    fixture.control("list-delay.json", &json!(3));
    app.press("label:Pods").unwrap();
    app.wait_state("label:Namespace scope").unwrap();
    assert_eq!(
        scope(&app, "label:Namespace scope").as_deref(),
        Some("other")
    );
    app.wait_state("text:No pods").unwrap();
    assert_eq!(lists(&fixture, pods), 1);
    assert_eq!(
        lists(&fixture, PODS),
        1,
        "the old scope is not listed again"
    );
    fixture.control("list-delay.json", &json!(0));

    app.press("label:Custom resources").unwrap();
    app.wait_state("label:Widgets").unwrap();
    app.press("label:Widgets").unwrap();
    app.wait_state("label:Resource namespaces").unwrap();
    assert_eq!(
        scope(&app, "label:Resource namespace scope").as_deref(),
        Some("other"),
    );
    app.type_text("label:Resource namespaces", "test").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:one").unwrap();
    app.type_text("label:Resource namespaces", "empty").unwrap();
    app.press("label:Toggle empty").unwrap();
    app.wait_until(
        "the custom resource uses both namespaces",
        Duration::from_secs(10),
        |screen| {
            screen
                .accessibility(Some("label:Resource namespace scope"))
                .unwrap()
                .and_then(|node| node.value)
                .as_deref()
                == Some("test +1")
                && lists(&fixture, "/apis/sample.io/v1/namespaces/empty/widgets") > 0
        },
    )
    .unwrap();

    app.press("label:Cluster").unwrap();
    app.wait_until("Nodes enabled", Duration::from_secs(10), |screen| {
        screen.enabled("label:Nodes").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    assert!(
        !app.screen()
            .matches("label:Resource namespace scope")
            .unwrap()
    );

    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(
        scope(&app, "label:Namespace scope").as_deref(),
        Some("test +1")
    );
    assert!(lists(&fixture, "/apis/apps/v1/namespaces/empty/deployments") > 0);
}

#[test]
fn a_hidden_list_over_the_memory_budget_is_dropped_and_returns_with_cached_rows() {
    let fixture = legacy_lists();
    // One live object per connection: Pods and Deployments cannot both stay.
    crate::live::limit_retained_objects(&fixture.config(), 1);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    app.wait_until("both lists done", Duration::from_secs(15), |_| {
        lists(&fixture, PODS) == 1 && lists(&fixture, DEPLOYMENTS) == 1
    })
    .unwrap();
    fixture.control("list-delay.json", &json!(3));
    // Deployments was dropped while hidden: it lists again, showing its
    // cached row meanwhile.
    app.press("label:Deployments").unwrap();
    shown_at_once(&mut app, "text:owned-legacy-resource");
    app.wait_until("Deployments listed again", Duration::from_secs(5), |_| {
        lists(&fixture, DEPLOYMENTS) == 2
    })
    .unwrap();
    // Its held list completes; then the hidden Pods list is over the budget.
    app.wait(Duration::from_secs(4)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("label:Pods").unwrap();
    shown_at_once(&mut app, "text:live-pod");
    app.wait_until("Pods listed again", Duration::from_secs(5), |_| {
        lists(&fixture, PODS) == 2
    })
    .unwrap();
}

#[test]
fn sidebar_counts_fill_in_after_connecting_without_visiting_each_kind() {
    let fixture = legacy_lists();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Configuration").unwrap();
    app.press("label:Custom resources").unwrap();
    // Counted one at a time with `limit=1`, never by a live list.
    app.wait_state("label:Secrets >> text:1").unwrap();
    app.wait_state("label:Widgets >> text:1").unwrap();
    let secrets = |limit: &str| {
        fixture
            .requests()
            .iter()
            .filter(|r| {
                r["path"].as_str().is_some_and(|p| {
                    let (route, query) = p.split_once('?').unwrap_or((p, ""));
                    route == "/api/v1/namespaces/test/secrets"
                        && query.split('&').any(|part| part == limit)
                })
            })
            .count()
    };
    // Sidebar counts follow the connection's selected namespace.
    assert_eq!(secrets("limit=1"), 1, "{:?}", fixture.requests());
    assert_eq!(secrets("limit=250"), 0, "no live Secrets list");
    assert!(!app.screen().matches("label:Search secrets").unwrap());
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn opening_a_kind_keeps_its_count_while_the_list_loads() {
    let fixture = legacy_lists();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services >> text:1").unwrap();
    // Its first list is held for 3 s: the background count stays in the
    // sidebar and the header shows it too, never a Loading placeholder.
    fixture.control("list-delay.json", &json!(3));
    app.press("label:Services").unwrap();
    app.wait_state("label:Resource header").unwrap();
    let pressed = Instant::now();
    while pressed.elapsed() < Duration::from_millis(1500) {
        app.wait(Duration::from_millis(25)).unwrap();
        let screen = app.screen();
        assert!(
            !screen.matches("text:web-service").unwrap(),
            "the list was not held"
        );
        assert!(
            screen.matches("label:Services >> text:1").unwrap()
                && screen.matches("label:Count 1").unwrap()
                && !screen.matches("label:Count Loading").unwrap(),
            "a count changed while the list loaded: {:?}",
            screen.texts()
        );
    }
}

/// The view a selector presses, in the root's points.
fn bounds_of(
    app: &mut nsh_testing::Headless,
    selector: &str,
) -> nsh_core::Bounds<nsh_core::Points> {
    let screen = app.screen();
    let id = screen
        .press_target(selector)
        .unwrap()
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    screen
        .layout_nodes()
        .into_iter()
        .find(|n| n.id == id)
        .map(|n| n.bounds)
        .unwrap()
}

#[test]
fn the_context_menu_opens_below_its_card() {
    let fixture = legacy_lists();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    let card = "label:Owned resource workflows · Live";
    let option = "role:option[/^Owned resource workflows · .* · Live$/]";
    app.wait_state(card).unwrap();
    app.press(card).unwrap();
    app.wait_state(option).unwrap();
    let trigger = bounds_of(&mut app, card);
    // The current context is listed first and keeps its check, yet the menu
    // drops below the card instead of laying that row over it.
    let current = bounds_of(&mut app, option);
    assert_eq!(
        app.screen().accessibility_state(option).unwrap().checked,
        Some(nsh_core::Checked::True)
    );
    assert!(
        current.origin.y >= trigger.origin.y + trigger.size.height,
        "the menu covers its card: card {trigger:?}, first row {current:?}"
    );
    // Choosing the current context again changes nothing.
    app.press(option).unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(app.screen().matches(card).unwrap());
}

/// The flipping Pod of the status test: up (both containers ready, running)
/// or down (its app container in CrashLoopBackOff, Ready conditions False).
fn flipping_pod(up: bool, version: u32) -> serde_json::Value {
    let status = |name: &str| {
        let down = !up && name == "app";
        json!({"name":name,"image":"fixture:owned","ready":!down,"restartCount":version,
            "state":if down {json!({"waiting":{"reason":"CrashLoopBackOff"}})} else {json!({"running":{}})}})
    };
    let condition = |kind: &str| json!({"type":kind,"status":if up || kind == "PodScheduled" {"True"} else {"False"}});
    json!({"apiVersion":"v1","kind":"Pod",
        "metadata":{"name":"live-pod","namespace":"test","uid":"live-pod-uid","resourceVersion":format!("flip-{version}")},
        "spec":{"containers":[{"name":"app","image":"fixture:owned"},{"name":"sidecar","image":"fixture:owned"}]},
        "status":{"phase":"Running","conditions":[condition("Ready"),condition("PodScheduled"),condition("ContainersReady")],
            "containerStatuses":[status("app"),status("sidecar")]}})
}

/// The Pods row's Status and Ready cells as the screen shows them.
fn status_and_ready(app: &mut nsh_testing::Headless) -> Option<(String, String)> {
    let texts = app.screen().texts();
    let at = texts.iter().position(|t| *t == "live-pod")?;
    Some((
        texts.get(at + 1)?.to_string(),
        texts.get(at + 2)?.to_string(),
    ))
}

#[test]
fn status_and_ready_follow_the_latest_watch_event_together() {
    let fixture = legacy_lists();
    fixture.control("legacy-object.json", &flipping_pod(true, 0));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    app.wait_state("text:2/2").unwrap();
    let mut events = Vec::new();
    // Consecutive watch updates of one Pod. On every frame its two cells show
    // one event, never Ready from the new object beside Status from the old.
    for (version, up) in [(1, false), (2, true), (3, false), (4, true)] {
        events.push(flipping_pod(up, version));
        fixture.control("legacy-watch.json", &json!(events));
        let latest = if up {
            ("Running", "2/2")
        } else {
            ("CrashLoopBackOff", "1/2")
        };
        let started = Instant::now();
        loop {
            let shown = status_and_ready(&mut app);
            if let Some((status, ready)) = &shown {
                assert!(
                    matches!(
                        (status.as_str(), ready.as_str()),
                        ("Running", "2/2") | ("CrashLoopBackOff", "1/2")
                    ),
                    "event {version}: Status {status} beside Ready {ready}"
                );
                if (status.as_str(), ready.as_str()) == latest {
                    break;
                }
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "event {version} not shown: {shown:?}"
            );
            app.wait(Duration::from_millis(2)).unwrap();
        }
    }
}

// The UI engine reports its next scheduled timer. An uncovered list can sleep
// longer than 25 ms; a covered list keeps the normal 25 ms presentation timer.
fn has_long_idle_gap(app: &mut nsh_testing::Headless) -> bool {
    let until = Instant::now() + Duration::from_millis(400);
    loop {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        app.engine().control().flush_until_due(move |_, due, _| {
            tx.send(due.is_none_or(|at| {
                at.saturating_duration_since(Instant::now()) > Duration::from_millis(40)
            }))
            .unwrap();
        });
        if rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        app.wait(Duration::from_millis(17)).unwrap();
    }
}

#[test]
fn covering_and_reopening_the_live_list_restores_its_presentation_clock() {
    let fixture = legacy_lists();
    let store = fixture.state.join("forwards.json");
    std::fs::write(
        &store,
        json!({"version":1,"recent":[{"kind":"Pod","name":"live-pod","namespace":"test",
            "cluster":"fixture","connection":"fixture","remote":80,"local":8080}]})
        .to_string(),
    )
    .unwrap();
    let mut app = crate::tsx::tests::start_with_forward_store(store);
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    assert!(has_long_idle_gap(&mut app), "uncovered live list");
    for (open, close) in [
        ("label:Helm releases", "label:Helm releases"),
        ("label:Forwards · 0 running", "label:Close forwards"),
    ] {
        app.press(open).unwrap();
        assert!(!has_long_idle_gap(&mut app), "{open} covers the list");
        app.press(close).unwrap();
        app.wait_state("text:live-pod").unwrap();
        assert!(has_long_idle_gap(&mut app), "{close} restores the list");
    }
    app.press_key("mod+p").unwrap();
    app.wait_state("label:Go to a kind, a recent resource or an action")
        .unwrap();
    assert!(!has_long_idle_gap(&mut app), "Go to covers the list");
    app.press_key("escape").unwrap();
    assert!(
        has_long_idle_gap(&mut app),
        "closing Go to restores the list"
    );

    app.press("label:Actions for live-pod").unwrap();
    app.press("label:Edit").unwrap();
    app.wait_state("label:Resource edit document").unwrap();
    assert!(
        !has_long_idle_gap(&mut app),
        "native editor covers the list"
    );
    app.press("label:Pods").unwrap();
    app.wait_state("text:live-pod").unwrap();
    assert!(
        has_long_idle_gap(&mut app),
        "leaving the editor restores the list"
    );
}
