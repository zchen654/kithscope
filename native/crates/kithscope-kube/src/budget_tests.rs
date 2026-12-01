//! Per-connection watch and request budgets against an owned loopback API on
//! the real kube transport: list slots, sixteen watches, the background lane,
//! `limit=1` counts and the retained-object count. No kubeconfig or cluster.
use super::*;
use crate::dynamic::{ResourceEngine, ResourceQuery, ResourceState, ResourceType};
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::{Bytes, Frame};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

type Lists = dyn Fn(&str, &str) -> Value + Send + Sync;
struct Api {
    lists: Box<Lists>,
    /// While set, every list waits for one `release` permit.
    hold: AtomicBool,
    release: Semaphore,
    started: AtomicUsize,
    requests: Mutex<Vec<(String, String)>>,
    watches: Mutex<Vec<(String, mpsc::UnboundedSender<Bytes>)>>,
}
struct Fixture {
    connection: Connection,
    api: Arc<Api>,
    task: JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    fn lists_started(&self) -> usize {
        self.api.started.load(Ordering::SeqCst)
    }
    fn watches(&self) -> usize {
        self.api.watches.lock().unwrap().len()
    }
    /// One watch event to every open watch on `path`.
    fn event(&self, path: &str, kind: &str, object: Value) {
        let line = serde_json::to_vec(&json!({"type": kind, "object": object})).unwrap();
        for (watched, sender) in self.api.watches.lock().unwrap().iter() {
            if watched == path {
                let mut bytes = line.clone();
                bytes.push(b'\n');
                let _ = sender.send(Bytes::from(bytes));
            }
        }
    }
}
async fn fixture(lists: impl Fn(&str, &str) -> Value + Send + Sync + 'static) -> Fixture {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let api = Arc::new(Api {
        lists: Box::new(lists),
        hold: AtomicBool::new(false),
        release: Semaphore::new(0),
        started: AtomicUsize::new(0),
        requests: Mutex::new(Vec::new()),
        watches: Mutex::new(Vec::new()),
    });
    let served = api.clone();
    let task = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = connections.join_next(), if !connections.is_empty() => {},
                accepted = listener.accept() => {
                    let (socket, _) = accepted.unwrap();
                    let api = served.clone();
                    connections.spawn(async move {
                        let service = hyper::service::service_fn(move |request: http::Request<hyper::body::Incoming>| {
                            let api = api.clone();
                            async move { Ok::<_, Infallible>(respond(&api, request).await) }
                        });
                        let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), service).await;
                    });
                }
            }
        }
    });
    let mut config = Config::new(format!("http://{address}").parse().unwrap());
    config.default_retry = false;
    let client = configured_client(config, false, None).unwrap();
    Fixture {
        connection: Connection {
            client: client.clone(),
            log_client: client,
            id: "budget-loopback".into(),
            context: "budget-fixture".into(),
            endpoint: address.to_string().into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(MAX_REQUESTS)),
            subscriptions: Arc::new(Semaphore::new(MAX_SUBSCRIPTIONS)),
            log_streams: Arc::new(Semaphore::new(MAX_LOG_STREAMS)),
            budget: Default::default(),
        },
        api,
        task,
    }
}
async fn respond(
    api: &Api,
    request: http::Request<hyper::body::Incoming>,
) -> http::Response<BoxBody<Bytes, Infallible>> {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    let accept = request
        .headers()
        .get(http::header::ACCEPT)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    api.requests
        .lock()
        .unwrap()
        .push((format!("{path}?{query}"), accept));
    let response = http::Response::builder().header(http::header::CONTENT_TYPE, "application/json");
    if query.split('&').any(|part| part == "watch=true") {
        let (sender, receiver) = mpsc::unbounded_channel::<Bytes>();
        api.watches.lock().unwrap().push((path, sender));
        let frames = stream::unfold(receiver, |mut receiver| async move {
            let bytes = receiver.recv().await?;
            Some((Ok::<_, Infallible>(Frame::data(bytes)), receiver))
        });
        return response
            .body(BodyExt::boxed(StreamBody::new(frames)))
            .unwrap();
    }
    api.started.fetch_add(1, Ordering::SeqCst);
    if api.hold.load(Ordering::SeqCst) {
        api.release.acquire().await.unwrap().forget();
    }
    let body = serde_json::to_vec(&(api.lists)(&path, &query)).unwrap();
    response.body(Full::new(Bytes::from(body)).boxed()).unwrap()
}
fn pod(name: &str) -> Value {
    json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"test","uid":format!("{name}-uid"),"resourceVersion":"1"}})
}
fn list(kind: &str, items: Vec<Value>) -> Value {
    json!({"apiVersion":"v1","kind":kind,"metadata":{"resourceVersion":"1"},"items":items})
}
/// Pods, Deployments and ConfigMaps by path: two of each.
fn collections(path: &str, _query: &str) -> Value {
    let named = |kind: &str, api: &str, name: &str| json!({"apiVersion":api,"kind":kind,"metadata":{"name":name,"namespace":"test","uid":format!("{kind}-{name}"),"resourceVersion":"1"}});
    if path.ends_with("/deployments") {
        list(
            "DeploymentList",
            vec![
                named("Deployment", "apps/v1", "one"),
                named("Deployment", "apps/v1", "two"),
            ],
        )
    } else if path.ends_with("/configmaps") {
        list(
            "ConfigMapList",
            vec![
                named("ConfigMap", "v1", "one"),
                named("ConfigMap", "v1", "two"),
            ],
        )
    } else if path.ends_with("/secrets") {
        list(
            "SecretList",
            vec![named("Secret", "v1", "one"), named("Secret", "v1", "two")],
        )
    } else {
        list("PodList", vec![pod("one"), pod("two")])
    }
}
fn generic(plural: &str, kind: &str) -> ResourceType {
    ResourceType {
        version: "v1".into(),
        plural: plural.into(),
        kind: kind.into(),
        namespaced: true,
        verbs: ["get", "list", "watch"].map(str::to_owned).into(),
        ..Default::default()
    }
}
async fn until(label: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label}: deadline"));
}
fn legacy_ready(subscription: &Subscription) -> bool {
    subscription.receiver.borrow().state == State::Ready
}
fn generic_state(subscription: &crate::dynamic::ResourceSubscription) -> ResourceState {
    subscription.receiver.borrow().state.clone()
}

