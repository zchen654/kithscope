//! Service correctness tests. No native app, cluster, default kubeconfig, or
//! process environment changes are involved.
use super::*;
use serde_json::json;

fn projected_objects(objects: Vec<Object>) -> Arc<Vec<ListRow>> {
    use kithscope_kube::ListProjection;
    Arc::new(objects.into_iter().map(ListRow::from_object).collect())
}

fn idle_service() -> Service {
    Service {
        runtime: synthetic_runtime_handle(),
        shared: Arc::new(Shared {
            active_connection: Mutex::new(None),
            authentication: Mutex::new(None),
            signed_in: Mutex::new(None),
            request: Mutex::new(Request {
                config: None,
                epoch: 0,
                kind: Kind::Pods,
                namespaces: vec![],
                generation: 0,
                lists: 0,
                detail: None,
                detail_generation: 0,
                logs: Vec::new(),
                selected_log: None,
                log_generation: 0,
                log_serial: 0,
                quit: false,
            }),
            view: Mutex::new(Arc::new(View::default())),
            log: Mutex::new(Vec::new()),
            log_view: Mutex::new(Vec::new()),
            export: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
            presentation_wake: Arc::default(),
        }),
        thread: None,
    }
}

/// The selected session's id (0 with none).
fn selected_id(service: &Service) -> u64 {
    service.selected_log_session().unwrap_or(0)
}
/// Publishes a page for the selected session, as the worker would.
fn set_log_view(service: &Service, view: LogView) {
    let id = selected_id(service);
    let mut views = service.shared.log_view.lock().unwrap();
    views.retain(|(current, _)| *current != id);
    views.push((id, Arc::new(view)));
}

#[test]
fn history_replacement_retains_original_target_and_invalidates_old_actions() {
    let service = idle_service();
    assert!(service.load_log_window(LogWindow::Recent(300)).is_err());
    open_published_logs(&service, "original-uid");
    let (original, generation) = {
        let request = service.shared.request.lock().unwrap();
        (request.log().cloned().unwrap(), request.log_generation)
    };
    service.log_action(LogAction::Stop);
    service.connect(
        "/synthetic/never-read".into(),
        "different-connection".into(),
        vec![],
    );
    service.load_log_window(LogWindow::Recent(300)).unwrap();
    {
        let request = service.shared.request.lock().unwrap();
        let retained = request.log().unwrap();
        assert_eq!(retained.0.stamp, original.0.stamp);
        assert_eq!(retained.0.uid, original.0.uid);
        assert_eq!((&retained.1, retained.2), (&original.1, original.2));
        assert_eq!(request.log_generation, generation + 1);
        assert!(request.log_actions().is_empty());
    }
    let view = service.log_view();
    assert_eq!(view.window, LogWindow::Recent(300));
    assert!(
        view.text.is_empty(),
        "old view is not presented as the requested interval"
    );
    assert!(service.load_log_window(LogWindow::Recent(86401)).is_err());
    assert_eq!(
        service.shared.request.lock().unwrap().log_generation,
        generation + 1
    );
    service.close_logs();
    assert!(service.load_log_window(LogWindow::Live).is_err());
}

#[test]
fn finite_history_and_previous_snapshot_do_not_report_loaded_records_as_live_unread() {
    for (window, previous, expected_unread) in [
        (LogWindow::Live, false, 3),
        (LogWindow::Recent(300), false, 0),
        (LogWindow::Since("2026-11-12T08:00:00Z".into()), false, 0),
        (LogWindow::Live, true, 0),
    ] {
        let mut target = pager_session(0, false).target().clone();
        target.previous = previous;
        let mut session = Session::new(target.clone(), 19);
        session.pause_follow();
        let mut state = StreamState::Connecting;
        for index in 0..3 {
            assert!(ingest_log_message(
                &mut session,
                &target,
                19,
                &window,
                &mut state,
                LogMessage::Line {
                    text: format!("2026-11-12T08:00:0{index}Z INFO requested record"),
                    truncated: false
                }
            ));
        }
        assert_eq!(
            session.unread, expected_unread,
            "{window:?}, previous={previous}"
        );
        assert_eq!(session.buffer.lines.len(), 3);
        assert!(!session.follow);
        assert_eq!(session.target(), &target);
    }
}

#[test]
fn exact_time_action_positions_the_page_and_context_restores_surrounding_unfiltered_lines() {
    use kithscope_core::log_format::{Timestamp, TimestampDisplay};
    let mut session = pager_session(1, false);
    session.buffer = kithscope_core::LogBuffer::new(20000, 8 * 1024 * 1024);
    let target = session.target().clone();
    for i in 0..180 {
        let message = if i == 120 {
            "ERROR incident"
        } else {
            "INFO context"
        };
        assert!(session.ingest(
            &target,
            session.generation(),
            format!("2026-11-12T08:{:02}:{:02}Z {message}", i / 60, i % 60)
        ));
    }
    session.display_options.timestamps = TimestampDisplay::Utc;
    let requested = Timestamp::parse("2026-11-12T16:02:00+08:00").unwrap();
    apply_log_action(&mut session, &LogAction::JumpToTime(requested));
    let page = log_page(&session, None);
    assert_eq!(page.first_id, Some(121));
    assert!(page.text.lines().next().unwrap().contains("incident"));
    // The toolbar republishes filters with presentation options. An unchanged
    // filter must preserve the incident-time anchor when formatting changes.
    apply_log_action(
        &mut session,
        &LogAction::SearchOptions {
            query: String::new(),
            mode: SearchMode::Literal,
            severity: SeverityFilter::All,
        },
    );
    apply_log_action(
        &mut session,
        &LogAction::Display(DisplayOptions {
            structured: true,
            timestamps: TimestampDisplay::Hidden,
            ..Default::default()
        }),
    );
    assert_eq!(log_page(&session, None).first_id, Some(121));
    assert!(!session.follow);
    session.set_search("incident");
    apply_log_action(&mut session, &LogAction::Context);
    let context = log_page(&session, None);
    assert_eq!(context.first_id, Some(111));
    assert!(context.text.lines().any(|line| line.ends_with("incident")));
    assert!(context.text.lines().any(|line| line.ends_with("context")));
    assert_eq!(session.search(), "");
    apply_log_action(
        &mut session,
        &LogAction::JumpToTime(Timestamp::parse("2026-11-13T00:00:00Z").unwrap()),
    );
    assert!(
        session
            .navigation_notice
            .as_ref()
            .unwrap()
            .contains("No matching loaded logs")
    );
    assert_eq!(log_page(&session, None).first_id, Some(111));
}
fn stamp() -> Stamp {
    Stamp {
        connection: "explicit-fixture-file#chosen-context".into(),
        epoch: 7,
        generation: 11,
    }
}
fn target(uid: &str) -> Target {
    Target {
        stamp: stamp(),
        kind: Kind::Pods,
        namespace: "kithscope-test".into(),
        name: "same-name".into(),
        uid: uid.into(),
    }
}

fn publish_log_target(service: &Service, target: Target) {
    // A deterministic published-view fixture, not a claim of an API connection.
    // Worker cases below start only after open acceptance and can only attempt
    // this explicitly absent file; they never select a default kubeconfig.
    let absent = std::env::temp_dir()
        .join(format!(
            "kithscope-live-log-tests-{}-absent-source",
            std::process::id()
        ))
        .join("never-created.kubeconfig");
    assert!(!absent.exists());
    {
        let mut request = service.shared.request.lock().unwrap();
        request.config = Some(Config {
            path: absent,
            context: "chosen-context".into(),
            epoch: target.stamp.epoch,
            trust: None,
        });
        request.epoch = target.stamp.epoch;
        request.generation = target.stamp.generation;
        request.kind = Kind::Pods;
        request.namespaces = vec![target.namespace.clone()];
    }
    let mut view = View {
        epoch: target.stamp.epoch,
        generation: target.stamp.generation,
        connected: true,
        targets: Arc::new(vec![target]),
        ..Default::default()
    };
    publish(&service.shared, &mut view);
}

fn open_published_logs(service: &Service, uid: &str) {
    let target = target(uid);
    publish_log_target(service, target.clone());
    assert!(service.open_logs(target, "main".into(), false));
}

fn log_worker_service(uid: &str) -> Service {
    let mut service = idle_service();
    open_published_logs(&service, uid);
    let shared = service.shared.clone();
    // Open before starting the runner so its initial loading publication cannot
    // race the deliberately seeded published fixture. All subsequent controls
    // exercise the actual service worker and its unavailable-connection session.
    service.thread = Some(std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(run(shared));
        runtime.shutdown_timeout(Duration::from_secs(2));
    }));
    service
}
fn object(uid: Option<&str>, status: serde_json::Value) -> Object {
    let mut value = json!({
        "apiVersion":"v1", "kind":"Pod",
        "metadata":{"name":"same-name","namespace":"kithscope-test","creationTimestamp":"2026-11-03T00:00:00Z"},
        "spec":{"containers":[{"name":"main","image":"fixture"}],"initContainers":[{"name":"init","image":"fixture"}]},
        "status":status
    });
    if let Some(uid) = uid {
        value["metadata"]["uid"] = json!(uid);
    }
    Object::Pod(Arc::new(serde_json::from_value(value).unwrap()))
}

