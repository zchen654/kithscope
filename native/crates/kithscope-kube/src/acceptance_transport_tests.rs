//! Acceptance regressions use an owned loopback HTTP server and the real kube
//! client transport. No kubeconfig, credentials, helpers or cluster are consulted.
use super::*;
use crate::{
    dynamic::ResourceType,
    operations::{Mutation, MutationOutcome},
};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone)]
struct Request {
    method: http::Method,
    path: String,
    query: String,
    body: Value,
}
struct Fixture {
    connection: Connection,
    requests: Arc<Mutex<Vec<Request>>>,
    task: JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn fixture(handler: impl Fn(&Request) -> (u16, Value) + Send + Sync + 'static) -> Fixture {
    fixture_bytes(move |request| {
        let (status, value) = handler(request);
        (status, serde_json::to_vec(&value).unwrap())
    })
    .await
}
async fn fixture_bytes(
    handler: impl Fn(&Request) -> (u16, Vec<u8>) + Send + Sync + 'static,
) -> Fixture {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = connections.join_next(), if !connections.is_empty() => {},
                accepted = listener.accept() => {
                    let (socket, _) = accepted.unwrap();
                    let handler = handler.clone();
                    let captured = captured.clone();
                    connections.spawn(async move {
                        let service = hyper::service::service_fn(move |request: http::Request<hyper::body::Incoming>| {
                            let handler = handler.clone();
                            let captured = captured.clone();
                            async move {
                                let (parts, body) = request.into_parts();
                                let bytes = body.collect().await.unwrap().to_bytes();
                                let record = Request {
                                    method: parts.method,
                                    path: parts.uri.path().to_owned(),
                                    query: parts.uri.query().unwrap_or_default().to_owned(),
                                    body: if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() },
                                };
                                captured.lock().unwrap().push(record.clone());
                                let (status, value) = handler(&record);
                                Ok::<_, Infallible>(http::Response::builder().status(status)
                                    .header(http::header::CONTENT_TYPE, "application/json")
                                    .body(Full::new(Bytes::from(value))).unwrap())
                            }
                        });
                        let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), service).await;
                    });
                }
            }
        }
    });
    let mut config = Config::new(format!("http://{address}").parse().unwrap());
    config.default_retry = false; // Match explicitly prepared production transports.
    let client = configured_client(config, false, None).unwrap();
    Fixture {
        connection: Connection {
            client: client.clone(),
            log_client: client,
            id: "acceptance-loopback".into(),
            context: "acceptance-fixture".into(),
            endpoint: address.to_string().into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        },
        requests,
        task,
    }
}
fn create() -> Mutation {
    Mutation::Create {
        resource: ResourceType {
            version: "v1".into(),
            plural: "configmaps".into(),
            kind: "ConfigMap".into(),
            namespaced: true,
            verbs: ["create".to_owned()].into(),
            ..Default::default()
        },
        namespace: Some("acceptance".into()),
        object: json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"one","namespace":"acceptance"},"data":{"sample":"reviewed"}}),
    }
}

fn history_pod(uid: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"pod","namespace":"acceptance","uid":uid},"spec":{"containers":[{"name":"main"}]}})).unwrap()
}
fn history_target(connection: &Connection) -> Target {
    Target {
        stamp: connection.stamp(4),
        kind: Kind::Pods,
        namespace: "acceptance".into(),
        name: "pod".into(),
        uid: "original-uid".into(),
    }
}

