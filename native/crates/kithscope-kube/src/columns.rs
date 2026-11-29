//! Per-kind list columns: what a generic list shows for a kind beyond Name,
//! Namespace and Status, computed off the UI thread where rows are built.
//!
//! A kind without a spec keeps the one Details summary column. Every generic
//! list also gets Age ([`AGE`]), sorted by creation time.
//!
//! A cell showing how long ago something happened formats it with
//! `relative::since`, so the list can re-format it as time passes
//! ([`relative::at`]).
//!
//! # Adding a kind
//!
//! 1. Write `fn cells(object: &Value) -> Vec<Cell>` returning one [`Cell`] per
//!    column, in order (see `networking.rs`). Use [`Cell::text`],
//!    [`Cell::number`] and [`Cell::missing`]; texts are bounded for you.
//!    [`Cell::toned`] marks a cell whose value itself warns (a wildcard grant,
//!    an exhausted quota); the Status column keeps the row's health.
//! 2. Declare its columns as a `static` [`Kind`] beside it.
//! 3. Add one line to [`REGISTRY`] naming its API group and kind.
//!
//! List snapshots carry no annotations except [`LIST_ANNOTATIONS`]; add a key
//! there (a short flag, never a value that could hold a document) when a
//! column reads it.
//!
//! Column keys are DataTable keys and sort keys at once: a key is either a JSON
//! pointer (sorted by that field, like `/metadata/name`) or a short computed
//! name (`ports`, sorted by its cell's [`SortKey`]). One key reads the same
//! everywhere, so a key reused across kinds keeps one alignment.
use serde_json::Value;

/// How a column's cells line up: text at the start, numbers at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
}
/// One list column a kind declares.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    /// DataTable key and sort key; never one of the reserved keys
    /// (`/metadata/name`, `/metadata/namespace`, `health`, `cpu`, `memory`,
    /// `summary`, `age`, `actions`, `scrollbar`).
    pub key: &'static str,
    pub title: &'static str,
    /// Preferred width in points; the list shrinks columns towards [`MIN_WIDTH`]
    /// before it hides any.
    pub width: f32,
    pub align: Align,
    pub sortable: bool,
    /// 1 is kept longest; when even minimum widths do not fit, the highest
    /// number is hidden first.
    pub priority: u8,
    /// Takes the width left over once every column has its preferred width.
    pub grow: bool,
}
/// Annotations a list keeps for its columns; every other annotation is
/// dropped from list snapshots (`dynamic::redact`). Only short flags belong here.
pub(crate) const LIST_ANNOTATIONS: &[&str] = &[
    "ingressclass.kubernetes.io/is-default-class",
    "kubernetes.io/ingress.class",
    "storageclass.kubernetes.io/is-default-class",
    "storageclass.beta.kubernetes.io/is-default-class",
];
/// The narrowest a per-kind column becomes before columns are hidden.
pub const MIN_WIDTH: f32 = 64.;
/// Every generic list ends with Age; it sorts by creation time, newest first
/// when ascending (the youngest is the smallest age).
pub const AGE: Column = Column {
    key: "age",
    title: "Age",
    width: 64.,
    align: Align::End,
    sortable: true,
    priority: 1,
    grow: false,
};
/// A cell's sort value. Cells without one sort after every cell with one, in
/// either direction.
#[derive(Clone, Debug, PartialEq)]
pub enum SortKey {
    Number(f64),
    Text(String),
}
impl SortKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(_), Self::Text(_)) => std::cmp::Ordering::Less,
            (Self::Text(_), Self::Number(_)) => std::cmp::Ordering::Greater,
        }
    }
}
/// The longest text a cell carries; the full value is in the inspector.
pub(crate) const MAX_CELL: usize = 256;
/// What a missing value reads as.
pub const MISSING: &str = "—";
/// How a cell whose value warns reads: in the warning or danger text colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellTone {
    Warning,
    Danger,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub text: String,
    pub sort: Option<SortKey>,
    pub tone: Option<CellTone>,
}
impl Cell {
    /// The cell drawn in `tone`; a missing value never is.
    pub(crate) fn toned(mut self, tone: Option<CellTone>) -> Self {
        self.tone = tone.filter(|_| self.text != MISSING);
        self
    }
    /// Text that sorts as itself, case-insensitively.
    pub(crate) fn text(text: impl AsRef<str>) -> Self {
        let text = bounded(text.as_ref());
        if text.is_empty() {
            return Self::missing();
        }
        Self {
            sort: Some(SortKey::Text(text.to_lowercase())),
            text,
            tone: None,
        }
    }
    /// Text that sorts by `value`.
    pub(crate) fn number(text: impl AsRef<str>, value: f64) -> Self {
        Self {
            text: bounded(text.as_ref()),
            sort: value.is_finite().then_some(SortKey::Number(value)),
            tone: None,
        }
    }
    /// Text with an explicit sort value.
    pub(crate) fn sorted(text: impl AsRef<str>, sort: Option<SortKey>) -> Self {
        Self {
            text: bounded(text.as_ref()),
            sort,
            tone: None,
        }
    }
    /// "—", sorted last.
    pub(crate) fn missing() -> Self {
        Self {
            text: MISSING.into(),
            sort: None,
            tone: None,
        }
    }
}
fn bounded(text: &str) -> String {
    crate::ellipsize(text, MAX_CELL)
}
/// A kind's columns and how one object fills them.
pub struct Kind {
    pub columns: &'static [Column],
    /// One cell per column, in order. Runs on the list's worker, never on the
    /// UI thread.
    pub cells: fn(&Value) -> Vec<Cell>,
}

