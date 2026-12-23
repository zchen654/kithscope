//! Actual NSH/QuickJS resource workflows against an owned loopback TLS API.
//! This module never reads ambient kubeconfig or opens a native surface.
use crate::test_wait::StateWait;
#[path = "access_audit_tests.rs"]
mod access_audit_tests;
#[path = "busy_logs_tests.rs"]
mod busy_logs_tests;
#[path = "cell_tone_tests.rs"]
mod cell_tone_tests;
#[path = "cluster_audit_tests.rs"]
mod cluster_audit_tests;
#[path = "configuration_audit_tests.rs"]
mod configuration_audit_tests;
#[path = "custom_audit_tests.rs"]
mod custom_audit_tests;
#[path = "detail_links_tests.rs"]
mod detail_links_tests;
#[path = "exec_auth_tests.rs"]
mod exec_auth_tests;
#[path = "forward_tests.rs"]
mod forward_tests;
#[path = "gitops_tests.rs"]
mod gitops_tests;
#[path = "goto_tests.rs"]
mod goto_tests;
#[path = "helm_tests.rs"]
mod helm_tests;
#[path = "log_tabs_tests.rs"]
mod log_tabs_tests;
#[path = "operations_tests.rs"]
mod operations_tests;
#[path = "pod_attach_tests.rs"]
mod pod_attach_tests;
#[path = "pod_shell_tests.rs"]
mod pod_shell_tests;
#[path = "relative_time_tests.rs"]
mod relative_time_tests;
#[path = "storage_audit_tests.rs"]
mod storage_audit_tests;
#[path = "usage_history_tests.rs"]
mod usage_history_tests;
#[path = "usage_tests.rs"]
mod usage_tests;
#[path = "workload_events_tests.rs"]
mod workload_events_tests;
#[path = "workload_logs_tests.rs"]
mod workload_logs_tests;
#[path = "workloads_audit_tests.rs"]
mod workloads_audit_tests;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Child,
    time::{Duration, Instant},
};

pub(crate) struct Fixture {
    pub(crate) state: PathBuf,
    child: Child,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let state = std::env::temp_dir().join(format!(
            "kithscope-resource-workflow-owned-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&state).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let script = state.join("fixture.py");
        std::fs::write(&script, TLS_API).unwrap();
        let child = std::process::Command::new("python3")
            .arg(script)
            .arg(&state)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(state.join("fixture.stderr")).unwrap())
            .spawn()
            .unwrap();
        let mut fixture = Self { state, child };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !fixture.state.join("ready.json").exists() {
            assert!(
                fixture.child.try_wait().unwrap().is_none(),
                "Owned resource TLS API exited"
            );
            assert!(
                Instant::now() < deadline,
                "Owned resource TLS API startup deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready: Value =
            serde_json::from_slice(&std::fs::read(fixture.state.join("ready.json")).unwrap())
                .unwrap();
        let config = json!({
            "apiVersion":"v1", "kind":"Config", "current-context":"never-selected",
            "clusters":[{"name":"owned", "cluster":{"server":ready["endpoint"], "certificate-authority":fixture.state.join("ca.crt")}}],
            "users":[{"name":"owned", "user":{"token":"owned-resource-fixture-token"}}],
            "contexts":[{"name":"resource-fixture", "context":{"cluster":"owned", "user":"owned"}}]
        });
        std::fs::write(fixture.config(), config.to_string()).unwrap();
        fixture
    }

    pub(crate) fn config(&self) -> PathBuf {
        self.state.join("selected.kubeconfig")
    }

    pub(crate) fn control(&self, name: &str, value: &Value) {
        let temporary = self.state.join(format!("{name}.next"));
        std::fs::write(&temporary, value.to_string()).unwrap();
        std::fs::rename(temporary, self.state.join(name)).unwrap();
    }

    fn metric_pods(&self, pods: &[(&str, &str)]) {
        self.control(
            "related-pods.json",
            &json!(pods.iter().map(|(name, app)| json!({
            "apiVersion":"v1","kind":"Pod",
            "metadata":{"namespace":"test","name":name,"uid":format!("{name}-uid"),
                        "creationTimestamp":"2020-01-01T00:00:00Z","labels":{"app":app}},
            "spec":{"containers":[{"name":"app","image":"fixture:owned"}]}
        })).collect::<Vec<_>>()),
        );
    }

    pub(crate) fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.state.join("requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub(crate) fn widget_lists(&self) -> usize {
        self.requests()
            .iter()
            .filter(|r| {
                r["method"] == "GET"
                    && r["path"].as_str().is_some_and(|p| {
                        p.contains("/widgets")
                            && !p.contains("/widgets/")
                            && !p.contains("watch=true")
                    })
            })
            .count()
    }

    fn wait_marker(&self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.state.join(name).exists() {
            assert!(
                Instant::now() < deadline,
                "Owned fixture marker {name} did not arrive"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            eprintln!(
                "Owned TLS API stderr: {}",
                std::fs::read_to_string(self.state.join("fixture.stderr")).unwrap_or_default()
            );
        }
        let _ = std::fs::remove_dir_all(&self.state);
    }
}

pub(crate) fn connect(app: &mut nsh_testing::Headless, fixture: &Fixture) {
    app.press("label:Developer fixtures").unwrap();
    app.press("label:Manage connections").unwrap();
    crate::connections_ui::testing::add_context(
        app,
        &fixture.config(),
        "resource-fixture",
        Some("Owned resource workflows"),
        Some("test"),
    );
    app.press("label:Connect Owned resource workflows").unwrap();
}

#[test]
fn a_listed_context_connects_without_a_separate_save_step() {
    let fixture = Fixture::new();
    let original = std::fs::read(fixture.config()).unwrap();
    let mut app = crate::tsx::tests::start();
    app.press("label:Settings").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    app.press("label:Settings Connections").unwrap();
    crate::connections_ui::testing::add_context(
        &mut app,
        &fixture.config(),
        "resource-fixture",
        None,
        None,
    );
    assert!(
        fixture.requests().is_empty(),
        "adding a file alone does not connect"
    );
    app.press("label:Connect resource-fixture").unwrap();
    app.wait_for_gone("label:Settings page", Duration::from_secs(3))
        .unwrap();
    widgets(&mut app);
    app.press("label:Settings").unwrap();
    app.press("label:Settings Connections").unwrap();
    // The saved reference is now the live connection: its row says so and
    // offers Disconnect rather than Connect.
    app.wait_state("label:Disconnect").unwrap();
    assert_eq!(std::fs::read(fixture.config()).unwrap(), original);
    assert!(
        fixture
            .requests()
            .iter()
            .all(|request| request["method"] == "GET")
    );
}

/// Edit lives in the YAML section, as in the native inspector.
fn show_yaml(app: &mut nsh_testing::Headless) {
    app.wait_state("label:Resource section document").unwrap();
    app.press("label:Resource section document").unwrap();
}

#[test]
fn pod_menu_current_logs_opens_reader_with_the_original_source() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running"}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.wait_state("label:Current logs").unwrap();
    app.press("label:Current logs").unwrap();
    app.wait_state("text:Logs · test / owned-legacy-resource")
        .unwrap();
    app.wait_until(
        "current log request reaches the accepted original container",
        crate::test_wait::STATE_GUARD,
        |_| {
            fixture.requests().iter().any(|r| {
                r["path"].as_str().is_some_and(|p| {
                    p.contains("/namespaces/test/pods/owned-legacy-resource/log")
                        && p.contains("container=app")
                        && !p.contains("previous=true")
                })
            })
        },
    )
    .unwrap();
    assert!(
        !app.screen().matches("label:Pod details").unwrap(),
        "Current logs does not route through the inspector"
    );
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn pod_menu_previous_logs_opens_the_container_that_restarted() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    // The sidecar, not the first container, ended its last run.
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"},{"name":"sidecar","image":"fixture:owned"}]},"status":{"phase":"Running","containerStatuses":[
        {"name":"app","ready":true,"restartCount":0,"state":{"running":{}}},
        {"name":"sidecar","ready":false,"restartCount":4,"state":{"waiting":{"reason":"CrashLoopBackOff"}},"lastState":{"terminated":{"exitCode":1,"reason":"Error","finishedAt":"2026-11-20T00:00:00Z"}}}]}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.wait_state("label:Previous logs").unwrap();
    app.press("label:Previous logs").unwrap();
    app.wait_until(
        "previous log request for the container that restarted",
        crate::test_wait::STATE_GUARD,
        |_| {
            fixture.requests().iter().any(|r| {
                r["path"].as_str().is_some_and(|p| {
                    p.contains("/namespaces/test/pods/owned-legacy-resource/log")
                        && p.contains("container=sidecar")
                        && p.contains("previous=true")
                })
            })
        },
    )
    .unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn pod_menu_has_no_previous_logs_before_a_restart() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running","containerStatuses":[{"name":"app","ready":true,"restartCount":0,"state":{"running":{}}}]}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.wait_state("label:Current logs").unwrap();
    assert!(!app.screen().matches("label:Previous logs").unwrap());
}

#[test]
fn overview_charts_show_reported_metric_units_and_never_require_writes() {
    let fixture = Fixture::new();
    fixture.control("metrics.json", &json!([
        {"metadata":{"name":"api","namespace":"test"},"window":"30s","containers":[{"name":"app","usage":{"cpu":"125m","memory":"64Mi"}}]},
        {"metadata":{"name":"worker","namespace":"test"},"window":"30s","containers":[{"name":"app","usage":{"cpu":"400m","memory":"128Mi"}}]}
    ]));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Overview").unwrap();
    app.wait_state("label:Pod usage charts").unwrap();
    app.wait_state("text:CPU · 525m").unwrap();
    app.wait_state("text:Memory · 192.0 MiB").unwrap();
    app.wait_state("text:2 reported Pod samples").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn overview_keeps_list_totals_while_the_independent_metrics_request_finishes() {
    for (status, expected) in [
        (200, "CPU · 125m"),
        (
            403,
            "Metrics: access denied. Ask for permission to read Pod metrics.",
        ),
        (500, "Metrics: the request failed. Check the connection."),
    ] {
        let fixture = Fixture::new();
        fixture.metric_pods(&[("api", "owned")]);
        fixture.control(
            "overview-responses.json",
            &json!({"step": 0, "status": status}),
        );
        fixture.control(
            "metrics.json",
            &json!([{"metadata":{"name":"api","namespace":"test"},
            "window":"30s","containers":[{"name":"app","usage":{"cpu":"125m","memory":"64Mi"}}]}]),
        );
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        app.press("label:Overview").unwrap();
        app.wait_state("text:1 in scope").unwrap();
        app.wait_state("text:Loading Pod metrics…").unwrap();

        // Release the watch denial first, after Overview has retained the list result.
        fixture.control(
            "overview-responses.json",
            &json!({"step": 1, "status": status}),
        );
        wait_fragment(&mut app, "Limited access ·");
        fixture.control(
            "overview-responses.json",
            &json!({"step": 2, "status": status}),
        );
        app.wait_until(expected, Duration::from_secs(8), |screen| {
            screen.shows(expected)
        })
        .unwrap();
        assert!(app.screen().shows("1 in scope"));
        assert_eq!(
            app.screen().matches("label:Pod usage charts").unwrap(),
            status == 200
        );
        assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
    }
}

fn choose(app: &mut nsh_testing::Headless, label: &str, option: &str) {
    // Resource sections are tabs labelled by section id.
    if label == "Resource section" {
        let id = if option == "YAML / JSON" {
            "document".to_owned()
        } else {
            option.to_ascii_lowercase()
        };
        app.press(&format!("label:Resource section {id}")).unwrap();
        return;
    }
    app.wait_until(
        "choice becomes available",
        Duration::from_secs(10),
        |screen| screen.enabled(&format!("label:{label}")).unwrap_or(false),
    )
    .unwrap();
    app.press(&format!("label:{label}")).unwrap();
    app.wait_state(&format!("role:option[{option}]")).unwrap();
    app.press(&format!("role:option[{option}]")).unwrap();
}

pub(crate) fn wait_fragment(app: &mut nsh_testing::Headless, fragment: &str) {
    if fragment.contains("-uid") && !app.screen().texts().join("\n").contains(fragment) {
        app.wait_state("text:Metadata").unwrap();
    }
    app.wait_until(fragment, Duration::from_secs(15), |screen| {
        screen.texts().join("\n").contains(fragment)
    })
    .unwrap();
}

fn wait_order(app: &mut nsh_testing::Headless, names: &[&str]) {
    let wanted: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    app.wait_until(
        &format!("{names:?} in order"),
        Duration::from_secs(10),
        |screen| {
            let texts = screen.texts();
            let at: Vec<Option<usize>> = wanted
                .iter()
                .map(|n| texts.iter().position(|t| t == n))
                .collect();
            at.iter().all(Option::is_some) && at.windows(2).all(|w| w[0] < w[1])
        },
    )
    .unwrap();
}

fn wait_widget_roundtrip(
    app: &mut nsh_testing::Headless,
    fixture: &Fixture,
    before: usize,
    row: &str,
    query: &str,
) {
    app.wait_until(
        "new widget query completed its own API round-trip",
        Duration::from_secs(10),
        |screen| {
            fixture.widget_lists() > before
                && screen.matches(&format!("text:{row}")).unwrap_or(false)
                && screen.input_text("label:Search resources").unwrap_or(None) == Some(query)
                && !screen
                    .matches("text:Discovering resource types")
                    .unwrap_or(true)
        },
    )
    .unwrap();
}

fn widgets(app: &mut nsh_testing::Headless) {
    if !app.screen().matches("label:Widgets").unwrap() {
        app.press("label:Custom resources").unwrap();
    }
    app.wait_state("label:Widgets").unwrap();
    app.press("label:Widgets").unwrap();
    scope(app, "test");
    app.wait_state("text:one").unwrap();
}

fn scope(app: &mut nsh_testing::Headless, value: &str) {
    app.wait_state("label:Resource namespaces").unwrap();
    app.clear("label:Resource namespaces").unwrap();
    app.type_text("label:Resource namespaces", value).unwrap();
    app.press_key("enter").unwrap();
}

#[test]
fn actual_tsx_generic_namespace_focus_shows_readable_choices_and_polling_is_quiet() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.type_text("label:Search resources", "").unwrap();
    app.type_text("label:Resource namespaces", "").unwrap();
    app.wait_state("label:Resource namespace suggestions")
        .unwrap();
    app.press("label:test").unwrap();
    app.wait_state("text:one").unwrap();
    // Genuine RBAC watch denial remains visible.
    app.wait_state("label:List notice").unwrap();
    app.press("label:Cluster").unwrap();
    app.press("label:Events").unwrap();
    app.wait_state("text:owned-event").unwrap();
    app.idle(Duration::from_millis(250)).unwrap();
    assert!(
        !app.screen().matches("label:List notice").unwrap(),
        "A list-only resource is healthy after its complete list"
    );
    assert!(!fixture.requests().iter().any(|r| {
        r["path"]
            .as_str()
            .is_some_and(|p| p.contains("/events?") && p.contains("watch=true"))
    }));
}

#[test]
fn rediscovery_replaces_a_visited_sidebar_count_when_the_api_can_no_longer_count_it() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.wait_state("label:Widgets >> text:1").unwrap();
    app.press("label:All resource types").unwrap();
    app.wait_state("label:Refresh types").unwrap();

    // The fixture pages a multi-item list but omits remainingItemCount.
    // The formerly visited kind and its background badge must both let go.
    let count_reads = || {
        fixture
            .requests()
            .iter()
            .filter(|r| {
                r["path"].as_str().is_some_and(|p| {
                    p.contains("/widgets?")
                        && p.split_once('?')
                            .is_some_and(|(_, q)| q.split('&').any(|part| part == "limit=1"))
                })
            })
            .count()
    };
    let previous_reads = count_reads();
    fixture.control("widget-count.json", &json!(2));
    app.press("label:Refresh types").unwrap();
    app.wait_state("label:List Widgets").unwrap();
    app.wait_until(
        "uncountable widget badge cleared",
        crate::test_wait::STATE_GUARD,
        |s| {
            count_reads() > previous_reads
                && s.matches("label:Widgets").unwrap_or(false)
                && !s.matches("label:Widgets >> text:1").unwrap_or(true)
        },
    )
    .unwrap();

    fixture.control("widget-count.json", &json!(1));
    app.press("label:Refresh types").unwrap();
    app.wait_state("label:Widgets >> text:1").unwrap();
}

#[test]
fn actual_tsx_cluster_identity_is_verified_once_and_cleared_on_switch() {
    let fixture = Fixture::new();
    fixture.control("identity.json", &json!("verified-user"));
    let other = Fixture::new();
    other.control("identity.json", &json!(false));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.wait_state("text:verified-user").unwrap();
    app.wait_state("text:v1.33.1").unwrap();
    app.press("label:Settings").unwrap();
    app.press("label:Settings Connections").unwrap();
    crate::connections_ui::testing::add_context(
        &mut app,
        &other.config(),
        "resource-fixture",
        Some("Restricted"),
        None,
    );
    app.press("label:Connect Restricted").unwrap();
    app.wait_state("label:Restricted · Limited access").unwrap();
    app.wait_until("second identity check", Duration::from_secs(8), |_| {
        other.requests().iter().any(|r| r["method"] == "POST")
    })
    .unwrap();
    app.wait_state("text:Unavailable").unwrap();
    assert!(!app.screen().matches("text:verified-user").unwrap());
    for api in [&fixture, &other] {
        let requests = api.requests();
        let reviews: Vec<_> = requests.iter().filter(|r| r["method"] != "GET").collect();
        assert_eq!(reviews.len(), 1);
        assert!(
            reviews[0]["path"]
                .as_str()
                .unwrap()
                .starts_with("/apis/authentication.k8s.io/v1/selfsubjectreviews")
        );
        assert_eq!(reviews[0]["body"]["kind"], "SelfSubjectReview");
    }
}

#[test]
fn actual_tsx_cluster_import_previews_files_filters_and_never_runs_a_plugin() {
    let fixture = Fixture::new();
    let path = fixture.config();
    let mut source: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    source["contexts"] = json!([
        {"name":"blue","context":{"cluster":"owned","user":"owned"}},
        {"name":"green","context":{"cluster":"owned","user":"owned"}},
        {"name":"skip","context":{"cluster":"owned","user":"tool"}}
    ]);
    source["users"].as_array_mut().unwrap().push(json!({
        "name":"tool","user":{"exec":{"apiVersion":"client.authentication.k8s.io/v1beta1","command":"must-not-run","args":["--token","private-example"]}}
    }));
    std::fs::write(&path, source.to_string()).unwrap();
    let uri = format!("file://{}", path.display());
    let mut app = crate::tsx::tests::start_fresh();
    app.wait_state("label:Import kubeconfig").unwrap();
    app.press_key("escape").unwrap();
    app.press_key("mod+f").unwrap();
    app.wait_state("text:Add your first cluster").unwrap();
    app.press_key("mod+,").unwrap();
    app.wait_state("label:Close settings").unwrap();
    app.press_key("escape").unwrap();
    app.wait_state("text:Add your first cluster").unwrap();
    app.drop_files("text:Add your first cluster", vec![uri.clone()])
        .unwrap();
    app.wait_state("label:Import 3").unwrap();
    app.press("label:Close import").unwrap();
    app.wait_state("text:Add your first cluster").unwrap();
    app.drop_files("label:Import kubeconfig", vec![uri])
        .unwrap();
    app.wait_state("label:Import 3").unwrap();
    assert!(!app.screen().texts().join(" ").contains("private-example"));
    app.press(&format!(
        "label:Import skip from {}",
        crate::connections_ui::file_label(path.to_str().unwrap())
    ))
    .unwrap();
    app.wait_state("label:Import 2").unwrap();
    app.press("label:Import 2").unwrap();
    app.wait_state("label:Select blue").unwrap();
    app.wait_state("label:Select green").unwrap();
    assert!(!app.screen().matches("label:Select skip").unwrap());
    app.press_key("mod+k").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Connect green").unwrap();
    app.press_key("up").unwrap();
    app.wait_state("label:Connect blue").unwrap();
    app.press("label:Edit blue").unwrap();
    app.clear("label:Connection name").unwrap();
    app.type_text("label:Connection name", "Blue lab").unwrap();
    app.press("label:Save connection").unwrap();
    app.wait_state("label:Connect Blue lab").unwrap();
    assert!(fixture.requests().is_empty());
    assert_eq!(std::fs::read_to_string(path).unwrap(), source.to_string());
}

