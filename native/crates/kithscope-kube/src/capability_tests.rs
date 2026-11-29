//! Successful API-family and operation contracts, beyond denial/safety-only checks.
use super::*;
use crate::{dynamic::*, operations::*};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Mutex;
fn response(value: Value) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(&value).unwrap())
}
fn resource(group: &str, plural: &str, kind: &str, namespaced: bool) -> ResourceType {
    ResourceType {
        group: group.into(),
        version: "v1".into(),
        plural: plural.into(),
        kind: kind.into(),
        namespaced,
        verbs: [
            "get", "list", "patch", "create", "update", "delete", "watch",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        ..Default::default()
    }
}
#[tokio::test]
async fn rbac_path_segment_names_list_get_create_patch_and_resolve_without_route_injection() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let object = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":{"name":"system:discovery","uid":"role-uid","resourceVersion":"rv"},"rules":[{"verbs":["get"],"apiGroups":[""],"resources":["pods"]}]});
    let fixture = object.clone();
    let connection = crate::tests::fake_async(move |request| {
        let object = fixture.clone();
        let seen = seen.clone();
        async move {
            let method = request.method().clone();
            let uri = request.uri().clone();
            let body = request.into_body().collect().await.unwrap().to_bytes();
            seen.lock()
                .unwrap()
                .push((method.clone(), uri.clone(), body.to_vec()));
            if method == http::Method::GET && uri.path().ends_with("/clusterroles") {
                response(json!({"metadata":{"resourceVersion":"rv"},"items":[object]}))
            } else {
                response(object)
            }
        }
    });
    let resource = resource(
        "rbac.authorization.k8s.io",
        "clusterroles",
        "ClusterRole",
        false,
    );
    let list = connection
        .resource_list(&resource, None, &ResourceQuery::default(), 1)
        .await
        .unwrap();
    assert_eq!(list.objects.len(), 1);
    let target = ResourceTarget {
        stamp: connection.stamp(1),
        resource: resource.clone(),
        namespace: None,
        name: "system:discovery".into(),
        uid: "role-uid".into(),
    };
    assert_eq!(
        connection.resource_get(&target).await.unwrap()["metadata"]["name"],
        "system:discovery"
    );
    connection
        .resolve_reference(&resource, None, "system:discovery", Some("role-uid"), 1)
        .await
        .unwrap();
    let preview = connection
        .preview_mutation(
            Mutation::MergePatch {
                target: target.clone(),
                patch: json!({"metadata":{"labels":{"reviewed":"true"}}}),
            },
            1,
        )
        .await
        .unwrap();
    connection.apply_mutation(&preview).await.unwrap();
    let created = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":{"name":"system:custom"},"rules":[]});
    connection
        .preview_mutation(
            Mutation::Create {
                resource,
                namespace: None,
                object: created,
            },
            1,
        )
        .await
        .unwrap();
    let requests = requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|(method, uri, _)| *method == http::Method::GET
                && uri.path().ends_with("/system%3Adiscovery"))
    );
    assert!(
        requests
            .iter()
            .filter(|(method, _, _)| *method == http::Method::PATCH)
            .all(|(_, uri, body)| uri.path().ends_with("/system%3Adiscovery")
                && serde_json::from_slice::<Value>(body).unwrap()[0]["value"] == "role-uid")
    );
    for name in [".", "..", "a/b", "a%2fb", "a\nb", ""] {
        let mut invalid = target.clone();
        invalid.name = name.into();
        assert!(invalid.validate(&connection).is_err(), "{name:?}");
    }
    assert!(valid_resource_name("role?query#fragment"));
    assert_eq!(
        encoded_name("role?query#fragment"),
        "role%3Fquery%23fragment"
    );
}
#[tokio::test]
async fn deployment_statefulset_and_daemonset_rollback_replace_exact_template_and_remove_strategic_marker()
 {
    for (kind, plural, revision_kind, revision_plural) in [
        ("Deployment", "deployments", "ReplicaSet", "replicasets"),
        (
            "StatefulSet",
            "statefulsets",
            "ControllerRevision",
            "controllerrevisions",
        ),
        (
            "DaemonSet",
            "daemonsets",
            "ControllerRevision",
            "controllerrevisions",
        ),
    ] {
        let original = json!({"apiVersion":"apps/v1","kind":kind,"metadata":{"name":"work","namespace":"test","uid":"work-uid","resourceVersion":"work-rv"},"spec":{"replicas":2,"template":{"metadata":{"labels":{"current-only":"remove","app":"example"},"annotations":{"current-only":"remove"}},"spec":{"nodeSelector":{"current-only":"remove"},"containers":[{"name":"main","image":"new"}]}}}});
        let template = json!({"metadata":{"labels":{"app":"example"}},"spec":{"containers":[{"name":"main","image":"old"}]}});
        let mut stored_template = template.clone();
        if revision_kind == "ReplicaSet" {
            stored_template["metadata"]["labels"]["pod-template-hash"] = json!("controller-hash");
        }
        if revision_kind == "ControllerRevision" {
            stored_template["$patch"] = json!("replace");
        }
        let mut revision = json!({"apiVersion":"apps/v1","kind":revision_kind,"metadata":{"name":"old","namespace":"test","uid":"revision-uid","resourceVersion":"revision-rv","ownerReferences":[{"apiVersion":"apps/v1","kind":kind,"name":"work","uid":"work-uid","controller":true}]}});
        if revision_kind == "ReplicaSet" {
            revision["spec"] = json!({"template":stored_template});
        } else {
            revision["data"] = json!({"spec":{"template":stored_template}});
        }
        let expected = template.clone();
        let changes = Arc::new(Mutex::new(Vec::new()));
        let seen = changes.clone();
        let connection = crate::tests::fake_async(move |request| {
            let original = original.clone();
            let revision = revision.clone();
            let expected = expected.clone();
            let seen = seen.clone();
            async move {
                let method = request.method().clone();
                let path = request.uri().path().to_owned();
                let body = request.into_body().collect().await.unwrap().to_bytes();
                if method == http::Method::PATCH {
                    let patch: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(patch[0]["path"], "/metadata/uid");
                    assert_eq!(patch[1]["value"], "work-rv");
                    assert_eq!(patch[2]["value"]["spec"]["template"], expected);
                    seen.lock().unwrap().push(patch);
                    response(original)
                } else if path.ends_with("/old") {
                    response(revision)
                } else {
                    response(original)
                }
            }
        });
        let target = ResourceTarget {
            stamp: connection.stamp(1),
            resource: resource("apps", plural, kind, true),
            namespace: Some("test".into()),
            name: "work".into(),
            uid: "work-uid".into(),
        };
        let revision = ResourceTarget {
            stamp: connection.stamp(1),
            resource: resource("apps", revision_plural, revision_kind, true),
            namespace: Some("test".into()),
            name: "old".into(),
            uid: "revision-uid".into(),
        };
        let preview = connection
            .preview_mutation(
                Mutation::Rollback {
                    target,
                    revision: Box::new(revision),
                },
                1,
            )
            .await
            .unwrap();
        connection.apply_mutation(&preview).await.unwrap();
        assert_eq!(changes.lock().unwrap().len(), 2);
    }
}
#[tokio::test]
async fn dynamic_openapi_schema_is_available_before_any_object_exists() {
    let connection = crate::tests::fake(|request| match request.uri().path() {
        "/openapi/v3" => response(
            json!({"paths":{"apis/sample.io/v1":{"serverRelativeURL":"/openapi/v3/apis/sample.io/v1?hash=fixture"}}}),
        ),
        "/openapi/v3/apis/sample.io/v1" => response(
            json!({"openapi":"3.0.0","components":{"schemas":{"Widget":{"type":"object","x-kubernetes-preserve-unknown-fields":true}}}}),
        ),
        _ => panic!("unexpected route"),
    });
    let schema = connection
        .resource_schema(&resource("sample.io", "widgets", "Widget", true))
        .await
        .unwrap();
    assert_eq!(
        schema["components"]["schemas"]["Widget"]["x-kubernetes-preserve-unknown-fields"],
        true
    );
}