#[tokio::test]
async fn http_log_history_requests_use_exact_time_or_lookback_without_tail_or_follow() {
    let fixture = fixture_bytes(|request| {
        (200, if request.path.ends_with("/log") { b"2026-11-12T08:00:00.100Z INFO before\n2026-11-12T08:00:00.123Z INFO exact\n2026-11-12T08:00:00.999Z INFO after\n".to_vec() } else { history_pod("original-uid") })
    }).await;
    for (window, previous) in [
        (LogWindow::Live, false),
        (
            LogWindow::LiveFrom("2026-11-12T08:00:00.123Z".into()),
            false,
        ),
        (
            LogWindow::ResumeFrom("2026-11-12T08:00:00.123Z".into()),
            false,
        ),
        (LogWindow::Recent(300), false),
        (
            LogWindow::Since("2026-11-12T16:00:00.123+08:00".into()),
            true,
        ),
    ] {
        let mut stream = fixture.connection.logs_with_window(
            history_target(&fixture.connection),
            "main".into(),
            previous,
            window.clone(),
        );
        let mut lines = 0;
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(message) = stream.receiver.recv().await {
                match message {
                    LogMessage::Line { .. } => lines += 1,
                    LogMessage::Error(error) => panic!("{error:?}"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            lines,
            if matches!(
                window,
                LogWindow::Since(_) | LogWindow::LiveFrom(_) | LogWindow::ResumeFrom(_)
            ) {
                2
            } else {
                3
            }
        );
        let requests = fixture.requests.lock().unwrap();
        let record = requests
            .iter()
            .rev()
            .find(|request| request.path.ends_with("/log"))
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://fixture/?{}", record.query)).unwrap();
        let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query.get("container").map(String::as_str), Some("main"));
        assert_eq!(query.get("timestamps").map(String::as_str), Some("true"));
        match window {
            LogWindow::Live => {
                assert_eq!(query.get("tailLines").map(String::as_str), Some("1000"));
                assert_eq!(query.get("follow").map(String::as_str), Some("true"));
                assert!(!query.contains_key("sinceTime") && !query.contains_key("sinceSeconds"));
            }
            // A continued live stream follows from the floored second
            // and drops lines before the exact time; a resumed one catches
            // up at most Live's tail.
            LogWindow::LiveFrom(_) | LogWindow::ResumeFrom(_) => {
                assert_eq!(query.get("follow").map(String::as_str), Some("true"));
                let actual = query
                    .get("sinceTime")
                    .unwrap()
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap();
                assert_eq!(actual.to_rfc3339(), "2026-11-12T08:00:00+00:00");
                assert!(!query.contains_key("limitBytes"));
                assert_eq!(
                    query.get("tailLines").map(String::as_str),
                    matches!(window, LogWindow::ResumeFrom(_)).then_some("1000")
                );
            }
            LogWindow::Recent(_) => {
                assert_eq!(query.get("sinceSeconds").map(String::as_str), Some("300"));
                assert!(!query.contains_key("sinceTime"));
            }
            LogWindow::Since(_) => {
                let actual = query
                    .get("sinceTime")
                    .unwrap()
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap();
                assert_eq!(actual.to_rfc3339(), "2026-11-12T08:00:00+00:00");
                assert!(!query.contains_key("sinceSeconds"));
                assert_eq!(query.get("previous").map(String::as_str), Some("true"));
            }
        }
        if !matches!(
            window,
            LogWindow::Live | LogWindow::LiveFrom(_) | LogWindow::ResumeFrom(_)
        ) {
            assert!(!query.contains_key("tailLines"));
            assert_ne!(query.get("follow").map(String::as_str), Some("true"));
            assert_eq!(
                query.get("limitBytes"),
                Some(&MAX_HISTORY_BYTES.to_string())
            );
        }
    }
    assert!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.path.ends_with("/pod"))
            .count()
            >= 6,
        "UID checked before and after opening every request"
    );
}

#[tokio::test]
async fn http_history_still_has_a_client_limit_when_server_ignores_limit_bytes() {
    let fixture = fixture_bytes(|request| {
        (
            200,
            if request.path.ends_with("/log") {
                vec![b'x'; MAX_HISTORY_BYTES + 8192]
            } else {
                history_pod("original-uid")
            },
        )
    })
    .await;
    let mut stream = fixture.connection.logs_with_window(
        history_target(&fixture.connection),
        "main".into(),
        false,
        LogWindow::Recent(300),
    );
    let mut limited = false;
    let mut ended = false;
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(message) = stream.receiver.recv().await {
            match message {
                LogMessage::HistoryLimit => limited = true,
                LogMessage::End => ended = true,
                LogMessage::Error(error) => panic!("{error:?}"),
                LogMessage::Line { text, truncated } => {
                    assert!(text.len() < 70 * 1024);
                    assert!(truncated);
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(limited && ended);
}

#[tokio::test]
async fn http_history_uid_replacement_before_publication_rejects_every_log_byte() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let fixture = fixture_bytes(move |request| {
        (
            200,
            if request.path.ends_with("/log") {
                b"wrong pod secret\n".to_vec()
            } else {
                history_pod(if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    "original-uid"
                } else {
                    "replacement-uid"
                })
            },
        )
    })
    .await;
    let mut stream = fixture.connection.logs_with_window(
        history_target(&fixture.connection),
        "main".into(),
        false,
        LogWindow::Recent(300),
    );
    let mut replaced = false;
    while let Some(message) = stream.receiver.recv().await {
        match message {
            LogMessage::Error(error) => {
                assert_eq!(error.kind, ErrorKind::Replaced);
                replaced = true;
            }
            _ => panic!("Replacement must not publish Connected or any bytes: {message:?}"),
        }
    }
    assert!(replaced);
}

#[tokio::test]
async fn http_reviewed_create_is_single_attempt_across_concurrent_clones_and_observation() {
    let fixture = fixture(|request| {
        assert!(request.path.starts_with("/api/v1/namespaces/acceptance/configmaps"));
        (200, json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"one","namespace":"acceptance","uid":"created","resourceVersion":"rv"}}))
    }).await;
    let preview = fixture
        .connection
        .preview_mutation(create(), 7)
        .await
        .unwrap();
    let cloned = preview.clone();
    let (a, b) = tokio::join!(
        fixture.connection.apply_mutation(&preview),
        fixture.connection.apply_mutation(&cloned)
    );
    assert_eq!(
        [&a, &b]
            .into_iter()
            .filter(|result| matches!(result, Ok(MutationOutcome::Accepted { .. })))
            .count(),
        1
    );
    assert_eq!(
        [&a, &b]
            .into_iter()
            .filter(|result| matches!(result, Err(error) if error.kind == ErrorKind::Validation))
            .count(),
        1
    );
    fixture.connection.observe_mutation(&preview).await.unwrap();
    assert!(fixture.connection.apply_mutation(&preview).await.is_err());
    let requests = fixture.requests.lock().unwrap();
    let posts: Vec<_> = requests
        .iter()
        .filter(|r| r.method == http::Method::POST)
        .collect();
    assert_eq!(posts.len(), 2, "exactly one dry run and one real write");
    assert!(posts[0].query.contains("dryRun=All"));
    assert!(posts[1].query.is_empty());
    assert_eq!(posts[0].body, posts[1].body);
}

