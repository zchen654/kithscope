//! Original recorded Prometheus Service through the unmodified production proxy.
use super::*;
use crate::metrics::{
    HistoricalMetrics, MetricState, MetricsSourceIdentity, Prometheus, PrometheusRange,
};
use sha2::Digest;

fn range(expression: &str) -> PrometheusRange {
    let end = chrono::Utc::now().timestamp();
    PrometheusRange {
        expression: expression.into(),
        start: end - 120,
        end,
        step_seconds: 15,
    }
}
async fn available(source: &Prometheus) -> HistoricalMetrics {
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match source.query_range(&range("up{job=\"prometheus\"}")).await {
                Ok(history)
                    if history.state == MetricState::Available
                        && history.series.iter().any(|s| {
                            s.samples
                                .iter()
                                .filter(|(_, v)| v.is_some_and(f64::is_finite))
                                .count()
                                >= 2
                        }) =>
                {
                    return history;
                }
                Ok(history) => assert!(matches!(
                    history.state,
                    MetricState::Available | MetricState::Missing
                )),
                Err(error) => assert_eq!(
                    error.kind,
                    ErrorKind::Offline,
                    "only transient provider readiness may be observed again"
                ),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .expect("two actual finite self-scrape query samples did not become available")
}
pub(super) async fn provider_guard(lab: &Lab, namespace: &ResourceTarget) {
    lab.guard().await;
    let current = lab.connection.resource_get(namespace).await.unwrap();
    assert_eq!(current["metadata"]["labels"][OWNER], PRIMARY);
    assert_eq!(current["metadata"]["labels"]["kithscope.test/lab"], LAB);
}
pub(super) async fn provider_write(
    lab: &mut Lab,
    namespace: &ResourceTarget,
    mutation: Mutation,
) -> Value {
    provider_guard(lab, namespace).await;
    let review = lab.connection.preview_mutation(mutation, 1).await.unwrap();
    provider_guard(lab, namespace).await;
    match lab.connection.apply_mutation(&review).await.unwrap() {
        MutationOutcome::Accepted { object, .. } => {
            lab.record("provider-fixture-accepted", &object);
            object
        }
        MutationOutcome::Unknown { .. } => {
            panic!("unknown provider fixture outcome; preserve original UIDs, never replay")
        }
    }
}
pub(super) fn create(
    lab: &Lab,
    namespace: &ResourceTarget,
    kind: &str,
    name: &str,
    fields: Value,
) -> Mutation {
    let resource = lab.resource(kind);
    let mut object = json!({"apiVersion":resource.api_version(),"kind":kind,"metadata":{"name":name,"namespace":namespace.name,"labels":lab.labels()}});
    object
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    Mutation::Create {
        resource,
        namespace: Some(namespace.name.clone()),
        object,
    }
}

#[tokio::test]
#[ignore = "root-only installed recorded Prometheus; actual Service proxy, scoped denial and explicit own-Service replacement"]
async fn non_ui_prometheus_provider() {
    let mut lab = Lab::start("primary", "kithscope-nonui-history").await;
    let state = root().join("native/artifacts/non-ui-lab-20261107");
    let (_, bytes) =
        read_regular_bytes(&state.join("provider-02-prometheus.json"), 64 * 1024, false).unwrap();
    let ledger: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(ledger["stage"], "02-prometheus");
    assert_eq!(ledger["status"], "installed");
    let manifest =
        std::fs::read(root().join("native/non-ui-lab/providers/rendered/02-prometheus.yaml"))
            .unwrap();
    assert_eq!(
        ledger["manifest_sha256"],
        format!("{:x}", sha2::Sha256::digest(manifest))
    );
    let objects = ledger["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 4);
    let mut namespace = None;
    let mut service = None;
    for object in objects {
        let resource = lab
            .discovery
            .resources
            .iter()
            .find(|r| r.kind == object["kind"] && r.api_version() == object["apiVersion"])
            .unwrap();
        let target = lab
            .connection
            .resolve_reference(
                resource,
                object["namespace"].as_str(),
                object["name"].as_str().unwrap(),
                Some(object["uid"].as_str().unwrap()),
                1,
            )
            .await
            .unwrap();
        let current = lab.connection.resource_get(&target).await.unwrap();
        assert_eq!(current["metadata"]["labels"][OWNER], PRIMARY);
        assert_eq!(current["metadata"]["labels"]["kithscope.test/lab"], LAB);
        if target.resource.kind == "Namespace" {
            assert_eq!(target.name, "kithscope-prometheus");
            namespace = Some(target.clone());
        }
        if target.resource.kind == "Service" {
            assert_eq!(target.name, "prometheus");
            service = Some(target);
        }
        lab.record("provider-original-uid-verified", &current);
    }
    let namespace = namespace.unwrap();
    let service = service.unwrap();
    assert_eq!(service.namespace.as_deref(), Some(namespace.name.as_str()));
    provider_guard(&lab, &namespace).await;
    let source = Prometheus::through_service(
        lab.connection.clone(),
        namespace.name.clone(),
        service.name.clone(),
        service.uid.clone(),
        "http".into(),
        String::new(),
    )
    .await
    .unwrap();
    assert!(
        matches!(source.source_identity(),MetricsSourceIdentity::KubernetesService{uid,..} if uid==service.uid)
    );
    let history = available(&source).await;
    assert!(history.series.iter().any(|s| {
        s.labels.get("job").map(String::as_str) == Some("prometheus")
            && s.samples
                .iter()
                .filter(|(t, v)| t.is_finite() && v.is_some_and(|v| v.is_finite() && v == 1.))
                .count()
                >= 2
    }));
    let missing = source
        .query_range(&range("up{job=\"kithscope-nonexistent-fixture\"}"))
        .await
        .unwrap();
    assert_eq!(missing.state, MetricState::Missing);
    assert!(missing.series.is_empty());
    let nan = source.query_range(&range("vector(0/0)")).await.unwrap();
    assert!(!nan.series.is_empty());
    assert!(
        nan.series
            .iter()
            .all(|s| !s.samples.is_empty() && s.samples.iter().all(|(_, v)| v.is_none()))
    );
    let mut invalid = range("up");
    invalid.step_seconds = 0;
    assert_eq!(
        source.query_range(&invalid).await.unwrap_err().kind,
        ErrorKind::Validation
    );
    let account=lab.create("ServiceAccount",json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"history-denied","namespace":lab.namespace,"labels":lab.labels()},"automountServiceAccountToken":false})).await;
    lab.record("owned-impersonated-serviceaccount", &account);
    let role = create(
        &lab,
        &namespace,
        "Role",
        "kithscope-history-get-only",
        json!({"rules":[{"apiGroups":[""],"resources":["services"],"resourceNames":["prometheus"],"verbs":["get"]}]}),
    );
    let role = provider_write(&mut lab, &namespace, role).await;
    let role = lab.target("Role", &role);
    let binding = create(
        &lab,
        &namespace,
        "RoleBinding",
        "kithscope-history-get-only",
        json!({"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":"kithscope-history-get-only"},"subjects":[{"kind":"ServiceAccount","name":"history-denied","namespace":lab.namespace}]}),
    );
    let binding = provider_write(&mut lab, &namespace, binding).await;
    let binding = lab.target("RoleBinding", &binding);
    provider_guard(&lab, &namespace).await;
    let mut config: Value = serde_saphyr::from_str(
        &std::fs::read_to_string(lab.identity["kubeconfig"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    config["users"][0]["user"]["as"] = json!(format!(
        "system:serviceaccount:{}:history-denied",
        lab.namespace
    ));
    let path = lab.directory.join("history-get-only.kubeconfig");
    save(&path, serde_saphyr::to_string(&config).unwrap().as_bytes());
    let denied = Connection::load(path, lab.connection.context.as_ref(), 2)
        .await
        .unwrap();
    assert_eq!(denied.endpoint, lab.connection.endpoint);
    let denied = Prometheus::through_service(
        denied,
        namespace.name.clone(),
        service.name.clone(),
        service.uid.clone(),
        "http".into(),
        String::new(),
    )
    .await
    .unwrap();
    let denied = denied.query_range(&range("up")).await.unwrap();
    assert_eq!(denied.state, MetricState::Denied);
    assert!(denied.series.is_empty());
    let probe = || {
        create(
            &lab,
            &namespace,
            "Service",
            "prometheus-identity-probe",
            json!({"spec":{"type":"ClusterIP","selector":{"app":"kithscope-prometheus"},"ports":[{"name":"http","port":9090,"targetPort":"http","protocol":"TCP"}]}}),
        )
    };
    let probe = probe();
    let probe = provider_write(&mut lab, &namespace, probe).await;
    let original = lab.target("Service", &probe);
    let captured = Prometheus::through_service(
        lab.connection.clone(),
        namespace.name.clone(),
        original.name.clone(),
        original.uid.clone(),
        "http".into(),
        String::new(),
    )
    .await
    .unwrap();
    available(&captured).await;
    provider_write(
        &mut lab,
        &namespace,
        Mutation::Delete {
            target: original.clone(),
            grace_seconds: None,
            foreground: false,
        },
    )
    .await;
    assert_eq!(
        lab.connection
            .resource_get(&original)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    // Explicit planned replacement of only this new fixture Service; the
    // recorded original provider Service and its ledger are never modified.
    let replacement = create(
        &lab,
        &namespace,
        "Service",
        "prometheus-identity-probe",
        json!({"spec":{"type":"ClusterIP","selector":{"app":"kithscope-prometheus"},"ports":[{"name":"http","port":9090,"targetPort":"http","protocol":"TCP"}]}}),
    );
    let replacement = provider_write(&mut lab, &namespace, replacement).await;
    let replacement = lab.target("Service", &replacement);
    assert_ne!(replacement.uid, original.uid);
    assert_eq!(
        captured.query_range(&range("up")).await.unwrap_err().kind,
        ErrorKind::Replaced
    );
    for target in [replacement, binding, role] {
        provider_write(
            &mut lab,
            &namespace,
            Mutation::Delete {
                target: target.clone(),
                grace_seconds: None,
                foreground: false,
            },
        )
        .await;
        assert_eq!(
            lab.connection.resource_get(&target).await.unwrap_err().kind,
            ErrorKind::NotFound
        );
    }
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let mut remaining = 0;
            for kind in ["EndpointSlice", "Endpoints"] {
                if let Some(resource) = lab.discovery.resources.iter().find(|r| r.kind == kind) {
                    let query = if kind == "EndpointSlice" {
                        ResourceQuery {
                            labels: "kubernetes.io/service-name=prometheus-identity-probe".into(),
                            ..Default::default()
                        }
                    } else {
                        ResourceQuery {
                            fields: "metadata.name=prometheus-identity-probe".into(),
                            ..Default::default()
                        }
                    };
                    remaining += lab
                        .connection
                        .resource_list(resource, Some(&namespace.name), &query, 1)
                        .await
                        .unwrap()
                        .objects
                        .len();
                }
            }
            if remaining == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("owned probe Service generated endpoints must be removed");
    let current = lab.connection.resource_get(&service).await.unwrap();
    assert_eq!(current["metadata"]["uid"], service.uid);
    let evidence = json!({"phase":"prometheus-complete","namespace_uid":namespace.uid,"original_service_uid":service.uid,"series":history.series.len(),"finite_self_scrape_history":true,"actual_no_data":true,"actual_nan_preserved_as_none":true,"actual_get_only_sa_proxy_denied":true,"own_probe_original_uid":original.uid,"actual_own_probe_replacement_rejected":true,"probe_and_rbac_cleanup":true});
    println!("{evidence}");
    writeln!(lab.receipt, "{evidence}").unwrap();
    lab.receipt.sync_all().unwrap();
}
