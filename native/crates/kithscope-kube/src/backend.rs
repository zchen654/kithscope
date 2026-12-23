//! Bounded frontend read models: resource rows and pages, health and GitOps.
use super::*;
use crate::dynamic::{ResourceSnapshot, ResourceState, ResourceTarget, ResourceType};
use serde_json::Value;

pub(crate) const MAX_PAGE_ROWS: usize = 128;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    Healthy,
    Progressing,
    Unhealthy,
    Completed,
    Unknown,
    /// A GitOps controller is told not to reconcile it (Flux `spec.suspend`,
    /// Argo CD's reported Suspended health).
    Suspended,
    /// Argo CD reports the application's resources missing.
    Missing,
    /// Configuration/identity objects have no runtime health contract.
    NotApplicable,
}
impl Health {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Healthy => "Healthy",
            Self::Progressing => "Progressing",
            Self::Unhealthy => "Unhealthy",
            Self::Completed => "Completed",
            Self::Unknown => "Unknown",
            Self::Suspended => "Suspended",
            Self::Missing => "Missing",
            Self::NotApplicable => "—",
        }
    }
}
/// Which GitOps controller reconciles this kind, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOps {
    Argo,
    Flux,
}
pub fn gitops(group: &str, kind: &str) -> Option<GitOps> {
    if group == "argoproj.io" && kind == "Application" {
        return Some(GitOps::Argo);
    }
    (group.ends_with(".toolkit.fluxcd.io")
        && matches!(
            kind,
            "Kustomization"
                | "HelmRelease"
                | "GitRepository"
                | "OCIRepository"
                | "HelmRepository"
                | "Bucket"
        ))
    .then_some(GitOps::Flux)
}
/// A revision as a row shows it: a Git SHA to 7 characters, a Flux
/// `<ref>@sha1:<sha>` keeping its ref, anything else bounded.
pub(crate) fn short_revision(revision: &str) -> String {
    let hex = |s: &str| s.len() >= 12 && s.chars().all(|c| c.is_ascii_hexdigit());
    if hex(revision) {
        return revision[..7].into();
    }
    for algorithm in ["sha1:", "sha256:"] {
        if let Some(at) = revision.find(algorithm) {
            let digest = &revision[at + algorithm.len()..];
            if hex(digest) {
                return format!("{}{}", &revision[..at + algorithm.len()], &digest[..7])
                    .chars()
                    .take(96)
                    .collect();
            }
        }
    }
    bounded(revision, 64)
}
fn bounded(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.into();
    }
    let mut out: String = text.chars().take(limit - 1).collect();
    out.push('…');
    out
}
/// A condition message's first sentence, bounded for a row.
fn first_sentence(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default().trim();
    let end = line.find(". ").unwrap_or(line.len());
    bounded(line[..end].trim_end_matches('.'), 160)
}
/// An Argo CD Application's or Flux object's health and row summary.
pub fn gitops_health(object: &Value) -> Option<(Health, String)> {
    let kind = object["kind"].as_str().unwrap_or("");
    let group = object["apiVersion"]
        .as_str()
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    let text = |pointer: &str| {
        object
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    match gitops(group, kind)? {
        GitOps::Argo => {
            let health = match text("/status/health/status") {
                Some("Healthy") => Health::Healthy,
                Some("Progressing") => Health::Progressing,
                Some("Degraded") => Health::Unhealthy,
                Some("Suspended") => Health::Suspended,
                Some("Missing") => Health::Missing,
                _ => Health::Unknown,
            };
            let sync = match text("/status/operationState/phase") {
                Some("Failed" | "Error") => "Sync failed",
                Some("Running" | "Terminating") => "Syncing",
                _ => match text("/status/sync/status") {
                    Some("Synced") => "Synced",
                    Some("OutOfSync") => "OutOfSync",
                    _ => "Sync unknown",
                },
            };
            let revision =
                text("/status/sync/revision").or_else(|| text("/status/sync/revisions/0"));
            Some((
                health,
                match revision {
                    Some(revision) => format!("{sync} · {}", short_revision(revision)),
                    None => sync.into(),
                },
            ))
        }
        GitOps::Flux => {
            if object.pointer("/spec/suspend") == Some(&Value::Bool(true)) {
                return Some((Health::Suspended, "Suspended".into()));
            }
            let conditions = object
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let condition = |kind: &str| conditions.iter().take(128).find(|c| c["type"] == kind);
            let ready = condition("Ready");
            let reconciling = condition("Reconciling").is_some_and(|c| c["status"] == "True");
            let health = match ready.and_then(|c| c["status"].as_str()) {
                Some("True") => Health::Healthy,
                Some("False") => Health::Unhealthy,
                Some(_) => Health::Progressing,
                None if reconciling => Health::Progressing,
                None => Health::Unknown,
            };
            let revision = text("/status/lastAppliedRevision")
                .or_else(|| text("/status/lastAttemptedRevision"))
                .or_else(|| text("/status/artifact/revision"))
                .map(short_revision);
            let message = ready
                .and_then(|c| c["message"].as_str())
                .map(first_sentence)
                .filter(|m| !m.is_empty());
            let summary = [revision, message]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            Some((
                health,
                if summary.is_empty() {
                    "Ready not reported".into()
                } else {
                    summary
                },
            ))
        }
    }
}
#[derive(Clone, Debug)]
pub struct ResourceRow {
    pub target: Option<ResourceTarget>,
    pub name: String,
    pub namespace: Option<String>,
    pub uid: Option<String>,
    pub health: Health,
    pub operation_toggled: bool,
    pub summary: String,
    pub ready: Option<u64>,
    pub desired: Option<u64>,
    /// A Node's allocatable CPU (millicores) and memory (bytes).
    pub allocatable_cpu_milli: Option<u64>,
    pub allocatable_memory_bytes: Option<u64>,
    /// A workload's Pod selector, when it selects by `matchLabels` alone.
    pub selector: Option<std::collections::BTreeMap<String, String>>,
    /// The kind's per-kind column texts (`columns::for_kind`), empty without a spec.
    pub cells: Vec<String>,
    /// Each cell's tone, beside `cells` (empty when none warns).
    pub tones: Vec<Option<crate::columns::CellTone>>,
    /// Unix seconds of `metadata.creationTimestamp`.
    pub created: Option<i64>,
    /// `metadata.resourceVersion`: changes exactly when the object does.
    pub version: Option<String>,
}
#[derive(Clone, Debug)]
pub struct ResourcePage {
    pub stamp: Stamp,
    pub revision: u64,
    pub state: ResourceState,
    pub offset: usize,
    pub total: usize,
    pub rows: Vec<ResourceRow>,
}
pub fn resource_page(
    snapshot: &ResourceSnapshot,
    resource: &ResourceType,
    offset: usize,
    limit: usize,
) -> Result<ResourcePage, Error> {
    resource_page_ordered(snapshot, resource, offset, limit, None)
}

/// Sort indices into a single immutable list. Compute each key just once,
/// including workload sums, and keep missing readings below actual zeroes.
pub fn resource_order(
    snapshot: &ResourceSnapshot,
    key: &str,
    descending: bool,
    usage: impl Fn(&Value) -> Option<f64>,
) -> Vec<usize> {
    use crate::columns::SortKey;
    let mut keyed = snapshot
        .objects
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let value = match key {
                "cpu" | "memory" => usage(o).filter(|v| v.is_finite()).map(SortKey::Number),
                "health" => Some(SortKey::Text(health(o).0.label().to_owned())),
                "summary" => Some(SortKey::Text(health(o).1)),
                _ if key.starts_with('/') => o.pointer(key).and_then(|v| match v {
                    Value::Null => None,
                    Value::Number(n) => n.as_f64().map(SortKey::Number),
                    Value::String(s) => Some(SortKey::Text(s.clone())),
                    _ => Some(SortKey::Text(v.to_string())),
                }),
                _ => crate::columns::sort_key(o, key),
            };
            let meta = &o["metadata"];
            (i, value, meta["name"].as_str(), meta["uid"].as_str())
        })
        .collect::<Vec<_>>();
    keyed.sort_unstable_by(|a, b| {
        crate::columns::compare(&a.1, &b.1, descending)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.0.cmp(&b.0))
    });
    keyed.into_iter().map(|r| r.0).collect()
}

