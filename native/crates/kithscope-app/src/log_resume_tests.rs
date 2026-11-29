//! Resuming log sessions in place and restarting a Pod's ended live stream,
//! through the service worker against the owned loopback API (GET only). A
//! Pod's log serves `lines` lines a request; with `restarts` its first
//! streams end shortly and later ones serve the earlier lines again with
//! more; with `endless` every stream ends shortly. No cluster, default
//! kubeconfig or native surface is involved.
use super::*;
use crate::resource_workflow_tests::Fixture;
use crate::workload_logs::Change;
use serde_json::{Value, json};

const STEM: &str = "resume-web-";

fn pods(fixture: &Fixture, pods: &[(&str, &str)], extra: Value) {
    let mut control = json!({"pods": pods
        .iter()
        .map(|(short, uid)| json!({"name": format!("{STEM}{short}"), "uid": uid}))
        .collect::<Vec<_>>()});
    if let Value::Object(extra) = extra {
        control.as_object_mut().unwrap().extend(extra);
    }
    fixture.control("workload-logs.json", &control);
}

/// A service whose worker runs on the runtime that loaded the fixture's
/// explicitly selected kubeconfig, and that connection.
fn worker_service(fixture: &Fixture) -> (Service, Connection, tokio::runtime::Runtime) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let connection = runtime
        .block_on(Connection::load(fixture.config(), "resource-fixture", 7))
        .unwrap();
    (idle_service(), connection, runtime)
}

fn start(service: &mut Service, runtime: tokio::runtime::Runtime) {
    let shared = service.shared.clone();
    service.thread = Some(std::thread::spawn(move || {
        runtime.block_on(run(shared));
        runtime.shutdown_timeout(Duration::from_secs(2));
    }));
}

fn stop_worker(service: &Service) {
    service.shared.request.lock().unwrap().quit = true;
    service.shared.wake.notify_one();
}

fn pod_target(connection: &Connection, short: &str, uid: &str) -> Target {
    Target {
        stamp: connection.stamp(1),
        kind: Kind::Pods,
        namespace: "test".into(),
        name: format!("{STEM}{short}"),
        uid: uid.into(),
    }
}

