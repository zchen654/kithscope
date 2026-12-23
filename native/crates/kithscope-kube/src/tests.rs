use super::*;
use kube::client::Body;
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn pod(name: &str, uid: &str) -> Pod {
    serde_json::from_value(json!({"apiVersion":"v1","kind":"Pod","metadata":{"namespace":"test","name":name,"uid":uid,"resourceVersion":"opaque-rv"},"spec":{"containers":[{"name":"main","image":"fixture"}]}})).unwrap()
}
fn list(items: Vec<Pod>, token: Option<&str>) -> Value {
    json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"opaque-rv","continue":token},"items":items})
}
fn failure(code: u16) -> Value {
    json!({"kind":"Status","apiVersion":"v1","status":"Failure","message":"sensitive-server-output-must-not-escape","reason":"Fixture","code":code})
}
pub(crate) fn fake(
    handler: impl Fn(http::Request<Body>) -> (u16, Vec<u8>) + Send + Sync + 'static,
) -> Connection {
    let handler = Arc::new(handler);
    let service = tower::service_fn(move |request| {
        let (status, data) = handler(request);
        async move {
            Ok::<_, std::convert::Infallible>(
                http::Response::builder()
                    .status(status)
                    .body(Body::from(data))
                    .unwrap(),
            )
        }
    });
    let json_layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, false)
    });
    let log_layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, true)
    });
    let client = kube::client::ClientBuilder::new(service.clone(), "default")
        .with_layer(&json_layer)
        .build();
    let log_client = kube::client::ClientBuilder::new(service, "default")
        .with_layer(&log_layer)
        .build();
    test_connection(client, log_client)
}
pub(crate) fn fake_async<F, Fut>(handler: F) -> Connection
where
    F: Fn(http::Request<Body>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = (u16, Vec<u8>)> + Send + 'static,
{
    let handler = Arc::new(handler);
    let service = tower::service_fn(move |request| {
        let response = handler(request);
        async move {
            let (status, data) = response.await;
            Ok::<_, std::convert::Infallible>(
                http::Response::builder()
                    .status(status)
                    .body(Body::from(data))
                    .unwrap(),
            )
        }
    });
    let layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, false)
    });
    let client = kube::client::ClientBuilder::new(service, "default")
        .with_layer(&layer)
        .build();
    test_connection(client.clone(), client)
}

async fn snapshot_where(
    subscription: &mut Subscription,
    mut accepts: impl FnMut(&Snapshot) -> bool,
) -> Snapshot {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            subscription.receiver.changed().await.unwrap();
            let snapshot = subscription.receiver.borrow_and_update().clone();
            if accepts(&snapshot) {
                return snapshot;
            }
        }
    })
    .await
    .expect("expected bounded subscription publication")
}

fn test_connection(client: Client, log_client: Client) -> Connection {
    Connection {
        client,
        log_client,
        id: "explicit-fixture".into(),
        context: "fixture".into(),
        endpoint: "fake.invalid".into(),
        shell: None,
        epoch: 7,
        requests: Arc::new(Semaphore::new(4)),
        subscriptions: Arc::new(Semaphore::new(4)),
        log_streams: Arc::new(Semaphore::new(8)),
        budget: Default::default(),
    }
}
fn json_response(value: Value) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(&value).unwrap())
}
fn target(conn: &Connection, uid: &str) -> Target {
    Target {
        stamp: conn.stamp(41),
        kind: Kind::Pods,
        namespace: "test".into(),
        name: "failing".into(),
        uid: uid.into(),
    }
}

#[test]
fn same_name_replacement_does_not_accept_late_delete() {
    let mut cache = Cache::<Object>::new();
    cache.upsert(pod("same", "old")).unwrap();
    let first = cache.snapshot();
    let Object::Pod(published) = &first[0] else {
        panic!("expected Pod")
    };
    assert!(Arc::ptr_eq(
        published,
        match &cache.objects.values().next().unwrap().value {
            Object::Pod(p) => p,
            _ => unreachable!(),
        }
    ));
    cache.upsert(pod("same", "new")).unwrap();
    assert_eq!(published.metadata.uid.as_deref(), Some("old"));
    cache.delete(&pod("same", "old"));
    assert_eq!(cache.objects.len(), 1);
    assert_eq!(cache.objects.values().next().unwrap().uid, "new");
    cache.delete(&pod("same", "new"));
    assert!(cache.objects.is_empty());
    assert_eq!(cache.bytes, 0);
}
#[test]
fn collection_capacity_is_explicit_and_does_not_insert_partial_object() {
    let mut cache = Cache::<Object>::new();
    cache.upsert(pod("first", "first")).unwrap();
    cache.bytes = MAX_CACHE_BYTES;
    assert_eq!(
        cache.upsert(pod("second", "second")).unwrap_err().kind,
        ErrorKind::Capacity
    );
    assert_eq!(cache.objects.len(), 1);
}
#[test]
fn pagination_cannot_repeat_or_continue_forever() {
    let mut pagination = Pagination::default();
    pagination.next(Some("a".into())).unwrap();
    assert_eq!(
        pagination.next(Some("a".into())).unwrap_err().kind,
        ErrorKind::Capacity
    );
    let mut pagination = Pagination::default();
    for page in 0..MAX_PAGES - 1 {
        pagination.next(Some(page.to_string())).unwrap();
    }
    assert_eq!(
        pagination.next(Some("last".into())).unwrap_err().kind,
        ErrorKind::Capacity
    );
}
#[test]
fn split_utf8_and_oversized_log_lines_are_bounded() {
    let mut parser = LogParser::default();
    assert!(parser.push(&[0xe4, 0xbd]).is_empty());
    assert_eq!(
        parser.push(&[0xa0, b'\n']),
        vec![LogMessage::Line {
            text: "你".into(),
            truncated: false
        }]
    );
    assert!(parser.push(&vec![b'x'; MAX_LOG_LINE * 3]).is_empty());
    assert_eq!(parser.line.len(), MAX_LOG_LINE);
    assert!(matches!(
        parser.push(b"\n").as_slice(),
        [LogMessage::Line {
            truncated: true,
            ..
        }]
    ));
    assert_eq!(
        parser.push(&[0xff, b'\n']),
        vec![LogMessage::Line {
            text: "�".into(),
            truncated: false
        }]
    );
    assert!(parser.finish().is_none());
}
#[tokio::test]
async fn denied_namespaces_preserves_manual_scoped_access() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let conn = fake(move |request| {
        assert_eq!(request.method(), http::Method::GET);
        seen.lock().unwrap().push(request.uri().path().to_owned());
        if request.uri().path() == "/api/v1/namespaces" {
            (403, serde_json::to_vec(&failure(403)).unwrap())
        } else {
            json_response(serde_json::to_value(pod("failing", "uid")).unwrap())
        }
    });
    let result = conn.namespaces(41).await;
    assert_eq!(result.stamp, conn.stamp(41));
    assert_eq!(result.error.unwrap().kind, ErrorKind::Forbidden);
    assert!(result.names.is_empty());
    assert!(conn.detail(&target(&conn, "uid")).await.is_ok());
    assert_eq!(
        calls.lock().unwrap()[1],
        "/api/v1/namespaces/test/pods/failing"
    );
}
#[tokio::test]
async fn detail_rejects_replacement_and_obsolete_connection_before_request() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let conn = fake(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        json_response(serde_json::to_value(pod("failing", "new")).unwrap())
    });
    assert_eq!(
        conn.detail(&target(&conn, "old")).await.unwrap_err().kind,
        ErrorKind::Replaced
    );
    let mut old = target(&conn, "new");
    old.stamp.epoch -= 1;
    assert_eq!(
        conn.detail(&old).await.unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn server_errors_are_actionable_without_exposing_server_text() {
    for (code, kind) in [
        (401, ErrorKind::Authentication),
        (403, ErrorKind::Forbidden),
        (429, ErrorKind::RateLimited),
        (400, ErrorKind::NotFound),
    ] {
        let conn = fake(move |_| (code, serde_json::to_vec(&failure(code)).unwrap()));
        let error = conn.detail(&target(&conn, "uid")).await.unwrap_err();
        assert_eq!(error.kind, kind);
        assert!(!error.message.contains("sensitive-server-output"));
    }
}
#[tokio::test]
async fn detail_yaml_is_real_server_object_and_carries_request_generation() {
    let conn = fake(|_| json_response(serde_json::to_value(pod("failing", "uid")).unwrap()));
    let detail = conn.detail(&target(&conn, "uid")).await.unwrap();
    assert_eq!(detail.stamp.generation, 41);
    assert!(detail.yaml.contains("uid: uid"));
    assert!(detail.yaml.contains("image: fixture"));
}
#[tokio::test]
async fn events_filter_uid_and_preserve_stamp() {
    let conn = fake(|request| {
        assert!(
            request
                .uri()
                .query()
                .unwrap()
                .contains("involvedObject.uid")
        );
        assert!(request.uri().query().unwrap().contains("uid"));
        json_response(json!({"apiVersion":"v1","kind":"EventList","metadata":{},"items":[]}))
    });
    let events = conn.events(&target(&conn, "uid")).await.unwrap();
    assert_eq!(events.stamp, conn.stamp(41));
    assert!(events.events.is_empty());
}
#[tokio::test]
async fn paginated_initial_list_publishes_only_after_all_pages() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let conn = fake(move |request| {
        let query = request.uri().query().unwrap_or("");
        seen.lock().unwrap().push(query.to_string());
        if query.contains("watch=true") {
            (403, serde_json::to_vec(&failure(403)).unwrap())
        } else if query.contains("continue=next") {
            json_response(list(vec![pod("second", "two")], None))
        } else {
            json_response(list(vec![pod("first", "one")], Some("next")))
        }
    });
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 3);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            subscription.receiver.changed().await.unwrap();
            if subscription.receiver.borrow().objects.len() == 2 {
                break;
            }
        }
    })
    .await
    .unwrap();
    let snapshot = subscription.receiver.borrow().clone();
    assert_eq!(snapshot.stamp, conn.stamp(3));
    assert_eq!(snapshot.objects.len(), 2);
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|q| q.contains("continue=next"))
    );
}
#[tokio::test]
async fn failed_later_page_never_publishes_incomplete_collection() {
    let conn = fake(|request| {
        if request
            .uri()
            .query()
            .unwrap_or("")
            .contains("continue=next")
        {
            (401, serde_json::to_vec(&failure(401)).unwrap())
        } else {
            json_response(list(vec![pod("first", "one")], Some("next")))
        }
    });
    let mut subscription = conn.subscribe(Kind::Pods, vec![], 3);
    let snapshot = snapshot_where(&mut subscription, |snapshot| {
        matches!(snapshot.state, State::Stale(_))
    })
    .await;
    assert!(snapshot.objects.is_empty());
    assert!(matches!(
        snapshot.state,
        State::Stale(Error {
            kind: ErrorKind::Authentication,
            ..
        })
    ));
}
#[tokio::test]
async fn listing_progress_precedes_delayed_second_page_without_partial_rows() {
    let release = Arc::new(tokio::sync::Notify::new());
    let gate = release.clone();
    let conn = fake_async(move |request| {
        let gate = gate.clone();
        async move {
            let query = request.uri().query().unwrap_or("");
            if query.contains("watch=true") {
                return std::future::pending().await;
            }
            if query.contains("continue=next") {
                gate.notified().await;
                json_response(list(vec![pod("second", "second-uid")], None))
            } else {
                // Distinct staged objects, rather than rows received on the wire.
                json_response(list(
                    vec![pod("same", "replaced-uid"), pod("same", "current-uid")],
                    Some("next"),
                ))
            }
        }
    });
    let mut subscription = conn.subscribe(Kind::Pods, vec![], 17);
    let initial = subscription.receiver.borrow().clone();
    assert_eq!(initial.state, State::Loading);
    let progress = snapshot_where(&mut subscription, |snapshot| {
        matches!(snapshot.state, State::Listing { .. })
    })
    .await;
    assert_eq!(progress.stamp, conn.stamp(17));
    assert_eq!(progress.revision, 1);
    assert_eq!(
        progress.state,
        State::Listing {
            received: 1,
            pages: 1,
            completed_scopes: 0,
            total_scopes: 1,
        }
    );
    assert!(progress.objects.is_empty());
    assert!(Arc::ptr_eq(&initial.objects, &progress.objects));
    release.notify_one();
    let complete =
        snapshot_where(&mut subscription, |snapshot| snapshot.state == State::Ready).await;
    assert_eq!(complete.revision, progress.revision + 1);
    assert_eq!(complete.objects.len(), 2);
    assert!(!Arc::ptr_eq(&progress.objects, &complete.objects));
    assert!(
        complete
            .objects
            .iter()
            .any(|object| { object.metadata().uid.as_deref() == Some("current-uid") })
    );
    assert!(
        !complete
            .objects
            .iter()
            .any(|object| { object.metadata().uid.as_deref() == Some("replaced-uid") })
    );
}