#[tokio::test]
async fn a_fourth_subscription_waits_for_a_list_slot_and_starts_when_one_frees() {
    let fixture = fixture(collections).await;
    fixture.api.hold.store(true, Ordering::SeqCst);
    let conn = &fixture.connection;
    let engine = ResourceEngine::new(conn.clone());
    let pods = conn.subscribe(Kind::Pods, vec!["test".into()], 1);
    let deployments = conn.subscribe(Kind::Deployments, vec!["test".into()], 1);
    let configmaps = engine
        .subscribe(
            generic("configmaps", "ConfigMap"),
            vec!["test".into()],
            ResourceQuery::default(),
            1,
        )
        .unwrap();
    let secrets = engine
        .subscribe(
            generic("secrets", "Secret"),
            vec!["test".into()],
            ResourceQuery::default(),
            1,
        )
        .unwrap();
    until("three lists start", || fixture.lists_started() == 3).await;
    // Interactive request permits are free: only list slots hold the fourth.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(fixture.lists_started(), 3, "the fourth list waits");
    assert_eq!(conn.requests.available_permits(), MAX_REQUESTS - 3);
    assert!(!legacy_ready(&pods) && !legacy_ready(&deployments));
    assert_eq!(pods.receiver.borrow().state, State::Loading);
    assert_eq!(deployments.receiver.borrow().state, State::Loading);
    assert!(matches!(generic_state(&configmaps), ResourceState::Loading));
    assert!(matches!(generic_state(&secrets), ResourceState::Loading));
    // One list completes and starts its watch; its slot goes to the fourth.
    fixture.api.release.add_permits(1);
    until("the fourth list starts", || fixture.lists_started() == 4).await;
    until("one watch started", || fixture.watches() == 1).await;
    fixture.api.release.add_permits(3);
    until("all four live", || {
        legacy_ready(&pods)
            && legacy_ready(&deployments)
            && matches!(generic_state(&configmaps), ResourceState::Ready)
            && matches!(generic_state(&secrets), ResourceState::Ready)
    })
    .await;
    assert_eq!(fixture.watches(), 4);
    assert_eq!(conn.budget.lists.available_permits(), MAX_CONCURRENT_LISTS);
}