fn wait(what: &str, seconds: u64, predicate: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
    while !predicate() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_view(service: &Service, what: &str, predicate: impl Fn(&LogView) -> bool) -> Arc<LogView> {
    wait(what, 20, || predicate(&service.log_view()));
    service.log_view()
}

/// Each log request for one Pod, its query decoded.
fn log_requests(fixture: &Fixture, short: &str) -> Vec<String> {
    pod_log_requests(fixture, &format!("{STEM}{short}"))
}

fn pod_log_requests(fixture: &Fixture, pod: &str) -> Vec<String> {
    let prefix = format!("/api/v1/namespaces/test/pods/{pod}/log?");
    fixture
        .requests()
        .iter()
        .inspect(|request| assert_eq!(request["method"], "GET"))
        .filter_map(|request| {
            request["path"]
                .as_str()?
                .strip_prefix(&prefix)
                .map(|query| query.replace("%3A", ":").replace("%2B", "+"))
        })
        .collect()
}

/// The reader shows `request 0..count from <short>` once each.
fn once_each(text: &str, short: &str, count: usize) {
    for k in 0..count {
        assert_eq!(
            text.matches(&format!("request {k} from {short}\n")).count(),
            1,
            "request {k} from {short}: {text}"
        );
    }
}

/// Each marker's words and the line it sits before.
fn markers(view: &LogView) -> Vec<(String, String)> {
    view.markers
        .iter()
        .map(|m| {
            (
                format!("{} {}", m.name, m.change.verb()),
                view.text[m.offset..]
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect()
}

#[test]
fn resume_after_stop_keeps_the_buffer_marks_the_boundary_and_repeats_nothing() {
    let fixture = Fixture::new();
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n")],
        json!({"lines": 3}),
    );
    let (mut service, connection, runtime) = worker_service(&fixture);
    let target = pod_target(&connection, "x2h8n", "resume-pod-x2h8n");
    assert!(service.open_captured_logs(connection, target, "app".into(), false));
    start(&mut service, runtime);
    let first = wait_view(&service, "first lines", |v| {
        v.text.contains("request 2 from x2h8n") && v.status == "Streaming"
    });
    assert!(first.stoppable && !first.resumable);
    let id = service.selected_log_session().unwrap();
    let generations = service.log_session_generations();
    service.log_action(LogAction::Search("from x2h8n".into()));
    service.log_action(LogAction::Follow(false));
    service.log_action(LogAction::Stop);
    let stopped = wait_view(&service, "stopped", |v| v.status.starts_with("Stopped"));
    assert!(stopped.resumable && !stopped.stoppable);
    let (source, stopped_generation) = {
        let sessions = service.shared.log.lock().unwrap();
        let session = &sessions
            .iter()
            .find(|(current, _)| *current == id)
            .unwrap()
            .1;
        (session.sources()[0].clone(), session.generation())
    };

    // While stopped, the container wrote two more lines.
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n")],
        json!({"lines": 5}),
    );
    service.log_action(LogAction::Resume);
    let resumed = wait_view(&service, "resumed lines", |v| {
        v.text.contains("request 4 from x2h8n") && !markers(v).is_empty()
    });
    // The same session and tab: one buffer, its search and follow kept.
    assert_eq!(service.log_session_generations(), generations);
    assert_eq!(resumed.generation, first.generation);
    once_each(&resumed.text, "x2h8n", 5);
    assert_eq!(resumed.lines, 5);
    // Just before the first new line.
    let shown = markers(&resumed);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].0, format!("{STEM}x2h8n resumed"));
    assert!(shown[0].1.ends_with("request 3 from x2h8n"), "{shown:?}");
    assert!(!resumed.text.contains("resumed"), "markers are not text");
    assert!(resumed.stoppable && !resumed.resumable);
    assert_eq!(resumed.status, "Streaming");
    // The resumed stream follows from the newest kept line's second, on the
    // original Pod UID's container, catching up at most Live's tail.
    let requests = log_requests(&fixture, "x2h8n");
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].contains("tailLines=1000") && requests[0].contains("follow=true"));
    assert!(requests[1].contains("follow=true") && requests[1].contains("container=app"));
    assert!(requests[1].contains("tailLines=1000"), "{}", requests[1]);
    assert!(!requests[1].contains("limitBytes"), "{}", requests[1]);
    assert!(
        requests[1].contains("sinceTime=2026-11-18T01:42:04"),
        "{}",
        requests[1]
    );
    {
        let mut sessions = service.shared.log.lock().unwrap();
        let session = &mut sessions
            .iter_mut()
            .find(|(current, _)| *current == id)
            .unwrap()
            .1;
        assert_eq!((session.search(), session.follow), ("from x2h8n", false));
        // Anything still queued for the stopped generations is refused.
        for generation in [stopped_generation - 1, stopped_generation] {
            assert!(!ingest_log_message(
                session,
                &source,
                generation,
                &LogWindow::Live,
                &mut StreamState::Streaming,
                LogMessage::Line {
                    text: "2026-11-18T01:42:30.000Z INFO app late from x2h8n".into(),
                    truncated: false,
                },
            ));
        }
        assert_eq!(session.buffer.lines.len(), 5);
    }
    // Stopping again offers Resume again.
    service.log_action(LogAction::Stop);
    wait_view(&service, "stopped again", |v| v.resumable);
    stop_worker(&service);
}

