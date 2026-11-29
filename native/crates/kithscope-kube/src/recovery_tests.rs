//! Real adapter run/cycle tests under paused Tokio time; no network or kubeconfig.
use super::*;
use http_body_util::BodyExt;
use kube::client::{Body, DynBody};
use serde_json::json;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::time::Instant;

struct Reply {
    status: u16,
    header: Option<String>,
    body: Vec<u8>,
    pending: bool,
    pending_body: bool,
    failed_body: bool,
}
fn rate(body_seconds: Option<u32>, header: Option<&str>) -> Reply {
    Reply {status:429,header:header.map(str::to_owned),body:serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","code":429,"status":"Failure","message":"private-status-text","details":{"retryAfterSeconds":body_seconds.unwrap_or(0)}})).unwrap(),pending:false,pending_body:false,failed_body:false}
}
fn success() -> Reply {
    Reply {status:200,header:None,body:serde_json::to_vec(&json!({"kind":"PodList","apiVersion":"v1","metadata":{"resourceVersion":"opaque-recovered"},"items":[{"metadata":{"name":"recovered","namespace":"test","uid":"new-uid"},"spec":{"containers":[]}}]})).unwrap(),pending:false,pending_body:false,failed_body:false}
}
struct PendingGuard(Arc<AtomicUsize>);
impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
async fn quiet_body(guard: Option<PendingGuard>) -> Box<DynBody> {
    let first = Body::from(Vec::new())
        .frame()
        .await
        .into_iter()
        .map(|frame| frame.map_err(|error| -> tower::BoxError { Box::new(error) }));
    Box::new(http_body_util::StreamBody::new(
        stream::iter(first)
            .chain(stream::once(async move {
                let _guard = guard;
                std::future::pending().await
            }))
            .boxed(),
    ))
}
async fn failed_body() -> Box<DynBody> {
    let first = Body::empty()
        .frame()
        .await
        .into_iter()
        .map(|frame| frame.map_err(|error| -> tower::BoxError { Box::new(error) }));
    Box::new(http_body_util::StreamBody::new(stream::iter(first).chain(
        stream::once(std::future::ready(Err(Box::new(std::io::Error::other(
            "private-transport-error",
        )) as tower::BoxError))),
    )))
}
fn fixture(
    handler: impl Fn(&http::Request<Body>) -> Reply + Send + Sync + 'static,
    cancelled: Arc<AtomicUsize>,
) -> Connection {
    let handler = Arc::new(handler);
    let service = tower::service_fn(move |request: http::Request<Body>| {
        let reply = handler(&request);
        let watch = request.uri().query().unwrap_or("").contains("watch=true");
        let cancelled = cancelled.clone();
        async move {
            if reply.pending {
                let _guard = PendingGuard(cancelled.clone());
                std::future::pending::<()>().await;
            }
            let body: Box<DynBody> = if reply.failed_body {
                failed_body().await
            } else if reply.pending_body {
                quiet_body(Some(PendingGuard(cancelled))).await
            } else if watch && reply.status == 200 {
                quiet_body(None).await
            } else {
                Box::new(
                    Body::from(reply.body).map_err(|error| -> tower::BoxError { Box::new(error) }),
                )
            };
            let mut response = http::Response::builder().status(reply.status);
            if let Some(header) = reply.header {
                response = response.header(http::header::RETRY_AFTER, header);
            }
            retry::response(response.body(body).unwrap()).await
        }
    });
    let layer = tower::util::MapResponseLayer::new(|response: http::Response<_>| {
        response_budget(response, false)
    });
    let client = kube::client::ClientBuilder::new(service, "default")
        .with_layer(&layer)
        .build();
    Connection {
        client: client.clone(),
        log_client: client,
        id: "paused-fake".into(),
        context: "fake".into(),
        endpoint: "fake.invalid".into(),
        shell: None,
        epoch: 7,
        requests: Arc::new(Semaphore::new(4)),
        subscriptions: Arc::new(Semaphore::new(4)),
        log_streams: Arc::new(Semaphore::new(4)),
        budget: Default::default(),
    }
}
async fn turns() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}
async fn next(subscription: &mut Subscription) -> Snapshot {
    subscription.receiver.changed().await.unwrap();
    subscription.receiver.borrow_and_update().clone()
}
fn stale_delay(snapshot: &Snapshot) -> Option<Duration> {
    let State::Stale(error) = &snapshot.state else {
        panic!("expected stale429 state: {:?}", snapshot.state)
    };
    assert_eq!(error.kind, ErrorKind::RateLimited);
    assert!(!error.message.contains("private-status-text"));
    error.retry_after
}
async fn advance_without_call(
    calls: &Arc<Mutex<Vec<Instant>>>,
    duration: Duration,
    expected: usize,
) {
    tokio::time::advance(duration).await;
    turns().await;
    assert_eq!(
        calls.lock().unwrap().len(),
        expected,
        "must not retry before server/backoff guidance"
    );
}