#[tokio::test]
async fn a_cancelled_queued_or_listing_subscription_frees_its_list_slot() {
    let fixture = fixture(collections).await;
    fixture.api.hold.store(true, Ordering::SeqCst);
    let conn = &fixture.connection;
    let listing: Vec<_> = (0..3)
        .map(|_| conn.subscribe(Kind::Pods, vec!["test".into()], 1))
        .collect();
    until("three lists start", || fixture.lists_started() == 3).await;
    let queued = conn.subscribe(Kind::Deployments, vec!["test".into()], 1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(queued);
    drop(listing);
    until("slots return", || {
        conn.budget.lists.available_permits() == MAX_CONCURRENT_LISTS
    })
    .await;
    assert_eq!(fixture.lists_started(), 3, "the cancelled one never listed");
    fixture.api.hold.store(false, Ordering::SeqCst);
    let next = conn.subscribe(Kind::Pods, vec!["test".into()], 2);
    until("a new subscription lists at once", || legacy_ready(&next)).await;
}

#[tokio::test]
async fn sixteen_watches_run_per_connection_and_the_seventeenth_reports_capacity() {
    let fixture = fixture(collections).await;
    let conn = &fixture.connection;
    let mut live: Vec<_> = (0..MAX_SUBSCRIPTIONS)
        .map(|i| conn.subscribe(Kind::Pods, vec![format!("ns-{i}")], 1))
        .collect();
    until("sixteen live", || live.iter().all(legacy_ready)).await;
    until("sixteen watches", || fixture.watches() == MAX_SUBSCRIPTIONS).await;
    let extra = conn.subscribe(Kind::Deployments, vec!["test".into()], 1);
    until("capacity reported", || {
        matches!(extra.receiver.borrow().state, State::Capacity(_))
    })
    .await;
    let State::Capacity(error) = extra.receiver.borrow().state.clone() else {
        unreachable!()
    };
    assert!(error.message.contains("sixteen"), "{}", error.message);
    drop(extra);
    live.pop();
    let replacement = conn.subscribe(Kind::Deployments, vec!["test".into()], 1);
    until("a freed watch is reusable", || legacy_ready(&replacement)).await;
}

#[tokio::test]
async fn background_requests_use_their_own_permit_and_keep_identity() {
    let fixture = fixture(collections).await;
    let conn = &fixture.connection;
    let background = conn.background();
    assert_eq!(background.stamp(7), conn.stamp(7));
    assert_eq!(background.id, conn.id);
    assert_eq!(background.background().stamp(7), conn.stamp(7));
    let configmaps = generic("configmaps", "ConfigMap");
    // Every interactive permit is taken: the background lane still counts.
    let interactive = conn.requests.clone().acquire_many_owned(4).await.unwrap();
    let counted = tokio::time::timeout(
        Duration::from_secs(5),
        background.resource_count(&configmaps, Some("test")),
    )
    .await
    .expect("background does not wait for interactive permits")
    .unwrap();
    assert_eq!(counted, Some(2));
    // A busy background lane never delays interactive requests.
    let lane = conn
        .budget
        .background
        .clone()
        .acquire_owned()
        .await
        .unwrap();
    drop(interactive);
    let interactive = tokio::time::timeout(
        Duration::from_secs(5),
        conn.resource_count(&configmaps, Some("test")),
    )
    .await
    .expect("interactive does not wait for the background lane")
    .unwrap();
    assert_eq!(interactive, Some(2));
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            background.resource_count(&configmaps, Some("test")),
        )
        .await
        .is_err(),
        "the background lane has one permit"
    );
    drop(lane);
    assert_eq!(conn.requests.available_permits(), MAX_REQUESTS);
    assert_eq!(
        conn.budget.background.available_permits(),
        MAX_BACKGROUND_REQUESTS
    );
}

