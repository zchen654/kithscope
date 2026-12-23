//! Integration checks for the fixture worker without native UI dependencies.
use crate::worker;
use std::time::{Duration, Instant};

fn wait(
    worker: &worker::Worker,
    predicate: impl Fn(&worker::Snapshot) -> bool,
) -> std::sync::Arc<worker::Snapshot> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(snapshot) = worker.snapshot()
            && snapshot.ready
            && predicate(&snapshot)
        {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "fixture worker did not publish expected result"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn newest_scope_wins_and_hidden_selection_is_not_actionable() {
    let worker = worker::Worker::new(10_000);
    let initial = wait(&worker, |s| s.count == 10_000);
    let selected = initial.page[0].uid.clone();
    worker.change(|r| r.selected = Some(selected.clone()));
    wait(&worker, |s| s.selected.is_some());
    for i in 0..30 {
        worker.change(|r| r.query.text = format!("obsolete-{i}"));
    }
    worker.change(|r| r.query.namespaces = vec!["kube-system".into()]);
    worker.change(|r| r.query.text.clear());
    let scoped = wait(&worker, |s| s.count == 20);
    assert!(scoped.page.iter().all(|p| p.namespace == "kube-system"));
    assert!(scoped.selected.is_none());
    assert_eq!(scoped.generation, 33);
}

#[test]
fn large_table_pages_remain_bounded_and_correct() {
    let worker = worker::Worker::new(10_000);
    wait(&worker, |s| s.count == 10_000);
    worker.page(9_500, 9_530);
    let page = wait(&worker, |s| s.start == 9_460);
    assert_eq!(page.page.len(), 200);
    assert!(page.page.windows(2).all(|p| p[0].name <= p[1].name));
    worker.page(0, 20);
    wait(&worker, |s| s.start == 0);
}

#[test]
fn filtered_page_reorders_when_new_usage_replaces_rows_in_the_same_scope() {
    let mut rows = kithscope_core::fixtures(8, 1, worker::now());
    let worker = worker::Worker::with_rows(rows.clone());
    worker.change(|r| {
        r.query.sort = "cpu".into();
        r.query.descending = true;
        r.query.text = "checkout".into();
    });
    let before = wait(&worker, |s| s.query.sort == "cpu");
    assert_eq!(before.page[0].uid, rows[6].uid);
    rows[0].cpu_milli = 500;
    let first = rows[0].uid.clone();
    worker.replace_rows(
        before.source_epoch,
        std::sync::Arc::new(rows),
        worker::RowFacts::default(),
    );
    let after = wait(&worker, |s| s.source_revision != before.source_revision);
    assert_eq!(after.page[0].uid, first);
    assert_eq!((after.scope_total, after.count), (8, 4));
    worker.change(|r| r.query.descending = false);
    let ascending = wait(&worker, |s| !s.query.descending);
    assert_eq!(ascending.page.last().unwrap().uid, first);
}

#[test]
fn empty_live_fixture_and_worker_shutdown_do_not_panic_or_wait_for_idle_timeout() {
    let worker = worker::Worker::new(0);
    worker.change(|r| {
        r.live = true;
        r.logs = true;
    });
    wait(&worker, |s| s.log_lines >= 400);
    assert!(worker.snapshot().unwrap().page.is_empty());
    let begin = Instant::now();
    drop(worker);
    assert!(begin.elapsed() < Duration::from_millis(500));
}

#[test]
fn idle_worker_does_not_republish_and_shutdown_wakes_long_deadline() {
    let worker = worker::Worker::new(1_000);
    let initial = wait(&worker, |s| s.count == 1_000);
    std::thread::sleep(Duration::from_millis(1_100));
    assert_eq!(worker.snapshot().unwrap().revision, initial.revision);
    let begin = Instant::now();
    drop(worker);
    assert!(begin.elapsed() < Duration::from_millis(500));
}

#[test]
fn selected_uid_is_remapped_after_sort_and_cleared_when_hidden() {
    let worker = worker::Worker::new(10_000);
    let initial = wait(&worker, |s| s.count == 10_000);
    let uid = initial.page[0].uid.clone();
    assert!(worker.select_row(0, &initial));
    let selected = wait(&worker, |s| s.selected_index == Some(0));
    assert!(worker.allows_target(&selected, &uid));
    worker.change(|r| {
        r.query.sort = "cpu".into();
        r.query.descending = true;
    });
    assert!(!worker.allows_target(&selected, &uid));
    let sorted = wait(&worker, |s| s.query.sort == "cpu");
    assert_eq!(sorted.selected.as_ref().unwrap().uid, uid);
    assert_ne!(sorted.selected_index, Some(0));
    worker.change(|r| r.query.text = "no-match".into());
    let filtered = wait(&worker, |s| s.count == 0);
    assert!(filtered.selected.is_none() && filtered.selected_index.is_none());
    assert!(!worker.select_row(0, &initial));
    worker.change(|r| r.query.text.clear());
    assert!(wait(&worker, |s| s.count == 10_000).selected.is_none());
}

#[test]
fn keyboard_end_resolves_selection_outside_published_page() {
    let worker = worker::Worker::new(10_000);
    let initial = wait(&worker, |s| s.count == 10_000);
    assert_eq!(initial.page.len(), 200);
    assert!(worker.select_row(9_999, &initial));
    worker.page(9_970, 10_000);
    let end = wait(&worker, |s| s.selected_index == Some(9_999));
    assert_eq!(
        end.selected.as_ref().unwrap().name,
        "payment-worker-009999-a7f9c"
    );
    assert!(worker.select_row(0, &end));
    let home = wait(&worker, |s| s.selected_index == Some(0));
    assert_eq!(home.selected.as_ref().unwrap().uid, initial.page[0].uid);
}

#[test]
fn clearing_selection_cancels_pending_cross_page_navigation() {
    let worker = worker::Worker::new(10_000);
    let initial = wait(&worker, |s| s.count == 10_000);
    assert!(worker.select_row(9_999, &initial));
    worker.clear_selection();
    let cleared = wait(&worker, |s| s.generation == initial.generation + 2);
    assert!(cleared.selected.is_none() && cleared.selected_index.is_none());
}

#[test]
fn generated_log_payloads_match_the_250_byte_load_profile() {
    let worker = worker::Worker::new(1_000);
    worker.change(|r| r.logs = true);
    let snapshot = wait(&worker, |s| s.log_lines >= 800);
    assert_eq!(snapshot.log_bytes, snapshot.log_lines * 250);
    assert_eq!(snapshot.skipped_fixture_ticks, 0);
}

#[test]
fn everyday_fixture_uses_requested_namespace_distribution() {
    let worker = worker::Worker::with_namespaces(1_000, 50);
    let snapshot = wait(&worker, |s| s.ready && s.count == 1_000);
    worker.change(|r| r.query.namespaces = vec!["payments".into()]);
    let scoped = wait(&worker, |s| s.count == 20);
    assert!(scoped.page.iter().all(|p| p.namespace == "payments"));
    assert_eq!(snapshot.page[0].namespace, "payments");
}

#[test]
fn closing_log_session_releases_payload_and_reopen_starts_fresh() {
    let worker = worker::Worker::new(1_000);
    for _ in 0..5 {
        worker.change(|r| r.logs = true);
        wait(&worker, |s| s.log_lines >= 400);
        worker.change(|r| r.logs = false);
        let closed = wait(&worker, |s| s.log_lines == 0 && s.log_bytes == 0);
        assert_eq!(closed.log_evicted, 0);
        assert!(closed.log_tail.is_empty());
    }
}

#[test]
fn oversized_fixture_is_clipped_once_and_normal_streaming_recovers() {
    let worker = worker::Worker::with_load(1000, 50, worker::FixtureLoad::Oversized);
    worker.change(|r| r.logs = true);
    // Snapshots coalesce, so the first observable tick may already be in recovery.
    let recovered = wait(&worker, |s| s.fixture_ticks >= 3);
    assert_eq!(recovered.oversized_fixture_lines, 1);
    assert_eq!(recovered.log_truncated, 1);
    assert!(recovered.log_tail.len() <= kithscope_core::MAX_VISIBLE_LOG_TAIL_BYTES);
    assert!(recovered.log_tail.contains("fixture output"));
    assert!(!recovered.log_tail.contains("[ingestion truncated]"));

    let (send, receive) = std::sync::mpsc::sync_channel(1);
    worker.export_logs(move |result| send.send(result).unwrap());
    let retained = receive
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .unwrap();
    assert_eq!(retained.truncated, 1);
    let mut lines = retained
        .lines
        .iter()
        .skip_while(|line| !line.starts_with('界'));
    let clipped = lines.next().expect("oversized fixture line was retained");
    let limit = kithscope_core::MAX_RETAINED_LOG_LINE_BYTES;
    assert_eq!(clipped.len(), limit - limit % '界'.len_utf8());
    assert!(
        lines
            .next()
            .is_some_and(|line| line.contains("fixture output"))
    );
}

#[test]
fn explicit_fixture_rows_keep_their_identity_and_support_status_filtering() {
    let rows = kithscope_core::fixtures(2, 1, worker::now());
    let expected = rows[0].uid.clone();
    let worker = worker::Worker::with_rows(rows);
    let all = wait(&worker, |s| s.ready);
    assert_eq!(all.count, 2);
    worker.change(|r| r.query.status = "CrashLoopBackOff".into());
    let filtered = wait(&worker, |s| s.query.status == "CrashLoopBackOff");
    assert_eq!(filtered.count, 1);
    assert_eq!(filtered.page[0].uid, expected);
}

#[test]
fn connection_epoch_invalidates_old_actions_and_same_name_replacement() {
    let worker = worker::Worker::with_rows(kithscope_core::fixtures(1, 1, 1000));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let original = loop {
        if let Some(s) = worker.snapshot().filter(|s| s.ready) {
            break s;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert!(worker.select_row(0, &original));
    let mut rows = original.page.clone();
    rows[0].uid = "replacement-uid".into();
    worker.replace_rows(1, std::sync::Arc::new(rows), Default::default());
    assert!(!worker.select_row(0, &original));
    assert!(!worker.allows_target(&original, &original.page[0].uid));
    let next = loop {
        if let Some(s) = worker.snapshot().filter(|s| s.ready && s.source_epoch == 1) {
            break s;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert_eq!(next.page[0].uid, "replacement-uid");
    assert!(next.selected.is_none());
}

#[test]
fn stopping_logs_retains_buffer_until_explicit_close() {
    let worker = worker::Worker::new(1);
    worker.change(|r| r.logs = true);
    let active = wait(&worker, |s| s.log_lines > 0);
    worker.change(|r| r.log_stopped = true);
    let stopped = wait(&worker, |s| s.generation > active.generation);
    assert!(stopped.log_lines > 0);
    assert!(!stopped.log_tail.is_empty());
    std::thread::sleep(Duration::from_millis(150));
    let still = worker.snapshot().unwrap();
    assert_eq!(still.log_lines, stopped.log_lines);
    worker.change(|r| r.logs = false);
    assert_eq!(
        wait(&worker, |s| s.generation > stopped.generation).log_bytes,
        0
    );
}

#[test]
fn visible_uid_selection_survives_a_newer_projection_without_retargeting_by_index() {
    let worker = worker::Worker::with_rows(kithscope_core::fixtures(2, 1, worker::now()));
    let initial = wait(&worker, |s| s.count == 2);
    worker.replace_rows(
        1,
        std::sync::Arc::new(initial.page.clone()),
        Default::default(),
    );
    let shown = wait(&worker, |s| s.source_epoch == 1);
    let target = shown.page[0].uid.clone();
    let mut updated = shown.page.clone();
    updated[0].name = "zz-moved-after-update".into();
    worker.replace_rows(1, std::sync::Arc::new(updated), Default::default());
    // Deliberately click the displayed UID before consuming the newer snapshot.
    assert!(worker.select_row(0, &shown));
    let selected = wait(&worker, |s| {
        s.source_revision > shown.source_revision && s.selected.is_some()
    });
    assert_eq!(selected.selected.as_ref().unwrap().uid, target);
    assert_eq!(selected.selected_index, Some(1));
    assert!(!worker.allows_target(&shown, &target));
    assert!(worker.allows_target(&selected, &target));
}

#[test]
fn newer_projection_rejects_replaced_uids_and_stale_off_page_indices() {
    let worker = worker::Worker::with_rows(kithscope_core::fixtures(300, 1, worker::now()));
    let initial = wait(&worker, |s| s.count == 300);
    let rows = kithscope_core::fixtures(300, 1, worker::now());
    worker.replace_rows(1, std::sync::Arc::new(rows.clone()), Default::default());
    let shown = wait(&worker, |s| s.source_epoch == 1 && s.page.len() == 200);
    let old = shown.page[0].uid.clone();
    let mut replaced = rows;
    replaced.iter_mut().find(|p| p.uid == old).unwrap().uid = "same-name-new-uid".into();
    worker.replace_rows(1, std::sync::Arc::new(replaced), Default::default());
    assert!(!worker.select_row(0, &shown));
    assert!(!worker.select_row(250, &shown));
    assert!(!worker.select_row(0, &initial));
    let current = wait(&worker, |s| s.source_revision > shown.source_revision);
    assert!(current.selected.is_none());
    worker.change(|r| r.query.text = "hidden".into());
    assert!(!worker.select_row(1, &current));
}

#[test]
fn visible_uid_selection_rejects_a_row_hidden_by_the_new_projection() {
    let worker = worker::Worker::with_rows(kithscope_core::fixtures(1, 1, worker::now()));
    let initial = wait(&worker, |s| s.count == 1);
    worker.replace_rows(
        1,
        std::sync::Arc::new(initial.page.clone()),
        Default::default(),
    );
    worker.change(|r| r.query.text = initial.page[0].name.clone());
    let shown = wait(&worker, |s| s.source_epoch == 1 && s.count == 1);
    let mut hidden = shown.page.clone();
    hidden[0].name = "no-longer-matches".into();
    worker.replace_rows(1, std::sync::Arc::new(hidden), Default::default());
    assert!(!worker.select_row(0, &shown));
    let current = wait(&worker, |s| s.source_revision > shown.source_revision);
    assert_eq!(current.count, 0);
    assert!(current.selected.is_none());
    assert!(!worker.allows_target(&shown, &shown.page[0].uid));
}

#[test]
fn retained_fixture_export_uses_one_complete_stream_and_survives_browser_changes() {
    let worker = worker::Worker::new(30);
    worker.change(|r| r.logs = true);
    wait(&worker, |s| s.log_lines >= 400);
    worker.change(|r| {
        r.log_stopped = true;
        r.log_search = "no-matching-line".into();
    });
    let stopped = wait(&worker, |s| s.log_stopped);
    worker.change(|r| r.query.text = "another browser scope".into());
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    worker.export_logs(move |result| send.send(result).unwrap());
    let captured = receive
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .unwrap();
    assert_eq!(captured.lines.len() * 4, stopped.log_lines);
    assert!(captured.lines.iter().all(|line| line.contains("stream=0")));
    assert!(captured.context.contains("Generated sample stream 0"));
    worker.change(|r| r.logs = false);
    wait(&worker, |s| s.log_lines == 0);
    assert!(!captured.lines.is_empty());
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    worker.export_logs(move |result| send.send(result).unwrap());
    assert!(
        receive
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_err()
    );
}

#[test]
fn new_fixture_log_epoch_discards_previous_retained_payload() {
    let worker = worker::Worker::new(30);
    worker.change(|r| r.logs = true);
    let original = wait(&worker, |s| s.log_lines >= 400);
    assert_eq!(original.log_epoch, worker.log_epoch());
    worker.change(|r| {
        r.log_stopped = true;
        r.log_epoch += 1;
    });
    let expected_epoch = worker.log_epoch();
    assert_ne!(expected_epoch, original.log_epoch);
    let fresh = wait(&worker, |s| s.log_lines == 0 && s.log_stopped);
    assert_eq!(fresh.log_epoch, expected_epoch);
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    worker.export_logs(move |result| send.send(result).unwrap());
    assert!(
        receive
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap()
            .lines
            .is_empty()
    );
}

#[test]
fn list_bookmark_restores_the_filtered_uid_but_never_a_different_source_epoch() {
    let worker = worker::Worker::new(1_000);
    let initial = wait(&worker, |s| s.count == 1_000);
    let original = initial.page[0].clone();
    worker.change(|r| r.query.text = original.name.clone());
    let filtered = wait(&worker, |s| s.count == 1);
    assert!(worker.select_row(0, &filtered));
    wait(&worker, |s| {
        s.selected.as_ref().is_some_and(|p| p.uid == original.uid)
    });
    let bookmark = worker.browser_state();
    worker.change(|r| r.query.text = "no-such-resource".into());
    wait(&worker, |s| s.count == 0 && s.selected.is_none());
    worker.change(|r| r.query = bookmark.query.clone());
    worker.restore_selection(&bookmark);
    wait(&worker, |s| {
        s.count == 1 && s.selected.as_ref().is_some_and(|p| p.uid == original.uid)
    });
    // Even an identical object UID is not authority to restore across clients.
    worker.replace_rows(
        44,
        std::sync::Arc::new(initial.page.clone()),
        Default::default(),
    );
    let replaced = wait(&worker, |s| s.source_epoch == 44 && s.selected.is_none());
    worker.restore_selection(&bookmark);
    let after = wait(&worker, |s| {
        s.source_epoch == 44 && s.generation > replaced.generation
    });
    assert!(after.selected.is_none());
}

#[test]
fn named_issues_are_bounded_active_first_and_select_by_identity() {
    let worker = worker::Worker::new(10_000);
    worker.change(|r| r.query.attention_only = true);
    let shown = wait(&worker, |s| s.count > 0);
    assert!(shown.issues.len() <= 5 && !shown.issues.is_empty());
    let first_recovered = shown
        .issues
        .iter()
        .position(|(_, a)| *a == kithscope_core::Attention::Recovered)
        .unwrap_or(shown.issues.len());
    assert!(
        shown.issues[first_recovered..]
            .iter()
            .all(|(_, a)| *a == kithscope_core::Attention::Recovered),
        "active issues come before recovered ones"
    );
    let uid = shown.issues[0].0.uid.clone();
    worker.select_uid(uid.clone());
    let selected = wait(&worker, |s| s.selected.is_some());
    assert_eq!(selected.selected.as_ref().unwrap().uid, uid);
    // A UID outside the current query never becomes the selection.
    worker.select_uid("not-a-fixture-uid".into());
    let missing = wait(&worker, |s| s.generation > selected.generation);
    assert!(missing.selected.is_none());
}

#[test]
fn deployment_counts_and_partial_usage_use_published_row_facts() {
    let worker = worker::Worker::new(0);
    let mut rows = kithscope_core::fixtures(4, 1, worker::now());
    let mut replicas = std::collections::BTreeMap::new();
    for (i, (updated, available, memory)) in [
        (Some(12), Some(0), None),
        (Some(2), Some(20), Some(0)),
        (None, None, Some(1024)),
        (Some(0), Some(2), Some(900)),
    ]
    .into_iter()
    .enumerate()
    {
        rows[i].memory_reported = memory.is_some();
        rows[i].memory_mib = memory.unwrap_or_default();
        replicas.insert(
            rows[i].uid.clone(),
            crate::live::ReplicaCounts { updated, available },
        );
    }
    worker.replace_shared_rows(
        8,
        worker::share_rows(rows.clone()),
        worker::RowFacts {
            live: true,
            replicas: std::sync::Arc::new(replicas),
            ..Default::default()
        },
    );
    for (column, descending, expected) in [
        ("updated", false, [3, 1, 0, 2]),
        ("available", true, [1, 3, 0, 2]),
        ("memory", true, [2, 3, 1, 0]),
        ("memory", false, [1, 3, 2, 0]),
    ] {
        worker.change(|r| {
            r.query.sort = column.into();
            r.query.descending = descending;
        });
        let view = wait(&worker, |s| {
            s.source_epoch == 8 && s.query.sort == column && s.query.descending == descending
        });
        let actual: Vec<_> = view.page.iter().map(|r| r.uid.as_str()).collect();
        assert_eq!(actual, expected.map(|i| rows[i].uid.as_str()), "{column}");
    }
}