#[tokio::test]
async fn listing_progress_counts_accepted_pages_and_completed_distinct_namespaces() {
    let release_scope = Arc::new(tokio::sync::Notify::new());
    let release_page = Arc::new(tokio::sync::Notify::new());
    let scope_gate = release_scope.clone();
    let page_gate = release_page.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let requests = calls.clone();
    let conn = fake_async(move |request| {
        let scope_gate = scope_gate.clone();
        let page_gate = page_gate.clone();
        let requests = requests.clone();
        async move {
            let path = request.uri().path();
            let query = request.uri().query().unwrap_or("");
            if query.contains("watch=true") {
                return std::future::pending().await;
            }
            requests.lock().unwrap().push(request.uri().to_string());
            let (namespace, name, uid, token) = if path.contains("/namespaces/a/") {
                ("a", "same", "a-uid", None)
            } else if query.contains("continue=next") {
                page_gate.notified().await;
                ("z", "second", "z-second", None)
            } else {
                assert!(path.contains("/namespaces/z/"));
                scope_gate.notified().await;
                ("z", "same", "z-uid", Some("next"))
            };
            let mut object = pod(name, uid);
            object.metadata.namespace = Some(namespace.into());
            json_response(list(vec![object.clone(), object], token))
        }
    });
    // Sorting/deduplication defines the actual number of inspected scopes.
    let mut subscription = conn.subscribe(Kind::Pods, vec!["z".into(), "a".into(), "a".into()], 23);
    let first = snapshot_where(&mut subscription, |snapshot| {
        matches!(snapshot.state, State::Listing { pages: 1, .. })
    })
    .await;
    assert_eq!(
        first.state,
        State::Listing {
            received: 1,
            pages: 1,
            completed_scopes: 1,
            total_scopes: 2,
        }
    );
    assert!(first.objects.is_empty());
    release_scope.notify_one();
    let second = snapshot_where(&mut subscription, |snapshot| {
        matches!(snapshot.state, State::Listing { pages: 2, .. })
    })
    .await;
    assert_eq!(
        second.state,
        State::Listing {
            received: 2,
            pages: 2,
            completed_scopes: 1,
            total_scopes: 2,
        }
    );
    assert_eq!(second.stamp, conn.stamp(23));
    assert!(Arc::ptr_eq(&first.objects, &second.objects));
    release_page.notify_one();
    let complete =
        snapshot_where(&mut subscription, |snapshot| snapshot.state == State::Ready).await;
    assert_eq!(complete.objects.len(), 3);
    assert_eq!(complete.revision, second.revision + 1);
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls[0].contains("/namespaces/a/"));
    assert!(calls[1].contains("/namespaces/z/"));
    assert!(calls[2].contains("continue=next"));
}

#[tokio::test(start_paused = true)]
async fn relist_progress_keeps_last_complete_arc_when_later_page_fails_validation() {
    for failure_mode in [
        "authentication",
        "resource-version",
        "continuation-token",
        "missing-uid",
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let release = Arc::new(tokio::sync::Notify::new());
        let gate = release.clone();
        let conn = fake_async(move |request| {
            let gate = gate.clone();
            let count = count.clone();
            async move {
                let query = request.uri().query().unwrap_or("");
                if query.contains("watch=true") {
                    return json_response(json!({"type":"ERROR","object":failure(410)}));
                }
                if query.contains("continue=next") {
                    gate.notified().await;
                    return match failure_mode {
                        "authentication" => (401, serde_json::to_vec(&failure(401)).unwrap()),
                        "resource-version" => {
                            let mut page = list(vec![pod("partial", "rejected-uid")], None);
                            page["metadata"]["resourceVersion"] = json!("different-opaque-rv");
                            json_response(page)
                        }
                        "continuation-token" => {
                            json_response(list(vec![pod("partial", "rejected-uid")], Some("next")))
                        }
                        "missing-uid" => {
                            let mut object = pod("partial", "rejected-uid");
                            object.metadata.uid = None;
                            json_response(list(vec![object], None))
                        }
                        _ => unreachable!(),
                    };
                }
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    json_response(list(
                        vec![pod("same", "old-uid"), pod("gone", "gone-uid")],
                        None,
                    ))
                } else {
                    json_response(list(vec![pod("same", "staged-new-uid")], Some("next")))
                }
            }
        });
        let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 42);
        let stale = snapshot_where(&mut subscription, |snapshot| {
            matches!(snapshot.state, State::Stale(_))
        })
        .await;
        assert_eq!(stale.objects.len(), 2);
        tokio::time::advance(Duration::from_millis(1250)).await;
        let progress = snapshot_where(&mut subscription, |snapshot| {
            matches!(snapshot.state, State::Listing { .. })
        })
        .await;
        assert_eq!(
            progress.state,
            State::Listing {
                received: 1,
                pages: 1,
                completed_scopes: 0,
                total_scopes: 1,
            }
        );
        assert!(Arc::ptr_eq(&stale.objects, &progress.objects));
        release.notify_one();
        let failed = snapshot_where(&mut subscription, |snapshot| {
            matches!(snapshot.state, State::Stale(_) | State::Capacity(_))
        })
        .await;
        assert!(
            Arc::ptr_eq(&stale.objects, &failed.objects),
            "{failure_mode}"
        );
        assert_eq!(failed.stamp, conn.stamp(42));
        // The rejected page must not generate an accepted-page progress update.
        assert_eq!(failed.revision, progress.revision + 1, "{failure_mode}");
        let error = match &failed.state {
            State::Stale(error) | State::Capacity(error) => error,
            other => panic!("unexpected state: {other:?}"),
        };
        assert_eq!(
            error.kind,
            match failure_mode {
                "authentication" => ErrorKind::Authentication,
                "continuation-token" => ErrorKind::Capacity,
                _ => ErrorKind::Offline,
            }
        );
        assert!(
            failed
                .objects
                .iter()
                .any(|object| object.metadata().uid.as_deref() == Some("old-uid"))
        );
        assert!(
            !failed
                .objects
                .iter()
                .any(|object| object.metadata().uid.as_deref() == Some("staged-new-uid"))
        );
    }
}

#[tokio::test]
async fn dropping_during_listing_progress_cancels_pending_page_and_returns_permits() {
    struct Cancelled(Arc<AtomicUsize>);
    impl Drop for Cancelled {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let cancelled = Arc::new(AtomicUsize::new(0));
    let dropped = cancelled.clone();
    let started = Arc::new(tokio::sync::Notify::new());
    let pending = started.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let conn = fake_async(move |request| {
        let dropped = dropped.clone();
        let pending = pending.clone();
        let count = count.clone();
        async move {
            count.fetch_add(1, Ordering::SeqCst);
            if request
                .uri()
                .query()
                .unwrap_or("")
                .contains("continue=next")
            {
                let _guard = Cancelled(dropped);
                pending.notify_one();
                std::future::pending().await
            } else {
                json_response(list(vec![pod("staged", "staged-uid")], Some("next")))
            }
        }
    });
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 7);
    let progress = snapshot_where(&mut subscription, |snapshot| {
        matches!(snapshot.state, State::Listing { .. })
    })
    .await;
    assert!(progress.objects.is_empty());
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    assert_eq!(conn.requests.available_permits(), 3);
    let abort = subscription.task.abort_handle();
    let mut retained = subscription.receiver.clone();
    drop(subscription);
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(abort.is_finished());
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(conn.requests.available_permits(), 4);
    assert_eq!(conn.subscriptions.available_permits(), 4);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(retained.changed().await.is_err());
}

#[tokio::test]
async fn expired_watch_relists_atomically_removing_absent_resources() {
    let lists = Arc::new(AtomicUsize::new(0));
    let counter = lists.clone();
    let conn = fake(move |request| {
        if request.uri().query().unwrap_or("").contains("watch=true") {
            json_response(json!({"type":"ERROR","object":failure(410)}))
        } else if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            json_response(list(vec![pod("same", "old"), pod("gone", "gone")], None))
        } else {
            json_response(list(vec![pod("same", "new")], None))
        }
    });
    let mut subscription = conn.subscribe(Kind::Pods, vec![], 3);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            subscription.receiver.changed().await.unwrap();
            let snapshot = subscription.receiver.borrow();
            if snapshot.objects.len() == 1
                && snapshot.objects[0].metadata().uid.as_deref() == Some("new")
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(lists.load(Ordering::SeqCst) >= 2);
}
#[tokio::test]
async fn previous_logs_retain_original_uid_and_do_not_follow() {
    let conn = fake(|request| {
        if request.uri().path().ends_with("/log") {
            let q = request.uri().query().unwrap();
            assert!(q.contains("previous=true"));
            assert!(q.contains("container=main"));
            assert!(q.contains("limitBytes=8388608"));
            assert!(!q.contains("follow=true"));
            (200, b"2026-11-03T00:00:00Z previous failure\n".to_vec())
        } else {
            json_response(serde_json::to_value(pod("failing", "uid")).unwrap())
        }
    });
    let mut logs = conn.logs(target(&conn, "uid"), "main".into(), true);
    assert_eq!(logs.stamp, conn.stamp(41));
    assert_eq!(logs.receiver.recv().await, Some(LogMessage::Connected));
    assert!(
        matches!(logs.receiver.recv().await,Some(LogMessage::Line {text,..}) if text.contains("previous failure"))
    );
    assert_eq!(logs.receiver.recv().await, Some(LogMessage::End));
}
#[tokio::test]
async fn replacement_prevents_log_request() {
    let conn = fake(|request| {
        assert!(!request.uri().path().ends_with("/log"));
        json_response(serde_json::to_value(pod("failing", "new")).unwrap())
    });
    let mut logs = conn.logs(target(&conn, "old"), "main".into(), false);
    assert!(matches!(
        logs.receiver.recv().await,
        Some(LogMessage::Error(Error {
            kind: ErrorKind::Replaced,
            ..
        }))
    ));
}
#[tokio::test]
async fn dropping_subscription_aborts_its_task() {
    let conn = fake(|_| json_response(list(vec![], None)));
    let subscription = conn.subscribe(Kind::Pods, vec![], 1);
    let abort = subscription.task.abort_handle();
    drop(subscription);
    tokio::task::yield_now().await;
    assert!(abort.is_finished());
}

