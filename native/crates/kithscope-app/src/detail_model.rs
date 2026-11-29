//! Bounded, read-only presentation of API objects, prepared on the service worker.
//! Never pass whole objects, Secret payloads or literal environment values to JS.
use nsh_core::prelude::*;
use serde_json::Value;
mod cron;
mod layout;
mod networking;
// ── Workloads: modules
mod workload_facts;
//
// ── Configuration: modules
mod configuration;
//
// ── Storage: modules
mod storage;
//
// ── Access control: modules
mod access;
//
// ── Cluster: modules
mod admission;
mod cluster;
//
// ── Custom resources: modules
pub(crate) mod custom;
//
pub(crate) use networking::service_endpoints;
pub(crate) mod schema;
mod semantics;
mod sources;
mod tables;
pub(crate) mod workloads;

pub(crate) const MAX_FIELDS: usize = 192;
/// Workload environment, its own section so a page can show values in one step.
pub(crate) const ENVIRONMENT: &str = "Environment";
/// What a literal environment value reads as until the page shows values.
pub(crate) const HIDDEN_VALUE: &str = "Hidden";
/// Field tones for a literal value kept in Rust, and for one explicitly shown.
pub const PROTECTED: &str = "protected";
pub const REVEALED: &str = "revealed";
const MAX_TEXT: usize = 2048;
const MAX_DEPTH: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct DetailField {
    pub id: u32,
    pub name: String,
    pub value: String,
    pub path: String,
    pub tone: String,
    pub group: Vec<String>,
    /// 1-based index into `DetailModel::links` when the value names another
    /// resource that opens on press (`openLink`); 0 when it does not.
    pub link: u32,
}
/// A resource a field names, opened by name on the inspected resource's
/// connection (and UID-checked when the UID is known).
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct DetailLink {
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
    /// Why the last open failed (not found, replaced, denied).
    pub error: String,
}
/// Links one projection may carry.
pub(crate) const MAX_LINKS: usize = 64;
/// Field tone for a selector or label set: one `key=value` per line, drawn as chips.
pub(crate) const LABELS: &str = "labels";
/// Field tone for a UID-checked controller chain: one link per
/// `DetailModel::owners` entry, nearest first.
pub(crate) const CHAIN: &str = "chain";
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct DetailSection {
    pub title: String,
    pub note: String,
    pub advanced: bool,
    pub fields: Vec<DetailField>,
    pub columns: Vec<String>,
    pub rows: Vec<DetailRow>,
    pub hierarchy: bool,
    /// Usage with its history: the inspector draws it natively.
    pub history: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct DetailRow {
    pub cells: Vec<DetailField>,
}
impl DetailSection {
    pub fn cell_count(&self) -> usize {
        self.fields.len() + self.rows.iter().map(|r| r.cells.len()).sum::<usize>()
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct DetailModel {
    pub sections: Vec<DetailSection>,
    pub status: String,
    pub tone: String,
    pub limited: bool,
    /// The ports this resource can forward: a Service's ports, or the TCP
    /// ports its Pods (or Pod template) declare.
    pub ports: Vec<PortView>,
    /// A Node's allocatable CPU (millicores) and memory (bytes), which its
    /// live usage is shown against.
    pub allocatable_cpu_milli: Option<u64>,
    pub allocatable_memory_bytes: Option<u64>,
    /// Resources the fields name (`DetailField::link`).
    pub links: Vec<DetailLink>,
    /// The controller chain a `CHAIN` field draws, nearest owner first, as
    /// 1-based indexes into `links`.
    pub owners: Vec<u32>,
}
impl DetailModel {
    /// The 1-based link to a named resource, reusing an equal one; 0 once
    /// `MAX_LINKS` are held or the name is empty.
    pub(crate) fn link(
        &mut self,
        api_version: &str,
        kind: &str,
        namespace: Option<&str>,
        name: &str,
        uid: Option<&str>,
    ) -> u32 {
        if name.is_empty() || name.len() > 253 {
            return 0;
        }
        let link = DetailLink {
            api_version: api_version.into(),
            kind: kind.into(),
            namespace: namespace.unwrap_or_default().into(),
            name: name.into(),
            uid: uid.unwrap_or_default().into(),
            error: String::new(),
        };
        if let Some(i) = self.links.iter().position(|l| *l == link) {
            return i as u32 + 1;
        }
        if self.links.len() >= MAX_LINKS {
            self.limited = true;
            return 0;
        }
        self.links.push(link);
        self.links.len() as u32
    }
}
/// One forwardable port.
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct PortView {
    pub name: String,
    pub port: u32,
    pub protocol: String,
}
/// The ports a resource declares, bounded: a Service's `spec.ports`, a Pod's
/// containers' ports, or a workload's Pod template containers' ports.
pub fn forward_ports(object: &Value) -> Vec<PortView> {
    let port = |name: &Value, number: &Value, protocol: &Value| {
        Some(PortView {
            name: name.as_str().unwrap_or_default().chars().take(64).collect(),
            port: u32::try_from(number.as_u64()?)
                .ok()
                .filter(|p| (1..=65535).contains(p))?,
            protocol: protocol.as_str().unwrap_or("TCP").chars().take(8).collect(),
        })
    };
    let kind = object["kind"].as_str().unwrap_or_default();
    if kind == "Service" {
        return object["spec"]["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(|p| port(&p["name"], &p["port"], &p["protocol"]))
            .collect();
    }
    let spec = if kind == "Pod" {
        &object["spec"]
    } else {
        &object["spec"]["template"]["spec"]
    };
    spec["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .take(16)
        .flat_map(|c| c["ports"].as_array().into_iter().flatten())
        .take(32)
        .filter_map(|p| port(&p["name"], &p["containerPort"], &p["protocol"]))
        .collect()
}
/// Literal environment values, keyed by field id, held on the Rust side. They
/// enter a published model only through `reveal` after an explicit request.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProtectedValues(Vec<(u32, String)>);
impl std::fmt::Debug for ProtectedValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProtectedValues({} hidden)", self.0.len())
    }
}
impl ProtectedValues {
    /// Shows each protected field's value in `model`, marking it revealed.
    pub fn reveal(&self, model: &mut DetailModel) {
        for field in model.sections.iter_mut().flat_map(|s| s.fields.iter_mut()) {
            if field.tone == PROTECTED
                && let Some((_, value)) = self.0.iter().find(|(id, _)| *id == field.id)
            {
                field.value = value.clone();
                field.tone = REVEALED.into();
            }
        }
    }
}
/// A ConfigMap's or Secret's key names and sizes (never values), from the
/// page's payload-free inventory.
pub fn inventory(model: &mut DetailModel, keys: &[kithscope_kube::dynamic::DataKey]) {
    configuration::data_keys(model, keys);
}
/// A list cell's tone as a field tone: "warning", "danger" or none, so a
/// detail table cell reads like the list cell for the same value.
pub(crate) fn cell_tone(tone: Option<kithscope_kube::columns::CellTone>) -> &'static str {
    match tone {
        Some(kithscope_kube::columns::CellTone::Warning) => "warning",
        Some(kithscope_kube::columns::CellTone::Danger) => "danger",
        None => "",
    }
}
pub(crate) fn text(s: &str) -> String {
    if s.len() <= MAX_TEXT {
        return s.into();
    }
    let mut end = MAX_TEXT - 3;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}
fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "Not set".into(),
        Value::String(s) => {
            if s.is_empty() {
                "Empty".into()
            } else {
                text(s)
            }
        }
        Value::Bool(b) => if *b { "Yes" } else { "No" }.into(),
        _ => text(&v.to_string()),
    }
}
fn label(s: &str) -> String {
    let known = match s {
        "resourceVersion" => "Resource version",
        "apiVersion" => "API version",
        "uid" => "UID",
        "clusterIP" => "Cluster IP",
        "clusterIPs" => "Cluster IPs",
        "podIP" => "Pod IP",
        "hostIP" => "Host IP",
        "qosClass" => "QoS class",
        "nodeID" => "Node ID",
        "automountServiceAccountToken" => "Automount token",
        "maxUnavailable" => "Maximum unavailable",
        "minAvailable" => "Minimum available",
        "disruptionsAllowed" => "Allowed disruptions",
        "unhealthyPodEvictionPolicy" => "Unhealthy Pod eviction policy",
        "creationTimestamp" => "Created",
        "lastTransitionTime" => "Last transition",
        "lastSuccessfulTime" => "Last success",
        "lastScheduleTime" => "Last scheduled",
        "minReadySeconds" => "Minimum ready",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let mut out = String::new();
    let chars: Vec<_> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase()
            && i > 0
            && (chars[i - 1].is_lowercase()
                || chars.get(i + 1).is_some_and(|next| next.is_lowercase()))
        {
            out.push(' ');
        }
        if i == 0 {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
    }
    text(&out)
}
struct Builder {
    model: DetailModel,
    remaining: usize,
    covered: std::collections::BTreeSet<String>,
    protected: Vec<(u32, String)>,
}
impl Builder {
    fn section(
        &mut self,
        title: &str,
        note: &str,
        advanced: bool,
        entries: &[(&str, &str)],
        object: &Value,
    ) {
        let mut section = DetailSection {
            title: title.into(),
            note: note.into(),
            advanced,
            fields: vec![],
            ..Default::default()
        };
        for (name, path) in entries {
            if let Some(value) = object.pointer(path) {
                self.walk(&mut section.fields, name, path, value, 0);
            } else if !advanced
                && !matches!(
                    *name,
                    "External IPs"
                        | "External name"
                        | "Load balancer"
                        | "Default backend"
                        | "Data source"
                        | "Data source reference"
                        | "Conversion strategy"
                        | "Conversion webhook Service"
                        | "Conversion webhook URL"
                        | "Aggregation"
                        | "Note"
                        | "Related object"
                        | "Series"
                        | "Event time"
                        | "Reporting controller"
                        | "Reporting instance"
                        | "Deletion requested"
                        | "Maximum unavailable"
                        | "Minimum available"
                )
            {
                self.push(&mut section.fields, name, path, "Not reported".into(), "");
            }
        }
        if !section.fields.is_empty() {
            if let Some(previous) = self
                .model
                .sections
                .last_mut()
                .filter(|s| s.title == section.title && s.advanced == section.advanced)
            {
                previous.fields.extend(section.fields);
                previous.note = section.note;
            } else {
                self.model.sections.push(section);
            }
        }
    }
    fn push(
        &mut self,
        fields: &mut Vec<DetailField>,
        name: &str,
        path: &str,
        value: String,
        tone: &str,
    ) {
        if self.covered.contains(path) {
            return;
        }
        if self.remaining == 0 || fields.len() >= 64 {
            self.model.limited = true;
            return;
        }
        self.remaining -= 1;
        self.covered.insert(path.to_string());
        fields.push(DetailField {
            id: (MAX_FIELDS - self.remaining) as u32,
            name: text(name),
            path: text(path),
            value,
            tone: tone.into(),
            group: vec![],
            link: 0,
        });
    }
    fn walk(
        &mut self,
        fields: &mut Vec<DetailField>,
        name: &str,
        path: &str,
        value: &Value,
        depth: usize,
    ) {
        if self.covered.contains(path) {
            return;
        }
        if self.remaining == 0 || fields.len() >= 64 {
            self.model.limited = true;
            return;
        }
        if path.ends_with("/openAPIV3Schema") {
            self.push(
                fields,
                name,
                path,
                "Inspect version schema in YAML".into(),
                "",
            );
            return;
        }
        if depth > MAX_DEPTH {
            self.model.limited = true;
            return;
        }
        // A protected document may be explicitly revealed elsewhere. Its Overview
        // remains safe, including last-applied annotations and literal env values.
        // Durations read with their unit beside the number: "30s", not a label
        // that says "seconds" over a bare "30".
        if path.ends_with("Seconds")
            && let Some(seconds) = value.as_u64()
        {
            self.push(fields, name, path, format!("{seconds}s"), "");
            return;
        }
        // Commands and arguments stay in Rust like literal environment values: the
        // Overview shows Hidden until Show values reveals them for this selection.
        if path.ends_with("/command") || path.ends_with("/args") {
            let literal = match value {
                Value::Array(items) => items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map_or_else(|| item.to_string(), str::to_string)
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
                other => scalar(other),
            };
            self.push(fields, name, path, HIDDEN_VALUE.into(), PROTECTED);
            let shown = text(path);
            if let Some(field) = fields.last().filter(|f| f.path == shown) {
                self.protected.push((field.id, text(&literal)));
            }
            return;
        }
        if (path.contains("/annotations/") && !path.ends_with("is-default-class"))
            || ((path.contains("/env/") || path.contains("/httpHeaders/"))
                && path.ends_with("/value"))
        {
            self.push(fields, name, path, "Hidden · see YAML".into(), "");
            return;
        }
        match value {
            Value::Object(map) if !map.is_empty() => {
                for (key, child) in map {
                    let segment = key.replace('~', "~0").replace('/', "~1");
                    self.walk(
                        fields,
                        &format!("{name} · {}", label(key)),
                        &format!("{path}/{segment}"),
                        child,
                        depth + 1,
                    );
                    if self.remaining == 0 {
                        self.model.limited = true;
                        break;
                    }
                }
            }
            Value::Array(array) if !array.is_empty() => {
                for (i, child) in array.iter().enumerate() {
                    let identity = child
                        .get("name")
                        .and_then(Value::as_str)
                        .map(text)
                        .unwrap_or_else(|| (i + 1).to_string());
                    self.walk(
                        fields,
                        &format!("{name} · {identity}"),
                        &format!("{path}/{i}"),
                        child,
                        depth + 1,
                    );
                    if self.remaining == 0 {
                        self.model.limited = true;
                        break;
                    }
                }
            }
            Value::Object(_) | Value::Array(_) => {
                self.push(fields, name, path, "None specified".into(), "")
            }
            _ => {
                let value = if path.contains("/rules/")
                    && path.contains("/apiGroups/")
                    && value.as_str() == Some("")
                {
                    "Core (v1)".into()
                } else {
                    scalar(value)
                };
                self.push(fields, name, path, value, "");
            }
        }
    }
}

/// Each kind leads with operational facts. Full spec/status remain inspectable,
/// with explicit bounds and exact API paths, rather than seven identity fields.
pub fn project(object: &Value) -> DetailModel {
    project_printer(object, &[], "")
}
pub fn uses_server_printer(resource: &kithscope_kube::dynamic::ResourceType) -> bool {
    !resource.group.is_empty()
        && semantics::builtin_kind(
            &serde_json::json!({"apiVersion":resource.api_version(),"kind":resource.kind}),
            &resource.kind,
        )
        .is_empty()
}
/// The projection plus its literal environment values, which stay in Rust.
pub fn project_protected(object: &Value) -> (DetailModel, ProtectedValues) {
    build(object, &[], "")
}
pub fn project_printer(
    object: &Value,
    printer: &[kithscope_kube::dynamic::PrinterField],
    note: &str,
) -> DetailModel {
    build(object, printer, note).0
}
fn build(
    object: &Value,
    printer: &[kithscope_kube::dynamic::PrinterField],
    note: &str,
) -> (DetailModel, ProtectedValues) {
    let (mut model, protected) = build_sections(object, printer, note);
    sources::link_sources(&mut model, object);
    model.ports = forward_ports(object);
    if object["apiVersion"] == "v1" && object["kind"] == "Node" {
        let quantity = |key: &str| {
            object["status"]["allocatable"][key]
                .as_str()
                .and_then(kithscope_kube::metrics::quantity)
                .filter(|v| v.is_finite() && *v > 0.)
        };
        model.allocatable_cpu_milli = quantity("cpu").map(|v| (v * 1000.).round() as u64);
        model.allocatable_memory_bytes = quantity("memory").map(|v| v.round() as u64);
    }
    (model, protected)
}
fn build_sections(
    object: &Value,
    printer: &[kithscope_kube::dynamic::PrinterField],
    note: &str,
) -> (DetailModel, ProtectedValues) {
    let reported_kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
    let kind = semantics::builtin_kind(object, reported_kind);
    let mut b = Builder {
        model: DetailModel::default(),
        remaining: MAX_FIELDS,
        covered: Default::default(),
        protected: vec![],
    };
    custom::printer(&mut b, printer, note);
    let (title, note, entries): (&str, &str, &[(&str, &str)]) = match kind {
        "Endpoints" => ("Endpoint subsets", "", &[("Subsets", "/subsets")]),
        "CustomResourceDefinition" => (
            "API definition",
            "",
            &[
                ("Group", "/spec/group"),
                ("Names", "/spec/names"),
                ("Scope", "/spec/scope"),
                ("Versions", "/spec/versions"),
                ("Conversion strategy", "/spec/conversion/strategy"),
                (
                    "Conversion webhook Service",
                    "/spec/conversion/webhook/clientConfig/service",
                ),
                (
                    "Conversion webhook URL",
                    "/spec/conversion/webhook/clientConfig/url",
                ),
            ],
        ),
        _ => (
            "Reported status",
            "",
            &[
                ("Phase", "/status/phase"),
                ("Observed generation", "/status/observedGeneration"),
            ],
        ),
    };
    if let Some(phase) = object.pointer("/status/phase").and_then(Value::as_str) {
        b.model.status = text(phase);
        b.model.tone = match phase {
            "Running" | "Active" | "Bound" | "Succeeded" => "success",
            "Pending" | "Terminating" => "warning",
            "Failed" | "Lost" => "danger",
            _ => "muted",
        }
        .into();
        if !matches!(
            kind,
            "Pod" | "Namespace" | "PersistentVolume" | "PersistentVolumeClaim"
        ) {
            b.model.tone = "muted".into();
        }
    }
    if matches!(
        kind,
        "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet"
    ) {
        use kithscope_kube::operations::{RolloutState, rollout_status};
        let rollout = rollout_status(object);
        let (status, tone) = match rollout.state {
            RolloutState::Complete => ("Available", "success"),
            RolloutState::Progressing => ("Progressing", "warning"),
            RolloutState::Failed => ("Failed", "danger"),
            RolloutState::Paused => ("Paused", "muted"),
            RolloutState::Unknown => ("", "muted"),
        };
        b.model.status = status.into();
        b.model.tone = tone.into();
    }
    // Audited kinds lay out their own facts and tables.
    let entries: &[(&str, &str)] = if laid_out(kind) { &[] } else { entries };
    let entries: Vec<_> = entries
        .iter()
        .copied()
        .filter(|(_, path)| !tables::handles(kind, path))
        .filter(|(_, path)| !kind.is_empty() || object.pointer(path).is_some_and(|v| !v.is_null()))
        .collect();
    networking::add(&mut b, object, kind);
    // ── Workloads
    workload_facts::add(&mut b, object, kind);
    //
    // ── Configuration
    configuration::add(&mut b, object, kind);
    //
    // ── Storage
    storage::add(&mut b, object, kind);
    //
    // ── Access control
    access::add(&mut b, object, kind);
    //
    // ── Cluster
    cluster::add(&mut b, object, kind);
    admission::add(&mut b, object, kind);
    //
    // ── Custom resources
    custom::add(&mut b, object, kind);
    //
    b.section(title, note, false, &entries, object);
    // Conditions are deliberately not flattened into an undifferentiated True/False list.
    if let Some(conditions) = object
        .pointer("/status/conditions")
        .and_then(Value::as_array)
    {
        let mut section = DetailSection {
            title: "Conditions".into(),
            ..Default::default()
        };
        for (i, c) in conditions.iter().take(32).enumerate() {
            let name = c
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("Unnamed condition");
            let status = c
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("Not reported");
            let tone = match kithscope_core::condition::attention(name, status) {
                kithscope_core::condition::ConditionAttention::Failure => "danger",
                kithscope_core::condition::ConditionAttention::Warning => "warning",
                _ => "muted",
            };
            if tone == "danger" && b.model.tone != "danger" {
                b.model.status = "Needs attention".into();
                b.model.tone = "danger".into();
            }
            let description = [
                Some(status),
                c.get("reason").and_then(Value::as_str),
                c.get("message").and_then(Value::as_str),
                c.get("lastTransitionTime").and_then(Value::as_str),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            b.push(
                &mut section.fields,
                name,
                &format!("/status/conditions/{i}"),
                text(&description),
                tone,
            );
        }
        b.model.limited |= conditions.len() > 32;
        if !section.fields.is_empty() {
            b.model.sections.push(section);
        }
    }
    b.section(
        "Metadata",
        "",
        true,
        &[
            ("Created", "/metadata/creationTimestamp"),
            ("UID", "/metadata/uid"),
            ("Resource version", "/metadata/resourceVersion"),
            ("API version", "/apiVersion"),
            ("Generation", "/metadata/generation"),
            ("Owners", "/metadata/ownerReferences"),
            ("Labels", "/metadata/labels"),
            ("Annotations", "/metadata/annotations"),
            ("Finalizers", "/metadata/finalizers"),
            ("Deletion requested", "/metadata/deletionTimestamp"),
        ],
        object,
    );
    workloads::add(&mut b, object, kind);
    tables::add(&mut b, object, kind);
    let pod_spec = match kind {
        "Pod" => Some("/spec"),
        "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job" => {
            Some("/spec/template/spec")
        }
        "CronJob" => Some("/spec/jobTemplate/spec/template/spec"),
        _ => None,
    };
    if let Some(root) = pod_spec {
        for (title, keys) in [
            (
                "Container details",
                &["containers", "initContainers", "ephemeralContainers"][..],
            ),
            ("Storage and mounts", &[][..]),
            (
                "Scheduling and security",
                &[
                    "nodeSelector",
                    "affinity",
                    "tolerations",
                    "topologySpreadConstraints",
                    "priorityClassName",
                    "serviceAccountName",
                    "securityContext",
                    "imagePullSecrets",
                ][..],
            ),
        ] {
            let paths: Vec<_> = keys
                .iter()
                .map(|key| (label(key), format!("{root}/{key}")))
                .collect();
            let entries: Vec<_> = paths
                .iter()
                .map(|(name, path)| (name.as_str(), path.as_str()))
                .collect();
            b.section(title, "", true, &entries, object);
        }
    }
    let extras: &[(&str, &str)] = match kind {
        "Pod" => &[
            ("Restart policy", "/spec/restartPolicy"),
            ("DNS policy", "/spec/dnsPolicy"),
            ("DNS configuration", "/spec/dnsConfig"),
            ("Host network", "/spec/hostNetwork"),
            ("Grace period", "/spec/terminationGracePeriodSeconds"),
        ],
        "StatefulSet" => &[
            ("Available", "/status/availableReplicas"),
            ("Collision count", "/status/collisionCount"),
        ],
        "Job" => &[(
            "Uncounted terminated Pods",
            "/status/uncountedTerminatedPods",
        )],
        "PersistentVolumeClaim" => &[("Phase message", "/status/message")],
        "PersistentVolume" => &[
            ("Phase reason", "/status/reason"),
            ("Phase message", "/status/message"),
            ("Last phase transition", "/status/lastPhaseTransitionTime"),
        ],
        "Namespace" => &[(
            "Deletion grace period",
            "/metadata/deletionGracePeriodSeconds",
        )],
        _ => &[],
    };
    b.section("Configuration and observations", "", true, extras, object);
    if kind.is_empty() {
        b.section("Specification", "", true, &[("Spec", "/spec")], object);
        b.section("Status", "", true, &[("Status", "/status")], object);
    }

    if let Some(i) = b.model.sections.iter().position(|s| s.title == "Metadata") {
        let metadata = b.model.sections.remove(i);
        b.model.sections.push(metadata);
    }
    if kind.is_empty() {
        for section in &mut b.model.sections {
            section.hierarchy = matches!(section.title.as_str(), "Specification" | "Status");
        }
    }
    layout::organize(&mut b.model, object, kind);
    layout::prioritize(&mut b.model);
    (b.model, ProtectedValues(b.protected))
}

/// Kinds whose section module lays out its own facts and tables (one line per
/// section keeps parallel additions apart).
#[allow(clippy::let_and_return)]
fn laid_out(kind: &str) -> bool {
    let laid_out = networking::handles(kind);
    // ── Workloads
    let laid_out = laid_out || workload_facts::handles(kind);
    //
    // ── Configuration
    let laid_out = laid_out || configuration::handles(kind);
    //
    // ── Storage
    let laid_out = laid_out || storage::handles(kind);
    //
    // ── Access control
    let laid_out = laid_out || access::handles(kind);
    //
    // ── Cluster
    let laid_out = laid_out || cluster::handles(kind) || admission::handles(kind);
    //
    // ── Custom resources
    let laid_out = laid_out || custom::handles(kind);
    //
    laid_out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fields(m: &DetailModel) -> impl Iterator<Item = &DetailField> {
        m.sections
            .iter()
            .flat_map(|s| s.fields.iter().chain(s.rows.iter().flat_map(|r| &r.cells)))
    }
    #[test]
    fn server_printer_values_keep_false_zero_missing_and_wide_columns() {
        use kithscope_kube::dynamic::PrinterField;
        let columns = vec![
            PrinterField {
                name: "Enabled".into(),
                value: json!(false),
                value_type: "boolean".into(),
                description: "Configured enablement".into(),
                priority: 0,
            },
            PrinterField {
                name: "Count".into(),
                value: json!(0),
                value_type: "integer".into(),
                description: String::new(),
                priority: 0,
            },
            PrinterField {
                name: "Observed".into(),
                value: Value::Null,
                value_type: "string".into(),
                description: String::new(),
                priority: 1,
            },
        ];
        let model = project_printer(
            &json!({"apiVersion":"sample.io/v1","kind":"Widget"}),
            &columns,
            "",
        );
        let printer = model
            .sections
            .iter()
            .find(|s| s.title == custom::SUMMARY)
            .unwrap();
        assert_eq!(printer.fields[0].value, "No");
        assert_eq!(printer.fields[1].value, "0");
        assert!(printer.fields[0].path.contains("server column"));
        assert_eq!(printer.fields[2].value, kithscope_kube::columns::MISSING);
        let secret = kithscope_kube::dynamic::ResourceType {
            kind: "Secret".into(),
            version: "v1".into(),
            ..Default::default()
        };
        assert!(!uses_server_printer(&secret));
        let custom = project(
            &json!({"apiVersion":"sample.io/v1","kind":"Widget","spec":{"containers":[{"env":[{"name":"TOKEN","value":"PRIVATE_CUSTOM_ENV"}]}]},"status":{"ready":false}}),
        );
        assert!(
            custom
                .sections
                .iter()
                .filter(|s| matches!(s.title.as_str(), "Specification" | "Status"))
                .all(|s| s.hierarchy)
        );
        assert!(!format!("{custom:?}").contains("PRIVATE_CUSTOM_ENV"));
    }
    #[test]
    fn zero_unset_scope_and_conditions_remain_factual() {
        let m = project(
            &json!({"kind":"PodDisruptionBudget", "status":{"disruptionsAllowed":0,"conditions":[{"type":"DisruptionAllowed","status":"False"}]}}),
        );
        assert!(fields(&m).any(|f| f.name == "Allowed disruptions" && f.value == "0"));
        assert!(fields(&m).any(|f| f.name == "Healthy" && f.value == "—"));
        assert!(fields(&m).any(|f| f.name == "DisruptionAllowed" && f.tone == "warning"));
        assert!(!fields(&m).any(|f| f.name == "Namespace"));
    }
    #[test]
    fn routing_capacity_permissions_and_events_answer_operational_questions() {
        let service = project(
            &json!({"kind":"Service","spec":{"type":"ClusterIP","clusterIP":"10.0.0.8","selector":{"app":"web"},"ports":[{"port":80,"targetPort":"http","protocol":"TCP"}]}}),
        );
        assert!(
            fields(&service).any(|f| f.path == "/spec/ports/0/targetPort" && f.value == "http")
        );
        assert!(fields(&service).any(|f| f.path == "/spec/selector" && f.value == "app=web"));
        assert_eq!(
            fields(&service)
                .filter(|f| f.path == "/spec/ports/0/targetPort")
                .count(),
            1,
            "Advanced fallback must not duplicate an operational field"
        );
        let claim = project(
            &json!({"kind":"PersistentVolumeClaim","spec":{"resources":{"requests":{"storage":"20Gi"}},"storageClassName":"fast","volumeName":"pv-one"},"status":{"phase":"Bound","capacity":{"storage":"10Gi"}}}),
        );
        assert!(fields(&claim).any(|f| f.name == "Requested" && f.value == "20Gi"));
        assert!(fields(&claim).any(|f| f.name == "Capacity" && f.value == "10Gi"));
        let role = project(
            &json!({"kind":"Role","rules":[{"apiGroups":[""],"resources":["pods/log"],"verbs":["get"]}]}),
        );
        assert!(fields(&role).any(|f| f.value == "core"));
        assert!(fields(&role).any(|f| f.value == "pods/log"));
        let event = project(
            &json!({"kind":"Event","type":"Warning","reason":"FailedMount","message":"Volume is unavailable","count":12}),
        );
        assert!(fields(&event).any(|f| f.name == "Message" && f.value == "Volume is unavailable"));
        assert!(fields(&event).any(|f| f.name == "Count" && f.value == "12"));
    }
    #[test]
    fn protected_content_never_enters_overview_even_after_reveal() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"Secret","data":{"password":"TOP_SECRET","certificate":"ALSO_PRIVATE"},"metadata":{"annotations":{"kubectl.kubernetes.io/last-applied-configuration":"TOP_SECRET"}}}),
        );
        assert!(fields(&m).any(|f| f.name == "Key" && f.value == "password"));
        assert!(!format!("{m:?}").contains("TOP_SECRET"));
        assert!(!format!("{m:?}").contains("ALSO_PRIVATE"));
        assert!(fields(&m).any(|f| f.name == "Key" && f.value == "certificate"));
        let pod = project(
            &json!({"kind":"Pod","spec":{"containers":[{"name":"web","env":[{"name":"TOKEN","value":"TOP_SECRET"}],"readinessProbe":{"httpGet":{"path":"/ready","port":8080,"httpHeaders":[{"name":"Authorization","value":"TOP_SECRET"}]}},"command":["TOP_SECRET"]}]}}),
        );
        assert!(!format!("{pod:?}").contains("TOP_SECRET"));
    }
    #[test]
    fn projection_is_bounded_and_keeps_utf8() {
        let data: serde_json::Map<String, Value> = (0..1000)
            .map(|i| (format!("field{i}"), Value::String("界".repeat(4000))))
            .collect();
        let m = project(&json!({"kind":"Example","spec":data}));
        assert!(m.limited);
        assert!(fields(&m).count() <= MAX_FIELDS);
        let ids: std::collections::BTreeSet<_> = fields(&m).map(|f| f.id).collect();
        assert_eq!(ids.len(), fields(&m).count());
        assert!(fields(&m).all(|f| f.value.len() <= MAX_TEXT));
    }
}
