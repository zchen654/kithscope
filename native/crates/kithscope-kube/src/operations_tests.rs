//! Request-boundary tests for review/commit invariants, independent of the implementation author.
use super::*;
use crate::{
    dynamic::{ResourceTarget, ResourceType},
    operations::*,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Clone, Debug)]
struct RequestRecord {
    method: http::Method,
    path: String,
    query: String,
    body: Value,
}
fn response(value: Value) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(&value).unwrap())
}
fn failure(code: u16) -> (u16, Vec<u8>) {
    (code,serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Synthetic","message":"secret-must-not-escape","code":code})).unwrap())
}
fn resource(kind: &str) -> ResourceType {
    let (group, plural, namespaced) = match kind {
        "Node" => ("", "nodes", false),
        "Pod" => ("", "pods", true),
        _ => ("sample.io", "widgets", true),
    };
    ResourceType {
        group: group.into(),
        version: "v1".into(),
        plural: plural.into(),
        kind: kind.into(),
        namespaced,
        verbs: [
            "get", "list", "watch", "create", "update", "patch", "delete",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        ..Default::default()
    }
}
fn target(connection: &Connection, kind: &str) -> ResourceTarget {
    ResourceTarget {
        stamp: connection.stamp(11),
        resource: resource(kind),
        namespace: (kind != "Node").then(|| "test".into()),
        name: if kind == "Node" { "node" } else { "one" }.into(),
        uid: if kind == "Node" {
            "node-uid"
        } else {
            "one-uid"
        }
        .into(),
    }
}
fn object(kind: &str) -> Value {
    let mut value = json!({"apiVersion":if kind=="Widget" {"sample.io/v1"}else{"v1"},"kind":kind,"metadata":{"name":if kind=="Node" {"node"}else{"one"},"uid":if kind=="Node" {"node-uid"}else{"one-uid"},"resourceVersion":"opaque-rv"},"spec":{"unchanged":{"future":true}},"status":{"factual":true}});
    if kind != "Node" {
        value["metadata"]["namespace"] = json!("test");
    }
    value
}
fn harness(
    handler: impl Fn(&RequestRecord) -> (u16, Vec<u8>) + Send + Sync + 'static,
) -> (Connection, Arc<Mutex<Vec<RequestRecord>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let handler = Arc::new(handler);
    let connection = crate::tests::fake_async(move |request| {
        let captured = captured.clone();
        let handler = handler.clone();
        async move {
            let (parts, body) = request.into_parts();
            let bytes = body.collect().await.unwrap().to_bytes();
            let record = RequestRecord {
                method: parts.method,
                path: parts.uri.path().into(),
                query: parts.uri.query().unwrap_or("").into(),
                body: if bytes.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&bytes).unwrap()
                },
            };
            captured.lock().unwrap().push(record.clone());
            handler(&record)
        }
    });
    (connection, requests)
}
#[tokio::test]
async fn create_preview_locks_exact_request_and_observation_despite_public_summary_tampering() {
    let (connection, requests) = harness(|request| {
        if request.method == http::Method::GET {
            assert!(request.path.ends_with("/intended"));
        }
        response(
            json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"intended","namespace":"test","uid":"created","resourceVersion":"rv"}}),
        )
    });
    let body = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"intended","namespace":"test"},"spec":{"future":true}});
    let mut preview = connection
        .preview_mutation(
            Mutation::Create {
                resource: resource("Widget"),
                namespace: Some("test".into()),
                object: body.clone(),
            },
            11,
        )
        .await
        .unwrap();
    preview.name = "unreviewed".into();
    preview.namespace = Some("other".into());
    preview.kind = "Other".into();
    preview.stamp = connection.stamp(999);
    preview.after = Some(json!({"wrong":true}));
    let outcome = connection.apply_mutation(&preview).await.unwrap();
    assert!(matches!(outcome,MutationOutcome::Accepted {stamp,..} if stamp.generation==11));
    connection.observe_mutation(&preview).await.unwrap();
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[0].query.contains("dryRun=All"));
    assert!(requests[0].query.contains("fieldValidation=Strict"));
    assert!(requests[1].query.is_empty());
    assert_eq!(requests[0].body, body);
    assert_eq!(requests[1].body, body);
    assert!(requests[0].path.ends_with("/namespaces/test/widgets"));
}
#[tokio::test]
async fn patch_preview_tests_uid_and_opaque_version_and_preserves_unknown_fields() {
    let (connection, requests) = harness(|request| {
        if request.method == http::Method::GET {
            response(object("Widget"))
        } else {
            response(json!({}))
        }
    });
    let preview = connection
        .preview_mutation(
            Mutation::MergePatch {
                target: target(&connection, "Widget"),
                patch: json!({"spec":{"new":"reviewed"}}),
            },
            11,
        )
        .await
        .unwrap();
    connection.apply_mutation(&preview).await.unwrap();
    let requests = requests.lock().unwrap();
    let writes: Vec<_> = requests
        .iter()
        .filter(|r| r.method == http::Method::PATCH)
        .collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].body, writes[1].body);
    let body = &writes[0].body;
    assert_eq!(
        body[0],
        json!({"op":"test","path":"/metadata/uid","value":"one-uid"})
    );
    assert_eq!(
        body[1],
        json!({"op":"test","path":"/metadata/resourceVersion","value":"opaque-rv"})
    );
    assert_eq!(body[2]["value"]["spec"]["unchanged"]["future"], true);
    assert_eq!(body[2]["value"]["spec"]["new"], "reviewed");
    assert_eq!(body[2]["value"]["status"], object("Widget")["status"]);
}
#[tokio::test]
async fn delete_preconditions_and_preflight_conflicts_never_send_an_unreviewed_write() {
    for replacement in [false, true] {
        let changed = Arc::new(Mutex::new(false));
        let server = changed.clone();
        let (connection, requests) = harness(move |request| {
            if request.method == http::Method::GET {
                let mut value = object("Widget");
                if *server.lock().unwrap() {
                    value["metadata"][if replacement {
                        "uid"
                    } else {
                        "resourceVersion"
                    }] = json!("changed");
                }
                response(value)
            } else {
                response(json!({}))
            }
        });
        let preview = connection
            .preview_mutation(
                Mutation::Delete {
                    target: target(&connection, "Widget"),
                    grace_seconds: Some(7),
                    foreground: true,
                },
                11,
            )
            .await
            .unwrap();
        let first = requests
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.method == http::Method::DELETE)
            .unwrap()
            .clone();
        assert_eq!(
            first.body["preconditions"],
            json!({"uid":"one-uid","resourceVersion":"opaque-rv"})
        );
        assert_eq!(first.body["gracePeriodSeconds"], 7);
        assert_eq!(first.body["propagationPolicy"], "Foreground");
        *changed.lock().unwrap() = true;
        let error = connection.apply_mutation(&preview).await.unwrap_err();
        assert!(
            !preview.request_attempted(),
            "preflight refusal permits a separate explicit fresh review"
        );
        assert_eq!(
            error.kind,
            if replacement {
                ErrorKind::Replaced
            } else {
                ErrorKind::Conflict
            }
        );
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.method == http::Method::DELETE)
                .count(),
            1
        );
    }
}
#[tokio::test]
async fn authoritative_conflict_denial_and_ambiguous_server_failure_are_distinct_without_retry() {
    for code in [403, 409, 500, 504] {
        let (connection, requests) = harness(move |request| {
            if request.method == http::Method::GET {
                response(object("Widget"))
            } else if request.query.contains("dryRun") {
                response(json!({}))
            } else {
                failure(code)
            }
        });
        let preview = connection
            .preview_mutation(
                Mutation::Delete {
                    target: target(&connection, "Widget"),
                    grace_seconds: None,
                    foreground: false,
                },
                11,
            )
            .await
            .unwrap();
        let result = connection.apply_mutation(&preview).await;
        assert!(
            preview.request_attempted(),
            "even an authoritative409 is an attempted request and must not trigger test replay"
        );
        match code {
            403 => assert_eq!(result.unwrap_err().kind, ErrorKind::Forbidden),
            409 => assert_eq!(result.unwrap_err().kind, ErrorKind::Conflict),
            _ => assert!(matches!(result.unwrap(), MutationOutcome::Unknown { .. })),
        }
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.method == http::Method::DELETE && !r.query.contains("dryRun"))
                .count(),
            1
        );
    }
}
#[derive(Default)]
struct DrainFixture {
    cordoned: bool,
    terminated: bool,
    evicted: bool,
    new_pod: bool,
    pdb: bool,
    non_controller: bool,
    pod_reads: usize,
    /// The server rejects even the dry-run eviction (a disruption budget).
    pdb_dry_run: bool,
    extra_pods: usize,
}
fn drain_harness(state: Arc<Mutex<DrainFixture>>) -> (Connection, Arc<Mutex<Vec<RequestRecord>>>) {
    harness(move |request| {
        let mut state = state.lock().unwrap();
        if request.path == "/api/v1/nodes/node" {
            let mut node = object("Node");
            node["spec"]["unschedulable"] = json!(state.cordoned);
            if request.method == http::Method::PATCH && !request.query.contains("dryRun") {
                state.cordoned = true;
            }
            return response(node);
        }
        let mut pod = object("Pod");
        pod["spec"]["nodeName"] = json!("node");
        pod["metadata"]["ownerReferences"] = json!([{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"owner","uid":"owner-uid","controller":!state.non_controller}]);
        if request.path == "/api/v1/pods" {
            let mut pods = if state.terminated {
                Vec::new()
            } else {
                vec![pod]
            };
            for index in 0..state.extra_pods {
                let mut extra = object("Pod");
                extra["spec"]["nodeName"] = json!("node");
                extra["metadata"]["name"] = json!(format!("extra-{index}"));
                extra["metadata"]["uid"] = json!(format!("extra-{index}-uid"));
                pods.push(extra);
            }
            if state.cordoned && state.new_pod {
                let mut new = object("Pod");
                new["spec"]["nodeName"] = json!("node");
                new["metadata"]["name"] = json!("new");
                new["metadata"]["uid"] = json!("unreviewed-uid");
                pods.push(new);
            }
            return response(
                json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"list-rv"},"items":pods}),
            );
        }
        if request.path.ends_with("/eviction") {
            if state.pdb_dry_run {
                return failure(429);
            }
            if !request.query.contains("dryRun") {
                if state.pdb {
                    return failure(429);
                }
                state.evicted = true;
            }
            return response(json!({}));
        }
        if request.path == "/api/v1/namespaces/test/pods/one" {
            state.pod_reads += 1;
            return if state.terminated {
                failure(404)
            } else {
                response(pod)
            };
        }
        panic!("unexpected owned fixture request: {request:?}");
    })
}
async fn next_event(session: &mut DrainSession) -> DrainEvent {
    tokio::time::timeout(Duration::from_secs(2), session.events.recv())
        .await
        .unwrap()
        .unwrap()
}
#[tokio::test]
async fn drain_service_shares_session_capacity_and_cancellation_returns_the_permit() {
    let (connection, requests) = drain_harness(Arc::new(Mutex::new(DrainFixture::default())));
    let plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    let occupied = connection
        .log_streams
        .clone()
        .acquire_many_owned(8)
        .await
        .unwrap();
    let before = requests.lock().unwrap().len();
    assert!(
        matches!(connection.drain(plan.clone()), Err(error) if error.kind == ErrorKind::Capacity)
    );
    assert_eq!(
        requests.lock().unwrap().len(),
        before,
        "capacity denial sends no request"
    );
    drop(occupied);
    let mut session = connection.drain(plan).unwrap();
    assert_eq!(connection.log_streams.available_permits(), 7);
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::CordonAccepted
    ));
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::EvictionAccepted(_)
    ));
    drop(session);
    tokio::time::timeout(Duration::from_secs(2), async {
        while connection.log_streams.available_permits() != 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn drain_public_summary_tampering_cannot_skip_or_retarget_reviewed_eviction_and_waits_for_termination()
 {
    let state = Arc::new(Mutex::new(DrainFixture::default()));
    let (connection, requests) = drain_harness(state.clone());
    let mut plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    plan.pods.clear();
    plan.node.name = "unreviewed-node".into();
    plan.blockers.push("display-only".into());
    let mut session = connection.drain(plan).unwrap();
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::CordonAccepted
    ));
    assert!(
        matches!(next_event(&mut session).await,DrainEvent::EvictionAccepted(ref target)if target.uid=="one-uid")
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), session.events.recv())
            .await
            .is_err(),
        "Finished cannot be published while the original UID remains"
    );
    state.lock().unwrap().terminated = true;
    assert!(
        matches!(next_event(&mut session).await,DrainEvent::PodTerminated(ref target)if target.uid=="one-uid")
    );
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::Finished
    ));
    let requests = requests.lock().unwrap();
    let evictions: Vec<_> = requests
        .iter()
        .filter(|r| r.path.ends_with("/eviction"))
        .collect();
    assert_eq!(evictions.len(), 2);
    assert_eq!(evictions[0].body, evictions[1].body);
    assert_eq!(
        evictions[1].body["deleteOptions"]["preconditions"],
        json!({"uid":"one-uid","resourceVersion":"opaque-rv"})
    );
    assert!(requests.iter().all(|r| r.method != http::Method::DELETE));
}
#[tokio::test]
async fn drain_rejects_new_targets_and_noncontroller_owner_references_require_review() {
    let state = Arc::new(Mutex::new(DrainFixture {
        new_pod: true,
        ..Default::default()
    }));
    let (connection, requests) = drain_harness(state);
    let plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    let mut session = connection.drain(plan).unwrap();
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::CordonAccepted
    ));
    assert!(
        matches!(next_event(&mut session).await,DrainEvent::NeedsReview(ref targets) if targets.len()==1&&targets[0].uid=="unreviewed-uid")
    );
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::Error(_)
    ));
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| !r.path.ends_with("/eviction"))
    );
    let state = Arc::new(Mutex::new(DrainFixture {
        non_controller: true,
        ..Default::default()
    }));
    let (connection, requests) = drain_harness(state);
    let mut plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    assert!(!plan.blockers.is_empty());
    plan.blockers.clear();
    assert_eq!(
        connection.drain(plan).err().unwrap().kind,
        ErrorKind::Validation
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.method == http::Method::GET || r.query.contains("dryRun"))
    );
}
#[tokio::test]
async fn drain_policy_block_and_cancellation_never_force_or_continue_evictions() {
    let state = Arc::new(Mutex::new(DrainFixture {
        pdb: true,
        ..Default::default()
    }));
    let (connection, requests) = drain_harness(state);
    let plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    let mut session = connection.drain(plan).unwrap();
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::CordonAccepted
    ));
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::PolicyBlocked(_)
    ));
    assert!(
        matches!(next_event(&mut session).await,DrainEvent::Error(ref e)if e.kind==ErrorKind::RateLimited)
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.method != http::Method::DELETE)
    );
    let state = Arc::new(Mutex::new(DrainFixture::default()));
    let (connection, requests) = drain_harness(state);
    let plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    let mut session = connection.drain(plan).unwrap();
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::CordonAccepted
    ));
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::EvictionAccepted(_)
    ));
    session.cancel();
    tokio::task::yield_now().await;
    let before = requests.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(requests.lock().unwrap().len(), before);
    assert!(!matches!(
        session.events.try_recv(),
        Ok(DrainEvent::Finished)
    ));
}

