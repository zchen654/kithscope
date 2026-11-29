//! Concurrent log sessions: each source keeps its own session (buffer, follow,
//! search, connection and target), the reader shows the selected one, closing
//! ends only that session and the set stays bounded. No cluster, default
//! kubeconfig or network API is involved.
use super::*;

fn ids(service: &Service) -> Vec<u64> {
    service.log_sessions()
}

fn start_worker(service: &mut Service) {
    let shared = service.shared.clone();
    service.thread = Some(std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(run(shared));
        runtime.shutdown_timeout(Duration::from_secs(2));
    }));
}

fn wait_until(predicate: &dyn Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !predicate() {
        assert!(
            std::time::Instant::now() < deadline,
            "log worker state did not become observable before deadline"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The worker's session for `id`, read under its lock.
fn with_session<T>(service: &Service, id: u64, read: impl FnOnce(&Session) -> T) -> Option<T> {
    let sessions = service.shared.log.lock().unwrap();
    sessions
        .iter()
        .find(|(current, _)| *current == id)
        .map(|(_, session)| read(session))
}

#[test]
fn two_sources_open_two_sessions_and_controls_address_the_selected_one() {
    let service = idle_service();
    open_published_logs(&service, "pod-a");
    let a = selected_id(&service);
    let generation = service.log_view().generation;
    set_log_view(
        &service,
        LogView {
            generation,
            text: "A's retained page".into(),
            ..Default::default()
        },
    );
    service.log_action(LogAction::Follow(false));
    open_published_logs(&service, "pod-b");
    let b = selected_id(&service);
    assert_ne!(a, b);
    assert_eq!(ids(&service), [a, b]);
    // B shows its own (not yet published) page, never A's.
    assert!(service.log_view().text.is_empty());
    service.log_action(LogAction::Search("only-b".into()));
    {
        let request = service.shared.request.lock().unwrap();
        let slot = |id| request.logs.iter().find(|log| log.id == id).unwrap();
        assert_eq!(slot(a).log.as_ref().unwrap().0.uid, "pod-a");
        assert_eq!(slot(b).log.as_ref().unwrap().0.uid, "pod-b");
        assert!(matches!(
            slot(a).actions.as_slice(),
            [(generation, LogAction::Follow(false))] if *generation == slot(a).generation
        ));
        assert!(matches!(
            slot(b).actions.as_slice(),
            [(generation, LogAction::Search(query))]
                if *generation == slot(b).generation && query == "only-b"
        ));
        // Generations are unique across sessions: a stale control or export
        // for one session's generation can never apply to the other.
        assert_ne!(slot(a).generation, slot(b).generation);
    }
    // Switching back shows A's retained page without restarting it.
    let before = service.log_session_generations();
    assert!(service.select_log_session(a));
    assert_eq!(service.log_view().text, "A's retained page");
    assert_eq!(service.log_session_generations(), before);
    // A container change applies to the selected session only.
    service.change_log_source("sidecar".into(), true);
    let request = service.shared.request.lock().unwrap();
    let slot = |id| request.logs.iter().find(|log| log.id == id).unwrap();
    assert_eq!(slot(a).log.as_ref().unwrap().1, "sidecar");
    assert_eq!(slot(b).log.as_ref().unwrap().1, "main");
    drop(request);
    assert!(!service.select_log_session(9999));
}

#[test]
fn reopening_an_open_source_shows_its_session_and_a_new_choice_restarts_it() {
    let service = idle_service();
    open_published_logs(&service, "pod-a");
    let a = selected_id(&service);
    open_published_logs(&service, "pod-b");
    let before = service.log_session_generations();
    // The same container and instance: the retained session, unchanged.
    open_published_logs(&service, "pod-a");
    assert_eq!(selected_id(&service), a);
    assert_eq!(service.log_session_generations(), before);
    // The same container's previous instance restarts that session in place.
    let pod = target("pod-a");
    publish_log_target(&service, pod.clone());
    assert!(service.open_logs(pod, "main".into(), true));
    assert_eq!(selected_id(&service), a);
    assert_eq!(ids(&service).len(), 2);
    let after = service.log_session_generations();
    assert_ne!(after[0].1, before[0].1);
    assert_eq!(after[1], before[1]);
    // Another container of the same Pod is a source of its own.
    let pod = target("pod-a");
    publish_log_target(&service, pod.clone());
    assert!(service.open_logs(pod, "sidecar".into(), false));
    assert_ne!(selected_id(&service), a);
    assert_eq!(ids(&service).len(), 3);
}

#[test]
fn opening_past_the_cap_ends_the_least_recently_shown_session() {
    let service = idle_service();
    let mut opened = Vec::new();
    for index in 0..MAX_LOG_SESSIONS {
        open_published_logs(&service, &format!("pod-{index}"));
        opened.push(selected_id(&service));
    }
    // Showing the oldest makes the second the least recently shown.
    assert!(service.select_log_session(opened[0]));
    open_published_logs(&service, "pod-new");
    let newest = selected_id(&service);
    let open = ids(&service);
    assert_eq!(open.len(), MAX_LOG_SESSIONS);
    assert!(!open.contains(&opened[1]), "the least recently shown ended");
    assert!(open.contains(&opened[0]) && open.contains(&newest));
    assert!(!service.select_log_session(opened[1]));
    // The bound holds under repeated opens.
    for index in 0..3 * MAX_LOG_SESSIONS {
        open_published_logs(&service, &format!("pod-more-{index}"));
        assert!(service.log_sessions().len() <= MAX_LOG_SESSIONS);
    }
}

#[test]
fn closing_a_session_ends_only_it_and_the_reader_no_longer_shows_it() {
    let service = idle_service();
    open_published_logs(&service, "pod-a");
    let a = selected_id(&service);
    open_published_logs(&service, "pod-b");
    let b = selected_id(&service);
    // Closing a session that is not shown keeps the shown one.
    service.close_log_session(a);
    assert_eq!(ids(&service), [b]);
    assert_eq!(selected_id(&service), b);
    // Closing the shown one leaves no selection: controls go nowhere.
    let generation = service.log_view().generation;
    service.close_log_session(b);
    assert!(ids(&service).is_empty());
    assert_eq!(service.selected_log_session(), None);
    let view = service.log_view();
    assert!(view.text.is_empty() && view.status.is_empty());
    assert_ne!(view.generation, generation);
    service.log_action(LogAction::Stop);
    assert!(service.load_log_window(LogWindow::Recent(300)).is_err());
    assert!(service.change_log_aggregation(vec!["main".into()]).is_err());
    // An export pending for a closed session's generation is refused.
    let receive = service.export_logs(generation);
    finish_export(&service.shared, Some((b, generation, None)));
    assert!(receive.blocking_recv().unwrap().is_err());
}

#[test]
fn export_answers_only_for_the_selected_session() {
    let service = idle_service();
    open_published_logs(&service, "pod-a");
    let a = selected_id(&service);
    let a_generation = service.log_view().generation;
    open_published_logs(&service, "pod-b");
    // A's generation is not the selected session's: refused.
    let receive = service.export_logs(a_generation);
    finish_export(&service.shared, Some((a, a_generation, None)));
    assert!(receive.blocking_recv().unwrap().is_err());
}

#[test]
fn the_worker_keeps_each_session_buffer_follow_and_search_while_another_is_shown() {
    let mut service = idle_service();
    open_published_logs(&service, "pod-a");
    let a = selected_id(&service);
    open_published_logs(&service, "pod-b");
    let b = selected_id(&service);
    start_worker(&mut service);
    wait_until(&|| {
        with_session(&service, a, |_| ()).is_some() && with_session(&service, b, |_| ()).is_some()
    });
    // Each session keeps its original target; neither connection is retargeted.
    assert_eq!(
        with_session(&service, a, |s| s.target().uid.clone()).unwrap(),
        "pod-a"
    );
    assert_eq!(
        with_session(&service, b, |s| s.target().uid.clone()).unwrap(),
        "pod-b"
    );
    // Lines arrive in A while B is shown (as streams would ingest them).
    {
        let mut sessions = service.shared.log.lock().unwrap();
        let (_, session) = sessions.iter_mut().find(|(id, _)| *id == a).unwrap();
        session.state = StreamState::Streaming;
        let target = session.target().clone();
        let generation = session.generation();
        for line in 1..=5 {
            assert!(session.ingest(&target, generation, format!("pod-a line {line}")));
        }
    }
    service.log_action(LogAction::Follow(false));
    service.log_action(LogAction::Search("only-b".into()));
    wait_until(&|| {
        with_session(&service, b, |s| !s.follow && s.search() == "only-b").unwrap_or(false)
    });
    // A was not touched by B's controls.
    assert!(with_session(&service, a, |s| s.follow && s.search().is_empty()).unwrap());
    // Showing A publishes its retained page; B keeps its state.
    assert!(service.select_log_session(a));
    wait_until(&|| service.log_view().text.contains("pod-a line 5"));
    assert_eq!(service.log_view().lines, 5);
    service.log_action(LogAction::Search("line 3".into()));
    wait_until(&|| with_session(&service, a, |s| s.search() == "line 3").unwrap_or(false));
    assert!(service.select_log_session(b));
    wait_until(&|| {
        service.log_view().generation == service.log_session_generations()[1].1
            && !service.log_view().status.starts_with("Connecting selected")
    });
    assert!(with_session(&service, b, |s| !s.follow && s.search() == "only-b").unwrap());
    assert!(
        with_session(&service, a, |s| s.buffer.lines.len() == 5
            && s.search() == "line 3")
        .unwrap()
    );
    // Closing B ends its worker session; A keeps running.
    service.close_log_session(b);
    wait_until(&|| with_session(&service, b, |_| ()).is_none());
    assert!(
        service
            .shared
            .log_view
            .lock()
            .unwrap()
            .iter()
            .all(|(id, _)| *id != b)
    );
    assert_eq!(
        with_session(&service, a, |s| s.buffer.lines.len()).unwrap(),
        5
    );
    service.shared.request.lock().unwrap().quit = true;
    service.shared.wake.notify_one();
}
