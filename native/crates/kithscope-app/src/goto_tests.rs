//! Go to (⌘P) and New resource (⌘N) in the actual TSX app against the owned
//! loopback API.
use super::*;

fn go_to(app: &mut nsh_testing::Headless, query: &str) {
    app.press_key("mod+p").unwrap();
    app.wait_state("label:Go to a kind, a recent resource or an action")
        .unwrap();
    app.type_text("label:Go to a kind, a recent resource or an action", query)
        .unwrap();
}

#[test]
fn actual_tsx_go_to_opens_a_recent_resource_a_kind_and_an_action() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    // Inspecting puts the resource in this connection's Recent.
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.press("label:Overview").unwrap();
    go_to(&mut app, "one");
    app.wait_state("text:Widget · test · now").unwrap();
    app.press_key("enter").unwrap();
    // It opens in its own tab, on the original UID.
    app.wait_state("label:Work tab Widget · one").unwrap();
    app.wait_state("label:Refresh resource").unwrap();
    // Short names find kinds.
    go_to(&mut app, "svc");
    app.wait_state("text:Services").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:web-service").unwrap();
    // Actions, and Escape closes without choosing.
    go_to(&mut app, "settings");
    app.wait_state("text:Settings").unwrap();
    app.press_key("escape").unwrap();
    app.press_key("escape").unwrap();
    app.wait_until("Go to closed", Duration::from_secs(5), |s| {
        !s.matches("label:Go to a kind, a recent resource or an action")
            .unwrap_or(true)
    })
    .unwrap();
    assert!(app.screen().matches("text:web-service").unwrap());
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_go_to_matches_qualified_kinds_and_namespaced_recent_resources() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:All resource types").unwrap();
    app.wait_state("label:List Widgets").unwrap();
    go_to(&mut app, "widgets.sample.io");
    // A recently inspected CRD named widgets.sample.io can also match, ahead
    // of the kind. Select the filtered kind explicitly, independent of Recent.
    app.wait_until("filtered Widget kind", Duration::from_secs(10), |s| {
        s.matches("role:option[Widgets]").unwrap_or(false)
            && !s.matches("role:option[Pods]").unwrap_or(true)
    })
    .unwrap();
    app.press("role:option[Widgets]").unwrap();
    scope(&mut app, "test");
    app.wait_state("text:one").unwrap();
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.press("label:Overview").unwrap();
    go_to(&mut app, "test/one");
    app.wait_state("text:Widget · test · now").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("label:Work tab Widget · one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_new_resource_reviews_a_dry_run_and_creates_once() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("label:New Widget").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    app.wait_state("label:Resume resource draft").unwrap();
    assert!(
        app.screen()
            .texts()
            .iter()
            .filter(|t| **t == "New Widget")
            .count()
            >= 2
    );
    // A rejection stays beside the draft.
    fixture.control("create-reject.json", &json!("spec.size: Invalid value: 0"));
    app.press("label:Validate & review").unwrap();
    wait_fragment(&mut app, "spec.size: Invalid value: 0");
    assert!(!app.screen().enabled("label:Create").unwrap_or(false));
    std::fs::remove_file(fixture.state.join("create-reject.json")).unwrap();
    let body = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"made"},"spec":{"size":2}}).to_string();
    app.type_text("label:Generic resource draft", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.type_text("label:Generic resource draft", &body)
        .unwrap();
    app.press("label:Validate & review").unwrap();
    app.wait_until("review permits create", Duration::from_secs(10), |s| {
        s.enabled("label:Create").unwrap_or(false)
    })
    .unwrap();
    // The review names the target the YAML left to the draft, and what the
    // server would fill in.
    wait_fragment(&mut app, "Create Widget made in test on resource-fixture");
    wait_fragment(&mut app, "spec.mode: standard");
    let posts = |fixture: &Fixture| {
        fixture
            .requests()
            .iter()
            .filter(|r| r["method"] == "POST")
            .map(|r| {
                r["path"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("dryRun=All")
            })
            .collect::<Vec<_>>()
    };
    assert!(posts(&fixture).iter().all(|dry| *dry));
    app.press("label:Create").unwrap();
    // The new resource opens in a tab and the draft is gone.
    app.wait_state("label:Work tab Widget · made").unwrap();
    wait_fragment(&mut app, "created-widget-uid");
    assert!(!app.screen().matches("label:Resume resource draft").unwrap());
    assert_eq!(posts(&fixture).iter().filter(|dry| !**dry).count(), 1);
    let created = fixture
        .requests()
        .into_iter()
        .rfind(|r| r["method"] == "POST")
        .unwrap();
    assert_eq!(created["body"]["metadata"]["namespace"], "test");
    assert!(!fixture.requests().iter().any(|r| r["method"] == "PUT"));
}

#[test]
fn actual_tsx_new_resource_from_pods_starts_in_the_lists_namespace() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("label:Namespaces").unwrap();
    app.press_key("mod+n").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    wait_fragment(&mut app, "namespace: test");
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("namespace: default"))
    );
}