struct ConfigFixture(std::path::PathBuf);
impl ConfigFixture {
    fn new(auth: Value) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "kithscope-explicit-config-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&path).unwrap();
        let config = json!({"apiVersion":"v1","kind":"Config","current-context":"wrong-do-not-select","clusters":[{"name":"test","cluster":{"server":"https://127.0.0.1:1"}}],"contexts":[{"name":"chosen","context":{"cluster":"test","user":"test"}}],"users":[{"name":"test","user":auth}]});
        std::fs::write(
            path.join("explicit.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        Self(path)
    }
    fn file(&self) -> std::path::PathBuf {
        self.0.join("explicit.json")
    }
}
impl Drop for ConfigFixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
#[tokio::test]
async fn explicit_file_and_context_ignore_current_context_without_connecting() {
    let fixture = ConfigFixture::new(json!({"token":"fixture-only-token"}));
    let original = std::fs::read(fixture.file()).unwrap();
    let conn = Connection::load(fixture.file(), "chosen", 23)
        .await
        .unwrap();
    assert_eq!(conn.context.as_ref(), "chosen");
    assert_eq!(conn.epoch, 23);
    assert_eq!(conn.endpoint.as_ref(), "127.0.0.1:1");
    assert_eq!(std::fs::read(fixture.file()).unwrap(), original);
    assert!(matches!(
        Connection::load(fixture.file(), "absent", 23).await,
        Err(Error {
            kind: ErrorKind::Configuration,
            ..
        })
    ));
    assert!(matches!(
        Connection::load(fixture.file(), "", 23).await,
        Err(Error {
            kind: ErrorKind::Configuration,
            ..
        })
    ));
}
#[tokio::test]
async fn executable_auth_is_refused_before_any_helper_or_network_access() {
    let fixture = ConfigFixture::new(
        json!({"exec":{"apiVersion":"client.authentication.k8s.io/v1","command":"kithscope-must-never-execute-this-helper","interactiveMode":"Never"}}),
    );
    assert!(matches!(
        Connection::load(fixture.file(), "chosen", 1).await,
        Err(Error {
            kind: ErrorKind::UnsupportedAuth,
            ..
        })
    ));
}
#[tokio::test]
async fn context_identity_distinguishes_identically_named_contexts_in_different_files() {
    let a = ConfigFixture::new(json!({}));
    let b = ConfigFixture::new(json!({}));
    let a = Connection::load(a.file(), "chosen", 1).await.unwrap();
    let b = Connection::load(b.file(), "chosen", 1).await.unwrap();
    assert_ne!(a.id, b.id);
}
#[tokio::test]
async fn owner_chain_uses_uid_checked_references_without_name_inference() {
    let conn = fake(|request| {
        let path = request.uri().path();
        if path.ends_with("/pods/failing") {
            let mut pod = pod("failing", "uid");
            pod.metadata.owner_references=Some(vec![serde_json::from_value(json!({"apiVersion":"apps/v1","kind":"ReplicaSet","name":"unrelated-name","uid":"rs-uid","controller":true})).unwrap()]);
            json_response(serde_json::to_value(pod).unwrap())
        } else if path.ends_with("/replicasets/unrelated-name") {
            json_response(
                json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"unrelated-name","namespace":"test","uid":"rs-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"actual-owner","uid":"deploy-uid","controller":true}]}}),
            )
        } else {
            assert!(path.ends_with("/deployments/actual-owner"));
            json_response(
                json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"actual-owner","namespace":"test","uid":"deploy-uid"}}),
            )
        }
    });
    let result = conn.owners(&target(&conn, "uid")).await.unwrap();
    assert_eq!(result.stamp, conn.stamp(41));
    assert_eq!(result.references.len(), 2);
    assert_eq!(result.references[1].name, "actual-owner");
}
#[test]
fn rate_limit_status_guidance_is_retained_and_capped() {
    let status: kube::core::Status =
        serde_json::from_value(json!({"code":429,"details":{"retryAfterSeconds":120}})).unwrap();
    assert_eq!(
        api_error(kube::Error::Api(status.boxed())).retry_after,
        Some(Duration::from_secs(60))
    );
}

#[tokio::test]
async fn invalid_namespace_returns_actionable_state_without_request_or_panic() {
    let conn = fake(|_| panic!("invalid namespace must not issue a request"));
    let mut subscription = conn.subscribe(Kind::Pods, vec!["../invalid".into()], 1);
    subscription.receiver.changed().await.unwrap();
    assert!(matches!(
        subscription.receiver.borrow().state,
        State::Degraded(Error {
            kind: ErrorKind::Configuration,
            ..
        })
    ));
    let mut target = target(&conn, "uid");
    target.namespace.clear();
    assert!(matches!(
        conn.detail(&target).await,
        Err(Error {
            kind: ErrorKind::Configuration,
            ..
        })
    ));
}
#[tokio::test]
async fn typed_deployment_subscription_uses_apps_api() {
    let conn = fake(|request| {
        assert_eq!(
            request.uri().path(),
            "/apis/apps/v1/namespaces/test/deployments"
        );
        if request.uri().query().unwrap().contains("watch=true") {
            (403, serde_json::to_vec(&failure(403)).unwrap())
        } else {
            json_response(
                json!({"apiVersion":"apps/v1","kind":"DeploymentList","metadata":{"resourceVersion":"opaque"},"items":[{"metadata":{"name":"real","namespace":"test","uid":"deploy-uid"},"status":{"replicas":1,"unavailableReplicas":1}}]}),
            )
        }
    });
    let mut subscription = conn.subscribe(Kind::Deployments, vec!["test".into()], 1);
    subscription.receiver.changed().await.unwrap();
    assert!(
        matches!(&subscription.receiver.borrow().objects[0],Object::Deployment(deployment) if deployment.status.as_ref().unwrap().unavailable_replicas==Some(1))
    );
}
#[tokio::test]
async fn relative_token_file_is_resolved_from_explicit_source() {
    let fixture = ConfigFixture::new(json!({"tokenFile":"token.txt"}));
    std::fs::write(fixture.0.join("token.txt"), "fixture-only-token").unwrap();
    assert!(Connection::load(fixture.file(), "chosen", 1).await.is_ok());
}

#[tokio::test]
async fn successful_current_logs_stream_beyond_json_body_budget() {
    const LINES: usize = MAX_RESPONSE_BYTES / 4096 + 1;
    let conn = fake(|request| {
        if request.uri().path().ends_with("/log") {
            let query = request.uri().query().unwrap();
            assert!(query.contains("follow=true"));
            assert!(
                !query.contains("limitBytes="),
                "follow must not ask the server to stop after a byte total"
            );
            let mut data = Vec::with_capacity(LINES * 4096);
            for _ in 0..LINES {
                data.extend(std::iter::repeat_n(b'x', 4095));
                data.push(b'\n');
            }
            (200, data)
        } else {
            json_response(serde_json::to_value(pod("failing", "uid")).unwrap())
        }
    });
    let mut logs = conn.logs(target(&conn, "uid"), "main".into(), false);
    let retained = tokio::time::timeout(Duration::from_secs(5), async {
        let mut count = 0;
        while let Some(message) = logs.receiver.recv().await {
            match message {
                LogMessage::Connected | LogMessage::Finished | LogMessage::Exited => {}
                LogMessage::HistoryLimit => {
                    panic!("Live logs must not have a finite history limit")
                }
                LogMessage::Line { text, truncated } => {
                    assert_eq!(text.len(), 4095);
                    assert!(!truncated);
                    count += 1;
                }
                LogMessage::End => return count,
                LogMessage::Error(error) => panic!(
                    "successful bounded-parser stream must not hit a cumulative byte limit: {error}"
                ),
            }
        }
        panic!("stream must publish an explicit terminal state")
    })
    .await
    .unwrap();
    assert_eq!(retained, LINES);
    assert!(retained * 4096 > MAX_RESPONSE_BYTES);
}

#[tokio::test]
async fn ordinary_json_and_log_error_bodies_keep_finite_transport_budget() {
    let conn = fake(|_| {
        let mut object = pod("failing", "uid");
        object.metadata.annotations = Some(BTreeMap::from([(
            "oversized-fixture".into(),
            "x".repeat(MAX_RESPONSE_BYTES + 1),
        )]));
        json_response(serde_json::to_value(object).unwrap())
    });
    assert_eq!(
        conn.detail(&target(&conn, "uid")).await.unwrap_err().kind,
        ErrorKind::Offline
    );
    let conn = fake(|request| {
        if request.uri().path().ends_with("/log") {
            let mut data = serde_json::to_vec(&failure(403)).unwrap();
            data.resize(MAX_RESPONSE_BYTES + 1, b' ');
            (403, data)
        } else {
            json_response(serde_json::to_value(pod("failing", "uid")).unwrap())
        }
    });
    let mut logs = conn.logs(target(&conn, "uid"), "main".into(), false);
    let message = tokio::time::timeout(Duration::from_secs(3), logs.receiver.recv())
        .await
        .unwrap();
    assert!(
        matches!(
            message,
            Some(LogMessage::Error(Error {
                kind: ErrorKind::Offline,
                ..
            }))
        ),
        "oversized error status must fail its body bound before kube decodes it: {message:?}"
    );
}

