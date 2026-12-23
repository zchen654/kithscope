//! Explicitly opted-in real API service checks, never native rendering evidence.
//! Ordinary test runs cannot open a cluster. The ownership harness and exact UUID
//! must agree before an application connection is constructed. Editing uses only
//! the separate named-resource editor identity and explicit guarded Apply.
use crate::live::{LogAction, Service};
use crate::test_wait::StateWait;
use kithscope_kube::Kind;
use serde_json::Value;
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn await_state(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for {label}; no response bodies or credentials logged"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The selected cluster's private harness state: the pinned 1.37 cluster, or a
/// compatibility-matrix profile's (`KITHSCOPE_TEST_CLUSTER_PROFILE`).
pub(crate) fn state_dir(root: &Path) -> std::path::PathBuf {
    match std::env::var("KITHSCOPE_TEST_CLUSTER_PROFILE") {
        Ok(profile) if !profile.is_empty() => {
            root.join(format!("native/artifacts/test-cluster-{profile}"))
        }
        _ => root.join("native/artifacts/test-cluster"),
    }
}

fn readonly_config(root: &Path, account: &str, identity: &Value) -> std::path::PathBuf {
    let state = state_dir(root);
    let path = state.join(format!("{account}.kubeconfig"));
    assert!(!path.is_symlink(), "read-only config must not be a symlink");
    assert_eq!(
        path.canonicalize().unwrap().parent(),
        Some(state.canonicalize().unwrap().as_path())
    );
    // Harness-generated JSON only. Never print its token-bearing contents.
    let config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for key in ["clusters", "contexts", "users"] {
        assert_eq!(
            config[key].as_array().unwrap().len(),
            1,
            "merged config rejected"
        );
    }
    assert_eq!(
        config["clusters"][0]["cluster"]["server"],
        identity["endpoint"]
    );
    assert_eq!(config["current-context"], identity["context"]);
    assert_eq!(config["contexts"][0]["name"], identity["context"]);
    assert_eq!(config["contexts"][0]["context"]["user"], account);
    assert_eq!(config["users"][0]["name"], account);
    path
}

pub(crate) fn owned_identity() -> (std::path::PathBuf, Value) {
    let expected = std::env::var("KITHSCOPE_TEST_CLUSTER_UUID")
        .expect("explicit owned cluster UUID is required; never use a default config");
    assert!(!expected.is_empty());
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let guarded = Command::new("python3")
        .arg(root.join("native/scripts/kithscope-test-cluster"))
        .arg("identity")
        .output()
        .expect("run ownership guard");
    assert!(
        guarded.status.success(),
        "owned cluster identity verification failed; no cluster connection attempted"
    );
    let identity: Value = serde_json::from_slice(&guarded.stdout).expect("sanitized identity JSON");
    assert_eq!(
        identity["uuid"].as_str(),
        Some(expected.as_str()),
        "explicit UUID mismatch"
    );
    assert!(
        identity["endpoint"]
            .as_str()
            .unwrap()
            .starts_with("https://127.0.0.1:")
    );
    (root, identity)
}

#[test]
#[ignore = "Requires explicit KITHSCOPE_TEST_CLUSTER_UUID and the verified owned disposable kind fixture"]
fn owned_cluster_readonly_investigation() {
    let (root, identity) = owned_identity();
    let context = identity["context"].as_str().unwrap();
    for account in ["inspector", "namespace-denied", "list-only"] {
        let config = readonly_config(&root, account, &identity);
        let service = Service::new();
        service.connect(config, context.into(), vec!["kithscope-lab".into()]);
        await_state("complete fixture Pods", || service.view().rows.len() >= 4);
        let view = service.view();
        assert_eq!(
            view.endpoint,
            identity["endpoint"]
                .as_str()
                .unwrap()
                .strip_prefix("https://")
                .unwrap()
        );
        let crash = view
            .targets
            .iter()
            .find(|p| p.name.starts_with("crashing-"))
            .unwrap()
            .clone();
        let healthy = view
            .targets
            .iter()
            .find(|p| p.name.starts_with("healthy-"))
            .unwrap()
            .clone();
        let pending = view.rows.iter().find(|p| p.name == "pending").unwrap();
        assert_eq!(pending.status, "Pending");
        assert!(pending.scheduling_failure);
        if account == "inspector" {
            await_state("namespace enumeration", || {
                service
                    .view()
                    .namespaces
                    .iter()
                    .any(|s| s == "kithscope-lab")
            });
        } else {
            await_state("denied namespace enumeration", || {
                !service.view().namespace_error.is_empty()
            });
        }
        if account == "list-only" {
            await_state("watch denial with retained list", || {
                service.view().status.starts_with("Access/error")
            });
            assert!(service.view().rows.len() >= 4);
        }

        service.inspect(Some(crash.clone()));
        await_state("UID-owned detail, Events and YAML", || {
            let v = service.view();
            v.detail_uid.as_deref() == Some(crash.uid.as_str())
                && v.yaml.contains(&crash.uid)
                && v.detail_text.contains("Deployment")
                && v.detail_text.contains("exitCode")
                && v.detail_text.contains("42")
                && !v.events.is_empty()
                && !v.events.starts_with("No events reported")
        });
        assert!(service.open_logs(crash.clone(), "app".into(), true));
        await_state("previous crash log completion", || {
            service.log_view().status == "End of available stream"
        });
        assert!(service.log_view().text.contains("failure exit=42"));
        assert!(service.open_logs(healthy.clone(), "app".into(), false));
        await_state("current followed log data", || {
            let v = service.log_view();
            v.status == "Streaming" && v.text.contains("kithscope healthy sequence=")
        });
        let log = service.log_view();
        service.scope(Kind::Deployments, vec!["kithscope-lab".into()]);
        await_state("Deployments while original Pod logs continue", || {
            service.view().rows.len() == 2
        });
        assert!(
            service
                .view()
                .targets
                .iter()
                .all(|p| p.kind == Kind::Deployments)
        );
        await_state("original stream advances", || {
            service.log_view().lines > log.lines
        });
        assert_eq!(service.log_view().generation, log.generation);
        assert_eq!(service.log_view().context, log.context);
        service.log_action(LogAction::Stop);
        await_state("stopped retained buffer", || {
            service.log_view().status == "Stopped · retained buffer"
        });
        assert!(service.log_view().lines > 0);
        service.close_logs();
        // Close immediately invalidates the visible generation. Service teardown
        // below joins its runtime; no native/OS resource count is inferred here.
        assert_ne!(service.log_view().generation, log.generation);
        assert!(service.log_view().text.is_empty());
        service.scope(Kind::Pods, vec!["kithscope-denied".into()]);
        await_state("forbidden resource scope", || {
            service.view().status.starts_with("Access/error")
        });
        assert!(service.view().rows.is_empty());
        drop(service);
        eprintln!(
            "OWNED_CLUSTER account={account} readonly_service_journey=PASS native_ui=NOT_TESTED"
        );
    }
}

/// The connection the embedded harnesses connect to when their test-only
/// Connect button is pressed; the same call the Settings page's Connect makes.
static EMBEDDED_CONNECTION: std::sync::Mutex<Option<crate::connections::Entry>> =
    std::sync::Mutex::new(None);

fn embedded_connect_button(state: crate::workspace::State) -> impl nsh_core::element::IntoElement {
    use nsh_core::prelude::*;
    nsh_base::button()
        .h(px(28.))
        .accessibility_label("Connect owned test cluster")
        .on_press(move || {
            if let Some(entry) = EMBEDDED_CONNECTION.lock().unwrap().clone() {
                crate::connections::connect(state, entry);
            }
        })
        .child(text("Connect owned test cluster"))
}

fn connect_embedded(app: &mut nsh_testing::Headless, config_path: &Path, context: &str) {
    *EMBEDDED_CONNECTION.lock().unwrap() = Some(crate::connections::Entry {
        name: "Owned embedded".into(),
        path: config_path.to_str().unwrap().into(),
        context: context.into(),
        namespace: "kithscope-lab".into(),
        namespaces: vec!["kithscope-lab".into()],
        history_off: false,
        flavour: String::new(),
        ..Default::default()
    });
    app.press("label:Connect owned test cluster").unwrap();
}

/// The connection picker's label is "{name} · {state}" ("Live", "Limited
/// access", "Authentication failed" and so on), or the bare name.
const PICKER_STATES: [&str; 11] = [
    " · Live",
    " · Limited access",
    " · Connecting",
    " · Refreshing",
    " · Retrying",
    " · Authentication failed",
    " · Setup needed",
    " · Offline",
    " · TLS error",
    " · Unavailable",
    "",
];

/// The picker's label. A cluster-kind badge ("kind") may come before its
/// name, so a label with a state wins over a bare one.
fn picker_label(screen: &nsh_testing::Screen) -> Option<String> {
    let names: Vec<String> = screen
        .texts()
        .iter()
        .take(4)
        .map(|t| t.to_string())
        .collect();
    PICKER_STATES.iter().find_map(|state| {
        names
            .iter()
            .map(|name| format!("label:{name}{state}"))
            .find(|label| screen.matches(label).unwrap_or(false))
    })
}

fn connected_as(screen: &nsh_testing::Screen, state: &str) -> bool {
    picker_label(screen).is_some_and(|label| label.ends_with(&format!(" · {state}")))
}

/// A list notice or Overview text that names an RBAC denial.
fn shows_denial(screen: &nsh_testing::Screen) -> bool {
    screen
        .texts()
        .iter()
        .any(|t| t.contains("Access denied by Kubernetes RBAC"))
}

/// Opens the connection form from the picker, whatever it is connected to.
pub(crate) fn manage_connections(app: &mut nsh_testing::Headless) {
    let label = picker_label(app.screen()).unwrap_or_else(|| {
        panic!(
            "connection picker not found: {:?}",
            app.screen().texts().iter().take(4).collect::<Vec<_>>()
        )
    });
    app.press(&label).unwrap();
    app.press("label:Manage connections").unwrap();
}

/// Opens a row's inspector through its row menu, as a user does.
fn inspect_row(app: &mut nsh_testing::Headless, name: &str) {
    let actions = format!("label:Actions for {name}");
    app.wait_until("row actions enabled", Duration::from_secs(30), |s| {
        s.enabled(&actions).unwrap_or(false)
    })
    .unwrap();
    app.press(&actions).unwrap();
    app.press("label:Inspect resource").unwrap();
}

fn select_component_connection(app: &mut nsh_testing::Headless, config_path: &Path, context: &str) {
    let name = format!(
        "Owned {}",
        config_path.file_stem().unwrap().to_str().unwrap()
    );
    manage_connections(app);
    fill_component_connection(app, config_path, context, &name);
    app.press("label:Pods").unwrap();
}

fn fill_component_connection(
    app: &mut nsh_testing::Headless,
    config_path: &Path,
    context: &str,
    name: &str,
) {
    crate::connections_ui::testing::add_context(
        app,
        config_path,
        context,
        Some(name),
        Some("kithscope-lab"),
    );
    app.press(&format!("label:Connect {name}")).unwrap();
}

/// Exercise the editor's actual selection/copy command path, independent of
/// virtualized painted rows. No system clipboard or native input is involved.
fn copy_component_editor(app: &mut nsh_testing::Headless, label: &str) -> String {
    app.type_text(&format!("label:{label}"), "").unwrap();
    app.press_key("mod+a").unwrap();
    app.press_key("mod+c").unwrap();
    app.screen()
        .clipboard()
        .expect("editor copied its full document")
        .to_owned()
}

/// The shipped TSX app on the demo cluster, before any real connection.
fn fixture_component() -> nsh_testing::Headless {
    crate::tsx::tests::start_demo()
}

/// Observe the actual registered reader's atomic mount props. This does not
/// construct AppKit or infer native selection/scroll behavior from headless UI.
#[derive(Clone)]
pub(crate) struct NativeReaderObservation(
    std::sync::Arc<std::sync::Mutex<(Option<nsh_core::NodeId>, Value)>>,
);

impl NativeReaderObservation {
    pub(crate) fn text(&self) -> Option<String> {
        self.0.lock().unwrap().1["text"].as_str().map(str::to_owned)
    }

    /// The reader's whole state prop: page text with its markers and spans.
    pub(crate) fn state(&self) -> Value {
        self.0.lock().unwrap().1.clone()
    }

    fn identity(&self) -> (nsh_core::NodeId, Value) {
        let state = self.0.lock().unwrap();
        assert!(
            !state.1.is_null(),
            "registered reader received its atomic state"
        );
        (
            state.0.expect("registered reader is mounted"),
            state.1.clone(),
        )
    }
}

pub(crate) fn observe_native_reader(app: &mut nsh_testing::Headless) -> NativeReaderObservation {
    let reader = NativeReaderObservation(std::sync::Arc::new(std::sync::Mutex::new((
        None,
        Value::Null,
    ))));
    let observed = reader.clone();
    app.observe(move |_, batch| {
        let mut state = observed.0.lock().unwrap();
        for item in &batch.items {
            match item {
                nsh_core::MountItem::Component { id, name }
                    if name.as_ref() == crate::log_reader::TEST_PROBE =>
                {
                    *state = (Some(*id), Value::Null);
                }
                nsh_core::MountItem::ComponentProps { id, props } if Some(*id) == state.0 => {
                    for (name, value) in props {
                        if name.as_ref() == "state" {
                            state.1 = value.clone().unwrap_or(Value::Null);
                            if !state.1.is_null() {
                                assert!(state.1["generation"].as_u64().is_some());
                                assert!(state.1["reset"].as_u64().is_some());
                                let text = state.1["text"].as_str().expect("reader page text");
                                assert!(text.len() <= 32 * 1024, "reader page stays bounded");
                            }
                        }
                    }
                }
                nsh_core::MountItem::Delete { id } if Some(*id) == state.0 => {
                    *state = (None, Value::Null);
                }
                _ => {}
            }
        }
    });
    reader
}

fn connected_component(root: &Path, identity: &Value, account: &str) -> nsh_testing::Headless {
    let config_path = readonly_config(root, account, identity);
    let mut app = fixture_component();
    select_component_connection(
        &mut app,
        &config_path,
        identity["context"].as_str().unwrap(),
    );
    app.wait_state("text:same-name").unwrap();
    // The connection picker names the state: Live, or Limited access when a
    // watch is denied.
    let name = format!(
        "Owned {}",
        config_path.file_stem().unwrap().to_str().unwrap()
    );
    let expected = format!(
        "label:{name} · {}",
        if account == "list-only" {
            "Limited access"
        } else {
            "Live"
        }
    );
    app.wait_until(
        "connection state reflects the actual resource subscription",
        Duration::from_secs(30),
        |screen| screen.matches(&expected).unwrap_or(false),
    )
    .unwrap();
    assert!(!app.shows("api-gateway-6f9c7b-x2h8n"));
    app
}

#[test]
#[ignore = "Explicit owned cluster only; fixture/live browsing must preserve original log session"]
fn owned_cluster_component_preserves_sessions_across_modes() {
    let (root, identity) = owned_identity();
    let config = readonly_config(&root, "inspector", &identity);
    let mut app = fixture_component();
    let reader = observe_native_reader(&mut app);
    app.press("label:Logs for checkout-api-7d8f5c-9fpx3")
        .unwrap();
    app.wait_until(
        "fixture log output before connecting",
        Duration::from_secs(5),
        |_| reader.text().is_some_and(|t| !t.is_empty()),
    )
    .unwrap();
    app.press("label:Pause or follow logs").unwrap();
    let retained = reader.text().unwrap();
    select_component_connection(&mut app, &config, identity["context"].as_str().unwrap());
    app.wait_state("text:same-name").unwrap();
    assert!(app.shows("Logs · payments / checkout-api-7d8f5c-9fpx3"));
    // The reader still names its original fixture source.
    app.press("label:Show original log target").unwrap();
    app.wait_state("text:Generated sample stream · fixture-sg-01")
        .unwrap();
    app.press_key("escape").unwrap();
    assert_eq!(
        reader.text().as_deref(),
        Some(retained.as_str()),
        "connecting must not close an original fixture session"
    );
    assert!(!app.screen().selected("label:Pause or follow logs").unwrap());
    manage_connections(&mut app);
    app.press("label:Use fixtures").unwrap();
    app.wait_state("text:api-gateway-6f9c7b-x2h8n").unwrap();
    assert_eq!(reader.text().as_deref(), Some(retained.as_str()));
    app.press("label:Close logs").unwrap();

    select_component_connection(&mut app, &config, identity["context"].as_str().unwrap());
    app.wait_state("text:same-name").unwrap();
    app.press("label:Logs for same-name").unwrap();
    app.wait_until(
        "real current stream before fixture browsing",
        Duration::from_secs(30),
        |_| reader.text().is_some_and(|t| !t.is_empty()),
    )
    .unwrap();
    app.press("label:Pause or follow logs").unwrap();
    let real_retained = reader.text().unwrap();
    manage_connections(&mut app);
    app.press("label:Use fixtures").unwrap();
    app.wait_state("text:api-gateway-6f9c7b-x2h8n").unwrap();
    assert!(app.shows("Developer fixtures"));
    assert!(app.shows("Logs · kithscope-lab / same-name"));
    // The reader's target still names its original cluster.
    app.press("label:Show original log target").unwrap();
    app.wait_until("original target", Duration::from_secs(5), |s| {
        s.texts()
            .iter()
            .any(|t| t.contains(identity["context"].as_str().unwrap()))
    })
    .unwrap();
    app.press_key("escape").unwrap();
    // Pause leaves ingestion running, so a page that is not full may gain
    // lines; the original session's text is never replaced.
    assert!(
        reader
            .text()
            .is_some_and(|t| t.starts_with(real_retained.as_str())),
        "fixture browsing must not replace the original real session"
    );
    app.press("label:Stop log stream").unwrap();
    app.wait_until(
        "original live stream stops from fixture browser",
        Duration::from_secs(5),
        |s| {
            s.texts()
                .iter()
                .any(|t| t.starts_with("Stopped · retained buffer"))
        },
    )
    .unwrap();
    app.press("label:Close logs").unwrap();
    eprintln!(
        "OWNED_COMPONENT fixture_live_fixture_session_identity=PASS native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned cluster only; actual component events with real API, not native rendering"]
fn owned_cluster_component_investigation() {
    let (root, identity) = owned_identity();
    let witness = Service::new();
    witness.connect(
        readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("fixture targets for component journey", || {
        witness.view().rows.len() == 4
    });
    let crash = witness
        .view()
        .targets
        .iter()
        .find(|p| p.name.starts_with("crashing-"))
        .unwrap()
        .clone();
    witness.scope(Kind::Deployments, vec!["kithscope-lab".into()]);
    await_state("real Deployment replica projection", || {
        let view = witness.view();
        view.targets
            .iter()
            .find(|target| target.name == "healthy")
            .and_then(|target| view.deployment_replicas.get(&target.uid))
            .is_some_and(|replicas| replicas.updated == Some(1) && replicas.available == Some(1))
    });
    drop(witness);
    let mut app = connected_component(&root, &identity, "inspector");
    let reader = observe_native_reader(&mut app);
    eprintln!("OWNED_COMPONENT explicit_connection=PASS deployment_replica_projection=PASS");
    app.press("label:Deployments").unwrap();
    app.wait_state("label:Search deployments").unwrap();
    app.wait_state("text:crashing").unwrap();
    app.wait_state("text:Up-to-date").unwrap();
    app.wait_state("text:Available").unwrap();
    assert!(
        !app.shows("CPU") && !app.shows("Memory") && !app.shows("Node"),
        "Deployment columns expose workload counts rather than Pod-only fields"
    );
    inspect_row(&mut app, "crashing");
    app.wait_state("label:Deployment details").unwrap();
    // A Deployment offers its Pods' logs (workload logs), never one container's.
    assert!(!app.screen().matches("label:Open container logs").unwrap());
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state(&format!("text:{}", crash.name)).unwrap();
    inspect_row(&mut app, &crash.name);
    app.wait_state("label:Pod details").unwrap();
    app.wait_until(
        "real owner and termination facts",
        Duration::from_secs(30),
        |s| {
            let texts = s.texts();
            texts.iter().any(|t| t.contains(&crash.uid))
                && texts.iter().any(|t| t.contains("Deployment crashing"))
                && texts.iter().any(|t| t.contains("Terminated · exit 42"))
                // Between restarts the container is running (the Ready condition
                // speaks); while backing off it names its own crash loop.
                && (texts.contains(&"Pod is not ready")
                    || texts.iter().any(|t| t.ends_with(" keeps crashing")))
        },
    )
    .unwrap();
    assert!(
        app.screen()
            .matches("label:Live resource overview")
            .unwrap()
    );
    assert!(
        app.screen()
            .matches("label:Previous logs for container app")
            .unwrap()
    );
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("Status and conditions (API facts):")),
        "Overview presents structured facts rather than a diagnostic JSON wall"
    );
    app.press("label:YAML").unwrap();
    app.wait_state("label:Resource YAML").unwrap();
    let document = copy_component_editor(&mut app, "Resource YAML");
    assert!(
        document.contains("apiVersion: v1") && document.contains(&crash.uid),
        "copy returns the actual server YAML and original UID, independent of visible code rows"
    );
    app.press("label:Events").unwrap();
    app.wait_until("real failure Events", Duration::from_secs(30), |s| {
        // Structured Event cards: type, reason and message are separate texts.
        let texts = s.texts();
        texts.contains(&"Unhealthy") && texts.iter().any(|t| t.contains("Readiness probe failed:"))
    })
    .unwrap();
    app.press("label:Overview >> nth=1").unwrap();
    app.press("label:Current logs for container app").unwrap();
    app.wait_state(&format!("text:Logs · {} / {}", crash.namespace, crash.name))
        .unwrap();
    let (reader_id, before_previous) = reader.identity();
    app.press("label:Previous container logs").unwrap();
    // Deliver the old source callback immediately, before waiting for the next
    // service publication. It must not pause the newly requested instance.
    app.engine().control().dispatch_event(
        reader_id,
        nsh_core::EventKind::NativeEvent,
        nsh_core::EventPayload::Native {
            name: "selection".into(),
            data: serde_json::json!({
                "generation":before_previous["generation"],
                "reset":before_previous["reset"],
                "value":{"start":0,"end":20}
            }),
        },
    );
    app.wait_until("previous crash log data", Duration::from_secs(30), |_| {
            reader.text()
            .is_some_and(|t| t.contains("failure exit=42"))
    })
    .unwrap_or_else(|_| {
        let page = reader.text().unwrap_or_default();
        panic!("previous crash marker unavailable: displayed_bytes={}, kubelet_retrieval_error={}, start_marker={}; raw log content omitted",
            page.len(), page.contains("unable to retrieve container logs"), page.contains("crash start"));
    });
    assert_ne!(
        reader.identity().1["generation"],
        before_previous["generation"]
    );
    assert!(
        app.screen().selected("label:Pause or follow logs").unwrap(),
        "an old-source selection callback must not pause the requested previous instance"
    );
    app.wait_until("previous stream complete", Duration::from_secs(30), |s| {
        s.texts()
            .iter()
            .any(|t| t.starts_with("End of available stream"))
    })
    .unwrap();
    app.type_text("label:Find in logs", "failure").unwrap();
    app.wait_until("local retained search", Duration::from_secs(5), |_| {
        reader
            .text()
            .is_some_and(|t| t.contains("failure") && !t.contains("crash start"))
    })
    .unwrap();
    // Exercise the actual export action with real owned-cluster logs. The save
    // dialog answer is simulated by NSH; this is not a native SavePanel check.
    let export_path = root.join("native/artifacts").join(format!(
        "owned-log-export-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    struct ExportCleanup(std::path::PathBuf);
    impl Drop for ExportCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _export_cleanup = ExportCleanup(export_path.clone());
    assert!(!export_path.exists());
    app.on_pick_save_path(Some(export_path.clone())).unwrap();
    app.press("label:Export retained logs").unwrap();
    app.wait_until("real retained log export", Duration::from_secs(5), |s| {
        s.texts().iter().any(|t| t.starts_with("Exported "))
    })
    .unwrap();
    let exported = std::fs::read_to_string(&export_path).unwrap();
    assert!(exported.contains("failure exit=42"));
    assert!(
        exported.contains("crash start"),
        "export must include retained lines excluded by search"
    );
    assert!(exported.contains(&crash.uid));
    assert!(exported.contains("previous instance"));
    assert!(exported.contains("regardless of search or displayed page"));
    std::fs::remove_file(&export_path).unwrap();
    let page = reader.text().unwrap();
    let follow = app.screen().selected("label:Pause or follow logs").unwrap();
    app.press("role:button[Expand or collapse logs]").unwrap();
    app.wait_until("logs expanded", crate::test_wait::STATE_GUARD, |s| {
        s.selected("role:button[Expand or collapse logs]") == Ok(true)
    })
    .unwrap();
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("failure")
    );
    assert_eq!(reader.text().as_deref(), Some(page.as_str()));
    app.press_key("escape").unwrap();
    app.wait_until("logs collapsed", crate::test_wait::STATE_GUARD, |s| {
        s.selected("role:button[Expand or collapse logs]") == Ok(false)
    })
    .unwrap();
    assert_eq!(
        app.screen().selected("label:Pause or follow logs").unwrap(),
        follow
    );
    assert!(app.shows(&crash.name));
    // The reader moves to its work tab and back to the dock unchanged.
    app.press("label:/^Work tab Logs/").unwrap();
    app.wait_state("label:Close logs").unwrap();
    app.press("label:Work tab Pods").unwrap();
    app.wait_state(&format!("text:Logs · {} / {}", crash.namespace, crash.name))
        .unwrap();
    assert_eq!(reader.text().as_deref(), Some(page.as_str()));
    // A previous instance's read is finite: it ends on its own, so Stop is off
    // and the retained page stays.
    assert!(!app.screen().enabled("label:Stop log stream").unwrap());
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.starts_with("End of available stream"))
    );
    app.press("label:Close logs").unwrap();
    app.wait_for_gone(
        &format!("text:Logs · {} / {}", crash.namespace, crash.name),
        Duration::from_secs(2),
    )
    .unwrap();
    eprintln!(
        "OWNED_COMPONENT deployment_pod_details_logs_session=PASS native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned UUID required; verifies actual inspector container-log actions without mutations"]
fn owned_cluster_component_inspector_opens_specific_container_and_previous_instance() {
    let (root, identity) = owned_identity();
    let witness = Service::new();
    witness.connect(
        readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("owned current Pod targets", || {
        witness.view().rows.len() == 4
    });
    let targets = witness.view().targets.clone();
    let healthy = targets
        .iter()
        .find(|target| target.name.starts_with("healthy-"))
        .unwrap();
    let crashing = targets
        .iter()
        .find(|target| target.name.starts_with("crashing-"))
        .unwrap();
    drop(witness);
    let mut app = connected_component(&root, &identity, "inspector");
    let reader = observe_native_reader(&mut app);
    inspect_row(&mut app, &healthy.name);
    app.wait_state("label:Current logs for container sidecar")
        .unwrap();
    app.press("label:Current logs for container sidecar")
        .unwrap();
    app.wait_until(
        "inspector selected actual sidecar logs",
        Duration::from_secs(30),
        |_| {
            reader
                .text()
                .is_some_and(|text| text.contains("kithscope sidecar"))
        },
    )
    .unwrap();
    assert!(
        !app.screen()
            .selected("label:Previous container logs")
            .unwrap()
    );
    app.press("label:Close logs").unwrap();
    app.press("label:Close").unwrap();
    inspect_row(&mut app, &crashing.name);
    app.wait_state("label:Previous logs for container app")
        .unwrap();
    app.press("label:Previous logs for container app").unwrap();
    app.wait_until(
        "inspector selected actual previous instance",
        Duration::from_secs(30),
        |_| {
            reader
                .text()
                .is_some_and(|text| text.contains("failure exit=42"))
        },
    )
    .unwrap();
    assert!(
        app.screen()
            .selected("label:Previous container logs")
            .unwrap()
    );
    app.press("label:Close logs").unwrap();
    eprintln!(
        "OWNED_COMPONENT inspector_actual_sidecar_and_previous_actions=PASS cluster_mutations=0 native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit UUID required; replaces only the owned same-name test Pod via the guarded harness"]
fn owned_cluster_component_same_name_replacement() {
    let (root, identity) = owned_identity();
    let witness = Service::new();
    witness.connect(
        readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("original same-name target", || {
        witness.view().targets.iter().any(|p| p.name == "same-name")
    });
    let old = witness
        .view()
        .targets
        .iter()
        .find(|p| p.name == "same-name")
        .unwrap()
        .clone();
    let mut app = connected_component(&root, &identity, "inspector");
    let reader = observe_native_reader(&mut app);
    inspect_row(&mut app, "same-name");
    app.wait_until("original Pod UID selected", Duration::from_secs(30), |s| {
        s.texts().iter().any(|t| t.contains(&old.uid))
    })
    .unwrap();
    app.press("label:Current logs for container app").unwrap();
    app.wait_until("original Pod log data", Duration::from_secs(30), |_| {
        reader.text().is_some_and(|t| !t.is_empty())
    })
    .unwrap();

    // This inspector account stays read-only. Only the explicit test harness may mutate,
    // with full project/config/endpoint/container/cluster/node identity guards
    // immediately before its separate delete and create operations.
    let (_, current_identity) = owned_identity();
    assert_eq!(identity, current_identity);
    let replaced = Command::new("python3")
        .arg(root.join("native/scripts/kithscope-test-cluster"))
        .arg("replace")
        .output()
        .unwrap();
    assert!(
        replaced.status.success(),
        "guarded fixture replacement failed; no response content logged"
    );
    let replacement: Value = serde_json::from_slice(&replaced.stdout).unwrap();
    assert_eq!(replacement["old_uid"], old.uid);
    let new_uid = replacement["new_uid"].as_str().unwrap();
    assert_ne!(old.uid, new_uid);
    app.wait_for_gone("label:Pod details", Duration::from_secs(10))
        .unwrap();
    app.wait_until(
        "original log stream terminal",
        Duration::from_secs(30),
        |s| {
            s.texts()
                .iter()
                .any(|t| t.starts_with("End of available stream") || t.starts_with("Error ·"))
        },
    )
    .unwrap();
    let retained = reader.text().unwrap();
    assert!(!retained.is_empty());
    assert!(app.shows("Logs · kithscope-lab / same-name"));

    await_state("replacement UID watch publication", || {
        witness
            .view()
            .targets
            .iter()
            .any(|p| p.name == "same-name" && p.uid == new_uid)
    });
    await_state("replacement Pod running", || {
        witness
            .view()
            .rows
            .iter()
            .any(|p| p.uid == new_uid && p.ready)
    });
    let new_target = witness
        .view()
        .targets
        .iter()
        .find(|p| p.uid == new_uid)
        .unwrap()
        .clone();
    assert!(witness.open_logs(new_target, "app".into(), false));
    app.wait_until(
        "replacement produces its own log data",
        Duration::from_secs(30),
        |_| witness.log_view().status == "Streaming" && witness.log_view().lines >= 2,
    )
    .unwrap();
    assert_eq!(
        reader.text().as_deref(),
        Some(retained.as_str()),
        "old session must not ingest replacement Pod logs"
    );
    assert!(
        !app.screen().matches("label:Pod details").unwrap(),
        "replacement must not inherit old selection"
    );
    inspect_row(&mut app, "same-name");
    app.wait_until(
        "explicit selection resolves replacement UID",
        Duration::from_secs(30),
        |s| s.texts().iter().any(|t| t.contains(new_uid)),
    )
    .unwrap();
    assert!(!app.screen().texts().iter().any(|t| t.contains(&old.uid)));
    app.press("label:Close logs").unwrap();
    drop(app);
    drop(witness);
    eprintln!(
        "OWNED_COMPONENT same_name_replacement_selection_and_log_identity=PASS native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned cluster only; observes five real watch timeouts and bounded reconnects"]
fn owned_cluster_sustained_watch_recovery() {
    let (root, identity) = owned_identity();
    let service = Service::new();
    service.connect(
        readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("initial complete watch scope", || {
        service.view().rows.len() == 4 && service.view().status.starts_with("Live ·")
    });
    let started = Instant::now();
    let mut stale_since = None;
    let mut reconnects = Vec::new();
    while reconnects.len() < 5 {
        assert!(
            started.elapsed() < Duration::from_secs(180),
            "five real watch timeout cycles did not finish within180s"
        );
        let view = service.view();
        assert_eq!(
            view.rows.len(),
            4,
            "complete retained fixture set must survive reconnect"
        );
        if matches!(
            view.resource_state,
            Some(kithscope_kube::State::Loading | kithscope_kube::State::Listing { .. })
        ) {
            // Normal finite-watch EOF is healthy refresh, not a synthetic
            // connectivity failure. Keep measuring actual retained-set cycles.
            stale_since.get_or_insert_with(Instant::now);
        } else if matches!(view.resource_state, Some(kithscope_kube::State::Ready)) {
            if let Some(since) = stale_since.take() {
                let elapsed = since.elapsed();
                assert!(
                    elapsed < Duration::from_secs(5),
                    "healthy watch end accumulated a failure delay"
                );
                reconnects.push(elapsed.as_millis());
                eprintln!(
                    "OWNED_WATCH healthy_cycle={} reconnect_ms={} retained_resources={}",
                    reconnects.len(),
                    elapsed.as_millis(),
                    view.rows.len()
                );
            }
        } else {
            let state = match &view.resource_state {
                Some(kithscope_kube::State::Stale(e)) => format!("Stale {:?}", e.kind),
                Some(kithscope_kube::State::Degraded(e)) => format!("Degraded {:?}", e.kind),
                Some(kithscope_kube::State::Capacity(e)) => format!("Capacity {:?}", e.kind),
                other => format!("{:?}", other.as_ref().map(std::mem::discriminant)),
            };
            panic!(
                "unexpected service state {state} after {} healthy cycles; response content withheld",
                reconnects.len()
            );
        }
        if let Some(since) = stale_since {
            assert!(
                since.elapsed() < Duration::from_secs(5),
                "healthy watch reconnect exceeded5s"
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(service);
    eprintln!("OWNED_WATCH five_healthy_cycles=PASS native_performance=NOT_TESTED");
}

#[test]
#[ignore = "Explicit owned cluster only; actual components with denied namespace/watch permissions"]
fn owned_cluster_component_permission_recovery() {
    let (root, identity) = owned_identity();
    for account in ["namespace-denied", "list-only"] {
        let mut app = connected_component(&root, &identity, account);
        app.wait_until(
            "namespace enumeration denial is visible",
            Duration::from_secs(30),
            |s| {
                s.texts()
                    .iter()
                    .any(|t| t.contains("Access denied by Kubernetes RBAC"))
            },
        )
        .unwrap();
        if account == "list-only" {
            app.wait_until(
                "watch denial preserves permitted list",
                Duration::from_secs(30),
                |s| s.shows("same-name") && connected_as(s, "Limited access"),
            )
            .unwrap();
        }
        app.type_text("label:Namespaces", "kithscope-denied")
            .unwrap();
        app.press_key("enter").unwrap();
        app.wait_until(
            "denied manual namespace clears old rows",
            Duration::from_secs(30),
            |s| !s.shows("same-name") && connected_as(s, "Limited access") && shows_denial(s),
        )
        .unwrap();
        assert!(!app.screen().matches("label:Actions for same-name").unwrap());
        app.type_text("label:Namespaces", "kithscope-lab").unwrap();
        app.press_key("enter").unwrap();
        app.wait_state("text:same-name").unwrap();
        let expected = if account == "list-only" {
            "Limited access"
        } else {
            "Live"
        };
        app.wait_until(
            "recovered subscription shows its actual permission state",
            Duration::from_secs(30),
            |screen| connected_as(screen, expected),
        )
        .unwrap();
        eprintln!(
            "OWNED_COMPONENT account={account} manual_scope_permission_recovery=PASS native_rendering=NOT_TESTED"
        );
    }
}

#[test]
#[ignore = "Explicit owned cluster only; writes one ignored config with an invalid synthetic bearer token"]
fn owned_cluster_component_authentication_recovery() {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    struct OwnedConfig(std::path::PathBuf);
    impl Drop for OwnedConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let (root, identity) = owned_identity();
    let valid = readonly_config(&root, "inspector", &identity);
    let mut config: Value = serde_json::from_slice(&std::fs::read(&valid).unwrap()).unwrap();
    config["users"][0]["user"] =
        serde_json::json!({"token":"kithscope-explicit-invalid-fixture-token"});
    let path = valid.with_file_name(format!(
        "rejected-auth-test-{}.kubeconfig",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let rejected = OwnedConfig(path);
    file.write_all(&serde_json::to_vec(&config).unwrap())
        .unwrap();
    drop(file);
    let mut app = connected_component(&root, &identity, "inspector");
    select_component_connection(&mut app, &rejected.0, identity["context"].as_str().unwrap());
    app.wait_until(
        "authentication failure clears old rows",
        Duration::from_secs(30),
        |s| {
            !s.shows("same-name")
                && connected_as(s, "Authentication failed")
                && s.texts()
                    .iter()
                    .any(|t| t.contains("Authentication expired or rejected"))
        },
    )
    .unwrap();
    assert!(!app.screen().matches("label:Actions for same-name").unwrap());
    assert!(!app.shows("api-gateway-6f9c7b-x2h8n"));
    select_component_connection(&mut app, &valid, identity["context"].as_str().unwrap());
    app.wait_state("text:same-name").unwrap();
    app.wait_until(
        "valid credentials recover actual subscription to LIVE",
        Duration::from_secs(30),
        |screen| connected_as(screen, "Live"),
    )
    .unwrap();
    drop(app);
    drop(rejected);
    eprintln!(
        "OWNED_COMPONENT authentication_recovery_without_stale_rows=PASS native_rendering=NOT_TESTED"
    );
}

#[cfg(target_os = "macos")]
fn own_process_resources(root: &Path) -> Value {
    // Reuse the existing proc_pidinfo reader, without footprint/UI sampling.
    // The child inspects this explicit test PID; it emits counts, not FD paths.
    let output = Command::new("python3")
        .arg("-c")
        .arg("import runpy,sys,json; m=runpy.run_path(sys.argv[1]); print(json.dumps(m['inspect'](int(sys.argv[2]))))")
        .arg(root.join("native/scripts/sample-native-resources"))
        .arg(std::process::id().to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "explicit test PID resource sampling failed"
    );
    let observed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        Path::new(observed["executable"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        std::env::current_exe().unwrap().canonicalize().unwrap()
    );
    let fds = observed["open_fd_count"]
        .as_u64()
        .expect("numeric FD count");
    let threads = observed["os_thread_count"]
        .as_u64()
        .expect("numeric thread count");
    assert!(threads > 0, "a running test must have an OS thread");
    let kinds = observed["fd_types"].as_object().expect("FD kind counts");
    assert_eq!(
        kinds
            .values()
            .map(|v| v.as_u64().expect("numeric FD kind count"))
            .sum::<u64>(),
        fds
    );
    serde_json::json!({
        "fds": fds,
        "threads": threads,
        "fd_types": observed["fd_types"],
    })
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Explicit owned UUID, serial process and external watchdog required; observes real HTTPS FD/thread cleanup, not native UI"]
fn owned_cluster_service_socket_lifecycle() {
    let (root, identity) = owned_identity();
    let config = readonly_config(&root, "inspector", &identity);
    let context = identity["context"].as_str().unwrap();
    let mut baseline = None::<Value>;
    let mut drops_ms = Vec::new();
    let mut checkpoints = Vec::new();
    for lifetime in 0..=10 {
        let service = Service::new();
        service.connect(config.clone(), context.into(), vec!["kithscope-lab".into()]);
        await_state("healthy lifecycle target", || {
            service
                .view()
                .targets
                .iter()
                .any(|p| p.name.starts_with("healthy-"))
        });
        let target = service
            .view()
            .targets
            .iter()
            .find(|p| p.name.starts_with("healthy-"))
            .unwrap()
            .clone();
        let opens = if lifetime == 0 { 1 } else { 10 };
        for cycle in 0..opens {
            assert!(service.open_logs(target.clone(), "app".into(), false));
            await_state("actual nonempty HTTPS log stream", || {
                let v = service.log_view();
                v.status == "Streaming" && v.lines > 0
            });
            if cycle + 1 < opens {
                service.log_action(LogAction::Stop);
                await_state("network stream stopped", || {
                    service.log_view().status.starts_with("Stopped")
                });
                service.close_logs();
                assert_eq!(service.log_view().lines, 0);
            }
        }
        let active = own_process_resources(&root);
        let started = Instant::now();
        // Leave the final current stream and resource watch active. Drop must
        // join the runtime thread and release transport pools, not just hide UI.
        drop(service);
        drops_ms.push(started.elapsed().as_secs_f64() * 1000.);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut samples = Vec::new();
        loop {
            let observed = own_process_resources(&root);
            eprintln!("OWNED_LIFECYCLE_SAMPLE lifetime={lifetime} {observed}");
            samples.push(observed.clone());
            if let Some(base) = &baseline {
                if observed["fds"].as_u64().unwrap() <= base["fds"].as_u64().unwrap()
                    && observed["threads"].as_u64().unwrap() <= base["threads"].as_u64().unwrap()
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "OS FD/thread counts did not return to warm baseline: baseline={base}, samples={samples:?}"
                );
                std::thread::sleep(Duration::from_millis(100));
            } else {
                baseline = Some(observed);
                break;
            }
        }
        checkpoints.push(
            serde_json::json!({"lifetime":lifetime,"active":active,"post_drop_samples":samples}),
        );
    }
    eprintln!(
        "OWNED_LIFECYCLE {}",
        serde_json::json!({
            "pid": std::process::id(), "warmup_lifetimes":1, "measured_lifetimes":10,
            "measured_nonempty_log_opens":100, "baseline":baseline,
            "drop_ms_including_warmup":drops_ms, "checkpoints":checkpoints,
            "scope":"actual Service against owned HTTPS Kubernetes; OS FD/thread counts, not native rendering/memory/performance",
            "limitations":["OS threads are not Rust async task counts", "Sequential process counter observations", "Post-drop condition polling bounded to5s; external watchdog separately bounds a stuck join"]
        })
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Isolated serial process with external watchdog: adversarial owned local config only, no cluster"]
fn configuration_reference_shutdown_returns_resources() {
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("ca.pipe"));
            let _ = std::fs::remove_file(self.0.join("explicit.json"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let directory = std::env::temp_dir().join(format!(
        "kithscope-reference-shutdown-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&directory).unwrap();
    let fixture = Fixture(directory);
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(fixture.0.join("ca.pipe"))
            .status()
            .unwrap()
            .success()
    );
    let config = fixture.0.join("explicit.json");
    std::fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "apiVersion":"v1", "kind":"Config",
            "clusters":[{"name":"local-adversarial", "cluster":{
                "server":"https://127.0.0.1:1", "certificate-authority":"ca.pipe"
            }}],
            "users":[{"name":"synthetic", "user":{"token":"explicit-invalid-test-token"}}],
            "contexts":[{"name":"explicit-test", "context":{
                "cluster":"local-adversarial", "user":"synthetic"
            }}]
        }))
        .unwrap(),
    )
    .unwrap();
    // Warm only runtime creation/destruction, without any network/config access.
    drop(Service::new());
    let baseline = own_process_resources(&root);
    let service = Service::new();
    service.connect(config, "explicit-test".into(), vec![]);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let view = service.view();
        if view
            .status
            .contains("Referenced trust and credential paths must be regular files")
        {
            assert!(!view.connected);
            assert!(view.rows.is_empty());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Named-pipe CA reference did not produce a bounded actionable error; raw configuration omitted"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    drop(service);
    let drop_ms = started.elapsed().as_secs_f64() * 1000.;
    let after = own_process_resources(&root);
    assert!(after["fds"].as_u64().unwrap() <= baseline["fds"].as_u64().unwrap());
    assert!(after["threads"].as_u64().unwrap() <= baseline["threads"].as_u64().unwrap());
    eprintln!(
        "CONFIG_REFERENCE_CLEANUP {}",
        serde_json::json!({
            "case":"named-pipe CA reference", "network_connected":false,
            "baseline":baseline, "after_drop":after, "drop_ms":drop_ms,
            "native_ui":false
        })
    );
}

#[cfg(unix)]
#[test]
#[ignore = "Explicit UUID required; uses owned read-only CA/token copies in private ignored files"]
fn owned_cluster_referenced_ca_and_token_files() {
    use std::os::unix::fs::PermissionsExt;
    struct Files(std::path::PathBuf);
    impl Drop for Files {
        fn drop(&mut self) {
            for name in ["ca.pem", "token.txt", "explicit.json"] {
                let _ = std::fs::remove_file(self.0.join(name));
            }
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let (root, identity) = owned_identity();
    let original = readonly_config(&root, "inspector", &identity);
    let directory = root.join("native/artifacts").join(format!(
        "owned-file-credentials-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let files = Files(directory);
    // Copy only the identity-checked, dedicated read-only config. No credentials
    // cross command arguments, stdout or reports; all generated files are0600.
    let copy = Command::new("python3").arg("-c").arg(r#"
import base64,json,os,pathlib,sys
source=pathlib.Path(sys.argv[1]); target=pathlib.Path(sys.argv[2])
data=json.loads(source.read_text())
cluster=data['clusters'][0]['cluster']; user=data['users'][0]['user']
ca=base64.b64decode(cluster.pop('certificate-authority-data'),validate=True)
token=user.pop('token')
cluster['certificate-authority']='ca.pem'; user['tokenFile']='token.txt'
for name,payload in [('ca.pem',ca),('token.txt',token.encode()),('explicit.json',json.dumps(data).encode())]:
    fd=os.open(target/name,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    with os.fdopen(fd,'wb') as out: out.write(payload)
"#).arg(&original).arg(&files.0).output().unwrap();
    assert!(
        copy.status.success(),
        "private credential fixture construction failed; output omitted"
    );
    for name in ["ca.pem", "token.txt", "explicit.json"] {
        assert_eq!(
            std::fs::metadata(files.0.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    #[cfg(target_os = "macos")]
    drop(Service::new());
    #[cfg(target_os = "macos")]
    let baseline = own_process_resources(&root);
    let service = Service::new();
    service.connect(
        files.0.join("explicit.json"),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("file-credential actual Pod list", || {
        service.view().rows.len() >= 4
    });
    let target = service
        .view()
        .targets
        .iter()
        .find(|p| p.name.starts_with("healthy-"))
        .unwrap()
        .clone();
    for cycle in 0..100 {
        assert!(service.open_logs(target.clone(), "app".into(), false));
        await_state("file-credential actual current logs", || {
            let v = service.log_view();
            v.status == "Streaming" && v.lines > 0
        });
        if cycle < 99 {
            service.log_action(LogAction::Stop);
            await_state("file-credential logs stopped", || {
                service.log_view().status.starts_with("Stopped")
            });
            service.close_logs();
            assert_eq!(service.log_view().lines, 0);
        }
    }
    // Drop with the final token-authenticated stream/watch active to cover the
    // newly bounded middleware queue, not merely the visible empty log state.
    drop(service);
    #[cfg(target_os = "macos")]
    {
        let after = own_process_resources(&root);
        assert!(after["fds"].as_u64().unwrap() <= baseline["fds"].as_u64().unwrap());
        assert!(after["threads"].as_u64().unwrap() <= baseline["threads"].as_u64().unwrap());
        eprintln!("OWNED_FILE_RESOURCES baseline={baseline} after_drop={after} opens=100");
    }
    let removed_directory = files.0.clone();
    drop(files);
    assert!(
        !removed_directory.exists(),
        "private credential copies were not removed"
    );
    eprintln!(
        "OWNED_FILE_CREDENTIALS relative_ca_and_token=PASS real_https_list_and_logs=PASS nonempty_log_opens=100 private_copies_removed=true native_ui=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned cluster only; actual Connections/editor events update and restore a synthetic Pod"]
fn owned_cluster_component_safe_edit_journey() {
    fn replace_editor(app: &mut nsh_testing::Headless, document: &str) {
        app.type_text("label:Resource YAML draft", "").unwrap();
        app.press_key("mod+a").unwrap();
        let mut paste = nsh_core::PasteEvent::default();
        paste.text = document.into();
        app.paste("label:Resource YAML draft", &paste).unwrap();
    }
    fn review(app: &mut nsh_testing::Headless) {
        owned_identity(); // Recheck UUID, config hash, endpoint, node/container and kube-system UID.
        app.press("text:Validate & review").unwrap();
        app.wait_until(
            "server dry-run accepted for original target",
            Duration::from_secs(30),
            |s| {
                s.texts()
                    .iter()
                    .any(|text| text.starts_with("Dry-run accepted"))
            },
        )
        .unwrap();
        assert!(app.screen().enabled("text:Apply reviewed change").unwrap());
    }
    fn apply(app: &mut nsh_testing::Headless) {
        owned_identity();
        app.press("text:Apply reviewed change").unwrap();
        app.wait_until(
            "single explicit Apply refreshes original UID",
            Duration::from_secs(30),
            |s| {
                s.texts()
                    .iter()
                    .any(|text| text.starts_with("Applied and refreshed original resource UID"))
            },
        )
        .unwrap();
        assert!(!app.screen().enabled("text:Apply reviewed change").unwrap());
    }
    let (root, identity) = owned_identity();
    let config_path = readonly_config(&root, "editor", &identity);
    let mut app = crate::tsx::tests::start();
    app.press("label:Developer fixtures").unwrap();
    app.press("label:Manage connections").unwrap();
    fill_component_connection(
        &mut app,
        &config_path,
        identity["context"].as_str().unwrap(),
        "Owned TSX editor",
    );
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state("text:same-name").unwrap();
    app.press("label:Actions for same-name").unwrap();
    app.press("label:Open in tab").unwrap();
    app.wait_state("label:Close Pod · same-name").unwrap();
    app.press("label:Resource yaml").unwrap();
    app.wait_until(
        "captured page ready for editing",
        Duration::from_secs(20),
        |screen| screen.enabled("label:Edit resource YAML").unwrap_or(false),
    )
    .unwrap();
    app.press("label:Resource yaml").unwrap();
    app.press("label:Edit resource YAML").unwrap();
    app.wait_until(
        "immutable edit target loaded",
        Duration::from_secs(30),
        |s| {
            s.texts()
                .iter()
                .any(|text| text.starts_with("Edit desired configuration."))
        },
    )
    .unwrap();
    let original = copy_component_editor(&mut app, "Resource YAML draft");
    let before: Value = serde_saphyr::from_str(&original).unwrap();
    let uid = before["metadata"]["uid"].as_str().unwrap().to_owned();
    assert_eq!(before["metadata"]["name"], "same-name");
    assert_eq!(before["metadata"]["namespace"], "kithscope-lab");
    assert!(before.get("status").is_none());
    assert!(before["metadata"].get("managedFields").is_none());
    // The draft names its original target: context, namespace and UID.
    let shown = app.screen().texts();
    assert!(
        shown.iter().any(|text| {
            text.contains(&uid)
                && text.contains(identity["context"].as_str().unwrap())
                && text.contains("kithscope-lab")
        }),
        "edit target identity not shown: {shown:?}"
    );

    replace_editor(&mut app, "[malformed");
    owned_identity();
    app.press("text:Validate & review").unwrap();
    app.wait_until(
        "malformed edit is rejected without losing draft",
        Duration::from_secs(30),
        |s| {
            s.texts()
                .iter()
                .any(|text| text.starts_with("Malformed or over-complex YAML"))
        },
    )
    .unwrap();
    assert_eq!(
        copy_component_editor(&mut app, "Resource YAML draft"),
        "[malformed"
    );
    assert!(!app.screen().enabled("text:Apply reviewed change").unwrap());

    // Hidden browser shortcuts cannot redirect a live draft. Escape may clear
    // the editor's selection or dismiss the surface depending on focus, but
    // reopening must retain the exact local document without enabling Apply.
    app.press_key("mod+k").unwrap();
    assert!(app.screen().matches("label:Resource YAML draft").unwrap());
    assert_eq!(
        copy_component_editor(&mut app, "Resource YAML draft"),
        "[malformed"
    );
    app.press_key("escape").unwrap();
    if !app.screen().matches("label:Resource YAML draft").unwrap() {
        app.press("label:Resource yaml").unwrap();
        app.press("label:Edit resource YAML").unwrap();
        app.wait_state("label:Resource YAML draft").unwrap();
    }
    assert_eq!(
        copy_component_editor(&mut app, "Resource YAML draft"),
        "[malformed"
    );
    assert!(!app.screen().enabled("text:Apply reviewed change").unwrap());

    // A rebase keeps the malformed local document independently of the new base.
    app.press("text:Reload from cluster").unwrap();
    app.wait_until(
        "fresh UID-locked base retains prior malformed draft",
        Duration::from_secs(30),
        |screen| {
            screen
                .texts()
                .iter()
                .any(|text| text.starts_with("Fresh base loaded from the original UID."))
        },
    )
    .unwrap();
    assert_eq!(
        copy_component_editor(&mut app, "Retained local draft"),
        "[malformed"
    );
    let fresh_document = copy_component_editor(&mut app, "Resource YAML draft");
    let fresh_base: Value = serde_saphyr::from_str(&fresh_document).unwrap();
    assert_eq!(fresh_base["metadata"]["uid"], uid);
    let newer_local = format!("{fresh_document}\n# newer local draft after rebase\n");
    replace_editor(&mut app, &newer_local);
    let current_document = copy_component_editor(&mut app, "Resource YAML draft");
    assert!(current_document.contains("# newer local draft after rebase"));
    app.press("text:Reload from cluster").unwrap();
    app.wait_until(
        "second rebase refuses to overwrite either local draft",
        Duration::from_secs(30),
        |screen| {
            screen
                .texts()
                .iter()
                .any(|text| text.starts_with("A prior local copy is retained."))
        },
    )
    .unwrap();
    assert_eq!(
        copy_component_editor(&mut app, "Resource YAML draft"),
        current_document
    );
    assert_eq!(
        copy_component_editor(&mut app, "Retained local draft"),
        "[malformed"
    );
    app.press("text:Discard retained copy").unwrap();
    app.wait_for_gone("label:Retained local draft", Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        copy_component_editor(&mut app, "Resource YAML draft"),
        current_document
    );

    let marker = format!("verified-{}", std::process::id());
    let mut changed = fresh_base.clone();
    changed["metadata"]["annotations"]["kithscope.test/component-edit"] = serde_json::json!(marker);
    replace_editor(&mut app, &serde_saphyr::to_string(&changed).unwrap());
    review(&mut app);
    let difference = copy_component_editor(&mut app, "Review resource update");
    assert!(difference.contains("kithscope.test/component-edit") && difference.contains(&marker));
    app.press("text:Show exact submitted YAML").unwrap();
    let submitted: Value =
        serde_saphyr::from_str(&copy_component_editor(&mut app, "Review resource update")).unwrap();
    assert_eq!(submitted["metadata"]["uid"], uid);
    assert_eq!(
        submitted["metadata"]["resourceVersion"],
        fresh_base["metadata"]["resourceVersion"]
    );
    assert_eq!(
        submitted["metadata"]["annotations"]["kithscope.test/component-edit"],
        marker
    );
    // Returning from review retains the local edit and invalidates Apply.
    app.press("text:Back to draft").unwrap();
    app.wait_state("label:Resource YAML draft").unwrap();
    app.wait_for_gone("label:Review resource update", Duration::from_secs(5))
        .unwrap();
    assert!(!app.screen().enabled("text:Apply reviewed change").unwrap());
    assert!(copy_component_editor(&mut app, "Resource YAML draft").contains(&marker));
    review(&mut app);
    apply(&mut app);
    let result: Value =
        serde_saphyr::from_str(&copy_component_editor(&mut app, "Resource YAML draft")).unwrap();
    assert_eq!(result["metadata"]["uid"], uid);
    assert_eq!(
        result["metadata"]["annotations"]["kithscope.test/component-edit"],
        marker
    );
    assert_ne!(
        result["metadata"]["resourceVersion"],
        before["metadata"]["resourceVersion"]
    );

    app.press("text:Keep draft & close").unwrap();
    app.press("label:Resource yaml").unwrap();
    app.wait_state("label:Retained resource YAML").unwrap();
    // The factual viewer comes from the retained page's separate detail GET, not the
    // editor's successful PUT/result body or its local document. Metadata-only
    // changes must invalidate the cached inspector even when PodRow is equal.
    let deadline = Instant::now() + Duration::from_secs(30);
    let factual = loop {
        let document = copy_component_editor(&mut app, "Retained resource YAML");
        if let Ok(value) = serde_saphyr::from_str::<Value>(&document)
            && value["metadata"]["uid"] == uid
            && value["metadata"]["annotations"]["kithscope.test/component-edit"] == marker
        {
            break value;
        }
        assert!(
            Instant::now() < deadline,
            "factual retained-page YAML did not refresh the original UID annotation after Apply"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(factual["metadata"]["uid"], uid);
    assert_eq!(
        factual["metadata"]["annotations"]["kithscope.test/component-edit"],
        marker
    );
    app.press("label:Resource yaml").unwrap();
    app.press("label:Edit resource YAML").unwrap();
    app.wait_until(
        "fresh restoration draft from same UID",
        Duration::from_secs(30),
        |s| {
            s.texts()
                .iter()
                .any(|text| text.starts_with("Edit desired configuration."))
        },
    )
    .unwrap();
    let mut restore: Value =
        serde_saphyr::from_str(&copy_component_editor(&mut app, "Resource YAML draft")).unwrap();
    match before["metadata"].get("annotations") {
        Some(annotations) => {
            restore["metadata"]["annotations"] = annotations.clone();
        }
        None => {
            restore["metadata"]
                .as_object_mut()
                .unwrap()
                .remove("annotations");
        }
    }
    replace_editor(&mut app, &serde_saphyr::to_string(&restore).unwrap());
    review(&mut app);
    apply(&mut app);
    let restored: Value =
        serde_saphyr::from_str(&copy_component_editor(&mut app, "Resource YAML draft")).unwrap();
    assert_eq!(restored["metadata"]["uid"], uid);
    assert_eq!(
        restored["metadata"].get("annotations"),
        before["metadata"].get("annotations")
    );
    eprintln!(
        "OWNED_COMPONENT real_connections_context_discovery_yaml_copy_malformed_rebase_retention_diff_explicit_apply_factual_refresh_restore=PASS native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned cluster only; read-only real Service multicontainer logs, no native rendering"]
fn owned_cluster_multicontainer_logs() {
    use kithscope_core::log_format::{HighlightKind, SearchMode, Severity, SeverityFilter};
    fn snapshot(service: &Service, generation: u64) -> crate::log_export::Snapshot {
        let mut pending = service.export_logs(generation);
        let mut received = None;
        await_state(
            "bounded immutable aggregate export snapshot",
            || match pending.try_recv() {
                Ok(result) => {
                    received = Some(result.expect("current session export accepted"));
                    true
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => false,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    panic!("export worker closed unexpectedly")
                }
            },
        );
        received.unwrap()
    }
    let (root, identity) = owned_identity();
    let service = Service::new();
    service.connect(
        readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("healthy Pod for explicit multicontainer logs", || {
        service
            .view()
            .targets
            .iter()
            .any(|target| target.name.starts_with("healthy-"))
    });
    let target = service
        .view()
        .targets
        .iter()
        .find(|target| target.name.starts_with("healthy-"))
        .unwrap()
        .clone();
    assert!(service.open_logs(target.clone(), "app".into(), false));
    await_state("first explicit app-container stream", || {
        let view = service.log_view();
        view.sources == vec![format!("{}/app", target.name)]
            && view.text.contains("kithscope healthy sequence=")
    });
    let single_generation = service.log_view().generation;
    service
        .change_log_aggregation(vec!["app".into(), "sidecar".into()])
        .unwrap();
    let labels = vec![
        format!("{}/app", target.name),
        format!("{}/sidecar", target.name),
    ];
    await_state("both real bounded aggregate sources and content", || {
        let view = service.log_view();
        view.generation != single_generation
            && view.sources == labels
            && view.status == "Streaming"
            && view.text.contains(&labels[0])
            && view.text.contains(&labels[1])
            && view.text.contains("kithscope healthy sequence=")
            && view.text.contains("kithscope sidecar")
    });
    let aggregate = service.log_view();
    assert_eq!(
        aggregate.sources.len(),
        2,
        "exactly two selected streams are configured"
    );
    assert!(
        aggregate.lines <= 20_000
            && aggregate.bytes <= 8 * 1024 * 1024
            && aggregate.text.len() <= 32 * 1024
    );
    assert!(
        aggregate
            .ordering
            .starts_with("Timestamp order within this retained page")
    );
    assert!(
        aggregate
            .highlights
            .iter()
            .any(|span| span.kind == HighlightKind::Source)
    );
    assert!(
        !aggregate
            .highlights
            .iter()
            .any(|span| matches!(span.kind, HighlightKind::Severity(_))),
        "unknown synthetic text must not invent severity"
    );
    assert!(
        service
            .change_log_aggregation(vec!["app".into(), "app".into()])
            .is_err()
    );
    assert!(
        service
            .change_log_aggregation((0..9).map(|i| format!("extra{i}")).collect())
            .is_err()
    );
    assert_eq!(
        service.log_view().generation,
        aggregate.generation,
        "invalid source selections never reconnect streams"
    );

    let query = "kithscope (healthy sequence=[0-9]+|sidecar)".to_owned();
    service.log_action(LogAction::SearchOptions {
        query: query.clone(),
        mode: SearchMode::Regex,
        severity: SeverityFilter::Unknown,
    });
    await_state(
        "regex matches unknown-format lines from both sources",
        || {
            let view = service.log_view();
            view.search_mode == SearchMode::Regex
                && view.severity == SeverityFilter::Unknown
                && view.text.contains("kithscope healthy sequence=")
                && view.text.contains("kithscope sidecar")
                && view
                    .highlights
                    .iter()
                    .any(|span| span.kind == HighlightKind::Search)
        },
    );
    service.log_action(LogAction::SearchOptions {
        query: query.clone(),
        mode: SearchMode::Regex,
        severity: SeverityFilter::Only(Severity::Error),
    });
    await_state(
        "honest severity filtering hides unknown lines without losing raw data",
        || {
            let view = service.log_view();
            view.severity == SeverityFilter::Only(Severity::Error)
                && view.text.is_empty()
                && view.lines > 0
        },
    );
    let retained = snapshot(&service, aggregate.generation);
    assert_eq!(retained.source_labels, labels);
    assert_eq!(retained.lines.len(), retained.line_sources.len());
    assert!(
        retained.context.contains(&target.uid)
            && retained.context.contains("kithscope-lab")
            && retained.context.contains("current instance")
    );
    for (source, marker) in [(0, "kithscope healthy sequence="), (1, "kithscope sidecar")] {
        assert!(
            retained
                .lines
                .iter()
                .zip(&retained.line_sources)
                .any(|(line, index)| *index == source && line.contains(marker)),
            "export includes both retained raw sources while display filter has no matches"
        );
    }
    assert!(
        retained.lines.iter().all(|line| !line.starts_with('[')),
        "source decoration remains separate from retained raw text"
    );
    let path = root.join("native/artifacts").join(format!(
        "aggregate-export-{}-{}.log",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    crate::log_export::write_snapshot(&path, &retained).unwrap();
    let exported = std::fs::read_to_string(&path).unwrap();
    assert!(
        exported.contains("retained-buffer-only")
            && exported.contains("regardless of search or displayed page")
            && exported.contains("Earlier/unavailable history")
    );
    assert!(
        labels
            .iter()
            .all(|label| exported.contains(&format!("[{label}] ")))
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::remove_file(path).unwrap();

    service.log_action(LogAction::SearchOptions {
        query,
        mode: SearchMode::Regex,
        severity: SeverityFilter::Unknown,
    });
    await_state("unknown-format fallback restored", || {
        service.log_view().severity == SeverityFilter::Unknown
            && !service.log_view().text.is_empty()
    });
    service.log_action(LogAction::SearchOptions {
        query: "[".into(),
        mode: SearchMode::Regex,
        severity: SeverityFilter::All,
    });
    await_state(
        "invalid regex preserves prior valid search and severity",
        || {
            let view = service.log_view();
            !view.search_error.is_empty()
                && view.severity == SeverityFilter::Unknown
                && view.text.contains("kithscope sidecar")
        },
    );
    let before_scope = service.log_view();
    service.scope(Kind::Pods, vec!["kithscope-denied".into()]);
    await_state(
        "browser changes to denied scope without redirecting streams",
        || service.view().rows.is_empty() && service.view().status.starts_with("Access/error"),
    );
    await_state(
        "original aggregate continues after browser namespace change",
        || service.log_view().lines > before_scope.lines,
    );
    let after_scope = service.log_view();
    assert_eq!(after_scope.generation, aggregate.generation);
    assert_eq!(after_scope.context, aggregate.context);
    assert_eq!(after_scope.sources, labels);
    assert!(
        after_scope.context.contains("kithscope-lab") && after_scope.context.contains(&target.name)
    );
    service.log_action(LogAction::Stop);
    await_state(
        "both aggregate transports stopped with retained data",
        || service.log_view().status == "Stopped · retained buffer",
    );
    assert!(service.log_view().lines > 0);
    let stopped = snapshot(&service, aggregate.generation);
    assert_eq!(stopped.source_labels, labels);
    assert!(stopped.context.contains(&target.uid));
    service.close_logs();
    assert_ne!(service.log_view().generation, aggregate.generation);
    assert!(service.log_view().text.is_empty());
    drop(service); // Joins the owned runtime; no platform FD or native rendering claim.
    eprintln!(
        "OWNED_SERVICE multicontainer_labels_regex_unknown_severity_raw_export_scope_retention_stop_close=PASS streams=2 cluster_mutations=0 native_rendering=NOT_TESTED"
    );
}

#[cfg(unix)]
#[test]
#[ignore = "Explicit owned cluster only; accepted edit client survives changes to its private copied config"]
fn owned_cluster_edit_uses_accepted_client_without_config_reread() {
    use std::{
        fs::{DirBuilder, OpenOptions},
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    };
    struct PrivateConfig(std::path::PathBuf);
    impl Drop for PrivateConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("explicit.kubeconfig"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let (root, identity) = owned_identity();
    let original = readonly_config(&root, "inspector", &identity);
    let original_bytes = std::fs::read(&original).unwrap();
    let directory = root.join("native/artifacts").join(format!(
        "accepted-edit-client-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    DirBuilder::new().mode(0o700).create(&directory).unwrap();
    let private = PrivateConfig(directory);
    assert_eq!(
        std::fs::metadata(&private.0).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let copied = private.0.join("explicit.kubeconfig");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&copied)
        .unwrap();
    file.write_all(&original_bytes).unwrap();
    file.sync_all().unwrap();
    drop(file);
    assert_eq!(
        std::fs::metadata(&copied).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let service = Service::new();
    service.connect(
        copied.clone(),
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state(
        "accepted copied-config client publishes original same-name UID",
        || {
            service.view().connected
                && service
                    .view()
                    .targets
                    .iter()
                    .any(|target| target.name == "same-name")
        },
    );
    let target = service
        .view()
        .targets
        .iter()
        .find(|target| target.name == "same-name")
        .unwrap()
        .clone();
    // Corrupt only the test-owned reference. Existing accepted clients must not
    // reopen it, retarget a draft or fall back to another kubeconfig.
    std::fs::write(&copied, "[invalid YAML in test-owned reference").unwrap();
    assert!(
        kithscope_kube::discover_contexts(&copied).is_err(),
        "the copied reference is actually malformed"
    );
    let accepted = service
        .edit_connection(&target)
        .expect("clone accepted current client without rereading source");
    assert_eq!(
        accepted.context.as_ref(),
        identity["context"].as_str().unwrap()
    );
    assert_eq!(
        accepted.endpoint.as_ref(),
        identity["endpoint"]
            .as_str()
            .unwrap()
            .strip_prefix("https://")
            .unwrap()
    );
    let draft = service
        .edit_runtime()
        .block_on(accepted.prepare_edit(&target))
        .unwrap();
    assert_eq!(draft.target.uid, target.uid);
    assert_eq!(draft.target.namespace, "kithscope-lab");
    assert_eq!(draft.target.name, "same-name");
    assert_eq!(draft.target.stamp, target.stamp);
    assert!(!draft.resource_version.is_empty());
    assert!(draft.yaml.contains(&target.uid));
    service.disconnect();
    assert!(
        service.edit_connection(&target).is_none(),
        "disconnect invalidates old target before another service publication"
    );
    let disconnected = service.view();
    assert_eq!(disconnected.status, "Disconnected");
    assert!(!disconnected.connected);
    assert!(
        disconnected.rows.is_empty() && disconnected.targets.is_empty(),
        "disconnect immediately removes stale browser resources"
    );
    assert!(disconnected.resource_state.is_none());
    drop(accepted);
    drop(service);
    assert!(
        std::fs::read(&original).unwrap() == original_bytes,
        "original inspector credential file remains byte-for-byte unchanged"
    );
    drop(private);
    assert!(
        !copied.exists() && !copied.parent().unwrap().exists(),
        "only the private copied reference and its directory were removed"
    );
    eprintln!(
        "OWNED_SERVICE accepted_client_no_kubeconfig_reread_disconnect_stale_rejection=PASS cluster_mutations=0 native_rendering=NOT_TESTED"
    );
}

/// Only this dedicated harness mounts the local publication control. It changes
/// one presentation snapshot, never Service requests or the connected cluster.
#[nsh_core::element::component]
fn YamlPublicationApp() -> impl nsh_core::element::IntoElement {
    use nsh_core::prelude::*;
    let app = super::embedded_workspace(true);
    let state = use_context::<crate::workspace::State>().expect("test-only app State context");
    let publications = signal(0_u32);
    view()
        .flex_1()
        .child(app)
        .child(embedded_connect_button(state))
        .child(
            nsh_base::button()
                .h(px(28.))
                .accessibility_label("Publish unrelated live-view status")
                .on_press(move || {
                    let mut next = state.kube_view.get().as_ref().clone();
                    next.revision = next.revision.wrapping_add(1);
                    next.context = format!("{} · local status probe", next.context);
                    next.status = "Unrelated local status publication".into();
                    state.kube_view.set(std::sync::Arc::new(next));
                    publications.update(|count| *count += 1);
                })
                .child(text(move || {
                    format!("Unrelated publications: {}", publications.get())
                })),
        )
}

#[test]
#[ignore = "Explicit owned cluster only; local component snapshot publication preserves YAML search"]
fn owned_cluster_component_yaml_search_survives_unrelated_publication() {
    use nsh_core::{Size, element::Root, prelude::*};
    let (root, identity) = owned_identity();
    let config = nsh_engine::EngineConfig {
        viewport: Size::new(px(1440.), px(900.)),
        environment: nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            ..Default::default()
        },
        ..nsh_engine::EngineConfig::new(Root::of::<YamlPublicationApp>())
    };
    let mut app = nsh_testing::Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.wait_state("text:api-gateway-6f9c7b-x2h8n").unwrap();
    connect_embedded(
        &mut app,
        &readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap(),
    );
    app.wait_state("text:same-name").unwrap();
    inspect_row(&mut app, "same-name");
    app.wait_state("label:Pod details").unwrap();

    // Observe actual mount identity so reconstructing a search field with a
    // coincidentally restored string cannot masquerade as subtree retention.
    let observed = std::sync::Arc::new(std::sync::Mutex::new((
        Vec::<nsh_core::NodeId>::new(),
        Vec::<nsh_core::NodeId>::new(),
    )));
    let seen = observed.clone();
    app.observe(move |_, batch| {
        let mut state = seen.lock().unwrap();
        for item in &batch.items {
            let labelled = match item {
                nsh_core::MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some("Find in document") =>
                {
                    Some(*id)
                }
                nsh_core::MountItem::AccessibilityLabel { id, label }
                    if label.as_deref() == Some("Find in document") =>
                {
                    Some(*id)
                }
                _ => None,
            };
            if let Some(id) = labelled
                && !state.0.contains(&id)
            {
                state.0.push(id);
            }
            if let nsh_core::MountItem::Delete { id } = item {
                state.1.push(*id);
            }
        }
    });
    app.press("label:YAML").unwrap();
    app.wait_state("label:Resource YAML").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let document = loop {
        let document = copy_component_editor(&mut app, "Resource YAML");
        if let Ok(value) = serde_saphyr::from_str::<Value>(&document)
            && value["metadata"]["name"] == "same-name"
            && value["metadata"]["uid"]
                .as_str()
                .is_some_and(|uid| !uid.is_empty())
        {
            break document;
        }
        assert!(
            Instant::now() < deadline,
            "factual YAML was not available for search-retention regression"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    app.type_text("label:Find in document", "same-name")
        .unwrap();
    assert_eq!(
        app.screen().input_text("label:Find in document").unwrap(),
        Some("same-name")
    );
    let original_id = {
        let state = observed.lock().unwrap();
        assert_eq!(
            state.0.len(),
            1,
            "one factual YAML search field was mounted"
        );
        state.0[0]
    };
    app.press("label:Publish unrelated live-view status")
        .unwrap();
    app.wait_state("text:Unrelated publications: 1").unwrap();
    assert_eq!(
        app.screen().input_text("label:Find in document").unwrap(),
        Some("same-name"),
        "unrelated live context/status publication must retain the current query"
    );
    assert_eq!(
        copy_component_editor(&mut app, "Resource YAML"),
        document,
        "unrelated snapshot publication must not change factual YAML"
    );
    assert_eq!(
        app.screen().input_text("label:Find in document").unwrap(),
        Some("same-name")
    );
    {
        let state = observed.lock().unwrap();
        assert_eq!(
            state.0,
            vec![original_id],
            "the inspector search field was not remounted"
        );
        assert!(
            !state.1.contains(&original_id),
            "the original inspector search field was not deleted"
        );
    }

    eprintln!(
        "OWNED_COMPONENT yaml_search_unrelated_context_status_publication=PASS inspector_query_mount_identity_retained=true cluster_mutations=0 native_rendering=NOT_TESTED"
    );
}

/// This dedicated wrapper only exposes worker-published typed log options. The
/// production handlers still own every source/mode action; the probe sends none.
#[nsh_core::element::component]
fn LogModePublicationApp() -> impl nsh_core::element::IntoElement {
    use kithscope_core::log_format::{SearchMode, Severity, SeverityFilter, TimestampDisplay};
    use nsh_core::prelude::*;
    let app = super::embedded_workspace(true);
    let state = use_context::<crate::workspace::State>().expect("test-only app State context");
    view().flex_1().child(app).child(embedded_connect_button(state)).child(
        text(move || {
            let logs = state.log_view.get();
            let healthy = state.kube_view.with(|view| {
                view.targets.iter().find(|target| target.name.starts_with("healthy-"))
                    .map(|target| target.name.clone())
            });
            format!("Log mode probe: {}", serde_json::json!({
                "healthy": healthy,
                "generation": logs.generation,
                "context": logs.context,
                "status": logs.status,
                "sources": logs.sources,
                "regex": logs.search_mode == SearchMode::Regex,
                "warn": logs.severity == SeverityFilter::AtLeast(Severity::Warn),
                "hidden_timestamps": logs.display_options.timestamps == TimestampDisplay::Hidden,
                "structured": logs.display_options.structured,
                "search_error": logs.search_error,
            }))
        }).h(px(20.)).text_size(px(9.)),
    )
}

fn log_mode_probe(screen: &nsh_testing::Screen) -> Option<Value> {
    screen
        .texts()
        .into_iter()
        .find_map(|text| serde_json::from_str(text.strip_prefix("Log mode probe: ")?).ok())
}

#[test]
#[ignore = "Explicit owned cluster only; actual log-mode/source component handlers, read-only API"]
fn owned_cluster_component_log_modes_survive_source_changes() {
    use nsh_core::{Size, element::Root, prelude::*};
    fn modes_retained(snapshot: &Value) -> bool {
        ["regex", "warn", "hidden_timestamps", "structured"]
            .iter()
            .all(|key| snapshot[*key] == true)
            && snapshot["search_error"] == ""
    }
    fn await_source(
        app: &mut nsh_testing::Headless,
        prior: u64,
        healthy: &str,
        containers: &[&str],
        previous: bool,
    ) -> Value {
        let expected = containers
            .iter()
            .map(|container| {
                format!(
                    "{healthy}/{container}{}",
                    if previous { " · previous" } else { "" }
                )
            })
            .collect::<Vec<_>>();
        app.wait_until(
            "new source worker publication retains all selected UI log modes",
            Duration::from_secs(30),
            |screen| {
                log_mode_probe(screen).is_some_and(|snapshot| {
                    snapshot["generation"]
                        .as_u64()
                        .is_some_and(|generation| generation > prior)
                        && snapshot["sources"] == serde_json::json!(expected)
                        && snapshot["context"].as_str().is_some_and(|context| {
                            context.contains("kithscope-lab")
                                && context.contains(healthy)
                                && context.ends_with(if previous { "previous" } else { "current" })
                        })
                        && modes_retained(&snapshot)
                })
            },
        )
        .unwrap();
        let snapshot = log_mode_probe(app.screen()).unwrap();
        app.press("label:Log display options").unwrap();
        assert!(app.screen().selected("label:Regex").unwrap());
        assert!(
            app.screen()
                .selected("label:Structured log format")
                .unwrap()
        );
        assert!(app.screen().selected("label:Hide log timestamps").unwrap());
        app.press_key("escape").unwrap();
        snapshot
    }
    let (root, identity) = owned_identity();
    let config = nsh_engine::EngineConfig {
        viewport: Size::new(px(1440.), px(900.)),
        environment: nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            ..Default::default()
        },
        ..nsh_engine::EngineConfig::new(Root::of::<LogModePublicationApp>())
    };
    let mut app = nsh_testing::Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.wait_state("text:api-gateway-6f9c7b-x2h8n").unwrap();
    connect_embedded(
        &mut app,
        &readonly_config(&root, "inspector", &identity),
        identity["context"].as_str().unwrap(),
    );
    app.wait_until(
        "healthy two-container Pod is published by the original browser",
        Duration::from_secs(30),
        |screen| {
            log_mode_probe(screen).is_some_and(|snapshot| {
                snapshot["healthy"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("healthy-"))
            })
        },
    )
    .unwrap();
    let healthy = log_mode_probe(app.screen()).unwrap()["healthy"]
        .as_str()
        .unwrap()
        .to_owned();
    app.press(&format!("label:Logs for {healthy}")).unwrap();
    app.wait_until(
        "initial current app-container log session",
        Duration::from_secs(30),
        |screen| {
            log_mode_probe(screen).is_some_and(|snapshot| {
                snapshot["generation"]
                    .as_u64()
                    .is_some_and(|generation| generation > 0)
                    && snapshot["sources"] == serde_json::json!([format!("{healthy}/app")])
            })
        },
    )
    .unwrap();
    app.wait_state("label:Log container").unwrap();
    app.type_text("label:Find in logs", "kithscope (healthy|sidecar)")
        .unwrap();
    app.press("label:Regex").unwrap();
    app.press("label:Log level filter").unwrap();
    app.press("label:Filter logs: Warn & error").unwrap();
    app.press("label:Log display options").unwrap();
    for label in ["Structured log format", "Hide log timestamps"] {
        app.press(&format!("label:{label}")).unwrap();
    }
    app.press_key("escape").unwrap();
    app.wait_until(
        "worker accepts regex/severity/JSON/timestamp controls before source changes",
        Duration::from_secs(30),
        |screen| log_mode_probe(screen).is_some_and(|snapshot| modes_retained(&snapshot)),
    )
    .unwrap();
    let initial = log_mode_probe(app.screen()).unwrap();

    app.press("label:Log container").unwrap();
    app.wait_state("label:Log container choices >> text:sidecar")
        .unwrap();
    app.press("label:Log container choices >> text:sidecar")
        .unwrap();
    let sidecar = await_source(
        &mut app,
        initial["generation"].as_u64().unwrap(),
        &healthy,
        &["sidecar"],
        false,
    );

    app.press("label:Select containers to aggregate").unwrap();
    app.wait_state("text:Choose 2–8 containers from this Pod.")
        .unwrap();
    app.press("label:Aggregate container choices >> text:app")
        .unwrap();
    app.press("label:Aggregate container choices >> text:sidecar")
        .unwrap();
    app.press("text:Show combined logs").unwrap();
    app.wait_for_gone(
        "text:Choose 2–8 containers from this Pod.",
        Duration::from_secs(5),
    )
    .unwrap();
    let aggregate = await_source(
        &mut app,
        sidecar["generation"].as_u64().unwrap(),
        &healthy,
        &["app", "sidecar"],
        false,
    );

    // Healthy fixture containers need no terminated instance. Even an honest
    // previous-log unavailable result must retain the chosen presentation modes.
    app.press("label:Previous container logs").unwrap();
    let previous = await_source(
        &mut app,
        aggregate["generation"].as_u64().unwrap(),
        &healthy,
        &["sidecar"],
        true,
    );
    assert!(
        app.screen()
            .selected("label:Previous container logs")
            .unwrap()
    );
    app.press("label:Current container logs").unwrap();
    let current = await_source(
        &mut app,
        previous["generation"].as_u64().unwrap(),
        &healthy,
        &["sidecar"],
        false,
    );
    assert!(
        !app.screen()
            .selected("label:Previous container logs")
            .unwrap()
    );
    // Existing source changes intentionally clear query text; mode selections
    // remain independent of that fresh-source search reset.
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("")
    );
    app.press("label:Stop log stream").unwrap();
    app.wait_until(
        "explicit stop preserves modes on the final original-source session",
        Duration::from_secs(10),
        |screen| {
            log_mode_probe(screen).is_some_and(|snapshot| {
                snapshot["generation"] == current["generation"]
                    && modes_retained(&snapshot)
                    && snapshot["status"]
                        .as_str()
                        .is_some_and(|status| status.starts_with("Stopped"))
            })
        },
    )
    .unwrap();
    app.press("label:Close logs").unwrap();
    eprintln!(
        "OWNED_COMPONENT log_modes_retained_single_aggregate_previous_current=PASS cluster_mutations=0 native_rendering=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned UUID; real TSX bytecode/native-component subscription and target-bound logs; no native rendering"]
fn owned_tsx_subscription_and_target_action() {
    let (root, identity) = owned_identity();
    let config_path = readonly_config(&root, "inspector", &identity);
    let mut app = crate::tsx::tests::start();
    let reader = observe_native_reader(&mut app);
    app.press("label:Developer fixtures").unwrap();
    app.press("label:Manage connections").unwrap();
    app.wait_state("label:Kubeconfig path").unwrap();
    fill_component_connection(
        &mut app,
        &config_path,
        identity["context"].as_str().unwrap(),
        "Owned TSX inspector",
    );
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state("text:same-name").unwrap();
    let service = Service::new();
    service.connect(
        config_path,
        identity["context"].as_str().unwrap().into(),
        vec!["kithscope-lab".into()],
    );
    await_state("owned TSX fixture ready", || service.view().rows.len() >= 4);
    let crash = service
        .view()
        .targets
        .iter()
        .find(|t| t.name.starts_with("crashing-"))
        .unwrap()
        .clone();
    app.wait_state(&format!("label:Actions for {}", crash.name))
        .unwrap();
    app.press(&format!("label:Actions for {}", crash.name))
        .unwrap();
    app.press("label:Current logs").unwrap();
    app.wait_state(&format!("text:Logs · kithscope-lab / {}", crash.name))
        .unwrap();
    app.press("text:Previous").unwrap();
    app.wait_until(
        "owned previous log page through TSX host",
        Duration::from_secs(20),
        |_| reader.text().is_some_and(|t| t.contains("failure exit=42")),
    )
    .unwrap();
    let (reader_id, before) = reader.identity();
    app.press("label:/^Work tab Logs/").unwrap();
    app.wait_state("label:Close logs").unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state("label:Close pods").unwrap();
    let (after_id, after) = reader.identity();
    assert_eq!(reader_id, after_id, "dock/tab keeps the native reader");
    assert_eq!(
        before["generation"], after["generation"],
        "presentation does not restart ingestion"
    );
    assert_eq!(before["reset"], after["reset"]);
    assert!(reader.text().unwrap().contains("failure exit=42"));
    app.press(&format!("label:Actions for {}", crash.name))
        .unwrap();
    app.press("label:Inspect resource").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Current logs for container app")
        .unwrap();
    app.wait_state("text:Containers").unwrap();
    app.wait_state(&format!("text:{}", crash.uid)).unwrap();
    app.press("label:Deployments").unwrap();
    app.wait_state("label:Search deployments").unwrap();
    app.press(&format!("label:Work tab Pod · {}", crash.name))
        .unwrap();
    app.press("label:Refresh resource").unwrap();
    app.wait_state("text:Containers").unwrap();
    app.wait_state(&format!("text:{}", crash.uid)).unwrap();
    app.press("label:Owned TSX inspector · Live").unwrap();
    app.press("role:option[/^Owned TSX inspector · .* · Live$/]")
        .unwrap();
    app.press("label:Refresh resource").unwrap();
    app.wait_state("text:Containers").unwrap();
    app.wait_state(&format!("text:{}", crash.uid)).unwrap();
    app.press("label:Previous logs for container app").unwrap();
    app.wait_until(
        "retained page original logs after browser kind change",
        Duration::from_secs(20),
        |_| reader.text().is_some_and(|t| t.contains("failure exit=42")),
    )
    .unwrap();
    app.press(&format!("label:Work tab Pod · {}", crash.name))
        .unwrap();
    app.wait_state("label:Open related Deployment / crashing")
        .unwrap();
    app.press("label:Open related Deployment / crashing")
        .unwrap();
    app.wait_state("label:Close Deployment · crashing").unwrap();
    app.wait_state(&format!("label:Open related Pod / {}", crash.name))
        .unwrap();
    app.press(&format!("label:Open related Pod / {}", crash.name))
        .unwrap();
    app.wait_state(&format!("text:{}", crash.uid)).unwrap();
    app.wait_state("label:Current logs for container app")
        .unwrap();
    app.press("label:Resource events").unwrap();
    app.wait_state("text:Events for this resource").unwrap();
    app.press("label:Resource yaml").unwrap();
    app.wait_state("label:Retained resource YAML").unwrap();
    let factual: Value =
        serde_saphyr::from_str(&copy_component_editor(&mut app, "Retained resource YAML")).unwrap();
    assert_eq!(factual["metadata"]["uid"], crash.uid);
    app.press("label:Resource overview").unwrap();
    println!(
        "OWNED_TSX subscription=PASS target_bound_previous_logs=PASS persistent_reader=PASS retained_uid_page_after_kind_change=PASS captured_page_logs=PASS explicit_browsing_reconnect=PASS owner_related_uid_navigation=PASS captured_events_yaml=PASS native_rendering=NOT_TESTED cluster_mutations=0"
    );
}