pub mod networking;
// ── Workloads: modules
pub mod workloads;
//
// ── Configuration: modules
pub mod configuration;
//
// ── Storage: modules
pub mod storage;
//
// ── Access control: modules
pub mod access;
//
// ── Cluster: modules
pub mod admission;
pub mod cluster;
//
// ── Custom resources: modules
pub mod custom;
//
// ── Relative times (Age, "ago", running durations)
pub mod relative;
pub use relative::age;
//

/// The registry: one line per audited kind (core group as "").
// One line per kind keeps parallel additions apart.
#[rustfmt::skip]
static REGISTRY: &[(&str, &str, &Kind)] = &[
    ("", "Service", &networking::SERVICE),
    ("", "Endpoints", &networking::ENDPOINTS),
    ("networking.k8s.io", "Ingress", &networking::INGRESS),
    ("networking.k8s.io", "IngressClass", &networking::INGRESS_CLASS),
    ("networking.k8s.io", "NetworkPolicy", &networking::NETWORK_POLICY),
    ("discovery.k8s.io", "EndpointSlice", &networking::ENDPOINT_SLICE),
    // ── Workloads
    ("apps", "ReplicaSet", &workloads::REPLICA_SET),
    ("apps", "StatefulSet", &workloads::STATEFUL_SET),
    ("apps", "DaemonSet", &workloads::DAEMON_SET),
    ("batch", "Job", &workloads::JOB),
    ("batch", "CronJob", &workloads::CRON_JOB),
    //
    // ── Configuration
    ("", "ConfigMap", &configuration::CONFIG_MAP),
    ("", "Secret", &configuration::SECRET),
    ("autoscaling", "HorizontalPodAutoscaler", &configuration::HPA),
    ("policy", "PodDisruptionBudget", &configuration::PDB),
    ("", "ResourceQuota", &configuration::RESOURCE_QUOTA),
    ("", "LimitRange", &configuration::LIMIT_RANGE),
    //
    // ── Storage
    ("", "PersistentVolumeClaim", &storage::PERSISTENT_VOLUME_CLAIM),
    ("", "PersistentVolume", &storage::PERSISTENT_VOLUME),
    ("storage.k8s.io", "StorageClass", &storage::STORAGE_CLASS),
    ("storage.k8s.io", "VolumeAttachment", &storage::VOLUME_ATTACHMENT),
    ("storage.k8s.io", "CSIDriver", &storage::CSI_DRIVER),
    ("storage.k8s.io", "CSINode", &storage::CSI_NODE),
    //
    // ── Access control
    ("", "ServiceAccount", &access::SERVICE_ACCOUNT),
    ("rbac.authorization.k8s.io", "Role", &access::ROLE),
    ("rbac.authorization.k8s.io", "ClusterRole", &access::CLUSTER_ROLE),
    ("rbac.authorization.k8s.io", "RoleBinding", &access::BINDING),
    ("rbac.authorization.k8s.io", "ClusterRoleBinding", &access::BINDING),
    //
    // ── Cluster
    ("", "Node", &cluster::NODE),
    ("", "Namespace", &cluster::NAMESPACE),
    ("", "Event", &cluster::EVENT),
    ("events.k8s.io", "Event", &cluster::EVENT),
    ("scheduling.k8s.io", "PriorityClass", &cluster::PRIORITY_CLASS),
    ("node.k8s.io", "RuntimeClass", &cluster::RUNTIME_CLASS),
    ("apiregistration.k8s.io", "APIService", &cluster::API_SERVICE),
    ("certificates.k8s.io", "CertificateSigningRequest", &cluster::CERTIFICATE_SIGNING_REQUEST),
    ("admissionregistration.k8s.io", "MutatingWebhookConfiguration", &admission::WEBHOOK_CONFIGURATION),
    ("admissionregistration.k8s.io", "ValidatingWebhookConfiguration", &admission::WEBHOOK_CONFIGURATION),
    ("admissionregistration.k8s.io", "ValidatingAdmissionPolicy", &admission::VALIDATING_ADMISSION_POLICY),
    ("admissionregistration.k8s.io", "ValidatingAdmissionPolicyBinding", &admission::VALIDATING_ADMISSION_POLICY_BINDING),
    //
    // ── Custom resources
    ("apiextensions.k8s.io", "CustomResourceDefinition", &custom::CRD),
    //
];
/// A kind's columns; None keeps the Details summary.
pub fn for_kind(group: &str, kind: &str) -> Option<&'static Kind> {
    let group = if group == "v1" { "" } else { group };
    REGISTRY
        .iter()
        .find(|(g, k, _)| *g == group && *k == kind)
        .map(|(_, _, spec)| *spec)
}
/// The API group an object names in its `apiVersion` ("" for the core group).
pub(crate) fn group_of(object: &Value) -> &str {
    object["apiVersion"]
        .as_str()
        .and_then(|v| v.split_once('/'))
        .map_or("", |(group, _)| group)
}
/// A row's cells (texts and tones) for its type's columns, one per column;
/// empty for a kind without a spec.
pub(crate) fn row_cells(group: &str, kind: &str, object: &Value) -> Vec<Cell> {
    let Some(kind) = for_kind(group, kind) else {
        return Vec::new();
    };
    let mut cells = (kind.cells)(object);
    cells.resize(kind.columns.len(), Cell::missing());
    cells
}
/// Whether `key` is a computed sort key (`age`, or a per-kind column that is
/// not a JSON pointer).
pub(crate) fn computed(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('/')
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
/// Whether `key` is a sortable column of this kind (or Age).
/// Kinds whose names are generated and say little (an Event's
/// `pod.18e9b…`): their lists keep Name narrow, so the kind's own columns get
/// the room.
pub fn generated_names(kind: &Kind) -> bool {
    std::ptr::eq(kind, &cluster::EVENT)
}

pub fn sortable(group: &str, kind: &str, key: &str) -> bool {
    key == AGE.key
        || for_kind(group, kind)
            .is_some_and(|k| k.columns.iter().any(|c| c.key == key && c.sortable))
}
/// Whether a sort key is computed in Rust rather than read at a pointer: a
/// [`computed`] key, or a custom kind's printer column key (`custom::is_key`).
pub(crate) fn sorts_computed(key: &str) -> bool {
    computed(key) || custom::is_key(key)
}
/// Whether any registered column with this key aligns at the end.
pub fn end_aligned(key: &str) -> bool {
    key == AGE.key
        || custom::end_aligned(key)
        || REGISTRY
            .iter()
            .flat_map(|(_, _, k)| k.columns)
            .any(|c| c.key == key && c.align == Align::End)
}
/// Unix seconds of `metadata.creationTimestamp`.
pub(crate) fn created(object: &Value) -> Option<i64> {
    let text = object["metadata"]["creationTimestamp"].as_str()?;
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp())
}
/// An object's value for a computed sort key; None sorts last.
pub(crate) fn sort_key(object: &Value, key: &str) -> Option<SortKey> {
    if key == AGE.key {
        // Ascending Age is youngest first.
        return created(object).map(|t| SortKey::Number(-(t as f64)));
    }
    if custom::is_key(key) {
        return custom::sort_key(object, key);
    }
    let kind = for_kind(group_of(object), object["kind"].as_str()?)?;
    let index = kind.columns.iter().position(|c| c.key == key)?;
    (kind.cells)(object).into_iter().nth(index)?.sort
}
/// Orders two computed keys, missing last regardless of direction.
pub(crate) fn compare(
    a: &Option<SortKey>,
    b: &Option<SortKey>,
    descending: bool,
) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (a, b) {
        (Some(a), Some(b)) => {
            let order = a.cmp(b);
            if descending { order.reverse() } else { order }
        }
        (Some(_), None) => Less,
        (None, Some(_)) => Greater,
        (None, None) => Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn registry_keys_are_unique_computed_or_pointers_and_never_reserved() {
        for (_, _, kind) in REGISTRY {
            let mut keys = std::collections::BTreeSet::new();
            for c in kind.columns {
                assert!(keys.insert(c.key), "{} repeats", c.key);
                assert!(computed(c.key) || c.key.starts_with('/'), "{}", c.key);
                assert!(
                    ![
                        "/metadata/name",
                        "/metadata/namespace",
                        "health",
                        "cpu",
                        "memory",
                        "summary",
                        "age",
                        "actions",
                        "scrollbar"
                    ]
                    .contains(&c.key)
                );
                assert!(c.width >= MIN_WIDTH && c.priority >= 1);
            }
        }
    }
    #[test]
    fn age_sorts_youngest_first_and_missing_last_both_ways() {
        let old = json!({"metadata":{"creationTimestamp":"2026-01-01T00:00:00Z"}});
        let young = json!({"metadata":{"creationTimestamp":"2026-11-01T00:00:00+02:00"}});
        let none = json!({"metadata":{}});
        let (o, y, n) = (
            sort_key(&old, "age"),
            sort_key(&young, "age"),
            sort_key(&none, "age"),
        );
        assert_eq!(compare(&y, &o, false), std::cmp::Ordering::Less);
        assert_eq!(compare(&y, &o, true), std::cmp::Ordering::Greater);
        assert_eq!(compare(&n, &o, false), std::cmp::Ordering::Greater);
        assert_eq!(compare(&n, &o, true), std::cmp::Ordering::Greater);
        assert_eq!(created(&old), Some(1_767_225_600));
    }
    #[test]
    fn cells_are_bounded_and_fill_every_column() {
        let long = "a".repeat(1000);
        assert!(Cell::text(&long).text.len() <= MAX_CELL + 3);
        assert_eq!(Cell::text("").text, MISSING);
        assert_eq!(
            Cell::text("x").toned(Some(CellTone::Danger)).tone,
            Some(CellTone::Danger)
        );
        assert_eq!(
            Cell::missing().toned(Some(CellTone::Warning)).tone,
            None,
            "a missing value is never toned"
        );
        let service = json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"s"}});
        assert_eq!(
            row_cells("", "Service", &service).len(),
            networking::SERVICE.columns.len()
        );
        assert!(row_cells("", "Widget", &service).is_empty());
        assert!(
            row_cells("example.io", "Service", &service).is_empty(),
            "a foreign group never takes a built-in's columns"
        );
        assert!(sortable("", "Service", "ports"));
        assert!(sortable("", "Widget", "age"));
        assert!(!sortable("", "Widget", "ports"));
        assert!(computed("cluster-ip") && !computed("/spec/type") && !computed("Bad"));
    }
}