#[tokio::test]
async fn established_quiet_log_stream_cancels_without_waiting_for_more_bytes() {
    use http_body_util::BodyExt;
    let service = tower::service_fn(|request: http::Request<Body>| async move {
        let is_log = request.uri().path().ends_with("/log");
        let data = if is_log {
            b"first line then silence\n".to_vec()
        } else {
            serde_json::to_vec(&pod("failing", "uid")).unwrap()
        };
        // Use a real HTTP body frame followed by an indefinitely pending body.
        // Its type is inferred from kube's Body, avoiding extra dependencies.
        let frame = Body::from(data).frame().await.unwrap().unwrap();
        let first = stream::once(async move { Ok::<_, std::io::Error>(frame) });
        let frames = if is_log {
            first.chain(stream::pending()).boxed()
        } else {
            first.boxed()
        };
        Ok::<_, std::convert::Infallible>(http::Response::new(http_body_util::StreamBody::new(
            frames,
        )))
    });
    let json_layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, false)
    });
    let log_layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, true)
    });
    let client = kube::client::ClientBuilder::new(service, "default")
        .with_layer(&json_layer)
        .build();
    let log_client = kube::client::ClientBuilder::new(service, "default")
        .with_layer(&log_layer)
        .build();
    let conn = test_connection(client, log_client);
    let mut logs = conn.logs(target(&conn, "uid"), "main".into(), false);
    assert_eq!(logs.receiver.recv().await, Some(LogMessage::Connected));
    assert!(
        matches!(logs.receiver.recv().await,Some(LogMessage::Line {text,..}) if text=="first line then silence")
    );
    assert!(matches!(
        logs.receiver.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let abort = logs.task.abort_handle();
    drop(logs);
    tokio::task::yield_now().await;
    assert!(
        abort.is_finished(),
        "stopping a quiet stream must abort its pending network work"
    );
}

#[tokio::test]
async fn replacement_between_uid_check_and_log_open_publishes_no_connected_or_bytes() {
    let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let after_open = opened.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let conn = fake(move |request| {
        if request.uri().path().ends_with("/log") {
            seen.lock().unwrap().push("open-log");
            after_open.store(true, Ordering::SeqCst);
            (200, b"REPLACEMENT OUTPUT MUST NOT BE PUBLISHED\n".to_vec())
        } else {
            let replaced = after_open.load(Ordering::SeqCst);
            seen.lock().unwrap().push(if replaced {
                "post-open-new-uid"
            } else {
                "pre-open-old-uid"
            });
            json_response(
                serde_json::to_value(pod("failing", if replaced { "new-uid" } else { "old-uid" }))
                    .unwrap(),
            )
        }
    });
    let mut logs = conn.logs(target(&conn, "old-uid"), "main".into(), false);
    let messages = tokio::time::timeout(Duration::from_secs(3), async {
        let mut messages = Vec::new();
        while let Some(message) = logs.receiver.recv().await {
            messages.push(message);
        }
        messages
    })
    .await
    .unwrap();
    assert!(
        matches!(
            messages.as_slice(),
            [LogMessage::Error(Error {
                kind: ErrorKind::Replaced,
                ..
            })]
        ),
        "replacement during startup must publish neither Connected nor Line: {messages:?}"
    );
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["pre-open-old-uid", "open-log", "post-open-new-uid"]
    );
    assert!(opened.load(Ordering::SeqCst));
}

#[tokio::test]
async fn normal_watch_eof_is_a_healthy_cycle_completion() {
    let conn = fake(|request| {
        if request.uri().query().unwrap_or("").contains("watch=true") {
            (200, Vec::new())
        } else {
            json_response(list(vec![pod("same", "uid")], None))
        }
    });
    let stamp = conn.stamp(1);
    let (tx, _rx) = watch::channel(Snapshot {
        stamp: stamp.clone(),
        state: State::Loading,
        objects: Arc::new(vec![]),
        revision: 0,
    });
    let apis = vec![Api::<Pod>::namespaced(conn.client.clone(), "test")];
    let mut last: Arc<Vec<Object>> = Arc::new(vec![]);
    let mut revision = Revision::new(Retained::new(&conn));
    let outcome = cycle(
        &conn,
        &apis,
        &stamp,
        &tx,
        &mut last,
        &mut revision,
        &mut None,
    )
    .await;
    assert!(
        outcome.is_ok(),
        "normal Kubernetes watch timeout/EOF must reset reconnect backoff rather than become a synthetic API failure: {outcome:?}"
    );
}

#[tokio::test]
async fn watch_error_retains_unpublished_replacement_and_deletion_before_relist() {
    use http_body_util::BodyExt;
    let release = Arc::new(tokio::sync::Notify::new());
    let unblock = release.clone();
    let service = tower::service_fn(move |request: http::Request<Body>| {
        let release = unblock.clone();
        async move {
            let is_watch = request.uri().query().unwrap_or("").contains("watch=true");
            let initial = if is_watch {
                serde_json::to_vec(&json!({"type":"MODIFIED","object":pod("same","warming-uid")}))
                    .unwrap()
            } else {
                serde_json::to_vec(&list(
                    vec![pod("same", "old-uid"), pod("gone", "gone-uid")],
                    None,
                ))
                .unwrap()
            };
            let mut initial = initial;
            initial.push(b'\n');
            let first = Body::from(initial).frame().await.unwrap().unwrap();
            let frames = if is_watch {
                let mut final_events = Vec::new();
                for event in [
                    json!({"type":"MODIFIED","object":pod("same","new-uid")}),
                    json!({"type":"DELETED","object":pod("gone","gone-uid")}),
                    json!({"type":"ERROR","object":failure(410)}),
                ] {
                    final_events.extend(serde_json::to_vec(&event).unwrap());
                    final_events.push(b'\n');
                }
                let final_frame = Body::from(final_events).frame().await.unwrap().unwrap();
                stream::once(async move { Ok::<_, std::io::Error>(first) })
                    .chain(stream::once(async move {
                        release.notified().await;
                        Ok(final_frame)
                    }))
                    .boxed()
            } else {
                stream::once(async move { Ok::<_, std::io::Error>(first) }).boxed()
            };
            Ok::<_, std::convert::Infallible>(http::Response::new(http_body_util::StreamBody::new(
                frames,
            )))
        }
    });
    let layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, false)
    });
    let client = kube::client::ClientBuilder::new(service, "default")
        .with_layer(&layer)
        .build();
    let conn = test_connection(client.clone(), client);
    let stamp = conn.stamp(1);
    let (tx, mut rx) = watch::channel(Snapshot {
        stamp: stamp.clone(),
        state: State::Loading,
        objects: Arc::new(vec![]),
        revision: 0,
    });
    let task = tokio::spawn(async move {
        let apis = vec![Api::<Pod>::namespaced(conn.client.clone(), "test")];
        let mut last: Arc<Vec<Object>> = Arc::new(vec![]);
        let mut revision = Revision::new(Retained::new(&conn));
        let outcome = cycle(
            &conn,
            &apis,
            &stamp,
            &tx,
            &mut last,
            &mut revision,
            &mut None,
        )
        .await;
        (outcome, last)
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            rx.changed().await.unwrap();
            if rx
                .borrow()
                .objects
                .iter()
                .any(|object| object.metadata().uid.as_deref() == Some("warming-uid"))
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    // The first coalescing tick has now published; replacement + deletion +410
    // arrive together before the next tick. The retained stale set must include
    // every successfully applied event, even if it was not Ready-published yet.
    release.notify_one();
    let (outcome, last) = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert!(outcome.is_err());
    assert_eq!(
        last.len(),
        1,
        "observed deletions must survive a following watch failure"
    );
    assert_eq!(
        last[0].metadata().uid.as_deref(),
        Some("new-uid"),
        "observed replacement must survive a following watch failure"
    );
}

#[test]
fn malformed_utf8_expansion_stays_within_published_line_budget() {
    let mut parser = LogParser::default();
    let mut bytes = vec![0xff; MAX_LOG_LINE];
    bytes.push(b'\n');
    let messages = parser.push(&bytes);
    let [LogMessage::Line { text, truncated }] = messages.as_slice() else {
        panic!("one decoded line expected")
    };
    assert!(
        text.len() <= MAX_LOG_LINE,
        "replacement characters must not expand a published line past its16KiB budget: {} bytes",
        text.len()
    );
    assert!(
        text.capacity() <= MAX_LOG_LINE,
        "queue must not retain the oversized decoding allocation"
    );
    assert!(*truncated, "decoded-content truncation must be visible");
    assert!(!text.is_empty());
    assert!(text.chars().all(|c| c == '�'));
}

#[tokio::test]
async fn public_loader_rejects_plaintext_http_even_with_explicit_bearer_config() {
    let fixture = ConfigFixture::new(json!({"token":"fixture-only-never-transmit"}));
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.file()).unwrap()).unwrap();
    config["clusters"][0]["cluster"]["server"] = json!("http://127.0.0.1:1");
    std::fs::write(fixture.file(), serde_json::to_vec(&config).unwrap()).unwrap();
    // Loading must fail before any client or request can use these credentials.
    // No server is contacted, and this explicit temporary file is not default config.
    let error = Connection::load(fixture.file(), "chosen", 1).await.err();
    assert_eq!(
        error.as_ref().map(|error| &error.kind),
        Some(&ErrorKind::Configuration),
        "public configuration must not authorize cleartext bearer transport"
    );
    assert!(error.unwrap().message.contains("HTTPS"));
}

#[cfg(unix)]
#[tokio::test]
async fn public_loader_rejects_nonregular_sources_before_attempting_to_parse() {
    // /dev/null returns EOF immediately, so this safely checks the special-file
    // contract without a FIFO, blocked worker or unbounded device read.
    let error = Connection::load("/dev/null", "chosen", 1)
        .await
        .err()
        .expect("device cannot be configuration");
    assert_eq!(error.kind, ErrorKind::Configuration);
    assert!(
        error.message.contains("regular"),
        "nonregular source must be rejected before reading/parsing: {}",
        error.message
    );
}

#[test]
fn bounded_config_read_caps_a_source_that_keeps_growing() {
    struct Growing {
        read: usize,
    }
    impl std::io::Read for Growing {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            output.fill(b'x');
            self.read += output.len();
            Ok(output.len())
        }
    }
    let mut source = Growing { read: 0 };
    assert_eq!(
        config_bytes(&mut source).unwrap_err().kind,
        ErrorKind::Capacity
    );
    assert_eq!(
        source.read,
        MAX_CONFIG_BYTES + 1,
        "bounded read must stop after the one-byte oversize sentinel even when source never reaches EOF"
    );
    assert_eq!(
        config_bytes(std::io::Cursor::new(vec![b'x'; MAX_CONFIG_BYTES]))
            .unwrap()
            .len(),
        MAX_CONFIG_BYTES
    );
}

#[test]
fn bounded_config_parser_preserves_library_encoding_merge_and_file_reference_semantics() {
    let fixture = ConfigFixture::new(json!({}));
    let absolute = fixture
        .0
        .join("absolute-reference.pem")
        .to_str()
        .unwrap()
        .to_owned();
    let first = json!({"apiVersion":"v1","kind":"Config","current-context":"chosen-中文","clusters":[{"name":"primary","cluster":{"server":"https://127.0.0.1:1","certificate-authority":"relative/ca.pem"}}],"users":[{"name":"first","user":{"client-certificate":"relative/client.pem","client-key":absolute,"tokenFile":"relative/token"}}],"contexts":[{"name":"chosen-中文","context":{"cluster":"primary","user":"first"}}]});
    let second = json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"secondary","cluster":{"server":"https://127.0.0.1:2","certificate-authority":absolute}}],"users":[{"name":"second","user":{"client-certificate":absolute,"client-key":"relative/key.pem","tokenFile":absolute}}],"contexts":[{"name":"secondary","context":{"cluster":"secondary","user":"second"}}]});
    let text = format!(
        "{}\n---\n{}\n",
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap()
    );
    let utf8 = text.as_bytes().to_vec();
    let mut utf8_bom = vec![0xef, 0xbb, 0xbf];
    utf8_bom.extend(&utf8);
    let mut utf16_le = vec![0xff, 0xfe];
    utf16_le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let mut utf16_be = vec![0xfe, 0xff];
    utf16_be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
    for (encoding, bytes) in [
        ("utf8", utf8),
        ("utf8-bom", utf8_bom),
        ("utf16-le", utf16_le),
        ("utf16-be", utf16_be),
    ] {
        std::fs::write(fixture.file(), bytes).unwrap();
        let (source, bounded) = read_selected_config(&fixture.file()).unwrap();
        let library = Kubeconfig::read_from(&source).unwrap();
        assert_eq!(
            serde_json::to_value(&bounded).unwrap(),
            serde_json::to_value(library).unwrap(),
            "bounded loader must preserve kube4.2 supported file semantics for{encoding}"
        );
        assert_eq!(bounded.clusters.len(), 2);
        assert_eq!(bounded.auth_infos.len(), 2);
        assert_eq!(bounded.current_context.as_deref(), Some("chosen-中文"));
        assert!(
            Path::new(
                bounded.clusters[0]
                    .cluster
                    .as_ref()
                    .unwrap()
                    .certificate_authority
                    .as_ref()
                    .unwrap()
            )
            .is_absolute()
        );
    }
    assert_eq!(
        config_text(&[0xff, 0xfe, 0]).unwrap_err().kind,
        ErrorKind::Configuration,
        "odd-length UTF16 must fail safely rather than indexing an incomplete pair"
    );
}