#[tokio::test]
async fn resource_count_reads_one_item_and_the_remaining_count() {
    let fixture = fixture(|path, _| {
        let namespace = path.split('/').nth(4).unwrap_or_default();
        let item = json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"one","namespace":namespace,"uid":"one"}});
        match namespace {
            "remaining" => {
                json!({"apiVersion":"meta.k8s.io/v1","kind":"PartialObjectMetadataList","metadata":{"continue":"next","remainingItemCount":41},"items":[{"metadata":item["metadata"]}]})
            }
            "unknown" => json!({"kind":"ConfigMapList","metadata":{"continue":"next"},"items":[item]}),
            "complete" => json!({"kind":"ConfigMapList","metadata":{},"items":[item]}),
            "empty" => json!({"kind":"ConfigMapList","metadata":{"continue":""},"items":null}),
            _ => {
                json!({"kind":"ConfigMapList","metadata":{},"items":[{"data":{"large":"x".repeat(MAX_COUNT_BYTES)}}]})
            }
        }
    })
    .await;
    let conn = &fixture.connection;
    let configmaps = generic("configmaps", "ConfigMap");
    let count = |namespace: &'static str| conn.resource_count(&configmaps, Some(namespace));
    assert_eq!(count("remaining").await.unwrap(), Some(42));
    assert_eq!(count("unknown").await.unwrap(), None);
    assert_eq!(count("complete").await.unwrap(), Some(1));
    assert_eq!(count("empty").await.unwrap(), Some(0));
    assert_eq!(
        count("oversized").await.unwrap_err().kind,
        ErrorKind::Capacity
    );
    let requests = fixture.api.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 5);
    assert!(
        requests
            .iter()
            .all(|(uri, accept)| uri.contains("/configmaps?") && uri.contains("limit=1")
                && accept == "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1,application/json;q=0.9"),
        "{requests:?}"
    );
    assert_eq!(conn.requests.available_permits(), MAX_REQUESTS);
    assert_eq!(conn.retained_objects(), 0, "counts retain nothing");
}

#[tokio::test]
async fn retained_objects_follow_live_snapshots_and_drop_with_their_subscription() {
    let fixture = fixture(collections).await;
    let conn = &fixture.connection;
    assert_eq!(conn.retained_objects(), 0);
    let pods = conn.subscribe(Kind::Pods, vec!["test".into()], 1);
    until("pods live", || legacy_ready(&pods)).await;
    assert_eq!(conn.retained_objects(), 2);
    until("pod watch", || fixture.watches() == 1).await;
    let path = "/api/v1/namespaces/test/pods";
    fixture.event(path, "ADDED", pod("three"));
    fixture.event(path, "ADDED", pod("four"));
    until("added objects counted", || conn.retained_objects() == 4).await;
    fixture.event(path, "DELETED", pod("one"));
    until("deleted object uncounted", || conn.retained_objects() == 3).await;
    let engine = ResourceEngine::new(conn.background());
    let configmaps = engine
        .subscribe(
            generic("configmaps", "ConfigMap"),
            vec!["test".into()],
            ResourceQuery::default(),
            1,
        )
        .unwrap();
    until("both kinds counted", || conn.retained_objects() == 5).await;
    // The same scope shares one lease: dropping one handle keeps the count.
    let shared = engine
        .subscribe(
            generic("configmaps", "ConfigMap"),
            vec!["test".into()],
            ResourceQuery::default(),
            1,
        )
        .unwrap();
    drop(shared);
    assert_eq!(conn.retained_objects(), 5);
    drop(pods);
    assert_eq!(conn.retained_objects(), 2, "released on drop, not later");
    drop(configmaps);
    assert_eq!(conn.retained_objects(), 0);
    // A late update from an aborted worker cannot count again.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(conn.retained_objects(), 0);
}