#[test]
fn resume_refuses_a_replaced_pod_and_does_not_read_its_logs() {
    let fixture = Fixture::new();
    pods(&fixture, &[("r5t8k", "resume-pod-r5t8k")], json!({}));
    let (mut service, connection, runtime) = worker_service(&fixture);
    let target = pod_target(&connection, "r5t8k", "resume-pod-r5t8k");
    assert!(service.open_captured_logs(connection, target, "app".into(), false));
    start(&mut service, runtime);
    wait_view(&service, "first lines", |v| {
        v.text.contains("request 2 from r5t8k")
    });
    service.log_action(LogAction::Stop);
    wait_view(&service, "stopped", |v| v.resumable);
    // The Pod is replaced: same name, another UID.
    pods(&fixture, &[("r5t8k", "resume-pod-r5t8k-new")], json!({}));
    service.log_action(LogAction::Resume);
    let failed = wait_view(&service, "replaced", |v| v.status.starts_with("Error"));
    assert!(failed.status.contains("replaced"), "{}", failed.status);
    // Its lines stay; it neither resumes nor stops again.
    once_each(&failed.text, "r5t8k", 3);
    assert!(!failed.resumable && !failed.stoppable);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(log_requests(&fixture, "r5t8k").len(), 1, "never attached");
    let id = service.selected_log_session().unwrap();
    let uid = {
        let sessions = service.shared.log.lock().unwrap();
        let session = &sessions
            .iter()
            .find(|(current, _)| *current == id)
            .unwrap()
            .1;
        session.target().uid.clone()
    };
    assert_eq!(uid, "resume-pod-r5t8k");
    // A Resume sent anyway changes nothing.
    service.log_action(LogAction::Resume);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(log_requests(&fixture, "r5t8k").len(), 1);
    stop_worker(&service);
}

#[test]
fn a_pods_live_stream_that_ends_restarts_after_backoff_with_a_marker() {
    let fixture = Fixture::new();
    // The first stream ends after its three lines; the next serves them
    // again with three more (a container restart) and stays open.
    pods(
        &fixture,
        &[("k4t9p", "resume-pod-k4t9p")],
        json!({"restarts": 1}),
    );
    let (mut service, connection, runtime) = worker_service(&fixture);
    let target = pod_target(&connection, "k4t9p", "resume-pod-k4t9p");
    assert!(service.open_captured_logs(connection, target, "app".into(), false));
    start(&mut service, runtime);
    wait_view(&service, "first lines", |v| {
        v.text.contains("request 2 from k4t9p")
    });
    let started = std::time::Instant::now();
    // While it waits to start again, the session still follows the Pod:
    // Stop stays, nothing offers Resume.
    while log_requests(&fixture, "k4t9p").len() < 2 {
        let view = service.log_view();
        assert!(view.stoppable && !view.resumable, "{}", view.status);
        assert!(started.elapsed() < Duration::from_secs(10), "no restart");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        started.elapsed() >= Duration::from_millis(600),
        "after backoff"
    );
    let restarted = wait_view(&service, "lines after the restart", |v| {
        v.text.contains("request 5 from k4t9p") && !markers(v).is_empty()
    });
    once_each(&restarted.text, "k4t9p", 6);
    // Just before the first new line.
    let shown = markers(&restarted);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].0, format!("{STEM}k4t9p restarted"));
    assert!(shown[0].1.ends_with("request 3 from k4t9p"), "{shown:?}");
    let requests = log_requests(&fixture, "k4t9p");
    assert!(
        requests[1].contains("sinceTime=2026-11-18T01:42:04"),
        "{}",
        requests[1]
    );
    // The restarted stream stays open: nothing more is requested.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(log_requests(&fixture, "k4t9p").len(), 2);
    once_each(&service.log_view().text, "k4t9p", 6);
    stop_worker(&service);
}

