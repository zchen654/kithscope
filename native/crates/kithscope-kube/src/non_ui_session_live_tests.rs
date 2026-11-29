//! Root-only, finite N01 journeys. Setup writes are explicit fixture preparation;
//! inspected requests and sessions below use the unchanged production client.
use super::*;
use crate::operations::{DrainEvent, DrainOptions, DrainPlan};
use crate::sessions::{ForwardEvent, PodSessionTarget, PortChoice, SessionResource};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn evidence(lab: &mut Lab, phase: &str, value: Value) {
    let value = json!({"phase":phase,"evidence":value});
    let bytes = serde_json::to_vec(&value).unwrap();
    assert!(bytes.len() <= 32 * 1024);
    lab.receipt.write_all(&bytes).unwrap();
    lab.receipt.write_all(b"\n").unwrap();
    lab.receipt.sync_all().unwrap();
}
fn origin(lab: &Lab, kind: &str, object: &Value) -> SessionResource {
    SessionResource {
        stamp: lab.connection.stamp(1),
        api_version: object["apiVersion"].as_str().unwrap().into(),
        kind: kind.into(),
        namespace: lab.namespace.into(),
        name: object["metadata"]["name"].as_str().unwrap().into(),
        uid: object["metadata"]["uid"].as_str().unwrap().into(),
    }
}
fn pod_target(lab: &Lab, object: &Value, container: &str) -> PodSessionTarget {
    PodSessionTarget {
        target: Target {
            stamp: lab.connection.stamp(1),
            kind: Kind::Pods,
            namespace: lab.namespace.into(),
            name: object["metadata"]["name"].as_str().unwrap().into(),
            uid: object["metadata"]["uid"].as_str().unwrap().into(),
        },
        container: container.into(),
    }
}
fn spec(command: Value) -> Value {
    let mut value = pod_spec(command);
    value["activeDeadlineSeconds"] = json!(600);
    value["automountServiceAccountToken"] = json!(false);
    value["securityContext"]["fsGroup"] = json!(65534);
    value["containers"][0]["resources"]["requests"]["ephemeral-storage"] = json!("8Mi");
    value["containers"][0]["resources"]["limits"]["ephemeral-storage"] = json!("32Mi");
    value
}
async fn create(kind: &str, object: Value, lab: &mut Lab) -> Value {
    let resource = lab.resource(kind);
    let name = object["metadata"]["name"].as_str().unwrap();
    assert_eq!(
        lab.connection
            .resolve_reference(
                &resource,
                resource.namespaced.then_some(lab.namespace),
                name,
                None,
                1
            )
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound,
        "fixture name must be absent; no adoption"
    );
    evidence(lab, "reserved-once", json!({"kind":kind,"name":name}));
    let result = lab.create(kind, object).await;
    evidence(
        lab,
        "created-identity",
        json!({"kind":kind,"metadata":result["metadata"]}),
    );
    result
}
async fn delete(lab: &mut Lab, target: &ResourceTarget) {
    lab.mutate(Mutation::Delete {
        target: target.clone(),
        grace_seconds: Some(1),
        foreground: false,
    })
    .await;
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            match lab.connection.resource_get(target).await {
                Err(error) if error.kind == ErrorKind::NotFound => break,
                Err(error) => panic!("original deletion observation failed: {:?}", error.kind),
                Ok(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    })
    .await
    .unwrap();
}
async fn permits(labs: &[&Lab]) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while labs
            .iter()
            .any(|lab| lab.connection.log_streams.available_permits() != 8)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("all original session permits must return");
}
async fn ready_pod(lab: &Lab, target: &ResourceTarget) -> Value {
    lab.wait(target, |p| {
        p["status"]["phase"] == "Running"
            && p["status"]["containerStatuses"]
                .as_array()
                .is_some_and(|s| !s.is_empty() && s.iter().all(|c| c["ready"] == true))
    })
    .await
}
async fn servers(lab: &mut Lab) -> (Value, Vec<Value>) {
    let mut template = spec(json!([
        "sh",
        "-c",
        "mkdir -p /tmp/www; printf 'KITHSCOPE_SESSION_HTTP\\n' > /tmp/www/index.html; httpd -f -p 8080 -h /tmp/www & i=0; while [ \"$i\" -lt 500 ]; do printf 'SESSION_MAIN_%s\\n' \"$i\"; i=$((i+1)); sleep 1; done; wait"
    ]));
    template["restartPolicy"] = json!("Always");
    template
        .as_object_mut()
        .unwrap()
        .remove("activeDeadlineSeconds");
    template["volumes"] = json!([{"name":"tmp","emptyDir":{"sizeLimit":"8Mi"}}]);
    template["containers"][0]["ports"] =
        json!([{"name":"http","containerPort":8080,"protocol":"TCP"}]);
    template["containers"][0]["volumeMounts"] = json!([{"name":"tmp","mountPath":"/tmp"}]);
    let mut side = template["containers"][0].clone();
    side["name"] = json!("side");
    side["command"] = json!([
        "sh",
        "-c",
        "i=0; while [ \"$i\" -lt 500 ]; do printf 'SESSION_SIDE_%s\\n' \"$i\"; i=$((i+1)); sleep 1; done"
    ]);
    side.as_object_mut().unwrap().remove("ports");
    side.as_object_mut().unwrap().remove("volumeMounts");
    template["containers"].as_array_mut().unwrap().push(side);
    let mut init = template["containers"][0].clone();
    init["name"] = json!("init");
    init["command"] = json!(["sh", "-c", "printf 'SESSION_INIT\\n'"]);
    init.as_object_mut().unwrap().remove("ports");
    init.as_object_mut().unwrap().remove("volumeMounts");
    template["initContainers"] = json!([init]);
    let deployment = create("Deployment",json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"session-server","namespace":lab.namespace,"labels":lab.labels()},"spec":{"replicas":2,"revisionHistoryLimit":1,"selector":{"matchLabels":{"kithscope.test/session":"server"}},"template":{"metadata":{"labels":merged_labels(lab,"server")},"spec":template}}}),lab).await;
    let target = lab.target("Deployment", &deployment);
    lab.wait(&target, |v| {
        crate::operations::rollout_status(v).state == RolloutState::Complete
            && v["status"]["readyReplicas"] == 2
    })
    .await;
    let values = owned_pods(lab, &deployment).await;
    assert_eq!(values.len(), 2);
    for value in &values {
        assert_eq!(value["metadata"]["labels"][OWNER], lab.uuid);
        evidence(
            lab,
            "resolved-original-child",
            json!({"metadata":value["metadata"]}),
        );
    }
    (deployment, values)
}
/// The Pods a Deployment owns through its UID chain, each read by its UID.
async fn owned_pods(lab: &Lab, deployment: &Value) -> Vec<Value> {
    let pods = lab
        .connection
        .resolve_workload_pods(&origin(lab, "Deployment", deployment))
        .await
        .unwrap();
    let mut values = Vec::new();
    for pod in pods {
        let target = ResourceTarget {
            stamp: lab.connection.stamp(1),
            resource: lab.resource("Pod"),
            namespace: Some(lab.namespace.into()),
            name: pod.name,
            uid: pod.uid,
        };
        values.push(lab.get(&target).await);
    }
    values
}
fn merged_labels(lab: &Lab, session: &str) -> Value {
    let mut labels = lab.labels();
    labels["kithscope.test/session"] = json!(session);
    labels
}
async fn emitter(lab: &mut Lab, marker: &str) -> Value {
    create("Pod",json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"explicit-emitter","namespace":lab.namespace,"labels":lab.labels()},"spec":spec(json!(["sh","-c",format!("i=0; while [ \"$i\" -lt 500 ]; do printf '{marker}_%s\\n' \"$i\"; i=$((i+1)); sleep 1; done")]))}),lab).await
}
async fn ephemeral(lab: &mut Lab, pod: &Value) -> Value {
    // Explicit fixture setup only. No claim of an Kithscope ephemeral-create action.
    lab.guard().await;
    let target = lab.target("Pod", pod);
    let mut current = lab
        .connection
        .resource_values(&target, ValueAccess::ExplicitValues)
        .await
        .unwrap();
    assert!(current["spec"]["ephemeralContainers"].is_null());
    current["spec"]["ephemeralContainers"] = json!([{"name":"debug","image":image(),"imagePullPolicy":"Never","command":["sh","-c","printf 'SESSION_EPHEMERAL\\n'"],"securityContext":{"runAsNonRoot":true,"runAsUser":65534,"runAsGroup":65534,"readOnlyRootFilesystem":true,"allowPrivilegeEscalation":false,"capabilities":{"drop":["ALL"]},"seccompProfile":{"type":"RuntimeDefault"}}}]);
    evidence(
        lab,
        "ephemeral-setup-reserved",
        json!({"pod_uid":target.uid,"resource_version":current["metadata"]["resourceVersion"],"name":"debug"}),
    );
    let request = http::Request::put(format!(
        "/api/v1/namespaces/{}/pods/{}/ephemeralcontainers",
        lab.namespace, target.name
    ))
    .header(http::header::CONTENT_TYPE, "application/json")
    .body(serde_json::to_vec(&current).unwrap())
    .unwrap();
    lab.guard().await;
    let response: Value = bounded_request(lab.connection.client.request(request))
        .await
        .unwrap();
    assert_eq!(response["metadata"]["uid"], target.uid);
    evidence(
        lab,
        "ephemeral-setup-accepted",
        json!({"pod_uid":target.uid,"name":"debug"}),
    );
    lab.wait(&target, |p| {
        p["status"]["ephemeralContainerStatuses"]
            .as_array()
            .is_some_and(|s| {
                s.iter()
                    .any(|c| c["name"] == "debug" && c["state"]["terminated"]["exitCode"] == 0)
            })
    })
    .await
}
fn main_counter(text: &str) -> Option<u32> {
    text.split("SESSION_MAIN_").nth(1)?.trim().parse().ok()
}
type MergedLogs =
    futures::stream::SelectAll<futures::stream::BoxStream<'static, (usize, LogMessage)>>;