#[tokio::test]
async fn http_unknown_mutation_outcome_cannot_replay_the_reviewed_write() {
    let writes = Arc::new(AtomicUsize::new(0));
    let counted = writes.clone();
    let fixture = fixture(move |request| {
        if request.method == http::Method::POST && request.query.is_empty() {
            counted.fetch_add(1, Ordering::SeqCst);
            (504, json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Timeout","code":504}))
        } else { (200, json!({})) }
    }).await;
    let preview = fixture
        .connection
        .preview_mutation(create(), 8)
        .await
        .unwrap();
    let cloned = preview.clone();
    assert!(matches!(
        fixture.connection.apply_mutation(&preview).await.unwrap(),
        MutationOutcome::Unknown { .. }
    ));
    assert!(fixture.connection.apply_mutation(&cloned).await.is_err());
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn http_forward_resolves_large_workloads_while_workload_pods_count_only_owned_pods() {
    use crate::sessions::{PortChoice, SessionResource};
    for owned in [8, 9] {
        let fixture = fixture(move |request| {
            let value = if request.path.ends_with("/statefulsets/one") {
                json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"name":"one","namespace":"acceptance","uid":"workload"},"spec":{"selector":{"matchLabels":{"app":"fixture"}}}})
            } else {
                assert!(request.path.ends_with("/pods"));
                // Include a final same-selector Pod controlled by another workload.
                let pods: Vec<_> = (0..=owned).map(|i| json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":format!("p{i}"),"namespace":"acceptance","uid":format!("uid{i}"),"labels":{"app":"fixture"},"ownerReferences":[{"apiVersion":"apps/v1","kind":"StatefulSet","name":"one","uid":if i<owned {"workload"} else {"unrelated"},"controller":true}]},"spec":{"containers":[{"name":"main","image":"fixture","ports":[{"name":"web","containerPort":8080}]}]},"status":{"phase":"Running"}})).collect();
                json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"opaque"},"items":pods})
            };
            (200, value)
        }).await;
        let origin = SessionResource {
            stamp: fixture.connection.stamp(2),
            api_version: "apps/v1".into(),
            kind: "StatefulSet".into(),
            namespace: "acceptance".into(),
            name: "one".into(),
            uid: "workload".into(),
        };
        let pods = fixture
            .connection
            .resolve_workload_pods(&origin)
            .await
            .unwrap();
        assert_eq!(pods.len(), owned);
        assert!(pods.iter().all(|pod| pod.uid != format!("uid{owned}")));
        let resolved = fixture
            .connection
            .resolve_forward(origin, PortChoice::Name("web".into()))
            .await
            .unwrap();
        assert_eq!(resolved.pod.target.uid, "uid0");
        assert_eq!(resolved.port, 8080);
    }
}