#[test]
fn rollout_projects_replica_sets_partitions_paused_on_delete_and_observed_zero_faithfully() {
    let mut object = json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"generation":3},"spec":{"replicas":2},"status":{"observedGeneration":3,"readyReplicas":2,"fullyLabeledReplicas":2}});
    assert_eq!(rollout_status(&object).state, RolloutState::Complete);
    object["kind"] = json!("Deployment");
    object["spec"]["replicas"] = json!(0);
    object["status"] = json!({"observedGeneration":3});
    let zero = rollout_status(&object);
    assert_eq!(zero.state, RolloutState::Complete);
    assert_eq!(zero.ready, Some(0));
    object["spec"]["paused"] = json!(true);
    assert_eq!(rollout_status(&object).state, RolloutState::Paused);
    object["kind"] = json!("StatefulSet");
    object["spec"] = json!({"replicas":5,"updateStrategy":{"type":"RollingUpdate","rollingUpdate":{"partition":3}}});
    object["status"] = json!({"observedGeneration":3,"readyReplicas":5,"updatedReplicas":2,"currentRevision":"old","updateRevision":"new"});
    assert_eq!(rollout_status(&object).state, RolloutState::Complete);
    object["spec"]["ordinals"] = json!({"start":10});
    object["spec"]["updateStrategy"]["rollingUpdate"]["partition"] = json!(12);
    object["status"]["updatedReplicas"] = json!(3);
    assert_eq!(rollout_status(&object).state, RolloutState::Complete);
    object["spec"]["updateStrategy"] = json!({"type":"OnDelete"});
    let manual = rollout_status(&object);
    assert_eq!(manual.state, RolloutState::Unknown);
    assert!(manual.reason.unwrap().contains("OnDelete"));
    object["kind"] = json!("DaemonSet");
    object["spec"] = json!({"updateStrategy":{"type":"OnDelete"}});
    object["status"] = json!({"observedGeneration":3,"desiredNumberScheduled":5,"numberReady":5,"updatedNumberScheduled":2});
    assert_eq!(rollout_status(&object).state, RolloutState::Unknown);
    object["spec"] = json!({});
    object["status"] = json!({"observedGeneration":3,"desiredNumberScheduled":0});
    assert_eq!(rollout_status(&object).state, RolloutState::Complete);
    object["status"] = json!({"observedGeneration":2,"desiredNumberScheduled":0});
    assert_ne!(rollout_status(&object).state, RolloutState::Complete);
}