#[test]
fn actual_tsx_terminal_scopes_kubeconfig_to_the_connected_context() {
    let fixture = Fixture::new();
    let root = fixture.state.join("terminals");
    let _owner = crate::terminal::TEST_ROOT_OWNER
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *crate::terminal::TEST_ROOT.lock().unwrap() = Some(root.clone());
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    go_to(&mut app, "kubeconfig");
    app.wait_state("text:Copy KUBECONFIG export").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:KUBECONFIG export copied.").unwrap();
    // The session's file comes first and names only the context, in the
    // list's namespace; the connection's own file follows, unchanged.
    let copied = app.screen().clipboard().unwrap().to_owned();
    let list = copied
        .strip_prefix("export KUBECONFIG='")
        .and_then(|rest| rest.strip_suffix('\''))
        .unwrap();
    let mut paths = list.split(':');
    let session = paths.next().unwrap();
    let guard = paths.next().unwrap();
    let original = paths.next().unwrap();
    assert!(std::path::Path::new(guard).is_file());
    assert!(session.starts_with(&root.to_string_lossy().into_owned()));
    assert_eq!(
        std::fs::canonicalize(original).unwrap(),
        std::fs::canonicalize(fixture.config()).unwrap()
    );
    let config: Value = serde_json::from_slice(&std::fs::read(session).unwrap()).unwrap();
    assert_eq!(config["current-context"], "resource-fixture");
    assert_eq!(
        config["contexts"][0]["context"],
        json!({"cluster":"owned","user":"owned","namespace":"test"})
    );
    // Open Terminal launches that session's script, in Automatic's terminal:
    // the test Mac has Ghostty beside Terminal.
    app.press_key("ctrl+`").unwrap();
    app.wait_until("terminal launched", Duration::from_secs(10), |_| {
        crate::terminal::LAUNCHED.lock().unwrap().iter().any(|l| {
            l.app == crate::terminal::TerminalApp::Ghostty
                && l.args[..5] == ["-n", "-b", "com.mitchellh.ghostty", "--args", "-e"]
                && std::path::Path::new(&l.args[5]).starts_with(&root)
        })
    })
    .unwrap();
    // A context that now points at another cluster is refused.
    let mut moved: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    moved["clusters"][0]["cluster"]["server"] = json!("https://127.0.0.1:1");
    moved["clusters"][0]["cluster"]
        .as_object_mut()
        .unwrap()
        .remove("certificate-authority-data");
    std::fs::write(fixture.config(), moved.to_string()).unwrap();
    // A terminal already open keeps both the accepted URL and CA when its
    // original file changes. Read the merged local files, without API requests.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let files = std::env::split_paths(list).collect::<Vec<_>>();
    let merged = runtime
        .block_on(kithscope_kube::Connection::load_selected(
            &files,
            "resource-fixture",
            1,
            None,
        ))
        .unwrap();
    assert_eq!(
        merged.connection.shell.unwrap().transport,
        config["clusters"][0]["cluster"]
    );
    assert_ne!(
        config["clusters"][0]["cluster"]["server"],
        moved["clusters"][0]["cluster"]["server"]
    );
    assert!(config["clusters"][0]["cluster"]["certificate-authority-data"].is_string());
    assert!(config.get("users").is_none());
    go_to(&mut app, "kubeconfig");
    app.wait_state("text:Copy KUBECONFIG export").unwrap();
    app.press_key("enter").unwrap();
    wait_fragment(&mut app, "Reconnect first");
    // client-go ignores missing files. Check the remaining merge sources both
    // after losing the overlay and after the session directory is retired.
    let default_server = || {
        let mut merged = kube::config::Kubeconfig::default();
        for path in files.iter().filter(|p| p.exists()) {
            merged = merged
                .merge(kube::config::Kubeconfig::read_from(path).unwrap())
                .unwrap();
        }
        let current = merged.current_context.unwrap();
        let ctx = merged
            .contexts
            .into_iter()
            .find(|ctx| ctx.name == current)
            .unwrap()
            .context
            .unwrap();
        merged
            .clusters
            .into_iter()
            .find(|c| c.name == ctx.cluster)
            .unwrap()
            .cluster
            .unwrap()
            .server
            .unwrap()
    };
    std::fs::remove_file(session).unwrap();
    assert_eq!(default_server(), "https://127.0.0.1:0");
    std::fs::remove_dir_all(files[0].parent().unwrap()).unwrap();
    assert_eq!(default_server(), "https://127.0.0.1:0");
    *crate::terminal::TEST_ROOT.lock().unwrap() = None;
}