#[test]
fn previous_and_time_window_sessions_do_not_restart_or_resume() {
    let fixture = Fixture::new();
    // Every stream ends shortly.
    pods(
        &fixture,
        &[("q8w2z", "resume-pod-q8w2z"), ("z7m2q", "resume-pod-z7m2q")],
        json!({"endless": true}),
    );
    let (mut service, connection, runtime) = worker_service(&fixture);
    let previous = pod_target(&connection, "q8w2z", "resume-pod-q8w2z");
    assert!(service.open_captured_logs(connection.clone(), previous, "app".into(), true));
    let previous = service.selected_log_session().unwrap();
    let window = pod_target(&connection, "z7m2q", "resume-pod-z7m2q");
    assert!(service.open_captured_logs(connection, window, "app".into(), false));
    service.load_log_window(LogWindow::Recent(300)).unwrap();
    assert!(
        service
            .load_log_window(LogWindow::LiveFrom("2026-11-18T01:42:04Z".into()))
            .is_err(),
        "a continued stream is never a chosen window"
    );
    start(&mut service, runtime);
    let history = wait_view(&service, "history loaded", |v| {
        v.status == "History loaded" && v.text.contains("request 2 from z7m2q")
    });
    assert!(!history.resumable && !history.stoppable);
    assert!(service.select_log_session(previous));
    let ended = wait_view(&service, "previous instance ended", |v| {
        v.status == "End of available stream" && v.text.contains("request 2 from q8w2z")
    });
    assert!(!ended.resumable && !ended.stoppable);
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!(log_requests(&fixture, "q8w2z").len(), 1);
    assert_eq!(log_requests(&fixture, "z7m2q").len(), 1);
    assert!(log_requests(&fixture, "q8w2z")[0].contains("previous=true"));
    assert!(log_requests(&fixture, "z7m2q")[0].contains("sinceSeconds=300"));
    // Resume is refused for both.
    service.log_action(LogAction::Resume);
    assert!(service.select_log_session(service.log_sessions()[1]));
    service.log_action(LogAction::Resume);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(log_requests(&fixture, "q8w2z").len(), 1);
    assert_eq!(log_requests(&fixture, "z7m2q").len(), 1);
    stop_worker(&service);
}

#[test]
fn a_stopped_workload_resumes_its_checked_pods_with_one_marker_each() {
    let fixture = Fixture::new();
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n"), ("z7m2q", "resume-pod-z7m2q")],
        json!({"lines": 3}),
    );
    let (mut service, connection, runtime) = worker_service(&fixture);
    let origin = kithscope_kube::sessions::SessionResource {
        stamp: connection.stamp(1),
        api_version: "apps/v1".into(),
        kind: "Deployment".into(),
        namespace: "test".into(),
        name: "owned-legacy-resource".into(),
        uid: "owned-legacy-Deployment".into(),
    };
    assert!(service.open_captured_workload_logs(connection, origin));
    start(&mut service, runtime);
    wait_view(&service, "both Pods", |v| {
        v.text.contains("request 2 from x2h8n") && v.text.contains("request 2 from z7m2q")
    });
    service.log_action(LogAction::Stop);
    wait_view(&service, "stopped", |v| v.resumable);
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n"), ("z7m2q", "resume-pod-z7m2q")],
        json!({"lines": 4}),
    );
    service.log_action(LogAction::Resume);
    let resumed = wait_view(&service, "resumed Pods", |v| {
        v.text.contains("request 3 from x2h8n")
            && v.text.contains("request 3 from z7m2q")
            && v.markers.len() == 2
    });
    for short in ["x2h8n", "z7m2q"] {
        assert_eq!(
            resumed
                .text
                .matches(&format!("app request 0 from {short}\n"))
                .count(),
            1
        );
        assert_eq!(log_requests(&fixture, short).len(), 2);
        assert!(log_requests(&fixture, short)[1].contains("sinceTime="));
    }
    assert!(resumed.markers.iter().all(|m| m.change == Change::Resumed));
    let mut named: Vec<_> = resumed.markers.iter().map(|m| m.name.clone()).collect();
    named.sort();
    assert_eq!(named, [format!("{STEM}x2h8n"), format!("{STEM}z7m2q")]);
    assert!(
        resumed.status.starts_with("Streaming · 2 Pods"),
        "{}",
        resumed.status
    );
    stop_worker(&service);
}