/// Page a user-selected order without copying the objects or disturbing the
/// subscription. The caller retains this order only for the source snapshot.
pub fn resource_page_ordered(
    snapshot: &ResourceSnapshot,
    resource: &ResourceType,
    offset: usize,
    limit: usize,
    order: Option<&[usize]>,
) -> Result<ResourcePage, Error> {
    if limit == 0
        || limit > MAX_PAGE_ROWS
        || offset > snapshot.objects.len()
        || order.is_some_and(|o| o.len() != snapshot.objects.len())
    {
        return Err(err(
            ErrorKind::Validation,
            "Choose a valid resource page of at most 128 rows.",
        ));
    }
    let rows = (offset..(offset + limit).min(snapshot.objects.len()))
        .map(|position| {
            let index = order.map_or(position, |o| o[position]);
            let object = snapshot
                .objects
                .get(index)
                .ok_or_else(|| err(ErrorKind::Validation, "Invalid resource order."))?;
            resource_row(&snapshot.stamp, resource, object)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ResourcePage {
        stamp: snapshot.stamp.clone(),
        revision: snapshot.revision,
        state: snapshot.state.clone(),
        offset,
        total: snapshot.objects.len(),
        rows,
    })
}
/// The labels a StatefulSet, DaemonSet, ReplicaSet or Job selects its Pods by;
/// none when it also selects by expressions, as `kubectl top` cannot sum those.
pub fn workload_selector(
    resource: &ResourceType,
    object: &Value,
) -> Option<std::collections::BTreeMap<String, String>> {
    let workload = matches!(
        (resource.group.as_str(), resource.kind.as_str()),
        ("apps", "StatefulSet" | "DaemonSet" | "ReplicaSet") | ("batch", "Job")
    );
    let selector = &object["spec"]["selector"];
    if !workload
        || selector["matchExpressions"]
            .as_array()
            .is_some_and(|e| !e.is_empty())
    {
        return None;
    }
    let labels = selector["matchLabels"].as_object()?;
    if labels.is_empty() || labels.len() > 32 {
        return None;
    }
    labels
        .iter()
        .map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect()
}
/// A Node in the list: cordoned first, then its roles and kubelet version.
fn node_summary(object: &Value) -> String {
    let mut roles: Vec<&str> = object["metadata"]["labels"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, _)| key.strip_prefix("node-role.kubernetes.io/"))
        .filter(|role| !role.is_empty() && role.len() <= 63)
        .take(4)
        .collect();
    roles.sort_unstable();
    let mut parts: Vec<String> = Vec::new();
    if object["spec"]["unschedulable"] == true {
        parts.push("Cordoned".into());
    }
    if !roles.is_empty() {
        parts.push(roles.join(", "));
    }
    if let Some(version) = object["status"]["nodeInfo"]["kubeletVersion"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 64)
    {
        parts.push(version.into());
    }
    if parts.is_empty() {
        "Node conditions".into()
    } else {
        parts.join(" · ")
    }
}
pub fn resource_row(
    stamp: &Stamp,
    resource: &ResourceType,
    object: &Value,
) -> Result<ResourceRow, Error> {
    let name = object["metadata"]["name"]
        .as_str()
        .ok_or_else(|| err(ErrorKind::Validation, "Resource has no name."))?;
    let uid = object["metadata"]["uid"]
        .as_str()
        .filter(|uid| !uid.is_empty());
    if uid.is_none() && !resource.volatile() {
        return Err(err(
            ErrorKind::Validation,
            "Persistent resource has no UID.",
        ));
    }
    let (health, summary, ready, desired) = health(object);
    let namespace = object["metadata"]["namespace"].as_str().map(str::to_owned);
    let node = resource.group.is_empty() && resource.kind == "Node";
    let allocatable = |key: &str| {
        object["status"]["allocatable"][key]
            .as_str()
            .and_then(crate::metrics::quantity)
            .filter(|v| node && v.is_finite() && *v > 0.)
    };
    let cells = crate::columns::row_cells(&resource.group, &resource.kind, object);
    Ok(ResourceRow {
        operation_toggled: object["spec"][if node { "unschedulable" } else { "suspend" }]
            .as_bool()
            .unwrap_or(false),
        selector: workload_selector(resource, object),
        tones: if cells.iter().any(|c| c.tone.is_some()) {
            cells.iter().map(|c| c.tone).collect()
        } else {
            Vec::new()
        },
        cells: cells.into_iter().map(|c| c.text).collect(),
        created: crate::columns::created(object),
        version: object["metadata"]["resourceVersion"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 128)
            .map(str::to_owned),
        allocatable_cpu_milli: allocatable("cpu").map(|v| (v * 1000.).round() as u64),
        allocatable_memory_bytes: allocatable("memory").map(|v| v.round() as u64),
        target: uid.map(|uid| ResourceTarget {
            stamp: stamp.clone(),
            resource: resource.clone(),
            namespace: namespace.clone(),
            name: name.into(),
            uid: uid.into(),
        }),
        name: name.into(),
        namespace,
        uid: uid.map(str::to_owned),
        health,
        summary,
        ready,
        desired,
    })
}
/// Whether this built-in has an operational health contract. Unknown/custom
/// types remain eligible for reported phase/conditions; they are not assumed healthy.
pub fn reports_health(group: &str, kind: &str) -> bool {
    !matches!(
        (group, kind),
        (
            "" | "v1",
            "Secret"
                | "ConfigMap"
                | "ServiceAccount"
                | "Service"
                | "Endpoints"
                | "PodTemplate"
                | "LimitRange"
                | "ResourceQuota"
                | "Event"
        ) | (
            "rbac.authorization.k8s.io",
            "Role" | "ClusterRole" | "RoleBinding" | "ClusterRoleBinding"
        ) | (
            "storage.k8s.io",
            "StorageClass" | "CSIDriver" | "CSINode" | "VolumeAttributesClass"
        ) | (
            "networking.k8s.io",
            "NetworkPolicy" | "IngressClass" | "Ingress"
        ) | ("discovery.k8s.io", "EndpointSlice")
            | ("events.k8s.io", "Event")
            | ("scheduling.k8s.io", "PriorityClass")
            | ("node.k8s.io", "RuntimeClass")
            | ("certificates.k8s.io", "CertificateSigningRequest")
            | ("admissionregistration.k8s.io", _)
            | ("policy", "PodDisruptionBudget")
            | ("batch", "CronJob")
    )
}
fn health(object: &Value) -> (Health, String, Option<u64>, Option<u64>) {
    let conditions = object["status"]["conditions"].as_array();
    let condition = |kind: &str, status: &str| {
        conditions.is_some_and(|conditions| {
            conditions
                .iter()
                .any(|c| c["type"] == kind && c["status"] == status)
        })
    };
    let kind = object["kind"].as_str().unwrap_or("");
    let group = object["apiVersion"]
        .as_str()
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    if let Some((health, summary)) = gitops_health(object) {
        return (health, summary, None, None);
    }
    // Configuration, constraint and schedule observations are not runtime
    // health. Absence is normal; preserve useful facts without inventing zeroes.
    if !reports_health(group, kind) {
        let summary = match (group, kind) {
            ("v1", "Secret") => {
                let kind = object["type"].as_str().unwrap_or("Opaque");
                object["data"].as_object().map_or_else(
                    || kind.into(),
                    |keys| format!("{kind} · {} keys", keys.len()),
                )
            }
            ("v1", "ConfigMap") => {
                match (object["data"].as_object(), object["binaryData"].as_object()) {
                    (None, None) => if object["immutable"] == true {
                        "Immutable"
                    } else {
                        "Mutable"
                    }
                    .into(),
                    (data, binary) => format!(
                        "{} keys",
                        data.map_or(0, |m| m.len()) + binary.map_or(0, |m| m.len())
                    ),
                }
            }
            ("v1", "ServiceAccount") => "Service account".into(),
            ("v1", "Service") => format!(
                "{} · {} ports",
                object["spec"]["type"].as_str().unwrap_or("ClusterIP"),
                object["spec"]["ports"].as_array().map_or(0, |v| v.len())
            ),
            ("v1", "ResourceQuota") => "Resource usage and constraints".into(),
            ("batch", "CronJob") => format!(
                "{} · {}",
                object["spec"]["schedule"]
                    .as_str()
                    .unwrap_or("Schedule not reported"),
                if object["spec"]["suspend"] == true {
                    "Suspended"
                } else {
                    "Scheduled"
                }
            ),
            ("policy", "PodDisruptionBudget") => {
                object["status"]["disruptionsAllowed"].as_u64().map_or_else(
                    || "Disruption allowance not reported".into(),
                    |n| format!("{n} disruptions allowed"),
                )
            }
            ("v1" | "events.k8s.io", "Event") => format!(
                "{} · {}",
                object["type"].as_str().unwrap_or("Event"),
                object["reason"].as_str().unwrap_or("Reason not reported")
            ),
            ("rbac.authorization.k8s.io", "Role" | "ClusterRole") => format!(
                "{} rules",
                object["rules"].as_array().map_or(0, |v| v.len())
            ),
            ("rbac.authorization.k8s.io", "RoleBinding" | "ClusterRoleBinding") => format!(
                "{} subjects · {}",
                object["subjects"].as_array().map_or(0, |v| v.len()),
                object["roleRef"]["name"]
                    .as_str()
                    .unwrap_or("Role not reported")
            ),
            ("v1", "LimitRange") => "Resource constraints".into(),
            ("storage.k8s.io", _) => "Storage configuration".into(),
            ("networking.k8s.io", _) => "Network configuration".into(),
            ("scheduling.k8s.io" | "node.k8s.io" | "admissionregistration.k8s.io", _) => {
                "Cluster configuration".into()
            }
            _ => "Resource configuration".into(),
        };
        return (Health::NotApplicable, summary, None, None);
    }
    if kind == "Pod" && group == "v1" {
        let phase = object["status"]["phase"].as_str().unwrap_or("Unknown");
        let statuses = object["status"]["containerStatuses"].as_array();
        let desired = object["spec"]["containers"]
            .as_array()
            .map(|v| v.len() as u64);
        let ready = statuses.map(|v| v.iter().filter(|s| s["ready"] == true).count() as u64);
        let failed = object["status"]["initContainerStatuses"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(statuses.into_iter().flatten())
            .any(|c| {
                c.pointer("/state/waiting/reason")
                    .and_then(Value::as_str)
                    .is_some_and(|reason| {
                        [
                            "CrashLoopBackOff",
                            "ImagePullBackOff",
                            "ErrImagePull",
                            "CreateContainerConfigError",
                        ]
                        .contains(&reason)
                    })
                    || c.pointer("/state/terminated/exitCode")
                        .and_then(Value::as_i64)
                        .is_some_and(|n| n != 0)
            });
        let health = match phase {
            "Succeeded" => Health::Completed,
            "Failed" => Health::Unhealthy,
            _ if failed || condition("PodScheduled", "False") => Health::Unhealthy,
            "Running" if condition("Ready", "True") => Health::Healthy,
            "Pending" | "Running" => Health::Progressing,
            _ => Health::Unknown,
        };
        // What a row needs at a glance: the waiting reason when a container is
        // stuck, readiness and restarts, as the Pods table shows them.
        let waiting = object["status"]["initContainerStatuses"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(statuses.into_iter().flatten())
            .find_map(|c| c.pointer("/state/waiting/reason").and_then(Value::as_str))
            .filter(|reason| !reason.is_empty() && reason.len() <= 64);
        let restarts: u64 = statuses
            .into_iter()
            .flatten()
            .filter_map(|c| c["restartCount"].as_u64())
            .sum();
        let mut summary = waiting.unwrap_or(phase).to_owned();
        if let (Some(ready), Some(desired)) = (ready, desired)
            && phase != "Succeeded"
        {
            summary.push_str(&format!(" · {ready}/{desired} ready"));
        }
        if restarts > 0 {
            summary.push_str(&format!(
                " · {restarts} restart{}",
                if restarts == 1 { "" } else { "s" }
            ));
        }
        return (health, summary, ready, desired);
    }
    if group == "apps" && ["Deployment", "StatefulSet", "DaemonSet", "ReplicaSet"].contains(&kind) {
        let rollout = crate::operations::rollout_status(object);
        let state = match rollout.state {
            crate::operations::RolloutState::Complete => Health::Healthy,
            crate::operations::RolloutState::Failed => Health::Unhealthy,
            crate::operations::RolloutState::Progressing => Health::Progressing,
            _ => Health::Unknown,
        };
        // Counts, then the one reason that changes what to do next: the
        // failing condition's reason, or Paused.
        let mut summary = format!(
            "{} / {} ready",
            rollout.ready.map_or("?".into(), |v| v.to_string()),
            rollout.desired.map_or("?".into(), |v| v.to_string())
        );
        let failure = rollout.conditions.iter().find_map(|c| {
            ((c["type"] == "Progressing" && c["status"] == "False")
                || (c["type"] == "ReplicaFailure" && c["status"] == "True"))
                .then(|| c["reason"].as_str())
                .flatten()
                .filter(|r| !r.is_empty() && r.len() <= 64)
        });
        match rollout.state {
            crate::operations::RolloutState::Failed => {
                summary.push_str(&format!(" · {}", failure.unwrap_or("Rollout failed")));
            }
            crate::operations::RolloutState::Paused => summary.push_str(" · Paused"),
            _ => {}
        }
        return (state, summary, rollout.ready, rollout.desired);
    }
    if group == "batch" && kind == "Job" {
        let failed = object["status"]["conditions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["type"] == "Failed" && c["status"] == "True");
        let succeeded = object["status"]["succeeded"].as_u64();
        let active = object["status"]["active"].as_u64().unwrap_or(0);
        let (state, summary) = if condition("Complete", "True") {
            (
                Health::Completed,
                format!("Complete · {} succeeded", succeeded.unwrap_or(0)),
            )
        } else if let Some(failed) = failed {
            (
                Health::Unhealthy,
                format!(
                    "Failed · {}",
                    failed["reason"]
                        .as_str()
                        .filter(|r| !r.is_empty() && r.len() <= 64)
                        .unwrap_or("Failed condition")
                ),
            )
        } else if object["spec"]["suspend"] == true {
            (Health::Suspended, "Suspended".into())
        } else if active > 0 {
            (Health::Progressing, format!("Running · {active} active"))
        } else {
            (Health::Progressing, "Pending".into())
        };
        return (
            state,
            summary,
            succeeded,
            object["spec"]["completions"].as_u64(),
        );
    }
    if group == "autoscaling" && kind == "HorizontalPodAutoscaler" {
        let failed = condition("AbleToScale", "False") || condition("ScalingActive", "False");
        let health = if failed {
            Health::Unhealthy
        } else if condition("AbleToScale", "True") && condition("ScalingActive", "True") {
            Health::Healthy
        } else {
            Health::Unknown
        };
        return (
            health,
            if failed {
                "Scaling conditions require attention".into()
            } else if condition("ScalingLimited", "True") {
                "Scaling limited by configured bounds".into()
            } else {
                "Scaling conditions".into()
            },
            object["status"]["currentReplicas"].as_u64(),
            object["status"]["desiredReplicas"].as_u64(),
        );
    }
    if group == "apiextensions.k8s.io" && kind == "CustomResourceDefinition" {
        let (health, summary) =
            if condition("NamesAccepted", "False") || condition("Established", "False") {
                (Health::Unhealthy, "Definition not established")
            } else if condition("Terminating", "True") {
                (Health::Progressing, "Terminating")
            } else if condition("Established", "True") {
                (Health::Healthy, "Established")
            } else {
                (Health::Unknown, "Establishment not reported")
            };
        return (health, summary.into(), None, None);
    }
    if group == "storage.k8s.io" && kind == "VolumeAttachment" {
        let (health, summary) = if !object["status"]["attachError"].is_null()
            || !object["status"]["detachError"].is_null()
        {
            (Health::Unhealthy, "Attachment error")
        } else {
            match object["status"]["attached"].as_bool() {
                Some(true) => (Health::Healthy, "Attached"),
                Some(false) => (Health::Progressing, "Not attached"),
                None => (Health::Unknown, "Attachment not reported"),
            }
        };
        return (health, summary.into(), None, None);
    }
    if group == "v1" && kind == "Node" {
        let pressure = [
            "DiskPressure",
            "MemoryPressure",
            "PIDPressure",
            "NetworkUnavailable",
        ]
        .iter()
        .any(|name| condition(name, "True"));
        return (
            if pressure {
                Health::Unhealthy
            } else if condition("Ready", "True") {
                Health::Healthy
            } else if condition("Ready", "False") {
                Health::Unhealthy
            } else {
                Health::Unknown
            },
            if pressure {
                "Node pressure or network conditions require attention".into()
            } else {
                node_summary(object)
            },
            None,
            None,
        );
    }
    // Ready/Available conditions say more than a free-form phase (custom
    // resources often report both); the phase stays the summary.
    let phase = object["status"]["phase"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(|p| p.chars().take(256).collect::<String>());
    if condition("Ready", "False")
        || condition("Available", "False")
        || condition("Degraded", "True")
    {
        (
            Health::Unhealthy,
            phase.unwrap_or_else(|| "Conditions require attention".into()),
            None,
            None,
        )
    } else if condition("Ready", "True") || condition("Available", "True") {
        (
            Health::Healthy,
            phase.unwrap_or_else(|| "Ready".into()),
            None,
            None,
        )
    } else if let Some(phase) = phase {
        (
            match phase.as_str() {
                "Bound" | "Active" | "Available" => Health::Healthy,
                "Failed" | "Lost" => Health::Unhealthy,
                "Pending" | "Released" | "Terminating" => Health::Progressing,
                _ => Health::Unknown,
            },
            phase,
            None,
            None,
        )
    } else {
        (
            Health::Unknown,
            "No health conditions reported".into(),
            None,
            None,
        )
    }
}

#[cfg(test)]
mod gitops_row_tests {
    use super::*;
    use serde_json::json;

    fn argo(status: Value) -> Value {
        json!({"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"app","uid":"u"},"status":status})
    }
    fn flux(spec: Value, status: Value) -> Value {
        json!({"apiVersion":"kustomize.toolkit.fluxcd.io/v1","kind":"Kustomization","metadata":{"name":"app","uid":"u"},"spec":spec,"status":status})
    }

    #[test]
    fn an_argo_application_reads_its_health_sync_and_short_revision() {
        let sha = "4f0c2a91d3b6e7f8a9b0c1d2e3f4a5b6c7d8e9f0";
        for (status, health, summary) in [
            (
                json!({"health":{"status":"Healthy"},"sync":{"status":"Synced","revision":sha}}),
                Health::Healthy,
                "Synced · 4f0c2a9",
            ),
            (
                json!({"health":{"status":"Degraded"},"sync":{"status":"OutOfSync","revision":sha}}),
                Health::Unhealthy,
                "OutOfSync · 4f0c2a9",
            ),
            (
                json!({"health":{"status":"Progressing"},"sync":{"status":"OutOfSync","revision":sha},"operationState":{"phase":"Failed"}}),
                Health::Progressing,
                "Sync failed · 4f0c2a9",
            ),
            (
                json!({"health":{"status":"Suspended"},"sync":{"status":"Synced"}}),
                Health::Suspended,
                "Synced",
            ),
            (
                json!({"health":{"status":"Missing"},"sync":{"status":"OutOfSync","revisions":["v1.4.0"]}}),
                Health::Missing,
                "OutOfSync · v1.4.0",
            ),
            (
                json!({"sync":{"status":"Synced"},"operationState":{"phase":"Running"}}),
                Health::Unknown,
                "Syncing",
            ),
            (json!({}), Health::Unknown, "Sync unknown"),
        ] {
            assert_eq!(
                gitops_health(&argo(status)).unwrap(),
                (health, summary.to_owned())
            );
        }
    }

    #[test]
    fn a_flux_object_reads_ready_reconciling_and_suspend() {
        let revision = "main@sha1:4f0c2a91d3b6e7f8a9b0c1d2e3f4a5b6c7d8e9f0";
        for (spec, status, health, summary) in [
            (
                json!({}),
                json!({"lastAppliedRevision":revision,"conditions":[{"type":"Ready","status":"True","message":"Applied revision: main@sha1:4f0c2a9. Next run in 5m."}]}),
                Health::Healthy,
                "main@sha1:4f0c2a9 · Applied revision: main@sha1:4f0c2a9",
            ),
            (
                json!({"suspend":false}),
                json!({"lastAttemptedRevision":"1.2.3","conditions":[{"type":"Ready","status":"False","message":"kustomize build failed: accumulating resources\nmore"}]}),
                Health::Unhealthy,
                "1.2.3 · kustomize build failed: accumulating resources",
            ),
            (
                json!({}),
                json!({"conditions":[{"type":"Ready","status":"Unknown","message":"Reconciliation in progress"}]}),
                Health::Progressing,
                "Reconciliation in progress",
            ),
            (
                json!({}),
                json!({"conditions":[{"type":"Reconciling","status":"True"}]}),
                Health::Progressing,
                "Ready not reported",
            ),
            (
                json!({"suspend":true}),
                json!({"conditions":[{"type":"Ready","status":"False"}]}),
                Health::Suspended,
                "Suspended",
            ),
            (json!({}), json!({}), Health::Unknown, "Ready not reported"),
        ] {
            assert_eq!(
                gitops_health(&flux(spec, status)).unwrap(),
                (health, summary.to_owned())
            );
        }
        let source = json!({"apiVersion":"source.toolkit.fluxcd.io/v1","kind":"GitRepository","metadata":{"name":"repo","uid":"u"},"status":{"artifact":{"revision":revision},"conditions":[{"type":"Ready","status":"True","message":"stored artifact for revision 'main@sha1:4f0c2a9'"}]}});
        assert_eq!(
            gitops_health(&source).unwrap().1,
            "main@sha1:4f0c2a9 · stored artifact for revision 'main@sha1:4f0c2a9'"
        );
    }

    #[test]
    fn other_kinds_keep_their_generic_health() {
        for object in [
            json!({"apiVersion":"sample.io/v1","kind":"Application","metadata":{"name":"a","uid":"u"}}),
            json!({"apiVersion":"argoproj.io/v1alpha1","kind":"AppProject","metadata":{"name":"a","uid":"u"}}),
            json!({"apiVersion":"example.toolkit.fluxcd.io/v1","kind":"Alert","metadata":{"name":"a","uid":"u"}}),
        ] {
            assert_eq!(gitops_health(&object), None);
            assert_eq!(
                health(&object).1,
                "No health conditions reported",
                "{object}"
            );
        }
        assert_eq!(short_revision("HEAD"), "HEAD");
        assert_eq!(short_revision(&"x".repeat(100)).chars().count(), 64);
    }
}
#[cfg(test)]
mod node_row_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pod_row_reads_its_waiting_reason_readiness_and_restarts() {
        let pod = |phase: &str, statuses: serde_json::Value| {
            json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"p","uid":"u"},
                "spec":{"containers":[{"name":"a"},{"name":"b"}]},
                "status":{"phase":phase,"containerStatuses":statuses}})
        };
        let running = pod(
            "Running",
            json!([{"name":"a","ready":true,"restartCount":0},{"name":"b","ready":true,"restartCount":2}]),
        );
        assert_eq!(health(&running).1, "Running · 2/2 ready · 2 restarts");
        let crashing = pod(
            "Running",
            json!([{"name":"a","ready":false,"restartCount":12,"state":{"waiting":{"reason":"CrashLoopBackOff"}}},{"name":"b","ready":true,"restartCount":1}]),
        );
        let (health_state, summary, _, _) = health(&crashing);
        assert_eq!(summary, "CrashLoopBackOff · 1/2 ready · 13 restarts");
        assert_eq!(health_state, Health::Unhealthy);
        let done = pod(
            "Succeeded",
            json!([{"name":"a","ready":false,"restartCount":0},{"name":"b","ready":false,"restartCount":0}]),
        );
        assert_eq!(health(&done).1, "Succeeded");
    }

    #[test]
    fn a_node_row_names_roles_version_and_allocatable() {
        let stamp = Stamp {
            connection: "c".into(),
            epoch: 1,
            generation: 1,
        };
        let resource = ResourceType {
            kind: "Node".into(),
            plural: "nodes".into(),
            version: "v1".into(),
            ..Default::default()
        };
        let node = |labels: Value, unschedulable: bool| {
            json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"n","uid":"u","labels":labels},
                "spec":{"unschedulable":unschedulable},
                "status":{"allocatable":{"cpu":"3920m","memory":"16Gi"},"nodeInfo":{"kubeletVersion":"v1.31.2"},
                    "conditions":[{"type":"Ready","status":"True"}]}})
        };
        let row = resource_row(
            &stamp,
            &resource,
            &node(json!({"node-role.kubernetes.io/worker":"","node-role.kubernetes.io/control-plane":""}), false),
        )
        .unwrap();
        assert_eq!(row.summary, "control-plane, worker · v1.31.2");
        assert_eq!(row.allocatable_cpu_milli, Some(3920));
        assert_eq!(row.allocatable_memory_bytes, Some(16 * 1024 * 1024 * 1024));
        let row = resource_row(&stamp, &resource, &node(json!({}), true)).unwrap();
        assert_eq!(row.summary, "Cordoned · v1.31.2");
        assert_eq!(row.selector, None);
    }

    #[test]
    fn a_workload_row_keeps_a_label_selector_only() {
        let stamp = Stamp {
            connection: "c".into(),
            epoch: 1,
            generation: 1,
        };
        let resource = ResourceType {
            group: "apps".into(),
            kind: "StatefulSet".into(),
            plural: "statefulsets".into(),
            version: "v1".into(),
            ..Default::default()
        };
        let set = |selector: Value| {
            json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"name":"db","namespace":"n","uid":"u"},
                "spec":{"selector":selector}})
        };
        let row =
            resource_row(&stamp, &resource, &set(json!({"matchLabels":{"app":"db"}}))).unwrap();
        assert_eq!(
            row.selector,
            Some([("app".to_owned(), "db".to_owned())].into_iter().collect())
        );
        let expressions = json!({"matchLabels":{"app":"db"},"matchExpressions":[{"key":"tier","operator":"Exists"}]});
        assert_eq!(
            resource_row(&stamp, &resource, &set(expressions))
                .unwrap()
                .selector,
            None
        );
        assert_eq!(
            resource_row(&stamp, &resource, &set(json!({})))
                .unwrap()
                .selector,
            None
        );
    }
}