#[tokio::test]
async fn public_loader_rejects_oversized_regular_source_before_parsing() {
    let fixture = ConfigFixture::new(json!({}));
    std::fs::OpenOptions::new()
        .write(true)
        .open(fixture.file())
        .unwrap()
        .set_len((MAX_CONFIG_BYTES + 1) as u64)
        .unwrap();
    let error = Connection::load(fixture.file(), "chosen", 1)
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Capacity);
    assert_eq!(
        std::fs::metadata(fixture.file()).unwrap().len(),
        (MAX_CONFIG_BYTES + 1) as u64
    );
}

fn set_reference(fixture: &ConfigFixture, kind: &str, path: &str) {
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.file()).unwrap()).unwrap();
    if kind == "certificate-authority" {
        config["clusters"][0]["cluster"][kind] = json!(path);
    } else {
        config["users"][0]["user"][kind] = json!(path);
    }
    std::fs::write(fixture.file(), serde_json::to_vec(&config).unwrap()).unwrap();
}
#[tokio::test]
async fn every_selected_reference_rejects_oversized_regular_files_without_secret_errors() {
    for kind in [
        "certificate-authority",
        "client-certificate",
        "client-key",
        "tokenFile",
    ] {
        let fixture = ConfigFixture::new(json!({}));
        let path = fixture.0.join("private-reference-content-must-not-escape");
        let limit = if kind == "tokenFile" {
            references::MAX_TOKEN_BYTES
        } else {
            MAX_CONFIG_BYTES
        };
        let file = std::fs::File::create(&path).unwrap();
        file.set_len((limit + 1) as u64).unwrap();
        drop(file);
        set_reference(&fixture, kind, path.to_str().unwrap());
        let error = Connection::load(fixture.file(), "chosen", 1)
            .await
            .err()
            .unwrap();
        assert_eq!(
            error.kind,
            ErrorKind::Capacity,
            "{kind} must enforce its reference byte cap before kube reads/parses it"
        );
        assert!(!error.message.contains("private-reference-content"));
        assert!(!error.message.contains(path.to_str().unwrap()));
    }
}
#[cfg(unix)]
#[tokio::test]
async fn every_selected_reference_rejects_special_files_before_reading() {
    for kind in [
        "certificate-authority",
        "client-certificate",
        "client-key",
        "tokenFile",
    ] {
        let fixture = ConfigFixture::new(json!({}));
        set_reference(&fixture, kind, "/dev/null");
        let error = Connection::load(fixture.file(), "chosen", 1)
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind, ErrorKind::Configuration);
        assert_eq!(
            error.message,
            "Referenced trust and credential paths must be regular files; directories, devices and named pipes are not supported."
        );
    }
}
#[test]
fn terminal_exports_only_public_certificates_from_a_mixed_trust_bundle() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let fixture = ConfigFixture::new(json!({}));
    let (_, mut config) = read_selected_config(&fixture.file()).unwrap();
    let ca = "-----BEGIN CERTIFICATE-----\nY2VydA==\n-----END CERTIFICATE-----\n";
    let mixed = format!("{ca}-----BEGIN PRIVATE KEY-----\na2V5\n-----END PRIVATE KEY-----\n");
    let cluster = config.clusters[0].cluster.as_mut().unwrap();
    cluster.server = Some("https://127.0.0.1:6443".into());
    cluster.insecure_skip_tls_verify = None;
    cluster.certificate_authority_data = Some(STANDARD.encode(mixed));
    let shell = shell_context_from_config(&config, "chosen").unwrap();
    assert_eq!(
        shell.transport["certificate-authority-data"],
        STANDARD.encode(ca)
    );
}
#[test]
fn reference_hydration_preserves_inline_precedence_and_ignores_unselected_entries() {
    let fixture = ConfigFixture::new(
        json!({"client-certificate-data":"inline-cert","client-certificate":"/never-read-cert","client-key-data":"inline-key","client-key":"/never-read-key","token":"inline-token","tokenFile":"/never-read-token"}),
    );
    let (_, mut config) = read_selected_config(&fixture.file()).unwrap();
    let cluster = config.clusters[0].cluster.as_mut().unwrap();
    cluster.certificate_authority_data = Some("inline-ca".into());
    cluster.certificate_authority = Some("/never-read-ca".into());
    let mut unselected = config.auth_infos[0].clone();
    unselected.name = "unselected".into();
    unselected
        .auth_info
        .as_mut()
        .unwrap()
        .client_certificate_data = None;
    let untouched = serde_json::to_value(&unselected).unwrap();
    config.auth_infos.push(unselected);
    assert!(
        references::prepare(&mut config, "chosen")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        config.clusters[0]
            .cluster
            .as_ref()
            .unwrap()
            .certificate_authority_data
            .as_deref(),
        Some("inline-ca")
    );
    assert_eq!(
        config.auth_infos[0]
            .auth_info
            .as_ref()
            .unwrap()
            .client_certificate_data
            .as_deref(),
        Some("inline-cert")
    );
    assert_eq!(
        serde_json::to_value(&config.auth_infos[1]).unwrap(),
        untouched
    );
}
#[test]
fn basic_credentials_take_precedence_over_inline_token_and_token_file() {
    let fixture = ConfigFixture::new(
        json!({"username":"fixture-user","password":"fixture-password","token":"inline-token","tokenFile":"/never-read-token"}),
    );
    let (_, mut config) = read_selected_config(&fixture.file()).unwrap();
    assert!(
        references::prepare(&mut config, "chosen")
            .unwrap()
            .is_none()
    );
    let auth = config.auth_infos[0].auth_info.as_ref().unwrap();
    assert_eq!(auth.username.as_deref(), Some("fixture-user"));
    assert!(auth.password.is_some());
    assert!(auth.token.is_some());
    assert!(auth.token_file.is_none());
}
#[tokio::test]
async fn rotating_token_layer_is_shared_sensitive_and_observes_atomic_rename() {
    use http_body_util::BodyExt;
    let fixture = ConfigFixture::new(json!({"tokenFile":"token"}));
    let path = fixture.0.join("token");
    std::fs::write(&path, "fixture-token-a").unwrap();
    let (_, mut config) = read_selected_config(&fixture.file()).unwrap();
    let token = references::prepare(&mut config, "chosen").unwrap().unwrap();
    assert!(
        config.auth_infos[0]
            .auth_info
            .as_ref()
            .unwrap()
            .token_file
            .is_none()
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = seen.clone();
    let service = tower::service_fn(move |request: http::Request<Body>| {
        let header = request.headers().get(http::header::AUTHORIZATION).unwrap();
        assert!(header.is_sensitive());
        observed.lock().unwrap().push(header.clone());
        async move {
            Ok::<_, std::convert::Infallible>(http::Response::new(Body::from(b"fixture".to_vec())))
        }
    });
    let make = || {
        kube::client::ClientBuilder::new(service.clone(), "default")
            .with_layer(&tower::filter::AsyncFilterLayer::new(
                references::TokenAuth(Some(token.clone())),
            ))
            .build()
    };
    let normal = make();
    let logs = make();
    let request = || {
        http::Request::builder()
            .uri("/fixture")
            .body(Vec::new())
            .unwrap()
    };
    normal
        .send(request().map(Body::from))
        .await
        .unwrap()
        .into_body()
        .collect()
        .await
        .unwrap();
    std::fs::write(fixture.0.join("next-token"), "fixture-token-b").unwrap();
    std::fs::rename(fixture.0.join("next-token"), &path).unwrap();
    token.expire().await;
    logs.send(request().map(Body::from))
        .await
        .unwrap()
        .into_body()
        .collect()
        .await
        .unwrap();
    normal
        .send(request().map(Body::from))
        .await
        .unwrap()
        .into_body()
        .collect()
        .await
        .unwrap();
    let headers = seen.lock().unwrap();
    assert_eq!(headers.len(), 3);
    assert_eq!(headers[0], "Bearer fixture-token-a");
    assert_eq!(headers[1], "Bearer fixture-token-b");
    assert_eq!(headers[2], headers[1]);
}
#[cfg(unix)]
#[tokio::test]
async fn rotating_symlink_tokens_refresh_and_keep_last_good_on_failed_reads() {
    use std::os::unix::fs::symlink;
    let fixture = ConfigFixture::new(json!({}));
    let first = fixture.0.join("token-a");
    let second = fixture.0.join("token-b");
    let current = fixture.0.join("current");
    std::fs::write(&first, "fixture-a").unwrap();
    std::fs::write(&second, "fixture-b").unwrap();
    symlink(&first, &current).unwrap();
    let token = references::RotatingToken::new(current.clone()).unwrap();
    assert_eq!(token.header().await.unwrap(), "Bearer fixture-a");
    symlink(&second, fixture.0.join("next-link")).unwrap();
    std::fs::rename(fixture.0.join("next-link"), &current).unwrap();
    token.expire().await;
    assert_eq!(token.header().await.unwrap(), "Bearer fixture-b");
    for failed in ["missing", "special", "oversized", "newline"] {
        std::fs::remove_file(&current).unwrap();
        match failed {
            "missing" => symlink(fixture.0.join("does-not-exist"), &current).unwrap(),
            "special" => symlink("/dev/null", &current).unwrap(),
            "oversized" => {
                std::fs::File::create(&current)
                    .unwrap()
                    .set_len((references::MAX_TOKEN_BYTES + 1) as u64)
                    .unwrap();
            }
            _ => std::fs::write(&current, "invalid-private-token\n").unwrap(),
        }
        token.expire().await;
        let header = token.header().await.unwrap();
        assert_eq!(header, "Bearer fixture-b");
        assert!(header.is_sensitive());
    }
}
#[tokio::test]
async fn token_file_newline_is_not_trimmed_or_leaked_in_initial_error() {
    let fixture = ConfigFixture::new(json!({"tokenFile":"token"}));
    std::fs::write(fixture.0.join("token"), "private-fixture-token\n").unwrap();
    let error = Connection::load(fixture.file(), "chosen", 1)
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Configuration);
    assert!(error.message.contains("line breaks"));
    assert!(!error.message.contains("private-fixture-token"));
}