#[tokio::test]
async fn ephemeral_container_logs_use_original_uid_and_explicit_container_endpoint() {
    let pod = json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"debugged","namespace":"test","uid":"pod-uid","resourceVersion":"rv"},"spec":{"containers":[{"name":"app","image":"fixture"}],"ephemeralContainers":[{"name":"debugger","image":"debug-fixture"}]}});
    let connection = crate::tests::fake(move |request| {
        if request.uri().path().ends_with("/log") {
            assert!(
                request
                    .uri()
                    .query()
                    .unwrap()
                    .contains("container=debugger")
            );
            (200, b"2026-11-07T00:00:00Z debug-output\n".to_vec())
        } else {
            response(pod.clone())
        }
    });
    let target = Target {
        stamp: connection.stamp(1),
        kind: Kind::Pods,
        namespace: "test".into(),
        name: "debugged".into(),
        uid: "pod-uid".into(),
    };
    let mut logs = connection.logs(target, "debugger".into(), false);
    let mut connected = false;
    let mut output = false;
    while let Some(message) = logs.receiver.recv().await {
        match message {
            LogMessage::Connected => connected = true,
            LogMessage::Finished | LogMessage::Exited => {}
            LogMessage::HistoryLimit => panic!("Live logs must not have a finite history limit"),
            LogMessage::Line { text, .. } => {
                output = text.contains("debug-output");
            }
            LogMessage::End => break,
            LogMessage::Error(error) => panic!("{error}"),
        }
    }
    assert!(connected && output);
}

#[tokio::test]
async fn valid_hyphenated_custom_kind_is_discovered_and_inspected_without_field_loss() {
    let connection = crate::tests::fake(|request| match request.uri().path() {
        "/api" => response(json!({"versions":[]})),
        "/apis" => response(
            json!({"groups":[{"name":"sample.io","preferredVersion":{"version":"v1"},"versions":[{"groupVersion":"sample.io/v1"}]}]}),
        ),
        "/apis/sample.io/v1" => response(
            json!({"groupVersion":"sample.io/v1","resources":[{"name":"widgets","kind":"My-Widget","namespaced":true,"verbs":["get","list"]}]}),
        ),
        _ => response(
            json!({"metadata":{"resourceVersion":"rv"},"items":[{"apiVersion":"sample.io/v1","kind":"My-Widget","metadata":{"name":"one","namespace":"test","uid":"widget-uid"},"spec":{"futureField":"preserved"}}]}),
        ),
    });
    let discovery = connection.discover_resources(1).await;
    assert!(discovery.failures.is_empty());
    assert_eq!(discovery.resources[0].kind, "My-Widget");
    let list = connection
        .resource_list(
            &discovery.resources[0],
            Some("test"),
            &ResourceQuery::default(),
            1,
        )
        .await
        .unwrap();
    assert_eq!(list.objects[0]["spec"]["futureField"], "preserved");
}

