//! Existing-resource editing with strict dry-run and resourceVersion-protected updates.
//! No create, delete, apply/force ownership or status operations are exposed.
use super::*;
use kube::api::PostParams;
use serde_json::Value;

pub const MAX_EDIT_BYTES: usize = 1024 * 1024;
const MAX_DIFF_BYTES: usize = 4 * MAX_EDIT_BYTES;
const SERVER_METADATA: &[&str] = &[
    "managedFields",
    "creationTimestamp",
    "generation",
    "deletionTimestamp",
    "deletionGracePeriodSeconds",
    "selfLink",
];

#[derive(Clone, Debug)]
pub struct EditDraft {
    pub target: Target,
    pub resource_version: String,
    pub yaml: String,
    original: Value,
    locked_target: Target,
    locked_version: String,
}
#[derive(Clone, Debug)]
pub struct EditPreview {
    pub target: Target,
    pub resource_version: String,
    /// The actual submitted full update body, including preserved server metadata.
    pub yaml: String,
    /// Bounded line diff of editable configuration; '-' before and '+' submitted.
    pub diff: String,
    pub changes: usize,
    candidate: Value,
    locked_target: Target,
    locked_version: String,
}

fn validation(message: &str) -> Error {
    err(ErrorKind::Validation, message)
}
fn conflict() -> Error {
    err(
        ErrorKind::Conflict,
        "The resource changed since this draft was opened. Keep your draft, reload the resource and review/revalidate against its new resourceVersion; no update was sent.",
    )
}
fn write_error(error: kube::Error) -> Error {
    match &error {
        kube::Error::Api(response) => match response.code {
            409 => conflict(),
            400 | 422 => validation(
                "Kubernetes rejected the update. Check YAML fields, types, immutable fields and admission rules; your draft is retained.",
            ),
            403 => err(
                ErrorKind::Forbidden,
                "Kubernetes RBAC denies this update or dry-run. Choose an identity permitted to update this resource; your draft is retained.",
            ),
            404 | 410 => err(
                ErrorKind::NotFound,
                "The edited resource no longer exists. Your draft is retained; open a current resource explicitly.",
            ),
            _ => api_error(error),
        },
        _ => api_error(error),
    }
}
fn same_target(a: &Target, b: &Target) -> bool {
    a.stamp == b.stamp
        && a.kind == b.kind
        && a.namespace == b.namespace
        && a.name == b.name
        && a.uid == b.uid
}
fn yaml(value: &Value) -> Result<String, Error> {
    let text = serde_saphyr::to_string(value)
        .map_err(|_| validation("Cannot serialize this resource for editing."))?;
    if text.len() > MAX_EDIT_BYTES {
        return Err(err(
            ErrorKind::Capacity,
            "Resource editing is limited to 1 MiB of YAML.",
        ));
    }
    Ok(text)
}
fn editable(mut object: Value) -> Value {
    if let Some(root) = object.as_object_mut() {
        root.remove("status");
    }
    if let Some(meta) = object.get_mut("metadata").and_then(Value::as_object_mut) {
        for field in SERVER_METADATA {
            meta.remove(*field);
        }
    }
    object
}
fn version(object: &Value) -> Result<&str, Error> {
    object
        .pointer("/metadata/resourceVersion")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            validation("The server object has no resourceVersion; updating it is unsafe.")
        })
}
fn check_object(object: &Value, target: &Target, expected_version: &str) -> Result<(), Error> {
    if object.pointer("/metadata/uid").and_then(Value::as_str) != Some(&target.uid) {
        return Err(err(
            ErrorKind::Replaced,
            "The edited resource was replaced. This draft will not target a replacement UID.",
        ));
    }
    if version(object)? != expected_version {
        return Err(conflict());
    }
    Ok(())
}
fn parse_candidate(draft: &EditDraft, text: &str) -> Result<Value, Error> {
    if text.len() > MAX_EDIT_BYTES {
        return Err(err(
            ErrorKind::Capacity,
            "Edit YAML exceeds the 1 MiB limit; your draft is retained.",
        ));
    }
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_documents: 1, max_depth: 64, max_nodes: 65_536,
            max_events: 131_072, max_aliases: 0, max_anchors: 0,
            max_total_scalar_bytes: MAX_EDIT_BYTES, max_merge_keys: 0,
        },
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        merge_keys: serde_saphyr::MergeKeyPolicy::Error,
    };
    let mut candidate: Value = serde_saphyr::from_str_with_options(text, options)
        .map_err(|_| validation("Malformed or over-complex YAML. Use one mapping, unique keys and no aliases; your draft is retained."))?;
    let root = candidate
        .as_object_mut()
        .ok_or_else(|| validation("The resource must be one YAML mapping."))?;
    if root.contains_key("status") {
        return Err(validation(
            "Status is server-owned. Remove status from the draft before validation.",
        ));
    }
    let original = editable(draft.original.clone());
    for key in ["apiVersion", "kind"] {
        if candidate.get(key) != original.get(key) {
            return Err(validation(
                "The resource kind and API version are locked to this draft.",
            ));
        }
    }
    let metadata = candidate
        .get_mut("metadata")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| validation("Resource metadata must remain a mapping."))?;
    for key in ["name", "namespace", "uid", "resourceVersion"] {
        if metadata.get(key) != original["metadata"].get(key) {
            return Err(validation(
                "Name, namespace, UID and resourceVersion are locked. Reload/rebase explicitly to edit a changed resource.",
            ));
        }
    }
    for field in SERVER_METADATA {
        if metadata.contains_key(*field) {
            return Err(validation(
                "Server-managed metadata is read-only and must be omitted from the editable draft.",
            ));
        }
        if let Some(value) = draft.original["metadata"].get(*field) {
            metadata.insert((*field).into(), value.clone());
        }
    }
    // Preserve unknown fields too: no conversion to version-specific typed structs before PUT.
    yaml(&candidate)?;
    Ok(candidate)
}
/// Linear bounded line diff: common prefix/suffix retained, changed middle removed/added.
/// Deliberately avoids quadratic LCS work on large configuration files.
fn diff(before: &str, after: &str) -> Result<(String, usize), Error> {
    let a: Vec<_> = before.lines().collect();
    let b: Vec<_> = after.lines().collect();
    let prefix = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut result = format!(
        "--- original editable configuration\n+++ submitted editable configuration\n@@ -{},{} +{},{} @@\n",
        prefix + 1,
        a.len() - prefix - suffix,
        prefix + 1,
        b.len() - prefix - suffix
    );
    let mut changes = 0;
    for (mark, lines) in [
        ("-", &a[prefix..a.len() - suffix]),
        ("+", &b[prefix..b.len() - suffix]),
    ] {
        for line in lines {
            result.push_str(mark);
            result.push_str(line);
            result.push('\n');
            changes += 1;
        }
    }
    if result.len() > MAX_DIFF_BYTES {
        return Err(err(
            ErrorKind::Capacity,
            "The change preview exceeds its safety limit.",
        ));
    }
    Ok((result, changes))
}