#[tokio::test]
async fn http_metrics_without_resource_version_preserve_zero_missing_and_incarnation_checks() {
    use crate::metrics::{MetricState, metric_matches_resource};
    let fixture = fixture(|request| {
        let node = request.path.ends_with("/nodes");
        // The response is observed after a whole-second boundary. A client clock
        // captured before its request must not call this fresh sample stale.
        if !node { std::thread::sleep(std::time::Duration::from_millis(1100)); }
        let now = chrono::Utc::now().to_rfc3339();
        let usage = json!({"cpu":"0","memory":"0"});
        let item = if node {
            json!({"metadata":{"name":"node","uid":"old"},"timestamp":now,"window":"30s","usage":usage})
        } else {
            json!({"metadata":{"name":"one","namespace":"acceptance"},"timestamp":now,"window":"30s","containers":[{"name":"main","usage":{"cpu":"0"}}]})
        };
        (200,json!({"apiVersion":"metrics.k8s.io/v1beta1","kind":if node {"NodeMetricsList"} else {"PodMetricsList"},"metadata":{},"items":[item]}))
    }).await;
    let pods = fixture
        .connection
        .metrics(false, Some("acceptance"), 3, 120)
        .await;
    assert_eq!(pods.state, MetricState::Available);
    assert_eq!(pods.resources[0].usage.cpu_cores, Some(0.));
    assert_eq!(pods.resources[0].usage.memory_bytes, None);
    let nodes = fixture.connection.metrics(true, None, 3, 120).await;
    assert_eq!(nodes.state, MetricState::Available);
    assert_eq!(nodes.resources[0].usage.memory_bytes, Some(0.));
    let metadata: ObjectMeta = serde_json::from_value(
        json!({"name":"node","uid":"new","creationTimestamp":"2026-11-07T00:00:30Z"}),
    )
    .unwrap();
    assert!(!metric_matches_resource(&nodes.resources[0], &metadata));
    let mut sample = nodes.resources[0].clone();
    sample.uid = None;
    sample.timestamp = Some("2026-11-07T00:00:40Z".into());
    assert!(!metric_matches_resource(&sample, &metadata));
    sample.timestamp = Some("2026-11-07T00:01:10Z".into());
    assert!(metric_matches_resource(&sample, &metadata));
}

#[tokio::test]
async fn http_delete_preview_body_dry_run_preserves_object_until_explicit_apply() {
    use crate::dynamic::{ResourceTarget, ValueAccess};
    let state = Arc::new(Mutex::new(Some(
        json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"one","namespace":"acceptance","uid":"original","resourceVersion":"opaque-rv"},"data":{"sample":"reviewed"}}),
    )));
    let stored = state.clone();
    let deleted = Arc::new(AtomicUsize::new(0));
    let counted = deleted.clone();
    let fixture=fixture(move|request|{
        assert_eq!(request.path,"/api/v1/namespaces/acceptance/configmaps/one");
        let mut object=stored.lock().unwrap();
        if request.method==http::Method::GET {
            return match &*object{Some(value)=>(200,value.clone()),None=>(404,json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"NotFound","code":404}))};
        }
        assert_eq!(request.method,http::Method::DELETE);
        assert_eq!(request.body["preconditions"],json!({"uid":"original","resourceVersion":"opaque-rv"}));
        // Match Kubernetes DeleteResource: a supplied DeleteOptions BODY is
        // decoded instead of query parameters, so query-only dryRun is unsafe.
        // https://github.com/kubernetes/apiserver/blob/v0.37.0/pkg/endpoints/handlers/delete.go#L78-L118
        if request.body["dryRun"]!=json!(["All"]) {object.take();counted.fetch_add(1,Ordering::SeqCst);}
        (200,json!({"apiVersion":"v1","kind":"Status","status":"Success"}))
    }).await;
    let resource = ResourceType {
        version: "v1".into(),
        plural: "configmaps".into(),
        kind: "ConfigMap".into(),
        namespaced: true,
        verbs: ["get".into(), "delete".into()].into(),
        ..Default::default()
    };
    let target = ResourceTarget {
        stamp: fixture.connection.stamp(1),
        resource,
        namespace: Some("acceptance".into()),
        name: "one".into(),
        uid: "original".into(),
    };
    let preview = fixture
        .connection
        .preview_mutation(
            Mutation::Delete {
                target: target.clone(),
                grace_seconds: Some(5),
                foreground: false,
            },
            1,
        )
        .await
        .unwrap();
    assert_eq!(
        deleted.load(Ordering::SeqCst),
        0,
        "review/dry-run must not delete the resource"
    );
    assert_eq!(
        fixture.connection.resource_get(&target).await.unwrap()["metadata"]["uid"],
        "original"
    );
    assert!(
        preview.review_request(ValueAccess::ExplicitValues)["body"]
            .get("dryRun")
            .is_none(),
        "the reviewed actual write must not remain a dry run"
    );
    assert!(matches!(
        fixture.connection.apply_mutation(&preview).await.unwrap(),
        MutationOutcome::Accepted { .. }
    ));
    assert_eq!(deleted.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture
            .connection
            .resource_get(&target)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    let records = fixture.requests.lock().unwrap();
    let deletes: Vec<_> = records
        .iter()
        .filter(|record| record.method == http::Method::DELETE)
        .collect();
    assert_eq!(deletes.len(), 2);
    assert!(deletes[0].query.contains("dryRun=All"));
    assert_eq!(deletes[0].body["dryRun"], json!(["All"]));
    assert!(deletes[1].query.is_empty());
    assert!(deletes[1].body.get("dryRun").is_none());
}