#[tokio::test]
async fn generic_secret_list_redacts_values_even_when_item_type_metadata_is_omitted() {
    let (connection, _) = harness(|_| {
        response(
            json!({"apiVersion":"v1","kind":"SecretList","metadata":{"resourceVersion":"opaque"},"items":[{"metadata":{"name":"one","namespace":"test","uid":"one-uid","resourceVersion":"opaque"},"data":{"password":"never-in-routine-snapshots"}}]}),
        )
    });
    let secret = ResourceType {
        group: String::new(),
        version: "v1".into(),
        plural: "secrets".into(),
        kind: "Secret".into(),
        namespaced: true,
        ..Default::default()
    };
    let list = connection
        .resource_list(
            &secret,
            Some("test"),
            &crate::dynamic::ResourceQuery::default(),
            1,
        )
        .await
        .unwrap();
    assert!(
        list.objects[0].get("data").is_none(),
        "trusted resource type must govern routine value redaction even without per-item kind"
    );
}

#[tokio::test]
async fn watched_secret_without_item_type_metadata_is_redacted_before_retained_failure_snapshot() {
    use crate::dynamic::{ResourceEngine, ResourceQuery, ResourceState};
    let (connection, _) = harness(|request| {
        if request.query.contains("watch=true") {
            let added = json!({"type":"ADDED","object":{"metadata":{"name":"one","namespace":"test","uid":"one-uid","resourceVersion":"opaque"},"data":{"password":"never-in-watch-snapshots"}}});
            let error = json!({"type":"ERROR","object":{"apiVersion":"v1","kind":"Status","code":500,"reason":"Synthetic","status":"Failure"}});
            (200, format!("{added}\n{error}\n").into_bytes())
        } else {
            response(
                json!({"apiVersion":"v1","kind":"SecretList","metadata":{"resourceVersion":"opaque"},"items":[]}),
            )
        }
    });
    let secret = ResourceType {
        group: String::new(),
        version: "v1".into(),
        plural: "secrets".into(),
        kind: "Secret".into(),
        namespaced: true,
        verbs: ["list".into(), "watch".into()].into_iter().collect(),
        ..Default::default()
    };
    let engine = ResourceEngine::new(connection);
    let mut sub = engine
        .subscribe(secret, vec!["test".into()], ResourceQuery::default(), 1)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            sub.receiver.changed().await.unwrap();
            let snapshot = sub.receiver.borrow_and_update().clone();
            if matches!(snapshot.state, ResourceState::Stale(_)) {
                assert_eq!(snapshot.objects.len(), 1);
                assert_eq!(snapshot.objects[0]["kind"], "Secret");
                assert!(snapshot.objects[0].get("data").is_none());
                break;
            }
        }
    })
    .await
    .unwrap();
}
#[test]
fn resource_descriptor_bounds_reject_unbounded_kind_verb_and_subresource_metadata() {
    let mut descriptor = resource("Widget");
    descriptor.kind = "X".repeat(129);
    assert!(descriptor.validate_scope(None).is_err());
    let mut descriptor = resource("Widget");
    descriptor.verbs = ["x".repeat(65)].into_iter().collect();
    assert_eq!(
        descriptor.validate_scope(None).unwrap_err().kind,
        ErrorKind::Capacity
    );
    let mut descriptor = resource("Widget");
    descriptor.subresources = (0..65)
        .map(|index| (format!("sub{index}"), ["get".into()].into_iter().collect()))
        .collect();
    assert_eq!(
        descriptor.validate_scope(None).unwrap_err().kind,
        ErrorKind::Capacity
    );
}

