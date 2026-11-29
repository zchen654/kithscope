//! The shipped TSX app's own Pod shell and port-forward journeys on the owned
//! kind cluster, inside one approved run namespace (M3 exit). Real API and
//! real Rust services; not native rendering.
//!
//! The run namespace holds the harness's `fixture-service`. The app itself
//! creates `fixture-pod` and `fixture-statefulset` through New resource, each
//! reserved and then claimed through the harness so cleanup owns it. Busybox
//! 1.29's interactive shell crashes on arm64, so the shell container runs bash
//! from kind's cached local-path helper image; busybox serves HTTP. Nothing is
//! pulled. Writes stay in the run namespace: the two creates, exec, a loopback
//! forward and one reviewed Delete of the StatefulSet's Pod, which its
//! controller recreates under the same name.
use crate::owned_cluster_tests::{manage_connections, owned_identity, state_dir};
use crate::test_wait::StateWait;
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const PINNED_UUID: &str = "0e4fdba0-50bf-4c0a-bc66-8c898ce4c403";
const BUSYBOX: &str = "registry.k8s.io/e2e-test-images/busybox:1.29-4";
const BASH: &str = "docker.io/kindest/local-path-helper:v20260131-7181c60a";

fn uuid() -> String {
    std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_UUID").unwrap_or_default()
}

fn container(name: &str, image: &str, command: &[&str]) -> Value {
    serde_json::json!({
        "name": name, "image": image, "imagePullPolicy": "Never", "command": command,
        "resources": {"requests": {"cpu": "10m", "memory": "16Mi"}, "limits": {"cpu": "100m", "memory": "32Mi"}},
        "securityContext": {"allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true,
            "capabilities": {"drop": ["ALL"]}, "seccompProfile": {"type": "RuntimeDefault"}}
    })
}

/// bash waits on an open stdin, so the container idles until deleted.
fn bash_container() -> Value {
    let mut c = container(
        "app",
        BASH,
        &["bash", "-c", "while read -r line; do :; done"],
    );
    c["stdin"] = Value::Bool(true);
    c
}

/// The StatefulSet's bash container declares a port (nothing listens) so its
/// inspector offers a forward that must stop when the Pod is replaced.
fn probe_container() -> Value {
    let mut c = bash_container();
    c["ports"] = serde_json::json!([{"name": "probe", "containerPort": 8080, "protocol": "TCP"}]);
    c
}

fn pod_spec(containers: Vec<Value>) -> Value {
    serde_json::json!({
        "automountServiceAccountToken": false, "terminationGracePeriodSeconds": 5,
        "securityContext": {"runAsNonRoot": true, "runAsUser": 65534, "fsGroup": 65534},
        "containers": containers
    })
}

fn labels(run: &str, fixture: &str) -> Value {
    serde_json::json!({"kithscope.test/owner": uuid(), "kithscope.test/acceptance-run": run, "kithscope.test/fixture": fixture})
}

/// `reserve-resource` or `claim-resource` through the acceptance harness.
fn harness(root: &Path, run: &str, args: &[&str]) {
    let out = Command::new("python3")
        .arg(root.join("native/test-cluster/acceptance.py"))
        .args(args)
        .args(["--uuid", &uuid(), "--run-id", run])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "harness {} refused: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
}

fn is_uid(t: &str) -> bool {
    t.len() == 36
        && t.chars().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// Creates `body` through New resource (⌘N) after a reviewed dry run. The
/// harness reserves the name just before Create and claims the UID the new
/// tab shows, so a failed draft leaves no reservation.
fn create(
    app: &mut nsh_testing::Headless,
    root: &Path,
    run: &str,
    kind: &str,
    name: &str,
    body: &Value,
) {
    app.press("label:Pods").unwrap();
    app.wait_state("label:Namespaces").unwrap();
    app.press_key("mod+n").unwrap();
    app.wait_state("label:Generic resource draft").unwrap();
    shows_part(app, "draft template loaded", "apiVersion:", 30);
    // The editor is read-only while the workflow is busy; replace until it holds the body.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        app.type_text("label:Generic resource draft", "").unwrap();
        app.press_key("mod+a").unwrap();
        let mut paste = nsh_core::PasteEvent::default();
        paste.text = body.to_string();
        app.paste("label:Generic resource draft", &paste).unwrap();
        app.type_text("label:Generic resource draft", "").unwrap();
        app.press_key("mod+a").unwrap();
        app.press_key("mod+c").unwrap();
        let held = app.screen().clipboard().unwrap_or_default().to_owned();
        if held.contains("kithscope.test/acceptance-run") && !held.contains("nginx") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "draft holds: {}",
            held.chars().take(200).collect::<String>()
        );
        app.wait(Duration::from_millis(500)).unwrap();
    }
    app.press("label:Validate & review").unwrap();
    app.wait_until("review permits create", Duration::from_secs(30), |s| {
        s.enabled("label:Create").unwrap_or(false)
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(app)));
    harness(
        root,
        run,
        &["reserve-resource", "--kind", kind, "--name", name],
    );
    app.press("label:Create").unwrap();
    app.wait_state(&format!("label:Work tab {kind} · {name}"))
        .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(app)));
    // The new tab's Metadata names the UID the create returned.
    let shown = |texts: &[String]| {
        texts
            .windows(2)
            .find(|w| w[0].trim() == "UID" && is_uid(w[1].trim()))
            .map(|w| w[1].trim().to_owned())
    };
    app.wait_until("created UID shown", Duration::from_secs(30), |s| {
        let texts: Vec<String> = s.texts().iter().map(|t| t.to_string()).collect();
        shown(&texts).is_some()
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(app)));
    let uid = shown(&texts(app));
    let uid = uid.unwrap();
    harness(
        root,
        run,
        &[
            "claim-resource",
            "--kind",
            kind,
            "--name",
            name,
            "--uid",
            &uid,
        ],
    );
}