impl Connection {
    async fn edit_get(&self, target: &Target) -> Result<Value, Error> {
        self.check_target(target)?;
        let request = self
            .resource_request(target)
            .get(&target.name, &Default::default())
            .map_err(|_| validation("Invalid edit target name."))?;
        bounded_request(self.client.request(request))
            .await
            .map_err(write_error)
    }
    async fn edit_put(
        &self,
        target: &Target,
        candidate: &Value,
        dry_run: bool,
    ) -> Result<Value, Error> {
        let bytes = serde_json::to_vec(candidate)
            .map_err(|_| validation("Cannot encode the edited resource."))?;
        if bytes.len() > MAX_EDIT_BYTES {
            return Err(err(ErrorKind::Capacity, "Submitted update exceeds 1 MiB."));
        }
        let mut request = self
            .resource_request(target)
            .replace(
                &target.name,
                &PostParams {
                    dry_run,
                    field_manager: None,
                },
                bytes,
            )
            .map_err(|_| validation("Invalid edit target name."))?;
        // kube4.2 PostParams has no fieldValidation member; keep unknown fields intact and
        // require the API server to reject them, rather than silently dropping user edits.
        let separator = match request.uri().query() {
            Some("") => "",
            Some(_) => "&",
            None => "?",
        };
        let uri = format!("{}{separator}fieldValidation=Strict", request.uri());
        *request.uri_mut() = uri
            .parse()
            .map_err(|_| validation("Cannot construct strict update request."))?;
        bounded_request(self.client.request(request)).await.map_err(|error| {
            let mut result = write_error(error);
            if !dry_run && matches!(result.kind, ErrorKind::Offline | ErrorKind::Timeout | ErrorKind::Tls) {
                result.message = "The update response was interrupted or unavailable. The server may already have committed it: refresh this target before any retry. Your draft is retained.".into();
            }
            result
        })
    }
    pub async fn prepare_edit(&self, target: &Target) -> Result<EditDraft, Error> {
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let original = self.edit_get(target).await?;
        let rv = version(&original)?.to_owned();
        check_object(&original, target, &rv)?;
        let text = yaml(&editable(original.clone()))?;
        Ok(EditDraft {
            target: target.clone(),
            resource_version: rv.clone(),
            yaml: text,
            original,
            locked_target: target.clone(),
            locked_version: rv,
        })
    }
    pub async fn validate_edit(&self, draft: &EditDraft, text: &str) -> Result<EditPreview, Error> {
        self.check_target(&draft.locked_target)?;
        if !same_target(&draft.target, &draft.locked_target)
            || draft.resource_version != draft.locked_version
        {
            return Err(validation(
                "The draft identity was changed; open a new draft explicitly.",
            ));
        }
        if text.len() > MAX_EDIT_BYTES {
            return Err(err(
                ErrorKind::Capacity,
                "Edit YAML exceeds the 1 MiB limit; your draft is retained.",
            ));
        }
        let draft_copy = draft.clone();
        let text = text.to_owned();
        let candidate = tokio::task::spawn_blocking(move || parse_candidate(&draft_copy, &text))
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Edit validation was cancelled."))??;
        let (diff, changes) = diff(
            &yaml(&editable(draft.original.clone()))?,
            &yaml(&editable(candidate.clone()))?,
        )?;
        if changes == 0 {
            return Err(validation("No configuration changes to review."));
        }
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let fresh = self.edit_get(&draft.locked_target).await?;
        check_object(&fresh, &draft.locked_target, &draft.locked_version)?;
        let response = self
            .edit_put(&draft.locked_target, &candidate, true)
            .await?;
        // Dry-run must also retain original identity; it never authorizes retargeting.
        check_object(&response, &draft.locked_target, &draft.locked_version)?;
        Ok(EditPreview {
            target: draft.locked_target.clone(),
            resource_version: draft.locked_version.clone(),
            yaml: yaml(&candidate)?,
            diff,
            changes,
            candidate,
            locked_target: draft.locked_target.clone(),
            locked_version: draft.locked_version.clone(),
        })
    }
    pub async fn apply_edit(&self, preview: &EditPreview) -> Result<Detail, Error> {
        self.check_target(&preview.locked_target)?;
        if !same_target(&preview.target, &preview.locked_target)
            || preview.resource_version != preview.locked_version
            || preview.yaml != yaml(&preview.candidate)?
        {
            return Err(validation(
                "The review identity or submitted YAML changed. Validate the draft again before Apply.",
            ));
        }
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let fresh = self.edit_get(&preview.locked_target).await?;
        check_object(&fresh, &preview.locked_target, &preview.locked_version)?;
        // resourceVersion remains in exactly the reviewed candidate. A change after GET
        // fails atomically at PUT409; never retry/rebase/force an update automatically.
        let result = self
            .edit_put(&preview.locked_target, &preview.candidate, false)
            .await?;
        if result.pointer("/metadata/uid").and_then(Value::as_str)
            != Some(&preview.locked_target.uid)
        {
            return Err(err(
                ErrorKind::Replaced,
                "The update response has a different UID; refresh explicitly.",
            ));
        }
        let object = match preview.locked_target.kind {
            Kind::Pods => Object::Pod(Arc::new(serde_json::from_value(result.clone()).map_err(|_| validation("The update succeeded but its response could not be decoded. Refresh before any retry."))?)),
            Kind::Deployments => Object::Deployment(Arc::new(serde_json::from_value(result.clone()).map_err(|_| validation("The update succeeded but its response could not be decoded. Refresh before any retry."))?)),
        };
        Ok(Detail {
            stamp: preview.locked_target.stamp.clone(),
            object,
            yaml: serde_saphyr::to_string(&result)
                .map_err(|_| validation("The update succeeded; refresh its YAML."))?,
        })
    }
}