#[test]
fn actual_tsx_cluster_library_connects_only_on_return_and_browses_cluster_scope() {
    let fixture = Fixture::new();
    fixture.control("node-object.json",&json!({
        "apiVersion":"v1","kind":"Node",
        "metadata":{"name":"owned-node","uid":"owned-node-uid","resourceVersion":"n1","creationTimestamp":"2020-01-01T00:00:00Z"},
        "status":{"allocatable":{"cpu":"4","memory":"8Gi"},"conditions":[{"type":"Ready","status":"True"}]}
    }));
    fixture.control("node-metrics.json", &json!([{"metadata":{"name":"owned-node","uid":"owned-node-uid"},"window":"10s","usage":{"cpu":"1250m","memory":"2Gi"}}]));
    let mut app = crate::tsx::tests::start_fresh();
    app.wait_state("label:Settings").unwrap();
    app.press("label:Settings").unwrap();
    app.press("label:Settings Connections").unwrap();
    crate::connections_ui::testing::add_context(
        &mut app,
        &fixture.config(),
        "resource-fixture",
        Some("Owned test"),
        None,
    );
    app.press("label:Close settings").unwrap();
    app.wait_state("label:Select Owned test").unwrap();
    app.press("label:Select Owned test").unwrap();
    app.wait_state("text:Kubeconfig user").unwrap();
    app.wait_state("text:owned").unwrap();
    assert!(!app.screen().matches("text:CLI profile").unwrap());
    assert!(!app.screen().matches("text:Signed in as").unwrap());
    app.press("label:Favorite Owned test").unwrap();
    app.wait_state("label:Favorites >> text:1").unwrap();
    app.press("label:Favorites").unwrap();
    app.wait_state("label:Remove Owned test from favorites")
        .unwrap();
    app.type_text("label:Search clusters", "unknown").unwrap();
    app.wait_state("label:Clear search").unwrap();
    app.clear("label:Search clusters").unwrap();
    app.type_text("label:Search clusters", "owned resource-fixture")
        .unwrap();
    app.wait_state("label:Connect Owned test").unwrap();
    assert!(
        fixture.requests().is_empty(),
        "library interaction must stay local"
    );
    app.press_key("enter").unwrap();
    app.wait_state("label:Cluster-wide resources").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.wait_state("label:Overview namespaces").unwrap();
    app.wait_state("text:31%").unwrap();
    app.wait_state("text:25%").unwrap();
    app.press("label:Cluster-wide resources").unwrap();
    app.wait_state("label:List Nodes").unwrap();
    assert!(!app.screen().matches("label:List Widgets").unwrap());
    app.press("label:List Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_catalogue_search_keeps_sidebar_and_opens_a_matching_type() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:All resource types").unwrap();
    app.wait_state("label:Search resource types").unwrap();
    app.press("label:Cluster-wide resource types").unwrap();
    app.wait_state("label:List Nodes").unwrap();
    app.wait_for_gone("label:List Widgets", Duration::from_secs(3))
        .unwrap();
    app.press("label:Namespaced resource types").unwrap();
    app.wait_state("label:List Widgets").unwrap();
    app.wait_for_gone("label:List Nodes", Duration::from_secs(3))
        .unwrap();
    app.press("label:Both resource scopes").unwrap();
    app.type_text("label:Search resource types", "sample.io widget")
        .unwrap();
    app.wait_state("label:List Widgets").unwrap();
    // The catalogue filter is debounced; under load the filtered list can land a
    // frame after its first matching row, so wait for it rather than sample it.
    app.wait_until("other types filtered out", Duration::from_secs(2), |s| {
        !s.matches("label:List Nodes").unwrap_or(true)
    })
    .unwrap();
    // Searching the catalogue must leave the existing navigation intact.
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.press("label:List Widgets").unwrap();
    scope(&mut app, "test");
    app.wait_state("text:one").unwrap();
}

#[test]
fn actual_tsx_generic_selected_row_enter_restores_preview_after_field_focus() {
    for field in ["Resource namespaces", "Search resources"] {
        let fixture = Fixture::new();
        fixture.control("widget-count.json", &json!(2));
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        widgets(&mut app);
        // A field owns Enter. Clicking a resource afterwards must transfer
        // input ownership back to the native table, including first Escape.
        app.type_text(&format!("label:{field}"), "").unwrap();
        app.press_key("enter").unwrap();
        assert!(
            !app.screen()
                .matches("label:Close resource inspector")
                .unwrap()
        );
        app.wait_state("text:one")
            .expect("A namespace Enter may refresh its original list before row input");
        app.press("text:one").unwrap();
        app.wait_state("label:Resource details Widget one").unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:Close resource inspector", Duration::from_secs(2))
            .expect("The first Escape after a field-to-row click closes preview");
        app.press_key("down").unwrap();
        app.wait_state("label:Resource details Widget widget-0001")
            .expect("Arrow navigation belongs to the table after preview dismissal");
        app.press("label:Close resource inspector").unwrap();
        app.wait_for_gone("label:Close resource inspector", Duration::from_secs(2))
            .unwrap();
        app.press_key("enter").unwrap();
        app.wait_state("label:Close resource inspector")
            .expect("Enter reopens the existing selected row after Close");
        app.wait_state("label:Resource details Widget widget-0001")
            .expect("Keyboard preview retains the selected row's original UID");
        assert!(
            !fixture.requests().iter().any(|r| r["method"] == "PUT"),
            "Field input, selection, dismissal and Enter are read-only"
        );
    }
}

#[test]
fn actual_tsx_generic_escape_dismisses_preview_and_keeps_edit_draft() {
    let fixture = Fixture::new();
    fixture.control("widget-count.json", &json!(2));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.wait_state("label:Close resource inspector").unwrap();
    // Sections are tabs (as in the native inspector), not a popup. Choosing one
    // keeps the inspector; returning to Overview keeps it too.
    app.press("label:Resource section events").unwrap();
    wait_fragment(&mut app, "FixtureObserved");
    app.press("label:Resource section overview").unwrap();
    app.wait_state("label:Close resource inspector")
        .expect("Choosing a section preserves its inspector");
    // Returning from the section control refocuses the table while the same
    // preview remains open. Its newly registered table keys must not take the
    // first Escape away from dismissing that transient preview.
    app.press("text:one").unwrap();
    app.wait_state("label:Close resource inspector").unwrap();
    app.press_key("escape").unwrap();
    app.wait_for_gone("label:Close resource inspector", Duration::from_secs(2))
        .expect("Escape dismisses the transient generic preview");
    app.press_key("down").unwrap();
    wait_fragment(&mut app, "owned-widget-uid-0001");
    app.wait_state("label:Close resource inspector")
        .expect("The dismissed preview returns keyboard navigation to its table");

    app.press("label:Close resource inspector").unwrap();
    app.wait_for_gone("label:Close resource inspector", Duration::from_secs(2))
        .unwrap();
    app.press_key("up").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.wait_state("label:Close resource inspector").unwrap();
    show_yaml(&mut app);
    app.wait_until(
        "original resource can be edited",
        Duration::from_secs(10),
        |s| s.enabled("label:Edit").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Edit").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    choose(&mut app, "Draft format", "JSON");
    wait_fragment(&mut app, "Document format converted");
    let body = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"owned-widget-uid","resourceVersion":"rv-1"},"spec":{"replicas":7,"future":{"preserved":true}}}).to_string();
    app.type_text("label:Generic resource draft", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.type_text("label:Generic resource draft", &body)
        .unwrap();
    app.wait_until(
        "draft edit has reached the retained editor",
        Duration::from_secs(3),
        |screen| {
            screen
                .input_text("label:Generic resource draft")
                .ok()
                .flatten()
                == Some(body.as_str())
        },
    )
    .unwrap();
    app.press_key("escape").unwrap();
    app.wait_state("label:Generic resource draft")
        .expect("A work editor is not a transient inspector");
    wait_fragment(&mut app, "owned-widget-uid");
    // Escape can leave the editor's field while keeping the draft open.
    app.type_text("label:Generic resource draft", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.press_key("cmd+c").unwrap();
    app.wait_until(
        "native draft copy completes",
        Duration::from_secs(3),
        |screen| screen.clipboard() == Some(body.as_str()),
    )
    .unwrap();
    assert!(
        !fixture.requests().iter().any(|r| r["method"] == "PUT"),
        "Escape, selection and copy never submit a draft"
    );
}

#[test]
fn actual_tsx_generic_builtin_custom_sections_and_retained_original_uid() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    assert!(
        !app.screen().matches("label:Resource namespaces").unwrap(),
        "Cluster resources must not offer namespace scope"
    );
    app.press("text:owned-node").unwrap();
    wait_fragment(&mut app, "owned-node-uid");
    app.press("label:Close resource inspector").unwrap();

    widgets(&mut app);
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    choose(&mut app, "Resource section", "Events");
    wait_fragment(&mut app, "FixtureObserved");
    choose(&mut app, "Resource section", "Schema");
    wait_fragment(&mut app, "Owned Widget schema");
    choose(&mut app, "Resource section", "Relationships");
    app.wait_state("label:Widget / test / owner").unwrap();
    choose(&mut app, "Resource section", "YAML / JSON");
    app.press("label:Document format").unwrap();
    app.wait_state("role:option[YAML]").unwrap();
    assert!(
        app.screen().selected("role:option[YAML]").unwrap(),
        "The format popup reflects the displayed YAML document before keyboard input"
    );
    app.press_key("end").unwrap();
    app.press_key("enter").unwrap();
    wait_fragment(&mut app, "preserved");
    app.press("label:Document format").unwrap();
    app.wait_state("role:option[JSON]").unwrap();
    assert!(
        app.screen().selected("role:option[JSON]").unwrap(),
        "End then Enter chooses JSON and keeps its selected state on reopening"
    );
    app.press_key("escape").unwrap();
    app.wait_state("label:Close resource inspector")
        .expect("Format popup dismissal preserves the resource preview");
    app.press("label:Copy full document").unwrap();
    let keyboard_json: Value = serde_json::from_str(app.screen().clipboard().unwrap()).unwrap();
    assert_eq!(keyboard_json["metadata"]["uid"], "owned-widget-uid");
    assert_eq!(keyboard_json["spec"]["future"]["preserved"], true);
    // Reopen a fresh inspection so retained A has only its overview/document.
    app.press("label:Close resource inspector").unwrap();
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Widget · one").unwrap();
    // The page's Overview lists its related resources without opening Related.
    app.wait_state("label:Widget / test / owner").unwrap();
    let widget_schema_before = fixture
        .requests()
        .iter()
        .filter(|r| {
            r["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("/openapi/v3/apis/sample.io/v1"))
        })
        .count();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    app.press("text:owned-node").unwrap();
    wait_fragment(&mut app, "owned-node-uid");
    app.press("label:Open resource in tab").unwrap();
    choose(&mut app, "Resource section", "Schema");
    wait_fragment(&mut app, "Owned Node schema");
    app.press("label:Work tab Widget · one").unwrap();
    wait_fragment(&mut app, "Owned Widget schema");
    assert!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("/openapi/v3/apis/sample.io/v1")))
            .count()
            > widget_schema_before,
        "Selecting retained A must load its own current section, independently of retained B"
    );
    app.press("label:Widgets").unwrap();
    scope(&mut app, "empty");
    app.press("label:Work tab Widget · one").unwrap();
    choose(&mut app, "Resource section", "Overview");
    wait_fragment(&mut app, "owned-widget-uid");
    wait_fragment(&mut app, "test");
    app.press("label:Close resource tab Widget · one").unwrap();
    app.wait_for_gone("label:Work tab Widget · one", Duration::from_secs(3))
        .unwrap();
    app.press("label:Close resource tab Node · owned-node")
        .unwrap();
    assert!(fixture.requests().iter().any(|r| {
        r["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/openapi/v3/apis/sample.io/v1"))
    }));
    assert!(
        !fixture.requests().iter().any(|r| r["method"] == "PUT"),
        "Read-only navigation must not mutate"
    );
}

#[test]
fn refreshing_a_resource_keeps_its_values_until_the_new_read_lands() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Widget · one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    let reads = || {
        fixture
            .requests()
            .iter()
            .filter(|r| {
                r["path"].as_str().is_some_and(|p| {
                    p.starts_with("/apis/sample.io/v1/namespaces/test/widgets/one")
                })
            })
            .count()
    };
    let before = reads();
    fixture.control("widget-delay.json", &json!(1.5));
    app.press("label:Refresh resource").unwrap();
    // While the new read is held, the last values stay and nothing says Loading.
    for _ in 0..8 {
        app.wait(Duration::from_millis(100)).unwrap();
        let text = app.screen().texts().join("\n");
        assert!(
            text.contains("owned-widget-uid"),
            "Refresh blanked the Overview"
        );
        assert!(
            !text.contains("Loading"),
            "Refresh showed a loading state: {text}"
        );
    }
    app.wait_until("the new read", Duration::from_secs(10), |_| {
        reads() > before
    })
    .unwrap();
    std::fs::remove_file(fixture.state.join("widget-delay.json")).unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    // A second Refresh reads again: the section is not left marked as current.
    let after = reads();
    app.press("label:Refresh resource").unwrap();
    app.wait_until("another read", Duration::from_secs(10), |_| reads() > after)
        .unwrap();
    // A failed read keeps the values under its reason instead of blanking.
    fixture.control("widget-fail.json", &json!(true));
    let before_failure = reads();
    app.press("label:Refresh resource").unwrap();
    app.wait_until("the failed read", Duration::from_secs(10), |_| {
        reads() > before_failure
    })
    .unwrap();
    app.wait_until("the reason", Duration::from_secs(10), |screen| {
        screen
            .texts()
            .join("\n")
            .contains("Kubernetes request failed")
    })
    .unwrap();
    assert!(
        app.screen().texts().join("\n").contains("owned-widget-uid"),
        "A failed refresh blanked the Overview"
    );
    // Nothing edits from values a failed read could not confirm.
    choose(&mut app, "Resource section", "YAML / JSON");
    app.wait_state("label:Edit").unwrap();
    assert!(
        !app.screen().enabled("label:Edit").unwrap(),
        "Edit stayed enabled after the read failed"
    );
    std::fs::remove_file(fixture.state.join("widget-fail.json")).unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn an_open_inspector_reads_again_in_place_when_its_row_changes() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    let reads = || {
        fixture
            .requests()
            .iter()
            .filter(|r| {
                r["path"].as_str().is_some_and(|p| {
                    p.starts_with("/apis/sample.io/v1/namespaces/test/widgets/one")
                })
            })
            .count()
    };
    let before = reads();
    // The next list shows the Widget failing; its inspector follows.
    fixture.control(
        "widget-override.json",
        &json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"owned-widget-uid","resourceVersion":"rv-2"},
            "spec":{"replicas":2},"status":{"conditions":[{"type":"Ready","status":"False","reason":"FixtureBroken","message":"broken on purpose"}]}}),
    );
    fixture.control("widget-delay.json", &json!(1));
    app.wait_until(
        "the inspector's new read",
        Duration::from_secs(40),
        |screen| {
            assert!(
                !screen.texts().join("\n").contains("Loading"),
                "Following the row showed a loading state"
            );
            reads() > before
        },
    )
    .unwrap();
    std::fs::remove_file(fixture.state.join("widget-delay.json")).unwrap();
    wait_fragment(&mut app, "FixtureBroken");
    assert!(app.screen().texts().join("\n").contains("owned-widget-uid"));
    // Unchanged versions in later lists read nothing more.
    let settled = reads();
    app.wait(Duration::from_secs(6)).unwrap();
    assert_eq!(
        reads(),
        settled,
        "The inspector read again without a new version"
    );
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_node_overview_shows_live_usage_against_allocatable_and_keeps_it_when_metrics_fail() {
    let fixture = Fixture::new();
    fixture.control("node-object.json",&json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"owned-node","uid":"owned-node-uid","resourceVersion":"n1","labels":{"node-role.kubernetes.io/control-plane":""}},"status":{"allocatable":{"cpu":"4","memory":"8Gi"},"nodeInfo":{"kubeletVersion":"v1.31.2"},"conditions":[{"type":"Ready","status":"True"}]}}));
    let sample = |cpu: &str, memory: &str| json!([{"metadata":{"name":"owned-node","uid":"owned-node-uid"},"window":"10s","usage":{"cpu":cpu,"memory":memory}}]);
    fixture.control("node-metrics.json", &sample("1250m", "2Gi"));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    // The list's CPU and Memory: usage and its share of allocatable.
    app.wait_state("text:1.25 cores · 31%").unwrap();
    app.wait_state("text:2.0 GiB · 25%").unwrap();
    // Its own columns: roles and kubelet version.
    app.wait_state("text:control-plane").unwrap();
    app.wait_state("text:v1.31.2").unwrap();
    app.press("text:owned-node").unwrap();
    wait_fragment(&mut app, "1.25 cores of 4 cores · 31%");
    wait_fragment(&mut app, "2.0 GiB of 8.0 GiB · 25%");
    // New samples replace the values in place.
    fixture.control("node-metrics.json", &sample("3", "6Gi"));
    wait_fragment(&mut app, "3 cores of 4 cores · 75%");
    app.wait_state("text:3 cores · 75%").unwrap();
    // A failed refresh keeps the values and says they are stale.
    fixture.control("metrics-denied.json", &json!(true));
    wait_fragment(&mut app, "Stale sample");
    assert!(
        app.screen()
            .texts()
            .join("\n")
            .contains("3 cores of 4 cores · 75%")
    );
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_node_details_keep_readiness_cordoning_and_configured_requests_distinct() {
    let fixture = Fixture::new();
    fixture.control("node-object.json",&json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"owned-node","uid":"owned-node-uid","resourceVersion":"n1"},"spec":{"unschedulable":true},"status":{"allocatable":{"cpu":"4","memory":"8Gi"},"conditions":[{"type":"Ready","status":"True"},{"type":"MemoryPressure","status":"False"}]}}));
    fixture.control("node-pods.json",&json!([{"apiVersion":"v1","kind":"Pod","metadata":{"name":"assigned","namespace":"test","uid":"assigned-uid","resourceVersion":"p1"},"spec":{"nodeName":"owned-node","containers":[{"name":"app","resources":{"requests":{"cpu":"500m","memory":"64Mi"}}}]},"status":{"phase":"Running"}}]));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    app.press("text:owned-node").unwrap();
    wait_fragment(&mut app, "Ready · Cordoned");
    choose(&mut app, "Resource section", "Relationships");
    wait_fragment(&mut app, "Configured CPU requests");
    wait_fragment(&mut app, "12.5%");
    app.wait_state("label:Pod / test / assigned").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_custom_printer_fields_keep_false_zero_and_wide_missing_values() {
    let fixture = Fixture::new();
    fixture.control("widget-override.json",&json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"owned-widget-uid","resourceVersion":"printer-rv"},"spec":{"enabled":false,"count":0},"status":{"factual":true}}));
    fixture.control("printer-table.json",&json!({"columns":[{"name":"Name","format":"name","type":"string"},{"name":"Enabled","type":"boolean","description":"Configured enablement"},{"name":"Count","type":"integer"},{"name":"Observed","type":"string","priority":1}],"cells":["one",false,0,null]}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Refresh resource").unwrap();
    app.wait_state("label:Specification fields").unwrap();
    assert!(!app.screen().matches("role:button[Specification]").unwrap());
    app.press_key("mod+f").unwrap();
    app.press_key("e").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find detail fields").unwrap(),
        Some("e")
    );
    app.clear("label:Find detail fields").unwrap();
    app.type_text("label:Find detail fields", "Enabled")
        .unwrap();
    app.wait_state("text:No").unwrap();
    wait_fragment(&mut app, "server column");
    app.clear("label:Find detail fields").unwrap();
    app.type_text("label:Find detail fields", "Count").unwrap();
    app.wait_state("text:0").unwrap();
    app.clear("label:Find detail fields").unwrap();
    app.type_text("label:Find detail fields", "Observed")
        .unwrap();
    app.wait_state("text:—").unwrap();
    app.clear("label:Find detail fields").unwrap();
    app.type_text("label:Find detail fields", "/spec/enabled")
        .unwrap();
    app.wait_state("label:Specification fields").unwrap();
    app.press("text:enabled · No").unwrap();
    app.wait_state("text:No").unwrap();
    wait_fragment(&mut app, "/spec/enabled");
    fixture.control("widget-override.json",&json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"owned-widget-uid","resourceVersion":"printer-rv2"},"spec":{"aardvark":1,"enabled":true,"count":0},"status":{"factual":true}}));
    fixture.control("printer-table.json",&json!({"columns":[{"name":"Name","format":"name","type":"string"},{"name":"Enabled","type":"boolean","description":"Configured enablement"},{"name":"Count","type":"integer"},{"name":"Observed","type":"string","priority":1}],"cells":["one",true,0,null]}));
    app.press("label:Refresh resource").unwrap();
    app.wait_state("text:Yes").unwrap();
    wait_fragment(&mut app, "/spec/enabled");
    choose(&mut app, "Resource section", "YAML / JSON");
    wait_fragment(&mut app, "apiVersion");
    app.press("label:Copy full document").unwrap();
    let object: Value = serde_saphyr::from_str(app.screen().clipboard().unwrap()).unwrap();
    assert_eq!(object["metadata"]["resourceVersion"], "printer-rv2");
    assert_eq!(object["spec"]["enabled"], true);
    assert_eq!(object["spec"]["count"], 0);
    let requests = fixture.requests();
    assert!(requests.iter().all(|r| r["method"] == "GET"));
    assert!(requests.iter().any(|r| {
        r["path"]
            .as_str()
            .is_some_and(|p| p.contains("includeObject=Object"))
    }));
}