#[test]
fn selected_static_reference_hydration_preserves_exact_file_bytes_for_kube_tls_parser() {
    use base64::Engine;
    let fixture = ConfigFixture::new(json!({}));
    for (kind, name, bytes) in [
        (
            "certificate-authority",
            "ca",
            b"fixture CA bytes\n".as_slice(),
        ),
        (
            "client-certificate",
            "certificate",
            b"fixture certificate bytes\n".as_slice(),
        ),
        (
            "client-key",
            "key",
            b"fixture private-key bytes\n".as_slice(),
        ),
    ] {
        std::fs::write(fixture.0.join(name), bytes).unwrap();
        set_reference(&fixture, kind, name);
    }
    let original = std::fs::read(fixture.file()).unwrap();
    let (_, mut config) = read_selected_config(&fixture.file()).unwrap();
    assert!(
        references::prepare(&mut config, "chosen")
            .unwrap()
            .is_none()
    );
    let value = serde_json::to_value(&config).unwrap();
    for (data, name) in [
        (
            value["clusters"][0]["cluster"]["certificate-authority-data"]
                .as_str()
                .unwrap(),
            "ca",
        ),
        (
            value["users"][0]["user"]["client-certificate-data"]
                .as_str()
                .unwrap(),
            "certificate",
        ),
        (
            value["users"][0]["user"]["client-key-data"]
                .as_str()
                .unwrap(),
            "key",
        ),
    ] {
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap(),
            std::fs::read(fixture.0.join(name)).unwrap()
        );
    }
    assert_eq!(
        std::fs::read(fixture.file()).unwrap(),
        original,
        "hydration must not rewrite the selected configuration"
    );
}