#[tokio::test(start_paused = true)]
async fn repeated_429_body_header_and_exponential_guidance_recover_subscription() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let conn = fixture(
        move |request| {
            if request.uri().query().unwrap_or("").contains("watch=true") {
                return success();
            }
            let mut calls = seen.lock().unwrap();
            calls.push(Instant::now());
            match calls.len() {
                1 => rate(Some(7), None),
                2 => rate(Some(2), Some("10")),
                3 => rate(None, None),
                _ => success(),
            }
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 23);
    assert_eq!(
        stale_delay(&next(&mut subscription).await),
        Some(Duration::from_secs(7))
    );
    advance_without_call(&calls, Duration::from_millis(6999), 1).await;
    tokio::time::advance(Duration::from_millis(251)).await;
    assert_eq!(
        stale_delay(&next(&mut subscription).await),
        Some(Duration::from_secs(10)),
        "HTTP Retry-After must not be discarded when body advice is shorter"
    );
    advance_without_call(&calls, Duration::from_millis(9999), 2).await;
    tokio::time::advance(Duration::from_millis(251)).await;
    let third = next(&mut subscription).await;
    assert!(stale_delay(&third).is_none_or(|delay| delay.is_zero()));
    advance_without_call(&calls, Duration::from_millis(3999), 3).await;
    tokio::time::advance(Duration::from_millis(251)).await;
    let recovered = next(&mut subscription).await;
    assert_eq!(recovered.state, State::Ready);
    assert_eq!(recovered.stamp, conn.stamp(23));
    assert_eq!(
        recovered.objects[0].metadata().uid.as_deref(),
        Some("new-uid")
    );
    let times = calls.lock().unwrap();
    assert_eq!(times.len(), 4);
    for (window, minimum) in times.windows(2).zip([7, 10, 4]) {
        let elapsed = window[1] - window[0];
        assert!(elapsed >= Duration::from_secs(minimum));
        assert!(elapsed <= Duration::from_millis(minimum * 1000 + 500));
    }
}
#[tokio::test(start_paused = true)]
async fn http_date_retry_after_is_request_specific_and_capped() {
    let header = "Fri, 01 Jan 2100 00:00:00 GMT".to_owned();
    let conn = fixture(
        move |_| rate(None, Some(&header)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 1);
    assert_eq!(
        stale_delay(&next(&mut subscription).await),
        Some(Duration::from_secs(60))
    );
}
#[tokio::test(start_paused = true)]
async fn dropping_during_retry_sleep_prevents_later_requests_and_releases_slot() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let conn = fixture(
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            rate(Some(50), None)
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 1);
    stale_delay(&next(&mut subscription).await);
    let abort = subscription.task.abort_handle();
    drop(subscription);
    turns().await;
    assert!(abort.is_finished());
    assert_eq!(conn.subscriptions.available_permits(), 4);
    tokio::time::advance(Duration::from_secs(500)).await;
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
#[tokio::test(start_paused = true)]
async fn pending_request_cancels_without_waiting_for_network_or_retry_timer() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let cancelled = Arc::new(AtomicUsize::new(0));
    let conn = fixture(
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            let mut reply = success();
            reply.pending = true;
            reply
        },
        cancelled.clone(),
    );
    let subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 1);
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(subscription);
    turns().await;
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(conn.requests.available_permits(), 4);
    assert_eq!(conn.subscriptions.available_permits(), 4);
}
#[tokio::test(start_paused = true)]
async fn replacement_epoch_recovers_without_retrying_or_publishing_old_scope() {
    let old_calls = Arc::new(AtomicUsize::new(0));
    let seen = old_calls.clone();
    let conn = fixture(
        move |request| {
            if request.uri().path().contains("/old/") {
                seen.fetch_add(1, Ordering::SeqCst);
                rate(Some(40), None)
            } else {
                success()
            }
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut old = conn.subscribe(Kind::Pods, vec!["old".into()], 4);
    let stale = next(&mut old).await;
    stale_delay(&stale);
    let mut retained = old.receiver.clone();
    drop(old);
    turns().await;
    let mut replacement = conn.clone();
    replacement.epoch = 8;
    let mut new = replacement.subscribe(Kind::Pods, vec!["new".into()], 5);
    let ready = next(&mut new).await;
    assert_eq!(ready.state, State::Ready);
    assert_eq!(ready.stamp, replacement.stamp(5));
    assert_ne!(ready.stamp, stale.stamp);
    tokio::time::advance(Duration::from_secs(100)).await;
    turns().await;
    assert_eq!(old_calls.load(Ordering::SeqCst), 1);
    assert!(retained.changed().await.is_err());
    assert_eq!(retained.borrow().stamp, stale.stamp);
}
#[tokio::test(start_paused = true)]
async fn malformed_rate_limit_response_remains_actionable_without_private_text() {
    let conn = fixture(
        |_| Reply {
            status: 429,
            header: Some("not-a-valid-date-private-header".into()),
            body: b"private-malformed-body".to_vec(),
            pending: false,
            pending_body: false,
            failed_body: false,
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec![], 1);
    let snapshot = next(&mut subscription).await;
    assert!(stale_delay(&snapshot).is_none_or(|delay| delay.is_zero()));
    let State::Stale(error) = snapshot.state else {
        unreachable!()
    };
    assert!(!error.message.contains("private-"));
}

#[tokio::test(start_paused = true)]
async fn huge_header_integer_and_longer_body_guidance_do_not_retry_early() {
    for (body, header, expected) in [
        (Some(12), "3", 12),
        (
            Some(1),
            "999999999999999999999999999999999999999999999999999999",
            60,
        ),
    ] {
        let conn = fixture(
            move |_| rate(body, Some(header)),
            Arc::new(AtomicUsize::new(0)),
        );
        let mut subscription = conn.subscribe(Kind::Pods, vec![], 1);
        assert_eq!(
            stale_delay(&next(&mut subscription).await),
            Some(Duration::from_secs(expected))
        );
    }
}
#[tokio::test(start_paused = true)]
async fn rate_limited_watch_and_relist_keep_last_uid_until_complete_recovery() {
    let lists = Arc::new(AtomicUsize::new(0));
    let watches = Arc::new(AtomicUsize::new(0));
    let list_count = lists.clone();
    let watch_count = watches.clone();
    let conn = fixture(
        move |request| {
            if request.uri().query().unwrap_or("").contains("watch=true") {
                return if watch_count.fetch_add(1, Ordering::SeqCst) == 0 {
                    rate(Some(2), Some("5"))
                } else {
                    success()
                };
            }
            match list_count.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    let mut reply = success();
                    let mut value: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
                    value["items"][0]["metadata"]["uid"] = json!("old-uid");
                    reply.body = serde_json::to_vec(&value).unwrap();
                    reply
                }
                1 => rate(Some(6), None),
                _ => success(),
            }
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 41);
    let mut limited = next(&mut subscription).await;
    while !matches!(limited.state, State::Stale(_)) {
        limited = next(&mut subscription).await;
    }
    assert_eq!(stale_delay(&limited), Some(Duration::from_secs(5)));
    assert_eq!(
        limited.objects[0].metadata().uid.as_deref(),
        Some("old-uid")
    );
    tokio::time::advance(Duration::from_millis(5250)).await;
    let relist = next(&mut subscription).await;
    assert_eq!(stale_delay(&relist), Some(Duration::from_secs(6)));
    assert_eq!(relist.objects[0].metadata().uid.as_deref(), Some("old-uid"));
    tokio::time::advance(Duration::from_millis(6250)).await;
    let recovered = next(&mut subscription).await;
    assert_eq!(recovered.state, State::Ready);
    assert_eq!(recovered.objects.len(), 1);
    assert_eq!(
        recovered.objects[0].metadata().uid.as_deref(),
        Some("new-uid")
    );
    assert_eq!(recovered.stamp, conn.stamp(41));
}
#[tokio::test(start_paused = true)]
async fn oversized_429_body_is_bounded_without_losing_valid_header_guidance() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let conn = fixture(
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            Reply {
                status: 429,
                header: Some("5".into()),
                body: vec![b'x'; MAX_RESPONSE_BYTES + 1],
                pending: false,
                pending_body: false,
                failed_body: false,
            }
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec![], 1);
    let snapshot = next(&mut subscription).await;
    assert_eq!(
        stale_delay(&snapshot),
        Some(Duration::from_secs(5)),
        "bounded rejection of the body must retain known429 header guidance"
    );
    tokio::time::advance(Duration::from_millis(4999)).await;
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
#[tokio::test(start_paused = true)]
async fn cancellation_drops_pending_429_body_and_releases_all_permits() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let cancelled = Arc::new(AtomicUsize::new(0));
    let conn = fixture(
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            let mut reply = rate(None, Some("60"));
            reply.pending_body = true;
            reply
        },
        cancelled.clone(),
    );
    let subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 3);
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(cancelled.load(Ordering::SeqCst), 0);
    assert_eq!(conn.requests.available_permits(), 3);
    assert!(matches!(
        subscription.receiver.borrow().state,
        State::Loading
    ));
    drop(subscription);
    turns().await;
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(conn.requests.available_permits(), 4);
    assert_eq!(conn.subscriptions.available_permits(), 4);
    tokio::time::advance(Duration::from_secs(500)).await;
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn one_shot_namespace_429_does_not_promise_or_schedule_automatic_retry() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let conn = fixture(
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            rate(None, Some("5"))
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let result = conn.namespaces(37).await;
    let error = result.error.expect("429 must be actionable");
    assert_eq!(error.kind, ErrorKind::RateLimited);
    assert_eq!(error.retry_after, Some(Duration::from_secs(5)));
    assert_eq!(result.stamp, conn.stamp(37));
    assert!(result.names.is_empty());
    tokio::time::advance(Duration::from_secs(500)).await;
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        !error.message.contains("Retrying"),
        "shared one-shot error must not promise an automatic retry: {}",
        error.message
    );
}