#[test]
fn actual_tsx_resource_page_yaml_takes_cmd_f_like_its_overview() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running"}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    // The generic page (a custom resource): its YAML section's own find field.
    widgets(&mut app);
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Refresh resource").unwrap();
    app.press("text:YAML").unwrap();
    wait_fragment(&mut app, "apiVersion: sample.io/v1");
    app.press_key("mod+f").unwrap();
    app.press_key("k").unwrap();
    assert_eq!(
        app.screen()
            .input_text("label:Find in resource document")
            .unwrap(),
        Some("k")
    );
    // The native Pod page: YAML takes ⌘F, and Overview takes it back.
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Pod · owned-legacy-resource")
        .unwrap();
    app.press("label:Resource yaml").unwrap();
    app.wait_state("label:Retained resource YAML").unwrap();
    app.press_key("mod+f").unwrap();
    app.press_key("y").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find in document").unwrap(),
        Some("y")
    );
    app.press("label:Resource overview").unwrap();
    app.wait_state("label:Find detail fields").unwrap();
    app.press_key("mod+f").unwrap();
    app.press_key("x").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find detail fields").unwrap(),
        Some("x")
    );
}

#[test]
fn actual_tsx_crd_schema_versions_tree_search_and_raw_definition_are_read_only() {
    let fixture = Fixture::new();
    fixture.control("crd-object.json", &json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","metadata":{"name":"widgets.sample.io","uid":"owned-crd-uid","resourceVersion":"crd-1"},"spec":{"group":"sample.io","scope":"Namespaced","names":{"kind":"Widget","plural":"widgets"},"versions":[{"name":"v1","served":true,"storage":false,"deprecated":true,"schema":{"openAPIV3Schema":{"type":"object","properties":{"legacy":{"type":"string","description":"Legacy field help"}}}}},{"name":"v2","served":true,"storage":true,"schema":{"openAPIV3Schema":{"type":"object","required":["enabled"],"properties":{"enabled":{"type":"boolean","default":false,"description":"Enables the synthetic widget"}}}}}]}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Custom resources").unwrap();
    app.wait_state("label:CustomResourceDefinitions").unwrap();
    app.press("label:CustomResourceDefinitions").unwrap();
    app.wait_state("text:widgets.sample.io").unwrap();
    app.press("text:widgets.sample.io").unwrap();
    wait_fragment(&mut app, "owned-crd-uid");
    choose(&mut app, "Resource section", "Schema");
    app.wait_state("label:Resource schema fields").unwrap();
    app.press_key("mod+f").unwrap();
    app.press_key("e").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find schema fields").unwrap(),
        Some("e")
    );
    app.press("label:Settings").unwrap();
    app.press("label:Close settings").unwrap();
    app.wait_state("label:Work tab CustomResourceDefinitions")
        .unwrap();
    app.press_key("mod+f").unwrap();
    app.press_key("n").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find schema fields").unwrap(),
        Some("en")
    );
    app.clear("label:Find schema fields").unwrap();
    assert!(
        !app.screen()
            .enabled("label:Browse resource instances")
            .unwrap(),
        "Undiscovered v2 cannot be browsed using another version"
    );
    app.type_text("label:Find schema fields", "enabled")
        .unwrap();
    app.press_key("tab").unwrap();
    app.press_key("down").unwrap();
    wait_fragment(&mut app, "Enables the synthetic widget");
    wait_fragment(&mut app, "default: false");
    choose(&mut app, "Schema version", "v1 · deprecated");
    app.wait_state("text:legacy · string").unwrap();
    app.press("text:legacy · string").unwrap();
    wait_fragment(&mut app, "Legacy field help");
    app.press("label:Raw schema").unwrap();
    wait_fragment(&mut app, "apiVersion: apiextensions.k8s.io/v1");
    app.press("label:Copy full document").unwrap();
    let raw: Value = serde_saphyr::from_str(app.screen().clipboard().unwrap()).unwrap();
    assert_eq!(
        raw["spec"]["versions"][1]["schema"]["openAPIV3Schema"]["properties"]["enabled"]["default"],
        false
    );
    app.press("label:Browse resource instances").unwrap();
    app.wait_state("text:one").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

fn operation_fixture(fixture: &Fixture) -> Value {
    let deploy = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-operation","namespace":"test","uid":"operation-uid","resourceVersion":"op-1"},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"owned"}},"template":{"metadata":{"labels":{"app":"owned"}},"spec":{"containers":[{"name":"app","image":"fixture:1"}]}}},"status":{"replicas":1,"readyReplicas":1}});
    fixture.control("operations-deployment.json", &deploy);
    deploy
}
#[test]
fn actual_tsx_deployment_menu_reviews_scale_and_restart_before_one_submit() {
    let fixture = Fixture::new();
    let mut deployment = operation_fixture(&fixture);
    deployment["spec"]["paused"] = json!(true);
    fixture.control("operations-deployment.json", &deployment);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-operation").unwrap();
    app.press("label:Actions for owned-operation").unwrap();
    app.wait_state("text:Scale").unwrap();
    app.press("text:Scale").unwrap();
    app.wait_state("label:Desired replicas").unwrap();
    app.wait_until("current count loaded", Duration::from_secs(5), |screen| {
        screen.enabled("label:Decrease replicas").unwrap_or(false)
    })
    .unwrap();
    assert_eq!(
        app.screen().input_text("label:Desired replicas").unwrap(),
        Some("1")
    );
    assert!(!app.screen().enabled("label:Review scale").unwrap());
    app.press("label:Decrease replicas").unwrap();
    assert_eq!(
        app.screen().input_text("label:Desired replicas").unwrap(),
        Some("0")
    );
    assert!(!app.screen().enabled("label:Decrease replicas").unwrap());
    assert!(app.screen().enabled("label:Review scale").unwrap());
    app.press("label:Increase replicas").unwrap();
    assert!(!app.screen().enabled("label:Review scale").unwrap());
    app.clear("label:Desired replicas").unwrap();
    assert!(!app.screen().enabled("label:Review scale").unwrap());
    app.type_text("label:Desired replicas", "2147483647")
        .unwrap();
    assert!(!app.screen().enabled("label:Increase replicas").unwrap());
    app.type_text("label:Desired replicas", "8").unwrap();
    assert!(!app.screen().enabled("label:Review scale").unwrap());
    app.clear("label:Desired replicas").unwrap();
    app.type_text("label:Desired replicas", "3").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
    app.press("text:Review scale").unwrap();
    app.wait_state("text:Replicas: 1 → 3").unwrap();
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["method"] == "PUT" && !r["path"].as_str().unwrap().contains("dryRun=All"))
            .count(),
        0
    );
    let dry_runs: Vec<_> = fixture
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "PUT" && r["path"].as_str().unwrap().contains("dryRun=All"))
        .collect();
    assert_eq!(dry_runs.len(), 1);
    assert_eq!(dry_runs[0]["body"]["spec"]["replicas"], 3);
    app.press("text:Back").unwrap();
    assert_eq!(
        app.screen().input_text("label:Desired replicas").unwrap(),
        Some("3")
    );
    assert!(app.shows("Current desired: 1"));
    app.drag(
        "label:Replica count slider",
        nsh_core::geometry::point(nsh_core::Points(500.), nsh_core::Points(0.)),
        nsh_testing::DragOptions::default(),
    )
    .unwrap();
    assert_eq!(
        app.screen().input_text("label:Desired replicas").unwrap(),
        Some("10")
    );
    app.type_text("label:Desired replicas", "").unwrap();
    app.press_key("tab").unwrap(); // Increase replicas.
    app.press_key("tab").unwrap(); // Replica count slider.
    app.press_key("left").unwrap();
    fixture.control("admit-scale.json", &Value::Null);
    app.press("text:Review scale").unwrap();
    wait_fragment(&mut app, "The server did not report the resulting count.");
    app.wait_state("label:Submit scale request").unwrap();
    app.press("label:Back").unwrap();
    fixture.control("admit-scale.json", &json!(6));
    app.press("text:Review scale").unwrap();
    app.wait_state("text:Replicas: 1 → 6 (requested 9)")
        .unwrap();
    let writes: Vec<_> = fixture
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "PUT")
        .collect();
    assert_eq!(writes.len(), 3);
    assert!(
        writes
            .iter()
            .all(|r| r["path"].as_str().unwrap().contains("dryRun=All"))
    );
    assert_eq!(writes[1]["body"]["spec"]["replicas"], 9);
    app.press("label:Scale to 6").unwrap();
    app.wait_for_gone("label:Scale Deployment", Duration::from_secs(5))
        .unwrap();
    assert!(!app.screen().matches("label:Done").unwrap());
    assert_eq!(
        serde_json::from_slice::<Value>(
            &std::fs::read(fixture.state.join("operations-deployment.json")).unwrap()
        )
        .unwrap()["spec"]["replicas"],
        6
    );
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["method"] == "PUT" && !r["path"].as_str().unwrap().contains("dryRun=All"))
            .count(),
        1
    );
    app.press("label:Actions for owned-operation").unwrap();
    app.press("text:Restart").unwrap();

    wait_fragment(&mut app, "Server validation passed");
    wait_fragment(&mut app, "Pods will restart after the Deployment resumes");
    app.press("label:Restart").unwrap();
    wait_fragment(&mut app, "Restart requested for owned-operation");
    assert!(!app.screen().matches("text:Done").unwrap());
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(
                |r| r["method"] == "PATCH" && !r["path"].as_str().unwrap().contains("dryRun=All")
            )
            .count(),
        1
    );
}
#[test]
fn operation_cancel_stays_read_only_and_scale_apply_rejects_replaced_uid() {
    let fixture = Fixture::new();
    let mut deploy = operation_fixture(&fixture);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-operation").unwrap();
    app.press("label:Actions for owned-operation").unwrap();
    app.press("text:Restart").unwrap();
    wait_fragment(&mut app, "Server validation passed");
    app.press("text:Cancel").unwrap();
    assert!(
        fixture
            .requests()
            .iter()
            .all(|r| r["method"] == "GET" || r["path"].as_str().unwrap().contains("dryRun=All"))
    );
    app.press("label:Actions for owned-operation").unwrap();
    app.press("text:Scale").unwrap();
    app.wait_state("label:Desired replicas").unwrap();
    app.wait_until("stepper ready", Duration::from_secs(5), |screen| {
        screen.enabled("label:Increase replicas").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Increase replicas").unwrap();
    app.press("text:Review scale").unwrap();
    app.wait_state("text:Replicas: 1 → 2").unwrap();
    deploy["metadata"]["uid"] = json!("replacement-uid");
    fixture.control("operations-deployment.json", &deploy);
    app.press("label:Scale to 2").unwrap();
    wait_fragment(&mut app, "Scale target was replaced");
    assert!(app.screen().matches("label:Scale Deployment").unwrap());
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["method"] == "PUT" && !r["path"].as_str().unwrap().contains("dryRun=All"))
            .count(),
        0
    );
}

#[test]
fn scale_to_zero_keeps_an_unknown_result_open_without_retrying() {
    let fixture = Fixture::new();
    operation_fixture(&fixture);
    fixture.control("operation-unknown", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-operation").unwrap();
    app.press("label:Actions for owned-operation").unwrap();
    app.press("text:Scale").unwrap();
    app.wait_until("stepper ready", Duration::from_secs(5), |screen| {
        screen.enabled("label:Decrease replicas").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Decrease replicas").unwrap();
    app.press("label:Review scale").unwrap();
    app.wait_state("text:Replicas: 1 → 0").unwrap();
    app.press("label:Scale to 0").unwrap();
    wait_fragment(&mut app, "Outcome unknown");
    assert!(app.screen().matches("label:Scale Deployment").unwrap());
    assert!(!app.screen().matches("label:Scale to 0").unwrap());
    app.press("label:Done").unwrap();
    let puts: Vec<_> = fixture
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "PUT")
        .collect();
    assert_eq!(puts.len(), 2);
    assert!(puts[0]["path"].as_str().unwrap().contains("dryRun=All"));
    assert!(!puts[1]["path"].as_str().unwrap().contains("dryRun=All"));
    assert_eq!(puts[0]["body"], puts[1]["body"]);
    assert_eq!(puts[1]["body"]["spec"]["replicas"], 0);
}

#[test]
fn actual_tsx_secret_key_viewer_reveals_only_selected_key_and_remasks_on_leave() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Configuration").unwrap();
    app.wait_state("label:Secrets").unwrap();
    app.press("label:Secrets").unwrap();
    scope(&mut app, "test");
    app.wait_state("text:private-values").unwrap();
    app.press("text:private-values").unwrap();
    wait_fragment(&mut app, "owned-secret-uid");
    choose(&mut app, "Resource section", "Data");
    app.wait_state("label:Reveal key password").unwrap();
    app.wait_state("label:Reveal key binary").unwrap();
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("secret-resource-value")
    );
    app.press("label:Reveal key password").unwrap();
    wait_fragment(&mut app, "secret-resource-value");
    assert!(!app.screen().texts().join("\n").contains("other-key-value"));
    app.press("label:Copy value").unwrap();
    assert_eq!(app.screen().clipboard(), Some("secret-resource-value"));
    assert!(
        !app.screen()
            .matches("label:Find in resource document")
            .unwrap(),
        "Per-key values do not carry a document search toolbar"
    );
    app.press("label:Hide key password").unwrap();
    app.wait_until(
        "revealed value is masked after Hide",
        crate::test_wait::STATE_GUARD,
        |s| !s.texts().join("\n").contains("secret-resource-value"),
    )
    .unwrap();
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("secret-resource-value")
    );
    app.press("label:Reveal key password").unwrap();
    wait_fragment(&mut app, "secret-resource-value");
    choose(&mut app, "Resource section", "Overview");
    choose(&mut app, "Resource section", "Data");
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("secret-resource-value")
    );
    app.press("label:Reveal key binary").unwrap();
    wait_fragment(&mut app, "Base64 · binary content");
    app.press("label:Copy value").unwrap();
    assert_eq!(app.screen().clipboard(), Some("AP8B"));
    app.press("label:Settings").unwrap();
    assert!(!app.screen().texts().join("\n").contains("AP8B"));
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_secret_document_stays_masked_until_explicit_reveal() {
    const VALUE: &str = "c2VjcmV0LXJlc291cmNlLXZhbHVl";
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Configuration").unwrap();
    app.wait_state("label:Secrets").unwrap();
    app.press("label:Secrets").unwrap();
    scope(&mut app, "test");
    app.wait_state("text:private-values").unwrap();
    assert!(!app.screen().texts().join("\n").contains(VALUE));
    app.press("text:private-values").unwrap();
    wait_fragment(&mut app, "owned-secret-uid");
    show_yaml(&mut app);
    assert!(!app.screen().enabled("label:Edit").unwrap());
    choose(&mut app, "Resource section", "YAML / JSON");
    app.wait_state("label:Reveal values").unwrap();
    wait_fragment(&mut app, "apiVersion");
    app.press("label:Copy full document").unwrap();
    let masked: Value = serde_saphyr::from_str(app.screen().clipboard().unwrap()).unwrap();
    assert!(masked.get("data").is_none());
    assert!(!app.screen().texts().join("\n").contains(VALUE));
    app.press("label:Reveal values").unwrap();
    wait_fragment(&mut app, VALUE);
    show_yaml(&mut app);
    app.wait_until(
        "explicit reveal permits editing",
        Duration::from_secs(5),
        |s| s.enabled("label:Edit").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Close resource inspector").unwrap();
    app.press("text:private-values").unwrap();
    wait_fragment(&mut app, "owned-secret-uid");
    choose(&mut app, "Resource section", "YAML / JSON");
    wait_fragment(&mut app, "apiVersion");
    app.press("label:Copy full document").unwrap();
    let reopened: Value = serde_saphyr::from_str(app.screen().clipboard().unwrap()).unwrap();
    assert_eq!(reopened["metadata"]["uid"], "owned-secret-uid");
    assert!(
        reopened.get("data").is_none(),
        "Fully loaded new inspection must be masked"
    );
    assert!(
        !app.screen().texts().join("\n").contains(VALUE),
        "New inspection must not inherit another page's reveal"
    );
    assert!(!fixture.requests().iter().any(|r| r["method"] == "PUT"));
}

#[test]
fn actual_tsx_detail_shell_prioritizes_routing_searches_fields_and_only_reads() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:web-service").unwrap();
    app.press("text:web-service").unwrap();
    app.wait_state("text:Routing").unwrap();
    wait_fragment(&mut app, "10.0.0.8");
    choose(&mut app, "Resource section", "relationships");
    wait_fragment(
        &mut app,
        "EndpointSlice was not discovered on this connection.",
    );
    app.wait_state("text:Observed relationships").unwrap();
    assert!(
        !app.screen().texts().join("\n").contains("0 ready"),
        "Unavailable endpoint discovery must not manufacture an empty endpoint count"
    );
    choose(&mut app, "Resource section", "overview");
    wait_fragment(&mut app, "10.0.0.8");
    wait_fragment(&mut app, "owned-service-uid");
    app.type_text("label:Find detail fields", "targetPort")
        .unwrap();
    wait_fragment(&mut app, "/spec/ports/0/targetPort");
    assert!(app.screen().shows("http"));
    // The list beside it shows the Cluster IP; the Routing facts are filtered out.
    assert!(!app.screen().shows("Session affinity"));
    app.clear("label:Find detail fields").unwrap();
    app.press("text:http").unwrap();
    wait_fragment(&mut app, "/spec/ports/0/targetPort");
    // Enter the table through its real keyboard stop, as in the native review.
    app.type_text("label:Find detail fields", "").unwrap();
    app.press_key("tab").unwrap();
    app.press_key("right").unwrap();
    wait_fragment(&mut app, "/spec/ports/0/protocol");
    app.press_key("cmd+c").unwrap();
    assert_eq!(app.screen().clipboard().unwrap().trim(), "TCP");
    app.press_key("right").unwrap();
    wait_fragment(&mut app, "/spec/ports/0/nodePort");
    assert!(
        app.screen().shows("Node port"),
        "Keyboard navigation reveals offscreen columns in the narrow inspector"
    );
    wait_fragment(&mut app, "owned-service-uid");
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Service · web-service")
        .unwrap();
    wait_fragment(&mut app, "10.0.0.8");
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "The entire inspection journey uses only GET requests"
    );
}

/// Owned networking objects for the per-kind columns and detail pages.
fn networking_fixture(fixture: &Fixture) {
    let meta = |name: &str, created: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"net-1","creationTimestamp":created});
    let mut ingress_class = json!({"apiVersion":"networking.k8s.io/v1","kind":"IngressClass","metadata":meta("nginx","2026-11-01T00:00:00Z"),"spec":{"controller":"k8s.io/ingress-nginx"}});
    ingress_class["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("namespace");
    ingress_class["metadata"]["annotations"] =
        json!({"ingressclass.kubernetes.io/is-default-class":"true"});
    let mut slice = json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSlice","metadata":meta("web-service-abc","2026-11-10T00:00:00Z"),"addressType":"IPv4",
        "ports":[{"name":"http","port":8080,"protocol":"TCP"}],
        "endpoints":[{"addresses":["10.1.0.4"],"conditions":{"ready":true},"nodeName":"owned-node","targetRef":{"kind":"Pod","name":"web-1","namespace":"test"}},
                     {"addresses":["10.1.0.5"],"conditions":{"ready":false},"targetRef":{"kind":"Pod","name":"web-2","namespace":"test"}}]});
    slice["metadata"]["labels"] = json!({"kubernetes.io/service-name":"web-service"});
    fixture.control(
        "networking.json",
        &json!({
            "services":[
                {"apiVersion":"v1","kind":"Service","metadata":meta("web-service","2026-11-10T00:00:00Z"),"spec":{"type":"ClusterIP","clusterIP":"10.0.0.8","clusterIPs":["10.0.0.8"],"selector":{"app":"web"},"ports":[{"name":"web","port":80,"targetPort":"http","protocol":"TCP"}]}},
                {"apiVersion":"v1","kind":"Service","metadata":meta("edge","2026-11-12T00:00:00Z"),"spec":{"type":"LoadBalancer","clusterIP":"10.0.0.9","selector":{"app":"edge"},"ports":[{"port":443,"nodePort":31443,"targetPort":8443,"protocol":"TCP"}]},"status":{"loadBalancer":{}}},
                {"apiVersion":"v1","kind":"Service","metadata":meta("db","2026-11-14T00:00:00Z"),"spec":{"type":"ClusterIP","clusterIP":"None","selector":{"app":"db"},"ports":[{"port":5432,"protocol":"TCP"}]}}
            ],
            "endpointslices":[slice],
            "ingresses":[{"apiVersion":"networking.k8s.io/v1","kind":"Ingress","metadata":meta("public","2026-11-11T00:00:00Z"),
                "spec":{"ingressClassName":"nginx","defaultBackend":{"service":{"name":"web-service","port":{"number":80}}},
                    "rules":[{"host":"shop.example.com","http":{"paths":[{"path":"/","pathType":"Prefix","backend":{"service":{"name":"web-service","port":{"number":80}}}}]}}],
                    "tls":[{"hosts":["shop.example.com"],"secretName":"private-values"}]},
                "status":{"loadBalancer":{"ingress":[{"ip":"203.0.113.9"}]}}}],
            "networkpolicies":[{"apiVersion":"networking.k8s.io/v1","kind":"NetworkPolicy","metadata":meta("deny-all","2026-11-09T00:00:00Z"),"spec":{"podSelector":{},"policyTypes":["Ingress"]}}],
            "ingressclasses":[ingress_class]
        }),
    );
}
fn shows_all(app: &nsh_testing::Headless, texts: &[&str]) {
    let screen = app.screen();
    for text in texts {
        assert!(screen.shows(text), "{text} in {:?}", screen.texts());
    }
}
fn position(app: &nsh_testing::Headless, text: &str) -> usize {
    app.screen()
        .texts()
        .iter()
        .position(|t| *t == text)
        .unwrap_or_else(|| panic!("{text} shown"))
}