#[test]
fn resume_after_a_long_gap_is_bounded_and_marks_the_skipped_lines() {
    let fixture = Fixture::new();
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n")],
        json!({"lines": 3}),
    );
    let (mut service, connection, runtime) = worker_service(&fixture);
    let target = pod_target(&connection, "x2h8n", "resume-pod-x2h8n");
    assert!(service.open_captured_logs(connection, target, "app".into(), false));
    start(&mut service, runtime);
    wait_view(&service, "first lines", |v| {
        v.text.contains("request 2 from x2h8n") && v.status == "Streaming"
    });
    service.log_action(LogAction::Stop);
    wait_view(&service, "stopped", |v| v.resumable);
    // A long gap on a busy Pod: the bounded response holds only lines newer
    // than every kept one (the fixture's lines move to other times), as when
    // the gap outgrew the tail.
    pods(
        &fixture,
        &[("a0000", "resume-pod-a0000"), ("x2h8n", "resume-pod-x2h8n")],
        json!({"lines": 5}),
    );
    service.log_action(LogAction::Resume);
    let resumed = wait_view(&service, "resumed after the gap", |v| {
        v.text.contains("request 4 from x2h8n") && !markers(v).is_empty()
    });
    let requests = log_requests(&fixture, "x2h8n");
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[1].contains("tailLines=1000"), "{}", requests[1]);
    assert!(requests[1].contains("follow=true"), "{}", requests[1]);
    assert!(
        requests[1].contains("sinceTime=2026-11-18T01:42:04"),
        "{}",
        requests[1]
    );
    assert!(!requests[1].contains("limitBytes"), "{}", requests[1]);
    // Kept lines stay once; the first line after the gap (the fixture's
    // `request 2` again, at a later time) is marked.
    assert_eq!(resumed.lines, 6);
    assert_eq!(resumed.text.matches("request 2 from x2h8n\n").count(), 2);
    let shown = markers(&resumed);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(
        shown[0].0,
        format!("{STEM}x2h8n resumed · earlier lines skipped")
    );
    assert!(shown[0].1.ends_with("request 2 from x2h8n"), "{shown:?}");
    let before = &resumed.text[..resumed.markers[0].offset];
    assert_eq!(before.lines().count(), 3, "after the kept lines: {before}");
    assert_eq!(resumed.status, "Streaming");
    stop_worker(&service);
}

/// The single Pod `owned-legacy-resource` with UID `uid`, whose `app`
/// container is in state `app` under restart policy `policy`: its log
/// serves one line and ends. Returns a service on it, started.
fn exiting_pod(fixture: &Fixture, uid: &str, policy: &str, app: Value) -> Service {
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": "owned-legacy-resource", "namespace": "test",
                "uid": uid, "resourceVersion": "legacy-rv"},
            "spec": {"restartPolicy": policy,
                "containers": [{"name": "app", "image": "fixture:owned"},
                    {"name": "proxy", "image": "fixture:owned"}]},
            "status": {"phase": "Running", "containerStatuses": [
                {"name": "app", "state": app, "ready": false, "restartCount": 0,
                    "image": "fixture:owned", "imageID": ""},
                {"name": "proxy", "state": {"running": {}}, "ready": true,
                    "restartCount": 0, "image": "fixture:owned", "imageID": ""}]}}),
    );
    legacy_pod_service(fixture, uid)
}

/// A started service on the single Pod `owned-legacy-resource`'s `app`.
fn legacy_pod_service(fixture: &Fixture, uid: &str) -> Service {
    let (mut service, connection, runtime) = worker_service(fixture);
    let target = Target {
        stamp: connection.stamp(1),
        kind: Kind::Pods,
        namespace: "test".into(),
        name: "owned-legacy-resource".into(),
        uid: uid.into(),
    };
    assert!(service.open_captured_logs(connection, target, "app".into(), false));
    start(&mut service, runtime);
    service
}

/// Restarts of this Pod UID wait a twentieth as long (its own UID, so no
/// other test's waits change).
fn fast_restarts(uid: &str) {
    crate::workload_logs::FAST_RESTARTS
        .lock()
        .unwrap()
        .push(uid.into());
}