#[tokio::test]
async fn malformed_scale_subresource_and_cronjob_metadata_never_panic_or_send_writes() {
    for kind in ["Deployment", "CronJob"] {
        let (connection, requests) = harness(move |request| {
            let mut value = object("Widget");
            value["apiVersion"] = json!(if kind == "Deployment" {
                "apps/v1"
            } else {
                "batch/v1"
            });
            value["kind"] = json!(kind);
            if request.path.ends_with("/scale") {
                value["apiVersion"] = json!("autoscaling/v1");
                value["kind"] = json!("Scale");
                value["spec"] = json!("malformed-but-valid-json");
            }
            if kind == "CronJob" {
                value["spec"] = json!({"jobTemplate":{"metadata":"malformed-but-valid-json","spec":{"template":{"spec":{"containers":[{"name":"main","image":"synthetic"}],"restartPolicy":"Never"}}}}});
            }
            response(value)
        });
        let mut selected = target(&connection, "Widget");
        selected.resource.group = if kind == "Deployment" {
            "apps"
        } else {
            "batch"
        }
        .into();
        selected.resource.kind = kind.into();
        selected.resource.plural = if kind == "Deployment" {
            "deployments"
        } else {
            "cronjobs"
        }
        .into();
        selected.resource.subresources.insert(
            "scale".into(),
            ["get".into(), "update".into()].into_iter().collect(),
        );
        let mutation = if kind == "Deployment" {
            Mutation::Scale {
                target: selected,
                replicas: 2,
            }
        } else {
            Mutation::RunCronJob {
                target: selected,
                job_name: "reviewed-job".into(),
            }
        };
        let outcome =
            tokio::spawn(async move { connection.preview_mutation(mutation, 1).await }).await;
        assert!(
            outcome.is_ok(),
            "malformed {kind} response panicked the service task"
        );
        assert_eq!(outcome.unwrap().unwrap_err().kind, ErrorKind::Validation);
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .all(|request| request.method == http::Method::GET),
            "invalid response shape must not reach dry-run or real mutation"
        );
    }
}