#[tokio::test(start_paused = true)]
async fn failed_429_body_keeps_valid_header_without_leaking_transport_text() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let conn = fixture(
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            let mut reply = rate(None, Some("9"));
            reply.failed_body = true;
            reply
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let mut subscription = conn.subscribe(Kind::Pods, vec![], 1);
    let snapshot = next(&mut subscription).await;
    assert_eq!(stale_delay(&snapshot), Some(Duration::from_secs(9)));
    let State::Stale(error) = snapshot.state else {
        unreachable!()
    };
    assert!(!error.message.contains("private-"));
    tokio::time::advance(Duration::from_millis(8999)).await;
    turns().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn complete_request_deadline_cancels_stalled_body_and_releases_permit() {
    let cancelled = Arc::new(AtomicUsize::new(0));
    let conn = fixture(
        |_| Reply {
            pending_body: true,
            ..success()
        },
        cancelled.clone(),
    );
    let clone = conn.clone();
    let task = tokio::spawn(async move { clone.namespaces(19).await });
    turns().await;
    tokio::time::advance(Duration::from_secs(41)).await;
    turns().await;
    assert!(
        task.is_finished(),
        "a stalled response body must have a complete request deadline"
    );
    let result = task.await.unwrap();
    assert!(result.error.unwrap().message.contains("timed out"));
    assert_eq!(result.stamp, conn.stamp(19));
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(conn.requests.available_permits(), 4);
}

#[tokio::test(start_paused = true)]
async fn watch_denial_polls_complete_lists_without_retrying_forbidden_watch() {
    let watches = Arc::new(AtomicUsize::new(0));
    let lists = Arc::new(AtomicUsize::new(0));
    let watch_count = watches.clone();
    let list_count = lists.clone();
    let conn = fixture(
        move |request| {
            if request.uri().query().unwrap_or("").contains("watch=true") {
                watch_count.fetch_add(1, Ordering::SeqCst);
                Reply {
                    status: 403,
                    body: serde_json::to_vec(
                        &json!({"kind":"Status","apiVersion":"v1","code":403,"reason":"Forbidden"}),
                    )
                    .unwrap(),
                    ..success()
                }
            } else {
                list_count.fetch_add(1, Ordering::SeqCst);
                success()
            }
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 51);
    turns().await;
    assert!(matches!(
        subscription.receiver.borrow().state,
        State::Degraded(_)
    ));
    tokio::time::advance(Duration::from_millis(15_300)).await;
    turns().await;
    assert_eq!(lists.load(Ordering::SeqCst), 2);
    assert_eq!(
        watches.load(Ordering::SeqCst),
        1,
        "an authoritative watch denial requires explicit scope/connection restart before retry"
    );
    assert!(matches!(
        subscription.receiver.borrow().state,
        State::Degraded(_)
    ));
    assert_eq!(subscription.receiver.borrow().objects.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn quiet_watch_lifetime_deadline_retains_rows_then_relists() {
    let lists = Arc::new(AtomicUsize::new(0));
    let list_count = lists.clone();
    let conn = fixture(
        move |request| {
            if !request.uri().query().unwrap_or("").contains("watch=true") {
                list_count.fetch_add(1, Ordering::SeqCst);
            }
            success()
        },
        Arc::new(AtomicUsize::new(0)),
    );
    let subscription = conn.subscribe(Kind::Pods, vec!["test".into()], 52);
    turns().await;
    assert!(matches!(subscription.receiver.borrow().state, State::Ready));
    tokio::time::advance(Duration::from_secs(35)).await;
    turns().await;
    assert!(matches!(
        subscription.receiver.borrow().state,
        State::Stale(Error {
            kind: ErrorKind::Timeout,
            ..
        })
    ));
    assert_eq!(subscription.receiver.borrow().objects.len(), 1);
    tokio::time::advance(Duration::from_millis(1300)).await;
    turns().await;
    assert_eq!(lists.load(Ordering::SeqCst), 2);
    assert!(matches!(subscription.receiver.borrow().state, State::Ready));
}

#[tokio::test(start_paused = true)]
async fn stalled_429_body_keeps_header_guidance_after_bounded_status_read() {
    let cancelled = Arc::new(AtomicUsize::new(0));
    let conn = fixture(
        |_| Reply {
            pending_body: true,
            ..rate(None, Some("60"))
        },
        cancelled.clone(),
    );
    let task = tokio::spawn(async move { conn.namespaces(1).await });
    turns().await;
    tokio::time::advance(Duration::from_secs(6)).await;
    turns().await;
    assert!(
        task.is_finished(),
        "a stalled429 body must not hide its valid header until the whole request times out"
    );
    let error = task.await.unwrap().error.unwrap();
    assert_eq!(error.kind, ErrorKind::RateLimited);
    assert_eq!(error.retry_after, Some(Duration::from_secs(60)));
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn log_setup_deadline_releases_stream_slot_without_publishing_connected() {
    let cancelled = Arc::new(AtomicUsize::new(0));
    let conn = fixture(
        |request| {
            if request.uri().path().ends_with("/log") {
                Reply {
                    pending: true,
                    ..success()
                }
            } else {
                Reply { body:serde_json::to_vec(&json!({"kind":"Pod","apiVersion":"v1","metadata":{"name":"failing","namespace":"test","uid":"original"},"spec":{"containers":[{"name":"main","image":"fixture"}]}})).unwrap(), ..success() }
            }
        },
        cancelled.clone(),
    );
    let target = Target {
        stamp: conn.stamp(1),
        kind: Kind::Pods,
        namespace: "test".into(),
        name: "failing".into(),
        uid: "original".into(),
    };
    let mut logs = conn.logs(target, "main".into(), false);
    turns().await;
    assert!(logs.receiver.try_recv().is_err());
    tokio::time::advance(Duration::from_secs(41)).await;
    turns().await;
    assert!(matches!(
        logs.receiver.try_recv(),
        Ok(LogMessage::Error(Error {
            kind: ErrorKind::Timeout,
            ..
        }))
    ));
    assert_eq!(conn.log_streams.available_permits(), 4);
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
}
