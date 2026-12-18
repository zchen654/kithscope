//! Ignored actual-Service + actual NSH component/TLS pagination integration.
//! No cluster, default configuration, native UI or process-global env changes.
use crate::live::Service;
use crate::test_wait::StateWait;
use kithscope_kube::Kind;
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    state: PathBuf,
    child: Option<Child>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let child_reaped = if let Some(child) = &mut self.child {
            let _ = child.kill();
            child.wait().is_ok()
        } else {
            true
        };
        if std::thread::panicking() || !child_reaped {
            eprintln!(
                "PAGINATION_FIXTURE failure_state_preserved={} owned_child_reaped={child_reaped}",
                self.state.display()
            );
        } else {
            let mut bytes = Vec::new();
            if let Ok(file) = fs::File::open(self.state.join("stats.json"))
                && file.take(64 * 1024 + 1).read_to_end(&mut bytes).is_ok()
                && bytes.len() <= 64 * 1024
                && let Ok(stats) = serde_json::from_slice::<Value>(&bytes)
            {
                let mut phases = std::collections::BTreeMap::<String, usize>::new();
                for event in stats["events"].as_array().into_iter().flatten() {
                    let key = format!(
                        "{}/{}/{}",
                        event["namespace"].as_str().unwrap_or("unknown"),
                        event["page"],
                        event["phase"].as_str().unwrap_or("unknown")
                    );
                    *phases.entry(key).or_default() += 1;
                }
                eprintln!(
                    "PAGINATION_FIXTURE compact_phases={phases:?} dropped_events={}",
                    stats["dropped_events"]
                );
            }
            let _ = fs::remove_dir_all(&self.state);
        }
    }
}
impl Fixture {
    fn start() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let state = root.join("native/artifacts").join(format!(
            "pagination-integration-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&state).unwrap();
        let mut fixture = Self { state, child: None };
        fixture.child = Some(
            Command::new("python3")
                .arg(root.join("native/test-api/pagination_server.py"))
                .arg("--state-dir")
                .arg(&fixture.state)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start only the owned synthetic TLS child"),
        );
        let start = Instant::now();
        while !fixture.state.join("ready.json").exists() {
            assert!(
                fixture
                    .child
                    .as_mut()
                    .unwrap()
                    .try_wait()
                    .unwrap()
                    .is_none(),
                "pagination child exited before readiness"
            );
            assert!(
                start.elapsed() < Duration::from_secs(40),
                "pagination TLS readiness deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready = fixture.read("ready.json");
        assert_eq!(
            ready["pid"].as_u64(),
            Some(u64::from(fixture.child.as_ref().unwrap().id()))
        );
        assert_eq!(ready["synthetic"], true);
        assert!(
            ready["endpoint"]
                .as_str()
                .unwrap()
                .starts_with("https://127.0.0.1:")
        );
        assert_eq!(
            PathBuf::from(ready["config"].as_str().unwrap()),
            fixture.config()
        );
        assert_eq!(ready["context"], "pagination");
        fixture
    }
    fn config(&self) -> PathBuf {
        self.state.join("synthetic.kubeconfig")
    }
    fn read(&self, name: &str) -> Value {
        assert!(matches!(name, "ready.json" | "stats.json"));
        let mut bytes = Vec::new();
        fs::File::open(self.state.join(name))
            .unwrap()
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(bytes.len() <= 64 * 1024, "bounded synthetic metadata");
        serde_json::from_slice(&bytes).unwrap()
    }
    fn event(&self, namespace: &str, page: u64, phases: &[&str]) -> bool {
        self.read("stats.json")["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| {
                event["namespace"] == namespace
                    && event["page"].as_u64() == Some(page)
                    && phases.iter().any(|phase| event["phase"] == *phase)
            })
    }
    fn release(&self, gate: &str) {
        assert!(matches!(
            gate,
            "release-slow-page2"
                | "release-obsolete-page2"
                | "start-refresh"
                | "release-refresh-page2"
                | "release-obsolete-metrics"
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(self.state.join(gate))
            .unwrap()
            .write_all(b"release\n")
            .unwrap();
    }
}
fn until(label: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{label}: observable-state deadline"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn uids(service: &Service) -> Vec<String> {
    let mut values: Vec<_> = service
        .view()
        .rows
        .iter()
        .map(|row| row.uid.clone())
        .collect();
    values.sort();
    values
}
fn service_ready(service: &Service, expected: &[&str]) -> bool {
    let view = service.view();
    view.status == "Live · resources ready"
        && !view.resources_loading
        && uids(service)
            .iter()
            .map(String::as_str)
            .eq(expected.iter().copied())
}
fn service_journey() {
    let fixture = Fixture::start();
    let service = Service::new();
    service.connect(fixture.config(), "pagination".into(), vec!["slow".into()]);
    until("server waits for initial second page", || {
        fixture.event("slow", 2, &["waiting"])
    });
    until("received count before any initial rows publish", || {
        service.view().status == "Loading resources · 1 received · list incomplete"
    });
    let progress = service.view();
    assert!(progress.resources_loading);
    assert!(progress.rows.is_empty());
    assert!(progress.targets.is_empty());
    fixture.release("release-slow-page2");
    until("complete initial two-page set", || {
        service_ready(&service, &["slow-first-uid", "slow-second-uid"])
    });

    service.scope(Kind::Pods, vec!["refresh".into()]);
    until("complete set retained before relist", || {
        service_ready(&service, &["previous-complete-uid"])
    });
    fixture.release("start-refresh");
    until("relist second page waiting", || {
        fixture.event("refresh", 2, &["waiting"])
    });
    until("relist progress retains complete set", || {
        service.view().status
            == "Refreshing resources · 1 received · showing previous complete list"
    });
    assert!(service.view().resources_loading);
    assert_eq!(uids(&service), ["previous-complete-uid"]);
    assert_eq!(service.view().targets.len(), 1);
    fixture.release("release-refresh-page2");
    until("relist atomically replaces previous complete set", || {
        service_ready(&service, &["refresh-first-uid", "refresh-second-uid"])
    });

    service.scope(Kind::Pods, vec!["obsolete".into()]);
    until("old scope second page pending", || {
        fixture.event("obsolete", 2, &["waiting"])
    });
    until("old scope progress visible", || {
        service.view().status == "Loading resources · 1 received · list incomplete"
    });
    assert!(service.view().rows.is_empty());
    service.scope(Kind::Pods, vec!["fresh".into()]);
    until("new scope complete while obsolete page is held", || {
        service_ready(&service, &["fresh-only-uid"])
    });
    let generation = service.view().generation;
    fixture.release("release-obsolete-page2");
    until("old page release actually finishes server side", || {
        fixture.event("obsolete", 2, &["completed", "cancelled"])
    });
    until("active scope acknowledges after obsolete release", || {
        service_ready(&service, &["fresh-confirmed-uid", "fresh-only-uid"])
    });
    assert_eq!(service.view().generation, generation);
    assert!(
        service
            .view()
            .targets
            .iter()
            .all(|target| target.namespace == "fresh")
    );
    eprintln!(
        "PAGINATION_SERVICE initial_progress=PASS retained_relist=PASS obsolete_scope_release=PASS native_ui=NOT_TESTED"
    );
}

/// The shipped TSX app on the demo cluster, ready to add a connection.
fn component() -> nsh_testing::Headless {
    crate::tsx::tests::start_demo()
}
fn connect(app: &mut nsh_testing::Headless, config: &Path) {
    app.press("label:Developer fixtures").unwrap();
    app.press("role:option[Manage connections]").unwrap();
    crate::connections_ui::testing::add_context(
        app,
        config,
        "pagination",
        Some("Synthetic pagination"),
        Some("slow"),
    );
    app.wait_state("label:Connect Synthetic pagination")
        .unwrap();
    app.press("label:Connect Synthetic pagination").unwrap();
    app.press("label:Pods").unwrap();
}

fn scope(app: &mut nsh_testing::Headless, namespace: &str) {
    app.clear("label:Namespaces").unwrap();
    app.type_text("label:Namespaces", namespace).unwrap();
    app.press_key("enter").unwrap();
}
fn component_journey() {
    let fixture = Fixture::start();
    let mut app = component();
    connect(&mut app, &fixture.config());
    app.wait_until(
        "initial page metadata before page2",
        Duration::from_secs(15),
        |screen| fixture.event("slow", 2, &["waiting"]) && screen.shows("Loading"),
    )
    .unwrap();
    assert!(!app.shows("No pods match"));
    assert!(!app.shows("slow-first"));
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|text| text.starts_with("Live ·"))
    );
    fixture.release("release-slow-page2");
    app.wait_state("text:slow-first").unwrap();
    app.wait_state("text:slow-second").unwrap();
    assert!(!app.shows("Live · resources ready"));

    scope(&mut app, "refresh");
    app.wait_state("text:previous-complete").unwrap();
    fixture.release("start-refresh");
    // A server-side marker is not a UI update. A background refresh keeps
    // the known rows, and shows no partial new page, while page 2 is held.
    until("refresh second page is held", || {
        fixture.event("refresh", 2, &["waiting"])
    });
    app.wait_until(
        "previous complete rows remain while refresh page2 pending",
        Duration::from_secs(15),
        |screen| screen.shows("previous-complete") && !screen.shows("refresh-first"),
    )
    .unwrap();
    assert!(!app.shows("refresh-first"));
    fixture.release("release-refresh-page2");
    app.wait_state("text:refresh-first").unwrap();
    app.wait_state("text:refresh-second").unwrap();
    app.wait_for_gone("text:previous-complete", Duration::from_secs(5))
        .unwrap();

    scope(&mut app, "obsolete");
    app.wait_until(
        "obsolete second page held",
        Duration::from_secs(15),
        |screen| fixture.event("obsolete", 2, &["waiting"]) && screen.shows("Loading"),
    )
    .unwrap();
    assert!(!app.shows("obsolete-first"));
    assert!(!app.shows("No pods match"));
    scope(&mut app, "fresh");
    app.wait_state("text:fresh-only").unwrap();
    fixture.release("release-obsolete-page2");
    app.wait_state("text:fresh-confirmed").unwrap();
    assert!(app.shows("fresh-only"));
    assert!(!app.shows("obsolete-first"));
    assert!(!app.shows("obsolete-second"));
    assert!(fixture.event("obsolete", 2, &["completed", "cancelled"]));
    assert!(!app.shows("Live · resources ready"));
    eprintln!(
        "PAGINATION_COMPONENT visible_initial_progress=PASS no_partial_rows=PASS retained_relist=PASS late_scope_rejected=PASS native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned synthetic TLS children; actual Service and headless NSH component pagination, no cluster/native UI"]
fn explicit_loopback_paginated_progress_and_obsolete_page_isolation() {
    service_journey();
    component_journey();
}

#[test]
#[ignore = "Owned synthetic TLS child + actual TSX bytecode; no cluster or native surface"]
fn explicit_loopback_frontend_metrics_and_ephemeral_resource() {
    use crate::overview_metrics::Status;
    let fixture = Fixture::start();
    let service = Service::new();
    service.connect(
        fixture.config(),
        "pagination".into(),
        vec!["obsolete".into()],
    );
    until("obsolete metrics request is in flight", || {
        fixture.event("obsolete", 3, &["waiting"])
    });
    assert_eq!(service.view().metrics, Status::Loading);
    service.scope(Kind::Pods, vec!["fresh".into()]);
    until("new scope metrics available", || {
        service.view().metrics == Status::Available
    });
    fixture.release("release-obsolete-metrics");
    until("old HTTP response released after scope change", || {
        fixture.event("obsolete", 3, &["metrics-completed", "metrics-cancelled"])
    });
    assert_eq!(service.view().metrics, Status::Available);
    for (namespace, expected) in [
        ("empty", Status::Empty),
        ("stale", Status::Stale),
        ("refresh", Status::Denied),
        ("slow", Status::Missing),
        ("failed", Status::Failed),
    ] {
        service.scope(Kind::Pods, vec![namespace.into()]);
        until(namespace, || service.view().metrics == expected);
    }
    service.scope(Kind::Pods, vec!["fresh".into(), "refresh".into()]);
    until(
        "multi-namespace denial is not hidden by available samples",
        || service.view().metrics == Status::Denied,
    );
    assert!(
        !fixture.event("all", 3, &["metrics-requested"]),
        "never broaden selected namespace metrics"
    );
    service.scope(Kind::Pods, (0..33).map(|i| format!("scope-{i}")).collect());
    until("namespace bound", || {
        service.view().metrics == Status::Failed
    });
    service.disconnect();
    assert_eq!(service.view().metrics, Status::Disconnected);
    drop(service);

    let mut app = crate::tsx::tests::start();
    assert!(
        !app.shows("Metrics: not requested for developer fixtures."),
        "Overview omits unrequested metrics instead of showing diagnostic copy"
    );
    app.press("label:Developer fixtures").unwrap();
    app.press("role:option[Manage connections]").unwrap();
    crate::connections_ui::testing::add_context(
        &mut app,
        &fixture.config(),
        "pagination",
        Some("Frontend synthetic"),
        Some("fresh"),
    );
    app.wait_state("label:Connect Frontend synthetic").unwrap();
    app.press("label:Connect Frontend synthetic").unwrap();
    app.press("label:Overview").unwrap();
    // Available metrics show as the usage charts, with no status sentence.
    app.wait_state("label:Pod usage charts").unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state("text:fresh-only").unwrap();
    app.press("label:Actions for fresh-only").unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_state("label:Current logs for container debugger")
        .unwrap();
    assert!(!app.screen().matches("label:Inspector Logs").unwrap());
    assert!(
        !app.screen()
            .matches("label:Edit selected resource YAML")
            .unwrap()
    );
    app.press("role:tab[YAML]").unwrap();
    app.wait_state("label:Edit selected resource YAML").unwrap();
    app.press("label:Copy YAML").unwrap();
    let copied: Value = serde_saphyr::from_str(app.screen().clipboard().unwrap()).unwrap();
    assert_eq!(copied["metadata"]["name"], "fresh-only");
    app.type_text("label:Find in document", "").unwrap();
    // Enter the selected tab through the keyboard: Find <- Edit <- Copy <- YAML.
    for _ in 0..3 {
        app.press_key("shift+tab").unwrap();
    }
    app.press_key("left").unwrap();
    app.wait_until(
        "section arrows activate the adjacent tab",
        Duration::from_secs(2),
        |screen| screen.selected("role:tab[Events]").unwrap_or(false),
    )
    .unwrap();
    assert!(
        !app.screen()
            .matches("label:Edit selected resource YAML")
            .unwrap()
    );
    app.press_key("home").unwrap();
    assert!(app.screen().selected("role:tab[Overview]").unwrap());
    app.press("label:Open resource in tab").unwrap();
    // Container names and type badges are separate text nodes.
    let check_containers = |app: &mut nsh_testing::Headless| {
        app.wait_until(
            "init and ephemeral containers",
            Duration::from_secs(5),
            |s| {
                let labels = s.texts();
                labels
                    .windows(2)
                    .any(|pair| pair == ["debugger", "ephemeral"])
                    && labels.windows(2).any(|pair| pair == ["setup", "init"])
            },
        )
        .unwrap();
    };
    check_containers(&mut app);
    assert!(
        !app.screen()
            .matches("label:Previous logs for container debugger")
            .unwrap()
    );
    assert!(!app.screen().matches("label:Edit resource YAML").unwrap());
    app.press("label:Current logs for container debugger")
        .unwrap();
    app.wait_state("label:Close logs").unwrap();
    // A live follower may reconnect after the fixture closes the response.
    app.wait_until(
        "only the selected debugger log",
        Duration::from_secs(5),
        |s| {
            let labels = s.texts();
            labels
                .iter()
                .any(|t| t.ends_with("SYNTHETIC debugger frontend log"))
                && labels
                    .iter()
                    .any(|t| t.ends_with(" · Lines 1–1 · 1 loaded"))
        },
    )
    .unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    scope(&mut app, "refresh");
    app.press("label:Overview").unwrap();
    app.wait_state(&format!("text:{}", Status::Denied.label()))
        .unwrap();
    // The original resource remains retained across browser scope navigation.
    app.press("label:Work tab Pod · fresh-only").unwrap();
    check_containers(&mut app);
    app.press("label:Current logs for container setup").unwrap();
    app.wait_state("label:Close logs").unwrap();
    eprintln!(
        "FRONTEND_FIXTURE metrics_states=PASS obsolete_metrics=PASS actual_tsx=PASS ephemeral_choices=PASS retained_resource=PASS native_ui=NOT_TESTED"
    );
}
