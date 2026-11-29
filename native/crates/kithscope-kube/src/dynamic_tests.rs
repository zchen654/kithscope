use super::*;
use crate::dynamic::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
fn resource() -> ResourceType {
    ResourceType {
        group: "sample.io".into(),
        version: "v1".into(),
        plural: "widgets".into(),
        kind: "Widget".into(),
        namespaced: true,
        verbs: [
            "get", "list", "watch", "create", "update", "patch", "delete",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        ..Default::default()
    }
}
fn object(name: &str, uid: &str) -> Value {
    json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":name,"namespace":"test","uid":uid,"resourceVersion":"rv-opaque","annotations":{"kept":"factual"}},"spec":{"unknown":{"futureField":true}}})
}
fn list(items: Vec<Value>, token: Option<&str>) -> Value {
    json!({"apiVersion":"sample.io/v1","kind":"WidgetList","metadata":{"resourceVersion":"rv-opaque","continue":token},"items":items})
}
fn response(value: Value) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(&value).unwrap())
}
fn target(connection: &Connection) -> ResourceTarget {
    ResourceTarget {
        stamp: connection.stamp(42),
        resource: resource(),
        namespace: Some("test".into()),
        name: "one".into(),
        uid: "old".into(),
    }
}
#[tokio::test]
async fn partial_discovery_retains_crds_subresources_and_scope() {
    let connection = crate::tests::fake(|request| {
        match request.uri().path(){
        "/api"=>response(json!({"versions":["v1"]})),
        "/apis"=>response(json!({"groups":[{"name":"sample.io","preferredVersion":{"version":"v1"},"versions":[{"groupVersion":"sample.io/v1"},{"groupVersion":"sample.io/v2"}]}]})),
        "/api/v1"=>response(json!({"groupVersion":"v1","resources":[{"name":"nodes","kind":"Node","namespaced":false,"verbs":["get","list"]}]})),
        "/apis/sample.io/v1"=>response(json!({"groupVersion":"sample.io/v1","resources":[{"name":"widgets","kind":"Widget","namespaced":true,"verbs":["get","list","watch"]},{"name":"widgets/scale","kind":"Scale","namespaced":true,"verbs":["get","update"]}]})),
        _=>(403,serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403})).unwrap())}
    });
    let discovered = connection.discover_resources(4).await;
    assert_eq!(discovered.resources.len(), 2);
    assert_eq!(discovered.failures.len(), 1);
    assert_eq!(discovered.preferred_versions["sample.io"], "v1");
    let widget = discovered
        .resources
        .iter()
        .find(|r| r.kind == "Widget")
        .unwrap();
    assert!(widget.supports_subresource("scale", "update"));
    assert!(
        !discovered
            .resources
            .iter()
            .find(|r| r.kind == "Node")
            .unwrap()
            .namespaced
    );
}
#[tokio::test]
async fn generic_pagination_is_atomic_and_preserves_unknown_fields() {
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let connection = crate::tests::fake(move |request| {
        let n = observed.fetch_add(1, Ordering::SeqCst);
        assert!(request.uri().path().ends_with("/namespaces/test/widgets"));
        if n == 0 {
            response(list(vec![object("one", "old")], Some("next")))
        } else {
            assert!(request.uri().query().unwrap().contains("continue=next"));
            response(list(vec![object("two", "new")], None))
        }
    });
    let result = connection
        .resource_list(&resource(), Some("test"), &ResourceQuery::default(), 4)
        .await
        .unwrap();
    assert_eq!(result.objects.len(), 2);
    assert_eq!(result.resource_version, "rv-opaque");
    assert_eq!(result.objects[0]["spec"]["unknown"]["futureField"], true);
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}
#[tokio::test]
async fn generic_failed_page_never_returns_partial_rows() {
    let connection = crate::tests::fake(move |request| {
        if request.uri().query().unwrap_or("").contains("continue") {
            (403,serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403})).unwrap())
        } else {
            response(list(vec![object("one", "old")], Some("next")))
        }
    });
    assert_eq!(
        connection
            .resource_list(&resource(), Some("test"), &ResourceQuery::default(), 4)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Forbidden
    );
}
#[tokio::test]
async fn factual_detail_retains_unknown_fields_and_uid_replacement_is_rejected() {
    let connection = crate::tests::fake(|_| response(object("one", "old")));
    let value = connection.resource_get(&target(&connection)).await.unwrap();
    assert_eq!(value["metadata"]["annotations"]["kept"], "factual");
    assert_eq!(value["spec"]["unknown"]["futureField"], true);
    let mut replaced = target(&connection);
    replaced.uid = "new".into();
    assert_eq!(
        connection.resource_get(&replaced).await.unwrap_err().kind,
        ErrorKind::Replaced
    );
}
#[tokio::test]
async fn values_are_explicit_and_absent_from_shared_secret_snapshots() {
    let secret = json!({"apiVersion":"v1","kind":"Secret","metadata":{"name":"one","namespace":"test","uid":"old","resourceVersion":"rv","annotations":{"kubectl.kubernetes.io/last-applied-configuration":"private"}},"data":{"password":"c2VjcmV0"}});
    let connection = crate::tests::fake(move |request| {
        if request.uri().path().ends_with("/one") {
            response(secret.clone())
        } else {
            response(json!({"metadata":{"resourceVersion":"rv"},"items":[secret.clone()]}))
        }
    });
    let resource = ResourceType {
        version: "v1".into(),
        plural: "secrets".into(),
        kind: "Secret".into(),
        namespaced: true,
        ..Default::default()
    };
    let mut target = target(&connection);
    target.resource = resource.clone();
    let (inspection, keys) = connection.resource_inspection(&target).await.unwrap();
    assert_eq!(
        keys,
        vec![DataKey {
            name: "password".into(),
            source: "data".into(),
            bytes: Some(6)
        }]
    );
    let key_value = connection
        .resource_data_key(&target, &keys[0])
        .await
        .unwrap();
    assert_eq!(key_value.text, "secret");
    assert_eq!(key_value.encoding, "Decoded UTF-8");
    assert!(inspection.get("data").is_none());
    assert!(inspection["metadata"].get("annotations").is_none());
    assert!(!format!("{inspection:?}{keys:?}").contains("c2VjcmV0"));
    assert!(
        connection
            .resource_get(&target)
            .await
            .unwrap()
            .get("data")
            .is_none()
    );
    assert_eq!(
        connection
            .resource_values(&target, ValueAccess::ExplicitValues)
            .await
            .unwrap()["data"]["password"],
        "c2VjcmV0"
    );
    let list = connection
        .resource_list(&resource, Some("test"), &ResourceQuery::default(), 1)
        .await
        .unwrap();
    assert!(list.objects[0].get("data").is_none());
    assert!(list.objects[0]["metadata"].get("annotations").is_none());
}
#[tokio::test]
async fn data_keys_keep_sources_bytes_binary_and_original_uid() {
    let config = json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"one","namespace":"test","uid":"old","resourceVersion":"rv"},"data":{"app.conf":"héllo\nport=8080","bad":"unused"},"binaryData":{"archive":"AP8B"}});
    let connection = crate::tests::fake(move |request| {
        assert_eq!(request.method(), "GET");
        response(config.clone())
    });
    let mut original = target(&connection);
    original.resource = ResourceType {
        version: "v1".into(),
        plural: "configmaps".into(),
        kind: "ConfigMap".into(),
        namespaced: true,
        ..Default::default()
    };
    let (masked, keys) = connection.resource_inspection(&original).await.unwrap();
    assert!(masked.get("data").is_none());
    let text = keys.iter().find(|k| k.name == "app.conf").unwrap();
    assert_eq!(text.bytes, Some("héllo\nport=8080".len()));
    assert_eq!(text.path(), "/data/app.conf");
    let value = connection.resource_data_key(&original, text).await.unwrap();
    assert_eq!(value.text, "héllo\nport=8080");
    assert_eq!(value.encoding, "UTF-8");
    let binary = keys.iter().find(|k| k.name == "archive").unwrap();
    assert_eq!(binary.path(), "/binaryData/archive");
    assert_eq!(binary.bytes, Some(3));
    let value = connection
        .resource_data_key(&original, binary)
        .await
        .unwrap();
    assert_eq!(value.text, "AP8B");
    assert_eq!(value.encoding, "Base64 · binary content");
    assert_eq!(
        connection
            .resource_data_key(
                &original,
                &DataKey {
                    name: "gone".into(),
                    source: "data".into(),
                    bytes: None
                }
            )
            .await
            .err()
            .unwrap()
            .kind,
        ErrorKind::NotFound
    );
    original.uid = "replacement".into();
    assert_eq!(
        connection
            .resource_data_key(&original, text)
            .await
            .err()
            .unwrap()
            .kind,
        ErrorKind::Replaced
    );
    original.resource.group = "example.io".into();
    assert_eq!(
        connection
            .resource_data_key(&original, text)
            .await
            .err()
            .unwrap()
            .kind,
        ErrorKind::Validation
    );
}