/// The approved run namespace, checked by the acceptance harness.
fn run_namespace(root: &Path, identity: &Value) -> (PathBuf, String) {
    let uuid = std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_UUID").expect("explicit approved UUID");
    // A matrix profile's UUID is the one its own harness record holds.
    assert!(
        uuid == PINNED_UUID
            || std::env::var("KITHSCOPE_TEST_CLUSTER_PROFILE").is_ok_and(|p| !p.is_empty()),
        "explicit approved UUID required"
    );
    assert_eq!(identity["uuid"], uuid.as_str());
    let run = std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_RUN").expect("explicit run id required");
    let ready = Command::new("python3")
        .arg(root.join("native/test-cluster/acceptance.py"))
        .args(["ready", "--uuid", &uuid, "--run-id", &run])
        .output()
        .unwrap();
    assert!(
        ready.status.success(),
        "run namespace is not ready; nothing connected"
    );
    let ready: Value = serde_json::from_slice(&ready.stdout).unwrap();
    assert_eq!(ready["uuid"], uuid.as_str());
    assert_eq!(ready["context"], identity["context"]);
    assert_eq!(ready["endpoint"], identity["endpoint"]);
    let namespace = ready["namespace"].as_str().unwrap().to_owned();
    assert!(namespace.starts_with("kithscope-backend-acceptance-"));
    let state = state_dir(root);
    let config = state.join("admin.kubeconfig");
    assert!(!config.is_symlink());
    assert_eq!(
        config.canonicalize().unwrap().parent(),
        Some(state.canonicalize().unwrap().as_path())
    );
    (config, namespace)
}

fn texts(app: &nsh_testing::Headless) -> Vec<String> {
    app.screen().texts().iter().map(|t| t.to_string()).collect()
}

fn shows_part(app: &mut nsh_testing::Headless, what: &str, part: &str, secs: u64) {
    let part = part.to_owned();
    app.wait_until(what, Duration::from_secs(secs), |s| {
        s.texts().iter().any(|t| t.contains(&part))
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(app)));
}

fn shell_line(app: &mut nsh_testing::Headless, line: &str) {
    app.type_text("label:Pod shell terminal", line).unwrap();
    app.press_key("enter").unwrap();
}

/// `echo S$LINES $COLUMNS'E'` answers "S<rows> <cols>E"; the last such line.
fn terminal_size(screen: &nsh_testing::Screen) -> Option<(u16, u16)> {
    screen.texts().iter().rev().find_map(|t| {
        let inner = t.trim().strip_prefix('S')?.strip_suffix('E')?;
        let (rows, cols) = inner.split_once(' ')?;
        Some((rows.parse().ok()?, cols.parse().ok()?))
    })
}

fn open_shell(app: &mut nsh_testing::Headless, pod: &str) {
    app.press("label:Pods").unwrap();
    let actions = format!("label:Actions for {pod}");
    app.wait_until("row actions", Duration::from_secs(60), |s| {
        s.enabled(&actions).unwrap_or(false)
    })
    .unwrap();
    app.press(&actions).unwrap();
    app.wait_state("label:Shell").unwrap();
    app.press("label:Shell").unwrap();
    app.wait_state("label:Close shell").unwrap();
}

fn local_port(app: &mut nsh_testing::Headless, port: &str) -> u16 {
    let stop = format!("label:Stop forwarding port {port}");
    app.wait_until("forward listening", Duration::from_secs(30), |s| {
        s.matches(&stop).unwrap_or(false)
            && s.texts().iter().any(|t| {
                t.strip_prefix("localhost:")
                    .is_some_and(|p| p.parse::<u16>().is_ok())
            })
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(app)));
    app.screen()
        .texts()
        .iter()
        .rev()
        .find_map(|t| t.strip_prefix("localhost:")?.parse::<u16>().ok())
        .unwrap()
}