#[test]
fn a_container_that_will_not_run_again_ends_with_resume_and_no_restarts() {
    let fixture = Fixture::new();
    // The app container exited 0 under restartPolicy Never; the Pod runs on.
    let service = exiting_pod(
        &fixture,
        "owned-legacy-Pod",
        "Never",
        json!({"terminated": {"exitCode": 0, "reason": "Completed"}}),
    );
    let ended = wait_view(&service, "ended", |v| {
        v.status == "End of available stream" && v.text.contains("current log fixture")
    });
    assert!(ended.resumable && !ended.stoppable);
    std::thread::sleep(Duration::from_millis(3500));
    let requests = || pod_log_requests(&fixture, "owned-legacy-resource");
    assert_eq!(requests().len(), 1, "settled: never restarted");
    let view = service.log_view();
    assert_eq!(view.status, "End of available stream");
    assert!(view.markers.is_empty());
    // Resume follows it again once, and it ends again.
    service.log_action(LogAction::Resume);
    wait("resumed request", 10, || requests().len() == 2);
    let again = wait_view(&service, "ended again", |v| {
        v.status == "End of available stream"
    });
    assert!(again.resumable);
    assert_eq!(again.text.matches("current log fixture").count(), 1);
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!(requests().len(), 2);
    stop_worker(&service);
}

#[test]
fn a_crash_looping_containers_stream_keeps_restarting_with_nothing_new() {
    let fixture = Fixture::new();
    // restartPolicy Always in CrashLoopBackOff: every stream serves the
    // last run's line, already kept, and ends at once. The container runs
    // again, so the stream keeps restarting past five empty restarts.
    fast_restarts("crash-loop-Pod");
    let service = exiting_pod(
        &fixture,
        "crash-loop-Pod",
        "Always",
        json!({"waiting": {"reason": "CrashLoopBackOff"}}),
    );
    let requests = || pod_log_requests(&fixture, "owned-legacy-resource");
    wait_view(&service, "first line", |v| {
        v.text.contains("current log fixture")
    });
    // Its waits are a twentieth of 1, 2, 5, 10 and 30 s, the last one
    // repeating: the old cap left it after six requests.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while requests().len() < 9 {
        let view = service.log_view();
        assert!(view.stoppable && !view.resumable, "{}", view.status);
        assert_ne!(view.status, "End of available stream");
        assert!(std::time::Instant::now() < deadline, "{:?}", requests());
        std::thread::sleep(Duration::from_millis(10));
    }
    let view = service.log_view();
    assert!(view.stoppable && !view.resumable, "{}", view.status);
    assert_eq!(view.text.matches("current log fixture").count(), 1);
    assert!(view.markers.is_empty(), "nothing new to mark");
    // Each restart follows from the newest kept line, without a tail.
    for request in &requests()[1..] {
        assert!(
            request.contains("sinceTime=2026-11-14T00:00:00"),
            "{request}"
        );
        assert!(!request.contains("tailLines"), "{request}");
    }
    stop_worker(&service);
}

#[test]
fn a_stream_that_keeps_failing_is_left_after_five_restarts() {
    let fixture = Fixture::new();
    // The Pod cannot be read (its object does not decode): every stream
    // fails before its log is requested.
    fast_restarts("failing-Pod");
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": "owned-legacy-resource", "namespace": "test",
                "uid": "failing-Pod", "resourceVersion": "legacy-rv"},
            "spec": "unreadable"}),
    );
    let service = legacy_pod_service(&fixture, "failing-Pod");
    let reads = || {
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"] == "/api/v1/namespaces/test/pods/owned-legacy-resource")
            .count()
    };
    // Restarts keep the session following until five failed in a row.
    let failed = wait_view(&service, "left after five restarts", |v| {
        v.status.starts_with("Error")
    });
    assert_eq!(reads(), 6, "the first stream and five restarts");
    assert!(!failed.stoppable, "{}", failed.status);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(reads(), 6);
    assert!(pod_log_requests(&fixture, "owned-legacy-resource").is_empty());
    stop_worker(&service);
}