#[tokio::test]
async fn rbac_names_with_colons_keep_object_identity_and_use_percent_encoded_paths() {
    let role = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":{"name":"system:discovery","uid":"role-uid","resourceVersion":"opaque-role"},"rules":[]});
    let server_role = role.clone();
    let (connection, requests) = harness(move |request| {
        assert_eq!(
            request.path,
            "/apis/rbac.authorization.k8s.io/v1/clusterroles/system%3Adiscovery"
        );
        if request.method == http::Method::GET {
            response(server_role.clone())
        } else {
            response(json!({}))
        }
    });
    let resource = ResourceType {
        group: "rbac.authorization.k8s.io".into(),
        version: "v1".into(),
        plural: "clusterroles".into(),
        kind: "ClusterRole".into(),
        namespaced: false,
        verbs: ["get".into(), "patch".into()].into_iter().collect(),
        ..Default::default()
    };
    let selected = ResourceTarget {
        stamp: connection.stamp(11),
        resource,
        namespace: None,
        name: "system:discovery".into(),
        uid: "role-uid".into(),
    };
    assert_eq!(connection.resource_get(&selected).await.unwrap(), role);
    let preview = connection
        .preview_mutation(
            Mutation::MergePatch {
                target: selected,
                patch: json!({"metadata":{"labels":{"reviewed":"true"}}}),
            },
            11,
        )
        .await
        .unwrap();
    connection.apply_mutation(&preview).await.unwrap();
    let requests = requests.lock().unwrap();
    let writes: Vec<_> = requests
        .iter()
        .filter(|r| r.method == http::Method::PATCH)
        .collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(
        writes[0].body[2]["value"]["metadata"]["name"],
        "system:discovery"
    );
    assert_eq!(writes[0].body, writes[1].body);
}
#[tokio::test]
async fn controller_revision_replace_directive_restores_exact_template_and_removes_current_only_fields()
 {
    let historical = json!({"metadata":{"labels":{"version":"historical"}},"spec":{"containers":[{"name":"main","image":"historical"}]}});
    let mut revision_template = historical.clone();
    revision_template["$patch"] = json!("replace");
    let mut current = object("Widget");
    current["apiVersion"] = json!("apps/v1");
    current["kind"] = json!("StatefulSet");
    current["spec"] = json!({"replicas":2,"serviceName":"keep-outside-template","template":{"metadata":{"labels":{"current-only":"must-disappear"}},"spec":{"containers":[{"name":"main","image":"current","env":[{"name":"CURRENT_ONLY","value":"remove"}]}],"nodeSelector":{"current-only":"remove"}}}});
    let revision = json!({"apiVersion":"apps/v1","kind":"ControllerRevision","metadata":{"name":"history","namespace":"test","uid":"history-uid","resourceVersion":"opaque-history","ownerReferences":[{"apiVersion":"apps/v1","kind":"StatefulSet","name":"one","uid":"one-uid","controller":true}]},"revision":1,"data":{"spec":{"template":revision_template}}});
    let (connection, requests) = harness(move |request| {
        if request.path.ends_with("/controllerrevisions/history") {
            response(revision.clone())
        } else if request.method == http::Method::GET {
            response(current.clone())
        } else {
            response(json!({}))
        }
    });
    let mut selected = target(&connection, "Widget");
    selected.resource.group = "apps".into();
    selected.resource.kind = "StatefulSet".into();
    selected.resource.plural = "statefulsets".into();
    let mut revision = selected.clone();
    revision.resource.kind = "ControllerRevision".into();
    revision.resource.plural = "controllerrevisions".into();
    revision.name = "history".into();
    revision.uid = "history-uid".into();
    let preview = connection
        .preview_mutation(
            Mutation::Rollback {
                target: selected,
                revision: Box::new(revision),
            },
            11,
        )
        .await
        .unwrap();
    connection.apply_mutation(&preview).await.unwrap();
    let requests = requests.lock().unwrap();
    let writes: Vec<_> = requests
        .iter()
        .filter(|r| r.method == http::Method::PATCH)
        .collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].body, writes[1].body);
    assert_eq!(writes[0].body[2]["value"]["spec"]["template"], historical);
    assert_eq!(
        writes[0].body[2]["value"]["spec"]["serviceName"],
        "keep-outside-template"
    );
    assert!(!writes[0].body.to_string().contains("$patch"));
    assert!(!writes[0].body.to_string().contains("CURRENT_ONLY"));
}
#[tokio::test]
async fn drain_dry_run_budget_denial_is_policy_blocked_and_reviews_are_bounded() {
    let state = Arc::new(Mutex::new(DrainFixture {
        pdb_dry_run: true,
        ..Default::default()
    }));
    let (connection, requests) = drain_harness(state);
    let plan = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .unwrap();
    let mut session = connection.drain(plan).unwrap();
    assert!(matches!(
        next_event(&mut session).await,
        DrainEvent::CordonAccepted
    ));
    assert!(
        matches!(next_event(&mut session).await,DrainEvent::PolicyBlocked(ref target)if target.uid=="one-uid")
    );
    assert!(
        matches!(next_event(&mut session).await,DrainEvent::Error(ref e)if e.kind==ErrorKind::RateLimited)
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.method != http::Method::DELETE
                && !(r.path.ends_with("/eviction") && !r.query.contains("dryRun")))
    );
    let state = Arc::new(Mutex::new(DrainFixture {
        extra_pods: MAX_DRAIN_PODS,
        ..Default::default()
    }));
    let (connection, requests) = drain_harness(state.clone());
    let error = connection
        .preview_drain(&target(&connection, "Node"), DrainOptions::default())
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Capacity);
    assert_eq!(
        state.lock().unwrap().pod_reads,
        0,
        "no Pod is read past the bound"
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.method == http::Method::GET || r.query.contains("dryRun"))
    );
}