#[tokio::test(start_paused = true)]
async fn shared_dynamic_watch_denial_polls_without_retrying_watch() {
    let watches = Arc::new(AtomicUsize::new(0));
    let lists = Arc::new(AtomicUsize::new(0));
    let w = watches.clone();
    let l = lists.clone();
    let connection = crate::tests::fake(move |request| {
        if request.uri().query().unwrap_or("").contains("watch=true") {
            w.fetch_add(1, Ordering::SeqCst);
            (403,serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403})).unwrap())
        } else {
            l.fetch_add(1, Ordering::SeqCst);
            response(list(vec![object("one", "old")], None))
        }
    });
    let engine = ResourceEngine::new(connection);
    let mut a = engine
        .subscribe(resource(), vec!["test".into()], ResourceQuery::default(), 1)
        .unwrap();
    let b = engine
        .subscribe(resource(), vec!["test".into()], ResourceQuery::default(), 1)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            a.receiver.changed().await.unwrap();
            if matches!(
                a.receiver.borrow_and_update().state,
                ResourceState::Degraded(_)
            ) {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(a.receiver.borrow_and_update().objects.len(), 1);
    assert_eq!(watches.load(Ordering::SeqCst), 1);
    assert_eq!(lists.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::time::advance(Duration::from_secs(16)).await;
    for _ in 0..100 {
        tokio::task::yield_now().await;
        if lists.load(Ordering::SeqCst) > 1 {
            break;
        }
    }
    assert_eq!(watches.load(Ordering::SeqCst), 1);
    assert!(lists.load(Ordering::SeqCst) > 1);
    drop(a);
    assert!(!b.receiver.has_changed().is_err());
    drop(b);
}
#[tokio::test]
async fn dynamic_failure_retains_watch_replacement_and_rejects_late_delete() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let connection = crate::tests::fake(move |request| {
        if request.uri().query().unwrap_or("").contains("watch=true") {
            let mut bytes = Vec::new();
            for (kind, value) in [
                ("MODIFIED", object("one", "new")),
                ("DELETED", object("one", "old")),
                (
                    "ERROR",
                    json!({"code":410,"message":"gone","reason":"Expired","status":"Failure"}),
                ),
            ] {
                bytes.extend(serde_json::to_vec(&json!({"type":kind,"object":value})).unwrap());
                bytes.push(b'\n');
            }
            (200, bytes)
        } else {
            let n = c.fetch_add(1, Ordering::SeqCst);
            if n > 0 {
                (500, Vec::new())
            } else {
                response(list(vec![object("one", "old")], None))
            }
        }
    });
    let engine = ResourceEngine::new(connection);
    let mut subscription = engine
        .subscribe(resource(), vec!["test".into()], ResourceQuery::default(), 1)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            subscription.receiver.changed().await.unwrap();
            let snapshot = subscription.receiver.borrow_and_update().clone();
            if matches!(snapshot.state, ResourceState::Stale(_)) {
                assert_eq!(snapshot.objects[0]["metadata"]["uid"], "new");
                break;
            }
        }
    })
    .await
    .unwrap();
}
#[tokio::test(start_paused = true)]
async fn healthy_dynamic_eof_refreshes_without_failure_backoff() {
    let lists = Arc::new(AtomicUsize::new(0));
    let l = lists.clone();
    let connection = crate::tests::fake_async(move |request| {
        let l = l.clone();
        async move {
            if request.uri().query().unwrap_or("").contains("watch=true") {
                tokio::time::sleep(Duration::from_secs(1)).await;
                (200, Vec::new())
            } else {
                l.fetch_add(1, Ordering::SeqCst);
                response(list(vec![object("one", "old")], None))
            }
        }
    });
    let engine = ResourceEngine::new(connection);
    let subscription = engine
        .subscribe(resource(), vec!["test".into()], ResourceQuery::default(), 1)
        .unwrap();
    for expected in 1..=8 {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if lists.load(Ordering::SeqCst) >= expected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("healthy renewal stays below two seconds without accumulating failure backoff");
        assert!(!matches!(
            subscription.receiver.borrow().state,
            ResourceState::Stale(_)
        ));
    }
}
#[test]
fn invalid_scope_and_unknown_values_are_not_coerced() {
    assert!(resource().validate_scope(Some("../bad")).is_err());
    let mut values = vec![object("z", "2"), object("a", "1")];
    super::dynamic::filter_sort(
        &mut values,
        &ResourceQuery {
            search: "a".into(),
            ..Default::default()
        },
    );
    assert_eq!(values.len(), 1);
}
#[test]
fn computed_column_and_age_sorts_keep_missing_last_and_break_ties_by_name() {
    let service = |name: &str, port: Option<u64>, created: &str| {
        let mut o = json!({"apiVersion":"v1","kind":"Service","metadata":{"name":name,"uid":name,"creationTimestamp":created},"spec":{}});
        if let Some(port) = port {
            o["spec"]["ports"] = json!([{ "port": port }]);
        }
        o
    };
    let names = |values: &[Value]| {
        values
            .iter()
            .map(|v| v["metadata"]["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let all = vec![
        service("web", Some(8080), "2026-11-01T00:00:00Z"),
        service("none", None, "2026-11-03T00:00:00Z"),
        service("api", Some(443), "2026-11-02T00:00:00Z"),
        service("db", Some(443), "2026-10-01T00:00:00Z"),
    ];
    for (sort, descending, expected) in [
        ("ports", false, ["api", "db", "web", "none"]),
        ("ports", true, ["web", "db", "api", "none"]),
        ("age", false, ["none", "api", "web", "db"]),
        ("age", true, ["db", "web", "api", "none"]),
    ] {
        let query = ResourceQuery {
            sort: sort.into(),
            descending,
            ..Default::default()
        };
        let mut values = all.clone();
        super::dynamic::filter_sort(&mut values, &query);
        assert_eq!(names(&values), expected, "{sort} descending={descending}");
    }
}

#[tokio::test]
async fn scoped_watch_rejects_foreign_namespace_without_publishing_it() {
    let connection = crate::tests::fake(|request| {
        if request.uri().query().unwrap_or("").contains("watch=true") {
            let mut foreign = object("two", "foreign");
            foreign["metadata"]["namespace"] = json!("other");
            let mut body = serde_json::to_vec(&json!({"type":"ADDED","object":foreign})).unwrap();
            body.push(b'\n');
            (200, body)
        } else {
            response(list(vec![object("one", "old")], None))
        }
    });
    let engine = ResourceEngine::new(connection);
    let mut subscription = engine
        .subscribe(resource(), vec!["test".into()], ResourceQuery::default(), 1)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            subscription.receiver.changed().await.unwrap();
            let snapshot = subscription.receiver.borrow_and_update();
            if matches!(snapshot.state, ResourceState::Failed(_)) {
                assert_eq!(snapshot.objects.len(), 1);
                assert_eq!(snapshot.objects[0]["metadata"]["namespace"], "test");
                break;
            }
        }
    })
    .await
    .unwrap();
}