/// One stream per selection, each requested from its original Pod UID and
/// container; reopening is the explicit reconnect.
fn open_logs(selections: &[(Connection, PodSessionTarget, &str)]) -> MergedLogs {
    use futures::StreamExt;
    futures::stream::select_all(selections.iter().enumerate().map(
        |(index, (connection, target, _))| {
            let stream = connection.logs(target.target.clone(), target.container.clone(), false);
            futures::stream::unfold(stream, move |mut stream| async move {
                let message = stream.receiver.recv().await?;
                Some(((index, message), stream))
            })
            .boxed()
        },
    ))
}
async fn next_log(logs: &mut MergedLogs, bytes: &mut usize) -> (usize, LogMessage) {
    use futures::StreamExt;
    let event = tokio::time::timeout(Duration::from_secs(20), logs.next())
        .await
        .unwrap()
        .unwrap();
    if let (_, LogMessage::Line { text, truncated }) = &event {
        assert!(!truncated);
        *bytes += text.len();
        assert!(*bytes <= 256 * 1024, "bounded real log output");
    }
    event
}
#[tokio::test]
#[ignore = "root-only approved two-lab init/ephemeral/multi-Pod logs, explicit reconnect and UID replacement"]
async fn non_ui_log_sources_reconnect_and_original_uid() {
    let _image = image();
    let mut primary = Lab::start("primary", "kithscope-nonui-log-sources").await;
    let mut secondary = Lab::start("secondary", "kithscope-nonui-log-peer").await;
    let (_, pods) = servers(&mut primary).await;
    let pod = ephemeral(&mut primary, &pods[0]).await;
    assert_eq!(pod["spec"]["initContainers"][0]["name"], "init");
    assert_eq!(pod["spec"]["ephemeralContainers"][0]["name"], "debug");
    assert_eq!(pod["spec"]["containers"].as_array().unwrap().len(), 2);
    let peer = emitter(&mut secondary, "SESSION_OLD").await;
    ready_pod(&secondary, &secondary.target("Pod", &peer)).await;
    let selections: Vec<_> = [
        (&primary, &pods[0], "fixture", "SESSION_MAIN_"),
        (&primary, &pods[0], "side", "SESSION_SIDE_"),
        (&primary, &pods[1], "fixture", "SESSION_MAIN_"),
        (&primary, &pods[0], "init", "SESSION_INIT"),
        (&primary, &pods[0], "debug", "SESSION_EPHEMERAL"),
        (&secondary, &peer, "fixture", "SESSION_OLD"),
    ]
    .into_iter()
    .map(|(lab, pod, container, marker)| {
        (
            lab.connection.clone(),
            pod_target(lab, pod, container),
            marker,
        )
    })
    .collect();
    let mut logs = open_logs(&selections);
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    let mut before = 0;
    tokio::time::timeout(Duration::from_secs(30), async {
        while seen.len() != selections.len() {
            match next_log(&mut logs, &mut bytes).await {
                (index, LogMessage::Line { text, .. }) => {
                    assert!(text.contains(selections[index].2));
                    seen.insert(index);
                    if index == 0 {
                        before = before.max(main_counter(&text).unwrap());
                    }
                }
                (_, LogMessage::Error(error)) => panic!("source failed: {:?}", error.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    drop(logs);
    let mut logs = open_logs(&selections);
    let mut reopened = BTreeSet::new();
    let mut new_line = false;
    tokio::time::timeout(Duration::from_secs(30), async {
        while reopened.len() != selections.len() || !new_line {
            match next_log(&mut logs, &mut bytes).await {
                (index, LogMessage::Line { text, .. }) => {
                    assert!(text.contains(selections[index].2));
                    reopened.insert(index);
                    new_line |= index == 0 && main_counter(&text).is_some_and(|n| n > before);
                }
                (_, LogMessage::Error(error)) => panic!("reconnect failed: {:?}", error.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    drop(logs);
    let original = secondary.target("Pod", &peer);
    delete(&mut secondary, &original).await;
    let replacement = emitter(&mut secondary, "SESSION_REPLACEMENT_FORBIDDEN").await;
    assert_ne!(replacement["metadata"]["uid"], original.uid);
    ready_pod(&secondary, &secondary.target("Pod", &replacement)).await;
    let mut logs = open_logs(&selections);
    let mut replaced = false;
    let mut healthy = false;
    tokio::time::timeout(Duration::from_secs(30), async {
        while !replaced || !healthy {
            match next_log(&mut logs, &mut bytes).await {
                (5, LogMessage::Error(error)) => {
                    assert!(matches!(
                        error.kind,
                        ErrorKind::NotFound | ErrorKind::Replaced
                    ));
                    replaced = true;
                }
                (0, LogMessage::Line { .. }) => healthy = true,
                (5, LogMessage::Line { text, .. }) => {
                    assert!(!text.contains("SESSION_REPLACEMENT_FORBIDDEN"))
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    evidence(
        &mut primary,
        "logs-complete",
        json!({"sources":6,"actual_init":true,"actual_ephemeral":true,"multi_pod":true,"two_connections":true,"reconnect_new_line":true,"old_peer_uid":original.uid,"replacement_uid":replacement["metadata"]["uid"],"no_retarget":true,"bytes":bytes}),
    );
    drop(logs);
    permits(&[&primary, &secondary]).await;
}

async fn http_forward(lab: &Lab, original: SessionResource, port: PortChoice) -> String {
    lab.guard().await;
    let resolved = lab
        .connection
        .resolve_forward(original.clone(), port)
        .await
        .unwrap();
    assert_eq!(resolved.port, 8080);
    let resolved_uid = resolved.pod.target.uid.clone();
    let mut forward = lab.connection.forward(resolved.pod, 8080, 0).await.unwrap();
    assert!(forward.local.ip().is_loopback());
    let address = forward.local;
    let body = tokio::time::timeout(Duration::from_secs(10), async {
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        socket
            .write_all(b"GET / HTTP/1.0\r\nHost: fixture\r\n\r\n")
            .await
            .unwrap();
        let mut bytes = Vec::new();
        socket.take(8193).read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.len() <= 8192);
        String::from_utf8(bytes).unwrap()
    })
    .await
    .unwrap();
    assert!(body.starts_with("HTTP/1.0 200") || body.starts_with("HTTP/1.1 200"));
    assert!(body.contains("KITHSCOPE_SESSION_HTTP"));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match forward.events.recv().await.unwrap() {
                ForwardEvent::Accepted => break,
                ForwardEvent::Error(e) => panic!("forward failed: {:?}", e.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    drop(forward);
    permits(&[lab]).await;
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
    resolved_uid
}
#[tokio::test]
#[ignore = "root-only approved direct Pod numeric, Deployment named and Service numeric actual loopback payload"]
async fn non_ui_forward_resolver_variants() {
    let _image = image();
    let mut lab = Lab::start("primary", "kithscope-nonui-forward-variants").await;
    let (deployment, pods) = servers(&mut lab).await;
    let service = create("Service",json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"session-http","namespace":lab.namespace,"labels":lab.labels()},"spec":{"type":"ClusterIP","selector":{"kithscope.test/session":"server"},"ports":[{"name":"web","port":80,"targetPort":"http","protocol":"TCP"}]}}),&mut lab).await;
    for (object, kind, port) in [
        (&pods[0], "Pod", PortChoice::Number(8080)),
        (&deployment, "Deployment", PortChoice::Name("http".into())),
        (&service, "Service", PortChoice::Number(80)),
    ] {
        let resolved_uid = http_forward(&lab, origin(&lab, kind, object), port).await;
        assert!(pods.iter().any(|p| p["metadata"]["uid"] == resolved_uid));
        evidence(
            &mut lab,
            "forward-variant-complete",
            json!({"kind":kind,"original_uid":object["metadata"]["uid"],"resolved_pod_uid":resolved_uid,"remote_port":8080,"actual_http_marker":true,"listener_closed":true}),
        );
    }
    // A separate explicitly replaceable standalone server avoids adopting or
    // manually recreating a controller-generated Pod name.
    let mut standalone = spec(json!(["sh", "-c", "sleep 500"]));
    standalone["containers"][0]["ports"] = json!([{"name":"http","containerPort":8080}]);
    let old = create("Pod",json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"retained-forward","namespace":lab.namespace,"labels":lab.labels()},"spec":standalone.clone()}),&mut lab).await;
    let old_target = lab.target("Pod", &old);
    ready_pod(&lab, &old_target).await;
    let resolved = lab
        .connection
        .resolve_forward(origin(&lab, "Pod", &old), PortChoice::Number(8080))
        .await
        .unwrap();
    let mut retained = lab.connection.forward(resolved.pod, 8080, 0).await.unwrap();
    let address = retained.local;
    delete(&mut lab, &old_target).await;
    let new = create("Pod",json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"retained-forward","namespace":lab.namespace,"labels":lab.labels()},"spec":standalone}),&mut lab).await;
    assert_ne!(new["metadata"]["uid"], old_target.uid);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let ForwardEvent::Error(e) = retained.events.recv().await.unwrap() {
                assert!(matches!(e.kind, ErrorKind::NotFound | ErrorKind::Replaced));
                break;
            }
        }
    })
    .await
    .unwrap();
    drop(retained);
    permits(&[&lab]).await;
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
    evidence(
        &mut lab,
        "forward-original-uid-refused",
        json!({"original_uid":old_target.uid,"replacement_uid":new["metadata"]["uid"],"listener_closed":true}),
    );
}

async fn delete_controller_tree(lab: &mut Lab, deployment: &ResourceTarget) {
    let replicas = lab
        .connection
        .resource_list(
            &lab.resource("ReplicaSet"),
            Some(lab.namespace),
            &ResourceQuery::default(),
            1,
        )
        .await
        .unwrap();
    let mut children = Vec::new();
    let mut replica_uids = BTreeSet::new();
    for replica in replicas.objects {
        if replica["metadata"]["ownerReferences"]
            .as_array()
            .is_some_and(|owners| {
                owners
                    .iter()
                    .any(|o| o["uid"] == deployment.uid && o["controller"] == true)
            })
        {
            assert_eq!(replica["metadata"]["labels"][OWNER], lab.uuid);
            replica_uids.insert(replica["metadata"]["uid"].as_str().unwrap().to_owned());
            children.push(lab.target("ReplicaSet", &replica));
            evidence(
                lab,
                "controller-cleanup-original-child",
                json!({"kind":"ReplicaSet","metadata":replica["metadata"]}),
            );
        }
    }
    assert!(!replica_uids.is_empty());
    let pods = lab
        .connection
        .resource_list(
            &lab.resource("Pod"),
            Some(lab.namespace),
            &ResourceQuery::default(),
            1,
        )
        .await
        .unwrap();
    for pod in pods.objects {
        let owned = pod["metadata"]["ownerReferences"]
            .as_array()
            .is_some_and(|owners| {
                owners.iter().any(|o| {
                    o["controller"] == true
                        && o["uid"]
                            .as_str()
                            .is_some_and(|uid| replica_uids.contains(uid))
                })
            });
        if pod["metadata"]["labels"]["kithscope.test/session"] == "pdb" {
            assert!(
                owned,
                "unexpected matching Pod is never adopted for cleanup"
            );
        }
        if owned {
            assert_eq!(pod["metadata"]["labels"][OWNER], lab.uuid);
            children.push(lab.target("Pod", &pod));
            evidence(
                lab,
                "controller-cleanup-original-child",
                json!({"kind":"Pod","metadata":pod["metadata"]}),
            );
        }
    }
    lab.mutate(Mutation::Delete {
        target: deployment.clone(),
        grace_seconds: Some(1),
        foreground: true,
    })
    .await;
    tokio::time::timeout(Duration::from_secs(60),async {
        loop {
            let mut present = false;
            for target in std::iter::once(deployment).chain(children.iter()) {
                match lab.connection.resource_get(target).await {
                    Err(error) if error.kind == ErrorKind::NotFound => {},
                    Err(error) => panic!("original controller cleanup observation failed: {:?}",error.kind),
                    Ok(_) => present=true,
                }
            }
            if !present { break; }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }).await.expect("foreground controller and original pending/unbound descendants must disappear before uncordon");
    // Also reject a newly generated dependent not present in the pre-delete
    // snapshot. Foreground deletion owns its lifecycle; this is observation only.
    let remaining = lab
        .connection
        .resource_list(
            &lab.resource("ReplicaSet"),
            Some(lab.namespace),
            &ResourceQuery::default(),
            1,
        )
        .await
        .unwrap();
    assert!(!remaining.objects.iter().any(|r| {
        r["metadata"]["ownerReferences"]
            .as_array()
            .is_some_and(|owners| {
                owners
                    .iter()
                    .any(|o| o["uid"] == deployment.uid && o["controller"] == true)
            })
    }));
    let remaining = lab
        .connection
        .resource_list(
            &lab.resource("Pod"),
            Some(lab.namespace),
            &ResourceQuery {
                labels: "kithscope.test/session=pdb".into(),
                ..Default::default()
            },
            1,
        )
        .await
        .unwrap();
    assert!(
        remaining.objects.is_empty(),
        "no pending or unbound controller replacement may survive uncordon"
    );
    evidence(
        lab,
        "foreground-controller-tree-absent",
        json!({"deployment_uid":deployment.uid,"observed_original_descendants":children.len(),"pending_unbound_checked":true}),
    );
}

fn approved_node_pod(object: &Value, namespace: &str, expected: &BTreeSet<String>) -> bool {
    let Some(uid) = object["metadata"]["uid"].as_str() else {
        return false;
    };
    if expected.contains(uid) {
        return object["metadata"]["namespace"] == namespace
            && object["metadata"]["labels"][OWNER] == PRIMARY
            && object["metadata"]["labels"]["kithscope.test/lab"] == LAB
            && object["metadata"]["labels"]["kithscope.test/journey"] == namespace;
    }
    object["metadata"]["namespace"] == "kube-system"
        && object["metadata"]["ownerReferences"]
            .as_array()
            .is_some_and(|owners| {
                owners.len() == 1
                    && owners[0]["apiVersion"] == "apps/v1"
                    && owners[0]["kind"] == "DaemonSet"
                    && owners[0]["controller"] == true
                    && owners[0]["uid"].as_str().is_some_and(|u| !u.is_empty())
            })
}
async fn node_inventory(
    lab: &mut Lab,
    node: &ResourceTarget,
    expected: &BTreeSet<String>,
) -> BTreeSet<String> {
    lab.guard().await;
    assert_eq!(lab.identity["node_uids"][&node.name], node.uid);
    let current = lab.get(node).await;
    assert_eq!(current["metadata"]["labels"][OWNER], PRIMARY);
    assert_eq!(current["metadata"]["labels"]["kithscope.test/lab"], LAB);
    let result = lab
        .connection
        .resource_list(
            &lab.resource("Pod"),
            None,
            &ResourceQuery {
                fields: format!("spec.nodeName={}", node.name),
                ..Default::default()
            },
            1,
        )
        .await
        .unwrap();
    for pod in &result.objects {
        assert_eq!(pod["spec"]["nodeName"], node.name);
        assert!(
            approved_node_pod(pod, lab.namespace, expected),
            "unexpected Pod on drain worker; refuse complete plan"
        );
        if pod["metadata"]["namespace"] == "kube-system" {
            let owner = &pod["metadata"]["ownerReferences"][0];
            // System DaemonSets are only observed/skipped, never adopted for writes.
            let ds = lab
                .connection
                .resolve_reference(
                    &lab.resource("DaemonSet"),
                    Some("kube-system"),
                    owner["name"].as_str().unwrap(),
                    Some(owner["uid"].as_str().unwrap()),
                    1,
                )
                .await
                .unwrap();
            assert_eq!(ds.uid, owner["uid"]);
        }
    }
    evidence(
        lab,
        "complete-worker-inventory",
        json!({"node_uid":node.uid,"pods":result.objects.iter().map(|p|json!({"namespace":p["metadata"]["namespace"],"name":p["metadata"]["name"],"uid":p["metadata"]["uid"],"ownerReferences":p["metadata"]["ownerReferences"]})).collect::<Vec<_>>()}),
    );
    result
        .objects
        .iter()
        .map(|p| p["metadata"]["uid"].as_str().unwrap().to_owned())
        .collect()
}
async fn plan(
    lab: &mut Lab,
    node: &ResourceTarget,
    expected: &BTreeSet<String>,
    options: DrainOptions,
) -> DrainPlan {
    let verified = node_inventory(lab, node, expected).await;
    let skip_system = options.ignore_daemonsets;
    let plan = lab.connection.preview_drain(node, options).await.unwrap();
    for pod in &plan.pods {
        assert!(
            verified.contains(&pod.target.uid),
            "plan includes a UID not verified in complete inventory"
        );
        if expected.contains(&pod.target.uid) {
            assert!(
                !pod.skip,
                "owned test Pods must be explicit eviction targets"
            );
        } else if skip_system {
            assert!(pod.skip, "verified system DaemonSets must be skipped");
        }
    }
    evidence(
        lab,
        "reviewed-drain-identities",
        json!({"node_uid":node.uid,"pods":plan.pods.iter().map(|p| json!({"uid":p.target.uid,"resource_version":p.resource_version,"skip":p.skip})).collect::<Vec<_>>()}),
    );
    plan
}
async fn drain_events(session: &mut crate::operations::DrainSession) -> Vec<DrainEvent> {
    tokio::time::timeout(Duration::from_secs(100), async {
        let mut events = Vec::new();
        while let Some(event) = session.events.recv().await {
            let done = matches!(event, DrainEvent::Finished | DrainEvent::Error(_));
            events.push(event);
            assert!(events.len() <= 32);
            if done {
                break;
            }
        }
        events
    })
    .await
    .unwrap()
}
fn options() -> DrainOptions {
    DrainOptions {
        ignore_daemonsets: true,
        allow_unmanaged: true,
        allow_empty_dir: true,
        grace_seconds: Some(1),
    }
}
#[tokio::test]
#[ignore = "root-only LAST after providers/source/workflow cleanup; exact owned worker drain/PDB/emptyDir"]
async fn non_ui_owned_worker_drain_pdb_and_ephemeral_storage() {
    let _image = image();
    let mut lab = Lab::start("primary", "kithscope-nonui-worker-drain").await;
    let worker = "kithscope-nonui-8221c5d1-worker";
    let node = lab
        .connection
        .resolve_reference(
            &lab.resource("Node"),
            None,
            worker,
            Some(lab.identity["node_uids"][worker].as_str().unwrap()),
            1,
        )
        .await
        .unwrap();
    let mut expected = BTreeSet::new();
    // This must fail before fixture creation if any unrelated workload remains.
    node_inventory(&mut lab, &node, &expected).await;
    let mut template = spec(json!(["sleep", "500"]));
    template["restartPolicy"] = json!("Always");
    template
        .as_object_mut()
        .unwrap()
        .remove("activeDeadlineSeconds");
    template["nodeSelector"] = json!({"kubernetes.io/hostname":worker});
    let deployment=create("Deployment",json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"aa-pdb-protected","namespace":lab.namespace,"labels":lab.labels()},"spec":{"replicas":1,"revisionHistoryLimit":1,"selector":{"matchLabels":{"kithscope.test/session":"pdb"}},"template":{"metadata":{"labels":merged_labels(&lab,"pdb")},"spec":template}}}),&mut lab).await;
    let deployment_target = lab.target("Deployment", &deployment);
    lab.wait(&deployment_target, |p| {
        crate::operations::rollout_status(p).state == RolloutState::Complete
    })
    .await;
    let pods = owned_pods(&lab, &deployment).await;
    assert_eq!(pods.len(), 1);
    let protected_uid = pods[0]["metadata"]["uid"].as_str().unwrap().to_owned();
    let protected_name = pods[0]["metadata"]["name"].as_str().unwrap().to_owned();
    expected.insert(protected_uid.clone());
    evidence(
        &mut lab,
        "drain-owned-controller-child",
        json!({"deployment_uid":deployment_target.uid,"pod_uid":protected_uid,"pod_name":protected_name,"metadata":pods[0]["metadata"]}),
    );
    let pdb=create("PodDisruptionBudget",json!({"apiVersion":"policy/v1","kind":"PodDisruptionBudget","metadata":{"name":"protected","namespace":lab.namespace,"labels":lab.labels()},"spec":{"minAvailable":1,"selector":{"matchLabels":{"kithscope.test/session":"pdb"}}}}),&mut lab).await;
    let pdb_target = lab.target("PodDisruptionBudget", &pdb);
    lab.wait(&pdb_target, |p| {
        p["status"]["observedGeneration"] == p["metadata"]["generation"]
            && p["status"]["currentHealthy"] == 1
            && p["status"]["disruptionsAllowed"] == 0
    })
    .await;
    let mut empty = spec(json!([
        "sh",
        "-c",
        "printf 'KITHSCOPE_EMPTYDIR_MARKER\\n' > /data/proof; cat /data/proof; sleep 500"
    ]));
    empty["nodeName"] = json!(worker);
    empty["volumes"] = json!([{"name":"bounded","emptyDir":{"sizeLimit":"8Mi"}}]);
    empty["containers"][0]["volumeMounts"] = json!([{"name":"bounded","mountPath":"/data"}]);
    let storage=create("Pod",json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"zz-emptydir","namespace":lab.namespace,"labels":lab.labels()},"spec":empty}),&mut lab).await;
    let storage_target = lab.target("Pod", &storage);
    let current = ready_pod(&lab, &storage_target).await;
    assert_eq!(
        current["spec"]["volumes"][0]["emptyDir"]["sizeLimit"],
        "8Mi"
    );
    expected.insert(storage_target.uid.clone());
    let mut storage_logs = lab.connection.logs(
        pod_target(&lab, &storage, "fixture").target,
        "fixture".into(),
        false,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match storage_logs.receiver.recv().await.unwrap() {
                LogMessage::Line { text, truncated } => {
                    assert!(!truncated);
                    if text.contains("KITHSCOPE_EMPTYDIR_MARKER") {
                        break;
                    }
                }
                LogMessage::Error(e) => panic!("storage marker failed: {:?}", e.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    drop(storage_logs);
    permits(&[&lab]).await;
    let blocked = plan(&mut lab, &node, &expected, DrainOptions::default()).await;
    assert!(blocked.blockers.iter().any(|b| b.contains("emptyDir")));
    assert!(blocked.blockers.iter().any(|b| b.contains("unmanaged")));
    assert!(lab.connection.drain(blocked).is_err());
    let reviewed = plan(&mut lab, &node, &expected, options()).await;
    assert!(reviewed.blockers.is_empty());
    assert_eq!(
        reviewed.pods.iter().find(|p| !p.skip).unwrap().target.uid,
        protected_uid,
        "PDB Pod must be attempted first"
    );
    // Guard/inventory precede preview; production rechecks original UID/RV
    // immediately before each request. No transport rewriting or automatic retry.
    let mut session = lab.connection.drain(reviewed).unwrap();
    let events = drain_events(&mut session).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DrainEvent::CordonAccepted))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,DrainEvent::Error(error) if error.kind==ErrorKind::RateLimited))
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DrainEvent::EvictionAccepted(_)))
    );
    drop(session);
    permits(&[&lab]).await;
    assert_eq!(
        lab.get(&storage_target).await["metadata"]["uid"],
        storage_target.uid
    );
    let protected_target = lab.target("Pod", &pods[0]);
    assert_eq!(
        lab.get(&protected_target).await["metadata"]["uid"],
        protected_uid
    );
    evidence(
        &mut lab,
        "pdb-real-429-no-force",
        json!({"node_uid":node.uid,"protected_uid":protected_uid,"emptydir_uid":storage_target.uid}),
    );
    // Explicit cancellation preserves accepted cordon; the PDB prevents eviction
    // while the cancellation observation races the worker's read-only preflight.
    let reviewed = plan(&mut lab, &node, &expected, options()).await;
    let mut session = lab.connection.drain(reviewed).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                session.events.recv().await.unwrap(),
                DrainEvent::CordonAccepted
            ) {
                break;
            }
        }
    })
    .await
    .unwrap();
    session.cancel();
    drop(session);
    permits(&[&lab]).await;
    assert_eq!(lab.get(&node).await["spec"]["unschedulable"], true);
    assert_eq!(
        lab.get(&protected_target).await["metadata"]["uid"],
        protected_uid
    );
    lab.mutate(Mutation::MergePatch {
        target: pdb_target.clone(),
        patch: json!({"spec":{"minAvailable":0}}),
    })
    .await;
    lab.wait(&pdb_target, |p| {
        p["status"]["observedGeneration"] == p["metadata"]["generation"]
            && p["status"]["disruptionsAllowed"] == 1
    })
    .await;
    let reviewed = plan(&mut lab, &node, &expected, options()).await;
    let mut late_spec = spec(json!(["sleep", "500"]));
    late_spec["nodeName"] = json!(worker);
    let late=create("Pod",json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"late-unreviewed","namespace":lab.namespace,"labels":lab.labels()},"spec":late_spec}),&mut lab).await;
    let late_target = lab.target("Pod", &late);
    expected.insert(late_target.uid.clone());
    node_inventory(&mut lab, &node, &expected).await;
    let mut session = lab.connection.drain(reviewed).unwrap();
    let events = drain_events(&mut session).await;
    assert!(events.iter().any(|e|matches!(e,DrainEvent::NeedsReview(targets) if targets.iter().any(|t|t.uid==late_target.uid))));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DrainEvent::EvictionAccepted(_)))
    );
    drop(session);
    permits(&[&lab]).await;
    delete(&mut lab, &late_target).await;
    expected.remove(&late_target.uid);
    let reviewed = plan(&mut lab, &node, &expected, options()).await;
    let mut session = lab.connection.drain(reviewed).unwrap();
    let events = drain_events(&mut session).await;
    assert!(matches!(events.last(), Some(DrainEvent::Finished)));
    for uid in [&protected_uid, &storage_target.uid] {
        assert!(
            events
                .iter()
                .any(|e| matches!(e,DrainEvent::EvictionAccepted(t) if &t.uid==uid))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e,DrainEvent::PodTerminated(t) if &t.uid==uid))
        );
    }
    drop(session);
    permits(&[&lab]).await;
    // Delete the controller before uncordon so its replacement cannot start on
    // this worker. Namespace/controller-child cleanup remains root's journaled step.
    delete_controller_tree(&mut lab, &deployment_target).await;
    delete(&mut lab, &pdb_target).await;
    let empty = BTreeSet::new();
    node_inventory(&mut lab, &node, &empty).await;
    lab.mutate(Mutation::Cordon {
        target: node.clone(),
        unschedulable: false,
    })
    .await;
    assert_ne!(lab.get(&node).await["spec"]["unschedulable"], true);
    evidence(
        &mut lab,
        "owned-worker-drain-complete",
        json!({"node_uid":node.uid,"pdb_429":true,"cancel_preserved_cordon":true,"late_uid_needs_review":true,"observed_original_termination":true,"emptydir_marker":true,"explicit_uncordon":true}),
    );
}

