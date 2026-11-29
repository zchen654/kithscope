//! Recorded owned GitOps providers through unchanged production services.
use super::prometheus_live_tests::{create, provider_guard, provider_write};
use super::*;
use crate::ecosystem::{EcosystemAction, EcosystemHealth};

async fn recorded(lab: &Lab, file: &str) -> Vec<ResourceTarget> {
    let path = root()
        .join("native/artifacts/non-ui-lab-20261107")
        .join(file);
    let (_, bytes) = read_regular_bytes(&path, 256 * 1024, false).unwrap();
    let ledger: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(ledger["status"], "installed");
    let objects = ledger["objects"].as_array().unwrap();
    assert!(!objects.is_empty() && objects.len() <= 128);
    let mut targets = Vec::new();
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
        let current = lab.get(&target).await;
        assert_eq!(current["metadata"]["labels"][OWNER], PRIMARY);
        assert_eq!(current["metadata"]["labels"]["kithscope.test/lab"], LAB);
        targets.push(target);
    }
    targets
}
fn target<'a>(targets: &'a [ResourceTarget], kind: &str, name: &str) -> &'a ResourceTarget {
    targets
        .iter()
        .find(|t| t.resource.kind == kind && t.name == name)
        .unwrap()
}
async fn action(
    lab: &mut Lab,
    namespace: &ResourceTarget,
    target: &ResourceTarget,
    action: EcosystemAction,
) -> Value {
    provider_guard(lab, namespace).await;
    let preview = lab
        .connection
        .prepare_ecosystem_action(target, action)
        .await
        .unwrap();
    let result = preview.apply().await.unwrap();
    assert_eq!(
        preview.apply().await.unwrap_err().kind,
        ErrorKind::Conflict,
        "one reviewed action must remain single-use"
    );
    lab.record("controller-action-accepted", &result);
    result
}
async fn absent(lab: &Lab, kind: &str, namespace: &str, name: &str) {
    assert_eq!(
        lab.connection
            .resolve_reference(&lab.resource(kind), Some(namespace), name, None, 1)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound,
        "new fixture names must be absent; no adoption"
    );
}
async fn erase(lab: &mut Lab, namespace: &ResourceTarget, target: ResourceTarget) {
    provider_write(
        lab,
        namespace,
        Mutation::Delete {
            target: target.clone(),
            grace_seconds: None,
            foreground: false,
        },
    )
    .await;
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            match lab.connection.resource_get(&target).await {
                Err(error) if error.kind == ErrorKind::NotFound => break,
                Err(error) => panic!("original UID deletion observation failed: {:?}", error.kind),
                Ok(_) => tokio::time::sleep(Duration::from_millis(250)).await,
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "root-only recorded Argo Core/project/source prerequisites; unchanged production manual sync and refresh"]
async fn non_ui_argocd_provider() {
    let mut lab = Lab::start("primary", "kithscope-nonui-argo").await;
    let sources = recorded(&lab, "provider-owned-source.json").await;
    assert_eq!(sources.len(), 7);
    let gitops = target(&sources, "Namespace", "kithscope-gitops").clone();
    lab.original_namespaces = vec![
        target(&sources, "Namespace", "kithscope-nonui-source").clone(),
        gitops.clone(),
    ];
    let controllers = recorded(&lab, "provider-03-argocd-core.json").await;
    let argocd = target(&controllers, "Namespace", "argocd").clone();
    let projects = recorded(&lab, "provider-03-argocd-project.json").await;
    let project = target(&projects, "AppProject", "kithscope-non-ui-lab");
    assert_eq!(project.namespace.as_deref(), Some("argocd"));
    let index: Value = serde_json::from_slice(
        &std::fs::read(root().join("native/non-ui-lab/sources/prepared/SOURCE_INDEX.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(index["owner_uuid"], PRIMARY);
    let url = index["git_url"].as_str().unwrap();
    assert_eq!(
        url,
        "http://kithscope-owned-source.kithscope-nonui-source.svc.cluster.local:8080/repo.git"
    );
    let commit = index["commits"]["one"].as_str().unwrap();
    assert_eq!(commit.len(), 40);
    assert!(commit.bytes().all(|b| b.is_ascii_hexdigit()));
    let project = lab.get(project).await;
    assert_eq!(project["spec"]["sourceRepos"], json!([url]));
    assert_eq!(
        project["spec"]["destinations"],
        json!([{"server":"https://kubernetes.default.svc","namespace":"kithscope-gitops"}])
    );
    assert_eq!(project["spec"]["clusterResourceWhitelist"], json!([]));
    assert_eq!(
        project["spec"]["namespaceResourceWhitelist"],
        json!([{"group":"","kind":"ConfigMap"}])
    );
    absent(&lab, "Application", "argocd", "kithscope-argo-proof").await;
    absent(&lab, "Application", "argocd", "kithscope-argo-bad-path").await;
    absent(
        &lab,
        "ConfigMap",
        "kithscope-gitops",
        "kithscope-argo-proof",
    )
    .await;
    let application = create(
        &lab,
        &argocd,
        "Application",
        "kithscope-argo-proof",
        json!({"spec":{"project":"kithscope-non-ui-lab","source":{"repoURL":url,"path":"argo","targetRevision":commit},"destination":{"server":"https://kubernetes.default.svc","namespace":"kithscope-gitops"}}}),
    );
    let application = provider_write(&mut lab, &argocd, application).await;
    let application = lab.target("Application", &application);
    action(
        &mut lab,
        &argocd,
        &application,
        EcosystemAction::ArgoSync {
            revision: Some(commit.into()),
            prune: false,
        },
    )
    .await;
    let completed = lab
        .wait(&application, |v| {
            v["status"]["operationState"]["phase"] == "Succeeded"
                && v["status"]["sync"]["revision"] == commit
                && v["status"]["sync"]["status"] == "Synced"
        })
        .await;
    let view = lab.connection.ecosystem(&application).await.unwrap();
    assert!(
        matches!(view.health,EcosystemHealth::Argo{sync:Some(ref s),revision:Some(ref r),operation_phase:Some(ref p),..} if s=="Synced"&&r==commit&&p=="Succeeded")
    );
    assert!(view.references.iter().any(|r| r.kind == "ConfigMap"
        && r.name == "kithscope-argo-proof"
        && r.namespace.as_deref() == Some("kithscope-gitops")));
    let rendered = lab
        .connection
        .resolve_reference(
            &lab.resource("ConfigMap"),
            Some("kithscope-gitops"),
            "kithscope-argo-proof",
            None,
            1,
        )
        .await
        .unwrap();
    let value = lab
        .connection
        .resource_values(&rendered, ValueAccess::ExplicitValues)
        .await
        .unwrap();
    assert_eq!(value["data"]["value"], "one");
    assert_eq!(value["metadata"]["labels"][OWNER], PRIMARY);
    lab.record("original-rendered-configmap", &value);
    for hard in [false, true] {
        let before = lab.get(&application).await["status"]["reconciledAt"].clone();
        let accepted = action(
            &mut lab,
            &argocd,
            &application,
            EcosystemAction::ArgoRefresh { hard },
        )
        .await;
        assert_eq!(
            accepted["metadata"]["annotations"]["argocd.argoproj.io/refresh"],
            if hard { "hard" } else { "normal" }
        );
        let acknowledged = lab
            .wait(&application, |v| {
                v["metadata"]["annotations"]["argocd.argoproj.io/refresh"].is_null()
                    && v["status"]["reconciledAt"].is_string()
                    && v["status"]["sync"]["revision"] == commit
            })
            .await;
        assert!(
            acknowledged["status"]["reconciledAt"].as_str().unwrap() >= before.as_str().unwrap(),
            "controller consumes the request; timestamps can share second precision"
        );
        lab.record(
            if hard {
                "hard-refresh-acknowledged"
            } else {
                "normal-refresh-acknowledged"
            },
            &acknowledged,
        );
    }
    let bad = create(
        &lab,
        &argocd,
        "Application",
        "kithscope-argo-bad-path",
        json!({"spec":{"project":"kithscope-non-ui-lab","source":{"repoURL":url,"path":"missing-owned-fixture-path","targetRevision":commit},"destination":{"server":"https://kubernetes.default.svc","namespace":"kithscope-gitops"}}}),
    );
    let bad = provider_write(&mut lab, &argocd, bad).await;
    let bad = lab.target("Application", &bad);
    let failed = lab
        .wait(&bad, |v| {
            v["status"]["conditions"]
                .as_array()
                .is_some_and(|c| c.iter().any(|c| c["type"] == "ComparisonError"))
        })
        .await;
    lab.record("actual-bad-path-condition", &failed);
    let account=lab.create("ServiceAccount",json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"argo-denied","namespace":lab.namespace,"labels":lab.labels()},"automountServiceAccountToken":false})).await;
    lab.record("owned-impersonated-reader", &account);
    let role = create(
        &lab,
        &argocd,
        "Role",
        "kithscope-argo-get-only",
        json!({"rules":[{"apiGroups":["argoproj.io"],"resources":["applications"],"resourceNames":["kithscope-argo-proof"],"verbs":["get"]}]}),
    );
    let role = provider_write(&mut lab, &argocd, role).await;
    let role = lab.target("Role", &role);
    let binding = create(
        &lab,
        &argocd,
        "RoleBinding",
        "kithscope-argo-get-only",
        json!({"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":"kithscope-argo-get-only"},"subjects":[{"kind":"ServiceAccount","name":"argo-denied","namespace":lab.namespace}]}),
    );
    let binding = provider_write(&mut lab, &argocd, binding).await;
    let binding = lab.target("RoleBinding", &binding);
    provider_guard(&lab, &argocd).await;
    let mut config: Value = serde_saphyr::from_str(
        &std::fs::read_to_string(lab.identity["kubeconfig"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    config["users"][0]["user"]["as"] = json!(format!(
        "system:serviceaccount:{}:argo-denied",
        lab.namespace
    ));
    let path = lab.directory.join("argo-get-only.kubeconfig");
    save(&path, serde_saphyr::to_string(&config).unwrap().as_bytes());
    let denied = Connection::load(path, lab.connection.context.as_ref(), 2)
        .await
        .unwrap();
    assert_eq!(denied.endpoint, lab.connection.endpoint);
    let denied_target = ResourceTarget {
        stamp: denied.stamp(1),
        ..application.clone()
    };
    assert_eq!(
        denied
            .prepare_ecosystem_action(&denied_target, EcosystemAction::ArgoRefresh { hard: false })
            .await
            .err()
            .unwrap()
            .kind,
        ErrorKind::Forbidden
    );
    assert!(
        lab.get(&application).await["metadata"]["finalizers"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "only selected noncascading policy is permitted"
    );
    erase(&mut lab, &argocd, application).await;
    assert_eq!(
        lab.get(&rendered).await["metadata"]["uid"],
        rendered.uid,
        "noncascading Application delete retains the original rendered object"
    );
    erase(&mut lab, &gitops, rendered).await;
    for target in [bad, binding, role] {
        erase(&mut lab, &argocd, target).await;
    }
    lab.record("argocd-complete", &completed);
}
fn ready(value: &Value) -> bool {
    let Some(generation) = value["metadata"]["generation"].as_i64() else {
        return false;
    };
    value["status"]["conditions"]
        .as_array()
        .is_some_and(|conditions| {
            conditions.iter().any(|c| {
                c["type"] == "Ready"
                    && c["status"] == "True"
                    && c["observedGeneration"]
                        .as_i64()
                        .or_else(|| value["status"]["observedGeneration"].as_i64())
                        .is_some_and(|v| v >= generation)
            })
        })
}
async fn reconcile(lab: &mut Lab, namespace: &ResourceTarget, target: &ResourceTarget) {
    let accepted = action(lab, namespace, target, EcosystemAction::FluxReconcile).await;
    let requested = accepted["metadata"]["annotations"]["reconcile.fluxcd.io/requestedAt"]
        .as_str()
        .unwrap()
        .to_owned();
    let acknowledged = lab
        .wait(target, |v| {
            v["status"]["lastHandledReconcileAt"] == requested && ready(v)
        })
        .await;
    lab.record("flux-reconcile-acknowledged", &acknowledged);
}
async fn suspended(lab: &mut Lab, namespace: &ResourceTarget, target: &ResourceTarget) {
    for suspended in [true, false] {
        action(
            lab,
            namespace,
            target,
            EcosystemAction::FluxSuspend(suspended),
        )
        .await;
        let current = lab.get(target).await;
        assert_eq!(current["spec"]["suspend"], suspended);
        assert!(
            matches!(lab.connection.ecosystem(target).await.unwrap().health,EcosystemHealth::Flux{suspended:value,..} if value==suspended)
        );
        if !suspended {
            lab.wait(target, ready).await;
        }
    }
}
#[tokio::test]
#[ignore = "root-only installed recorded Flux/source; actual Ready/revisions/reconcile/suspend and owned cleanup"]
async fn non_ui_flux_provider() {
    let mut lab = Lab::start("primary", "kithscope-nonui-flux").await;
    let sources = recorded(&lab, "provider-owned-source.json").await;
    assert_eq!(sources.len(), 7);
    let gitops = target(&sources, "Namespace", "kithscope-gitops").clone();
    lab.original_namespaces = vec![
        target(&sources, "Namespace", "kithscope-nonui-source").clone(),
        gitops.clone(),
    ];
    let controllers = recorded(&lab, "provider-04-flux.json").await;
    assert!(
        controllers
            .iter()
            .any(|t| t.resource.kind == "Namespace" && t.name == "flux-system")
    );
    let index: Value = serde_json::from_slice(
        &std::fs::read(root().join("native/non-ui-lab/sources/prepared/SOURCE_INDEX.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(index["owner_uuid"], PRIMARY);
    let git = index["git_url"].as_str().unwrap();
    assert_eq!(
        git,
        "http://kithscope-owned-source.kithscope-nonui-source.svc.cluster.local:8080/repo.git"
    );
    let chart_url = index["chart_url"].as_str().unwrap();
    assert_eq!(
        chart_url,
        "http://kithscope-owned-source.kithscope-nonui-source.svc.cluster.local:8080/charts"
    );
    let commit = index["commits"]["one"].as_str().unwrap();
    assert_eq!(commit.len(), 40);
    for (kind, name) in [
        ("GitRepository", "kithscope-git-proof"),
        ("Kustomization", "kithscope-kustomize-proof"),
        ("HelmRepository", "kithscope-helm-source"),
        ("HelmRelease", "kithscope-helm-proof"),
        ("GitRepository", "kithscope-bad-source"),
        ("Kustomization", "kithscope-missing-source"),
        ("ConfigMap", "kithscope-flux-proof"),
        ("ConfigMap", "kithscope-flux-helm-proof"),
    ] {
        absent(&lab, kind, "kithscope-gitops", name).await;
    }
    let repository = create(
        &lab,
        &gitops,
        "GitRepository",
        "kithscope-git-proof",
        json!({"spec":{"interval":"30s","timeout":"30s","url":git,"ref":{"commit":commit}}}),
    );
    let repository = provider_write(&mut lab, &gitops, repository).await;
    let repository = lab.target("GitRepository", &repository);
    let source = lab
        .wait(&repository, |v| {
            ready(v)
                && v["status"]["artifact"]["revision"]
                    .as_str()
                    .is_some_and(|r| r.contains(commit))
        })
        .await;
    lab.record("actual-git-source-ready", &source);
    let kustomization = create(
        &lab,
        &gitops,
        "Kustomization",
        "kithscope-kustomize-proof",
        json!({"spec":{"interval":"30s","timeout":"60s","path":"./flux","prune":true,"wait":true,"deletionPolicy":"WaitForTermination","targetNamespace":"kithscope-gitops","sourceRef":{"kind":"GitRepository","name":"kithscope-git-proof"}}}),
    );
    let kustomization = provider_write(&mut lab, &gitops, kustomization).await;
    let kustomization = lab.target("Kustomization", &kustomization);
    let reconciled = lab
        .wait(&kustomization, |v| {
            ready(v)
                && v["status"]["lastAppliedRevision"]
                    .as_str()
                    .is_some_and(|r| r.contains(commit))
                && v["status"]["inventory"]["entries"]
                    .as_array()
                    .is_some_and(|e| !e.is_empty())
        })
        .await;
    lab.record("actual-kustomization-ready", &reconciled);
    let projection = lab.connection.ecosystem(&kustomization).await.unwrap();
    assert!(projection.references.iter().any(|r| r.kind == "ConfigMap"
        && r.name == "kithscope-flux-proof"
        && r.namespace.as_deref() == Some("kithscope-gitops")));
    let rendered = lab
        .connection
        .resolve_reference(
            &lab.resource("ConfigMap"),
            Some("kithscope-gitops"),
            "kithscope-flux-proof",
            None,
            1,
        )
        .await
        .unwrap();
    let value = lab
        .connection
        .resource_values(&rendered, ValueAccess::ExplicitValues)
        .await
        .unwrap();
    assert_eq!(value["data"]["value"], "one");
    assert_eq!(value["metadata"]["labels"][OWNER], PRIMARY);
    lab.record("original-flux-rendered-configmap", &value);
    reconcile(&mut lab, &gitops, &repository).await;
    reconcile(&mut lab, &gitops, &kustomization).await;
    suspended(&mut lab, &gitops, &kustomization).await;
    let helm_repository = create(
        &lab,
        &gitops,
        "HelmRepository",
        "kithscope-helm-source",
        json!({"spec":{"interval":"30s","timeout":"30s","url":chart_url}}),
    );
    let helm_repository = provider_write(&mut lab, &gitops, helm_repository).await;
    let helm_repository = lab.target("HelmRepository", &helm_repository);
    lab.wait(&helm_repository, ready).await;
    let release = create(
        &lab,
        &gitops,
        "HelmRelease",
        "kithscope-helm-proof",
        json!({"spec":{"interval":"30s","timeout":"60s","releaseName":"kithscope-provider-proof","targetNamespace":"kithscope-gitops","maxHistory":3,"chart":{"spec":{"chart":"kithscope-provider-fixture","version":"0.1.0","interval":"30s","sourceRef":{"kind":"HelmRepository","name":"kithscope-helm-source"}}},"values":{"value":"one"}}}),
    );
    let release = provider_write(&mut lab, &gitops, release).await;
    let release = lab.target("HelmRelease", &release);
    let installed = lab
        .wait(&release, |v| {
            ready(v) && v["status"]["lastAttemptedRevision"] == "0.1.0"
        })
        .await;
    lab.record("actual-flux-helmrelease-ready", &installed);
    let chart = lab
        .connection
        .resolve_reference(
            &lab.resource("ConfigMap"),
            Some("kithscope-gitops"),
            "kithscope-flux-helm-proof",
            None,
            1,
        )
        .await
        .unwrap();
    let value = lab
        .connection
        .resource_values(&chart, ValueAccess::ExplicitValues)
        .await
        .unwrap();
    assert_eq!(value["data"]["value"], "one");
    assert_eq!(value["metadata"]["labels"][OWNER], PRIMARY);
    lab.record("original-flux-chart-configmap", &value);
    reconcile(&mut lab, &gitops, &helm_repository).await;
    reconcile(&mut lab, &gitops, &release).await;
    suspended(&mut lab, &gitops, &release).await;
    let bad = create(
        &lab,
        &gitops,
        "GitRepository",
        "kithscope-bad-source",
        json!({"spec":{"interval":"30s","timeout":"20s","url":format!("{git}/missing-owned-route"),"ref":{"commit":commit}}}),
    );
    let bad = provider_write(&mut lab, &gitops, bad).await;
    let bad = lab.target("GitRepository", &bad);
    let failed = lab
        .wait(&bad, |v| {
            v["status"]["conditions"].as_array().is_some_and(|c| {
                c.iter().any(|c| {
                    c["type"] == "Ready" && c["status"] == "False" && c["reason"].is_string()
                })
            })
        })
        .await;
    lab.record("actual-source-failure-condition", &failed);
    let missing = create(
        &lab,
        &gitops,
        "Kustomization",
        "kithscope-missing-source",
        json!({"spec":{"interval":"30s","timeout":"20s","path":"./flux","prune":true,"targetNamespace":"kithscope-gitops","sourceRef":{"kind":"GitRepository","name":"not-an-existing-source"}}}),
    );
    let missing = provider_write(&mut lab, &gitops, missing).await;
    let missing = lab.target("Kustomization", &missing);
    let failed = lab
        .wait(&missing, |v| {
            v["status"]["conditions"].as_array().is_some_and(|c| {
                c.iter().any(|c| {
                    c["type"] == "Ready" && c["status"] == "False" && c["reason"].is_string()
                })
            })
        })
        .await;
    lab.record("actual-missing-source-failure", &failed);
    // Keep controllers and sources alive through finalizer/prune observation.
    erase(&mut lab, &gitops, release).await;
    assert_eq!(
        lab.connection.resource_get(&chart).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    erase(&mut lab, &gitops, kustomization).await;
    assert_eq!(
        lab.connection
            .resource_get(&rendered)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    for target in [missing, bad, helm_repository, repository] {
        erase(&mut lab, &gitops, target).await;
    }
    let evidence = json!({"phase":"flux-complete","git_commit":commit,"actual_source_and_kustomization_ready":true,"actual_reconcile_acknowledged":true,"actual_suspend_resume":true,"actual_helmrelease_version":"0.1.0","actual_bad_and_missing_source_failures":true,"owned_prune_and_uninstall_observed":true,"oci_bucket_positive_claim":false});
    println!("{evidence}");
    writeln!(lab.receipt, "{evidence}").unwrap();
    lab.receipt.sync_all().unwrap();
}