#[tokio::test]
async fn successful_scale_restart_job_cronjob_and_node_operations_submit_reviewed_protocol_bodies()
{
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let connection = crate::tests::fake_async(move |request| {
        let seen = seen.clone();
        async move {
            let method = request.method().clone();
            let uri = request.uri().clone();
            let bytes = request.into_body().collect().await.unwrap().to_bytes();
            let body = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice::<Value>(&bytes).unwrap()
            };
            seen.lock()
                .unwrap()
                .push((method.clone(), uri.clone(), body.clone()));
            if method != http::Method::GET {
                return response(if method == http::Method::PATCH {
                    body[2]["value"].clone()
                } else {
                    body
                });
            }
            let path = uri.path();
            if path.ends_with("/scale") {
                return response(
                    json!({"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"work","namespace":"test","uid":"deployment-uid","resourceVersion":"scale-rv"},"spec":{"replicas":2},"status":{"replicas":2}}),
                );
            }
            if path.ends_with("/replicasets/owned") {
                return response(
                    json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"owned","namespace":"test","uid":"owned-rs","resourceVersion":"owned-rv","annotations":{"deployment.kubernetes.io/revision":"1"},"ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"work","uid":"deployment-uid","controller":true}]}}),
                );
            }
            if path.ends_with("/replicasets") {
                return response(
                    json!({"metadata":{"resourceVersion":"history-rv"},"items":[{"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"owned","namespace":"test","uid":"owned-rs","resourceVersion":"owned-rv","annotations":{"deployment.kubernetes.io/revision":"1"},"ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"work","uid":"deployment-uid","controller":true}]}},{"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"foreign","namespace":"test","uid":"foreign-rs","resourceVersion":"foreign-rv","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"other","uid":"foreign-uid","controller":true}]}}]}),
                );
            }
            let (api_version, kind, uid, namespace, spec) = if path.contains("/deployments/") {
                (
                    "apps/v1",
                    "Deployment",
                    "deployment-uid",
                    Some("test"),
                    json!({"replicas":2,"template":{"metadata":{"annotations":{"keep":"present"}},"spec":{"containers":[{"name":"main","image":"fixture"}]}}}),
                )
            } else if path.contains("/cronjobs/") {
                (
                    "batch/v1",
                    "CronJob",
                    "cron-uid",
                    Some("test"),
                    json!({"suspend":false,"schedule":"0 * * * *","jobTemplate":{"metadata":{"labels":{"from-template":"true"}},"spec":{"template":{"spec":{"restartPolicy":"Never","containers":[{"name":"main","image":"fixture"}]}}}}}),
                )
            } else if path.contains("/jobs/") {
                (
                    "batch/v1",
                    "Job",
                    "job-uid",
                    Some("test"),
                    json!({"suspend":false,"template":{"spec":{"restartPolicy":"Never","containers":[{"name":"main","image":"fixture"}]}}}),
                )
            } else {
                (
                    "v1",
                    "Node",
                    "node-uid",
                    None,
                    json!({"unschedulable":false}),
                )
            };
            let mut metadata = json!({"name":"work","uid":uid,"resourceVersion":"work-rv"});
            if let Some(namespace) = namespace {
                metadata["namespace"] = json!(namespace);
            }
            response(json!({"apiVersion":api_version,"kind":kind,"metadata":metadata,"spec":spec}))
        }
    });
    let target = |resource: ResourceType, uid: &str| ResourceTarget {
        stamp: connection.stamp(5),
        namespace: resource.namespaced.then(|| "test".into()),
        resource,
        name: "work".into(),
        uid: uid.into(),
    };
    let mut deployment = resource("apps", "deployments", "Deployment", true);
    deployment.subresources.insert(
        "scale".into(),
        ["get", "update"].into_iter().map(str::to_owned).collect(),
    );
    let deployment = target(deployment, "deployment-uid");
    let mutations = vec![
        Mutation::Scale {
            target: deployment.clone(),
            replicas: 3,
        },
        Mutation::Restart {
            target: deployment.clone(),
            timestamp: "2026-11-07T00:00:00Z".into(),
        },
        Mutation::Suspend {
            target: target(resource("batch", "jobs", "Job", true), "job-uid"),
            suspended: true,
        },
        Mutation::Suspend {
            target: target(resource("batch", "cronjobs", "CronJob", true), "cron-uid"),
            suspended: false,
        },
        Mutation::RunCronJob {
            target: target(resource("batch", "cronjobs", "CronJob", true), "cron-uid"),
            job_name: "run-once".into(),
        },
        Mutation::Cordon {
            target: target(resource("", "nodes", "Node", false), "node-uid"),
            unschedulable: true,
        },
        Mutation::Cordon {
            target: target(resource("", "nodes", "Node", false), "node-uid"),
            unschedulable: false,
        },
    ];
    for mutation in mutations {
        let preview = connection.preview_mutation(mutation, 5).await.unwrap();
        let request = preview.review_request(ValueAccess::ExplicitValues);
        assert_eq!(request["generation"], 5);
        assert_eq!(request["connectionEpoch"], connection.epoch);
        connection.apply_mutation(&preview).await.unwrap();
    }
    let history = connection.rollout_revisions(&deployment).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].target.uid, "owned-rs");
    assert_eq!(history[0].revision, Some(1));
    let requests = requests.lock().unwrap();
    let writes = requests
        .iter()
        .filter(|(method, uri, _)| {
            *method != http::Method::GET && !uri.query().unwrap_or("").contains("dryRun=All")
        })
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), 7);
    let scale = writes
        .iter()
        .find(|(_, uri, _)| uri.path().ends_with("/scale"))
        .unwrap();
    assert_eq!(scale.0, http::Method::PUT);
    assert_eq!(scale.2["metadata"]["resourceVersion"], "scale-rv");
    assert_eq!(scale.2["spec"]["replicas"], 3);
    let restart=writes.iter().find(|(_,_,body)|body[2]["value"]["spec"]["template"]["metadata"]["annotations"]["kubectl.kubernetes.io/restartedAt"].is_string()).unwrap();
    assert_eq!(
        restart.2[2]["value"]["spec"]["template"]["metadata"]["annotations"]["keep"],
        "present"
    );
    let run = writes
        .iter()
        .find(|(method, uri, _)| *method == http::Method::POST && uri.path().ends_with("/jobs"))
        .unwrap();
    assert_eq!(run.2["metadata"]["name"], "run-once");
    assert_eq!(run.2["metadata"]["ownerReferences"][0]["uid"], "cron-uid");
    assert_eq!(run.2["metadata"]["labels"]["from-template"], "true");
    assert!(run.2["spec"]["template"]["spec"]["containers"].is_array());
}