#[test]
fn list_progress_keeps_complete_rows_and_reuses_their_projection() {
    let mut view = View::default();
    let mut projected = None;
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Listing {
            received: 500,
            pages: 1,
            completed_scopes: 0,
            total_scopes: 1,
        },
        objects: Arc::new(vec![]),
        revision: 1,
    };
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(
        view.status,
        "Loading resources · 500 received · list incomplete"
    );
    assert!(view.rows.is_empty());
    assert!(view.targets.is_empty());
    assert!(view.resources_loading);

    snapshot.state = State::Ready;
    snapshot.objects = projected_objects(vec![object(Some("old-uid"), json!({"phase":"Running"}))]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    let rows = view.rows.clone();
    let targets = view.targets.clone();
    let containers = view.container_choices.clone();
    assert_eq!(rows[0].uid, "old-uid");
    assert!(view.status.starts_with("Live ·"));
    assert!(!view.resources_loading);

    snapshot.state = State::Listing {
        received: 1000,
        pages: 2,
        completed_scopes: 1,
        total_scopes: 2,
    };
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(
        view.status,
        "Refreshing resources · 1000 received · showing previous complete list"
    );
    assert!(Arc::ptr_eq(&rows, &view.rows));
    assert!(Arc::ptr_eq(&targets, &view.targets));
    assert!(Arc::ptr_eq(&containers, &view.container_choices));
    assert_eq!(view.rows.len(), 1);
    assert!(view.resources_loading);

    snapshot.state = State::Ready;
    snapshot.objects = projected_objects(vec![object(
        Some("replacement-uid"),
        json!({"phase":"Pending"}),
    )]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert!(!Arc::ptr_eq(&rows, &view.rows));
    assert_eq!(view.rows[0].uid, "replacement-uid");
    assert_eq!(view.targets[0].uid, "replacement-uid");
    assert!(!view.container_choices.contains_key("old-uid"));
}

#[test]
fn watch_updates_reuse_actions_and_cell_facts_until_their_inputs_change() {
    let mut view = View::default();
    let mut projected = None;
    let mut pod = object(Some("same-uid"), json!({"phase":"Running"}));
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![pod.clone()]),
        revision: 1,
    };
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    let targets = view.targets.clone();
    let choices = view.container_choices.clone();
    let readiness = view.readiness.clone();

    let Object::Pod(value) = &mut pod else {
        unreachable!()
    };
    Arc::make_mut(value).metadata.resource_version = Some("next-version".into());
    snapshot.objects = projected_objects(vec![pod.clone()]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(
        view.rows[0].resource_version.as_deref(),
        Some("next-version")
    );
    assert!(Arc::ptr_eq(&targets, &view.targets));
    assert!(Arc::ptr_eq(&choices, &view.container_choices));
    assert!(Arc::ptr_eq(&readiness, &view.readiness));

    let Object::Pod(value) = &mut pod else {
        unreachable!()
    };
    Arc::make_mut(value).spec.as_mut().unwrap().containers[0].name = "replacement".into();
    snapshot.objects = projected_objects(vec![pod]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    let available = &view.container_choices["same-uid"];
    assert!(available.iter().any(|name| name == "replacement"));
    assert!(!available.iter().any(|name| name == "main"));
}

#[test]
fn watch_rows_share_payloads_and_keep_metrics_with_their_uid() {
    use kithscope_kube::ListProjection;
    let pod = |name: &str, uid: &str| {
        let Object::Pod(mut pod) = object(Some(uid), json!({"phase":"Running"})) else {
            unreachable!()
        };
        Arc::make_mut(&mut pod).metadata.name = Some(name.into());
        ListRow::from_object(Object::Pod(pod))
    };
    let a = pod("first", "a");
    let b = pod("second", "b");
    let c = pod("third", "c");
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: Arc::new(vec![a.clone(), b.clone()]),
        revision: 1,
    };
    let mut view = View::default();
    let mut projected = None;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    let raw = view.rows.clone();
    let mut sample = crate::overview_metrics::PodUsage {
        cpu_cores: Some(0.25),
        ..Default::default()
    };
    sample.identity.uid = Some("a".into());
    Arc::make_mut(&mut view.pod_usage).insert(("kithscope-test".into(), "first".into()), sample);
    apply_usage(&mut view, Kind::Pods);
    let measured = view.rows.clone();
    assert_eq!(measured[0].cpu_milli, 250);
    assert!(!raw[0].cpu_reported);
    assert!(Arc::ptr_eq(&raw[1], &measured[1]));

    snapshot.objects = Arc::new(vec![a.clone(), c.clone(), b.clone()]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert!(Arc::ptr_eq(&measured[0], &view.rows[0]));
    assert!(Arc::ptr_eq(&measured[1], &view.rows[2]));
    snapshot.objects = Arc::new(vec![b.clone(), a, c]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(view.rows[1].cpu_milli, 250);
    assert!(!view.rows[0].cpu_reported);
    assert_eq!(view.targets[1].uid, "a");
    let metrics = std::mem::take(&mut view.pod_usage);
    apply_usage(&mut view, Kind::Pods);
    assert!(!view.rows[1].cpu_reported);
    assert!(Arc::ptr_eq(&measured[1], &view.rows[0]));
    view.pod_usage = metrics;

    snapshot.objects = Arc::new(vec![b, pod("first", "new-a")]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(view.rows.len(), 2);
    assert_eq!(view.targets[1].uid, "new-a");
    assert!(!view.rows[1].cpu_reported);
    assert!(!view.readiness.contains_key("a"));
    assert!(!view.readiness.contains_key("c"));
    assert_eq!(measured[0].uid, "a");
    assert_eq!(measured[0].cpu_milli, 250);
}

#[test]
fn retained_object_identity_cannot_reuse_targets_from_an_old_stamp() {
    let mut view = View::default();
    let mut projected = None;
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![object(Some("same-uid"), json!({"phase":"Running"}))]),
        revision: 1,
    };
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    let old_targets = view.targets.clone();
    snapshot.stamp.epoch += 1;
    snapshot.stamp.generation += 1;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert!(!Arc::ptr_eq(&old_targets, &view.targets));
    assert_eq!(view.targets[0].stamp, snapshot.stamp);
}

#[test]
fn failed_config_load_after_scope_change_surfaces_error_for_current_generation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let service = idle_service();
        // This path is only inspected by the explicit loader. Nothing is written
        // and no default configuration can be selected as a fallback.
        let absent = std::env::temp_dir()
            .join(format!("kithscope-live-tests-{}-absent-source", std::process::id()))
            .join("never-created.kubeconfig");
        assert!(!absent.exists());
        service.connect(absent, "chosen-test-context".into(), vec!["first".into()]);
        let runner = tokio::spawn(run(service.shared.clone()));
        tokio::time::timeout(Duration::from_secs(3), async {
            // run() publishes the initial shell before its first 25ms wait.
            // On this current-thread runtime, observing that publication allows
            // the scope change before the next service iteration.
            loop {
                if service.shared.view.lock().unwrap().status == "Loading explicit connection…" {
                    break;
                }
                tokio::task::yield_now().await;
            }
            service.scope(Kind::Deployments, vec!["second".into()]);
            let generation = service.shared.request.lock().unwrap().generation;
            loop {
                let view = service.view();
                if view.status.contains("Cannot open the explicitly selected kubeconfig") {
                    assert_eq!(view.generation, generation);
                    assert_eq!(view.epoch, 1);
                    assert!(!view.connected);
                    assert!(!view.resources_loading);
                    assert!(view.rows.is_empty());
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("failed explicit loading must become an actionable error after a concurrent scope change");
        drop(service);
        tokio::time::timeout(Duration::from_secs(1), runner)
            .await
            .expect("service must shut down")
            .unwrap();
    });
}

#[test]
fn resource_publication_rejects_obsolete_epoch_and_scope() {
    let service = idle_service();
    service.connect(
        "/never-read-explicit-test-source".into(),
        "chosen".into(),
        vec![],
    );
    let current = service.shared.request.lock().unwrap().clone();
    let mut fresh = View {
        epoch: current.epoch,
        generation: current.generation,
        status: "accepted current view".into(),
        ..Default::default()
    };
    publish(&service.shared, &mut fresh);
    let accepted = service.shared.view.lock().unwrap().clone();
    assert_eq!(accepted.status, "accepted current view");
    for (epoch, generation) in [
        (current.epoch + 1, current.generation),
        (current.epoch, current.generation + 1),
        (current.epoch.saturating_sub(1), current.generation),
    ] {
        let mut stale = View {
            epoch,
            generation,
            status: "obsolete payload must not publish".into(),
            ..Default::default()
        };
        publish(&service.shared, &mut stale);
        assert!(Arc::ptr_eq(&accepted, &service.shared.view.lock().unwrap()));
    }
    service.scope(Kind::Deployments, vec!["new-scope".into()]);
    publish(&service.shared, &mut fresh);
    assert!(Arc::ptr_eq(&accepted, &service.shared.view.lock().unwrap()));
    assert!(service.view().rows.is_empty());
    assert!(!service.view().status.contains("accepted current view"));
}

#[test]
fn new_log_opens_reject_navigation_before_the_next_view_publication() {
    for transition in ["namespace", "kind", "connection", "disconnect"] {
        let service = idle_service();
        open_published_logs(&service, "original-uid");
        let original = target("original-uid");
        let published = service.shared.view.lock().unwrap().clone();
        let generation = service.shared.request.lock().unwrap().log_generation;
        set_log_view(
            &service,
            LogView {
                generation,
                text: "retained original session".into(),
                ..Default::default()
            },
        );
        match transition {
            "namespace" => service.scope(Kind::Pods, vec!["different-namespace".into()]),
            "kind" => service.scope(Kind::Deployments, vec!["kithscope-test".into()]),
            "connection" => service.connect(
                "/explicitly-unused-replacement-source".into(),
                "other-context".into(),
                vec![],
            ),
            "disconnect" => service.disconnect(),
            _ => unreachable!(),
        }
        assert!(
            Arc::ptr_eq(&published, &service.shared.view.lock().unwrap()),
            "the old visible target must still be cached to exercise the pre-poll race"
        );
        assert!(
            !service.open_logs(original.clone(), "main".into(), true),
            "{transition}"
        );
        let request = service.shared.request.lock().unwrap();
        assert_eq!(
            request.log_generation, generation,
            "rejection must not replace an existing session"
        );
        let (retained, container, previous) = request.log().unwrap();
        assert_eq!(retained.uid, original.uid);
        assert_eq!(retained.stamp, original.stamp);
        assert_eq!(container, "main");
        assert!(!previous);
        drop(request);
        assert_eq!(service.log_view().text, "retained original session");

        // Browsing invalidates a NEW open, not an explicit source change in an
        // already retained original session (even after disconnect).
        service.change_log_source("sidecar".into(), true);
        let request = service.shared.request.lock().unwrap();
        let (retained, container, previous) = request.log().unwrap();
        assert_eq!(retained.uid, original.uid);
        assert_eq!(retained.stamp, original.stamp);
        assert_eq!(container, "sidecar");
        assert!(*previous);
        assert_eq!(request.log_generation, generation + 1);
    }
}

#[test]
fn new_log_open_requires_exact_identity_in_the_current_published_view() {
    let service = idle_service();
    assert!(!service.open_logs(target("uid"), "main".into(), false));
    assert!(service.shared.request.lock().unwrap().log().is_none());
    publish_log_target(&service, target("uid"));
    for field in [
        "uid",
        "empty-uid",
        "connection",
        "epoch",
        "generation",
        "namespace",
        "name",
        "kind",
    ] {
        let mut forged = target("uid");
        match field {
            "uid" => forged.uid = "same-name-replacement-uid".into(),
            "empty-uid" => forged.uid.clear(),
            "connection" => forged.stamp.connection = "other-source#context".into(),
            "epoch" => forged.stamp.epoch += 1,
            "generation" => forged.stamp.generation += 1,
            "namespace" => forged.namespace = "different-namespace".into(),
            "name" => forged.name = "different-name".into(),
            "kind" => forged.kind = Kind::Deployments,
            _ => unreachable!(),
        }
        assert!(!service.open_logs(forged, "main".into(), false), "{field}");
        let request = service.shared.request.lock().unwrap();
        assert!(request.log().is_none());
        assert_eq!(request.log_generation, 0);
    }
    assert!(service.open_logs(target("uid"), "main".into(), false));
    let original_generation = service.shared.request.lock().unwrap().log_generation;
    // A completed watch projection replaces the UID without changing scope.
    publish_log_target(&service, target("replacement-uid"));
    assert!(!service.open_logs(target("uid"), "main".into(), false));
    assert_eq!(
        service.shared.request.lock().unwrap().log_generation,
        original_generation
    );
    assert!(service.open_logs(target("replacement-uid"), "main".into(), true));
    assert_eq!(
        service.shared.request.lock().unwrap().log_generation,
        original_generation + 1
    );
}

#[test]
fn new_log_open_rejects_a_stale_published_view_even_with_a_current_target_argument() {
    let service = idle_service();
    publish_log_target(&service, target("uid"));
    {
        let mut request = service.shared.request.lock().unwrap();
        request.generation += 1;
    }
    let mut current = target("uid");
    current.stamp.generation += 1;
    assert!(!service.open_logs(current.clone(), "main".into(), false));
    // Publishing the matching resource set is necessary, not merely changing
    // the argument stamp to resemble the new request.
    publish_log_target(&service, current.clone());
    assert!(service.open_logs(current, "main".into(), false));
}

#[test]
fn opening_another_uid_suppresses_previous_log_payload_immediately() {
    let service = idle_service();
    open_published_logs(&service, "old-uid");
    let generation = service.shared.request.lock().unwrap().log_generation;
    set_log_view(
        &service,
        LogView {
            generation,
            text: "OLD UID LOG CONTENT".into(),
            context: "old source".into(),
            ..Default::default()
        },
    );
    assert_eq!(service.log_view().text, "OLD UID LOG CONTENT");
    open_published_logs(&service, "replacement-uid");
    let current = service.log_view();
    assert!(current.text.is_empty());
    assert!(!current.context.contains("old source"));
    assert_eq!(current.generation, generation + 1);
}

#[test]
fn changing_container_or_instance_suppresses_old_log_payload() {
    let service = idle_service();
    open_published_logs(&service, "uid");
    for (container, previous) in [("sidecar", false), ("sidecar", true)] {
        let generation = service.shared.request.lock().unwrap().log_generation;
        set_log_view(
            &service,
            LogView {
                generation,
                text: "PRIOR CONTAINER OR INSTANCE".into(),
                ..Default::default()
            },
        );
        service.change_log_source(container.into(), previous);
        let current = service.log_view();
        assert!(current.text.is_empty());
        assert_eq!(current.generation, generation + 1);
        let request = service.shared.request.lock().unwrap();
        let (target, selected, old) = request.log().unwrap();
        assert_eq!(target.uid, "uid");
        assert_eq!(target.stamp, stamp());
        assert_eq!(selected, container);
        assert_eq!(*old, previous);
    }
}

#[test]
fn closing_logs_suppresses_old_buffer_without_retargeting_on_navigation() {
    let service = idle_service();
    open_published_logs(&service, "uid");
    let generation = service.shared.request.lock().unwrap().log_generation;
    set_log_view(
        &service,
        LogView {
            generation,
            text: "retained original session".into(),
            ..Default::default()
        },
    );
    service.connect(
        "/different-explicit-source".into(),
        "other-context".into(),
        vec![],
    );
    service.scope(Kind::Deployments, vec!["other-namespace".into()]);
    assert_eq!(service.log_view().text, "retained original session");
    assert_eq!(
        service
            .shared
            .request
            .lock()
            .unwrap()
            .log()
            .as_ref()
            .unwrap()
            .0
            .stamp,
        stamp()
    );
    service.close_logs();
    assert!(service.log_view().text.is_empty());
    assert!(service.shared.request.lock().unwrap().log().is_none());
}

#[test]
fn normalization_requires_uid_and_preserves_replacement_identity_and_stamp() {
    let missing = object(None, json!({"phase":"Pending"}));
    assert!(normalize(&missing, &stamp(), Kind::Pods).is_none());
    let old = normalize(
        &object(Some("old-uid"), json!({"phase":"Pending"})),
        &stamp(),
        Kind::Pods,
    )
    .unwrap();
    let new = normalize(
        &object(Some("new-uid"), json!({"phase":"Pending"})),
        &stamp(),
        Kind::Pods,
    )
    .unwrap();
    assert_eq!(old.0.name, new.0.name);
    assert_ne!(old.0.uid, new.0.uid);
    assert_ne!(old.1.uid, new.1.uid);
    assert_eq!(new.1.stamp, stamp());
    assert_eq!(new.1.namespace, "kithscope-test");
    assert_eq!(new.0.node, "—");
}

#[test]
fn normal_pending_is_not_attention_but_unschedulable_is() {
    let pending = object(Some("uid"), json!({"phase":"Pending"}));
    let (row, _) = normalize(&pending, &stamp(), Kind::Pods).unwrap();
    assert!(row.attention(1_800_000_000).is_none());
    let unschedulable = object(
        Some("uid"),
        json!({"phase":"Pending","conditions":[{"type":"PodScheduled","status":"False","reason":"Unschedulable"}]}),
    );
    let (row, _) = normalize(&unschedulable, &stamp(), Kind::Pods).unwrap();
    assert!(row.scheduling_failure);
    assert!(row.attention(1_800_000_000).is_some());
}

#[test]
fn readiness_gate_failure_remains_unready_even_if_container_is_ready() {
    let pod = object(
        Some("uid"),
        json!({
            "phase":"Running",
            "conditions":[{"type":"Ready","status":"False","reason":"ReadinessGatesNotReady"}],
            "containerStatuses":[{"name":"main","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}}]
        }),
    );
    let (row, _) = normalize(&pod, &stamp(), Kind::Pods).unwrap();
    assert!(!row.ready);
    assert!(row.attention(1_800_000_000).is_some());
}

#[test]
fn failed_init_container_wins_over_later_container_creating_status() {
    let pod = object(
        Some("uid"),
        json!({
            "phase":"Pending",
            "initContainerStatuses":[{"name":"init","image":"fixture","imageID":"fixture","ready":false,"restartCount":3,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}],
            "containerStatuses":[{"name":"main","image":"fixture","imageID":"fixture","ready":false,"restartCount":0,"state":{"waiting":{"reason":"ContainerCreating"}}}]
        }),
    );
    let (row, _) = normalize(&pod, &stamp(), Kind::Pods).unwrap();
    assert!(
        row.status.contains("CrashLoopBackOff"),
        "current init failure must not be overwritten by another container: {}",
        row.status
    );
    assert_eq!(row.restarts, 3);
}

#[test]
fn detail_display_is_bounded_without_splitting_utf8_and_discloses_omission() {
    let text = display_text("你".repeat(40_000));
    assert!(text.len() < 66 * 1024);
    assert!(text.contains("Display limited to 64 KiB"));
    assert!(!text.contains('�'));
    assert_eq!(
        display_text("small factual payload".into()),
        "small factual payload"
    );
}

#[test]
fn stop_log_action_survives_bounded_control_queue_flood() {
    let service = idle_service();
    open_published_logs(&service, "uid");
    service.log_action(LogAction::Stop);
    for index in 0..64 {
        service.log_action(LogAction::Search(format!("queued-search-{index}")));
    }
    let request = service.shared.request.lock().unwrap();
    assert!(request.log_actions().len() <= 32);
    assert!(
        request
            .log_actions()
            .iter()
            .any(|(generation, action)| *generation == request.log_generation
                && matches!(action, LogAction::Stop)),
        "bounded coalescing may discard stale search controls, but must retain Stop"
    );
}

#[test]
fn changing_source_replaces_worker_session_and_resets_follow_and_search() {
    // Exercise the real owned worker without inventing a connected cluster.
    // An explicitly unavailable connection produces an error session; changing
    // its source still uses the production session-lifecycle path.
    let service = log_worker_service("uid");
    let wait_until = |predicate: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !predicate() {
            assert!(
                std::time::Instant::now() < deadline,
                "log worker state did not become observable before deadline"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait_until(&|| !service.shared.log.lock().unwrap().is_empty());
    service.log_action(LogAction::Follow(false));
    service.log_action(LogAction::Search("old-buffer-query".into()));
    wait_until(&|| {
        service
            .shared
            .log
            .lock()
            .unwrap()
            .last()
            .map(|(_, session)| session)
            .is_some_and(|session| !session.follow && session.search() == "old-buffer-query")
    });
    let old_generation = service.shared.request.lock().unwrap().log_generation;
    service.change_log_source("sidecar".into(), true);
    wait_until(&|| {
        service
            .shared
            .log
            .lock()
            .unwrap()
            .last()
            .map(|(_, session)| session)
            .is_some_and(|session| {
                session.generation() != old_generation
                    && session.target().container == "sidecar"
                    && session.target().previous
            })
    });
    let guard = service.shared.log.lock().unwrap();
    let session = &guard.last().unwrap().1;
    assert!(session.follow);
    assert!(session.search().is_empty());
    assert!(session.buffer.lines.is_empty());
    assert_eq!(session.target().uid, "uid");
    assert_eq!(session.target().connection, stamp().connection.as_ref());
    assert_eq!(session.target().epoch, stamp().epoch);
    drop(guard);
}

#[test]
fn selecting_an_older_log_page_does_not_reset_its_anchor_on_repeated_pause() {
    let service = log_worker_service("uid");
    let wait_until = |predicate: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !predicate() {
            assert!(
                std::time::Instant::now() < deadline,
                "log worker control did not complete before deadline"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait_until(&|| !service.shared.log.lock().unwrap().is_empty());
    {
        // An explicit in-memory stream fixture exercises the actual worker's
        // controls without claiming a connection or opening any network API.
        let mut guard = service.shared.log.lock().unwrap();
        let session = &mut guard.last_mut().unwrap().1;
        session.state = StreamState::Streaming;
        let target = session.target().clone();
        for line in 1..=400 {
            assert!(session.ingest(
                &target,
                session.generation(),
                format!("fixture retained line {line:03}")
            ));
        }
    }
    service.log_action(LogAction::Older);
    wait_until(&|| {
        service
            .shared
            .log
            .lock()
            .unwrap()
            .last()
            .map(|(_, session)| session)
            .is_some_and(|s| !s.follow && s.anchor == Some(201))
    });
    {
        let mut guard = service.shared.log.lock().unwrap();
        guard.last_mut().unwrap().1.selection = Some((201, 205));
    }
    service.log_action(LogAction::Follow(false));
    service.log_action(LogAction::Follow(false));
    // Reapplying the unchanged query clears selection without changing scope;
    // its processed selection state acknowledges the preceding pause controls.
    service.log_action(LogAction::Search(String::new()));
    wait_until(&|| {
        service
            .shared
            .log
            .lock()
            .unwrap()
            .last()
            .map(|(_, session)| session)
            .is_some_and(|s| s.selection.is_none())
    });
    {
        let mut guard = service.shared.log.lock().unwrap();
        let session = &mut guard.last_mut().unwrap().1;
        assert_eq!(
            session.anchor,
            Some(201),
            "repeated pause must retain the Older-page anchor"
        );
        let target = session.target().clone();
        for line in 401..=420 {
            assert!(session.ingest(
                &target,
                session.generation(),
                format!("fixture retained line {line:03}")
            ));
        }
        assert_eq!(session.anchor, Some(201));
        assert!(session.selection.is_none());
    }
    service.log_action(LogAction::Search(String::new()));
    wait_until(&|| {
        service
            .log_view()
            .text
            .starts_with("   201  fixture retained line 201")
    });
    let guard = service.shared.log.lock().unwrap();
    let session = &guard.last().unwrap().1;
    assert!(!session.follow);
    assert_eq!(session.anchor, Some(201));
    assert!(session.selection.is_none());
    assert_eq!(session.buffer.lines.len(), 420);
}

fn pager_session(lines: usize, long: bool) -> Session {
    let target = LogTarget {
        connection: "explicit-in-memory-fixture".into(),
        epoch: 7,
        namespace: "test".into(),
        pod: "same-name".into(),
        uid: "uid".into(),
        container: "main".into(),
        previous: false,
    };
    let mut session = Session::new(target.clone(), 19);
    for id in 1..=lines {
        let length = if long && id % 2 == 0 { 16 * 1024 } else { 1024 };
        let prefix = if id % 2 == 0 { "match" } else { "other" };
        let line = format!("{prefix} {id:04} {}", "x".repeat(length - 20));
        assert!(session.ingest(&target, 19, line));
    }
    session
}
fn rendered_ids(page: &LogPage) -> Vec<u64> {
    assert!(page.text.len() <= LOG_PAGE_BYTES);
    assert!(
        !page.text.contains("More retained matching lines"),
        "paging state never enters selectable log text"
    );
    let ids: Vec<_> = page
        .text
        .lines()
        .filter_map(|line| line.split_whitespace().next()?.parse::<u64>().ok())
        .collect();
    assert!(ids.len() <= LOG_PAGE_LINES);
    assert_eq!(page.first_id, ids.first().copied());
    assert_eq!(page.last_id, ids.last().copied());
    ids
}
#[test]
fn searched_log_pages_cover_all_matches_without_id_or_byte_budget_gaps() {
    let mut session = pager_session(480, false);
    apply_log_action(&mut session, &LogAction::Follow(false));
    apply_log_action(&mut session, &LogAction::Search("match".into()));
    let mut seen = Vec::new();
    let mut pages = Vec::new();
    for _ in 0..480 {
        let page = log_page(&session, None);
        let ids = rendered_ids(&page);
        assert!(!ids.is_empty());
        assert!(
            ids.len() < 100,
            "1KiB lines must be byte-limited before100 lines"
        );
        seen.extend(ids.clone());
        pages.push(ids);
        if !page.has_newer {
            break;
        }
        let last = page.last_id.unwrap();
        apply_log_action(&mut session, &LogAction::Newer);
        assert!(session.anchor.unwrap() > last);
    }
    assert_eq!(seen, (1..=240).map(|id| id * 2).collect::<Vec<_>>());
    // Reverse navigation visits the same adjacent matching windows, without
    // walking numeric IDs that did not match the retained-buffer query.
    for expected in pages.iter().rev().skip(1) {
        apply_log_action(&mut session, &LogAction::Older);
        assert_eq!(rendered_ids(&log_page(&session, None)), *expected);
    }
    assert!(!log_page(&session, None).has_older);
}
#[test]
fn follow_includes_newest_long_matching_line_and_pause_keeps_displayed_first() {
    let mut session = pager_session(24, true);
    apply_log_action(&mut session, &LogAction::Search("match".into()));
    let page = log_page(&session, None);
    let newest = rendered_ids(&page);
    assert_eq!(newest.last(), Some(&24));
    assert!(page.text.contains("match 0024"));
    apply_log_action(&mut session, &LogAction::Follow(false));
    assert_eq!(session.anchor, page.first_id);
    apply_log_action(&mut session, &LogAction::Follow(false));
    assert_eq!(session.anchor, page.first_id);
    apply_log_action(&mut session, &LogAction::Older);
    assert!(
        rendered_ids(&log_page(&session, None))
            .iter()
            .all(|id| *id < page.first_id.unwrap())
    );
    apply_log_action(&mut session, &LogAction::Newer);
    assert_eq!(rendered_ids(&log_page(&session, None)), newest);
    apply_log_action(&mut session, &LogAction::Search("other".into()));
    assert_eq!(
        log_page(&session, None).first_id,
        Some(1),
        "a changed query while paused starts at its first retained match"
    );
    apply_log_action(&mut session, &LogAction::Follow(true));
    assert_eq!(
        log_page(&session, None).last_id,
        Some(23),
        "Follow applies to the newest matching records"
    );
    assert_eq!(session.target().uid, "uid");
    assert_eq!(session.generation(), 19);
}
#[test]
fn mixed_long_and_short_pages_do_not_skip_unseen_lines() {
    let mut session = pager_session(240, true);
    apply_log_action(&mut session, &LogAction::Follow(false));
    apply_log_action(&mut session, &LogAction::Search("".into()));
    // An unchanged query deliberately preserves position. Explicitly anchor this
    // fixture at its first retained ID to inspect every bounded page forward.
    session.anchor = Some(1);
    let mut seen = Vec::new();
    for _ in 0..240 {
        let page = log_page(&session, None);
        seen.extend(rendered_ids(&page));
        if !page.has_newer {
            break;
        }
        apply_log_action(&mut session, &LogAction::Newer);
    }
    assert_eq!(seen, (1..=240).collect::<Vec<_>>());
}
#[test]
fn a_single_oversized_unicode_record_remains_reachable_with_bounded_disclosure() {
    let mut session = pager_session(0, false);
    let target = session.target().clone();
    assert!(session.ingest(&target, 19, "你".repeat(20_000)));
    let page = log_page(&session, None);
    assert_eq!(rendered_ids(&page), vec![1]);
    assert!(page.text.contains("line clipped for display"));
    assert!(!page.text.contains('�'));
}
#[test]
fn failed_or_deleted_detail_populates_every_tab_and_late_failure_is_rejected() {
    let service = idle_service();
    service.connect(
        "/never-read-detail-fixture".into(),
        "fixture".into(),
        vec![],
    );
    let request = service.shared.request.lock().unwrap().clone();
    let mut old = target("old-uid");
    old.stamp.epoch = request.epoch;
    old.stamp.generation = request.generation;
    service.inspect(Some(old.clone()));
    let serial = service.shared.request.lock().unwrap().detail_generation;
    let mut view = View {
        epoch: request.epoch,
        generation: request.generation,
        detail_uid: Some(old.uid.clone()),
        ..Default::default()
    };
    set_detail_message(&mut view, "Loading details…");
    assert_eq!(view.yaml.as_ref(), "Loading details…");
    assert_eq!(view.events, view.detail_text);
    let failure = || kithscope_kube::Error {
        kind: kithscope_kube::ErrorKind::NotFound,
        message: "Resource was deleted or requested history is unavailable.".into(),
        retry_after: None,
    };
    finish_detail(&service.shared, &mut view, serial, &old, Err(failure()));
    assert_eq!(view.yaml, view.events);
    assert_eq!(view.yaml, view.detail_text);
    assert!(view.yaml.contains("unavailable"));
    let mut new = old.clone();
    new.uid = "replacement-uid".into();
    service.inspect(Some(new.clone()));
    set_detail_message(&mut view, "Loading replacement…");
    finish_detail(&service.shared, &mut view, serial, &old, Err(failure()));
    assert_eq!(
        view.yaml.as_ref(),
        "Loading replacement…",
        "late errors must not replace another UID's loading shell"
    );
}

#[test]
fn stopped_large_log_view_keeps_its_snapshot_while_other_work_and_controls_progress() {
    let service = log_worker_service("uid");
    let wait_until = |predicate: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !predicate() {
            assert!(
                std::time::Instant::now() < deadline,
                "owned worker input did not complete"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait_until(&|| !service.shared.log.lock().unwrap().is_empty());
    {
        let mut guard = service.shared.log.lock().unwrap();
        let session = &mut guard.last_mut().unwrap().1;
        session.state = StreamState::Streaming;
        let target = session.target().clone();
        for id in 1..=400 {
            let label = if id % 2 == 0 { "even" } else { "odd" };
            assert!(session.ingest(
                &target,
                session.generation(),
                format!("{label} {id} {}", "x".repeat(16 * 1024 - 32))
            ));
        }
    }
    // The normal service action makes seeded data dirty; fixture insertion
    // alone is deliberately not a production publication signal.
    service.log_action(LogAction::Stop);
    wait_until(&|| {
        service.log_view().status.starts_with("Stopped") && service.log_view().lines == 400
    });
    let before = service.log_view();
    assert!(before.bytes > 6 * 1024 * 1024);
    assert!(before.text.contains("even 400"));
    let absent = std::env::temp_dir()
        .join(format!(
            "kithscope-stopped-log-worker-{}-absent",
            std::process::id()
        ))
        .join("never-created.kubeconfig");
    assert!(!absent.exists());
    service.connect(absent, "explicit-test-context".into(), vec![]);
    wait_until(&|| {
        service
            .view()
            .status
            .contains("Cannot open the explicitly selected kubeconfig")
    });
    assert!(
        Arc::ptr_eq(&before, &service.log_view()),
        "unrelated connection work must retain the idle session snapshot"
    );
    service.log_action(LogAction::Search("odd".into()));
    wait_until(&|| {
        let view = service.log_view();
        !Arc::ptr_eq(&before, &view) && view.text.contains("odd 399")
    });
    let after = service.log_view();
    assert!(!Arc::ptr_eq(&before, &after));
    assert_eq!(after.lines, 400);
    assert_eq!(after.generation, before.generation);
    assert!(after.status.starts_with("Stopped"));
    assert_eq!(
        service
            .shared
            .log
            .lock()
            .unwrap()
            .last()
            .map(|(_, session)| session)
            .unwrap()
            .target()
            .uid,
        "uid"
    );
}

#[test]
fn retained_export_preserves_stopped_original_snapshot_and_ignores_search() {
    let service = idle_service();
    let mut session = pager_session(240, false);
    session.set_search("match");
    session.stop();
    let expected: Vec<_> = session
        .buffer
        .lines
        .iter()
        .map(|(_, line)| line.clone())
        .collect();
    {
        let mut request = service.shared.request.lock().unwrap();
        request.log_generation = 18;
        request.admit_log(Some((target("uid"), "main".into(), false)), None, None);
        assert_eq!(request.log_generation, 19);
    }
    *service.shared.log.lock().unwrap() = vec![(selected_id(&service), session)];
    let receive = service.export_logs(19);
    let mut duplicate = service.export_logs(19);
    assert!(duplicate.try_recv().unwrap().is_err());
    // Browser changes must not retarget or invalidate the original session.
    service.connect(
        "/synthetic/never-loaded".into(),
        "other-context".into(),
        vec![],
    );
    finish_export(&service.shared, Some((selected_id(&service), 19, None)));
    let captured = receive.blocking_recv().unwrap().unwrap();
    assert_eq!(captured.lines, expected);
    assert!(captured.context.contains("UID uid"));
    assert!(captured.context.contains("current instance"));
    service.close_logs();
    service.shared.log.lock().unwrap().clear();
    assert_eq!(captured.lines.len(), 240);
}

#[test]
fn retained_export_rejects_closed_or_changed_source_and_missing_session() {
    let service = idle_service();
    open_published_logs(&service, "uid");
    let receive = service.export_logs(1);
    service.change_log_source("main".into(), true);
    finish_export(&service.shared, Some((selected_id(&service), 2, None)));
    assert!(receive.blocking_recv().unwrap().is_err());
    let receive = service.export_logs(2);
    finish_export(&service.shared, Some((selected_id(&service), 2, None)));
    assert!(receive.blocking_recv().unwrap().is_err());
    let receive = service.export_logs(2);
    service.close_logs();
    finish_export(&service.shared, Some((selected_id(&service), 3, None)));
    assert!(receive.blocking_recv().unwrap().is_err());
}

#[test]
fn advanced_log_actions_keep_valid_filters_on_regex_errors_and_highlight_displayed_text() {
    use kithscope_core::log_format::{Severity, TimestampDisplay};
    let mut session = pager_session(0, false);
    let target = session.target().clone();
    for raw in [
        "2024-01-01T00:00:01Z INFO healthy",
        "2024-01-01T00:00:02Z ERROR failed 42",
        "2024-01-01T00:00:03Z unknown failed 42",
    ] {
        assert!(session.ingest(&target, 19, raw.into()));
    }
    apply_log_action(
        &mut session,
        &LogAction::SearchOptions {
            query: r"failed \d+".into(),
            mode: SearchMode::Regex,
            severity: SeverityFilter::AtLeast(Severity::Warn),
        },
    );
    apply_log_action(
        &mut session,
        &LogAction::Display(DisplayOptions {
            timestamps: TimestampDisplay::Hidden,
            pretty_json: false,
            structured: false,
        }),
    );
    let page = log_page(&session, None);
    assert_eq!(rendered_ids(&page), [2]);
    assert!(!page.text.contains("2024-01-01"));
    assert!(
        page.highlights
            .iter()
            .any(|highlight| highlight.kind == HighlightKind::Search
                && &page.text[highlight.range.clone()] == "failed 42")
    );
    assert!(
        page.highlights
            .iter()
            .any(|highlight| highlight.kind == HighlightKind::Severity(Severity::Error))
    );
    let before = page.text;
    apply_log_action(
        &mut session,
        &LogAction::SearchOptions {
            query: "[".into(),
            mode: SearchMode::Regex,
            severity: SeverityFilter::All,
        },
    );
    assert!(session.search_error.is_some());
    assert_eq!(log_page(&session, None).text, before);
    assert_eq!(session.buffer.lines.len(), 3);
}

#[test]
fn aggregation_request_retains_original_pod_and_rejects_unbounded_or_invalid_selections() {
    let service = idle_service();
    assert!(service.change_log_aggregation(vec!["main".into()]).is_err());
    open_published_logs(&service, "original-uid");
    service.connect(
        "/explicitly-not-loaded".into(),
        "other-browser-context".into(),
        vec![],
    );
    service
        .change_log_aggregation(vec!["main".into(), "sidecar".into()])
        .unwrap();
    let request = service.shared.request.lock().unwrap();
    let (target, containers, previous) = request.log().unwrap();
    assert_eq!(target.uid, "original-uid");
    assert_eq!(target.stamp.epoch, 7);
    assert_eq!(containers, "main,sidecar");
    assert!(!previous);
    let generation = request.log_generation;
    drop(request);
    for invalid in [
        vec![],
        vec!["main".into(); 9],
        vec!["main".into(), "main".into()],
        vec!["main,sidecar".into()],
        vec!["bad\nname".into()],
    ] {
        assert!(service.change_log_aggregation(invalid).is_err());
    }
    assert_eq!(
        service.shared.request.lock().unwrap().log_generation,
        generation
    );
}

#[test]
fn aggregate_ingestion_labels_sources_keeps_raw_and_rejects_obsolete_uid_generation() {
    let mut session = pager_session(0, false);
    let main = session.target().clone();
    let sidecar = LogTarget {
        container: "sidecar".into(),
        ..main.clone()
    };
    session
        .configure_sources(vec![main.clone(), sidecar.clone()])
        .unwrap();
    let mut state = StreamState::Connecting;
    assert!(ingest_log_message(
        &mut session,
        &main,
        19,
        &LogWindow::Live,
        &mut state,
        LogMessage::Line {
            text: "2024-01-01T00:00:02Z INFO main second".into(),
            truncated: false,
        }
    ));
    assert!(ingest_log_message(
        &mut session,
        &sidecar,
        19,
        &LogWindow::Live,
        &mut state,
        LogMessage::Line {
            text: "2024-01-01T08:00:01+08:00 WARN sidecar first".into(),
            truncated: true,
        }
    ));
    let page = log_page(&session, None);
    assert!(page.ordering.starts_with("Timestamp order within"));
    assert!(page.text.find("sidecar first").unwrap() < page.text.find("main second").unwrap());
    assert!(page.text.contains("[same-name/sidecar]"));
    assert_eq!(session.buffer.truncated, 1);
    assert!(
        session
            .buffer
            .lines
            .iter()
            .all(|(_, raw)| !raw.starts_with('['))
    );
    let mut changed = main.clone();
    changed.uid = "replacement".into();
    assert!(!ingest_log_message(
        &mut session,
        &changed,
        19,
        &LogWindow::Live,
        &mut state,
        LogMessage::Connected
    ));
    assert!(!ingest_log_message(
        &mut session,
        &main,
        18,
        &LogWindow::Live,
        &mut state,
        LogMessage::End
    ));
    assert!(ingest_log_message(
        &mut session,
        &sidecar,
        19,
        &LogWindow::Live,
        &mut state,
        LogMessage::Line {
            text: "unknown timestamp".into(),
            truncated: false
        }
    ));
    assert!(
        log_page(&session, None)
            .ordering
            .starts_with("Arrival order")
    );
    let mut exported = Vec::new();
    session.export(&mut exported).unwrap();
    let exported = String::from_utf8(exported).unwrap();
    assert!(exported.contains("[same-name/main] 2024-01-01T00:00:02Z INFO main second"));
    assert!(exported.contains("[same-name/sidecar] unknown timestamp"));
    session.stop();
    assert!(!ingest_log_message(
        &mut session,
        &main,
        19,
        &LogWindow::Live,
        &mut state,
        LogMessage::Connected
    ));
    assert_eq!(session.buffer.lines.len(), 3);
}

#[test]
fn structured_log_display_bounds_text_and_attributes_with_raw_retained() {
    use kithscope_core::log_format::TimestampDisplay;
    let mut session = pager_session(0, false);
    let target = session.target().clone();
    for _ in 0..200 {
        let line = format!(
            r#"{{"level":"error","msg":"界","values":[{}]}}"#,
            vec!["12345"; 200].join(",")
        );
        assert!(session.ingest(&target, 19, line));
    }
    apply_log_action(
        &mut session,
        &LogAction::Display(DisplayOptions {
            timestamps: TimestampDisplay::Raw,
            pretty_json: true,
            structured: false,
        }),
    );
    let page = log_page(&session, None);
    assert!(page.text.len() <= LOG_PAGE_BYTES);
    assert!(page.highlights.len() <= 4096);
    assert!(page.has_older);
    for highlight in &page.highlights {
        assert!(page.text.get(highlight.range.clone()).is_some());
    }
    assert!(page.text.contains("\n  \"level\": \"error\""));
    assert!(
        session
            .buffer
            .lines
            .front()
            .unwrap()
            .1
            .starts_with("{\"level\"")
    );
}

#[test]
fn published_readiness_is_factual_and_absent_status_stays_unknown() {
    let pod = object(
        Some("known"),
        json!({"phase":"Running", "containerStatuses":[
            {"name":"main","ready":true,"restartCount":0,"image":"fixture","imageID":"fixture"}
        ]}),
    );
    let unknown = object(Some("unknown"), json!({"phase":"Pending"}));
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![pod, unknown]),
        revision: 1,
    };
    let mut view = View::default();
    let mut projected = None;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(view.readiness["known"], "1/1");
    assert_eq!(view.readiness["unknown"], "—");
    let readiness = view.readiness.clone();
    snapshot.state = State::Listing {
        received: 10,
        pages: 1,
        completed_scopes: 0,
        total_scopes: 1,
    };
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert!(Arc::ptr_eq(&view.readiness, &readiness));
}

#[test]
fn quiet_renewal_refreshes_the_stale_notice_without_republishing_the_list() {
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![object(Some("uid"), json!({"phase":"Running"}))]),
        revision: 1,
    };
    let mut view = View::default();
    let mut projected = None;
    let mut apply = |view: &mut View, snapshot: &_| {
        apply_resource_snapshot(view, &mut projected, snapshot, Kind::Pods)
    };
    assert!(apply(&mut view, &snapshot));
    view.list_confirmed_at = Some(1);
    snapshot.revision += 1;
    assert!(!apply(&mut view, &snapshot));
    let confirmed = view.list_confirmed_at.unwrap();
    assert!(confirmed > 1);

    snapshot.state = State::Stale(kithscope_kube::Error {
        kind: kithscope_kube::ErrorKind::Offline,
        message: "Connection interrupted.".into(),
        retry_after: None,
    });
    assert!(apply(&mut view, &snapshot));
    assert_eq!(view.list_confirmed_at, Some(confirmed));
    assert!(
        view.list_notice("pods", confirmed + 180)
            .unwrap()
            .trust
            .contains("confirmed 3 min ago")
    );
    snapshot.state = State::Ready;
    assert!(apply(&mut view, &snapshot));
    assert!(view.list_notice("pods", confirmed + 180).is_none());

    snapshot.objects = projected_objects(vec![object(Some("uid"), json!({"phase":"Pending"}))]);
    assert!(apply(&mut view, &snapshot));
    snapshot.stamp.generation += 1;
    assert!(apply(&mut view, &snapshot));
}

#[test]
fn single_source_controls_cannot_smuggle_aggregate_or_invalid_container_names() {
    let service = idle_service();
    let target = target("uid");
    publish_log_target(&service, target.clone());
    for invalid in ["", "main,sidecar", "bad\nname", "-main", "Main"] {
        assert!(!service.open_logs(target.clone(), invalid.into(), false));
    }
    assert!(service.open_logs(target, "main".into(), false));
    let generation = service.shared.request.lock().unwrap().log_generation;
    service.change_log_source("main,sidecar".into(), true);
    let request = service.shared.request.lock().unwrap();
    assert_eq!(request.log_generation, generation);
    let (_, container, previous) = request.log().unwrap();
    assert_eq!(container, "main");
    assert!(!previous);
}

#[test]
fn invalid_regex_is_published_by_worker_without_losing_last_valid_display_or_selection() {
    let service = log_worker_service("uid");
    let wait_until = |predicate: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !predicate() {
            assert!(
                std::time::Instant::now() < deadline,
                "owned log worker did not publish an action"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait_until(&|| !service.shared.log.lock().unwrap().is_empty());
    {
        let mut guard = service.shared.log.lock().unwrap();
        let session = &mut guard.last_mut().unwrap().1;
        session.state = StreamState::Streaming;
        let target = session.target().clone();
        assert!(session.ingest(&target, session.generation(), "ERROR failure 42".into()));
    }
    service.log_action(LogAction::Stop);
    wait_until(&|| service.log_view().text.contains("failure 42"));
    service.log_action(LogAction::SearchOptions {
        query: r"failure \d+".into(),
        mode: SearchMode::Regex,
        severity: SeverityFilter::All,
    });
    wait_until(&|| service.log_view().search_mode == SearchMode::Regex);
    let text = service.log_view().text.clone();
    {
        let mut guard = service.shared.log.lock().unwrap();
        guard.last_mut().unwrap().1.selection = Some((1, 1));
    }
    service.log_action(LogAction::SearchOptions {
        query: "[".into(),
        mode: SearchMode::Regex,
        severity: SeverityFilter::All,
    });
    wait_until(&|| !service.log_view().search_error.is_empty());
    assert_eq!(service.log_view().text, text);
    assert_eq!(
        service
            .shared
            .log
            .lock()
            .unwrap()
            .last()
            .map(|(_, session)| session)
            .unwrap()
            .selection,
        Some((1, 1))
    );
    service.log_action(LogAction::SearchOptions {
        query: "failure".into(),
        mode: SearchMode::Literal,
        severity: SeverityFilter::All,
    });
    wait_until(&|| service.log_view().search_error.is_empty());
    assert_eq!(service.log_view().search_mode, SearchMode::Literal);
}

#[test]
fn deployment_zero_omitted_readiness_differs_from_unreported_status() {
    let deployment = |uid: &str, status: serde_json::Value| {
        Object::Deployment(Arc::new(serde_json::from_value(json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":uid,"namespace":"lab","uid":uid,"resourceVersion":"1","generation":1},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"test"}},"template":{"metadata":{"labels":{"app":"test"}},"spec":{"containers":[{"name":"main","image":"fixture"}]}}},"status":status})).unwrap()))
    };
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![
            deployment("zero", json!({"observedGeneration":1,"replicas":1})),
            deployment("unknown", json!({})),
        ]),
        revision: 1,
    };
    let mut view = View::default();
    Arc::make_mut(&mut view.pod_usage).insert(
        ("lab".into(), "matching-pod".into()),
        crate::overview_metrics::PodUsage {
            cpu_cores: Some(0.125),
            labels: [("app".into(), "test".into())].into(),
            ..Default::default()
        },
    );
    let mut projected = None;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Deployments);
    assert!(
        view.rows
            .iter()
            .all(|row| row.cpu_reported && row.cpu_milli == 125)
    );
    assert_eq!(view.readiness["zero"], "0/1");
    assert_eq!(view.readiness["unknown"], "—");
    let frozen = view.rows.clone();
    let Object::Deployment(mut update) = deployment("zero", json!({"readyReplicas":1})) else {
        unreachable!()
    };
    Arc::make_mut(&mut update)
        .spec
        .as_mut()
        .unwrap()
        .selector
        .match_labels = Some([("app".into(), "replacement".into())].into());
    let update = projected_objects(vec![Object::Deployment(update)]);
    snapshot.objects = Arc::new(vec![snapshot.objects[1].clone(), update[0].clone()]);
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Deployments);
    assert_eq!(view.targets[0].uid, "unknown");
    assert_eq!(view.targets[1].uid, "zero");
    assert_eq!(view.readiness["zero"], "1/1");
    assert!(!view.rows[1].cpu_reported);
    assert_eq!(view.rows[0].cpu_milli, 125);
    assert_eq!(frozen[0].cpu_milli, 125);
}

#[test]
fn deployment_scaled_to_zero_reads_so_and_needs_no_attention() {
    let deployment = |uid: &str, replicas: i32, status: serde_json::Value| {
        Object::Deployment(Arc::new(serde_json::from_value(json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":uid,"namespace":"lab","uid":uid,"resourceVersion":"1","generation":1},"spec":{"replicas":replicas,"selector":{"matchLabels":{"app":"test"}},"template":{"metadata":{"labels":{"app":"test"}},"spec":{"containers":[{"name":"main","image":"fixture"}]}}},"status":status})).unwrap()))
    };
    let snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![
            deployment("idle", 0, json!({"observedGeneration":1})),
            deployment(
                "serving",
                2,
                json!({"observedGeneration":1,"replicas":2,"readyReplicas":2}),
            ),
            deployment(
                "short",
                2,
                json!({"observedGeneration":1,"replicas":2,"readyReplicas":1}),
            ),
        ]),
        revision: 1,
    };
    let mut view = View::default();
    apply_resource_snapshot(&mut view, &mut None, &snapshot, Kind::Deployments);
    let status = |uid: &str| {
        view.rows
            .iter()
            .find(|row| row.uid == uid)
            .map(|row| (row.status.clone(), row.attention(0).is_some()))
            .unwrap()
    };
    assert_eq!(status("idle"), ("Scaled to 0".into(), false));
    assert_eq!(status("serving"), ("Available".into(), false));
    assert_eq!(status("short"), ("Unavailable".into(), true));
    assert_eq!(view.readiness["idle"], "0/0");
}

#[test]
fn connection_badge_requires_api_evidence_and_distinguishes_auth_network_and_access() {
    use kithscope_kube::{Error, ErrorKind};
    let mut view = View {
        connected: true,
        resources_loading: true,
        ..Default::default()
    };
    assert_eq!(view.connection_label(), "CONNECTING");
    let mut snapshot = kithscope_kube::Snapshot {
        stamp: stamp(),
        state: State::Ready,
        objects: projected_objects(vec![object(Some("uid"), json!({"phase":"Running"}))]),
        revision: 1,
    };
    let mut projected = None;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(view.connection_label(), "LIVE");
    snapshot.state = State::Loading;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(
        view.connection_label(),
        "LIVE",
        "A confirmed epoch stays connected while a list scope loads"
    );
    snapshot.state = State::Ready;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    for (kind, label) in [
        (ErrorKind::Authentication, "AUTH"),
        (ErrorKind::Offline, "OFFLINE"),
        (ErrorKind::Timeout, "OFFLINE"),
        (ErrorKind::Tls, "TLS"),
        (ErrorKind::Forbidden, "LIMITED"),
    ] {
        snapshot.state = State::Stale(Error {
            kind,
            message: "Sanitized fixture error".into(),
            retry_after: None,
        });
        apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
        assert_eq!(view.connection_label(), label);
        assert_eq!(view.rows.len(), 1);
        if label != "LIMITED" {
            snapshot.state = State::Loading;
            apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
            assert_eq!(
                view.connection_label(),
                label,
                "Keep known transport failures during list loading"
            );
            view.resource_state = None;
            assert_eq!(
                view.connection_label(),
                label,
                "Keep transport evidence in the immediate pending view"
            );
        }
    }
    snapshot.state = State::Ready;
    apply_resource_snapshot(&mut view, &mut projected, &snapshot, Kind::Pods);
    assert_eq!(view.connection_label(), "LIVE");
    let disconnected = idle_service().view();
    assert_eq!(disconnected.status, "Disconnected");
    assert!(!disconnected.connected);
    assert!(!disconnected.resources_loading);
    assert!(disconnected.rows.is_empty());
}

#[test]
fn accepted_log_open_captures_transport_before_browser_disconnects() {
    let directory = std::env::temp_dir().join(format!(
        "kithscope-captured-log-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&directory).unwrap();
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _remove = Remove(directory.clone());
    let path = directory.join("explicit.json");
    std::fs::write(&path, serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"fixture","cluster":{"server":"https://127.0.0.1:1"}}],"contexts":[{"name":"chosen-context","context":{"cluster":"fixture"}}]})).unwrap()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let connection = runtime
        .block_on(Connection::load(path, "chosen-context", 7))
        .unwrap();
    let mut original = target("uid");
    original.stamp = connection.stamp(11);
    let service = idle_service();
    publish_log_target(&service, original.clone());
    *service.shared.active_connection.lock().unwrap() = Some(connection.clone());
    service.scope(Kind::Deployments, vec!["another-namespace".into()]);
    assert_eq!(
        service.accepted_connection().unwrap().stamp(0),
        connection.stamp(0),
        "list navigation must retain the accepted connection before the worker publishes"
    );
    assert!(
        !service.open_logs(original.clone(), "main".into(), false),
        "retaining a connection must not accept stale resource actions"
    );
    publish_log_target(&service, original.clone());
    assert!(service.open_logs(original.clone(), "main".into(), false));
    // Deliberately no service worker turn between acceptance and navigation.
    service.disconnect();
    assert!(service.accepted_connection().is_none());
    service.shared.active_connection.lock().unwrap().take();
    let (captured, retained) = {
        let request = service.shared.request.lock().unwrap();
        (
            request.selected_log().unwrap().connection.clone(),
            request.log().cloned(),
        )
    };
    let captured =
        captured.expect("accepted log command must own its transport before the next worker poll");
    assert_eq!(captured.id, connection.id);
    assert_eq!(captured.epoch, original.stamp.epoch);
    assert_eq!(retained.unwrap().0, original);
}

#[test]
fn event_facts_are_structured_newest_first_and_bounded() {
    use k8s_openapi::api::core::v1::Event;
    let event = |value: serde_json::Value| -> Event { serde_json::from_value(value).unwrap() };
    let facts = event_facts(
        &[
            event(json!({
                "metadata": {"name": "old", "namespace": "payments", "creationTimestamp": "2026-11-11T00:00:00Z"},
                "involvedObject": {"uid": "u"},
                "type": "Normal", "reason": "Pulled", "message": "Image present",
                "count": 2, "lastTimestamp": "2026-11-11T01:00:00Z"
            })),
            event(json!({
                "metadata": {"name": "series", "namespace": "payments"},
                "involvedObject": {"uid": "u"},
                "type": "Warning", "reason": "BackOff", "message": "x".repeat(5000),
                "count": 3, "lastTimestamp": "2026-11-11T01:30:00Z",
                "series": {"count": 12, "lastObservedTime": "2026-11-11T02:00:00.000000Z"}
            })),
            event(json!({
                "metadata": {"name": "untimed", "namespace": "payments"},
                "involvedObject": {"uid": "u"}
            })),
            event(json!({
                "metadata": {"name": "owned", "namespace": "payments"},
                "involvedObject": {"uid": "pod-uid", "kind": "Pod", "name": "web-7d9c-x2h8n"},
                "type": "Warning", "reason": "Unhealthy", "lastTimestamp": "2026-11-11T00:30:00Z"
            })),
        ],
        "u",
    );
    assert_eq!(facts.len(), 4);
    // An owned object's Event names its object; the inspected UID's do not.
    assert_eq!(facts[2].object, "Pod web-7d9c-x2h8n");
    assert!(
        facts
            .iter()
            .filter(|f| f.reason != "Unhealthy")
            .all(|f| f.object.is_empty())
    );
    // The series' latest observation and count outrank the deprecated fields.
    assert_eq!(facts[0].reason, "BackOff");
    assert!(facts[0].warning);
    assert_eq!(facts[0].count, Some(12));
    assert_eq!(facts[0].last_seen, Some(1_794_362_400));
    assert_eq!(
        facts[0].message.chars().count(),
        4096,
        "messages stay bounded"
    );
    assert_eq!(facts[1].reason, "Pulled");
    assert!(!facts[1].warning);
    assert_eq!(facts[1].count, Some(2));
    // Unreported type and time sort last and say so rather than inventing a value.
    assert_eq!(facts[3].kind, "Unknown");
    assert_eq!(facts[3].last_seen, None);
}

#[test]
fn list_notice_names_the_failure_and_how_old_the_rows_are() {
    use kithscope_kube::{Error, ErrorKind};
    let denied = Error {
        kind: ErrorKind::Forbidden,
        message: "Access denied by Kubernetes RBAC.".into(),
        retry_after: None,
    };
    let mut view = View {
        resource_state: Some(State::Ready),
        ..Default::default()
    };
    assert_eq!(view.list_notice("deployments", 1_000), None);
    view.resource_state = Some(State::Degraded(denied.clone()));
    let empty = view.list_notice("deployments", 1_000).unwrap();
    assert_eq!(empty.title, "Cannot watch deployments");
    assert!(empty.danger);
    assert_eq!(empty.detail, "Access denied by Kubernetes RBAC.");
    assert_eq!(empty.trust, "No rows could be loaded.");
    view.rows = crate::worker::share_rows(crate::demo::pods(1_000).into_iter().take(1).collect());
    view.list_confirmed_at = Some(1_000 - 180);
    let aged = view.list_notice("deployments", 1_000).unwrap();
    assert!(aged.trust.contains("confirmed 3 min ago"), "{}", aged.trust);
    // Retained rows beside a denial are limited access, not a failure.
    assert!(!aged.danger);
    view.list_confirmed_at = None;
    let unconfirmed = view.list_notice("deployments", 1_000).unwrap();
    assert!(unconfirmed.trust.contains("incomplete"));
}

fn workload_origin() -> kithscope_kube::sessions::SessionResource {
    kithscope_kube::sessions::SessionResource {
        stamp: stamp(),
        api_version: "apps/v1".into(),
        kind: "Deployment".into(),
        namespace: "kithscope-test".into(),
        name: "api-gateway".into(),
        uid: "deployment-uid".into(),
    }
}

/// Two Pods of one workload session: pages order lines by time with a tinted
/// Pod lane, a hidden Pod's lines leave the page but stay retained, and the
/// export keeps every line's full Pod name.
#[test]
fn workload_session_pages_lanes_filters_and_exports_pod_names() {
    let identity = LogTarget {
        connection: stamp().connection.to_string(),
        epoch: 7,
        namespace: "kithscope-test".into(),
        pod: "api-gateway".into(),
        uid: "deployment-uid".into(),
        container: "app".into(),
        previous: false,
    };
    let mut session = Session::new_workload(identity.clone(), 23);
    session.display_options.structured = true;
    let pod = |name: &str, uid: &str| LogTarget {
        pod: name.into(),
        uid: uid.into(),
        ..identity.clone()
    };
    let first = pod("api-gateway-6f9c7b-x2h8n", "pod-1");
    let second = pod("api-gateway-6f9c7b-z7m2q", "pod-2");
    assert_eq!(session.add_source(first.clone(), 0), Ok(0));
    assert_eq!(session.add_source(second.clone(), 1), Ok(1));
    assert_eq!(
        session.add_source(first.clone(), 0),
        Ok(0),
        "a known Pod is found"
    );
    let mut wrong = pod("elsewhere", "pod-3");
    wrong.namespace = "other".into();
    assert!(session.add_source(wrong, 2).is_err());
    // Arrival order differs from time order.
    for (source, second_of_minute, text) in [
        (&first, 0, "zero"),
        (&first, 2, "two"),
        (&second, 1, "one"),
        (&second, 3, "three"),
    ] {
        assert!(session.ingest(
            source,
            23,
            format!("2026-11-18T01:42:0{second_of_minute}Z INFO request {text}")
        ));
    }
    let page = log_page(&session, None);
    let order: Vec<_> = ["zero", "one", "two", "three"]
        .iter()
        .map(|word| page.text.find(&format!("request {word}")).unwrap())
        .collect();
    assert!(
        order.windows(2).all(|pair| pair[0] < pair[1]),
        "{}",
        page.text
    );
    assert_eq!(page.lanes.len(), 4);
    for (range, source) in &page.lanes {
        let short = if *source == 0 { "x2h8n" } else { "z7m2q" };
        assert_eq!(&page.text[range.clone()], short);
    }
    assert!(
        page.text
            .lines()
            .all(|line| line.contains("x2h8n  INFO") || line.contains("z7m2q  INFO")),
        "a fixed lane sits between timestamp and level: {}",
        page.text
    );
    // Raw adds no Pod prefix.
    session.display_options.structured = false;
    let raw = log_page(&session, None);
    assert!(raw.lanes.is_empty());
    assert!(!raw.text.contains("[api-gateway"));
    session.display_options.structured = true;
    // Unchecking a Pod hides its lines without dropping them.
    session.set_source_hidden(1, true);
    let page = log_page(&session, None);
    assert!(!page.text.contains("request one") && page.text.contains("request two"));
    assert_eq!(session.buffer.lines.len(), 4);
    session.set_source_hidden(1, false);

    let service = idle_service();
    {
        let mut request = service.shared.request.lock().unwrap();
        request.log_generation = 22;
        request.admit_log(
            None,
            Some(WorkloadRequest {
                origin: workload_origin(),
                container: None,
                previous: false,
            }),
            None,
        );
        assert_eq!(request.log_generation, 23);
    }
    *service.shared.log.lock().unwrap() = vec![(selected_id(&service), session)];
    let receive = service.export_logs(23);
    finish_export(
        &service.shared,
        Some((selected_id(&service), 23, Some("Deployment".into()))),
    );
    let captured = receive.blocking_recv().unwrap().unwrap();
    assert!(
        captured
            .context
            .contains("kithscope-test / Deployment api-gateway")
    );
    let directory = std::env::temp_dir().join(format!(
        "kithscope-workload-export-{}-{}",
        std::process::id(),
        line!()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("export.log");
    crate::log_export::write_snapshot(&path, &captured).unwrap();
    let written = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(
        written.contains("[api-gateway-6f9c7b-x2h8n/app] 2026-11-18T01:42:00Z INFO request zero")
    );
    assert!(
        written.contains("[api-gateway-6f9c7b-z7m2q/app] 2026-11-18T01:42:01Z INFO request one")
    );
}

#[test]
fn workload_opens_need_a_published_deployment_and_keep_their_target() {
    let service = idle_service();
    // No published Deployment list: rejected.
    let mut deployment = target("deployment-uid");
    deployment.kind = Kind::Deployments;
    assert!(!service.open_workload_logs(deployment));
    assert!(
        service
            .shared
            .request
            .lock()
            .unwrap()
            .selected_log()
            .is_none()
    );
    service.shared.request.lock().unwrap().admit_log(
        None,
        Some(WorkloadRequest {
            origin: workload_origin(),
            container: None,
            previous: false,
        }),
        None,
    );
    // Current/Previous and the container keep the workload; an empty
    // container name keeps the resolved choice.
    let before = service.shared.request.lock().unwrap().log_generation;
    service.change_log_source(String::new(), true);
    {
        let request = service.shared.request.lock().unwrap();
        let workload = request.selected_log().unwrap().workload.as_ref().unwrap();
        assert!(workload.previous && workload.container.is_none());
        assert_eq!(workload.origin.uid, "deployment-uid");
        assert_eq!(request.log_generation, before + 1);
    }
    service.change_log_source("proxy".into(), false);
    assert_eq!(
        service
            .shared
            .request
            .lock()
            .unwrap()
            .selected_log()
            .unwrap()
            .workload
            .as_ref()
            .unwrap()
            .container
            .as_deref(),
        Some("proxy")
    );
    assert!(service.load_log_window(LogWindow::Recent(300)).is_ok());
    // A Pod session opens beside the workload's and is shown.
    open_published_logs(&service, "pod-uid");
    assert!(
        service
            .shared
            .request
            .lock()
            .unwrap()
            .selected_log()
            .unwrap()
            .workload
            .is_none()
    );
    service.close_logs();
    assert!(service.load_log_window(LogWindow::Live).is_err());
}

#[test]
fn rows_carry_a_bounded_resource_version() {
    let versioned = |version: &str| {
        let Object::Pod(mut pod) = object(Some("versioned"), json!({})) else {
            unreachable!()
        };
        Arc::make_mut(&mut pod).metadata.resource_version = Some(version.into());
        normalize(&Object::Pod(pod), &stamp(), Kind::Pods)
            .unwrap()
            .0
    };
    assert_eq!(versioned("41").resource_version.as_deref(), Some("41"));
    let longest = "9".repeat(kithscope_core::MAX_RESOURCE_VERSION_BYTES);
    assert_eq!(
        versioned(&longest).resource_version.as_deref(),
        Some(longest.as_str())
    );
    assert_eq!(versioned(&format!("{longest}9")).resource_version, None);
    assert_eq!(versioned("").resource_version, None);
}

/// The open inspector reads again for a newer version of its row, at most
/// every `FOLLOW_SPACING` per UID with one trailing read, never on an
/// unchanged version (a metrics sample) and never over a read in flight.
#[test]
fn the_inspector_follows_new_versions_with_one_immediate_and_one_trailing_read() {
    let start = std::time::Instant::now();
    let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
    let mut follow = DetailFollow::default();
    // Opened long ago at version 1.
    follow.reading("pod", Some("1"), at(0.));
    // A metrics sample: the same version reads nothing, now or later.
    follow.observe("pod", Some("1"));
    assert!(!follow.take_due(false, at(10.)));
    // Two watched updates within 5 s: the first reads at once.
    follow.observe("pod", Some("2"));
    assert!(follow.take_due(false, at(10.)));
    follow.reading("pod", Some("2"), at(10.));
    assert!(!follow.take_due(false, at(10.1)), "one read per version");
    // The second (and a third) wait for one trailing read 5 s after it.
    follow.observe("pod", Some("3"));
    follow.observe("pod", Some("4"));
    for t in [11., 12., 14.9] {
        assert!(!follow.take_due(false, at(t)), "read again {t} s in");
    }
    assert!(follow.take_due(false, at(15.)), "the trailing read");
    follow.reading("pod", Some("4"), at(15.));
    assert!(
        !follow.take_due(false, at(30.)),
        "no read without a new version"
    );
    // A read in flight lands first; the newer version is read after it.
    follow.observe("pod", Some("5"));
    assert!(!follow.take_due(true, at(31.)));
    assert!(follow.take_due(false, at(32.)));
    follow.reading("pod", Some("5"), at(32.));
    // Another resource's versions, a vanished row or an unversioned one read
    // nothing for this one.
    follow.observe("other", Some("6"));
    follow.observe("pod", None);
    assert!(!follow.take_due(false, at(60.)));
    // Another UID's first read starts its own spacing.
    follow.reading("other", Some("6"), at(60.));
    follow.observe("other", Some("7"));
    assert!(!follow.take_due(false, at(61.)));
    assert!(follow.take_due(false, at(65.)));
}

#[test]
fn namespace_retries_back_off_and_honour_throttling() {
    use kithscope_kube::{Error, ErrorKind};
    let error = |kind, retry_after| Error {
        kind,
        message: String::new(),
        retry_after,
    };
    let offline = error(ErrorKind::Offline, None);
    let mut retry = None;
    let mut delays = Vec::new();
    for _ in 0..6 {
        retry = NamespaceRetry::after(retry.as_ref(), &offline);
        delays.push(retry.as_ref().unwrap().delay.as_secs());
    }
    assert_eq!(delays, [5, 10, 20, 40, 60, 60]);
    let throttled = error(ErrorKind::RateLimited, Some(Duration::from_secs(30)));
    assert_eq!(
        NamespaceRetry::after(None, &throttled).unwrap().delay,
        Duration::from_secs(30)
    );
    for kind in [ErrorKind::Forbidden, ErrorKind::NotFound] {
        assert!(NamespaceRetry::after(retry.as_ref(), &error(kind, None)).is_none());
    }
}

#[path = "log_sessions_tests.rs"]
mod log_sessions;

#[path = "log_resume_tests.rs"]
mod log_resume;

#[test]
fn same_workload_uid_on_another_connection_or_epoch_opens_a_distinct_session() {
    let service = idle_service();
    let mut request = service.shared.request.lock().unwrap();
    let mut origin = workload_origin();
    let mut open = |origin| {
        request.admit_log(
            None,
            Some(WorkloadRequest {
                origin,
                container: None,
                previous: false,
            }),
            None,
        );
        request.selected_log.unwrap()
    };
    let first = open(origin.clone());
    origin.stamp.generation += 1;
    assert_eq!(open(origin.clone()), first);
    origin.stamp.epoch += 1;
    let second = open(origin.clone());
    assert_ne!(second, first);
    origin.stamp.connection = "another-context".into();
    let third = open(origin);
    assert_ne!(third, second);
    assert_eq!(request.logs.len(), 3);
    assert_eq!(
        request.logs[0]
            .workload
            .as_ref()
            .unwrap()
            .origin
            .stamp
            .epoch,
        workload_origin().stamp.epoch
    );
}