fn get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
    let mut body = String::new();
    stream.read_to_string(&mut body).unwrap();
    body
}

/// Every listening socket on `port` is loopback-only.
fn listens_on_loopback_only(port: u16) -> bool {
    let out = Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&out.stdout);
    let sockets: Vec<&str> = out
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().nth(8))
        .collect();
    !sockets.is_empty()
        && sockets
            .iter()
            .all(|s| *s == format!("127.0.0.1:{port}") || *s == format!("[::1]:{port}"))
}

/// Polls `found` until it answers or `secs` pass.
fn poll<T>(what: &str, secs: u64, mut found: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(value) = found() {
            return value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn uid_of(service: &crate::live::Service, name: &str) -> Option<String> {
    service
        .view()
        .targets
        .iter()
        .find(|t| t.name == name)
        .map(|t| t.uid.clone())
}

#[test]
#[ignore = "LIVE WRITES: explicit approved UUID and run namespace holding the harness's fixture-service"]
fn owned_run_app_shell_forward_and_replaced_pod() {
    let (root, identity) = owned_identity();
    let (config, namespace) = run_namespace(&root, &identity);
    let context = identity["context"].as_str().unwrap().to_owned();

    // A separate read-only witness of Pod identities.
    let witness = crate::live::Service::new();
    witness.connect(config.clone(), context.clone(), vec![namespace.clone()]);
    let mut app = crate::tsx::tests::start_demo();
    manage_connections(&mut app);
    let name = crate::connections_ui::testing::add_context(
        &mut app,
        &config,
        &context,
        Some("Owned run"),
        Some(&namespace),
    );
    app.press(&format!("label:Connect {name}")).unwrap();
    app.press("label:Pods").unwrap();
    app.wait_until("run namespace listed", Duration::from_secs(30), |s| {
        s.texts().iter().any(|t| t.contains("Live"))
    })
    .unwrap();
    assert!(!app.shows("api-gateway-6f9c7b-x2h8n"));

    // 0. The app creates the Pod (bash shell, busybox httpd) and StatefulSet.
    let run = std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_RUN").unwrap();
    let mut metadata = serde_json::json!({"name": "fixture-pod", "namespace": namespace, "labels": labels(&run, "pod")});
    let pod = serde_json::json!({"apiVersion": "v1", "kind": "Pod", "metadata": metadata,
        "spec": pod_spec(vec![bash_container(), container("http", BUSYBOX, &["httpd", "-f", "-p", "8080", "-h", "/etc"])])});
    create(&mut app, &root, &run, "Pod", "fixture-pod", &pod);
    metadata["name"] = "fixture-statefulset".into();
    metadata["labels"] = labels(&run, "statefulset");
    let set = serde_json::json!({"apiVersion": "apps/v1", "kind": "StatefulSet", "metadata": metadata,
        "spec": {"replicas": 1, "serviceName": "fixture-service",
            "selector": {"matchLabels": labels(&run, "statefulset")},
            "template": {"metadata": {"labels": labels(&run, "statefulset")}, "spec": pod_spec(vec![probe_container()])}}});
    create(
        &mut app,
        &root,
        &run,
        "StatefulSet",
        "fixture-statefulset",
        &set,
    );
    poll("both Pods running", 120, || {
        let view = witness.view();
        let ready = |name: &str| {
            view.targets
                .iter()
                .any(|t| t.name == name && view.rows.iter().any(|r| r.uid == t.uid && r.ready))
        };
        (ready("fixture-pod") && ready("fixture-statefulset-0")).then_some(())
    });
    // The harness records the generated Pod's UID now, so cleanup can trace
    // the Events about it after the reviewed Delete replaces it.
    run_namespace(&root, &identity);

    // 1. Real shell input reaches the Pod's shell, and resizing reaches its TTY.
    open_shell(&mut app, "fixture-pod");
    shell_line(&mut app, "echo plain-input");
    shows_part(&mut app, "plain input", "plain-input", 30);
    shell_line(&mut app, "echo m3-$((6*7))");
    shows_part(&mut app, "remote shell evaluated input", "m3-42", 60);
    shell_line(&mut app, "echo S$LINES $COLUMNS'E'");
    app.wait_until("TTY size reported", Duration::from_secs(30), |s| {
        terminal_size(s).is_some()
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(&app)));
    let first = terminal_size(app.screen()).unwrap();
    app.press("label:Expand shell").unwrap();
    app.wait_state("label:Collapse shell").unwrap();
    app.idle(Duration::from_millis(500)).unwrap();
    shell_line(&mut app, "echo S$LINES $COLUMNS'E'");
    app.wait_until("TTY size changed", Duration::from_secs(30), |s| {
        terminal_size(s).is_some_and(|size| size != first)
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(&app)));
    let expanded = terminal_size(app.screen()).unwrap();
    eprintln!("OWNED_RUN tty {first:?} -> {expanded:?}");
    assert!(
        expanded.0 > first.0,
        "expanding the pane gives the remote TTY more rows: {first:?} -> {expanded:?}"
    );
    app.press("label:Collapse shell").unwrap();

    // 2. The Pod's HTTP server, reached through a Service forward.
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:fixture-service").unwrap();
    app.press("text:fixture-service").unwrap();
    app.wait_state("label:Forward port synthetic").unwrap();
    app.press("label:Forward port synthetic").unwrap();
    let port = local_port(&mut app, "synthetic");
    eprintln!("OWNED_RUN forward localhost:{port}");
    assert!(
        listens_on_loopback_only(port),
        "the forward binds loopback only"
    );
    let reply = get(port, "/hostname");
    assert!(reply.starts_with("HTTP/1."), "HTTP through the forward");
    assert!(
        reply.contains("fixture-pod"),
        "served by the Pod behind the Service"
    );
    app.press("label:Stop forwarding port synthetic").unwrap();
    app.wait_for_gone(
        "label:Stop forwarding port synthetic",
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "stopping releases the local port"
    );
    app.wait_state("label:Forwards · 0 running").unwrap();

    // 3. A replaced Pod of the same name never inherits a shell.
    let pod = "fixture-statefulset-0";
    let old = poll("StatefulSet Pod observed", 60, || uid_of(&witness, pod));
    open_shell(&mut app, pod);
    shell_line(&mut app, "echo before-$((40+2))");
    shows_part(&mut app, "shell in the original Pod", "before-42", 60);
    app.press("label:Pods").unwrap();
    app.press(&format!("label:Actions for {pod}")).unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_state("label:Forward port probe").unwrap();
    app.press("label:Forward port probe").unwrap();
    let probe = local_port(&mut app, "probe");
    app.wait_state("label:Forwards · 1 running").unwrap();
    // The inspector covers the row's actions; the forward outlives it.
    app.press("Close").unwrap();
    let actions = format!("label:Actions for {pod}");
    app.wait_until("row actions", Duration::from_secs(30), |s| {
        s.enabled(&actions).unwrap_or(false)
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(&app)));
    app.press(&actions).unwrap();
    app.wait_state("text:Delete").unwrap();
    app.press("text:Delete").unwrap();

    shows_part(
        &mut app,
        "delete reviewed against the original UID",
        &old,
        30,
    );
    app.press("label:Delete").unwrap();
    shows_part(&mut app, "delete accepted", "requested for", 30);
    // The forward stops with its Pod and releases the local port.
    app.wait_until(
        "forward stopped with its Pod",
        Duration::from_secs(90),
        |s| s.matches("label:Forwards · 0 running").unwrap_or(false),
    )
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(&app)));
    assert!(
        TcpStream::connect(("127.0.0.1", probe)).is_err(),
        "the replaced Pod's forward released its port"
    );
    app.press("label:Forwards · 0 running").unwrap();
    app.wait_state("text:Recent").unwrap();
    shows_part(
        &mut app,
        "the forward says why it stopped",
        "The Pod was replaced; forwarding stopped.",
        10,
    );
    // The session ends with its Pod.
    app.press(&format!("label:Work tab Shell · {pod}")).unwrap();
    app.wait_until("original session ended", Duration::from_secs(90), |s| {
        s.enabled("label:Retry").unwrap_or(false)
    })
    .unwrap_or_else(|e| panic!("{e}; screen: {:?}", texts(&app)));
    let new = poll("replacement Pod running", 120, || {
        witness
            .view()
            .targets
            .iter()
            .find(|t| t.name == pod && t.uid != old)
            .map(|t| t.uid.clone())
            .filter(|uid| witness.view().rows.iter().any(|r| &r.uid == uid && r.ready))
    });
    assert_ne!(old, new);
    app.press("label:Retry").unwrap();
    shows_part(
        &mut app,
        "retry refused for the replaced Pod",
        "The resource was deleted or replaced. Open the new UID explicitly; this investigation will not retarget.",
        30,
    );
    assert!(
        !texts(&app).iter().any(|t| t.contains("after-")),
        "nothing ran in the replacement"
    );
    // An explicit new shell from the current row reaches the replacement.
    open_shell(&mut app, pod);
    shell_line(&mut app, "echo after-$((40+3))");
    shows_part(
        &mut app,
        "explicit shell in the replacement",
        "after-43",
        60,
    );
    drop(app);
    drop(witness);
    eprintln!(
        "OWNED_RUN app_shell_input_resize=PASS forward_loopback_stop=PASS replaced_pod_forward_stopped=PASS replaced_pod_retry_refused=PASS native_rendering=NOT_TESTED"
    );
}
