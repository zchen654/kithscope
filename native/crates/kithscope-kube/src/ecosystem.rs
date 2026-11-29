//! Specialized GitOps, Gateway, autoscaling and provisioning behavior.
//! Actions are reviewed exact UID/resourceVersion-tested JSON patches, not implicit
//! reconciliation or a promise that a controller has completed the request.
use super::*;
use crate::dynamic::{ResourceTarget, ValueAccess};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
#[path = "helm.rs"]
pub mod helm;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ControllerCondition {
    pub kind: String,
    pub status: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub observed_generation: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceReference {
    pub group: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum EcosystemHealth {
    Argo {
        sync: Option<String>,
        health: Option<String>,
        revision: Option<String>,
        operation_phase: Option<String>,
    },
    Flux {
        suspended: bool,
        revision: Option<String>,
        reconciling: bool,
    },
    Gateway {
        class: Option<String>,
        addresses: Vec<String>,
        attached_routes: Option<u64>,
    },
    Autoscaler {
        current_replicas: Option<i64>,
        desired_replicas: Option<i64>,
        minimum: Option<i64>,
        maximum: Option<i64>,
        recommendation: Option<Value>,
    },
    Karpenter {
        node_name: Option<String>,
        provider_id: Option<String>,
        capacity: Option<Value>,
        limits: Option<Value>,
    },
}
#[derive(Clone, Debug)]
pub struct EcosystemProjection {
    pub target: ResourceTarget,
    pub generation: Option<i64>,
    pub conditions: Vec<ControllerCondition>,
    pub health: EcosystemHealth,
    pub references: Vec<ResourceReference>,
}
fn string(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_owned)
}
fn conditions(value: &Value) -> Vec<ControllerCondition> {
    value
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(128)
        .map(|v| ControllerCondition {
            kind: v["type"].as_str().unwrap_or_default().into(),
            status: v["status"].as_str().unwrap_or("Unknown").into(),
            reason: v["reason"].as_str().map(str::to_owned),
            message: v["message"]
                .as_str()
                .map(|s| s.chars().take(1024).collect()),
            observed_generation: v["observedGeneration"].as_i64(),
        })
        .collect()
}
pub fn project(target: ResourceTarget, value: &Value) -> Result<EcosystemProjection, Error> {
    target.check_object(value)?;
    let kind = target.resource.kind.as_str();
    let group = target.resource.group.as_str();
    let mut references = Vec::new();
    let health = match (group, kind) {
        ("argoproj.io", "Application") => {
            for r in value
                .pointer("/status/resources")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(1000)
            {
                if let (Some(kind), Some(name)) = (r["kind"].as_str(), r["name"].as_str()) {
                    references.push(ResourceReference {
                        group: r["group"].as_str().unwrap_or_default().into(),
                        kind: kind.into(),
                        namespace: r["namespace"].as_str().map(str::to_owned),
                        name: name.into(),
                        uid: r["uid"].as_str().map(str::to_owned),
                    });
                }
            }
            EcosystemHealth::Argo {
                sync: string(value, "/status/sync/status"),
                health: string(value, "/status/health/status"),
                revision: string(value, "/status/sync/revision"),
                operation_phase: string(value, "/status/operationState/phase"),
            }
        }
        (
            group,
            "Kustomization" | "HelmRelease" | "GitRepository" | "OCIRepository" | "HelmRepository"
            | "Bucket",
        ) if group.ends_with(".toolkit.fluxcd.io") => {
            for entry in value
                .pointer("/status/inventory/entries")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(1000)
            {
                if let Some(id) = entry["id"].as_str() {
                    let parts: Vec<_> = id.split('_').collect();
                    if parts.len() == 4 {
                        references.push(ResourceReference {
                            namespace: (!parts[0].is_empty()).then(|| parts[0].into()),
                            name: parts[1].into(),
                            group: parts[2].into(),
                            kind: parts[3].into(),
                            uid: None,
                        });
                    }
                }
            }
            EcosystemHealth::Flux {
                suspended: value
                    .pointer("/spec/suspend")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                revision: string(value, "/status/lastAppliedRevision")
                    .or_else(|| string(value, "/status/artifact/revision")),
                reconciling: conditions(value)
                    .iter()
                    .any(|c| c.kind == "Reconciling" && c.status == "True"),
            }
        }
        ("gateway.networking.k8s.io", _) => {
            for parent in value
                .pointer("/spec/parentRefs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(128)
            {
                if let Some(name) = parent["name"].as_str() {
                    references.push(ResourceReference {
                        group: parent["group"]
                            .as_str()
                            .unwrap_or("gateway.networking.k8s.io")
                            .into(),
                        kind: parent["kind"].as_str().unwrap_or("Gateway").into(),
                        namespace: parent["namespace"]
                            .as_str()
                            .map(str::to_owned)
                            .or_else(|| target.namespace.clone()),
                        name: name.into(),
                        uid: None,
                    });
                }
            }
            for rule in value
                .pointer("/spec/rules")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(128)
            {
                for backend in rule["backendRefs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(128)
                {
                    if let Some(name) = backend["name"].as_str() {
                        references.push(ResourceReference {
                            group: backend["group"].as_str().unwrap_or_default().into(),
                            kind: backend["kind"].as_str().unwrap_or("Service").into(),
                            namespace: backend["namespace"]
                                .as_str()
                                .map(str::to_owned)
                                .or_else(|| target.namespace.clone()),
                            name: name.into(),
                            uid: None,
                        });
                    }
                }
            }
            EcosystemHealth::Gateway {
                class: string(value, "/spec/gatewayClassName"),
                addresses: value
                    .pointer("/status/addresses")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a["value"].as_str().map(str::to_owned))
                    .take(128)
                    .collect(),
                attached_routes: value
                    .pointer("/status/listeners")
                    .and_then(Value::as_array)
                    .and_then(|ls| {
                        ls.iter().try_fold(0_u64, |total, l| {
                            total.checked_add(l["attachedRoutes"].as_u64()?)
                        })
                    }),
            }
        }
        ("autoscaling", "HorizontalPodAutoscaler")
        | ("autoscaling.k8s.io", "VerticalPodAutoscaler") => {
            if let Some(reference) = value
                .pointer("/spec/scaleTargetRef")
                .or_else(|| value.pointer("/spec/targetRef"))
                && let (Some(name), Some(kind)) =
                    (reference["name"].as_str(), reference["kind"].as_str())
            {
                let version = reference["apiVersion"].as_str().unwrap_or_default();
                references.push(ResourceReference {
                    group: version
                        .split_once('/')
                        .map(|v| v.0)
                        .unwrap_or_default()
                        .into(),
                    kind: kind.into(),
                    namespace: target.namespace.clone(),
                    name: name.into(),
                    uid: None,
                });
            }
            EcosystemHealth::Autoscaler {
                current_replicas: value
                    .pointer("/status/currentReplicas")
                    .and_then(Value::as_i64),
                desired_replicas: value
                    .pointer("/status/desiredReplicas")
                    .and_then(Value::as_i64),
                minimum: value.pointer("/spec/minReplicas").and_then(Value::as_i64),
                maximum: value.pointer("/spec/maxReplicas").and_then(Value::as_i64),
                recommendation: value.pointer("/status/recommendation").cloned(),
            }
        }
        ("karpenter.sh", "NodePool" | "NodeClaim") | ("karpenter.k8s.aws", "EC2NodeClass") => {
            let class = value
                .pointer("/spec/template/spec/nodeClassRef")
                .or_else(|| value.pointer("/spec/nodeClassRef"));
            if let Some(class) = class
                && let Some(name) = class["name"].as_str()
            {
                references.push(ResourceReference {
                    group: class["group"].as_str().unwrap_or_default().into(),
                    kind: class["kind"].as_str().unwrap_or_default().into(),
                    namespace: None,
                    name: name.into(),
                    uid: None,
                });
            }
            if let Some(name) = string(value, "/status/nodeName") {
                references.push(ResourceReference {
                    group: String::new(),
                    kind: "Node".into(),
                    namespace: None,
                    name,
                    uid: None,
                });
            }
            EcosystemHealth::Karpenter {
                node_name: string(value, "/status/nodeName"),
                provider_id: string(value, "/status/providerID"),
                capacity: value
                    .pointer("/status/capacity")
                    .cloned()
                    .or_else(|| value.pointer("/status/resources").cloned()),
                limits: value.pointer("/spec/limits").cloned(),
            }
        }
        _ => {
            return Err(err(
                ErrorKind::Validation,
                "No specialized projection exists for this resource family.",
            ));
        }
    };
    Ok(EcosystemProjection {
        generation: value
            .pointer("/metadata/generation")
            .and_then(Value::as_i64),
        conditions: conditions(value),
        target,
        health,
        references,
    })
}
#[derive(Clone, Debug)]
pub enum EcosystemAction {
    ArgoSync {
        revision: Option<String>,
        prune: bool,
    },
    ArgoRefresh {
        hard: bool,
    },
    FluxReconcile,
    FluxSuspend(bool),
}
#[derive(Clone)]
pub struct EcosystemPreview {
    connection: Connection,
    target: ResourceTarget,
    patch: Value,
    pub summary: String,
    submitted: Arc<AtomicBool>,
}
impl EcosystemPreview {
    pub fn target(&self) -> &ResourceTarget {
        &self.target
    }
    pub fn patch(&self) -> &Value {
        &self.patch
    }
    pub async fn apply(&self) -> Result<Value, Error> {
        if self.submitted.swap(true, Ordering::SeqCst) {
            return Err(err(
                ErrorKind::Conflict,
                "Controller action was already submitted; inspect state before preparing another review.",
            ));
        }
        self.connection
            .ecosystem_patch(&self.target, &self.patch, false)
            .await
    }
}
impl Connection {
    pub async fn ecosystem(&self, target: &ResourceTarget) -> Result<EcosystemProjection, Error> {
        project(target.clone(), &self.resource_get(target).await?)
    }
    pub async fn prepare_ecosystem_action(
        &self,
        target: &ResourceTarget,
        action: EcosystemAction,
    ) -> Result<EcosystemPreview, Error> {
        let object = self
            .resource_values(target, ValueAccess::ExplicitValues)
            .await?;
        if !target.resource.supports("patch") {
            return Err(err(
                ErrorKind::Forbidden,
                "Discovery does not advertise patch for this controller resource.",
            ));
        }
        let version = object
            .pointer("/metadata/resourceVersion")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                err(
                    ErrorKind::Validation,
                    "Controller resource has no resourceVersion.",
                )
            })?;
        let mut patch = vec![
            json!({"op":"test","path":"/metadata/uid","value":target.uid}),
            json!({"op":"test","path":"/metadata/resourceVersion","value":version}),
        ];
        let summary = match action {
            EcosystemAction::ArgoSync { revision, prune } => {
                if target.resource.group != "argoproj.io" || target.resource.kind != "Application" {
                    return Err(err(
                        ErrorKind::Validation,
                        "Argo sync requires an Application.",
                    ));
                }
                if revision
                    .as_ref()
                    .is_some_and(|r| r.len() > 1024 || r.contains('\0'))
                {
                    return Err(err(
                        ErrorKind::Validation,
                        "Argo revision exceeds its bound.",
                    ));
                }
                if object.get("operation").is_some_and(|v| !v.is_null()) {
                    return Err(err(
                        ErrorKind::Conflict,
                        "Application already has an operation; inspect it before syncing.",
                    ));
                }
                let mut sync = json!({"prune":prune});
                if let Some(revision) = revision {
                    sync["revision"] = revision.into();
                }
                patch.push(json!({"op":"add","path":"/operation","value":{"initiatedBy":{"username":"kithscope"},"sync":sync}}));
                "Request Argo CD sync".into()
            }
            EcosystemAction::ArgoRefresh { hard } => {
                if target.resource.group != "argoproj.io" || target.resource.kind != "Application" {
                    return Err(err(
                        ErrorKind::Validation,
                        "Argo refresh requires an Application.",
                    ));
                }
                annotation_patch(
                    &object,
                    &mut patch,
                    "argocd.argoproj.io/refresh",
                    if hard { "hard" } else { "normal" },
                );
                "Request Argo CD refresh".into()
            }
            EcosystemAction::FluxReconcile | EcosystemAction::FluxSuspend(_) => {
                if !target.resource.group.ends_with(".toolkit.fluxcd.io")
                    || !matches!(
                        target.resource.kind.as_str(),
                        "Kustomization"
                            | "HelmRelease"
                            | "GitRepository"
                            | "OCIRepository"
                            | "HelmRepository"
                            | "Bucket"
                    )
                {
                    return Err(err(
                        ErrorKind::Validation,
                        "Flux action requires a supported toolkit resource.",
                    ));
                }
                match action {
                    EcosystemAction::FluxSuspend(suspend) => {
                        patch.push(json!({"op":"add","path":"/spec/suspend","value":suspend}));
                        if suspend {
                            "Suspend Flux resource".into()
                        } else {
                            "Resume Flux resource".into()
                        }
                    }
                    _ => {
                        let requested =
                            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
                        annotation_patch(
                            &object,
                            &mut patch,
                            "reconcile.fluxcd.io/requestedAt",
                            &requested,
                        );
                        "Request Flux reconciliation".into()
                    }
                }
            }
        };
        let patch = Value::Array(patch);
        self.ecosystem_patch(target, &patch, true).await?;
        Ok(EcosystemPreview {
            connection: self.clone(),
            target: target.clone(),
            patch,
            summary,
            submitted: Arc::new(AtomicBool::new(false)),
        })
    }
    async fn ecosystem_patch(
        &self,
        target: &ResourceTarget,
        patch: &Value,
        dry_run: bool,
    ) -> Result<Value, Error> {
        target.validate(self)?;
        let api = target.resource.api(self, target.namespace.as_deref())?;
        let route = format!(
            "{}/{}?fieldValidation=Strict{}",
            api.resource_url(),
            target.name,
            if dry_run { "&dryRun=All" } else { "" }
        );
        let request = http::Request::builder()
            .method("PATCH")
            .uri(route)
            .header(http::header::CONTENT_TYPE, "application/json-patch+json")
            .body(
                serde_json::to_vec(patch)
                    .map_err(|_| err(ErrorKind::Validation, "Cannot encode controller action."))?,
            )
            .map_err(|_| err(ErrorKind::Validation, "Invalid controller action route."))?;
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let object=bounded_request(self.client.request(request)).await.map_err(|error|{let mut error=api_error(error);if !dry_run&&matches!(error.kind,ErrorKind::Offline|ErrorKind::Timeout|ErrorKind::Tls){error.message.push_str(" The controller action may already have been accepted. Inspect its operation/reconciliation state; do not blindly retry.");}error})?;
        target.check_object(&object)?;
        Ok(object)
    }
}
fn annotation_patch(object: &Value, patch: &mut Vec<Value>, name: &str, value: &str) {
    if object
        .pointer("/metadata/annotations")
        .and_then(Value::as_object)
        .is_none()
    {
        patch.push(json!({"op":"add","path":"/metadata/annotations","value":{}}));
    }
    let path = format!(
        "/metadata/annotations/{}",
        name.replace('~', "~0").replace('/', "~1")
    );
    patch.push(json!({"op":"add","path":path,"value":value}));
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::dynamic::ResourceType;
    #[test]
    fn specialized_projections_keep_unknown_health_and_references() {
        let target = ResourceTarget {
            stamp: Stamp {
                connection: "fixture".into(),
                epoch: 1,
                generation: 1,
            },
            resource: ResourceType {
                group: "argoproj.io".into(),
                version: "v1alpha1".into(),
                plural: "applications".into(),
                kind: "Application".into(),
                namespaced: true,
                ..Default::default()
            },
            namespace: Some("test".into()),
            name: "app".into(),
            uid: "a".into(),
        };
        let object = json!({"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"app","namespace":"test","uid":"a"},"status":{"resources":[{"group":"apps","kind":"Deployment","namespace":"test","name":"app"}]}});
        let view = project(target, &object).unwrap();
        assert!(matches!(
            view.health,
            EcosystemHealth::Argo { health: None, .. }
        ));
        assert_eq!(view.references[0].kind, "Deployment");
    }
}

#[cfg(test)]
mod action_tests {
    use super::*;
    use crate::dynamic::ResourceType;
    use http_body_util::BodyExt;
    use std::sync::Mutex;
    #[tokio::test]
    async fn simulated_oci_and_bucket_schema_actions_denial_and_replacement() {
        // Mock-only source families selected by the finite support matrix.
        // Publish the pinned Flux CRD schema through an owned OpenAPI route;
        // this does not claim a live registry/object-store reconciliation.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../non-ui-lab/providers/rendered/04-flux.yaml");
        let (_, bytes) = read_regular_bytes(&path, 4 * 1024 * 1024, false).unwrap();
        let definitions: Vec<Value> =
            serde_saphyr::from_multiple(std::str::from_utf8(&bytes).unwrap()).unwrap();
        for (kind, plural) in [("OCIRepository", "ocirepositories"), ("Bucket", "buckets")] {
            let definition = definitions
                .iter()
                .find(|v| {
                    v["kind"] == "CustomResourceDefinition" && v["spec"]["names"]["kind"] == kind
                })
                .unwrap();
            let version = definition["spec"]["versions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["name"] == "v1" && v["served"] == true)
                .unwrap();
            let schema = version["schema"]["openAPIV3Schema"].clone();
            let schema_doc = json!({"openapi":"3.0.0","components":{"schemas":{kind:schema}}});
            let object = json!({"apiVersion":"source.toolkit.fluxcd.io/v1","kind":kind,"metadata":{"name":"owned","namespace":"test","uid":"original-source","resourceVersion":"opaque","generation":2,"annotations":{"keep":"untouched"}},"spec":{"suspend":false},"status":{"conditions":[{"type":"Ready","status":"False","reason":"OwnedSourceFailure","observedGeneration":2}]}});
            let captured = Arc::new(Mutex::new(Vec::new()));
            let requests = captured.clone();
            let mode = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let selected = mode.clone();
            let response = object.clone();
            let connection = crate::tests::fake_async(move |request| {
                let captured = captured.clone();
                let mode = selected.clone();
                let response = response.clone();
                let schema_doc = schema_doc.clone();
                async move {
                    let method = request.method().clone();
                    let uri = request.uri().clone();
                    let body = request.into_body().collect().await.unwrap().to_bytes();
                    let body: Value = if body.is_empty() {
                        Value::Null
                    } else {
                        serde_json::from_slice(&body).unwrap()
                    };
                    let result = if uri.path() == "/openapi/v3" {
                        json!({"paths":{"apis/source.toolkit.fluxcd.io/v1":{"serverRelativeURL":"/openapi/v3/apis/source.toolkit.fluxcd.io/v1"}}})
                    } else if uri.path().starts_with("/openapi/v3/") {
                        schema_doc
                    } else {
                        if method == http::Method::PATCH {
                            captured.lock().unwrap().push((uri.to_string(), body));
                            if mode.load(Ordering::SeqCst) == 1 {
                                return (403,serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Forbidden","code":403})).unwrap());
                            }
                        }
                        let mut response = response;
                        if mode.load(Ordering::SeqCst) == 2 {
                            response["metadata"]["uid"] = json!("replacement-source");
                        }
                        response
                    };
                    (200, serde_json::to_vec(&result).unwrap())
                }
            });
            let target = ResourceTarget {
                stamp: connection.stamp(1),
                resource: ResourceType {
                    group: "source.toolkit.fluxcd.io".into(),
                    version: "v1".into(),
                    plural: plural.into(),
                    kind: kind.into(),
                    namespaced: true,
                    verbs: ["get".into(), "patch".into()].into_iter().collect(),
                    ..Default::default()
                },
                namespace: Some("test".into()),
                name: "owned".into(),
                uid: "original-source".into(),
            };
            let fetched = connection.resource_schema(&target.resource).await.unwrap();
            assert_eq!(
                fetched["components"]["schemas"][kind]["properties"]["spec"]["properties"]["suspend"]
                    ["type"],
                "boolean"
            );
            let projection = connection.ecosystem(&target).await.unwrap();
            assert_eq!(projection.conditions[0].status, "False");
            assert_eq!(projection.conditions[0].observed_generation, Some(2));
            assert!(matches!(
                projection.health,
                EcosystemHealth::Flux {
                    suspended: false,
                    revision: None,
                    ..
                }
            ));
            for action in [
                EcosystemAction::FluxReconcile,
                EcosystemAction::FluxSuspend(true),
                EcosystemAction::FluxSuspend(false),
            ] {
                let expected_suspend = match &action {
                    EcosystemAction::FluxSuspend(value) => Some(*value),
                    _ => None,
                };
                let before = requests.lock().unwrap().len();
                let preview = connection
                    .prepare_ecosystem_action(&target, action)
                    .await
                    .unwrap();
                preview.apply().await.unwrap();
                assert_eq!(preview.apply().await.unwrap_err().kind, ErrorKind::Conflict);
                let writes = requests.lock().unwrap();
                assert_eq!(writes.len(), before + 2);
                assert_eq!(writes[before].1, writes[before + 1].1);
                assert!(writes[before].0.contains("dryRun=All"));
                assert!(!writes[before + 1].0.contains("dryRun=All"));
                assert!(writes[before].0.starts_with(&format!(
                    "/apis/source.toolkit.fluxcd.io/v1/namespaces/test/{plural}/owned?"
                )));
                assert_eq!(writes[before].1[0]["value"], "original-source");
                assert_eq!(writes[before].1[1]["value"], "opaque");
                let patch = writes[before].1.as_array().unwrap();
                if let Some(expected) = expected_suspend {
                    assert!(
                        patch
                            .iter()
                            .any(|operation| operation["path"] == "/spec/suspend"
                                && operation["value"] == expected)
                    );
                } else {
                    assert!(patch.iter().any(|operation| operation["path"]
                        == "/metadata/annotations/reconcile.fluxcd.io~1requestedAt"
                        && operation["value"].as_str().is_some_and(|value| {
                            chrono::DateTime::parse_from_rfc3339(value).is_ok()
                        })));
                }
                assert!(
                    !patch
                        .iter()
                        .any(|operation| operation["path"] == "/metadata/annotations"),
                    "existing annotations must not be erased"
                );
            }
            mode.store(1, Ordering::SeqCst);
            assert_eq!(
                connection
                    .prepare_ecosystem_action(&target, EcosystemAction::FluxReconcile)
                    .await
                    .err()
                    .unwrap()
                    .kind,
                ErrorKind::Forbidden
            );
            let before = requests.lock().unwrap().len();
            mode.store(2, Ordering::SeqCst);
            assert_eq!(
                connection
                    .prepare_ecosystem_action(&target, EcosystemAction::FluxReconcile)
                    .await
                    .err()
                    .unwrap()
                    .kind,
                ErrorKind::Replaced
            );
            assert_eq!(
                requests.lock().unwrap().len(),
                before,
                "replacement must fail before any patch"
            );
        }
    }
    #[tokio::test]
    async fn controller_action_dry_run_exact_patch_keeps_annotations_and_is_single_use() {
        let object = json!({"apiVersion":"kustomize.toolkit.fluxcd.io/v1","kind":"Kustomization","metadata":{"name":"app","namespace":"test","uid":"original","resourceVersion":"opaque","annotations":{"keep":"untouched"}},"spec":{"suspend":false}});
        let writes = Arc::new(Mutex::new(Vec::new()));
        let capture = writes.clone();
        let response = object.clone();
        let service = tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let response = response.clone();
            let capture = capture.clone();
            async move {
                let method = request.method().clone();
                let uri = request.uri().to_string();
                let body = request.into_body().collect().await.unwrap().to_bytes();
                if method == http::Method::PATCH {
                    capture
                        .lock()
                        .unwrap()
                        .push((uri, serde_json::from_slice::<Value>(&body).unwrap()));
                }
                Ok::<_, std::convert::Infallible>(http::Response::new(kube::client::Body::from(
                    serde_json::to_vec(&response).unwrap(),
                )))
            }
        });
        let client = Client::new(service, "test");
        let connection = Connection {
            client: client.clone(),
            log_client: client,
            id: "controller-fixture".into(),
            context: "fixture".into(),
            endpoint: "fixture.invalid".into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        };
        let target = ResourceTarget {
            stamp: connection.stamp(1),
            resource: ResourceType {
                group: "kustomize.toolkit.fluxcd.io".into(),
                version: "v1".into(),
                plural: "kustomizations".into(),
                kind: "Kustomization".into(),
                namespaced: true,
                verbs: ["patch".into()].into_iter().collect(),
                ..Default::default()
            },
            namespace: Some("test".into()),
            name: "app".into(),
            uid: "original".into(),
        };
        let preview = connection
            .prepare_ecosystem_action(&target, EcosystemAction::FluxReconcile)
            .await
            .unwrap();
        preview.apply().await.unwrap();
        assert_eq!(preview.apply().await.unwrap_err().kind, ErrorKind::Conflict);
        let writes = writes.lock().unwrap();
        assert_eq!(writes.len(), 2);
        assert!(writes[0].0.contains("dryRun=All"));
        assert!(!writes[1].0.contains("dryRun=All"));
        assert_eq!(writes[0].1, writes[1].1);
        assert_eq!(writes[0].1[0]["value"], "original");
        assert_eq!(writes[0].1[1]["value"], "opaque");
        assert!(
            !writes[0]
                .1
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op["path"] == "/metadata/annotations")
        );
    }
}

#[cfg(test)]
mod family_tests {
    use super::*;
    use crate::dynamic::ResourceType;
    fn fixture_target(group: &str, version: &str, kind: &str, namespaced: bool) -> ResourceTarget {
        ResourceTarget {
            stamp: Stamp {
                connection: "ecosystem-fixture".into(),
                epoch: 1,
                generation: 1,
            },
            resource: ResourceType {
                group: group.into(),
                version: version.into(),
                plural: "fixture".into(),
                kind: kind.into(),
                namespaced,
                ..Default::default()
            },
            namespace: namespaced.then(|| "test".into()),
            name: "fixture".into(),
            uid: "original".into(),
        }
    }
    fn object(target: &ResourceTarget) -> Value {
        let mut object = json!({"apiVersion":target.resource.api_version(),"kind":target.resource.kind,"metadata":{"name":"fixture","uid":"original","generation":3}});
        if let Some(namespace) = &target.namespace {
            object["metadata"]["namespace"] = namespace.clone().into();
        }
        object
    }
    #[test]
    fn gateway_routes_and_listener_overflow_keep_factual_unknowns() {
        let target = fixture_target("gateway.networking.k8s.io", "v1", "HTTPRoute", true);
        let mut value = object(&target);
        value["spec"] = json!({"parentRefs":[{"name":"gateway"}],"rules":[{"backendRefs":[{"name":"service","port":80}]}]});
        let projection = project(target, &value).unwrap();
        assert_eq!(projection.references.len(), 2);
        assert_eq!(projection.references[0].kind, "Gateway");
        assert_eq!(projection.references[1].kind, "Service");
        assert!(matches!(
            projection.health,
            EcosystemHealth::Gateway {
                attached_routes: None,
                ..
            }
        ));
        let target = fixture_target("gateway.networking.k8s.io", "v1", "Gateway", true);
        let mut value = object(&target);
        value["status"] = json!({"listeners":[{"attachedRoutes":u64::MAX},{"attachedRoutes":1}]});
        assert!(matches!(
            project(target.clone(), &value).unwrap().health,
            EcosystemHealth::Gateway {
                attached_routes: None,
                ..
            }
        ));
        value["status"] = json!({"listeners":[{"attachedRoutes":2},{"attachedRoutes":1}]});
        assert!(matches!(
            project(target, &value).unwrap().health,
            EcosystemHealth::Gateway {
                attached_routes: Some(3),
                ..
            }
        ));
    }
    #[test]
    fn hpa_vpa_flux_and_karpenter_projection_shapes_and_references() {
        let hpa = fixture_target("autoscaling", "v2", "HorizontalPodAutoscaler", true);
        let mut value = object(&hpa);
        value["spec"] = json!({"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"app"},"minReplicas":2,"maxReplicas":10});
        value["status"] = json!({"currentReplicas":3,"desiredReplicas":4,"conditions":[{"type":"ScalingLimited","status":"True","reason":"TooFewReplicas","observedGeneration":3}]});
        let projection = project(hpa, &value).unwrap();
        assert_eq!(projection.references[0].name, "app");
        assert!(matches!(
            projection.health,
            EcosystemHealth::Autoscaler {
                current_replicas: Some(3),
                desired_replicas: Some(4),
                ..
            }
        ));
        assert_eq!(projection.conditions[0].observed_generation, Some(3));
        let vpa = fixture_target("autoscaling.k8s.io", "v1", "VerticalPodAutoscaler", true);
        let mut value = object(&vpa);
        value["spec"] =
            json!({"targetRef":{"apiVersion":"apps/v1","kind":"StatefulSet","name":"db"}});
        value["status"] = json!({"recommendation":{"containerRecommendations":[{"containerName":"db","target":{"cpu":"500m","memory":"1Gi"}}]}});
        let projection = project(vpa, &value).unwrap();
        assert!(matches!(
            projection.health,
            EcosystemHealth::Autoscaler {
                recommendation: Some(_),
                current_replicas: None,
                ..
            }
        ));
        let flux = fixture_target("kustomize.toolkit.fluxcd.io", "v1", "Kustomization", true);
        let mut value = object(&flux);
        value["spec"] = json!({"suspend":true});
        value["status"] = json!({"lastAppliedRevision":"main@sha1:fixture","conditions":[{"type":"Reconciling","status":"True"}],"inventory":{"entries":[{"id":"test_app_apps_Deployment","v":"v1"}]}});
        let projection = project(flux, &value).unwrap();
        assert_eq!(projection.references[0].kind, "Deployment");
        assert!(matches!(
            projection.health,
            EcosystemHealth::Flux {
                suspended: true,
                reconciling: true,
                ..
            }
        ));
        let claim = fixture_target("karpenter.sh", "v1", "NodeClaim", false);
        let mut value = object(&claim);
        value["spec"] = json!({"nodeClassRef":{"group":"karpenter.k8s.aws","kind":"EC2NodeClass","name":"general"}});
        value["status"] = json!({"nodeName":"node-1","providerID":"aws:///fixture","capacity":{"cpu":"4","memory":"8Gi"}});
        let projection = project(claim, &value).unwrap();
        assert_eq!(projection.references.len(), 2);
        assert!(projection.references.iter().any(|r| r.kind == "Node"));
        assert!(matches!(
            projection.health,
            EcosystemHealth::Karpenter {
                node_name: Some(_),
                capacity: Some(_),
                ..
            }
        ));
    }
}