#[tokio::test]
async fn generic_events_use_complete_pagination_and_original_involved_uid() {
    let events = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = events.clone();
    let connection = crate::tests::fake(move |request| {
        if request.uri().path().ends_with("/events") {
            assert!(
                request
                    .uri()
                    .query()
                    .unwrap()
                    .contains("involvedObject.uid%3Dwidget-uid")
            );
            let page = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let involved = if page == 0 {
                "widget-uid"
            } else {
                "replacement-uid"
            };
            response(
                json!({"metadata":{"resourceVersion":"events-rv","continue":if page==0{Some("second")}else{None}},"items":[{"apiVersion":"v1","kind":"Event","metadata":{"namespace":"test","name":format!("event-{page}"),"uid":format!("event-uid-{page}")},"involvedObject":{"uid":involved,"name":"work","namespace":"test"},"type":"Warning","reason":"FixtureReason","message":"task-owned event"}]}),
            )
        } else {
            response(
                json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"work","namespace":"test","uid":"widget-uid","resourceVersion":"rv"}}),
            )
        }
    });
    let target = ResourceTarget {
        stamp: connection.stamp(8),
        resource: resource("sample.io", "widgets", "Widget", true),
        namespace: Some("test".into()),
        name: "work".into(),
        uid: "widget-uid".into(),
    };
    let result = connection.resource_events(&target).await.unwrap();
    assert_eq!(events.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(result.stamp.generation, 8);
    assert_eq!(result.objects.len(), 1);
    assert_eq!(result.objects[0]["involvedObject"]["uid"], "widget-uid");
}

#[tokio::test]
async fn log_stream_marks_ingestion_truncation() {
    let pod = json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"large","namespace":"test","uid":"large-uid","resourceVersion":"rv"},"spec":{"containers":[{"name":"main","image":"fixture"}]}});
    let connection = crate::tests::fake(move |request| {
        if request.uri().path().ends_with("/log") {
            let mut body = b"2026-11-07T00:00:00Z ".to_vec();
            body.extend(vec![b'x'; MAX_LOG_LINE + 4096]);
            body.push(b'\n');
            (200, body)
        } else {
            response(pod.clone())
        }
    });
    let target = Target {
        stamp: connection.stamp(1),
        kind: Kind::Pods,
        namespace: "test".into(),
        name: "large".into(),
        uid: "large-uid".into(),
    };
    let mut stream = connection.logs(target, "main".into(), false);
    let (text, truncated) = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match stream
                .receiver
                .recv()
                .await
                .expect("log stream ended early")
            {
                LogMessage::Line { text, truncated } => break (text, truncated),
                LogMessage::Error(error) => panic!("{error}"),
                LogMessage::End => panic!("log stream ended without a line"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(truncated);
    assert!(text.len() <= MAX_LOG_LINE);
}