#[test]
fn a_workload_resumed_with_no_present_pods_ends_again() {
    let fixture = Fixture::new();
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n")],
        json!({"lines": 3}),
    );
    let (mut service, connection, runtime) = worker_service(&fixture);
    let origin = kithscope_kube::sessions::SessionResource {
        stamp: connection.stamp(1),
        api_version: "apps/v1".into(),
        kind: "Deployment".into(),
        namespace: "test".into(),
        name: "owned-legacy-resource".into(),
        uid: "owned-legacy-Deployment".into(),
    };
    assert!(service.open_captured_workload_logs(connection, origin));
    start(&mut service, runtime);
    wait_view(&service, "lines", |v| {
        v.text.contains("request 2 from x2h8n")
    });
    // Its only Pod is deleted; the next read sees it gone.
    pods(&fixture, &[], json!({}));
    wait_view(&service, "Pod deleted", |v| {
        v.workload
            .as_ref()
            .is_some_and(|w| w.pods.iter().all(|p| !p.present))
    });
    service.log_action(LogAction::Stop);
    wait_view(&service, "stopped", |v| v.resumable);
    service.log_action(LogAction::Resume);
    let ended = wait_view(&service, "ended again", |v| {
        v.status.starts_with("End of available stream")
    });
    assert!(ended.resumable && !ended.stoppable, "{}", ended.status);
    once_each(&ended.text, "x2h8n", 3);
    assert_eq!(log_requests(&fixture, "x2h8n").len(), 1);
    // The Pod is owned again with one more line: it streams with a plain
    // start, not as the earlier Resume's (no marker, no Resume tail).
    pods(
        &fixture,
        &[("x2h8n", "resume-pod-x2h8n")],
        json!({"lines": 4}),
    );
    let again = wait_view(&service, "owned again", |v| {
        v.text.contains("request 3 from x2h8n")
    });
    once_each(&again.text, "x2h8n", 4);
    assert!(
        again
            .markers
            .iter()
            .all(|m| !matches!(m.change, Change::Resumed | Change::ResumedAfterGap)),
        "{:?}",
        markers(&again)
    );
    let requests = log_requests(&fixture, "x2h8n");
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[1].contains("sinceTime="), "{}", requests[1]);
    assert!(!requests[1].contains("tailLines"), "{}", requests[1]);
    assert!(again.stoppable, "{}", again.status);
    stop_worker(&service);
}

#[test]
fn a_workload_resumed_before_its_first_read_with_no_pods_ends() {
    let fixture = Fixture::new();
    // No Pods, and the first read takes a while.
    pods(&fixture, &[], json!({"delay": 1.5}));
    let (mut service, connection, runtime) = worker_service(&fixture);
    let origin = kithscope_kube::sessions::SessionResource {
        stamp: connection.stamp(1),
        api_version: "apps/v1".into(),
        kind: "Deployment".into(),
        namespace: "test".into(),
        name: "owned-legacy-resource".into(),
        uid: "owned-legacy-Deployment".into(),
    };
    assert!(service.open_captured_workload_logs(connection, origin));
    start(&mut service, runtime);
    // Stopped and resumed before any read of its Pods landed.
    service.log_action(LogAction::Stop);
    let stopped = wait_view(&service, "stopped", |v| v.resumable);
    assert!(
        !stopped.workload.as_ref().is_some_and(|w| w.resolved),
        "{:?}",
        stopped.workload
    );
    service.log_action(LogAction::Resume);
    let ended = wait_view(&service, "ended after the first read", |v| {
        v.status.starts_with("End of available stream")
    });
    assert!(ended.resumable && !ended.stoppable, "{}", ended.status);
    assert!(ended.workload.as_ref().is_some_and(|w| w.resolved));
    stop_worker(&service);
}