/// Each Networking list shows its kind's columns and Age instead of one
/// Details summary; a computed column sorts; detail pages lead with their
/// facts and open the resources they name. Every request is a GET.
#[test]
fn actual_tsx_networking_lists_show_per_kind_columns_sort_and_open_named_resources() {
    let fixture = Fixture::new();
    networking_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:80/TCP→http").unwrap();
    shows_all(
        &app,
        &[
            "Type",
            "Cluster IP",
            "External",
            "Ports",
            "Age",
            "ClusterIP",
            "10.0.0.8",
            "Headless",
            "Pending",
            "443:31443/TCP→8443",
            "5432/TCP",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );
    assert!(position(&app, "db") < position(&app, "web-service"));
    // Ports sort by number: 80, 443, 5432; then the other way round.
    app.press("id:sort:ports").unwrap();
    app.wait_until("sorted by ports", Duration::from_secs(10), |screen| {
        let texts = screen.texts();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        matches!((at("web-service"), at("edge"), at("db")), (Some(w), Some(e), Some(d)) if w < e && e < d)
    })
    .unwrap();
    app.press("id:sort:ports").unwrap();
    app.wait_until("sorted by ports, descending", Duration::from_secs(10), |screen| {
        let texts = screen.texts();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        matches!((at("web-service"), at("edge"), at("db")), (Some(w), Some(e), Some(d)) if d < e && e < w)
    })
    .unwrap();
    // The Service leads with routing facts, then Ports, then its endpoints.
    app.press("text:web-service").unwrap();
    app.wait_state("text:Routing").unwrap();
    wait_fragment(&mut app, "1 of 2");
    shows_all(
        &app,
        &["Selector", "app=web", "Session affinity", "Endpoints"],
    );
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Ingresses").unwrap();
    app.wait_state("text:shop.example.com").unwrap();
    shows_all(
        &app,
        &[
            "Class",
            "Hosts",
            "Address",
            "nginx",
            "203.0.113.9",
            "80, 443",
        ],
    );
    app.press("text:public").unwrap();
    app.wait_state("text:Rules").unwrap();
    shows_all(&app, &["TLS", "Prefix", "web-service:80", "private-values"]);
    // A named backend opens the Service it names.
    app.press("label:Open Default backend web-service:80")
        .unwrap();
    app.wait_state("label:Resource details Service web-service")
        .unwrap();
    app.press("label:Close resource inspector").unwrap();

    app.press("label:EndpointSlices").unwrap();
    app.wait_state("text:web-service-abc").unwrap();
    shows_all(&app, &["Address type", "Ready", "IPv4", "1/2", "8080/TCP"]);

    app.press("label:NetworkPolicies").unwrap();
    app.wait_state("text:deny-all").unwrap();
    shows_all(
        &app,
        &[
            "Pod selector",
            "Policy types",
            "Rules",
            "All Pods",
            "Deny all ingress",
        ],
    );
    app.press("text:deny-all").unwrap();
    wait_fragment(&mut app, "Denies all ingress");
    shows_all(
        &app,
        &["Applies to", "All Pods in namespace", "Not restricted"],
    );
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Ingress classes").unwrap();
    app.wait_state("text:k8s.io/ingress-nginx").unwrap();
    shows_all(&app, &["Controller", "Default", "Parameters", "Yes"]);
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "Networking lists and details only read"
    );
}

/// Returning to a native kind shows its last rows and count at once, while the
/// live list for the new generation is still on its way (held 3 s here).
#[test]
fn returning_to_a_native_kind_shows_cached_rows_and_count_before_its_list_arrives() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"cached-pod","namespace":"test","uid":"cached-pod-uid","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running"}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:cached-pod").unwrap();
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    fixture.control("list-delay.json", &json!(3));
    let pressed = std::time::Instant::now();
    app.press("label:Pods").unwrap();
    let mut shown = false;
    while pressed.elapsed() < std::time::Duration::from_millis(1500) {
        app.wait(std::time::Duration::from_millis(50)).unwrap();
        if app.screen().matches("text:cached-pod").unwrap() {
            shown = true;
            break;
        }
    }
    assert!(
        shown,
        "The cached Pod row appears before the held list returns"
    );
    assert!(
        pressed.elapsed() < std::time::Duration::from_secs(3),
        "Shown from the cache, not from the delayed list"
    );
    assert!(
        !app.screen().matches("text:Loading").unwrap(),
        "The count keeps its known value: {:?}",
        app.screen().texts()
    );
    // The live list then replaces the cached rows in place.
    std::thread::sleep(std::time::Duration::from_secs(3));
    app.wait_state("text:cached-pod").unwrap();
}

/// The generic workflow does the same: a revisited type shows its cached rows
/// and count while its new subscription's list is held back.
#[test]
fn returning_to_a_generic_type_shows_cached_rows_and_count_before_its_list_arrives() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:web-service").unwrap();
    app.press("label:Configuration").unwrap();
    app.wait_state("label:Secrets").unwrap();
    app.press("label:Secrets").unwrap();
    app.wait_state("text:private-values").unwrap();
    fixture.control("list-delay.json", &json!(3));
    let pressed = std::time::Instant::now();
    app.press("label:Services").unwrap();
    let mut shown = false;
    while pressed.elapsed() < std::time::Duration::from_millis(1500) {
        app.wait(std::time::Duration::from_millis(50)).unwrap();
        if app.screen().matches("text:web-service").unwrap() {
            shown = true;
            break;
        }
    }
    assert!(
        shown,
        "The cached Service row appears before the held list returns"
    );
    assert!(
        !app.screen().matches("label:Count Loading").unwrap(),
        "The count keeps its known value"
    );
    std::thread::sleep(std::time::Duration::from_secs(3));
    app.wait_state("text:web-service").unwrap();
}

/// The work-tab strip offers its overflow menu only when the tabs do not fit.
#[test]
fn work_tab_overflow_menu_appears_only_when_tabs_overflow() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Refresh resource").unwrap();
    app.wait(std::time::Duration::from_millis(500)).unwrap();
    assert!(
        !app.screen().matches("label:All open tabs").unwrap(),
        "two or three tabs fit: no overflow menu"
    );
}

#[test]
fn actual_native_and_tsx_pod_details_show_allocations_ports_and_probes_without_literals() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned","resources":{"requests":{"cpu":"250m","memory":"128Mi"},"limits":{"memory":"256Mi"}},"ports":[{"name":"http","containerPort":8080,"protocol":"TCP"}],"env":[{"name":"TOKEN","value":"SensitiveWorkloadFixture"}],"readinessProbe":{"httpGet":{"path":"/health","port":"http","httpHeaders":[{"name":"Authorization","value":"SensitiveWorkloadFixture"}]}}}]},"status":{"phase":"Running","qosClass":"Burstable","conditions":[{"type":"Ready","status":"True"}],"containerStatuses":[{"name":"app","image":"fixture:owned","imageID":"fixture:owned","ready":true,"restartCount":2,"state":{"running":{"startedAt":"2026-11-13T00:00:00Z"}}}]}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("text:CPU").unwrap();
    app.wait_state("text:250m").unwrap();
    app.wait_state("text:128 MiB").unwrap();
    app.wait_state("text:256 MiB").unwrap();
    app.wait_state("text:Not set").unwrap();
    app.press("label:Copy container image").unwrap();
    assert_eq!(app.screen().clipboard(), Some("fixture:owned"));
    // Probes are one table: the probe, its check kind as a tag, then its target.
    wait_fragment(&mut app, "GET /health → http");
    wait_fragment(&mut app, "Readiness");
    wait_fragment(&mut app, "Environment");
    wait_fragment(&mut app, "TOKEN");
    assert!(app.screen().texts().join("\n").contains("1 of 1"));
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("SensitiveWorkloadFixture")
    );
    // One explicit step shows the inspector's literal value; hiding restores it.
    app.press("label:Show environment values").unwrap();
    wait_fragment(&mut app, "SensitiveWorkloadFixture");
    app.press("label:Hide environment values").unwrap();
    app.wait_until("values hidden again", Duration::from_secs(15), |screen| {
        !screen
            .texts()
            .join("\n")
            .contains("SensitiveWorkloadFixture")
    })
    .unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Pod · owned-legacy-resource")
        .unwrap();
    app.wait_state("text:CPU").unwrap();
    // Bars name the request and limit; an unset limit is left out.
    wait_fragment(&mut app, "req 250m");
    wait_fragment(&mut app, "req 128 MiB · lim 256 MiB");
    assert!(!app.screen().texts().join("\n").contains("lim Not set"));
    app.press("label:Copy container image").unwrap();
    assert_eq!(app.screen().clipboard(), Some("fixture:owned"));
    // Probes are one table: the probe, its check kind as a tag, then its target.
    wait_fragment(&mut app, "GET /health → http");
    wait_fragment(&mut app, "Readiness");
    wait_fragment(&mut app, "Environment");
    wait_fragment(&mut app, "TOKEN");
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("SensitiveWorkloadFixture")
    );
    // The resource page shows values from its own object, without a request.
    let before = fixture.requests().len();
    app.press("label:Show environment values").unwrap();
    wait_fragment(&mut app, "SensitiveWorkloadFixture");
    app.press("label:Hide environment values").unwrap();
    app.wait_until(
        "page values hidden again",
        Duration::from_secs(15),
        |screen| {
            !screen
                .texts()
                .join("\n")
                .contains("SensitiveWorkloadFixture")
        },
    )
    .unwrap();
    assert!(
        fixture.requests()[before..]
            .iter()
            .all(|request| request["method"] == "GET" && !request.to_string().contains("secrets")),
        "showing values reads no Secret"
    );
    assert!(
        fixture
            .requests()
            .iter()
            .all(|request| request["method"] == "GET")
    );
}