#[test]
fn context_discovery_reads_only_explicit_file_without_resolving_auth() {
    let directory = ConfigFixture::new(json!({}));
    let path = directory.0.join("contexts.yaml");
    std::fs::write(
        &path,
        r#"apiVersion: v1
kind: Config
current-context: ignored
contexts:
- name: zed
  context: {cluster: absent, user: plugin, namespace: lab}
- name: alpha
  context: {cluster: absent, user: plugin}
users:
- name: plugin
  user:
    exec: {apiVersion: client.authentication.k8s.io/v1, command: must-not-execute}
clusters: []
"#,
    )
    .unwrap();
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        discover_contexts(&path).unwrap(),
        vec![
            ContextChoice {
                name: "alpha".into(),
                namespace: None,
                cluster: "absent".into(),
                server: None,
                exec: Some("must-not-execute".into()),
                credential: Some("Exec plugin"),
                user: Some("plugin".into()),
                certificate_name: None,
                certificate_expires: None,
            },
            ContextChoice {
                name: "zed".into(),
                namespace: Some("lab".into()),
                cluster: "absent".into(),
                server: None,
                exec: Some("must-not-execute".into()),
                credential: Some("Exec plugin"),
                user: Some("plugin".into()),
                certificate_name: None,
                certificate_expires: None,
            },
        ]
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn context_discovery_names_the_server_and_credential_command_without_values() {
    let directory = ConfigFixture::new(json!({}));
    let path = directory.0.join("cloud.yaml");
    std::fs::write(
        &path,
        r#"apiVersion: v1
kind: Config
contexts:
- name: arn:aws:eks:ap-southeast-1:084828572383:cluster/prod
  context: {cluster: prod, user: aws}
users:
- name: aws
  user:
    exec:
      apiVersion: client.authentication.k8s.io/v1beta1
      command: /opt/homebrew/bin/aws
      args: [--region, ap-southeast-1, eks, get-token, --cluster-name, prod, --output=json]
clusters:
- name: prod
  cluster: {server: "https://user@ABC.gr7.ap-southeast-1.eks.amazonaws.com/base?x=1"}
"#,
    )
    .unwrap();
    let found = discover_contexts(&path).unwrap();
    assert_eq!(found[0].cluster, "prod");
    assert_eq!(
        found[0].server.as_deref(),
        Some("ABC.gr7.ap-southeast-1.eks.amazonaws.com")
    );
    assert_eq!(found[0].exec.as_deref(), Some("aws eks get-token"));
    let input = std::fs::read_to_string(&path).unwrap();
    let input = input
        .replace("/opt/homebrew/bin/aws", "/fixture/helper")
        .replace(
            "--region, ap-southeast-1, eks, get-token",
            "--verbose, --token, fixture-private",
        );
    std::fs::write(&path, input).unwrap();
    assert_eq!(
        discover_contexts(&path).unwrap()[0].exec.as_deref(),
        Some("helper")
    );
}

fn edit_fixture() -> Value {
    json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"failing","namespace":"test","uid":"uid","resourceVersion":"opaque-rv","generation":4,"creationTimestamp":"2026-01-01T00:00:00Z","managedFields":[{"manager":"existing-manager","operation":"Update","apiVersion":"v1","fieldsType":"FieldsV1","fieldsV1":{"f:spec":{}}}]},"spec":{"containers":[{"name":"main","image":"fixture","newServerField":"preserved"}]},"status":{"phase":"Running"}})
}
fn edited_yaml(draft: &editing::EditDraft) -> String {
    let mut value: Value = serde_saphyr::from_str(&draft.yaml).unwrap();
    value["metadata"]["annotations"] = json!({"kithscope.test/edit":"reviewed"});
    serde_saphyr::to_string(&value).unwrap()
}
#[tokio::test]
async fn reviewed_edit_preserves_unknown_and_owned_fields_and_submits_exact_candidate() {
    use http_body_util::BodyExt;
    let submitted = Arc::new(Mutex::new(Vec::<(bool, Value)>::new()));
    let observed = submitted.clone();
    let conn = fake_async(move |request| {
        let observed = observed.clone();
        async move {
            if request.method() == http::Method::GET {
                return json_response(edit_fixture());
            }
            assert_eq!(request.method(), http::Method::PUT);
            assert!(
                request
                    .uri()
                    .query()
                    .unwrap()
                    .contains("fieldValidation=Strict")
            );
            let dry = request.uri().query().unwrap().contains("dryRun=All");
            let value: Value =
                serde_json::from_slice(&request.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert!(value.get("status").is_none());
            assert_eq!(
                value["metadata"]["managedFields"],
                edit_fixture()["metadata"]["managedFields"]
            );
            assert_eq!(
                value["spec"]["containers"][0]["newServerField"],
                "preserved"
            );
            observed.lock().unwrap().push((dry, value.clone()));
            let mut result = value;
            if !dry {
                result["metadata"]["resourceVersion"] = json!("after-update");
            }
            json_response(result)
        }
    });
    let draft = conn.prepare_edit(&target(&conn, "uid")).await.unwrap();
    assert!(!draft.yaml.contains("managedFields"));
    assert!(!draft.yaml.contains("status:"));
    let preview = conn
        .validate_edit(&draft, &edited_yaml(&draft))
        .await
        .unwrap();
    assert!(preview.diff.contains("+"));
    assert!(preview.diff.contains("kithscope.test/edit"));
    let result = conn.apply_edit(&preview).await.unwrap();
    assert_eq!(
        result.object.metadata().resource_version.as_deref(),
        Some("after-update")
    );
    let sent = submitted.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].0 && !sent[1].0);
    assert_eq!(sent[0].1, sent[1].1);
    assert_eq!(
        serde_saphyr::from_str::<Value>(&preview.yaml).unwrap(),
        sent[1].1
    );
}
#[tokio::test]
async fn invalid_edits_retain_draft_and_never_write() {
    let writes = Arc::new(AtomicUsize::new(0));
    let count = writes.clone();
    let conn = fake(move |request| {
        if request.method() != http::Method::GET {
            count.fetch_add(1, Ordering::SeqCst);
        }
        json_response(edit_fixture())
    });
    let draft = conn.prepare_edit(&target(&conn, "uid")).await.unwrap();
    let mut changed_uid: Value = serde_saphyr::from_str(&draft.yaml).unwrap();
    changed_uid["metadata"]["uid"] = json!("other");
    let wrong_identity = serde_saphyr::to_string(&changed_uid).unwrap();
    for invalid in [
        "[invalid".into(),
        "status: {}".into(),
        wrong_identity,
        format!("{}\nstatus: {{phase: Failed}}", draft.yaml),
        format!("{}\nmetadata: {{}}", draft.yaml),
        "x".repeat(editing::MAX_EDIT_BYTES + 1),
    ] {
        assert!(conn.validate_edit(&draft, &invalid).await.is_err());
    }
    assert!(draft.yaml.contains("uid"));
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    assert_eq!(
        conn.validate_edit(&draft, &draft.yaml)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}
#[tokio::test]
async fn edit_conflicts_and_replacement_never_retarget() {
    let rv_changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = rv_changed.clone();
    let puts = Arc::new(AtomicUsize::new(0));
    let count = puts.clone();
    let conn = fake(move |request| {
        let mut value = edit_fixture();
        if request.method() == http::Method::PUT {
            count.fetch_add(1, Ordering::SeqCst);
        }
        if flag.load(Ordering::SeqCst) {
            value["metadata"]["resourceVersion"] = json!("concurrent");
        }
        json_response(value)
    });
    let draft = conn.prepare_edit(&target(&conn, "uid")).await.unwrap();
    let preview = conn
        .validate_edit(&draft, &edited_yaml(&draft))
        .await
        .unwrap();
    rv_changed.store(true, Ordering::SeqCst);
    assert_eq!(
        conn.apply_edit(&preview).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(puts.load(Ordering::SeqCst), 1); // dry-run only
    assert_eq!(
        conn.validate_edit(&draft, &edited_yaml(&draft))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let other = fake(|_| {
        let mut value = edit_fixture();
        value["metadata"]["uid"] = json!("replacement");
        json_response(value)
    });
    assert_eq!(
        other
            .prepare_edit(&target(&other, "uid"))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Replaced
    );
    let mut wrong = draft.clone();
    wrong.target.namespace = "another".into();
    assert_eq!(
        conn.validate_edit(&wrong, &edited_yaml(&wrong))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}
#[tokio::test]
async fn edit_server_denial_immutable_conflict_and_ambiguous_failure_are_sanitized() {
    for (status, kind) in [
        (403, ErrorKind::Forbidden),
        (422, ErrorKind::Validation),
        (409, ErrorKind::Conflict),
        (500, ErrorKind::Offline),
    ] {
        let conn = fake(move |request| {
            if request.method() == http::Method::GET {
                json_response(edit_fixture())
            } else {
                (status, serde_json::to_vec(&failure(status)).unwrap())
            }
        });
        let draft = conn.prepare_edit(&target(&conn, "uid")).await.unwrap();
        let error = conn
            .validate_edit(&draft, &edited_yaml(&draft))
            .await
            .unwrap_err();
        assert_eq!(error.kind, kind);
        assert!(!error.message.contains("sensitive"));
        assert!(draft.yaml.contains("resourceVersion"));
    }
}

/// Only the explicitly UUID-owned local harness cluster; never default kubeconfig.
#[tokio::test]
#[ignore = "mutates synthetic owned-kind resources; coordinate with main agent"]
async fn owned_cluster_edit_journey() {
    fn owned() -> std::path::PathBuf {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let result = std::process::Command::new("python3")
            .arg(root.join("native/scripts/kithscope-test-cluster"))
            .arg("identity")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "Owned-cluster identity guard refused; no mutation authorized"
        );
        let identity: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert!(
            identity["endpoint"]
                .as_str()
                .unwrap()
                .starts_with("https://127.0.0.1:")
        );
        match std::env::var("KITHSCOPE_TEST_CLUSTER_PROFILE") {
            Ok(profile) if !profile.is_empty() => {
                root.join(format!("native/artifacts/test-cluster-{profile}"))
            }
            _ => root.join("native/artifacts/test-cluster"),
        }
    }
    async fn reviewed(
        conn: &Connection,
        draft: &editing::EditDraft,
        value: &Value,
    ) -> editing::EditPreview {
        owned(); // Includes full config hash, node UUID/container and kube-system UID.
        conn.validate_edit(draft, &serde_saphyr::to_string(value).unwrap())
            .await
            .unwrap()
    }
    async fn apply(conn: &Connection, preview: &editing::EditPreview) -> Detail {
        owned();
        conn.apply_edit(preview).await.unwrap()
    }
    let state = owned();
    let config: Value =
        serde_saphyr::from_str(&std::fs::read_to_string(state.join("editor.kubeconfig")).unwrap())
            .unwrap();
    let context = config["current-context"].as_str().unwrap();
    let conn = Connection::load(state.join("editor.kubeconfig"), context, 53)
        .await
        .unwrap();
    let inspector = Connection::load(state.join("inspector.kubeconfig"), context, 54)
        .await
        .unwrap();
    let _permit = conn.requests.acquire().await.unwrap();
    let pod: Pod = Api::namespaced(conn.client.clone(), "kithscope-lab")
        .get("same-name")
        .await
        .unwrap();
    drop(_permit);
    let target = Target {
        stamp: conn.stamp(1),
        kind: Kind::Pods,
        namespace: "kithscope-lab".into(),
        name: "same-name".into(),
        uid: pod.uid().unwrap(),
    };
    let draft = conn.prepare_edit(&target).await.unwrap();
    let original: Value = serde_saphyr::from_str(&draft.yaml).unwrap();
    let mut edited = original.clone();
    let marker = format!("verified-{}", std::process::id());
    edited["metadata"]["annotations"]["kithscope.test/editor"] = json!(marker);
    let review = reviewed(&conn, &draft, &edited).await;
    let stale_review = review.clone();
    let result = apply(&conn, &review).await;
    assert_eq!(
        result
            .object
            .metadata()
            .annotations
            .as_ref()
            .unwrap()
            .get("kithscope.test/editor"),
        Some(&marker)
    );
    owned();
    assert_eq!(
        conn.apply_edit(&stale_review).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
    let mut denied_target = target.clone();
    denied_target.stamp = inspector.stamp(1);
    let denied = inspector.prepare_edit(&denied_target).await.unwrap();
    let mut denied_value: Value = serde_saphyr::from_str(&denied.yaml).unwrap();
    denied_value["metadata"]["annotations"]["kithscope.test/denied"] = json!("must-not-write");
    owned();
    assert_eq!(
        inspector
            .validate_edit(&denied, &serde_saphyr::to_string(&denied_value).unwrap())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Forbidden
    );
    let restore = conn.prepare_edit(&target).await.unwrap();
    let mut restored: Value = serde_saphyr::from_str(&restore.yaml).unwrap();
    match original["metadata"].get("annotations") {
        Some(annotations) => {
            restored["metadata"]["annotations"] = annotations.clone();
        }
        None => {
            restored["metadata"]
                .as_object_mut()
                .unwrap()
                .remove("annotations");
        }
    }
    let restore_review = reviewed(&conn, &restore, &restored).await;
    apply(&conn, &restore_review).await;
    let immutable = conn.prepare_edit(&target).await.unwrap();
    let mut immutable_value: Value = serde_saphyr::from_str(&immutable.yaml).unwrap();
    immutable_value["spec"]["restartPolicy"] = json!("Never");
    owned();
    assert_eq!(
        conn.validate_edit(
            &immutable,
            &serde_saphyr::to_string(&immutable_value).unwrap()
        )
        .await
        .unwrap_err()
        .kind,
        ErrorKind::Validation
    );
    let deployment: Deployment = Api::namespaced(conn.client.clone(), "kithscope-lab")
        .get("healthy")
        .await
        .unwrap();
    let target = Target {
        stamp: conn.stamp(2),
        kind: Kind::Deployments,
        namespace: "kithscope-lab".into(),
        name: "healthy".into(),
        uid: deployment.uid().unwrap(),
    };
    let draft = conn.prepare_edit(&target).await.unwrap();
    let mut value: Value = serde_saphyr::from_str(&draft.yaml).unwrap();
    let previous = value["spec"].get("minReadySeconds").cloned();
    value["spec"]["minReadySeconds"] = json!(if previous == Some(json!(1)) { 2 } else { 1 });
    let review = reviewed(&conn, &draft, &value).await;
    let result = apply(&conn, &review).await;
    let Object::Deployment(updated) = result.object else {
        panic!("Deployment expected")
    };
    assert_eq!(
        updated.spec.as_ref().unwrap().min_ready_seconds,
        Some(value["spec"]["minReadySeconds"].as_i64().unwrap() as i32)
    );
    // Deployment controller status legitimately changes resourceVersion after spec updates.
    // Observe stabilization before taking the explicit restoration draft; never rebase a preview.
    let mut previous_version = String::new();
    let mut stable = false;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let latest: Deployment = Api::namespaced(conn.client.clone(), "kithscope-lab")
            .get("healthy")
            .await
            .unwrap();
        let current = latest.metadata.resource_version.unwrap();
        if current == previous_version
            && latest.status.and_then(|s| s.observed_generation) == latest.metadata.generation
        {
            stable = true;
            break;
        }
        previous_version = current;
    }
    assert!(
        stable,
        "controller did not stabilize; restoration must use a fresh explicit draft"
    );
    owned();
    let draft = conn.prepare_edit(&target).await.unwrap();
    let mut value: Value = serde_saphyr::from_str(&draft.yaml).unwrap();
    if let Some(previous) = previous {
        value["spec"]["minReadySeconds"] = previous;
    } else {
        value["spec"]
            .as_object_mut()
            .unwrap()
            .remove("minReadySeconds");
    }
    let review = reviewed(&conn, &draft, &value).await;
    apply(&conn, &review).await;
    println!(
        "owned edit journey: Pod metadata/update+restore; strict server dry-run; Deployment spec/update+restore; stale conflict; readonly denial; immutable rejection: PASS"
    );
}

#[tokio::test]
async fn race_after_apply_preflight_returns_conflict_without_retry_and_obsolete_connection_cannot_apply()
 {
    let real_puts = Arc::new(AtomicUsize::new(0));
    let observed = real_puts.clone();
    let conn = fake(move |request| {
        if request.method() == http::Method::PUT
            && !request.uri().query().unwrap().contains("dryRun=All")
        {
            observed.fetch_add(1, Ordering::SeqCst);
            return (409, serde_json::to_vec(&failure(409)).unwrap());
        }
        json_response(edit_fixture())
    });
    let draft = conn.prepare_edit(&target(&conn, "uid")).await.unwrap();
    let preview = conn
        .validate_edit(&draft, &edited_yaml(&draft))
        .await
        .unwrap();
    assert_eq!(
        conn.apply_edit(&preview).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(real_puts.load(Ordering::SeqCst), 1);
    let mut obsolete = conn.clone();
    obsolete.epoch += 1;
    assert_eq!(
        obsolete.apply_edit(&preview).await.unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert_eq!(real_puts.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn cancellation_during_validation_preflight_sends_no_update() {
    let gets = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let observed_gets = gets.clone();
    let observed_writes = writes.clone();
    let conn = fake_async(move |request| {
        let gets = observed_gets.clone();
        let writes = observed_writes.clone();
        async move {
            if request.method() == http::Method::GET {
                if gets.fetch_add(1, Ordering::SeqCst) > 0 {
                    std::future::pending::<()>().await;
                }
            } else {
                writes.fetch_add(1, Ordering::SeqCst);
            }
            json_response(edit_fixture())
        }
    });
    let draft = conn.prepare_edit(&target(&conn, "uid")).await.unwrap();
    let text = edited_yaml(&draft);
    let task = tokio::spawn(async move { conn.validate_edit(&draft, &text).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while gets.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn factual_detail_yaml_preserves_unknown_server_fields_for_both_supported_kinds() {
    for (kind, resource, route) in [
        (
            Kind::Pods,
            json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"failing","namespace":"test","uid":"uid","resourceVersion":"opaque-rv"},"spec":{"containers":[{"name":"main","image":"fixture"}]}}),
            "/api/v1/namespaces/test/pods/failing",
        ),
        (
            Kind::Deployments,
            json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"failing","namespace":"test","uid":"uid","resourceVersion":"opaque-rv"},"spec":{"selector":{"matchLabels":{"app":"fixture"}},"template":{"metadata":{"labels":{"app":"fixture"}},"spec":{"containers":[{"name":"main","image":"fixture"}]}}}}),
            "/apis/apps/v1/namespaces/test/deployments/failing",
        ),
    ] {
        let mut original = resource;
        original["newServerRoot"] = json!({"enabled":true,"version":37});
        original["metadata"]["newServerMetadata"] = json!("preserved-metadata");
        original["spec"]["newServerConfiguration"] = json!(["future", "configuration"]);
        original["status"] = json!({"newServerObservation":{"state":"observed"}});
        let response = original.clone();
        let conn = fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            assert_eq!(request.uri().path(), route);
            json_response(response.clone())
        });
        let mut target = target(&conn, "uid");
        target.kind = kind;
        let detail = conn.detail(&target).await.unwrap();
        assert_eq!(detail.stamp, target.stamp);
        assert_eq!(detail.object.metadata().uid.as_deref(), Some("uid"));
        let factual: Value = serde_saphyr::from_str(&detail.yaml).unwrap();
        assert_eq!(
            factual, original,
            "factual YAML must preserve original raw fields independently of typed model support"
        );
        assert_eq!(conn.requests.available_permits(), 4);
    }
}

#[tokio::test(start_paused = true)]
async fn normal_watch_eof_subscription_refreshes_retained_cache_without_offline_and_cancels_delay()
{
    let lists = Arc::new(AtomicUsize::new(0));
    let watches = Arc::new(AtomicUsize::new(0));
    let first_eof = Arc::new(tokio::sync::Notify::new());
    let second_eof = Arc::new(tokio::sync::Notify::new());
    let relist_entered = Arc::new(tokio::sync::Notify::new());
    let release_relist = Arc::new(tokio::sync::Notify::new());
    let observed_lists = lists.clone();
    let observed_watches = watches.clone();
    let release_first = first_eof.clone();
    let release_second = second_eof.clone();
    let entered = relist_entered.clone();
    let release = release_relist.clone();
    let conn = fake_async(move |request| {
        let lists = observed_lists.clone();
        let watches = observed_watches.clone();
        let first = release_first.clone();
        let second = release_second.clone();
        let entered = entered.clone();
        let release = release.clone();
        async move {
            if request.uri().query().unwrap_or("").contains("watch=true") {
                match watches.fetch_add(1, Ordering::SeqCst) {
                    0 => first.notified().await,
                    1 => second.notified().await,
                    _ => std::future::pending::<()>().await,
                }
                return (200, Vec::new());
            }
            let index = lists.fetch_add(1, Ordering::SeqCst);
            if index > 0 {
                entered.notify_one();
                release.notified().await;
            }
            let mut items = vec![pod("same", "uid")];
            if index > 0 {
                items.push(pod("new", "new-uid"));
            }
            json_response(list(items, None))
        }
    });
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 9);
    let initial =
        snapshot_where(&mut subscription, |snapshot| snapshot.state == State::Ready).await;
    assert_eq!(initial.objects.len(), 1);
    first_eof.notify_one();
    subscription.receiver.changed().await.unwrap();
    let refreshing = subscription.receiver.borrow_and_update().clone();
    assert_eq!(
        refreshing.state,
        State::Loading,
        "clean EOF must publish refreshing rather than Stale/Degraded/Offline"
    );
    assert!(
        Arc::ptr_eq(&refreshing.objects, &initial.objects),
        "normal EOF retains the exact previous complete snapshot"
    );
    assert_eq!(lists.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_millis(999)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        lists.load(Ordering::SeqCst),
        1,
        "healthy empty watches cannot cause an immediate busy relist loop"
    );
    tokio::time::advance(Duration::from_millis(1)).await;
    relist_entered.notified().await;
    let during_relist = subscription.receiver.borrow().clone();
    assert_eq!(during_relist.state, State::Loading);
    assert!(Arc::ptr_eq(&during_relist.objects, &initial.objects));
    release_relist.notify_one();
    let recovered =
        snapshot_where(&mut subscription, |snapshot| snapshot.state == State::Ready).await;
    assert_eq!(recovered.objects.len(), 2);
    assert!(!Arc::ptr_eq(&recovered.objects, &initial.objects));
    second_eof.notify_one();
    subscription.receiver.changed().await.unwrap();
    let next_refresh = subscription.receiver.borrow_and_update().clone();
    assert_eq!(next_refresh.state, State::Loading);
    assert!(Arc::ptr_eq(&next_refresh.objects, &recovered.objects));
    let abort = subscription.task.abort_handle();
    drop(subscription);
    tokio::task::yield_now().await;
    assert!(
        abort.is_finished(),
        "dropping during healthy EOF delay cancels promptly"
    );
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(
        lists.load(Ordering::SeqCst),
        2,
        "cancellation prevents the delayed next relist"
    );
    assert_eq!(conn.requests.available_permits(), 4);
}

#[tokio::test]
async fn related_pods_match_controller_uids_and_report_incomplete_namespace_results() {
    let conn = fake(|request| {
        let path = request.uri().path();
        if path.ends_with("/deployments/actual") {
            return json_response(
                json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"actual","namespace":"test","uid":"deployment-uid"}}),
            );
        }
        assert!(
            request
                .uri()
                .query()
                .unwrap_or_default()
                .contains("limit=128")
        );
        if path.ends_with("/replicasets") {
            json_response(
                json!({"apiVersion":"apps/v1","kind":"ReplicaSetList","metadata":{"continue":"more-sets"},"items":[
                    {"metadata":{"name":"unrelated-name","namespace":"test","uid":"owned-set-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"actual","uid":"deployment-uid","controller":true}]}},
                    {"metadata":{"name":"actual-similar","namespace":"test","uid":"wrong-set-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"actual","uid":"replacement-deployment-uid","controller":true}]}}
                ]}),
            )
        } else {
            assert!(path.ends_with("/pods"));
            json_response(
                json!({"apiVersion":"v1","kind":"PodList","metadata":{},"items":[
                    {"metadata":{"name":"owned","namespace":"test","uid":"owned-pod","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"unrelated-name","uid":"owned-set-uid","controller":true}]}},
                    {"metadata":{"name":"actual-similar","namespace":"test","uid":"wrong-pod","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"unrelated-name","uid":"wrong-set-uid","controller":true}]}},
                    {"metadata":{"name":"wrong-namespace","namespace":"other","uid":"other-pod","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"unrelated-name","uid":"owned-set-uid","controller":true}]}}
                ]}),
            )
        }
    });
    let mut resource = target(&conn, "deployment-uid");
    resource.kind = Kind::Deployments;
    resource.name = "actual".into();
    let related = conn.related_pods(&resource).await.unwrap();
    assert_eq!(related.stamp, resource.stamp);
    assert!(related.limited);
    assert_eq!(related.items.len(), 1);
    assert_eq!(related.items[0].metadata.uid.as_deref(), Some("owned-pod"));
}

#[tokio::test]
async fn related_lookup_refuses_a_replacement_deployment_before_listing_children() {
    let conn = fake(|request| {
        assert!(request.uri().path().ends_with("/deployments/actual"));
        json_response(
            json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"actual","namespace":"test","uid":"new-uid"}}),
        )
    });
    let mut resource = target(&conn, "original-uid");
    resource.kind = Kind::Deployments;
    resource.name = "actual".into();
    assert_eq!(
        conn.related_pods(&resource).await.unwrap_err().kind,
        ErrorKind::Replaced
    );
}

#[tokio::test]
async fn related_lookup_enforces_its_scan_bound_even_when_a_server_ignores_limit() {
    let conn = fake(|request| {
        let path = request.uri().path();
        if path.ends_with("/deployments/actual") {
            json_response(
                json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"actual","namespace":"test","uid":"deployment-uid"}}),
            )
        } else if path.ends_with("/replicasets") {
            json_response(
                json!({"apiVersion":"apps/v1","kind":"ReplicaSetList","metadata":{},"items":[{"metadata":{"name":"set","namespace":"test","uid":"set-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"actual","uid":"deployment-uid","controller":true}]}}]}),
            )
        } else {
            assert!(path.ends_with("/pods"));
            let items:Vec<_>=(0..129).map(|i|json!({"metadata":{"name":format!("pod-{i}"),"namespace":"test","uid":format!("pod-uid-{i}"),"ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"set","uid":"set-uid","controller":true}]}})).collect();
            json_response(json!({"apiVersion":"v1","kind":"PodList","metadata":{},"items":items}))
        }
    });
    let mut resource = target(&conn, "deployment-uid");
    resource.kind = Kind::Deployments;
    resource.name = "actual".into();
    let related = conn.related_pods(&resource).await.unwrap();
    assert!(related.limited);
    assert_eq!(related.items.len(), 128);
    assert!(
        !related
            .items
            .iter()
            .any(|pod| pod.metadata.name.as_deref() == Some("pod-128"))
    );
}

#[tokio::test]
async fn public_loader_rejects_ambiguous_selected_names() {
    for field in ["contexts", "clusters", "users"] {
        let fixture = ConfigFixture::new(json!({"token":"fixture-only"}));
        let mut config: Value =
            serde_json::from_slice(&std::fs::read(fixture.file()).unwrap()).unwrap();
        let entries = config[field].as_array_mut().unwrap();
        entries.push(entries[0].clone());
        std::fs::write(fixture.file(), serde_json::to_vec(&config).unwrap()).unwrap();
        let result = Connection::load(fixture.file(), "chosen", 1).await;
        assert!(
            matches!(
                result,
                Err(Error {
                    kind: ErrorKind::Configuration,
                    ..
                })
            ),
            "ambiguous {field} must not construct a transport"
        );
    }
}

#[tokio::test]
async fn namespace_pagination_rejects_changed_resource_version_without_partial_names() {
    let conn = fake(|request| {
        let second = request
            .uri()
            .query()
            .unwrap_or("")
            .contains("continue=next");
        json_response(
            json!({"kind":"NamespaceList","apiVersion":"v1","metadata":{"resourceVersion":if second {"changed"}else{"first"},"continue":if second {""}else{"next"}},"items":[{"metadata":{"name":if second {"new"}else{"old"}}}]}),
        )
    });
    let result = conn.namespaces(41).await;
    assert!(
        result.names.is_empty(),
        "mixed snapshots must never become namespace choices"
    );
    assert_eq!(result.error.unwrap().kind, ErrorKind::Offline);
}

#[tokio::test]
async fn events_reject_foreign_uid_even_when_server_ignores_field_selector() {
    let conn = fake(|_| {
        json_response(
            json!({"kind":"EventList","apiVersion":"v1","metadata":{"resourceVersion":"events-rv"},"items":[{"metadata":{"name":"wrong","namespace":"test"},"involvedObject":{"uid":"replacement","namespace":"test","name":"failing"}}]}),
        )
    });
    assert!(
        conn.events(&target(&conn, "original"))
            .await
            .unwrap()
            .events
            .is_empty()
    );
}

#[tokio::test]
async fn cancelled_file_loader_keeps_slot_until_actual_system_work_finishes() {
    static SLOTS: Semaphore = Semaphore::const_new(1);
    let (started, receive_started) = tokio::sync::oneshot::channel();
    let (release, wait_release) = std::sync::mpsc::channel::<()>();
    let first = tokio::spawn(file_work(&SLOTS, move || {
        let _ = started.send(());
        let _ = wait_release.recv();
        Ok(())
    }));
    tokio::time::timeout(Duration::from_secs(3), receive_started)
        .await
        .unwrap()
        .unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert_eq!(
        SLOTS.available_permits(),
        0,
        "aborting the receiver must not release an in-flight file worker slot"
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let second = tokio::spawn(file_work(&SLOTS, move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), second)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(SLOTS.available_permits(), 1);
}

#[tokio::test(start_paused = true)]
async fn completed_watch_renews_from_opaque_bookmark_and_recovers_expired_cursor() {
    let lists = Arc::new(AtomicUsize::new(0));
    let watches = Arc::new(AtomicUsize::new(0));
    let observed = lists.clone();
    let conn = fake_async(move |request| {
        let lists = observed.clone();
        let watches = watches.clone();
        async move {
            let query = request.uri().query().unwrap_or("");
            if query.contains("watch=true") {
                match watches.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        tokio::time::sleep(Duration::from_secs(25)).await;
                        json_response(
                            json!({"type":"BOOKMARK","object":{"apiVersion":"v1","kind":"Pod","metadata":{"resourceVersion":"opaque-next"}}}),
                        )
                    }
                    1 => {
                        assert_eq!(lists.load(Ordering::SeqCst), 1);
                        assert!(query.contains("resourceVersion=opaque-next"));
                        json_response(json!({"type":"ERROR","object":failure(410)}))
                    }
                    _ => std::future::pending().await,
                }
            } else {
                let uid = if lists.fetch_add(1, Ordering::SeqCst) == 0 {
                    "old"
                } else {
                    "new"
                };
                json_response(list(vec![pod("same", uid)], None))
            }
        }
    });
    let mut sub = conn.subscribe(Kind::Pods, vec![], 1);
    loop {
        sub.receiver.changed().await.unwrap();
        let snapshot = sub.receiver.borrow_and_update();
        if snapshot.state == State::Ready
            && snapshot
                .objects
                .first()
                .and_then(|o| o.metadata().uid.as_deref())
                == Some("new")
        {
            break;
        }
    }
    assert_eq!(lists.load(Ordering::SeqCst), 2);
}