#[test]
fn actual_tsx_go_to_opens_after_the_pods_list_had_focus() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.press_key("escape").unwrap();
    app.press("label:Overview").unwrap();
    app.press_key("mod+p").unwrap();
    app.wait_state("label:Go to a kind, a recent resource or an action")
        .unwrap();
    app.press_key("escape").unwrap();
    app.wait_until("Go to closed", Duration::from_secs(5), |s| {
        !s.matches("label:Go to a kind, a recent resource or an action")
            .unwrap_or(true)
    })
    .unwrap();
    app.press("label:Deployments >> nth=0").unwrap();
    app.press_key("mod+p").unwrap();
    app.wait_state("label:Go to a kind, a recent resource or an action")
        .unwrap();
    // The palette covers the middle of its backdrop. Press the exposed edge.
    app.press_at(
        "label:Close Go to",
        nsh_core::geometry::point(nsh_core::geometry::px(16.), nsh_core::geometry::px(160.)),
    )
    .unwrap();
    app.wait_until(
        "Go to closed by its backdrop",
        Duration::from_secs(5),
        |s| {
            !s.matches("label:Go to a kind, a recent resource or an action")
                .unwrap_or(true)
        },
    )
    .unwrap();
}

#[test]
fn actual_tsx_overview_lists_the_last_hours_warnings_grouped() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let now = jiff::Timestamp::now();
    let at = |minutes: i64| (now - jiff::SignedDuration::from_mins(minutes)).to_string();
    let warning = |name: &str, reason: &str, object: &str, minutes: i64, count: u64| {
        json!({"apiVersion":"v1","kind":"Event","type":"Warning","reason":reason,"message":format!("{reason} on {object}"),"count":count,
            "lastTimestamp":at(minutes),
            "metadata":{"name":name,"namespace":"test","uid":format!("{name}-uid"),"resourceVersion":"1"},
            "involvedObject":{"apiVersion":"v1","kind":"Pod","name":object,"namespace":"test","uid":format!("{object}-uid")}})
    };
    fixture.control(
        "warning-events.json",
        &json!([
            warning("w1", "BackOff", "checkout", 2, 7),
            warning("w2", "BackOff", "checkout", 9, 3),
            warning("w3", "FailedMount", "worker", 20, 1),
            warning("w4", "Unhealthy", "ancient", 300, 50),
        ]),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Overview").unwrap();
    app.wait_state("label:Recent warnings").unwrap();
    // Two BackOff events on one Pod are one warning; an old one is left out.
    // The header counts distinct warnings, not their occurrences.
    wait_fragment(&mut app, "2 in the last hour");
    wait_fragment(&mut app, "Pod checkout");
    wait_fragment(&mut app, "×10 · 2m");
    wait_fragment(&mut app, "FailedMount");
    assert!(!app.screen().texts().join("\n").contains("ancient"));
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_returning_to_the_previous_list_is_instant_and_live() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    let lists = fixture.widget_lists();
    // Another list, then back: the Widgets list was kept live, so returning
    // reads nothing again and its rows are there at once, not faded or loading.
    app.press("label:Networking").unwrap_or(());
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:web-service").unwrap();
    fixture.control("list-delay.json", &json!(5));
    let pressed = std::time::Instant::now();
    app.press("label:Widgets").unwrap();
    app.wait_until("widgets back", Duration::from_secs(2), |s| {
        s.texts().contains(&"one")
    })
    .unwrap();
    assert!(pressed.elapsed() < Duration::from_millis(2500));
    assert_eq!(fixture.widget_lists(), lists, "no new Widgets list");
    assert!(!app.screen().matches("label:Refreshing list").unwrap());
}