#[test]
fn actual_tsx_deployment_related_pods_show_readiness_restarts_and_original_uids() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json",&json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Deployment","resourceVersion":"1","generation":1},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"owned"}},"template":{"spec":{"containers":[{"name":"app","image":"fixture:v1"}]}}},"status":{"replicas":1,"readyReplicas":1,"updatedReplicas":1,"availableReplicas":1,"observedGeneration":1}}));
    fixture.control("related-rs.json",&json!([{"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"owned-rs","namespace":"test","uid":"owned-rs-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"owned-legacy-resource","uid":"owned-legacy-Deployment","controller":true}]}}]));
    fixture.control("related-pods.json",&json!([{"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-child","namespace":"test","uid":"owned-child-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"owned-rs","uid":"owned-rs-uid","controller":true}]},"spec":{"containers":[{"name":"app","image":"fixture:v1"}]},"status":{"phase":"Running","conditions":[{"type":"Ready","status":"False"}],"containerStatuses":[{"name":"app","ready":false,"restartCount":3,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}}]));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Open related Pod / owned-child")
        .unwrap();
    wait_fragment(&mut app, "3 restarts");
    wait_fragment(&mut app, "CrashLoopBackOff");
    wait_fragment(&mut app, "0/1 ready");
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn actual_tsx_discarding_local_edits_asks_first_and_a_clean_draft_does_not() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    show_yaml(&mut app);
    app.wait_until(
        "loaded exact resource editable",
        Duration::from_secs(10),
        |s| s.enabled("label:Edit").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Edit").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    for _ in 0..2 {
        app.press("label:Reload from cluster").unwrap();
        wait_fragment(&mut app, "Reloaded from cluster.");
    }
    assert!(!app.screen().matches("label:Discard draft").unwrap());
    app.press("label:Close").unwrap();
    app.wait_for_gone("label:Generic resource draft", Duration::from_secs(5))
        .unwrap();
    assert!(!app.screen().matches("label:Discard confirmation").unwrap());
    app.press("label:Edit").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    app.type_text("label:Generic resource draft", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.type_text("label:Generic resource draft", "spec: {replicas: 9}\n")
        .unwrap();
    // Closing a dirty draft from the strip must preserve its edits.
    app.wait_state("label:Discard draft").unwrap();
    app.press_button(
        "label:Resume resource draft",
        None,
        nsh_core::MouseButton::Middle,
    )
    .unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    wait_fragment(&mut app, "replicas: 9");
    app.press("label:Discard draft").unwrap();
    app.wait_state("label:Discard confirmation").unwrap();
    assert!(
        app.screen()
            .matches("label:Generic resource draft")
            .unwrap()
    );
    app.press("label:Keep editing").unwrap();
    app.wait_for_gone("label:Discard confirmation", Duration::from_secs(2))
        .unwrap();
    assert!(
        app.screen()
            .matches("label:Generic resource draft")
            .unwrap()
    );
    app.press("label:Discard draft").unwrap();
    app.wait_state("label:Discard confirmation").unwrap();
    app.press("label:Confirm discard").unwrap();
    app.wait_for_gone("label:Generic resource draft", Duration::from_secs(5))
        .unwrap();
    assert!(!fixture.requests().iter().any(|r| r["method"] == "PUT"));
}

#[test]
fn actual_tsx_existing_replace_review_cancel_and_single_apply() {
    let fixture = Fixture::new();
    fixture.control("admit-widget", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    show_yaml(&mut app);
    app.wait_until(
        "loaded exact resource editable",
        Duration::from_secs(10),
        |s| s.enabled("label:Edit").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Edit").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    choose(&mut app, "Draft format", "JSON");
    wait_fragment(&mut app, "Document format converted");
    let body = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"owned-widget-uid","resourceVersion":"rv-1"},"spec":{"replicas":3,"future":{"preserved":true}}}).to_string();
    app.type_text("label:Generic resource draft", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.type_text("label:Generic resource draft", &body)
        .unwrap();
    app.press("label:Validate & review").unwrap();
    app.wait_until("review permits one apply", Duration::from_secs(10), |s| {
        s.enabled("label:Apply reviewed change").unwrap_or(false)
    })
    .unwrap();
    wait_fragment(&mut app, "admissionMarker");
    assert!(!fixture.requests().iter().any(|r| {
        r["method"] == "PUT"
            && !r["path"]
                .as_str()
                .unwrap_or_default()
                .contains("dryRun=All")
    }));
    app.press("label:Back to draft").unwrap();
    assert!(
        !app.screen()
            .enabled("label:Apply reviewed change")
            .unwrap_or(false)
    );
    app.press("label:Validate & review").unwrap();
    app.wait_until(
        "new exact review permits apply",
        Duration::from_secs(10),
        |s| s.enabled("label:Apply reviewed change").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Apply reviewed change").unwrap();
    wait_fragment(&mut app, "API accepted the replacement");
    assert!(
        !app.screen()
            .enabled("label:Apply reviewed change")
            .unwrap_or(false)
    );
    let writes = fixture
        .requests()
        .into_iter()
        .filter(|r| {
            r["method"] == "PUT"
                && !r["path"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("dryRun=All")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        writes.len(),
        1,
        "Apply must issue one write to the reviewed original target"
    );
    assert!(writes[0]["body"]["spec"].get("admissionMarker").is_none());
    assert_eq!(writes[0]["body"]["spec"]["replicas"], 3);
    assert_eq!(writes[0]["body"]["spec"]["future"]["preserved"], true);
    assert_eq!(writes[0]["body"]["metadata"]["uid"], "owned-widget-uid");
}

#[test]
fn actual_tsx_unknown_replace_keeps_original_observation_and_does_not_retry() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    show_yaml(&mut app);
    app.wait_until(
        "loaded exact resource editable",
        Duration::from_secs(10),
        |s| s.enabled("label:Edit").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Edit").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    app.wait_until("draft load complete", Duration::from_secs(5), |s| {
        s.enabled("label:Validate & review").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Validate & review").unwrap();
    app.wait_until("review permits one apply", Duration::from_secs(10), |s| {
        s.enabled("label:Apply reviewed change").unwrap_or(false)
    })
    .unwrap();
    fixture.control("unknown", &json!(true));
    app.press("label:Apply reviewed change").unwrap();
    wait_fragment(&mut app, "this request will not be repeated");
    let unknown_message = app
        .screen()
        .texts()
        .into_iter()
        .find(|text| text.contains("this request will not be repeated"))
        .expect("Unknown Apply outcome has an explicit persistent explanation")
        .to_owned();
    assert!(
        !app.screen()
            .enabled("label:Apply reviewed change")
            .unwrap_or(false)
    );
    app.press("label:Keep draft & close").unwrap();
    app.wait_state("label:Close resource inspector").unwrap();
    app.press("label:Close resource inspector").unwrap();
    app.press("label:Settings").unwrap();
    app.press("label:Close settings").unwrap();
    app.press("label:Resume resource draft").unwrap();
    app.wait_state("label:Keep draft & close").unwrap();
    app.wait_state(&format!("text:{unknown_message}"))
        .expect("Resuming preserves the exact unknown-outcome recovery message");
    wait_fragment(&mut app, "owned-widget-uid");
    assert!(
        !app.screen()
            .enabled("label:Apply reviewed change")
            .unwrap_or(false)
    );
    assert!(
        !app.screen()
            .enabled("label:Validate & review")
            .unwrap_or(false)
    );
    app.press("label:Check original target").unwrap();
    wait_fragment(&mut app, "Original UID observed");
    let observed_message = app
        .screen()
        .texts()
        .into_iter()
        .find(|text| text.contains("Original UID observed"))
        .expect("Observation has an explicit original-target result")
        .to_owned();
    app.press("label:Keep draft & close").unwrap();
    app.press("label:Settings").unwrap();
    app.press("label:Close settings").unwrap();
    app.press("label:Resume resource draft").unwrap();
    app.wait_state("label:Keep draft & close").unwrap();
    app.wait_state(&format!("text:{observed_message}"))
        .expect("Resuming also preserves the exact original-target observation result");
    assert!(
        !app.screen()
            .enabled("label:Apply reviewed change")
            .unwrap_or(false)
    );
    let writes = fixture
        .requests()
        .into_iter()
        .filter(|r| {
            r["method"] == "PUT"
                && !r["path"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("dryRun=All")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        writes.len(),
        1,
        "Observation must never replay an ambiguous write"
    );
}

#[test]
fn actual_tsx_generic_scope_distinguishes_empty_filtered_and_failed_list() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);

    let before_search = fixture.widget_lists();
    app.type_text("label:Search resources", "not-an-owned-widget")
        .unwrap();
    wait_widget_roundtrip(
        &mut app,
        &fixture,
        before_search,
        "No matching resources",
        "not-an-owned-widget",
    );
    assert!(
        app.screen()
            .matches("label:Resource header >> text:0")
            .unwrap()
    );
    assert!(
        !app.screen()
            .matches("text:No resources in this scope")
            .unwrap()
    );
    assert!(!app.screen().matches("text:Resources unavailable").unwrap());

    let before_clear = fixture.widget_lists();
    app.clear("label:Search resources").unwrap();
    // The unfiltered list was kept live: clearing the search returns to it
    // without another list request.
    app.wait_state("text:one").unwrap();
    assert_eq!(fixture.widget_lists(), before_clear);
    scope(&mut app, "empty");
    app.wait_state("text:No resources in this scope").unwrap();
    app.wait_state("label:Widgets >> text:0").unwrap();
    wait_fragment(&mut app, "Live updates denied");
    app.press("label:List notice >> label:Details").unwrap();
    wait_fragment(&mut app, "Cannot watch");
    app.press("label:List notice >> label:Hide details")
        .unwrap();
    assert!(
        app.screen()
            .matches("label:Resource header >> text:0")
            .unwrap(),
        "A complete empty list keeps its factual zero even when watch is forbidden"
    );
    assert!(!app.screen().matches("text:No matching resources").unwrap());
    assert!(!app.screen().matches("text:Resources unavailable").unwrap());
    assert!(
        !app.screen()
            .matches("label:Resource header >> text:Count unknown")
            .unwrap()
    );

    scope(&mut app, "denied");
    wait_fragment(
        &mut app,
        "Cannot list /apis/sample.io/v1/namespaces/denied/widgets",
    );
    app.wait_state("text:Resources unavailable").unwrap();
    assert!(!app.screen().matches("label:Widgets >> text:0").unwrap());
    app.wait_state("label:Resource header >> text:Count unknown")
        .expect("A failed list has an unknown result count, not zero resources");
    app.wait_state("label:List notice")
        .expect("A failed list is a notice with visual weight above the table");
    app.wait_state("text:No rows could be loaded.").unwrap();
    assert!(
        !app.screen()
            .matches("label:Resource header >> text:0")
            .unwrap()
    );
    assert!(
        !app.screen()
            .matches("text:No resources in this scope")
            .unwrap()
    );
    assert!(!app.screen().matches("text:No matching resources").unwrap());

    scope(&mut app, "test");
    app.wait_state("label:Widgets >> text:1").unwrap();
    app.wait_state("text:one").unwrap();
    app.wait_for_gone("text:Resources unavailable", Duration::from_secs(3))
        .unwrap();
    app.wait_for_gone(
        "label:Resource header >> text:Count unknown",
        Duration::from_secs(3),
    )
    .unwrap();
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    assert!(
        !fixture.requests().iter().any(|r| r["method"] == "PUT"),
        "Empty, filtered, denied and recovered browsing are read-only"
    );
}

#[test]
fn actual_tsx_scope_switch_rejects_late_original_list() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    widgets(&mut app);
    scope(&mut app, "slow");
    fixture.wait_marker("slow-started");
    scope(&mut app, "test");
    app.wait_state("text:one").unwrap();
    fixture.control("release-slow", &json!(true));
    fixture.wait_marker("slow-completed");
    // A subsequent completed search round-trip pumps the production worker,
    // rather than using a timing sleep to infer late response isolation.
    let lists_before = fixture.widget_lists();
    app.type_text("label:Search resources", "one").unwrap();
    wait_widget_roundtrip(&mut app, &fixture, lists_before, "one", "one");
    // `text:one` also matches the search field itself; wait for the searched
    // row's own text before pressing it.
    app.wait_until("searched rows installed", Duration::from_secs(5), |s| {
        !s.matches("text:Loading").unwrap_or(true) && s.texts().contains(&"one")
    })
    .unwrap();
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("obsolete-scope-resource")
    );
    app.press("text:one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
}

#[test]
fn actual_tsx_original_version_and_replacement_conflicts_preserve_draft_without_write() {
    for (uid, message) in [
        ("owned-widget-uid", "The reviewed resource version changed"),
        (
            "replacement-widget-uid",
            "The selected resource UID no longer exists",
        ),
    ] {
        let fixture = Fixture::new();
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        widgets(&mut app);
        app.press("text:one").unwrap();
        show_yaml(&mut app);
        app.wait_until(
            "loaded exact resource editable",
            Duration::from_secs(10),
            |s| s.enabled("label:Edit").unwrap_or(false),
        )
        .unwrap();
        app.press("label:Edit").unwrap();
        app.wait_state("label:Generic resource draft").unwrap();
        app.wait_until("draft load complete", Duration::from_secs(5), |s| {
            s.enabled("label:Validate & review").unwrap_or(false)
        })
        .unwrap();
        app.press("label:Validate & review").unwrap();
        app.wait_until("review permits one apply", Duration::from_secs(10), |s| {
            s.enabled("label:Apply reviewed change").unwrap_or(false)
        })
        .unwrap();
        fixture.control("widget-override.json", &json!({
            "apiVersion":"sample.io/v1", "kind":"Widget",
            "metadata":{"name":"one","namespace":"test","uid":uid,"resourceVersion":"changed-rv"},
            "spec":{"replicas":2,"future":{"preserved":true}},"status":{"factual":true}
        }));
        app.press("label:Apply reviewed change").unwrap();
        wait_fragment(&mut app, message);
        assert!(
            !app.screen()
                .enabled("label:Apply reviewed change")
                .unwrap_or(false)
        );
        assert!(
            !app.screen()
                .enabled("label:Validate & review")
                .unwrap_or(false),
            "A consumed review must not become a fresh validation implicitly"
        );
        app.press("label:Back to draft").unwrap();
        app.wait_state("label:Generic resource draft").unwrap();
        wait_fragment(&mut app, "owned-widget-uid");
        assert!(
            !fixture.requests().iter().any(|r| r["method"] == "PUT"
                && !r["path"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("dryRun=All")),
            "Changed version/replacement UID must be rejected before any mutation request"
        );
    }
}

#[test]
fn actual_tsx_virtual_rows_beyond_128_and_per_kind_search_sort_restore() {
    virtual_rows_beyond_128(900.);
}

/// Regression: with a shorter content area the published
/// page shifts while the inspector closes; the selected original must survive,
/// so Enter still reopens it.
#[test]
fn actual_tsx_virtual_rows_keep_selection_in_a_shorter_viewport() {
    virtual_rows_beyond_128(860.);
}

fn virtual_rows_beyond_128(height: f32) {
    let fixture = Fixture::new();
    fixture.control("widget-count.json", &json!(300));
    // Both the filtered list and the parked original stay subscribed. A denied
    // watch would make each poll two pages independently of the sort clicks.
    fixture.control("widget-watch.json", &json!(true));
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(height)),
        nsh_core::platform::ColorScheme::Dark,
    );
    connect(&mut app, &fixture);
    widgets(&mut app);
    app.press("text:one").unwrap();
    app.wait_state("label:Resource details Widget one").unwrap();
    app.press_key("end").unwrap();
    app.wait_state("text:widget-0299").unwrap();
    app.wait_state("label:Resource details Widget widget-0299")
        .expect("End beyond the published row page inspects the last selected original UID");
    for refocus in [false, true] {
        app.press("label:Close resource inspector").unwrap();
        app.wait_for_gone("label:Close resource inspector", Duration::from_secs(2))
            .unwrap();
        if refocus {
            app.press_key(crate::tsx::tests::REFOCUS_TABLE).unwrap();
        }
        app.press_key("enter").unwrap();
        app.wait_state("label:Close resource inspector")
            .expect("Enter reopens the selected final row after virtual paging");
        app.wait_state("label:Resource details Widget widget-0299")
            .unwrap();
    }
    app.press_key("home").unwrap();
    app.wait_state("label:Resource details Widget one")
        .expect("Home restores the first original UID rather than the previous page selection");
    app.press("label:Close resource inspector").unwrap();
    // Row 200 at the fixed comfortable density.
    app.scroll(
        "label:Generic resources",
        nsh_core::Points(200. * crate::presentation::ROW_HEIGHT),
    )
    .unwrap();
    app.wait_state("text:widget-0200").unwrap();
    app.press("text:widget-0200").unwrap();
    wait_fragment(&mut app, "owned-widget-uid-0200");
    app.press("label:Close resource inspector").unwrap();
    let search_before = fixture.widget_lists();
    app.type_text("label:Search resources", "widget-02")
        .unwrap();
    wait_widget_roundtrip(
        &mut app,
        &fixture,
        search_before,
        "widget-0200",
        "widget-02",
    );
    app.wait_state("label:Resource header >> text:100").unwrap();
    let sort_before = fixture.widget_lists();
    app.press("label:Generic resources >> text:Name").unwrap();
    app.wait_state("text:widget-0200").unwrap();
    app.press("id:sort:/metadata/name").unwrap();
    app.wait_state("text:widget-0299").unwrap();
    assert_eq!(
        fixture.widget_lists(),
        sort_before,
        "sorting reuses the filtered snapshot"
    );
    app.press("label:Cluster").unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    app.press("label:Widgets").unwrap();
    app.wait_state("text:widget-0299").unwrap();
    assert_eq!(
        app.screen().input_text("label:Search resources").unwrap(),
        Some("widget-02")
    );
    assert!(!app.screen().texts().join("\n").contains("widget-0001"));
    assert!(
        fixture.requests().iter().any(|r| r["path"]
            .as_str()
            .is_some_and(|p| p.contains("continue=250"))),
        "The owned API must have completed a second collection page"
    );
    assert!(!fixture.requests().iter().any(|r| r["method"] == "PUT"));
}

#[test]
fn actual_tsx_legacy_scope_errors_do_not_claim_filtered_empty_results() {
    for (destination, resource) in [("Pods", "pods"), ("Deployments", "deployments")] {
        let fixture = Fixture::new();
        fixture.control("legacy-lists.json", &json!(true));
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        app.press(&format!("label:{destination}")).unwrap();
        app.wait_state("text:owned-legacy-resource").unwrap();
        app.wait_state("label:Resource header >> text:1").unwrap();

        let set_namespace = |app: &mut nsh_testing::Headless, namespace: &str| {
            app.clear("label:Namespaces").unwrap();
            app.type_text("label:Namespaces", namespace).unwrap();
            app.press_key("enter").unwrap();
        };
        set_namespace(&mut app, "denied");
        wait_fragment(
            &mut app,
            &format!(
                "Cannot list /{}",
                if resource == "pods" {
                    "api/v1/namespaces/denied/pods"
                } else {
                    "apis/apps/v1/namespaces/denied/deployments"
                }
            ),
        );
        // The list notice names the failure; the empty table repeats nothing.
        app.wait_state("label:List notice").unwrap();
        assert!(!app.screen().shows("Resource list needs attention"));
        assert!(!app.screen().shows("Try another name, namespace or status."));
        assert!(!app.screen().shows(&format!("No {resource} match")));
        app.wait_state("label:Resource header >> text:Count unknown")
            .unwrap();
        app.wait_state("label:List notice").unwrap();
        app.wait_state("text:No rows could be loaded.").unwrap();

        set_namespace(&mut app, "test");
        app.wait_state("text:owned-legacy-resource").unwrap();
        app.wait_state("label:Resource header >> text:1").unwrap();
        let search = format!("label:Search {resource}");
        app.type_text(&search, "not-an-owned-legacy-resource")
            .unwrap();
        app.wait_state(&format!("text:No {resource} match"))
            .unwrap();
        app.wait_state("label:Resource header >> text:0").unwrap();
        assert!(app.screen().shows("Try another name, namespace or status."));
        assert!(!app.screen().shows("Resource list needs attention"));
        app.clear(&search).unwrap();
        app.wait_state("text:owned-legacy-resource").unwrap();

        set_namespace(&mut app, "watch-only");
        wait_fragment(&mut app, "Live updates denied");
        app.wait_state("label:List notice").unwrap();
        app.wait_state("label:Resource header >> text:Count unknown")
            .unwrap();
        assert!(
            fixture
                .requests()
                .iter()
                .any(|request| request["path"].as_str().is_some_and(|path| path
                    .contains(&format!("/namespaces/watch-only/{resource}?"))
                    && path.contains("watch=true")))
        );
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|text| text.contains("Cannot list"))
        );
        assert!(!app.screen().shows("Resources unavailable"));
        assert!(!app.screen().shows(&format!("No {resource} match")));
        set_namespace(&mut app, "test");
        app.wait_state("text:owned-legacy-resource").unwrap();
        app.wait_state("label:Resource header >> text:1").unwrap();
    }
}

#[test]
fn actual_tsx_needs_attention_names_every_kind_and_recent_warnings_leaves_them_out() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    // A crash-looping Pod, a Deployment with none available, a NotReady Node
    // and an autoscaler whose target is gone.
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running","conditions":[{"type":"Ready","status":"False"}],"containerStatuses":[{"name":"app","ready":false,"restartCount":9,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}}));
    fixture.control("operations-deployment.json", &json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-operation","namespace":"test","uid":"operation-uid","resourceVersion":"op-1"},"spec":{"replicas":2,"selector":{"matchLabels":{"app":"owned"}},"template":{"metadata":{"labels":{"app":"owned"}},"spec":{"containers":[{"name":"app","image":"fixture:1"}]}}},"status":{"replicas":0}}));
    fixture.control("node-object.json", &json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"owned-node","uid":"owned-node-uid","resourceVersion":"n1"},"status":{"conditions":[{"type":"Ready","status":"Unknown","reason":"NodeStatusUnknown","message":"Kubelet stopped posting node status."}]}}));
    let scale = |name: &str, active: &str, message: &str| {
        json!({"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","metadata":{"name":name,"namespace":"test","uid":format!("{name}-uid"),"resourceVersion":"h1"},
            "spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":name},"minReplicas":1,"maxReplicas":3},
            "status":{"currentReplicas":1,"desiredReplicas":1,"conditions":[{"type":"AbleToScale","status":"True","reason":"SucceededGetScale"},{"type":"ScalingActive","status":active,"reason":"FailedGetScale","message":message}]}})
    };
    fixture.control(
        "hpa.json",
        &json!([
            scale(
                "fulai-cms",
                "False",
                "the HPA controller was unable to get the target's current scale: deployments.apps \"fulai-cms\" not found"
            ),
            scale("steady", "True", "the HPA was able to compute a replica count"),
        ]),
    );
    let now = jiff::Timestamp::now();
    let at = |minutes: i64| (now - jiff::SignedDuration::from_mins(minutes)).to_string();
    let warning = |reason: &str, kind: &str, object: &str, minutes: i64, count: u64| {
        json!({"apiVersion":"v1","kind":"Event","type":"Warning","reason":reason,"message":format!("{reason} on {object}"),"count":count,
            "lastTimestamp":at(minutes),
            "metadata":{"name":format!("{object}.{reason}"),"namespace":"test","uid":format!("{object}-{reason}-uid"),"resourceVersion":"1"},
            "involvedObject":{"kind":kind,"name":object,"namespace":"test","uid":match object {"owned-operation"=>"operation-uid".to_owned(),"owned-legacy-resource"=>"owned-legacy-Pod".to_owned(),_=>format!("{object}-uid")}}})
    };
    fixture.control(
        "warning-events.json",
        &json!([
            warning(
                "FailedGetScale",
                "HorizontalPodAutoscaler",
                "fulai-cms",
                1,
                446961
            ),
            warning("FailedCreate", "Deployment", "owned-operation", 2, 40),
            warning("BackOff", "Pod", "owned-legacy-resource", 3, 90),
            warning("Unhealthy", "Pod", "web-1", 4, 3),
            warning("Unhealthy", "Pod", "web-2", 5, 5),
            warning("FailedMount", "Pod", "web-1", 6, 1),
        ]),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Overview").unwrap();
    app.wait_state("label:Recent warnings").unwrap();
    // Every kind is named, with why: a condition's message, else the
    // object's newest warning.
    app.wait_state("label:Inspect HorizontalPodAutoscaler test / fulai-cms")
        .unwrap();
    app.wait_state("label:Inspect Deployment test / owned-operation")
        .unwrap();
    app.wait_state("label:Inspect Node owned-node").unwrap();
    app.wait_state("label:Inspect test / owned-legacy-resource")
        .unwrap();
    wait_fragment(&mut app, "unable to get the target's current scale");
    wait_fragment(&mut app, "FailedCreate · FailedCreate on owned-operation");
    wait_fragment(&mut app, "Kubelet stopped posting node status.");
    for status in ["Cannot scale", "Not available", "Not ready"] {
        assert!(app.screen().matches(&format!("text:{status}")).unwrap());
    }
    assert!(
        !app.screen()
            .matches("label:Inspect HorizontalPodAutoscaler test / steady")
            .unwrap()
    );
    // Needs attention counts every kind: one Pod, a Node, a Deployment and
    // an autoscaler.
    app.wait_state("label:Needs attention 4").unwrap();
    // Recent warnings shows only what is not named, and counts distinct
    // warnings, not their occurrences.
    wait_fragment(&mut app, "3 in the last hour");
    let screen = app.screen();
    for reason in ["Unhealthy", "FailedMount"] {
        assert!(
            screen
                .matches(&format!("label:Recent warnings >> text:{reason}"))
                .unwrap()
        );
    }
    for reason in ["FailedGetScale", "FailedCreate", "BackOff"] {
        assert!(
            !screen
                .matches(&format!("label:Recent warnings >> text:{reason}"))
                .unwrap(),
            "{reason} is already named under Needs attention"
        );
    }
    assert!(!screen.texts().join("\n").contains("446"));
    // A named object opens on this connection after it is read by UID.
    app.press("label:Inspect HorizontalPodAutoscaler test / fulai-cms")
        .unwrap();
    app.wait_state("label:Work tab HorizontalPodAutoscaler · fulai-cms")
        .unwrap();
    let requests = fixture.requests();
    assert!(requests.iter().any(|r| r["path"].as_str().is_some_and(|p| {
        p.starts_with("/apis/autoscaling/v2/namespaces/test/horizontalpodautoscalers/fulai-cms")
    })));
    assert!(!requests.iter().any(|r| {
        r["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/apis/autoscaling/v1/"))
            && r["path"] != "/apis/autoscaling/v1"
    }));
    assert!(requests.iter().all(|r| r["method"] == "GET"));
}

