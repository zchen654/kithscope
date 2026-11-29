//! Reviewed immutable requests, server dry-run and optimistic concurrency.
//! Writes are sent once; a transport failure is an explicit unknown outcome.
use super::*;
use crate::dynamic::{
    ResourceQuery, ResourceTarget, ResourceType, ValueAccess, encoded_name, redact, segment,
    valid_resource_name,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) const MAX_OPERATION_BYTES: usize = 1024 * 1024;
/// A drain review lists at most this many Pods on its Node.
pub(crate) const MAX_DRAIN_PODS: usize = 1000;
#[derive(Clone, Debug)]
pub enum Mutation {
    Create {
        resource: ResourceType,
        namespace: Option<String>,
        object: Value,
    },
    Replace {
        target: ResourceTarget,
        object: Value,
    },
    /// RFC7396 merge semantics, submitted with JSON Patch UID/version tests.
    MergePatch {
        target: ResourceTarget,
        patch: Value,
    },
    Delete {
        target: ResourceTarget,
        grace_seconds: Option<u32>,
        foreground: bool,
    },
    Scale {
        target: ResourceTarget,
        replicas: u32,
    },
    Restart {
        target: ResourceTarget,
        timestamp: String,
    },
    Suspend {
        target: ResourceTarget,
        suspended: bool,
    },
    RunCronJob {
        target: ResourceTarget,
        job_name: String,
    },
    Cordon {
        target: ResourceTarget,
        unschedulable: bool,
    },
    Rollback {
        target: ResourceTarget,
        revision: Box<ResourceTarget>,
    },
}
/// Actual reviewed request data is private. Changing public summaries cannot retarget it.
#[derive(Clone)]
pub struct OperationPreview {
    pub stamp: Stamp,
    pub action: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: Option<String>,
    /// Redacted by default. Sensitive values are available only through explicit reveal.
    pub before: Option<Value>,
    pub after: Option<Value>,
    /// The server's dry-run answer, redacted like `after`: what it would store.
    pub dry_run: Option<Value>,
    locked_stamp: Stamp,
    target: Option<ResourceTarget>,
    prerequisite: Option<ResourceTarget>,
    prerequisite_version: Option<String>,
    path: String,
    method: http::Method,
    content_type: &'static str,
    body: Value,
    expected_version: Option<String>,
    /// Shared by retained copies: one explicit review permits at most one send.
    attempted: Arc<std::sync::atomic::AtomicBool>,
}
impl std::fmt::Debug for OperationPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperationPreview")
            .field("action", &self.action)
            .field("kind", &self.kind)
            .field("stamp", &self.locked_stamp)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Debug)]