#[test]
fn node_inventory_requires_exact_approved_uid_labels_and_system_owner() {
    let mut expected = BTreeSet::new();
    expected.insert("pod-old".into());
    let good = json!({"metadata":{"uid":"pod-old","namespace":"owned","labels":{OWNER:PRIMARY,"kithscope.test/lab":LAB,"kithscope.test/journey":"owned"}}});
    assert!(approved_node_pod(&good, "owned", &expected));
    for (pointer, value) in [
        ("/metadata/uid", "replacement"),
        ("/metadata/namespace", "other"),
        ("/metadata/labels/kithscope.test~1owner", "foreign"),
        ("/metadata/labels/kithscope.test~1journey", "other"),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(pointer).unwrap() = json!(value);
        assert!(!approved_node_pod(&bad, "owned", &expected));
    }
    let ds = json!({"metadata":{"uid":"system-pod","namespace":"kube-system","ownerReferences":[{"apiVersion":"apps/v1","kind":"DaemonSet","controller":true,"uid":"ds-uid"}]}});
    assert!(approved_node_pod(&ds, "owned", &expected));
    let mut bad = ds.clone();
    bad["metadata"]["ownerReferences"][0]["controller"] = json!(false);
    assert!(!approved_node_pod(&bad, "owned", &expected));
    let mut bad = ds;
    bad["metadata"]["ownerReferences"][0]["uid"] = json!("");
    assert!(!approved_node_pod(&bad, "owned", &expected));
}
#[test]
fn log_counter_uses_actual_marker_not_reconnect_notice() {
    assert_eq!(
        main_counter("2026-11-07T00:00:00Z SESSION_MAIN_42"),
        Some(42)
    );
    assert_eq!(
        main_counter("[explicit reconnect: possible gap and overlapping history]"),
        None
    );
    assert_eq!(main_counter("SESSION_MAIN_invalid"), None);
}