const TLS_API: &str = r#"
import base64, copy, hashlib, http.server, json, os, ssl, struct, subprocess, sys, threading, time
from pathlib import Path
from urllib.parse import urlsplit, parse_qs
os.umask(0o077)
state = Path(sys.argv[1])
def openssl(*args):
    subprocess.run(['openssl', *map(str,args)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10)
openssl('req','-x509','-newkey','ec','-pkeyopt','ec_paramgen_curve:P-256','-nodes','-subj','/CN=Kithscope owned resource test CA','-days','2','-keyout',state/'ca.key','-out',state/'ca.crt')
openssl('req','-new','-newkey','ec','-pkeyopt','ec_paramgen_curve:P-256','-nodes','-subj','/CN=localhost','-keyout',state/'server.key','-out',state/'server.csr')
(state/'server.ext').write_text('subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n')
openssl('x509','-req','-in',state/'server.csr','-CA',state/'ca.crt','-CAkey',state/'ca.key','-CAcreateserial','-days','2','-extfile',state/'server.ext','-out',state/'server.crt')
lock = threading.Lock()
widget = dict(apiVersion='sample.io/v1',kind='Widget',metadata=dict(name='one',namespace='test',uid='owned-widget-uid',resourceVersion='rv-1',ownerReferences=[dict(apiVersion='sample.io/v1',kind='Widget',name='owner',uid='owned-owner-uid',controller=True)]),spec=dict(replicas=2,future=dict(preserved=True)),status=dict(factual=True))
secret = dict(apiVersion='v1',kind='Secret',metadata=dict(name='private-values',namespace='test',uid='owned-secret-uid',resourceVersion='secret-rv-1'),type='Opaque',data=dict(password='c2VjcmV0LXJlc291cmNlLXZhbHVl',binary='AP8B',other='b3RoZXIta2V5LXZhbHVl'))
node = dict(apiVersion='v1',kind='Node',metadata=dict(name='owned-node',uid='owned-node-uid',resourceVersion='node-rv-1'),status=dict(conditions=[dict(type='Ready',status='True')]))
def resource(name,kind,namespaced,verbs=None):
    return dict(name=name,kind=kind,namespaced=namespaced,verbs=verbs or ['get','list','watch','update'])
def listing(kind,items):
    return dict(apiVersion='v1',kind=kind,metadata=dict(resourceVersion='opaque-list-version'),items=items)
def status(code,reason):
    return dict(apiVersion='v1',kind='Status',status='Failure',reason=reason,message='Owned synthetic '+reason,code=code)
# Owned GitOps objects: an Argo CD Application and a Flux Kustomization, each
# stored in a control file and changed only by a reviewed JSON patch.
gitops_routes={'/apis/argoproj.io/v1alpha1/namespaces/test/applications/owned-app':'argo-app.json','/apis/kustomize.toolkit.fluxcd.io/v1/namespaces/test/kustomizations/owned-sync':'flux-ks.json'}
gitops_lists={'/apis/argoproj.io/v1alpha1/applications':('argo-app.json','ApplicationList'),'/apis/argoproj.io/v1alpha1/namespaces/test/applications':('argo-app.json','ApplicationList'),'/apis/kustomize.toolkit.fluxcd.io/v1/kustomizations':('flux-ks.json','KustomizationList'),'/apis/kustomize.toolkit.fluxcd.io/v1/namespaces/test/kustomizations':('flux-ks.json','KustomizationList')}
class Handler(http.server.BaseHTTPRequestHandler):
    def shell(self,query):
        # Owned synthetic protocol peer. It executes no local or remote command.
        mode=json.loads((state/'pod-shell.json').read_text()).get('mode','echo')
        # Attach without a TTY is a plain line stream: nothing echoes remotely.
        tty=query.get('tty',['false'])[0]=='true'
        if mode=='denied': return self.respond(403,status(403,'Forbidden'))
        if self.headers.get('Upgrade','').lower()!='websocket': return self.respond(400,status(400,'BadRequest'))
        key=self.headers['Sec-WebSocket-Key']
        protocol=next((p.strip() for p in self.headers.get('Sec-WebSocket-Protocol','').split(',') if p.strip()=='v5.channel.k8s.io'),'v4.channel.k8s.io')
        self.protocol_version='HTTP/1.1'
        self.send_response(101);self.send_header('Upgrade','websocket');self.send_header('Connection','Upgrade')
        self.send_header('Sec-WebSocket-Accept',base64.b64encode(hashlib.sha1((key+'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode()).digest()).decode())
        self.send_header('Sec-WebSocket-Protocol',protocol);self.end_headers();self.wfile.flush()
        self.close_connection=True
        def send(payload,opcode=2):
            n=len(payload)
            header=bytes([128|opcode,n]) if n<126 else bytes([128|opcode,126])+struct.pack('!H',n)
            self.wfile.write(header+payload);self.wfile.flush()
        def finish(code):
            value=dict(apiVersion='v1',kind='Status',status='Success' if code==0 else 'Failure',details=dict(causes=[dict(reason='ExitCode',message=str(code))]))
            send(b'\x03'+json.dumps(value).encode());send(b'',8)
        try:
            if mode=='no-shell':
                send(b'\x01/bin/sh: executable not found in container image\r\n');finish(127);return
            if mode=='unknown-exit': send(b'',8);return
            if mode=='bracketed':send(b'\x01\x1b[?2004h')
            send(b'\x01\x1b[36mKithscope owned shell fixture\x1b[0m\r\nNo commands are executed. Try text, Ctrl-C, or Ctrl-D.\r\nfixture $ ')
            line=bytearray()
            while True:
                head=self.rfile.read(2)
                if len(head)!=2:return
                opcode=head[0]&15;size=head[1]&127
                if size==126:size=struct.unpack('!H',self.rfile.read(2))[0]
                elif size==127:size=struct.unpack('!Q',self.rfile.read(8))[0]
                if size>65536:return
                mask=self.rfile.read(4) if head[1]&128 else b''
                payload=self.rfile.read(size)
                if len(payload)!=size:return
                if mask:payload=bytes(v^mask[i%4] for i,v in enumerate(payload))
                if opcode==8:return
                if opcode==9:send(payload,10);continue
                if opcode!=2 or not payload:continue
                channel,data=payload[0],payload[1:]
                with lock:
                    with (state/'shell-events.jsonl').open('a') as stream:stream.write(json.dumps(dict(channel=channel,bytes=list(data)))+'\n')
                if channel==4:continue
                if channel!=0 or mode=="no-echo":continue
                for value in data:
                    if not tty:
                        if value==10:
                            text=bytes(line);line.clear()
                            if text:send(b'\x01echo: '+text+b'\n')
                        elif value>=32:line.append(value)
                        continue
                    if value==4:
                        # 'stubborn' never confirms its exit: end of input is ignored.
                        if mode=='stubborn':continue
                        finish(0);return
                    if value==3:line.clear();send(b'\x01^C\r\nfixture $ ');continue
                    if value in (10,13):
                        text=bytes(line);line.clear();send(b'\x01\r\n')
                        if text==b'exit 7':finish(7);return
                        if text==b'unicode':
                            for part in '中文 e\u0301 🙂'.encode():send(bytes([1,part]))
                            send(b'\x01\r\n')
                        elif text==b'alternate':
                            send(b'\x01\x1b[?1049h\x1b[2J\x1b[Halternate screen\x1b[?1049l')
                        elif text:send(b'\x01echo: '+text+b'\r\n')
                        send(b'\x01fixture $ ')
                    elif value in (8,127):
                        if line:line.pop();send(b'\x01\b \b')
                    else:line.append(value);send(bytes([1,value]))
        except (BrokenPipeError,ConnectionResetError,ssl.SSLError,OSError):pass
        finally:
            with lock:
                with (state/'shell-events.jsonl').open('a') as stream:stream.write(json.dumps(dict(channel=-1,bytes=[]))+'\n')
    def forward(self,query):
        # Owned port-forward peer: announces the port on both channels, then
        # echoes every data frame. It connects to nothing.
        if self.headers.get('Upgrade','').lower()!='websocket': return self.respond(400,status(400,'BadRequest'))
        key=self.headers['Sec-WebSocket-Key']
        offered=[p.strip() for p in self.headers.get('Sec-WebSocket-Protocol','').split(',') if p.strip()]
        protocol=next((p for p in offered if p.startswith('v5.')),offered[0] if offered else 'v4.channel.k8s.io')
        self.protocol_version='HTTP/1.1'
        self.send_response(101);self.send_header('Upgrade','websocket');self.send_header('Connection','Upgrade')
        self.send_header('Sec-WebSocket-Accept',base64.b64encode(hashlib.sha1((key+'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode()).digest()).decode())
        self.send_header('Sec-WebSocket-Protocol',protocol);self.end_headers();self.wfile.flush()
        self.close_connection=True
        def send(payload,opcode=2):
            n=len(payload)
            header=bytes([128|opcode,n]) if n<126 else bytes([128|opcode,126])+struct.pack('!H',n)
            self.wfile.write(header+payload);self.wfile.flush()
        port=int(query.get('ports',['80'])[0])
        with lock:
            with (state/'forward-events.jsonl').open('a') as stream:stream.write(json.dumps(dict(event='open',port=port))+'\n')
        try:
            send(bytes([0])+struct.pack('<H',port));send(bytes([1])+struct.pack('<H',port))
            while True:
                head=self.rfile.read(2)
                if len(head)!=2:return
                opcode=head[0]&15;size=head[1]&127
                if size==126:size=struct.unpack('!H',self.rfile.read(2))[0]
                elif size==127:size=struct.unpack('!Q',self.rfile.read(8))[0]
                if size>65536:return
                mask=self.rfile.read(4) if head[1]&128 else b''
                payload=self.rfile.read(size)
                if len(payload)!=size:return
                if mask:payload=bytes(v^mask[i%4] for i,v in enumerate(payload))
                if opcode==8:return
                if opcode==9:send(payload,10);continue
                if opcode==2 and payload[:1]==b'\x00' and len(payload)>1:send(payload)
        except (BrokenPipeError,ConnectionResetError,ssl.SSLError,OSError):pass
    def prometheus(self,path,query):
        # Owned Prometheus peer behind the API service proxy. Values follow
        # prometheus.json: cpu and memory scaled by step (1x, 2x, 3x for 30s,
        # 2m, 5m), rising to the last sample with a 1.64x peak in the middle;
        # `delay` holds answers by step, `fail` answers 503.
        control=json.loads((state/'prometheus.json').read_text())
        service=dict(apiVersion='v1',kind='Service',metadata=dict(name='prometheus-operated',namespace='monitoring',uid='owned-prometheus-uid',resourceVersion='p1'),spec=dict(ports=[dict(name='grpc',port=10901,protocol='TCP'),dict(name='web',port=9090,protocol='TCP')]))
        base='/api/v1/namespaces/monitoring/services'
        if path==base: return self.respond(200,listing('ServiceList',[service]))
        if path==base+'/prometheus-operated': return self.respond(200,service)
        if path!=base+'/http:prometheus-operated:web/proxy/api/v1/query_range': return self.respond(404,status(404,'NotFound'))
        expression=query.get('query',[''])[0]; step=int(query.get('step',['30'])[0]); start=int(query.get('start',['0'])[0]); end=int(query.get('end',['0'])[0])
        delay=control.get('delay',{}).get(str(step))
        if delay: time.sleep(delay)
        if control.get('fail'): return self.respond(503,status(503,'ServiceUnavailable'))
        if expression=='vector(1)': values=[[end,'1']]
        else:
            value=(control['cpu'] if 'container_cpu_usage_seconds_total' in expression else control['memory'])*{30:1,120:2,300:3}.get(step,1)
            count=max(1,min(400,(end-start)//step+1)); values=[]
            for i in range(count):
                values.append([start+i*step,repr(value*1.64 if i==count//2 else value*(0.5+0.5*i/max(count-1,1)))])
        return self.respond(200,dict(status='success',data=dict(resultType='matrix',result=[dict(metric={},values=values)])))
    def respond(self,code,value):
        payload=json.dumps(value).encode()
        self.send_response(code); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(payload))); self.end_headers()
        try: self.wfile.write(payload)
        except (BrokenPipeError,ConnectionResetError,ssl.SSLError): pass
    def record(self,body=None):
        with lock:
            with (state/'requests.jsonl').open('a') as stream: stream.write(json.dumps(dict(method=self.command,path=self.path,body=body,auth=self.headers.get('Authorization')))+'\n')
    # Workload logs: the legacy Deployment owned-legacy-resource owns its
    # Pods through ReplicaSet owned-legacy-resource-6f9c7b; a Pod may name
    # another owner (a StatefulSet, DaemonSet or Job) instead. A stray Pod
    # with the same labels and no owner must never be streamed. With
    # "restarts" a Pod's stream ends shortly that many times, each request
    # serving its earlier lines again and three more (a container restart);
    # with "endless" every stream ends shortly with the same lines.
    def workload(self,path,query):
        w=json.loads((state/'workload-logs.json').read_text())
        base='/apis/apps/v1/namespaces/test'
        rs=dict(apiVersion='apps/v1',kind='ReplicaSet',metadata=dict(name='owned-legacy-resource-6f9c7b',namespace='test',uid='owned-workload-rs',ownerReferences=[dict(apiVersion='apps/v1',kind='Deployment',name='owned-legacy-resource',uid='owned-legacy-Deployment',controller=True)]),spec=dict(selector=dict(matchLabels=dict(app='owned'))))
        def pod(p,owned=True):
            meta=dict(name=p['name'],namespace='test',uid=p['uid'],labels=dict(app='owned'),resourceVersion='workload-rv')
            if owned: meta['ownerReferences']=[p.get('owner') or dict(apiVersion='apps/v1',kind='ReplicaSet',name='owned-legacy-resource-6f9c7b',uid='owned-workload-rs',controller=True)]
            ready=p.get('ready',True)
            return dict(apiVersion='v1',kind='Pod',metadata=meta,spec=dict(containers=[dict(name='app',image='fixture:owned'),dict(name='proxy',image='fixture:owned')]),
                status=dict(phase='Running' if ready else 'Pending',conditions=[dict(type='Ready',status='True' if ready else 'False')]))
        pods=[pod(p) for p in w['pods']]+[pod(dict(name='owned-legacy-resource-stray',uid='owned-stray-pod'),owned=False)]
        # Workload Events (owned-events.json): Events by involvedObject.uid
        # only; `denied` UIDs answer 403 and `delay` holds a UID's answer. A
        # ReplicaSet with the same labels but another owner is listed too.
        if (state/'owned-events.json').exists():
            e=json.loads((state/'owned-events.json').read_text())
            if path=='/apis/apps/v1':
                self.respond(200,dict(groupVersion='apps/v1',resources=[resource('deployments','Deployment',True,['get','list','watch']),resource('replicasets','ReplicaSet',True,['get','list'])])); return True
            if path==base+'/replicasets' and query.get('watch')!=['true']:
                foreign=copy.deepcopy(rs); foreign['metadata'].update(name='owned-legacy-resource-foreign',uid='owned-foreign-rs',ownerReferences=[dict(apiVersion='apps/v1',kind='Deployment',name='other',uid='other-deployment',controller=True)])
                self.respond(200,listing('ReplicaSetList',[rs,foreign])); return True
            if path=='/api/v1/namespaces/test/events' and query.get('watch')!=['true']:
                uid=next((pair.split('=',1)[1] for pair in query.get('fieldSelector',[''])[0].split(',') if pair.startswith('involvedObject.uid=')),None)
                if uid is None: self.respond(400,status(400,'BadRequest')); return True
                time.sleep(float(e.get('delay',{}).get(uid,0)))
                if uid in e.get('denied',[]): self.respond(403,status(403,'Forbidden')); return True
                self.respond(200,listing('EventList',[i for i in e['events'] if i['involvedObject']['uid']==uid])); return True
        if path==base+'/deployments/owned-legacy-resource':
            self.respond(200,dict(apiVersion='apps/v1',kind='Deployment',metadata=dict(name='owned-legacy-resource',namespace='test',uid='owned-legacy-Deployment',resourceVersion='legacy-rv'),spec=dict(selector=dict(matchLabels=dict(app='owned')),template=dict(metadata=dict(labels=dict(app='owned')),spec=dict(containers=[dict(name='app',image='fixture:owned')])))))
            return True
        if path==base+'/replicasets/owned-legacy-resource-6f9c7b':
            self.respond(200,rs); return True
        if path=='/api/v1/namespaces/test/pods' and query.get('labelSelector') and query.get('watch')!=['true']:
            time.sleep(float(w.get('delay',0)))
            self.respond(200,listing('PodList',pods)); return True
        for index,item in enumerate(pods):
            name=item['metadata']['name']; prefix='/api/v1/namespaces/test/pods/'+name
            if path==prefix:
                self.respond(200,item); return True
            if path==prefix+'/log':
                short=name.rsplit('-',1)[1]; container=query.get('container',['app'])[0]
                with lock:
                    served=state/('log-count-'+name); n=int(served.read_text()) if served.exists() else 0; served.write_text(str(n+1))
                restarts=int(w.get('restarts',0)); hold=float(w.get('hold',20))
                if w.get('endless') or n<restarts: hold=0.3
                count=int(w.get('lines',3))*(min(n,restarts)+1)
                lines=''.join(f'2026-11-18T01:42:{2*k+index%2:02d}.{index:03d}Z INFO {container} request {k} from {short}\n' for k in range(count)).encode()
                self.protocol_version='HTTP/1.1';self.close_connection=True
                self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Transfer-Encoding','chunked');self.send_header('Connection','close');self.end_headers()
                try:
                    self.wfile.write(f'{len(lines):x}\r\n'.encode()+lines+b'\r\n');self.wfile.flush()
                    end=time.monotonic()+hold
                    while time.monotonic()<end: time.sleep(0.1)
                    self.wfile.write(b'0\r\n\r\n');self.wfile.flush()
                except (BrokenPipeError,ConnectionResetError,ssl.SSLError):pass
                return True
        return False
    def do_GET(self):
        global widget, secret
        secret_override=state/'secret-override.json'
        if secret_override.exists(): secret=json.loads(secret_override.read_text()); secret_override.unlink()
        self.record()
        # Bearer tokens the API rejects (401), as for expired AWS keys.
        rejected=state/'reject-tokens.json'
        if rejected.exists() and (self.headers.get('Authorization') or '').removeprefix('Bearer ') in json.loads(rejected.read_text()):
            return self.respond(401,dict(kind='Status',apiVersion='v1',status='Failure',reason='Unauthorized',code=401))
        path=urlsplit(self.path).path; query=parse_qs(urlsplit(self.path).query)
        if (state/'helm-fixture').exists() and path=='/apis/apps/v1':
            return self.respond(200,dict(groupVersion='apps/v1',resources=[resource('deployments','Deployment',True)]))
        if path.startswith('/api/v1/namespaces/monitoring/services') and (state/'prometheus.json').exists(): return self.prometheus(path,query)
        if (state/'usability-events.json').exists():
            if path=='/apis/events.k8s.io/v1': return self.respond(200,dict(groupVersion='events.k8s.io/v1',resources=[resource('events','Event',True,['get','list'])]))
            if path.endswith('/events') and query.get('watch')!=['true']:
                items=json.loads((state/'usability-events.json').read_text())
                if path.startswith('/apis/events.k8s.io/'):
                    items=[dict(apiVersion='events.k8s.io/v1',kind='Event',metadata=e['metadata'],regarding=e['involvedObject'],eventTime=e['lastTimestamp'],reason=e['reason'],note=e['message'],type=e['type']) for e in items]
                return self.respond(200,listing('EventList',items))
        if (state/'workload-logs.json').exists() and self.workload(path,query): return
        if path in ('/api/v1/namespaces/test/pods/owned-legacy-resource/exec','/api/v1/namespaces/test/pods/owned-legacy-resource/attach') and (state/'pod-shell.json').exists():return self.shell(query)
        if path=='/api/v1/namespaces/test/pods/owned-legacy-resource/portforward' and (state/'pod-forward.json').exists():return self.forward(query)
        if (path in ('/api/v1/pods','/api/v1/namespaces/test/pods') and
                'PartialObjectMetadataList' in self.headers.get('Accept','') and (state/'related-pods.json').exists()):
            pods=json.loads((state/'related-pods.json').read_text())
            return self.respond(200,dict(apiVersion='meta.k8s.io/v1',kind='PartialObjectMetadataList',metadata={},
                items=[dict(apiVersion='meta.k8s.io/v1',kind='PartialObjectMetadata',metadata=p['metadata']) for p in pods]))
        # Gate the list watch and the independent metrics response on observed UI states.
        stages=state/'overview-responses.json'
        if stages.exists() and path.endswith('/pods'):
            metrics=path.startswith('/apis/metrics.k8s.io/')
            if metrics or query.get('watch')==['true']:
                stage=json.loads(stages.read_text())
                while stage['step'] < (2 if metrics else 1):
                    time.sleep(0.01)
                    stage=json.loads(stages.read_text())
                if metrics and stage['status']!=200:
                    return self.respond(stage['status'],status(stage['status'],'Forbidden' if stage['status']==403 else 'InternalError'))
        if path.startswith('/apis/metrics.k8s.io/v1beta1/') and (state/'metrics-denied.json').exists(): return self.respond(403,status(403,'Forbidden'))
        if path=='/apis/metrics.k8s.io/v1beta1/nodes' and (state/'node-metrics.json').exists():
            samples=json.loads((state/'node-metrics.json').read_text())
            for sample in samples: sample['timestamp']=time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime())
            return self.respond(200,dict(apiVersion='metrics.k8s.io/v1beta1',kind='NodeMetricsList',metadata={},items=samples))
        if path.startswith('/apis/metrics.k8s.io/v1beta1/') and path.endswith('/pods') and (state/'metrics.json').exists():
            samples=json.loads((state/'metrics.json').read_text())
            if '/namespaces/' in path:
                namespace=path.split('/namespaces/',1)[1].split('/',1)[0]
                samples=[s for s in samples if s['metadata']['namespace']==namespace]
            for sample in samples: sample['timestamp']=time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime())
            return self.respond(200,dict(apiVersion='metrics.k8s.io/v1beta1',kind='PodMetricsList',metadata={},items=samples))
        if path=='/api/v1/namespaces/test/pods/owned-legacy-resource/log' and (state/'legacy-lists.json').exists() and (state/'busy-logs').exists():
            # A busy container: about 1000 lines a second for the given seconds.
            container=query.get('container',['app'])[0]
            self.protocol_version='HTTP/1.1';self.close_connection=True
            self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Transfer-Encoding','chunked');self.send_header('Connection','close');self.end_headers()
            try:
                end=time.monotonic()+float(json.loads((state/'busy-logs').read_text())); i=0
                while time.monotonic()<end:
                    batch=''.join(f'2026-11-17T00:00:00Z INFO {container} busy line {i+j}\n' for j in range(20)).encode(); i+=20
                    self.wfile.write(f'{len(batch):x}\r\n'.encode()+batch+b'\r\n');self.wfile.flush();time.sleep(0.02)
                self.wfile.write(b'0\r\n\r\n');self.wfile.flush()
            except (BrokenPipeError,ConnectionResetError,ssl.SSLError):pass
            return
        extra=state/'legacy-extra-pods.json'
        if extra.exists() and path.startswith('/api/v1/namespaces/test/pods/'):
            # More listed Pods, each with its own object and log line.
            parts=path.split('/'); name=parts[6] if len(parts)>6 else ''
            if name in json.loads(extra.read_text()):
                if len(parts)==7: return self.respond(200,dict(apiVersion='v1',kind='Pod',metadata=dict(name=name,namespace='test',uid='owned-extra-'+name,resourceVersion='legacy-rv'),spec=dict(containers=[dict(name='app',image='fixture:owned')]),status=dict(phase='Running')))
                if parts[7:]==['log']:
                    payload=f'2026-11-14T00:00:00Z INFO {name} current log fixture\n'.encode()
                    self.send_response(200); self.send_header('Content-Type','text/plain'); self.send_header('Content-Length',str(len(payload))); self.end_headers(); self.wfile.write(payload); return
        if path=='/api/v1/namespaces/test/pods/owned-legacy-resource/log' and (state/'legacy-lists.json').exists():
            payload=b'2026-11-14T00:00:00Z INFO owned current log fixture\n'
            self.send_response(200); self.send_header('Content-Type','text/plain'); self.send_header('Content-Length',str(len(payload))); self.end_headers(); self.wfile.write(payload); return
        created=state/'created-widget.json'
        if created.exists() and path=='/apis/sample.io/v1/namespaces/test/widgets/'+json.loads(created.read_text())['metadata']['name']: return self.respond(200,json.loads(created.read_text()))
        with lock:
            override=state/'widget-override.json'
            if override.exists(): widget=json.loads(override.read_text()); override.unlink()
            current=copy.deepcopy(widget)
        operation=state/'operations-deployment.json'
        if operation.exists():
            deploy=json.loads(operation.read_text()); base='/apis/apps/v1/namespaces/test/deployments/owned-operation'
            if path=='/apis/apps/v1': return self.respond(200,dict(groupVersion='apps/v1',resources=[resource('deployments','Deployment',True,['get','list','patch','delete']),resource('deployments/scale','Scale',True,['get','update'])]))
            if path in ('/apis/apps/v1/deployments','/apis/apps/v1/namespaces/test/deployments') and query.get('watch')!=['true']: return self.respond(200,listing('DeploymentList',[deploy]))
            if path==base:return self.respond(200,deploy)
            if path==base+'/scale':return self.respond(200,dict(apiVersion='autoscaling/v1',kind='Scale',metadata=deploy['metadata'],spec=dict(replicas=deploy['spec']['replicas']),status=dict(replicas=deploy['spec']['replicas'])))
        legacy_object=state/'legacy-object.json'
        if legacy_object.exists():
            item=json.loads(legacy_object.read_text()); plural='pods' if item['kind']=='Pod' else 'deployments'
            if path.endswith('/'+plural+'/owned-legacy-resource'):
                # legacy-object-fail.json fails this read (503); lists still answer.
                if (state/'legacy-object-fail.json').exists(): return self.respond(503,status(503,'ServiceUnavailable'))
                return self.respond(200,item)
        if '/replicasets/' in path and (state/'related-rs.json').exists():
            name=path.rsplit('/',1)[1]
            for item in json.loads((state/'related-rs.json').read_text()):
                if item['metadata']['name']==name: return self.respond(200,item)
            return self.respond(404,status(404,'NotFound'))
        if (state/'cronjob.json').exists():
            cron=json.loads((state/'cronjob.json').read_text())
            if path=='/apis/batch/v1': return self.respond(200,dict(groupVersion='batch/v1',resources=[resource('cronjobs','CronJob',True,['get','list','watch','patch']),resource('jobs','Job',True,['get','list','watch','create'])]))
            if path in ('/apis/batch/v1/cronjobs','/apis/batch/v1/namespaces/test/cronjobs') and query.get('watch')!=['true']: return self.respond(200,listing('CronJobList',[cron]))
            if path=='/apis/batch/v1/namespaces/test/cronjobs/'+cron['metadata']['name']: return self.respond(200,cron)
        if (state/'hpa.json').exists():
            # HorizontalPodAutoscalers in autoscaling/v2 (preferred) and v1;
            # only v2 lists them.
            hpas=json.loads((state/'hpa.json').read_text())
            if path in ('/apis/autoscaling/v2','/apis/autoscaling/v1'): return self.respond(200,dict(groupVersion=path[6:],resources=[resource('horizontalpodautoscalers','HorizontalPodAutoscaler',True,['get','list','watch'])]))
            if path=='/apis/autoscaling/v2/horizontalpodautoscalers' and query.get('watch')!=['true']: return self.respond(200,listing('HorizontalPodAutoscalerList',hpas))
            if path.startswith('/apis/autoscaling/v2/namespaces/') and query.get('watch')!=['true']:
                namespace,rest=path.split('/namespaces/',1)[1].split('/',1)
                if rest=='horizontalpodautoscalers': return self.respond(200,listing('HorizontalPodAutoscalerList',[h for h in hpas if h['metadata']['namespace']==namespace]))
                for item in hpas:
                    if rest=='horizontalpodautoscalers/'+item['metadata']['name'] and item['metadata']['namespace']==namespace: return self.respond(200,item)
        for plural,kind,filename in [('replicasets','ReplicaSet','related-rs.json'),('pods','Pod','related-pods.json')]:
            if path.endswith('/'+plural) and (state/filename).exists() and query.get('watch')!=['true']:
                return self.respond(200,listing(kind+'List',json.loads((state/filename).read_text())))
        legacy=(state/'legacy-lists.json').exists() and (path.endswith('/pods') or path.endswith('/deployments'))
        widget_watch=path.endswith('/widgets') and query.get('watch')==['true'] and (state/'widget-watch.json').exists()
        if legacy or widget_watch:
            namespace=path.split('/namespaces/',1)[1].split('/',1)[0] if '/namespaces/' in path else 'test'
            if namespace=='denied': return self.respond(403,status(403,'Forbidden'))
            if query.get('watch')==['true']:
                if namespace=='watch-only': return self.respond(403,status(403,'Forbidden'))
                # A finite watch must end with valid HTTP framing. Abrupt TLS
                # EOF is an actual transport error, not a normal watch expiry.
                self.protocol_version='HTTP/1.1';self.close_connection=True
                self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Transfer-Encoding','chunked');self.send_header('Connection','close');self.end_headers()
                if widget_watch: api,kind,rv='sample.io/v1','Widget','opaque-list-version'
                elif path.endswith('/pods'): api,kind,rv='v1','Pod','legacy-rv'
                else: api,kind,rv='apps/v1','Deployment','legacy-rv'
                bookmark=json.dumps(dict(type='BOOKMARK',object=dict(apiVersion=api,kind=kind,metadata=dict(resourceVersion=rv)))).encode()+b'\n'
                try:
                    self.wfile.write(f'{len(bookmark):x}\r\n'.encode()+bookmark+b'\r\n');self.wfile.flush()
                    # legacy-watch.json: objects sent as MODIFIED, in order, as the list grows.
                    feed=state/'legacy-watch.json';sent=0;end=time.monotonic()+(25 if widget_watch else 15)
                    while time.monotonic()<end:
                        events=json.loads(feed.read_text()) if path.endswith('/pods') and feed.exists() else []
                        for item in events[sent:]:
                            event=json.dumps(dict(type='MODIFIED',object=item)).encode()+b'\n'
                            self.wfile.write(f'{len(event):x}\r\n'.encode()+event+b'\r\n');self.wfile.flush()
                        sent=max(sent,len(events));time.sleep(0.02)
                    self.wfile.write(b'0\r\n\r\n');self.wfile.flush()
                except (BrokenPipeError,ConnectionResetError,ssl.SSLError):pass
                return
            kind='Pod' if path.endswith('/pods') else 'Deployment'
            item=dict(apiVersion='v1' if kind=='Pod' else 'apps/v1',kind=kind,metadata=dict(name='owned-legacy-resource',namespace=namespace,uid='owned-legacy-'+kind,resourceVersion='legacy-rv'),spec=dict(containers=[dict(name='app',image='fixture:owned')]) if kind=='Pod' else dict(selector=dict(matchLabels=dict(app='owned')),template=dict(metadata=dict(labels=dict(app='owned')),spec=dict(containers=[dict(name='app',image='fixture:owned')]))),status=dict(phase='Running') if kind=='Pod' else dict(replicas=1,readyReplicas=1,observedGeneration=1))
            if legacy_object.exists() and json.loads(legacy_object.read_text())['kind']==kind: item=json.loads(legacy_object.read_text())
            if (state/'list-delay.json').exists(): time.sleep(float(json.loads((state/'list-delay.json').read_text())))
            items=[item]
            if kind=='Pod' and namespace=='test' and extra.exists():
                for name in json.loads(extra.read_text()):
                    other=copy.deepcopy(item); other['metadata']['name']=name; other['metadata']['uid']='owned-extra-'+name; items.append(other)
            return self.respond(200,listing(kind+'List',[] if namespace=='watch-only' else items))
        if query.get('watch')==['true']: return self.respond(403,status(403,'Forbidden'))
        if path=='/api': return self.respond(200,dict(versions=['v1']))
        if path=='/apis/authentication.k8s.io/v1' and (state/'identity.json').exists():
            return self.respond(200,dict(groupVersion='authentication.k8s.io/v1',resources=[resource('selfsubjectreviews','SelfSubjectReview',False,['create'])]))
        if path=='/version' and (state/'identity.json').exists():
            return self.respond(200,dict(major='1',minor='33',gitVersion='v1.33.1',gitCommit='test',gitTreeState='clean',buildDate='2026-01-01T00:00:00Z',goVersion='go1.25',compiler='gc',platform='linux/arm64'))
        if path=='/apis':
            groups=[dict(name='sample.io',preferredVersion=dict(groupVersion='sample.io/v1',version='v1'),versions=[dict(groupVersion='sample.io/v1',version='v1')])]
            if (state/'identity.json').exists():
                version=dict(groupVersion='authentication.k8s.io/v1',version='v1')
                groups.append(dict(name='authentication.k8s.io',preferredVersion=version,versions=[version]))
            if (state/'operations-deployment.json').exists():groups.append(dict(name='apps',preferredVersion=dict(groupVersion='apps/v1',version='v1'),versions=[dict(groupVersion='apps/v1',version='v1')]))
            if (state/'usability-events.json').exists():groups.append(dict(name='events.k8s.io',preferredVersion=dict(groupVersion='events.k8s.io/v1',version='v1'),versions=[dict(groupVersion='events.k8s.io/v1',version='v1')]))
            if (state/'cronjob.json').exists():groups.append(dict(name='batch',preferredVersion=dict(groupVersion='batch/v1',version='v1'),versions=[dict(groupVersion='batch/v1',version='v1')]))
            if (state/'hpa.json').exists():groups.append(dict(name='autoscaling',preferredVersion=dict(groupVersion='autoscaling/v2',version='v2'),versions=[dict(groupVersion='autoscaling/v2',version='v2'),dict(groupVersion='autoscaling/v1',version='v1')]))
            if (state/'workload-set.json').exists():groups.append(dict(name='apps',preferredVersion=dict(groupVersion='apps/v1',version='v1'),versions=[dict(groupVersion='apps/v1',version='v1')]))
            if (state/'owned-events.json').exists():groups.append(dict(name='apps',preferredVersion=dict(groupVersion='apps/v1',version='v1'),versions=[dict(groupVersion='apps/v1',version='v1')]))
            if (state/'crd-object.json').exists():groups.append(dict(name='apiextensions.k8s.io',preferredVersion=dict(groupVersion='apiextensions.k8s.io/v1',version='v1'),versions=[dict(groupVersion='apiextensions.k8s.io/v1',version='v1')]))
            if (state/'argo-app.json').exists():groups.append(dict(name='argoproj.io',preferredVersion=dict(groupVersion='argoproj.io/v1alpha1',version='v1alpha1'),versions=[dict(groupVersion='argoproj.io/v1alpha1',version='v1alpha1')]))
            if (state/'flux-ks.json').exists():groups.append(dict(name='kustomize.toolkit.fluxcd.io',preferredVersion=dict(groupVersion='kustomize.toolkit.fluxcd.io/v1',version='v1'),versions=[dict(groupVersion='kustomize.toolkit.fluxcd.io/v1',version='v1')]))
            if (state/'networking.json').exists():
                for group in ('networking.k8s.io','discovery.k8s.io'):groups.append(dict(name=group,preferredVersion=dict(groupVersion=group+'/v1',version='v1'),versions=[dict(groupVersion=group+'/v1',version='v1')]))
            # ── Workloads groups
            if (state/'workloads-audit.json').exists():
                for group in ('apps','batch'):groups.append(dict(name=group,preferredVersion=dict(groupVersion=group+'/v1',version='v1'),versions=[dict(groupVersion=group+'/v1',version='v1')]))
            #
            # ── Configuration groups
            if (state/'configuration-audit.json').exists():
                for group,version in (('autoscaling','v2'),('policy','v1')):groups.append(dict(name=group,preferredVersion=dict(groupVersion=group+'/'+version,version=version),versions=[dict(groupVersion=group+'/'+version,version=version)]))
            #
            # ── Storage groups
            if (state/'storage-audit.json').exists():groups.append(dict(name='storage.k8s.io',preferredVersion=dict(groupVersion='storage.k8s.io/v1',version='v1'),versions=[dict(groupVersion='storage.k8s.io/v1',version='v1')]))
            #
            # ── Access control groups
            if (state/'access-audit.json').exists():groups.append(dict(name='rbac.authorization.k8s.io',preferredVersion=dict(groupVersion='rbac.authorization.k8s.io/v1',version='v1'),versions=[dict(groupVersion='rbac.authorization.k8s.io/v1',version='v1')]))
            #
            # ── Cluster groups
            if (state/'cluster-audit.json').exists():
                for group in ('scheduling.k8s.io','node.k8s.io','apiregistration.k8s.io','certificates.k8s.io'):groups.append(dict(name=group,preferredVersion=dict(groupVersion=group+'/v1',version='v1'),versions=[dict(groupVersion=group+'/v1',version='v1')]))
            #
            # ── Custom resources groups
            if (state/'custom-audit.json').exists():groups.append(dict(name='apiextensions.k8s.io',preferredVersion=dict(groupVersion='apiextensions.k8s.io/v1',version='v1'),versions=[dict(groupVersion='apiextensions.k8s.io/v1',version='v1')]))
            #
            return self.respond(200,dict(groups=groups))
        if path=='/apis/argoproj.io/v1alpha1' and (state/'argo-app.json').exists(): return self.respond(200,dict(groupVersion='argoproj.io/v1alpha1',resources=[resource('applications','Application',True,['get','list','watch','patch'])]))
        if path=='/apis/kustomize.toolkit.fluxcd.io/v1' and (state/'flux-ks.json').exists(): return self.respond(200,dict(groupVersion='kustomize.toolkit.fluxcd.io/v1',resources=[resource('kustomizations','Kustomization',True,['get','list','watch','patch'])]))
        if path in gitops_lists and (state/gitops_lists[path][0]).exists(): return self.respond(200,listing(gitops_lists[path][1],[json.loads((state/gitops_lists[path][0]).read_text())]))
        if path in gitops_routes and (state/gitops_routes[path]).exists(): return self.respond(200,json.loads((state/gitops_routes[path]).read_text()))
        if (state/'workload-set.json').exists():
            workload=json.loads((state/'workload-set.json').read_text())
            if path=='/apis/apps/v1':return self.respond(200,dict(groupVersion='apps/v1',resources=[resource('statefulsets','StatefulSet',True,['get','list','watch'])]))
            if path in ('/apis/apps/v1/statefulsets','/apis/apps/v1/namespaces/test/statefulsets'):return self.respond(200,listing('StatefulSetList',[workload]))
            if path=='/apis/apps/v1/namespaces/test/statefulsets/'+workload['metadata']['name']:return self.respond(200,workload)
        if (state/'crd-object.json').exists():
            crd=json.loads((state/'crd-object.json').read_text())
            if path=='/apis/apiextensions.k8s.io/v1':return self.respond(200,dict(groupVersion='apiextensions.k8s.io/v1',resources=[resource('customresourcedefinitions','CustomResourceDefinition',False)]))
            if path=='/apis/apiextensions.k8s.io/v1/customresourcedefinitions':return self.respond(200,listing('CustomResourceDefinitionList',[crd]))
            if path=='/apis/apiextensions.k8s.io/v1/customresourcedefinitions/'+crd['metadata']['name']:return self.respond(200,crd)
        # ── Workloads routes
        # Owned workload objects (workloads-audit.json: plural -> items), read-only.
        if (state/'workloads-audit.json').exists():
            owned=json.loads((state/'workloads-audit.json').read_text())
            kinds=[('/apis/apps/v1','replicasets','ReplicaSet'),('/apis/apps/v1','statefulsets','StatefulSet'),('/apis/apps/v1','daemonsets','DaemonSet'),('/apis/batch/v1','jobs','Job'),('/apis/batch/v1','cronjobs','CronJob')]
            for prefix in ('/apis/apps/v1','/apis/batch/v1'):
                if path==prefix: return self.respond(200,dict(groupVersion=prefix[6:],resources=[resource(plural,kind,True,['get','list']) for at,plural,kind in kinds if at==prefix]))
            for prefix,plural,kind in kinds:
                items=owned.get(plural,[])
                if path in (prefix+'/'+plural,prefix+'/namespaces/test/'+plural): return self.respond(200,listing(kind+'List',items))
                for item in items:
                    if path==prefix+'/namespaces/'+item['metadata']['namespace']+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        #
        # Pod sources (pod-sources.json: plural -> items): a Pod and the
        # ConfigMaps, Secrets and claims it names, served by name; read-only.
        if (state/'pod-sources.json').exists():
            src=json.loads((state/'pod-sources.json').read_text())
            if path=='/api/v1': return self.respond(200,dict(groupVersion='v1',resources=[resource('namespaces','Namespace',False,['get','list']),resource('nodes','Node',False,['get','list','watch','patch']),resource('secrets','Secret',True),resource('services','Service',True),resource('pods','Pod',True),resource('events','Event',True,['get','list']),resource('configmaps','ConfigMap',True,['get','list']),resource('persistentvolumeclaims','PersistentVolumeClaim',True,['get','list'])]))
            for plural in ('pods','configmaps','secrets','persistentvolumeclaims'):
                for item in src.get(plural,[]):
                    if path=='/api/v1/namespaces/'+item['metadata']['namespace']+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        # ── Configuration routes
        # Owned configuration objects (configuration-audit.json: plural -> items), read-only.
        if (state/'configuration-audit.json').exists():
            conf=json.loads((state/'configuration-audit.json').read_text())
            if path=='/api/v1': return self.respond(200,dict(groupVersion='v1',resources=[resource('namespaces','Namespace',False,['get','list']),resource('nodes','Node',False,['get','list','watch','patch']),resource('secrets','Secret',True),resource('services','Service',True),resource('pods','Pod',True),resource('events','Event',True,['get','list']),resource('configmaps','ConfigMap',True,['get','list']),resource('resourcequotas','ResourceQuota',True,['get','list']),resource('limitranges','LimitRange',True,['get','list'])]))
            if path=='/apis/autoscaling/v2': return self.respond(200,dict(groupVersion='autoscaling/v2',resources=[resource('horizontalpodautoscalers','HorizontalPodAutoscaler',True,['get','list'])]))
            if path=='/apis/policy/v1': return self.respond(200,dict(groupVersion='policy/v1',resources=[resource('poddisruptionbudgets','PodDisruptionBudget',True,['get','list'])]))
            for prefix,plural,kind in [('/api/v1','configmaps','ConfigMap'),('/api/v1','resourcequotas','ResourceQuota'),('/api/v1','limitranges','LimitRange'),('/apis/autoscaling/v2','horizontalpodautoscalers','HorizontalPodAutoscaler'),('/apis/policy/v1','poddisruptionbudgets','PodDisruptionBudget')]:
                items=conf.get(plural,[])
                if path in (prefix+'/'+plural,prefix+'/namespaces/test/'+plural): return self.respond(200,listing(kind+'List',items))
                for item in items:
                    if path==prefix+'/namespaces/'+item['metadata']['namespace']+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        #
        # ── Storage routes
        # Owned storage objects (storage-audit.json: plural -> items), read-only.
        if (state/'storage-audit.json').exists():
            st=json.loads((state/'storage-audit.json').read_text())
            if path=='/api/v1': return self.respond(200,dict(groupVersion='v1',resources=[resource('namespaces','Namespace',False,['get','list']),resource('nodes','Node',False,['get','list','watch','patch']),resource('secrets','Secret',True),resource('services','Service',True),resource('pods','Pod',True),resource('events','Event',True,['get','list']),resource('persistentvolumeclaims','PersistentVolumeClaim',True,['get','list']),resource('persistentvolumes','PersistentVolume',False,['get','list'])]))
            if path=='/apis/storage.k8s.io/v1': return self.respond(200,dict(groupVersion='storage.k8s.io/v1',resources=[resource('storageclasses','StorageClass',False,['get','list']),resource('volumeattachments','VolumeAttachment',False,['get','list']),resource('csidrivers','CSIDriver',False,['get','list']),resource('csinodes','CSINode',False,['get','list'])]))
            for prefix,plural,kind,namespaced in [('/api/v1','persistentvolumeclaims','PersistentVolumeClaim',True),('/api/v1','persistentvolumes','PersistentVolume',False),('/apis/storage.k8s.io/v1','storageclasses','StorageClass',False),('/apis/storage.k8s.io/v1','volumeattachments','VolumeAttachment',False),('/apis/storage.k8s.io/v1','csidrivers','CSIDriver',False),('/apis/storage.k8s.io/v1','csinodes','CSINode',False)]:
                items=st.get(plural,[])
                if path in (prefix+'/'+plural,prefix+'/namespaces/test/'+plural): return self.respond(200,listing(kind+'List',items))
                for item in items:
                    scope='/namespaces/'+item['metadata']['namespace'] if namespaced else ''
                    if path==prefix+scope+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        #
        # ── Access control routes
        # Owned access-control objects (access-audit.json: plural -> items), read-only.
        if (state/'access-audit.json').exists():
            rbac=json.loads((state/'access-audit.json').read_text()); group='/apis/rbac.authorization.k8s.io/v1'
            if path=='/api/v1': return self.respond(200,dict(groupVersion='v1',resources=[resource('namespaces','Namespace',False,['get','list']),resource('nodes','Node',False,['get','list','watch','patch']),resource('secrets','Secret',True),resource('services','Service',True),resource('pods','Pod',True),resource('events','Event',True,['get','list']),resource('serviceaccounts','ServiceAccount',True,['get','list'])]))
            if path==group: return self.respond(200,dict(groupVersion='rbac.authorization.k8s.io/v1',resources=[resource('roles','Role',True,['get','list']),resource('rolebindings','RoleBinding',True,['get','list']),resource('clusterroles','ClusterRole',False,['get','list']),resource('clusterrolebindings','ClusterRoleBinding',False,['get','list'])]))
            for prefix,plural,kind,namespaced in [('/api/v1','serviceaccounts','ServiceAccount',True),(group,'roles','Role',True),(group,'rolebindings','RoleBinding',True),(group,'clusterroles','ClusterRole',False),(group,'clusterrolebindings','ClusterRoleBinding',False)]:
                items=rbac.get(plural,[])
                if path in (prefix+'/'+plural,prefix+'/namespaces/test/'+plural): return self.respond(200,listing(kind+'List',items))
                for item in items:
                    scope='/namespaces/'+item['metadata']['namespace'] if namespaced else ''
                    if path==prefix+scope+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        #
        # ── Cluster routes
        # Owned cluster objects (cluster-audit.json: plural -> items), read-only;
        # Events honour involvedObject field selectors.
        if (state/'cluster-audit.json').exists():
            cluster=json.loads((state/'cluster-audit.json').read_text())
            for group,plural,kind in (('scheduling.k8s.io','priorityclasses','PriorityClass'),('node.k8s.io','runtimeclasses','RuntimeClass'),('apiregistration.k8s.io','apiservices','APIService'),('certificates.k8s.io','certificatesigningrequests','CertificateSigningRequest')):
                if path=='/apis/'+group+'/v1': return self.respond(200,dict(groupVersion=group+'/v1',resources=[resource(plural,kind,False,['get','list'])]))
            for prefix,plural,kind,namespaced in [('/api/v1','nodes','Node',False),('/api/v1','namespaces','Namespace',False),('/api/v1','events','Event',True),('/apis/scheduling.k8s.io/v1','priorityclasses','PriorityClass',False),('/apis/node.k8s.io/v1','runtimeclasses','RuntimeClass',False),('/apis/apiregistration.k8s.io/v1','apiservices','APIService',False),('/apis/certificates.k8s.io/v1','certificatesigningrequests','CertificateSigningRequest',False)]:
                items=cluster.get(plural)
                if items is None: continue
                for pair in filter(None,query.get('fieldSelector',[''])[0].split(',')):
                    key,value=pair.split('=',1)
                    if key.startswith('involvedObject.'): items=[i for i in items if i.get('involvedObject',{}).get(key.split('.',1)[1])==value]
                if path in (prefix+'/'+plural,prefix+'/namespaces/test/'+plural): return self.respond(200,listing(kind+'List',items))
                for item in items:
                    scope='/namespaces/'+item['metadata']['namespace'] if namespaced else ''
                    if path==prefix+scope+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        #
        # ── Custom resources routes
        # custom-audit.json: a definition with printer columns, its Widgets and
        # their server tables (name -> columns, cells); read-only.
        if (state/'custom-audit.json').exists():
            audit=json.loads((state/'custom-audit.json').read_text()); crd=audit['crd']
            if path=='/apis/apiextensions.k8s.io/v1':return self.respond(200,dict(groupVersion='apiextensions.k8s.io/v1',resources=[resource('customresourcedefinitions','CustomResourceDefinition',False,['get','list'])]))
            if path=='/apis/apiextensions.k8s.io/v1/customresourcedefinitions':return self.respond(200,listing('CustomResourceDefinitionList',[crd]))
            if path=='/apis/apiextensions.k8s.io/v1/customresourcedefinitions/'+crd['metadata']['name']:return self.respond(200,crd)
            if path in ('/apis/sample.io/v1/widgets','/apis/sample.io/v1/namespaces/test/widgets'):return self.respond(200,listing('WidgetList',audit['widgets']))
            for item in audit['widgets']:
                if path=='/apis/sample.io/v1/namespaces/test/widgets/'+item['metadata']['name']:
                    table=audit['tables'].get(item['metadata']['name'])
                    if table and query.get('includeObject')==['Object']:return self.respond(200,dict(apiVersion='meta.k8s.io/v1',kind='Table',columnDefinitions=table['columns'],rows=[dict(cells=table['cells'],object=item)]))
                    return self.respond(200,item)
        #
        if path=='/api/v1': return self.respond(200,dict(groupVersion='v1',resources=[resource('namespaces','Namespace',False,['get','list']),resource('nodes','Node',False,['get','list','watch','patch']),resource('secrets','Secret',True),resource('services','Service',True),resource('pods','Pod',True),resource('events','Event',True,['get','list'])]))
        if path=='/apis/sample.io/v1': return self.respond(200,dict(groupVersion='sample.io/v1',resources=[resource('widgets','Widget',True,['get','list','watch','update','create'])]))
        if path=='/api/v1/namespaces': return self.respond(200,listing('NamespaceList',[dict(apiVersion='v1',kind='Namespace',metadata=dict(name='test',uid='owned-namespace-uid',resourceVersion='ns-rv'))]))
        served_node=json.loads((state/'node-object.json').read_text()) if (state/'node-object.json').exists() else node
        if path=='/api/v1/nodes': return self.respond(200,listing('NodeList',[served_node]))
        if path=='/api/v1/nodes/owned-node': return self.respond(200,served_node)
        if path=='/api/v1/pods' and (state/'node-pods.json').exists():return self.respond(200,listing('PodList',json.loads((state/'node-pods.json').read_text())))
        if (state/'node-pods.json').exists() and path.startswith('/api/v1/namespaces/') and '/pods/' in path:
            namespace,name=path.split('/namespaces/',1)[1].split('/pods/',1)
            for item in json.loads((state/'node-pods.json').read_text()):
                if item['metadata']['namespace']==namespace and item['metadata']['name']==name: return self.respond(200,item)
            return self.respond(404,status(404,'NotFound'))
        # Owned networking objects (networking.json: plural -> items), read-only;
        # EndpointSlices honour a single key=value label selector.
        if (state/'networking.json').exists():
            net=json.loads((state/'networking.json').read_text())
            if path=='/apis/networking.k8s.io/v1': return self.respond(200,dict(groupVersion='networking.k8s.io/v1',resources=[resource('ingresses','Ingress',True,['get','list']),resource('networkpolicies','NetworkPolicy',True,['get','list']),resource('ingressclasses','IngressClass',False,['get','list'])]))
            if path=='/apis/discovery.k8s.io/v1': return self.respond(200,dict(groupVersion='discovery.k8s.io/v1',resources=[resource('endpointslices','EndpointSlice',True,['get','list'])]))
            for prefix,plural,kind,namespaced in [('/apis/networking.k8s.io/v1','ingresses','Ingress',True),('/apis/networking.k8s.io/v1','networkpolicies','NetworkPolicy',True),('/apis/networking.k8s.io/v1','ingressclasses','IngressClass',False),('/apis/discovery.k8s.io/v1','endpointslices','EndpointSlice',True),('/api/v1','services','Service',True)]:
                items=net.get(plural)
                if items is None: continue
                selector=query.get('labelSelector',[''])[0]
                if selector:
                    key,value=selector.split('=',1)
                    items=[i for i in items if i['metadata'].get('labels',{}).get(key)==value]
                if path in (prefix+'/'+plural,prefix+'/namespaces/test/'+plural): return self.respond(200,listing(kind+'List',items))
                for item in items:
                    scope='/namespaces/'+item['metadata']['namespace'] if namespaced else ''
                    if path==prefix+scope+'/'+plural+'/'+item['metadata']['name']: return self.respond(200,item)
        service=dict(apiVersion='v1',kind='Service',metadata=dict(name='web-service',namespace='test',uid='owned-service-uid',resourceVersion='rv'),spec=dict(type='ClusterIP',clusterIP='10.0.0.8',selector=dict(app='web'),ports=[dict(name='web',port=80,targetPort='http',protocol='TCP')]))
        if path in ('/api/v1/services','/api/v1/namespaces/test/services'):
            if (state/'list-delay.json').exists(): time.sleep(float(json.loads((state/'list-delay.json').read_text())))
            return self.respond(200,listing('ServiceList',[service]))
        if path=='/api/v1/namespaces/test/services/web-service': return self.respond(200,service)
        if path in ('/api/v1/secrets','/api/v1/namespaces/test/secrets'): return self.respond(200,listing('SecretList',[secret]))
        if path=='/api/v1/namespaces/test/secrets/private-values': return self.respond(200,secret)
        if path.startswith('/api/v1/namespaces/test/secrets/sh.helm.release.v1.'):
            name=path.rsplit('/',1)[1]
            return self.respond(200,dict(apiVersion='v1',kind='Secret',metadata=dict(name=name,namespace='test',uid='helm-storage-'+name,resourceVersion='helm-rv'),type='helm.sh/release.v1'))
        if path.endswith('/pods'): return self.respond(200,listing('PodList',[]))
        if path.endswith('/deployments'): return self.respond(200,listing('DeploymentList',[]))
        if path.endswith('/events'): return self.respond(200,listing('EventList',[dict(apiVersion='v1',kind='Event',metadata=dict(name='owned-event',namespace='test',uid='owned-event-uid',resourceVersion='event-rv'),involvedObject=dict(apiVersion='sample.io/v1',kind='Widget',name='one',namespace='test',uid='owned-widget-uid'),reason='FixtureObserved',message='Owned UID event',type='Normal',count=1)]+(json.loads((state/'warning-events.json').read_text()) if (state/'warning-events.json').exists() else [])))
        if path in ('/apis/sample.io/v1/widgets','/apis/sample.io/v1/namespaces/test/widgets'):
            count=json.loads((state/'widget-count.json').read_text()) if (state/'widget-count.json').exists() else 1
            if not 1<=count<=512: return self.respond(400,status(400,'BadRequest'))
            start=int(query.get('continue',['0'])[0]); end=min(count,start+min(250,int(query.get('limit',['250'])[0])))
            items=[]
            for index in range(start,end):
                item=copy.deepcopy(current)
                if index: item['metadata'].update(name=f'widget-{index:04}',uid=f'owned-widget-uid-{index:04}')
                items.append(item)
            page=listing('WidgetList',items)
            if end<count: page['metadata']['continue']=str(end)
            return self.respond(200,page)
        if path=='/apis/sample.io/v1/namespaces/empty/widgets': return self.respond(200,listing('WidgetList',[]))
        if path=='/apis/sample.io/v1/namespaces/denied/widgets': return self.respond(403,status(403,'Forbidden'))
        if path=='/apis/sample.io/v1/namespaces/slow/widgets':
            (state/'slow-started').write_text('owned'); deadline=time.monotonic()+15
            while not (state/'release-slow').exists() and time.monotonic()<deadline: time.sleep(.005)
            old=copy.deepcopy(current); old['metadata'].update(name='obsolete-scope-resource',namespace='slow',uid='obsolete-scope-uid')
            (state/'slow-completed').write_text('owned'); return self.respond(200,listing('WidgetList',[old]))
        if path=='/apis/sample.io/v1/namespaces/test/widgets/one' and query.get('includeObject')==['Object'] and (state/'printer-table.json').exists():
            printer=json.loads((state/'printer-table.json').read_text())
            return self.respond(200,dict(apiVersion='meta.k8s.io/v1',kind='Table',columnDefinitions=printer['columns'],rows=[dict(cells=printer['cells'],object=current)]))
        if path=='/apis/sample.io/v1/namespaces/test/widgets/one':
            # widget-delay.json holds this read (seconds), so a test sees what stays on screen.
            if (state/'widget-delay.json').exists(): time.sleep(float(json.loads((state/'widget-delay.json').read_text())))
            # widget-fail.json answers 503, as an unavailable API server would.
            if (state/'widget-fail.json').exists(): return self.respond(503,status(503,'ServiceUnavailable'))
            return self.respond(200,current)
        if path.startswith('/apis/sample.io/v1/namespaces/test/widgets/widget-'):
            index=int(path.rsplit('-',1)[1]); current['metadata'].update(name=f'widget-{index:04}',uid=f'owned-widget-uid-{index:04}')
            return self.respond(200,current)
        if path=='/apis/sample.io/v1/namespaces/test/widgets/owner':
            owner=copy.deepcopy(current); owner['metadata']=dict(name='owner',namespace='test',uid='owned-owner-uid',resourceVersion='owner-rv'); owner['spec']=dict(role='factual-owner')
            return self.respond(200,owner)
        if path=='/openapi/v3': return self.respond(200,dict(paths={'apis/sample.io/v1':dict(serverRelativeURL='/openapi/v3/apis/sample.io/v1'),'api/v1':dict(serverRelativeURL='/openapi/v3/api/v1')}))
        if path.startswith('/openapi/v3/'):
            schema_kind='Node' if path.endswith('/api/v1') else 'Widget'
            gvk=[dict(group='' if schema_kind=='Node' else 'sample.io',version='v1',kind=schema_kind)]
            return self.respond(200,dict(openapi='3.0.0',info=dict(title='Owned resource schema',version='v1'),components=dict(schemas={f'owned.{schema_kind}':dict({'x-kubernetes-group-version-kind':gvk},type='object',description=f'Owned {schema_kind} schema',properties=dict(spec=dict(type='object',properties=dict(replicas=dict(type='integer')))))})))
        return self.respond(404,status(404,'NotFound'))
    def do_POST(self):
        length=int(self.headers.get('Content-Length','0')); candidate=json.loads(self.rfile.read(length) or b'{}');self.record(candidate)
        path=urlsplit(self.path).path
        if path=='/apis/authentication.k8s.io/v1/selfsubjectreviews' and (state/'identity.json').exists():
            user=json.loads((state/'identity.json').read_text())
            if not user: return self.respond(403,status(403,'Forbidden'))
            return self.respond(201,dict(apiVersion='authentication.k8s.io/v1',kind='SelfSubjectReview',status=dict(userInfo=dict(username=user))))
        if (state/'helm-fixture').exists() and path in ('/apis/apps/v1/namespaces/test/deployments','/api/v1/namespaces/test/services') and parse_qs(urlsplit(self.path).query).get('dryRun')==['All']:
            return self.respond(201,candidate)
        if path.endswith('/eviction') and (state/'node-pods.json').exists():
            # drain-pdb: a disruption budget denies even the dry run; drain-keep: accepted, never terminates.
            if (state/'drain-pdb').exists(): return self.respond(429,status(429,'TooManyRequests'))
            if parse_qs(urlsplit(self.path).query).get('dryRun')!=['All'] and not (state/'drain-keep').exists():
                namespace,name=path[:-len('/eviction')].split('/namespaces/',1)[1].split('/pods/',1)
                with lock:
                    pods=[p for p in json.loads((state/'node-pods.json').read_text()) if (p['metadata']['namespace'],p['metadata']['name'])!=(namespace,name)]
                    (state/'node-pods.next').write_text(json.dumps(pods)); (state/'node-pods.next').replace(state/'node-pods.json')
            return self.respond(201,dict(apiVersion='v1',kind='Status',status='Success',code=201,metadata={}))
        if urlsplit(self.path).path=='/apis/batch/v1/namespaces/test/jobs' and (state/'cronjob.json').exists():
            candidate.setdefault('metadata',{}).update(uid='owned-job-uid',resourceVersion='job-rv-1',namespace='test')
            return self.respond(201,candidate)
        if urlsplit(self.path).path=='/apis/sample.io/v1/namespaces/test/widgets':
            dry=parse_qs(urlsplit(self.path).query).get('dryRun')==['All']
            if (state/'create-reject.json').exists(): return self.respond(422,dict(apiVersion='v1',kind='Status',status='Failure',reason='Invalid',code=422,message=json.loads((state/'create-reject.json').read_text())))
            candidate.setdefault('spec',{}).setdefault('mode','standard'); candidate['metadata'].update(uid='created-widget-uid',resourceVersion='created-rv',creationTimestamp='2026-11-16T00:00:00Z')
            if not dry: (state/'created-widget.json').write_text(json.dumps(candidate))
            return self.respond(201,candidate)
        return self.respond(404,status(404,'NotFound'))
    def do_PUT(self):
        global widget
        length=int(self.headers.get('Content-Length','0'))
        if not 0<length<=1048576: return self.respond(413,status(413,'RequestEntityTooLarge'))
        candidate=json.loads(self.rfile.read(length)); self.record(candidate)
        if urlsplit(self.path).path=='/apis/apps/v1/namespaces/test/deployments/owned-operation/scale' and (state/'operations-deployment.json').exists():
            deploy=json.loads((state/'operations-deployment.json').read_text()); dry=parse_qs(urlsplit(self.path).query).get('dryRun')==['All']
            if candidate['metadata']['uid']!=deploy['metadata']['uid'] or candidate['metadata']['resourceVersion']!=deploy['metadata']['resourceVersion']:return self.respond(409,status(409,'Conflict'))
            if (state/'admit-scale.json').exists(): candidate['spec']['replicas']=json.loads((state/'admit-scale.json').read_text())
            if not dry:
                if (state/'operation-unknown').exists():return self.respond(500,status(500,'InternalError'))
                deploy['spec']['replicas']=candidate['spec']['replicas'];deploy['metadata']['resourceVersion']='op-2';(state/'operations-next.json').write_text(json.dumps(deploy));(state/'operations-next.json').replace(state/'operations-deployment.json');candidate['metadata']['resourceVersion']='op-2'
            return self.respond(200,candidate)
        if urlsplit(self.path).path!='/apis/sample.io/v1/namespaces/test/widgets/one': return self.respond(404,status(404,'NotFound'))
        dry=parse_qs(urlsplit(self.path).query).get('dryRun')==['All']
        if (state/'admit-widget').exists(): candidate['spec']['admissionMarker']='fixture-admission'
        with lock:
            if (state/'conflict').exists() or candidate['metadata']['uid']!=widget['metadata']['uid'] or candidate['metadata']['resourceVersion']!=widget['metadata']['resourceVersion']: return self.respond(409,status(409,'Conflict'))
            if not dry:
                if (state/'unknown').exists(): return self.respond(500,status(500,'InternalError'))
                candidate['metadata']['resourceVersion']='rv-2'; widget=candidate
        return self.respond(200,candidate)
    def do_PATCH(self):
        length=int(self.headers.get('Content-Length','0')); candidate=json.loads(self.rfile.read(length));self.record(candidate)
        dry=parse_qs(urlsplit(self.path).query).get('dryRun')==['All']
        path=urlsplit(self.path).path
        if path in gitops_routes and (state/gitops_routes[path]).exists():
            with lock:
                target=json.loads((state/gitops_routes[path]).read_text())
                for patch in candidate:
                    parts=[p.replace('~1','/').replace('~0','~') for p in patch['path'].split('/')[1:]];current=target
                    for part in parts[:-1]:current=current.setdefault(part,{})
                    if patch['op']=='test':
                        if current.get(parts[-1])!=patch['value']:return self.respond(409,status(409,'Conflict'))
                    elif patch['op'] in ('add','replace'):current[parts[-1]]=patch['value']
                    else:return self.respond(400,status(400,'BadRequest'))
                if not dry:
                    if (state/'gitops-fail').exists(): return self.respond(403,status(403,'Forbidden'))
                    target['metadata']['resourceVersion']=target['metadata']['resourceVersion']+'-next'
                    (state/'gitops.next').write_text(json.dumps(target));(state/'gitops.next').replace(state/gitops_routes[path])
            return self.respond(200,target)
        if urlsplit(self.path).path=='/api/v1/nodes/owned-node':
            target=json.loads((state/'node-object.json').read_text()) if (state/'node-object.json').exists() else copy.deepcopy(node)
            for patch in candidate:
                parts=[p.replace('~1','/').replace('~0','~') for p in patch['path'].split('/')[1:]];current=target
                if not parts:
                    if patch['op'] in ('add','replace'):target=patch['value'];continue
                    return self.respond(400,status(400,'BadRequest'))
                for part in parts[:-1]:current=current.setdefault(part,{})
                if patch['op']=='test':
                    if current.get(parts[-1])!=patch['value']:return self.respond(409,status(409,'Conflict'))
                elif patch['op'] in ('add','replace'):current[parts[-1]]=patch['value']
                elif patch['op']=='remove':current.pop(parts[-1],None)
            if not dry:
                target['metadata']['resourceVersion']='node-rv-2';(state/'node-object.json').write_text(json.dumps(target))
            return self.respond(200,target)
        if urlsplit(self.path).path!='/apis/apps/v1/namespaces/test/deployments/owned-operation' or not (state/'operations-deployment.json').exists():return self.respond(404,status(404,'NotFound'))
        deploy=json.loads((state/'operations-deployment.json').read_text())
        for patch in candidate:
            parts=[p.replace('~1','/').replace('~0','~') for p in patch['path'].split('/')[1:]];current=deploy
            if not parts:
                if patch['op'] in ('add','replace'):deploy=patch['value'];continue
                return self.respond(400,status(400,'BadRequest'))
            for part in parts[:-1]:current=current.setdefault(part,{})
            if patch['op']=='test':
                if current.get(parts[-1])!=patch['value']:return self.respond(409,status(409,'Conflict'))
            elif patch['op'] in ('add','replace'):current[parts[-1]]=patch['value']
            else:return self.respond(400,status(400,'BadRequest'))
        if not dry:
            deploy['metadata']['resourceVersion']='op-3';(state/'operations-next.json').write_text(json.dumps(deploy));(state/'operations-next.json').replace(state/'operations-deployment.json')
        return self.respond(200,deploy)
    def log_message(self,*_args): pass
server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); context.load_cert_chain(state/'server.crt',state/'server.key')
server.socket=context.wrap_socket(server.socket,server_side=True)
(state/'ready.next').write_text(json.dumps(dict(endpoint=f'https://127.0.0.1:{server.server_port}')))
(state/'ready.next').replace(state/'ready.json')
server.serve_forever()
"#;

#[test]
fn switching_connections_updates_the_sidebar_provider_detail() {
    let fixture = Fixture::new();
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    let context = config["contexts"][0]["context"].clone();
    let (eks, tke) = (
        "arn:aws:eks:eu-west-1:111111111111:cluster/payments",
        "cls-8xk2m4qa-context-default",
    );
    config["contexts"] = json!([
        {"name": eks, "context": context},
        {"name": tke, "context": context},
    ]);
    let path = fixture.state.join("flavours.kubeconfig");
    std::fs::write(&path, config.to_string()).unwrap();
    let mut app = crate::tsx::tests::start();
    app.press("label:Settings").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    app.press("label:Settings Connections").unwrap();
    let first = crate::connections_ui::testing::add_context(&mut app, &path, eks, None, None);
    let second = crate::cluster_flavour::default_name(tke);
    let provider = |s: &nsh_testing::Screen, badge: &str| s.texts().contains(&badge);
    app.press(&format!("label:Connect {first}")).unwrap();
    app.wait_until("EKS detail", Duration::from_secs(10), |s| {
        provider(s, "EKS") && !provider(s, "TKE")
    })
    .unwrap();
    app.press_key("mod+,").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    app.press("label:Settings Connections").unwrap();
    app.press(&format!("label:Connect {second}")).unwrap();
    app.wait_until("TKE detail", Duration::from_secs(10), |s| {
        provider(s, "TKE") && !provider(s, "EKS")
    })
    .unwrap();
}