#[test]
fn an_authentication_failure_before_or_at_the_api_is_not_an_unknown_outcome() {
    let auth = |kind| {
        kube::Error::Service(Box::new(err(
            kind,
            "AWS profile p: EKS rejected the token.",
        )))
    };
    assert!(!ambiguous(&auth(ErrorKind::Authentication)));
    assert!(!ambiguous(&auth(ErrorKind::UnsupportedAuth)));
    assert!(ambiguous(&auth(ErrorKind::Offline)));
    assert!(ambiguous(&kube::Error::Service(Box::new(
        std::io::Error::other("connection reset")
    ))));
}

#[tokio::test]
async fn editing_a_label_preserves_status_only_when_the_main_endpoint_owns_it() {
    for subresource in [false, true] {
        let stored = Arc::new(Mutex::new(object("Widget")));
        let server = stored.clone();
        let (connection, _) = harness(move |r| {
            let mut current = server.lock().unwrap();
            if r.method == http::Method::GET {
                return response(current.clone());
            }
            let mut next = r.body.clone();
            if subresource {
                assert!(next.get("status").is_none());
                next["status"] = current["status"].clone();
            }
            if !r.query.contains("dryRun=All") {
                *current = next.clone();
            }
            response(next)
        });
        let mut target = target(&connection, "Widget");
        if subresource {
            target
                .resource
                .subresources
                .insert("status".into(), Default::default());
        }
        let mut draft = object("Widget");
        draft.as_object_mut().unwrap().remove("status");
        draft["metadata"]["labels"] = json!({"edited":"yes"});
        let preview = connection
            .preview_mutation(
                Mutation::Replace {
                    target,
                    object: draft,
                },
                11,
            )
            .await
            .unwrap();
        connection.apply_mutation(&preview).await.unwrap();
        let saved = stored.lock().unwrap();
        assert_eq!(saved["status"], json!({"factual":true}));
        assert_eq!(saved["metadata"]["labels"]["edited"], "yes");
    }
}