pub enum MutationOutcome {
    /// API acceptance is distinct from eventual rollout/deletion completion.
    Accepted { stamp: Stamp, object: Value },
    Unknown {
        stamp: Stamp,
        target: Option<Box<ResourceTarget>>,
        error: Error,
    },
}
impl OperationPreview {
    #[cfg(test)]
    pub(crate) fn request_attempted(&self) -> bool {
        self.attempted.load(std::sync::atomic::Ordering::Acquire)
    }
    /// Exact private request, deliberately revealed for review. Masking is explicit;
    /// a masked document is never reused as a submitted resource body.
    pub fn review_request(&self, access: ValueAccess) -> Value {
        let mut body = self.body.clone();
        if access == ValueAccess::MetadataOnly {
            if let Some(patches) = body.as_array_mut() {
                for patch in patches {
                    if let Some(value) = patch.get_mut("value")
                        && value.is_object()
                    {
                        *value = crate::dynamic::redact_detail(value.take());
                    }
                }
            } else {
                body = crate::dynamic::redact_detail(body);
            }
        }
        json!({"method":self.method.as_str(),"path":self.path,"contentType":self.content_type,"connection":self.locked_stamp.connection.as_ref(),"connectionEpoch":self.locked_stamp.epoch,"generation":self.locked_stamp.generation,"uid":self.target.as_ref().map(|target|target.uid.clone()),"resourceVersion":self.expected_version,"maskedValues":access==ValueAccess::MetadataOnly,"body":body})
    }
}
fn invalid(message: &str) -> Error {
    err(ErrorKind::Validation, message)
}
fn conflict() -> Error {
    err(
        ErrorKind::Conflict,
        "The reviewed resource version changed. Retain the draft and refresh/review before applying; no mutation was sent.",
    )
}
fn version(object: &Value) -> Result<String, Error> {
    object
        .pointer("/metadata/resourceVersion")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid("The resource has no resourceVersion."))
}
fn body_bound(value: &Value) -> Result<(), Error> {
    if encoded_size(value)? > MAX_OPERATION_BYTES {
        Err(err(ErrorKind::Capacity, "Operation body exceeds 1 MiB."))
    } else {
        Ok(())
    }
}
fn capability(resource: &ResourceType, verb: &str) -> Result<(), Error> {
    if resource.supports(verb) {
        Ok(())
    } else {
        Err(invalid(
            "This API resource does not advertise the requested operation. Refresh discovery before retrying.",
        ))
    }
}
fn subcapability(resource: &ResourceType, sub: &str, verb: &str) -> Result<(), Error> {
    if resource.supports_subresource(sub, verb) {
        Ok(())
    } else {
        Err(invalid(
            "This resource does not advertise the requested subresource operation.",
        ))
    }
}
fn merge(value: &mut Value, patch: &Value) {
    if let Some(fields) = patch.as_object() {
        if !value.is_object() {
            *value = json!({});
        }
        let object = value.as_object_mut().expect("mapping just created");
        for (key, patch) in fields {
            if patch.is_null() {
                object.remove(key);
            } else {
                merge(object.entry(key).or_insert(Value::Null), patch);
            }
        }
    } else {
        *value = patch.clone();
    }
}
fn reject_strategic_directives(value: &Value) -> Result<(), Error> {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if key == "$patch" || key == "$retainKeys" || key.starts_with("$setElementOrder") {
                    return Err(invalid("Unsupported nested strategic rollout directive."));
                }
                reject_strategic_directives(value)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                reject_strategic_directives(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// Why a write's outcome is unknown, without the response body.
fn unknown_cause(error: &kube::Error) -> String {
    match error {
        kube::Error::Api(status) => format!("The server answered HTTP {}.", status.code),
        kube::Error::SerdeError(_) | kube::Error::FromUtf8(_) => {
            "The server's response could not be read.".into()
        }
        // The client's own refusal (its text, never the server's).
        kube::Error::Service(inner) if inner.downcast_ref::<Error>().is_some() => {
            inner.downcast_ref::<Error>().unwrap().message.clone()
        }
        _ => "Mutation response was lost or timed out.".into(),
    }
}

pub(crate) fn ambiguous(error: &kube::Error) -> bool {
    match error {
        kube::Error::Api(status) => status.code >= 500 || status.code == 408,
        // A credential helper that failed, or a 401 an `aws eks get-token`
        // plugin's connection reports this way: nothing was accepted.
        kube::Error::Service(inner) => !inner.downcast_ref::<Error>().is_some_and(|e| {
            matches!(
                e.kind,
                ErrorKind::Authentication | ErrorKind::UnsupportedAuth
            )
        }),
        _ => true,
    }
}
fn policy_blocked() -> Error {
    err(
        ErrorKind::RateLimited,
        "A PodDisruptionBudget or API rate limit blocked eviction; accepted earlier evictions remain, no forced deletion occurred.",
    )
}
fn check_write_error(error: kube::Error) -> Error {
    match &error {
        kube::Error::Api(status) if status.code == 409 => conflict(),
        kube::Error::Api(status) if status.code == 400 || status.code == 422 => {
            // The server's reason names the field to fix; keep it bounded and plain.
            let reason: String = status
                .message
                .chars()
                .filter(|c| !c.is_control())
                .take(600)
                .collect();
            if reason.trim().is_empty() {
                invalid(
                    "The API rejected validation/admission. Check the submitted fields, immutable fields and admission policies.",
                )
            } else {
                invalid(&format!("The API rejected this request: {}", reason.trim()))
            }
        }
        _ => api_error(error),
    }
}
impl Connection {
    pub(crate) async fn operation_request(
        &self,
        method: http::Method,
        path: &str,
        content_type: &str,
        body: &Value,
        dry_run: bool,
    ) -> Result<Value, kube::Error> {
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|e| kube::Error::Service(Box::new(e)))?;
        let path = if dry_run {
            format!(
                "{path}{}dryRun=All&fieldValidation=Strict",
                if path.contains('?') { '&' } else { '?' }
            )
        } else {
            path.into()
        };
        // Kubernetes decodes a nonempty DeleteOptions body instead of query
        // parameters. Its dryRun must therefore be in that body too. Keep this
        // transport-only modifier out of the immutable reviewed/apply request.
        let payload = if dry_run && method == http::Method::DELETE {
            let mut options = body.clone();
            options["dryRun"] = json!(["All"]);
            serde_json::to_vec(&options)
        } else {
            serde_json::to_vec(body)
        }
        .map_err(kube::Error::SerdeError)?;
        let request = http::Request::builder()
            .method(method)
            .uri(path)
            .header(http::header::CONTENT_TYPE, content_type)
            .body(payload)
            .map_err(|e| kube::Error::Service(Box::new(e)))?;
        bounded_request(self.client.request(request)).await
    }
    /// Prepare one exact server-validated request. No real write occurs here.
    pub async fn preview_mutation(
        &self,
        mutation: Mutation,
        generation: u64,
    ) -> Result<OperationPreview, Error> {
        self.preview_mutation_inner(mutation, generation, None)
            .await
    }

    /// The explicitly opened editor reviews the full admitted PUT alongside the
    /// submitted request. Ordinary mutation summaries continue to be redacted.
    pub async fn preview_replacement_for_editor(
        &self,
        target: ResourceTarget,
        object: Value,
        generation: u64,
    ) -> Result<(OperationPreview, Value), Error> {
        let mut admitted = Value::Null;
        let preview = self
            .preview_mutation_inner(
                Mutation::Replace { target, object },
                generation,
                Some(&mut admitted),
            )
            .await?;
        Ok((preview, admitted))
    }

    async fn preview_mutation_inner(
        &self,
        mutation: Mutation,
        generation: u64,
        editor_result: Option<&mut Value>,
    ) -> Result<OperationPreview, Error> {
        let stamp = self.stamp(generation);
        let mut prerequisite = None;
        let mut prerequisite_version = None;
        let (
            action,
            resource,
            namespace,
            name,
            target,
            before,
            after,
            path,
            method,
            content_type,
            body,
            expected_version,
        ) = match mutation {
            Mutation::Create {
                resource,
                namespace,
                object,
            } => {
                capability(&resource, "create")?;
                resource.validate_scope(namespace.as_deref())?;
                body_bound(&object)?;
                let name = object["metadata"]["name"]
                    .as_str()
                    .filter(|s| valid_resource_name(s))
                    .ok_or_else(|| invalid("Create requires an explicit reviewed resource name."))?
                    .to_owned();
                if object["apiVersion"].as_str() != Some(&resource.api_version())
                    || object["kind"].as_str() != Some(&resource.kind)
                    || object["metadata"]["namespace"].as_str() != namespace.as_deref()
                    || !object["metadata"]["uid"].is_null()
                    || !object["metadata"]["resourceVersion"].is_null()
                    || object.get("status").is_some()
                {
                    return Err(invalid(
                        "Create type/scope must match the reviewed endpoint, with no server UID/version/status.",
                    ));
                }
                if resource.namespaced && namespace.is_none() {
                    return Err(invalid("Choose an explicit namespace for creation."));
                }
                let path = resource
                    .api(self, namespace.as_deref())?
                    .resource_url()
                    .to_owned();
                (
                    "create",
                    resource,
                    namespace,
                    name,
                    None,
                    None,
                    Some(object.clone()),
                    path,
                    http::Method::POST,
                    "application/json",
                    object,
                    None,
                )
            }
            Mutation::Delete {
                target,
                grace_seconds,
                foreground,
            } => {
                target.validate(self)?;
                capability(&target.resource, "delete")?;
                let original = self.resource_get_raw(&target).await?;
                let rv = version(&original)?;
                let body = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":target.uid,"resourceVersion":rv},"gracePeriodSeconds":grace_seconds,"propagationPolicy":if foreground {"Foreground"} else {"Background"}});
                let path = format!(
                    "{}/{}",
                    target
                        .resource
                        .api(self, target.namespace.as_deref())?
                        .resource_url(),
                    encoded_name(&target.name)
                );
                (
                    "delete",
                    target.resource.clone(),
                    target.namespace.clone(),
                    target.name.clone(),
                    Some(target),
                    Some(original),
                    None,
                    path,
                    http::Method::DELETE,
                    "application/json",
                    body,
                    Some(rv),
                )
            }
            Mutation::Scale { target, replicas } => {
                target.validate(self)?;
                subcapability(&target.resource, "scale", "update")?;
                self.resource_get_raw(&target).await?;
                let path = format!(
                    "{}/{}/scale",
                    target
                        .resource
                        .api(self, target.namespace.as_deref())?
                        .resource_url(),
                    encoded_name(&target.name)
                );
                let original = self.json_get(&path).await?;
                if original["metadata"]["uid"].as_str() != Some(&target.uid) {
                    return Err(err(ErrorKind::Replaced, "Scale target UID changed."));
                }
                let rv = version(&original)?;
                if !original["spec"].is_object() {
                    return Err(invalid("Scale response has an invalid spec mapping."));
                }
                let mut body = original.clone();
                body["spec"]["replicas"] = json!(replicas);
                (
                    "scale",
                    target.resource.clone(),
                    target.namespace.clone(),
                    target.name.clone(),
                    Some(target),
                    Some(original),
                    Some(body.clone()),
                    path,
                    http::Method::PUT,
                    "application/json",
                    body,
                    Some(rv),
                )
            }
            other => {
                let (action, target, change, patch) = match other {
                    Mutation::Replace { target, object } => ("replace", target, object, false),
                    Mutation::MergePatch { target, patch } => ("patch", target, patch, true),
                    Mutation::Restart { target, timestamp } => {
                        if target.resource.group != "apps"
                            || !["Deployment", "StatefulSet", "DaemonSet"]
                                .contains(&target.resource.kind.as_str())
                            || chrono::DateTime::parse_from_rfc3339(&timestamp).is_err()
                        {
                            return Err(invalid(
                                "Restart requires a supported workload and RFC3339 timestamp.",
                            ));
                        }
                        (
                            "restart",
                            target,
                            json!({"spec":{"template":{"metadata":{"annotations":{"kubectl.kubernetes.io/restartedAt":timestamp}}}}}),
                            true,
                        )
                    }
                    Mutation::Suspend { target, suspended } => {
                        if target.resource.group != "batch"
                            || !["CronJob", "Job"].contains(&target.resource.kind.as_str())
                        {
                            return Err(invalid("Suspend/resume requires a Job or CronJob."));
                        }
                        (
                            "suspend/resume",
                            target,
                            json!({"spec":{"suspend":suspended}}),
                            true,
                        )
                    }
                    Mutation::Cordon {
                        target,
                        unschedulable,
                    } => {
                        if !target.resource.group.is_empty() || target.resource.kind != "Node" {
                            return Err(invalid("Cordon requires a Node target."));
                        }
                        (
                            "cordon/uncordon",
                            target,
                            json!({"spec":{"unschedulable":unschedulable}}),
                            true,
                        )
                    }
                    Mutation::RunCronJob { target, job_name } => {
                        if target.resource.group != "batch"
                            || target.resource.kind != "CronJob"
                            || !segment(&job_name)
                        {
                            return Err(invalid(
                                "Run now requires a CronJob and explicit Job name.",
                            ));
                        }
                        let original = self.resource_get_raw(&target).await?;
                        let spec = original
                            .pointer("/spec/jobTemplate/spec")
                            .cloned()
                            .ok_or_else(|| invalid("CronJob has no job template."))?;
                        let mut metadata = original
                            .pointer("/spec/jobTemplate/metadata")
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        if metadata.is_null() {
                            metadata = json!({});
                        }
                        if !metadata.is_object() || !spec.is_object() {
                            return Err(invalid(
                                "CronJob template metadata/spec must be mappings.",
                            ));
                        }
                        metadata["name"] = json!(job_name);
                        metadata["namespace"] = json!(target.namespace);
                        metadata["ownerReferences"] = json!([{"apiVersion":target.resource.api_version(),"kind":"CronJob","name":target.name,"uid":target.uid,"controller":true,"blockOwnerDeletion":true}]);
                        for key in [
                            "uid",
                            "resourceVersion",
                            "creationTimestamp",
                            "managedFields",
                            "generateName",
                        ] {
                            if let Some(m) = metadata.as_object_mut() {
                                m.remove(key);
                            }
                        }
                        let resource = ResourceType {
                            group: "batch".into(),
                            version: "v1".into(),
                            plural: "jobs".into(),
                            kind: "Job".into(),
                            namespaced: true,
                            verbs: BTreeSet::from(["create".into()]),
                            ..Default::default()
                        };
                        let object = json!({"apiVersion":"batch/v1","kind":"Job","metadata":metadata,"spec":spec});
                        let mut preview = Box::pin(self.preview_mutation(
                            Mutation::Create {
                                resource,
                                namespace: target.namespace.clone(),
                                object,
                            },
                            generation,
                        ))
                        .await?;
                        preview.action = "run CronJob now".into();
                        preview.prerequisite_version = Some(version(&original)?);
                        preview.prerequisite = Some(target);
                        return Ok(preview);
                    }
                    Mutation::Rollback { target, revision } => {
                        if target.resource.group != "apps"
                            || !["Deployment", "StatefulSet", "DaemonSet"]
                                .contains(&target.resource.kind.as_str())
                        {
                            return Err(invalid("Rollback requires a supported workload."));
                        }
                        if revision.resource.group != "apps"
                            || target.stamp.connection != revision.stamp.connection
                            || target.stamp.epoch != revision.stamp.epoch
                            || target.namespace != revision.namespace
                        {
                            return Err(invalid(
                                "Revision belongs to another connection or scope.",
                            ));
                        }
                        let history = self.resource_get_raw(&revision).await?;
                        if !history["metadata"]["ownerReferences"]
                            .as_array()
                            .is_some_and(|refs| {
                                refs.iter().any(|owner| {
                                    owner["uid"].as_str() == Some(&target.uid)
                                        && owner["controller"].as_bool() == Some(true)
                                })
                            })
                        {
                            return Err(invalid("Revision is not UID-owned by this workload."));
                        }
                        let mut template = match (
                            target.resource.kind.as_str(),
                            revision.resource.kind.as_str(),
                        ) {
                            ("Deployment", "ReplicaSet") => history.pointer("/spec/template"),
                            ("StatefulSet" | "DaemonSet", "ControllerRevision") => {
                                history.pointer("/data/spec/template")
                            }
                            _ => None,
                        }
                        .cloned()
                        .ok_or_else(|| invalid("Unsupported or missing rollout template."))?;
                        if !template.is_object() {
                            return Err(invalid("Rollout template must be a mapping."));
                        }
                        if target.resource.kind == "Deployment" {
                            // The Deployment controller adds this only to ReplicaSet templates.
                            if let Some(labels) = template
                                .pointer_mut("/metadata/labels")
                                .and_then(Value::as_object_mut)
                            {
                                labels.remove("pod-template-hash");
                            }
                        }
                        if let Some(directive) = template.get("$patch") {
                            if directive != "replace" {
                                return Err(invalid(
                                    "Unsupported strategic rollout template directive.",
                                ));
                            }
                            template.as_object_mut().unwrap().remove("$patch");
                        }
                        reject_strategic_directives(&template)?;
                        prerequisite_version = Some(version(&history)?);
                        prerequisite = Some(*revision);
                        (
                            "rollback",
                            target,
                            json!({"spec":{"template":template}}),
                            true,
                        )
                    }
                    _ => unreachable!("create/delete/scale handled above"),
                };
                target.validate(self)?;
                capability(&target.resource, if patch { "patch" } else { "update" })?;
                let original = self.resource_get_raw(&target).await?;
                if action == "restart"
                    && matches!(target.resource.kind.as_str(), "StatefulSet" | "DaemonSet")
                    && original["spec"]["updateStrategy"]["type"] == "OnDelete"
                {
                    return Err(invalid(
                        "OnDelete does not restart existing Pods after a template annotation change. Review explicit Pod replacements separately; no automatic Pod deletion occurred.",
                    ));
                }
                if ["restart", "rollback"].contains(&action)
                    && (!original["spec"].is_object() || !original["spec"]["template"].is_object())
                {
                    return Err(invalid(
                        "Workload response has an invalid template mapping.",
                    ));
                }
                let rv = version(&original)?;
                let mut candidate = if patch {
                    let mut value = original.clone();
                    if action == "rollback" {
                        value["spec"]["template"] = change["spec"]["template"].clone();
                    } else {
                        merge(&mut value, &change);
                    }
                    value
                } else {
                    change
                };
                body_bound(&candidate)?;
                target.check_object(&candidate)?;
                if version(&candidate)? != rv {
                    return Err(conflict());
                }
                // Status is not written through the main resource endpoint.
                if candidate.get("status").is_some()
                    && candidate.get("status") != original.get("status")
                {
                    return Err(invalid(
                        "Status is server-owned; use a separately authorized status workflow.",
                    ));
                }
                if let Some(map) = candidate.as_object_mut() {
                    if target.resource.subresources.contains_key("status") {
                        map.remove("status");
                    } else if let Some(status) = original.get("status") {
                        // Full-object writes must carry this field when the API stores it
                        // on the main resource, even when the editor omitted it.
                        map.insert("status".into(), status.clone());
                    }
                }
                let body = if patch {
                    json!([{"op":"test","path":"/metadata/uid","value":target.uid},{"op":"test","path":"/metadata/resourceVersion","value":rv},{"op":"replace","path":"","value":candidate}])
                } else {
                    candidate.clone()
                };
                let path = format!(
                    "{}/{}",
                    target
                        .resource
                        .api(self, target.namespace.as_deref())?
                        .resource_url(),
                    encoded_name(&target.name)
                );
                (
                    action,
                    target.resource.clone(),
                    target.namespace.clone(),
                    target.name.clone(),
                    Some(target),
                    Some(original),
                    Some(candidate),
                    path,
                    if patch {
                        http::Method::PATCH
                    } else {
                        http::Method::PUT
                    },
                    if patch {
                        "application/json-patch+json"
                    } else {
                        "application/json"
                    },
                    body,
                    Some(rv),
                )
            }
        };
        body_bound(&body)?;
        let dry_run = self
            .operation_request(method.clone(), &path, content_type, &body, true)
            .await
            .map_err(check_write_error)?;
        if let Some(editor_result) = editor_result {
            *editor_result = dry_run.clone();
        }
        let uid = target.as_ref().map(|t| t.uid.clone());
        let (submitted, admitted) = if action == "create" {
            (
                Some(mask_create(&body, &body)),
                mask_create(&dry_run, &body),
            )
        } else {
            (after.map(redact), redact(dry_run))
        };
        Ok(OperationPreview {
            stamp: stamp.clone(),
            action: action.into(),
            kind: resource.kind,
            namespace,
            name,
            uid,
            before: before.map(redact),
            after: submitted,
            dry_run: Some(admitted),
            locked_stamp: stamp,
            target,
            prerequisite,
            prerequisite_version,
            path,
            method,
            content_type,
            body,
            expected_version,
            attempted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }
    pub async fn apply_mutation(
        &self,
        preview: &OperationPreview,
    ) -> Result<MutationOutcome, Error> {
        self.check_stamp(&preview.locked_stamp)?;
        if preview.attempted.load(std::sync::atomic::Ordering::Acquire) {
            return Err(invalid(
                "This reviewed operation was already attempted. Observe the original resource and prepare a new review before another write.",
            ));
        }
        if let Some(prerequisite) = &preview.prerequisite {
            let current = self.resource_get_raw(prerequisite).await?;
            if Some(version(&current)?) != preview.prerequisite_version {
                return Err(conflict());
            }
        }
        if let Some(target) = &preview.target {
            let current = if preview.path.ends_with("/scale") {
                let current = self.json_get(&preview.path).await?;
                if current["metadata"]["uid"].as_str() != Some(&target.uid) {
                    return Err(err(ErrorKind::Replaced, "Scale target was replaced."));
                }
                current
            } else {
                self.resource_get_raw(target).await?
            };
            if Some(version(&current)?) != preview.expected_version {
                return Err(conflict());
            }
        }
        // Claim immediately before the actual request, after read-only checks.
        // Clones and concurrent Apply requests share this permit. Cancellation or
        // an ambiguous response must never make it available for replay.
        preview.attempted.compare_exchange(false, true,
            std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire)
            .map_err(|_| invalid("This reviewed operation was already attempted. Observe the original resource and prepare a new review before another write."))?;
        match self
            .operation_request(
                preview.method.clone(),
                &preview.path,
                preview.content_type,
                &preview.body,
                false,
            )
            .await
        {
            Ok(object) => Ok(MutationOutcome::Accepted {
                stamp: preview.locked_stamp.clone(),
                object: redact(object),
            }),
            Err(error) if ambiguous(&error) => Ok(MutationOutcome::Unknown {
                stamp: preview.locked_stamp.clone(),
                target: preview.target.clone().map(Box::new),
                error: err(
                    ErrorKind::Offline,
                    &format!(
                        "{} Outcome is unknown; inspect the original resource before deciding whether to retry. No automatic retry occurred.",
                        unknown_cause(&error)
                    ),
                ),
            }),
            Err(error) => Err(check_write_error(error)),
        }
    }
    /// Observation after acceptance or an ambiguous response never repeats the write.
    pub async fn observe_mutation(
        &self,
        preview: &OperationPreview,
    ) -> Result<Option<Value>, Error> {
        self.check_stamp(&preview.locked_stamp)?;
        if let Some(target) = &preview.target {
            match self.resource_get(target).await {
                Ok(value) => Ok(Some(value)),
                Err(error) if error.kind == ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        } else {
            let object = self
                .json_get(&format!(
                    "{}/{}",
                    preview.path,
                    encoded_name(
                        preview.body["metadata"]["name"]
                            .as_str()
                            .ok_or_else(|| invalid("Reviewed create has no name."))?
                    )
                ))
                .await?;
            Ok(Some(redact(object)))
        }
    }
    /// The workload's current revision number, read from its own annotation
    /// (lists and inspections redact annotations).
    pub async fn rollout_current_revision(
        &self,
        target: &ResourceTarget,
    ) -> Result<Option<u64>, Error> {
        let raw = self.resource_get_raw(target).await?;
        Ok(
            raw["metadata"]["annotations"]["deployment.kubernetes.io/revision"]
                .as_str()
                .and_then(|r| r.parse().ok()),
        )
    }
    /// The workload's owned revisions, newest first: each with its revision
    /// number, container images and creation time, as reported.
    pub async fn rollout_revisions(
        &self,
        target: &ResourceTarget,
    ) -> Result<Vec<RolloutRevision>, Error> {
        let mut revisions = self.owned_revisions(target).await?;
        // Newest revision first; unnumbered ones last.
        revisions.sort_by_key(|r| std::cmp::Reverse(r.revision));
        Ok(revisions)
    }
    /// Revisions controller-owned by the workload, as listed (no numbers when
    /// the list redacted annotations).
    async fn owned_revisions(
        &self,
        target: &ResourceTarget,
    ) -> Result<Vec<RolloutRevision>, Error> {
        self.resource_get(target).await?;
        if target.resource.group != "apps" {
            return Err(invalid("Rollout history requires an apps API workload."));
        }
        let resource = match target.resource.kind.as_str() {
            "Deployment" => ResourceType {
                group: "apps".into(),
                version: "v1".into(),
                plural: "replicasets".into(),
                kind: "ReplicaSet".into(),
                namespaced: true,
                ..Default::default()
            },
            "StatefulSet" | "DaemonSet" => ResourceType {
                group: "apps".into(),
                version: "v1".into(),
                plural: "controllerrevisions".into(),
                kind: "ControllerRevision".into(),
                namespaced: true,
                ..Default::default()
            },
            _ => return Err(invalid("This resource has no supported rollout history.")),
        };
        let list = self
            .resource_list(
                &resource,
                target.namespace.as_deref(),
                &ResourceQuery::default(),
                target.stamp.generation,
            )
            .await?;
        Ok(list
            .objects
            .into_iter()
            .filter(|object| {
                object["metadata"]["ownerReferences"]
                    .as_array()
                    .is_some_and(|refs| {
                        refs.iter().any(|owner| {
                            owner["uid"].as_str() == Some(&target.uid)
                                && owner["controller"].as_bool() == Some(true)
                        })
                    })
            })
            .filter_map(|object| {
                let revision =
                    object["metadata"]["annotations"]["deployment.kubernetes.io/revision"]
                        .as_str()
                        .and_then(|r| r.parse().ok())
                        .or_else(|| object["revision"].as_u64());
                let containers = object
                    .pointer("/spec/template/spec/containers")
                    .or_else(|| object.pointer("/data/spec/template/spec/containers"));
                let images = containers
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|c| c["image"].as_str().map(str::to_owned))
                            .take(8)
                            .collect()
                    })
                    .unwrap_or_default();
                Some(RolloutRevision {
                    target: ResourceTarget {
                        stamp: target.stamp.clone(),
                        resource: resource.clone(),
                        namespace: target.namespace.clone(),
                        name: object["metadata"]["name"].as_str()?.into(),
                        uid: object["metadata"]["uid"].as_str()?.into(),
                    },
                    revision,
                    images,
                    created: object["metadata"]["creationTimestamp"]
                        .as_str()
                        .map(str::to_owned),
                })
            })
            .collect())
    }
}
/// One revision of a workload's rollout history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RolloutRevision {
    pub target: ResourceTarget,
    pub revision: Option<u64>,
    pub images: Vec<String>,
    pub created: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RolloutState {
    Progressing,
    Paused,
    Complete,
    Failed,
    Unknown,
}
#[derive(Clone, Debug)]
pub struct RolloutStatus {
    pub state: RolloutState,
    pub desired: Option<u64>,
    pub ready: Option<u64>,
    pub updated: Option<u64>,
    pub conditions: Vec<Value>,
    pub reason: Option<String>,
}
pub fn rollout_status(object: &Value) -> RolloutStatus {
    let status = &object["status"];
    let kind = object["kind"].as_str().unwrap_or("");
    let supported = object["apiVersion"]
        .as_str()
        .is_some_and(|api| api.starts_with("apps/"))
        && ["Deployment", "ReplicaSet", "StatefulSet", "DaemonSet"].contains(&kind);
    let desired = if kind == "DaemonSet" {
        status["desiredNumberScheduled"].as_u64()
    } else {
        object["spec"]["replicas"].as_u64()
    };
    let mut ready = if kind == "DaemonSet" {
        status["numberReady"].as_u64()
    } else {
        status["readyReplicas"].as_u64()
    };
    let mut updated = match kind {
        "DaemonSet" => status["updatedNumberScheduled"].as_u64(),
        "ReplicaSet" => status["fullyLabeledReplicas"].as_u64(),
        _ => status["updatedReplicas"].as_u64(),
    };
    let conditions: Vec<Value> = status["conditions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .take(64)
        .collect();
    let observed = object["metadata"]["generation"]
        .as_u64()
        .zip(status["observedGeneration"].as_u64())
        .is_some_and(|(generation, observed)| observed >= generation);
    // Kubernetes omits zero-valued status counts. Only infer zero for an observed
    // explicitly scaled-to-zero target, not arbitrary missing metrics/status.
    if desired == Some(0) && observed {
        ready = ready.or(Some(0));
        updated = updated.or(Some(0));
    }
    let failed = conditions.iter().any(|condition| {
        condition["type"] == "Progressing" && condition["status"] == "False"
            || condition["type"] == "ReplicaFailure" && condition["status"] == "True"
    });
    let paused = kind == "Deployment" && object["spec"]["paused"] == true;
    let on_delete = matches!(kind, "StatefulSet" | "DaemonSet")
        && object["spec"]["updateStrategy"]["type"] == "OnDelete";
    let partition = if kind == "StatefulSet" {
        object
            .pointer("/spec/updateStrategy/rollingUpdate/partition")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    } else {
        0
    };
    let start = object
        .pointer("/spec/ordinals/start")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let expected_updated =
        desired.map(|desired| desired.saturating_sub(partition.saturating_sub(start).min(desired)));
    if expected_updated == Some(0) && observed {
        updated = updated.or(Some(0));
    }
    let revision_ready = kind != "StatefulSet"
        || expected_updated != desired
        || desired == Some(0)
        || status["currentRevision"]
            .as_str()
            .zip(status["updateRevision"].as_str())
            .is_some_and(|(a, b)| a == b);
    let complete = observed
        && ready == desired
        && desired.is_some()
        && updated
            .zip(expected_updated)
            .is_some_and(|(updated, expected)| updated >= expected)
        && revision_ready;
    let (state, reason) = if !supported {
        (
            RolloutState::Unknown,
            Some("This API kind has no supported rollout projection.".into()),
        )
    } else if failed {
        (
            RolloutState::Failed,
            Some("The controller reports a failed rollout condition.".into()),
        )
    } else if paused {
        (
            RolloutState::Paused,
            Some("Deployment rollout is explicitly paused.".into()),
        )
    } else if complete {
        (RolloutState::Complete, None)
    } else if on_delete {
        (RolloutState::Unknown,Some("OnDelete strategy requires explicit Pod replacement; the controller does not automatically roll out the new template.".into()))
    } else if desired.is_none() || ready.is_none() || updated.is_none() {
        (
            RolloutState::Unknown,
            Some("Required controller status counts are unavailable.".into()),
        )
    } else {
        (
            RolloutState::Progressing,
            if partition > start {
                Some(format!(
                    "Partitioned rollout expects {} updated Pods; {} Pods remain on the previous revision.",
                    expected_updated.unwrap_or(0),
                    partition.saturating_sub(start).min(desired.unwrap_or(0))
                ))
            } else {
                None
            },
        )
    };
    RolloutStatus {
        state,
        desired,
        ready,
        updated,
        conditions,
        reason,
    }
}

#[derive(Clone, Debug, Default)]
pub struct DrainOptions {
    pub ignore_daemonsets: bool,
    pub allow_unmanaged: bool,
    pub allow_empty_dir: bool,
    pub grace_seconds: Option<u32>,
}
#[derive(Clone, Debug)]
pub struct DrainPod {
    pub target: ResourceTarget,
    pub resource_version: String,
    pub skip: bool,
    pub reason: Option<String>,
}
#[derive(Clone, Debug)]
pub struct DrainPlan {
    pub node: ResourceTarget,
    pub pods: Vec<DrainPod>,
    pub blockers: Vec<String>,
    cordon: OperationPreview,
    options: DrainOptions,
    locked_pods: Vec<DrainPod>,
    locked_node: ResourceTarget,
    has_blockers: bool,
}
#[derive(Clone, Debug)]
pub enum DrainEvent {
    CordonAccepted,
    EvictionAccepted(ResourceTarget),
    Skipped(ResourceTarget),
    PolicyBlocked(ResourceTarget),
    Unknown(ResourceTarget),
    PodTerminated(ResourceTarget),
    NeedsReview(Vec<ResourceTarget>),
    Finished,
    Error(Error),
}
pub struct DrainSession {
    pub events: mpsc::Receiver<DrainEvent>,
    task: JoinHandle<()>,
}
impl DrainSession {
    #[cfg(test)]
    pub(crate) fn cancel(&self) {
        self.task.abort();
    }
}
impl Drop for DrainSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Connection {
    pub async fn preview_drain(
        &self,
        node: &ResourceTarget,
        options: DrainOptions,
    ) -> Result<DrainPlan, Error> {
        if node.resource.kind != "Node" || !node.resource.group.is_empty() {
            return Err(invalid("Drain requires an explicit Node UID."));
        }
        let cordon = self
            .preview_mutation(
                Mutation::Cordon {
                    target: node.clone(),
                    unschedulable: true,
                },
                node.stamp.generation,
            )
            .await?;
        let resource = ResourceType {
            version: "v1".into(),
            plural: "pods".into(),
            kind: "Pod".into(),
            namespaced: true,
            ..Default::default()
        };
        let list = self
            .resource_list(
                &resource,
                None,
                &ResourceQuery {
                    fields: format!("spec.nodeName={}", node.name),
                    ..Default::default()
                },
                node.stamp.generation,
            )
            .await?;
        let assigned: Vec<_> = list
            .objects
            .into_iter()
            .filter(|object| object["spec"]["nodeName"].as_str() == Some(&node.name))
            .collect();
        if assigned.len() > MAX_DRAIN_PODS {
            return Err(err(
                ErrorKind::Capacity,
                "More than 1000 Pods on this Node; drain was not reviewed.",
            ));
        }
        let mut pods = Vec::new();
        let mut blockers = Vec::new();
        for object in assigned {
            let namespace = object["metadata"]["namespace"]
                .as_str()
                .ok_or_else(|| invalid("Pod has no namespace."))?;
            let name = object["metadata"]["name"]
                .as_str()
                .ok_or_else(|| invalid("Pod has no name."))?;
            let target = ResourceTarget {
                stamp: node.stamp.clone(),
                resource: resource.clone(),
                namespace: Some(namespace.into()),
                name: name.into(),
                uid: object["metadata"]["uid"].as_str().unwrap_or("").into(),
            };
            // Annotation redaction hides mirror markers; fetch exact detail on demand.
            let detail = self.resource_get_raw(&target).await?;
            let owners = detail["metadata"]["ownerReferences"].as_array();
            let daemon = owners.is_some_and(|owners| {
                owners
                    .iter()
                    .any(|o| o["kind"] == "DaemonSet" && o["controller"] == true)
            });
            let mirror = detail
                .pointer("/metadata/annotations/kubernetes.io~1config.mirror")
                .is_some();
            let unmanaged = !owners
                .is_some_and(|owners| owners.iter().any(|owner| owner["controller"] == true));
            let empty_dir = detail["spec"]["volumes"]
                .as_array()
                .is_some_and(|volumes| volumes.iter().any(|v| v.get("emptyDir").is_some()));
            let reason = if mirror {
                Some("Static mirror Pod is skipped".into())
            } else if daemon && options.ignore_daemonsets {
                Some("DaemonSet Pod is skipped".into())
            } else {
                None
            };
            if daemon && !options.ignore_daemonsets {
                blockers.push(format!(
                    "{namespace}/{name}: DaemonSet requires explicit skip."
                ));
            }
            if unmanaged && !mirror && !options.allow_unmanaged {
                blockers.push(format!(
                    "{namespace}/{name}: unmanaged Pod requires explicit authorization."
                ));
            }
            if empty_dir && !options.allow_empty_dir {
                blockers.push(format!(
                    "{namespace}/{name}: emptyDir data requires explicit authorization."
                ));
            }
            let rv = version(&detail)?;
            pods.push(DrainPod {
                target,
                resource_version: rv,
                skip: reason.is_some(),
                reason,
            });
        }
        Ok(DrainPlan {
            node: node.clone(),
            locked_node: node.clone(),
            locked_pods: pods.clone(),
            has_blockers: !blockers.is_empty(),
            pods,
            blockers,
            cordon,
            options,
        })
    }
    /// Starts only a reviewed blocker-free plan. Cancellation preserves any accepted partial progress.
    pub fn drain(&self, plan: DrainPlan) -> Result<DrainSession, Error> {
        if plan.has_blockers {
            return Err(invalid(
                "Drain has unresolved blockers; review explicit options before continuing.",
            ));
        }
        plan.locked_node.validate(self)?;
        let slot = self
            .log_streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| err(ErrorKind::Capacity, "Connection session limit reached."))?;
        let connection = self.clone();
        let (tx, events) = mpsc::channel(64);
        let task = tokio::spawn(async move {
            let _slot = slot;
            let result = connection.run_drain(plan, &tx).await;
            let _ = tx
                .send(result.err().map_or(DrainEvent::Finished, DrainEvent::Error))
                .await;
        });
        Ok(DrainSession { events, task })
    }
    async fn run_drain(&self, plan: DrainPlan, tx: &mpsc::Sender<DrainEvent>) -> Result<(), Error> {
        match self.apply_mutation(&plan.cordon).await? {
            MutationOutcome::Accepted { .. } => {
                let _ = tx.send(DrainEvent::CordonAccepted).await;
            }
            MutationOutcome::Unknown { .. } => {
                return Err(err(
                    ErrorKind::Offline,
                    "Cordon outcome is unknown; drain did not evict any Pods.",
                ));
            }
        }
        // Newly scheduled or replaced Pods were not reviewed and may not be evicted.
        let current = self.drain_current_pods(&plan.locked_node).await?;
        let reviewed: BTreeSet<_> = plan
            .locked_pods
            .iter()
            .map(|pod| pod.target.uid.as_str())
            .collect();
        let new_targets: Vec<_> = current
            .into_iter()
            .filter(|target| !reviewed.contains(target.uid.as_str()))
            .collect();
        if !new_targets.is_empty() {
            let _ = tx.send(DrainEvent::NeedsReview(new_targets)).await;
            return Err(invalid(
                "New Pod targets appeared after review. Node remains cordoned; review a new drain plan.",
            ));
        }
        let skipped: BTreeSet<String> = plan
            .locked_pods
            .iter()
            .filter(|pod| pod.skip)
            .map(|pod| pod.target.uid.clone())
            .collect();
        for pod in plan.locked_pods {
            if tx.is_closed() {
                return Err(err(ErrorKind::Cancelled, "Drain observer closed."));
            }
            if pod.skip {
                let _ = tx.send(DrainEvent::Skipped(pod.target)).await;
                continue;
            }
            let current = self.resource_get_raw(&pod.target).await?;
            if version(&current)? != pod.resource_version {
                return Err(conflict());
            }
            let path = format!(
                "{}/{}/eviction",
                pod.target
                    .resource
                    .api(self, pod.target.namespace.as_deref())?
                    .resource_url(),
                encoded_name(&pod.target.name)
            );
            let body = json!({"apiVersion":"policy/v1","kind":"Eviction","metadata":{"name":pod.target.name,"namespace":pod.target.namespace},"deleteOptions":{"preconditions":{"uid":pod.target.uid,"resourceVersion":pod.resource_version},"gracePeriodSeconds":plan.options.grace_seconds}});
            // The server checks disruption budgets in the dry run too.
            match self
                .operation_request(http::Method::POST, &path, "application/json", &body, true)
                .await
            {
                Ok(_) => {}
                Err(kube::Error::Api(status)) if status.code == 429 => {
                    let _ = tx.send(DrainEvent::PolicyBlocked(pod.target)).await;
                    return Err(policy_blocked());
                }
                Err(error) => return Err(check_write_error(error)),
            }
            let event = match self
                .operation_request(http::Method::POST, &path, "application/json", &body, false)
                .await
            {
                Ok(_) => DrainEvent::EvictionAccepted(pod.target),
                Err(kube::Error::Api(status)) if status.code == 429 => {
                    let _ = tx.send(DrainEvent::PolicyBlocked(pod.target)).await;
                    return Err(policy_blocked());
                }
                Err(error) if ambiguous(&error) => {
                    let _ = tx.send(DrainEvent::Unknown(pod.target)).await;
                    return Err(err(
                        ErrorKind::Offline,
                        "Eviction outcome is unknown; no retry occurred.",
                    ));
                }
                Err(error) => return Err(check_write_error(error)),
            };
            if tx.send(event).await.is_err() {
                return Err(err(ErrorKind::Cancelled, "Drain observer closed."));
            }
            let original = match tx.is_closed() {
                true => return Err(err(ErrorKind::Cancelled, "Drain observer closed.")),
                false => current,
            };
            let uid = original["metadata"]["uid"].as_str().unwrap_or("");
            let namespace = original["metadata"]["namespace"].as_str().unwrap_or("");
            let name = original["metadata"]["name"].as_str().unwrap_or("");
            let target = ResourceTarget {
                stamp: plan.locked_node.stamp.clone(),
                resource: ResourceType {
                    version: "v1".into(),
                    plural: "pods".into(),
                    kind: "Pod".into(),
                    namespaced: true,
                    ..Default::default()
                },
                namespace: Some(namespace.into()),
                name: name.into(),
                uid: uid.into(),
            };
            let wait = async {
                loop {
                    match self.resource_get(&target).await {
                        Err(error)
                            if matches!(error.kind, ErrorKind::NotFound | ErrorKind::Replaced) =>
                        {
                            return Ok(());
                        }
                        Err(error) => return Err(error),
                        Ok(_) => {}
                    }
                    tokio::select! {_=tx.closed()=>return Err(err(ErrorKind::Cancelled,"Drain cancelled.")),_=tokio::time::sleep(Duration::from_millis(500))=>{}}
                }
            };
            tokio::time::timeout(Duration::from_secs(u64::from(plan.options.grace_seconds.unwrap_or(30))+60),wait).await.map_err(|_|err(ErrorKind::Timeout,"Eviction was accepted but Pod termination did not complete within its grace observation deadline. Node remains cordoned."))??;
            let _ = tx.send(DrainEvent::PodTerminated(target)).await;
        }
        let remaining = self.drain_current_pods(&plan.locked_node).await?;
        let new_targets: Vec<_> = remaining
            .into_iter()
            .filter(|target| !skipped.contains(&target.uid))
            .collect();
        if !new_targets.is_empty() {
            let _ = tx.send(DrainEvent::NeedsReview(new_targets)).await;
            return Err(invalid(
                "The Node still has unreviewed Pods. Review a new drain plan; no additional target was evicted.",
            ));
        }
        Ok(())
    }
    async fn drain_current_pods(
        &self,
        node: &ResourceTarget,
    ) -> Result<Vec<ResourceTarget>, Error> {
        self.resource_get(node).await?;
        let resource = ResourceType {
            version: "v1".into(),
            plural: "pods".into(),
            kind: "Pod".into(),
            namespaced: true,
            ..Default::default()
        };
        let list = self
            .resource_list(
                &resource,
                None,
                &ResourceQuery {
                    fields: format!("spec.nodeName={}", node.name),
                    ..Default::default()
                },
                node.stamp.generation,
            )
            .await?;
        Ok(list
            .objects
            .iter()
            .filter(|object| object["spec"]["nodeName"].as_str() == Some(&node.name))
            .filter_map(|object| {
                Some(ResourceTarget {
                    stamp: node.stamp.clone(),
                    resource: resource.clone(),
                    namespace: Some(object["metadata"]["namespace"].as_str()?.into()),
                    name: object["metadata"]["name"].as_str()?.into(),
                    uid: object["metadata"]["uid"].as_str()?.into(),
                })
            })
            .collect())
    }
}

/// Parse one bounded YAML object, rejecting aliases, duplicate keys and server-owned status.
pub fn parse_resource_yaml(text: &str) -> Result<Value, Error> {
    if text.len() > MAX_OPERATION_BYTES {
        return Err(err(ErrorKind::Capacity, "YAML exceeds1MiB."));
    }
    let options = serde_saphyr::options! {budget:serde_saphyr::budget!{max_documents:1,max_depth:64,max_nodes:65_536,max_events:131_072,max_aliases:0,max_anchors:0,max_total_scalar_bytes:MAX_OPERATION_BYTES,max_merge_keys:0},duplicate_keys:serde_saphyr::DuplicateKeyPolicy::Error,merge_keys:serde_saphyr::MergeKeyPolicy::Error};
    let value: Value = serde_saphyr::from_str_with_options(text, options).map_err(|_| {
        invalid("Use one valid YAML mapping with unique keys, bounded nesting and no aliases.")
    })?;
    if !value.is_object() {
        return Err(invalid("Resource YAML must be a mapping."));
    }
    Ok(value)
}

/// Keep keys and admission changes visible without printing either value.
fn mask_create(object: &Value, submitted: &Value) -> Value {
    let mut display = object.clone();
    let mut fields = vec!["/metadata/annotations"];
    if submitted["apiVersion"] == "v1"
        && matches!(submitted["kind"].as_str(), Some("ConfigMap" | "Secret"))
    {
        fields.extend(["/data", "/binaryData", "/stringData"]);
    }
    for path in fields {
        if let Some(map) = display.pointer_mut(path).and_then(Value::as_object_mut) {
            for (key, value) in map {
                let previous = submitted.pointer(path).and_then(|map| map.get(key));
                *value = Value::from(if previous.is_some_and(|p| p != value) {
                    "<masked: changed>"
                } else {
                    "<masked>"
                });
            }
        }
    }
    display
}

#[cfg(test)]
mod admission_display_tests {
    use super::*;
    #[test]
    fn configmap_and_secret_create_show_real_admission_changes_with_values_hidden() {
        for kind in ["ConfigMap", "Secret"] {
            let draft = serde_json::json!({"apiVersion":"v1","kind":kind,"metadata":{"annotations":{"private":"secret-note"}},"data":{"stable":"secret-a","rewritten":"secret-b","removed":"secret-c"}});
            let mut admitted = draft.clone();
            admitted["data"] =
                serde_json::json!({"stable":"secret-a","rewritten":"secret-d","added":"secret-e"});
            let before = mask_create(&draft, &draft);
            let after = mask_create(&admitted, &draft);
            assert_eq!(before["data"]["stable"], after["data"]["stable"]);
            assert_ne!(before["data"]["rewritten"], after["data"]["rewritten"]);
            assert!(after["data"]["removed"].is_null());
            assert_eq!(after["data"]["added"], "<masked>");
            for displayed in [before, after] {
                assert!(!displayed.to_string().contains("secret-"));
            }
            assert_eq!(draft["data"]["rewritten"], "secret-b");
        }
    }
}
