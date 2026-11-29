//! Nodes, Namespaces, Events, PriorityClasses, RuntimeClasses, APIServices and
//! CertificateSigningRequests: summary facts, then their tables. Names of other
//! resources open them (`DetailField::link`). The list columns share their
//! readings (`kithscope_kube::columns::cluster`).
use super::networking::{Cell, table};
use super::*;
use kithscope_kube::columns::{MISSING, cluster as list};

/// The kinds this module owns; their generic fact list is skipped.
pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "Node"
            | "Namespace"
            | "Event"
            | "PriorityClass"
            | "RuntimeClass"
            | "APIService"
            | "CertificateSigningRequest"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    match kind {
        "Node" => node(b, o),
        "Namespace" => namespace(b, o),
        "Event" => event(b, o),
        "PriorityClass" => priority_class(b, o),
        "RuntimeClass" => runtime_class(b, o),
        "APIService" => api_service(b, o),
        "CertificateSigningRequest" => certificate_signing_request(b, o),
        _ => {}
    }
}

fn cell(value: impl AsRef<str>, path: impl AsRef<str>) -> Cell {
    Cell(text(value.as_ref()), text(path.as_ref()), 0)
}
fn string<'a>(o: &'a Value, path: &str) -> Option<&'a str> {
    o.pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn owned(o: &Value, path: &str) -> Option<String> {
    string(o, path).map(str::to_owned)
}
fn array<'a>(o: &'a Value, path: &str) -> &'a [Value] {
    o.pointer(path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn strings(o: &Value, path: &str) -> Option<String> {
    let items: Vec<&str> = array(o, path).iter().filter_map(Value::as_str).collect();
    (!items.is_empty()).then(|| items.join(", "))
}
fn section(title: &str) -> DetailSection {
    DetailSection {
        title: title.into(),
        ..Default::default()
    }
}
/// One summary fact; skipped when `value` is None.
fn fact(
    b: &mut Builder,
    s: &mut DetailSection,
    name: &str,
    path: &str,
    value: Option<String>,
    tone: &str,
    link: u32,
) {
    let Some(value) = value else {
        return;
    };
    b.push(&mut s.fields, name, path, text(&value), tone);
    if let Some(field) = s.fields.last_mut().filter(|f| f.path == text(path)) {
        field.link = link;
    }
}
fn finish(b: &mut Builder, section: DetailSection) {
    if !section.fields.is_empty() || !section.rows.is_empty() {
        b.model.sections.push(section);
    }
}
/// A label map as chips: one `key=value` per line.
fn chips(map: &Value) -> Option<String> {
    let map = map.as_object().filter(|m| !m.is_empty())?;
    Some(
        map.iter()
            .take(64)
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
fn yes_no(yes: bool) -> String {
    if yes { "Yes" } else { "No" }.into()
}
/// A whole number of seconds in its largest exact unit: `24h`, `90m`, `45s`.
fn duration(seconds: u64) -> String {
    match seconds {
        0 => "0s".into(),
        s if s.is_multiple_of(86400) => format!("{}d", s / 86400),
        s if s.is_multiple_of(3600) => format!("{}h", s / 3600),
        s if s.is_multiple_of(60) => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

fn node(b: &mut Builder, o: &Value) {
    let ready = list::condition(o, "Ready").and_then(|c| c["status"].as_str());
    let (status, tone) = match ready {
        Some("True") => ("Ready", "success"),
        Some("False") => ("Not ready", "danger"),
        Some("Unknown") => ("Readiness unknown", "muted"),
        _ => ("Readiness not reported", "muted"),
    };
    b.model.status = status.into();
    b.model.tone = tone.into();
    let cordoned = o.pointer("/spec/unschedulable") == Some(&Value::Bool(true));
    if cordoned {
        b.model.status.push_str(" · Cordoned");
        if tone == "success" {
            b.model.tone = "warning".into();
        }
    }

    let mut s = section("Node");
    let roles = list::node_roles(o);
    fact(
        b,
        &mut s,
        "Roles",
        "/metadata/labels (node roles)",
        Some(if roles.is_empty() {
            MISSING.into()
        } else {
            roles.join(", ")
        }),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Scheduling",
        "/spec/unschedulable",
        Some(if cordoned { "Cordoned" } else { "Schedulable" }.into()),
        if cordoned { "warning" } else { "" },
        0,
    );
    fact(
        b,
        &mut s,
        "Version",
        "/status/nodeInfo/kubeletVersion",
        Some(
            string(o, "/status/nodeInfo/kubeletVersion")
                .unwrap_or(MISSING)
                .into(),
        ),
        "",
        0,
    );
    for (i, address) in array(o, "/status/addresses").iter().enumerate().take(16) {
        let name = match address["type"].as_str().unwrap_or_default() {
            "InternalIP" => "Internal IP",
            "ExternalIP" => "External IP",
            "Hostname" => "Hostname",
            "InternalDNS" => "Internal DNS",
            "ExternalDNS" => "External DNS",
            other if !other.is_empty() => other,
            _ => "Address",
        };
        fact(
            b,
            &mut s,
            name,
            &format!("/status/addresses/{i}/address"),
            owned(address, "/address"),
            "",
            0,
        );
    }
    fact(
        b,
        &mut s,
        "Pod CIDR",
        "/spec/podCIDRs",
        strings(o, "/spec/podCIDRs").or_else(|| owned(o, "/spec/podCIDR")),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Provider ID",
        "/spec/providerID",
        owned(o, "/spec/providerID"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Labels",
        "/metadata/labels",
        chips(&o["metadata"]["labels"]),
        LABELS,
        0,
    );
    finish(b, s);

    let info = &o["status"]["nodeInfo"];
    if info.is_object() {
        let mut s = section("System");
        for (name, key) in [
            ("OS image", "osImage"),
            ("Kernel", "kernelVersion"),
            ("Container runtime", "containerRuntimeVersion"),
        ] {
            fact(
                b,
                &mut s,
                name,
                &format!("/status/nodeInfo/{key}"),
                Some(string(info, &format!("/{key}")).unwrap_or(MISSING).into()),
                "",
                0,
            );
        }
        let platform = match (
            string(info, "/operatingSystem"),
            string(info, "/architecture"),
        ) {
            (Some(os), Some(arch)) => format!("{os}/{arch}"),
            (os, arch) => os.or(arch).unwrap_or(MISSING).into(),
        };
        fact(
            b,
            &mut s,
            "OS/arch",
            "/status/nodeInfo/architecture",
            Some(platform),
            "",
            0,
        );
        finish(b, s);
    }

    // Capacity against what Pods can be given, the well-known resources first.
    let capacity = o["status"]["capacity"].as_object();
    let allocatable = o["status"]["allocatable"].as_object();
    let mut names: Vec<&String> = capacity
        .into_iter()
        .chain(allocatable)
        .flat_map(|m| m.keys())
        .collect();
    let rank = |name: &str| {
        ["cpu", "memory", "pods", "ephemeral-storage"]
            .iter()
            .position(|n| *n == name)
            .unwrap_or(4)
    };
    names.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    names.dedup();
    let rows: Vec<Vec<Cell>> = names
        .into_iter()
        .take(33)
        .map(|name| {
            let key = name.replace('~', "~0").replace('/', "~1");
            let amount = |map: &str| {
                let path = format!("/status/{map}/{key}");
                cell(
                    o.pointer(&path).and_then(Value::as_str).map_or_else(
                        || MISSING.into(),
                        |raw| crate::workspace::quantity_text(name, raw),
                    ),
                    path,
                )
            };
            vec![
                cell(name, format!("/status/capacity/{key} (resource)")),
                amount("capacity"),
                amount("allocatable"),
            ]
        })
        .collect();
    table(
        b,
        "Capacity",
        &["Resource", "Capacity", "Allocatable"],
        rows,
    );
    let taints: Vec<Vec<Cell>> = array(o, "/spec/taints")
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, t)| {
            let at = |key: &str| format!("/spec/taints/{i}/{key}");
            vec![
                cell(string(t, "/key").unwrap_or(MISSING), at("key")),
                cell(string(t, "/value").unwrap_or(MISSING), at("value")),
                cell(string(t, "/effect").unwrap_or(MISSING), at("effect")),
            ]
        })
        .collect();
    table(b, "Taints", &["Key", "Value", "Effect"], taints);
}

fn namespace(b: &mut Builder, o: &Value) {
    let mut s = section("Namespace");
    fact(
        b,
        &mut s,
        "Labels",
        "/metadata/labels",
        chips(&o["metadata"]["labels"]),
        LABELS,
        0,
    );
    fact(
        b,
        &mut s,
        "Finalizers",
        "/spec/finalizers",
        strings(o, "/spec/finalizers"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Deletion requested",
        "/metadata/deletionTimestamp",
        owned(o, "/metadata/deletionTimestamp"),
        "warning",
        0,
    );
    finish(b, s);
}

/// A link to the object a reference names (`kind`, `name`, `namespace`,
/// `uid`, `apiVersion`), with its "Kind/name" text.
fn reference(b: &mut Builder, r: &Value) -> Option<(String, u32)> {
    let name = string(r, "/name")?;
    let kind = string(r, "/kind");
    let shown = kind.map_or_else(|| name.to_owned(), |k| format!("{k}/{name}"));
    let link = match (kind, string(r, "/apiVersion")) {
        (Some(kind), Some(api_version)) => b.model.link(
            api_version,
            kind,
            string(r, "/namespace"),
            name,
            string(r, "/uid"),
        ),
        _ => 0,
    };
    Some((shown, link))
}
fn event(b: &mut Builder, o: &Value) {
    let kind = string(o, "/type").unwrap_or_default();
    b.model.status = text(kind);
    b.model.tone = if kind == "Warning" {
        "warning"
    } else {
        "muted"
    }
    .into();
    let mut s = section("Event");
    fact(
        b,
        &mut s,
        "Reason",
        "/reason",
        Some(string(o, "/reason").unwrap_or(MISSING).into()),
        "",
        0,
    );
    let about = if o.get("regarding").is_some_and(Value::is_object) {
        "/regarding"
    } else {
        "/involvedObject"
    };
    let (object, link) = reference(b, list::event_object(o)).unzip();
    fact(
        b,
        &mut s,
        "Object",
        about,
        Some(object.unwrap_or_else(|| MISSING.into())),
        "",
        link.unwrap_or(0),
    );
    fact(
        b,
        &mut s,
        "Field",
        &format!("{about}/fieldPath"),
        owned(list::event_object(o), "/fieldPath"),
        "",
        0,
    );
    let message = if string(o, "/note").is_some() {
        "/note"
    } else {
        "/message"
    };
    fact(
        b,
        &mut s,
        "Message",
        message,
        Some(list::event_message(o).unwrap_or(MISSING).into()),
        "",
        0,
    );
    let count = ["/series/count", "/count", "/deprecatedCount"]
        .into_iter()
        .find(|p| o.pointer(p).and_then(Value::as_u64).is_some())
        .unwrap_or("/count");
    fact(
        b,
        &mut s,
        "Count",
        count,
        Some(list::event_count(o).map_or_else(|| MISSING.into(), |n| n.to_string())),
        "",
        0,
    );
    let first = ["/firstTimestamp", "/deprecatedFirstTimestamp", "/eventTime"]
        .into_iter()
        .find(|p| string(o, p).is_some());
    fact(
        b,
        &mut s,
        "First seen",
        first.unwrap_or("/firstTimestamp"),
        Some(first.and_then(|p| string(o, p)).unwrap_or(MISSING).into()),
        "",
        0,
    );
    let last = [
        "/series/lastObservedTime",
        "/lastTimestamp",
        "/deprecatedLastTimestamp",
        "/eventTime",
    ]
    .into_iter()
    .find(|p| string(o, p).is_some());
    fact(
        b,
        &mut s,
        "Last seen",
        last.unwrap_or("/lastTimestamp"),
        Some(last.and_then(|p| string(o, p)).unwrap_or(MISSING).into()),
        "",
        0,
    );
    let controller = [
        "/reportingController",
        "/reportingComponent",
        "/source/component",
        "/deprecatedSource/component",
    ]
    .into_iter()
    .find_map(|p| string(o, p));
    let instance = [
        "/reportingInstance",
        "/source/host",
        "/deprecatedSource/host",
    ]
    .into_iter()
    .find_map(|p| string(o, p));
    fact(
        b,
        &mut s,
        "Source",
        "/reportingController",
        match (controller, instance) {
            (Some(c), Some(i)) if c != i => Some(format!("{c} · {i}")),
            (c, i) => c.or(i).map(str::to_owned),
        },
        "",
        0,
    );
    fact(b, &mut s, "Action", "/action", owned(o, "/action"), "", 0);
    if let Some((related, link)) = o
        .get("related")
        .filter(|r| r.is_object())
        .and_then(|r| reference(b, r))
    {
        fact(
            b,
            &mut s,
            "Related object",
            "/related",
            Some(related),
            "",
            link,
        );
    }
    finish(b, s);
}

fn priority_class(b: &mut Builder, o: &Value) {
    let mut s = section("Priority class");
    fact(
        b,
        &mut s,
        "Value",
        "/value",
        Some(
            o["value"]
                .as_i64()
                .map_or_else(|| MISSING.into(), |v| v.to_string()),
        ),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Global default",
        "/globalDefault",
        Some(yes_no(o["globalDefault"] == true)),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Preemption",
        "/preemptionPolicy",
        Some(string(o, "/preemptionPolicy").unwrap_or(MISSING).into()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Description",
        "/description",
        owned(o, "/description"),
        "",
        0,
    );
    finish(b, s);
}

fn runtime_class(b: &mut Builder, o: &Value) {
    let mut s = section("Runtime class");
    fact(
        b,
        &mut s,
        "Handler",
        "/handler",
        Some(string(o, "/handler").unwrap_or(MISSING).into()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Overhead",
        "/overhead/podFixed",
        Some(list::overhead(o).unwrap_or_else(|| MISSING.into())),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Node selector",
        "/scheduling/nodeSelector",
        chips(&o["scheduling"]["nodeSelector"]),
        LABELS,
        0,
    );
    finish(b, s);
    let rows: Vec<Vec<Cell>> = array(o, "/scheduling/tolerations")
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, t)| {
            let at = |key: &str| format!("/scheduling/tolerations/{i}/{key}");
            vec![
                cell(string(t, "/key").unwrap_or("All taints"), at("key")),
                cell(string(t, "/operator").unwrap_or("Equal"), at("operator")),
                cell(string(t, "/value").unwrap_or(MISSING), at("value")),
                cell(string(t, "/effect").unwrap_or("All effects"), at("effect")),
            ]
        })
        .collect();
    table(
        b,
        "Tolerations",
        &["Key", "Operator", "Value", "Effect"],
        rows,
    );
}

fn api_service(b: &mut Builder, o: &Value) {
    if let Some(c) = list::condition(o, "Available") {
        let (status, tone) = match c["status"].as_str() {
            Some("True") => ("Available".to_owned(), "success"),
            Some("False") => (
                string(c, "/reason").map_or_else(
                    || "Unavailable".to_owned(),
                    |r| format!("Unavailable · {r}"),
                ),
                "danger",
            ),
            _ => ("Availability unknown".to_owned(), "muted"),
        };
        b.model.status = text(&status);
        b.model.tone = tone.into();
    }
    let mut s = section("API service");
    fact(
        b,
        &mut s,
        "Group",
        "/spec/group",
        Some(string(o, "/spec/group").unwrap_or("Core").into()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Version",
        "/spec/version",
        Some(string(o, "/spec/version").unwrap_or(MISSING).into()),
        "",
        0,
    );
    let service = &o["spec"]["service"];
    let link = match (string(service, "/namespace"), string(service, "/name")) {
        (Some(ns), Some(name)) => b.model.link("v1", "Service", Some(ns), name, None),
        _ => 0,
    };
    fact(
        b,
        &mut s,
        "Service",
        "/spec/service",
        Some(list::api_service_backend(o)),
        "",
        link,
    );
    for (name, key) in [
        ("Group priority", "groupPriorityMinimum"),
        ("Version priority", "versionPriority"),
    ] {
        fact(
            b,
            &mut s,
            name,
            &format!("/spec/{key}"),
            o["spec"][key].as_i64().map(|n| n.to_string()),
            "",
            0,
        );
    }
    fact(
        b,
        &mut s,
        "TLS verification",
        "/spec/insecureSkipTLSVerify",
        (o["spec"]["insecureSkipTLSVerify"] == true).then(|| "Skipped".into()),
        "warning",
        0,
    );
    finish(b, s);
}

fn certificate_signing_request(b: &mut Builder, o: &Value) {
    let (condition, _) = list::csr_condition(o);
    b.model.tone = if condition.starts_with("Denied") || condition.contains("Failed") {
        "danger"
    } else if condition.starts_with("Pending") || !condition.contains("Issued") {
        "warning"
    } else {
        "success"
    }
    .into();
    b.model.status = condition.replace(", ", " · ");
    let mut s = section("Request");
    for (name, path) in [
        ("Signer", "/spec/signerName"),
        ("Requestor", "/spec/username"),
    ] {
        fact(
            b,
            &mut s,
            name,
            path,
            Some(string(o, path).unwrap_or(MISSING).into()),
            "",
            0,
        );
    }
    fact(
        b,
        &mut s,
        "Groups",
        "/spec/groups",
        strings(o, "/spec/groups"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Usages",
        "/spec/usages",
        Some(strings(o, "/spec/usages").unwrap_or_else(|| MISSING.into())),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Requested duration",
        "/spec/expirationSeconds",
        o["spec"]["expirationSeconds"].as_u64().map(duration),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Certificate",
        "/status/certificate",
        Some(
            if string(o, "/status/certificate").is_some() {
                "Issued"
            } else {
                "Not issued"
            }
            .into(),
        ),
        "",
        0,
    );
    finish(b, s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn section<'a>(m: &'a DetailModel, title: &str) -> &'a DetailSection {
        m.sections
            .iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| panic!("{title} in {:?}", titles(m)))
    }
    fn facts(m: &DetailModel, title: &str) -> Vec<(String, String)> {
        section(m, title)
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.value.clone()))
            .collect()
    }
    fn field<'a>(m: &'a DetailModel, title: &str, name: &str) -> &'a DetailField {
        section(m, title)
            .fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} in {:?}", facts(m, title)))
    }
    fn rows(m: &DetailModel, title: &str) -> Vec<Vec<String>> {
        section(m, title)
            .rows
            .iter()
            .map(|r| r.cells.iter().map(|c| c.value.clone()).collect())
            .collect()
    }
    fn titles(m: &DetailModel) -> Vec<&str> {
        m.sections.iter().map(|s| s.title.as_str()).collect()
    }
    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect()
    }
    fn notes(m: &DetailModel) -> Vec<&str> {
        m.sections
            .iter()
            .map(|s| s.note.as_str())
            .filter(|n| !n.is_empty())
            .collect()
    }
    #[test]
    fn node_leads_with_identity_then_system_capacity_taints_and_conditions() {
        let m = project(&json!({"apiVersion":"v1","kind":"Node",
            "metadata":{"name":"w1","uid":"u","labels":{"node-role.kubernetes.io/worker":"","topology.kubernetes.io/zone":"a"}},
            "spec":{"unschedulable":true,"podCIDRs":["10.244.1.0/24","fd00:1::/64"],"providerID":"aws:///eu-west-1a/i-1",
                "taints":[{"key":"node.kubernetes.io/unschedulable","effect":"NoSchedule"},{"key":"dedicated","value":"gpu","effect":"NoExecute"}]},
            "status":{"conditions":[{"type":"Ready","status":"True"},{"type":"MemoryPressure","status":"False"}],
                "addresses":[{"type":"InternalIP","address":"10.0.0.12"},{"type":"Hostname","address":"w1"}],
                "capacity":{"cpu":"4","memory":"16Gi","pods":"110","nvidia.com/gpu":"1","ephemeral-storage":"100Gi"},
                "allocatable":{"cpu":"3500m","memory":"15Gi","pods":"110","ephemeral-storage":"90Gi"},
                "nodeInfo":{"kubeletVersion":"v1.30.2","osImage":"Ubuntu 24.04","kernelVersion":"6.8.0","containerRuntimeVersion":"containerd://1.7.2","operatingSystem":"linux","architecture":"amd64"}}}));
        assert_eq!(
            (m.status.as_str(), m.tone.as_str()),
            ("Ready · Cordoned", "warning")
        );
        assert_eq!(
            titles(&m),
            [
                "Node",
                "System",
                "Capacity",
                "Taints",
                "Conditions",
                "Metadata"
            ]
        );
        assert_eq!(
            facts(&m, "Node"),
            pairs(&[
                ("Roles", "worker"),
                ("Scheduling", "Cordoned"),
                ("Version", "v1.30.2"),
                ("Internal IP", "10.0.0.12"),
                ("Hostname", "w1"),
                ("Pod CIDR", "10.244.1.0/24, fd00:1::/64"),
                ("Provider ID", "aws:///eu-west-1a/i-1"),
                (
                    "Labels",
                    "node-role.kubernetes.io/worker=\ntopology.kubernetes.io/zone=a"
                ),
            ])
        );
        assert_eq!(field(&m, "Node", "Scheduling").tone, "warning");
        assert_eq!(field(&m, "Node", "Labels").tone, LABELS);
        assert_eq!(
            facts(&m, "System"),
            pairs(&[
                ("OS image", "Ubuntu 24.04"),
                ("Kernel", "6.8.0"),
                ("Container runtime", "containerd://1.7.2"),
                ("OS/arch", "linux/amd64"),
            ])
        );
        assert_eq!(
            rows(&m, "Capacity"),
            [
                ["cpu", "4 cores", "3.5 cores"],
                ["memory", "16.0 GiB", "15.0 GiB"],
                ["pods", "110", "110"],
                ["ephemeral-storage", "100.0 GiB", "90.0 GiB"],
                ["nvidia.com/gpu", "1", MISSING],
            ]
        );
        assert_eq!(
            rows(&m, "Taints"),
            [
                ["node.kubernetes.io/unschedulable", MISSING, "NoSchedule"],
                ["dedicated", "gpu", "NoExecute"],
            ]
        );
        assert!(
            !section(&m, "Metadata")
                .fields
                .iter()
                .any(|f| f.path.starts_with("/metadata/labels")),
            "labels are shown once"
        );
        assert!(notes(&m).is_empty());
        assert_eq!(m.allocatable_cpu_milli, Some(3500));
    }
    #[test]
    fn a_bare_node_reads_dashes_without_explanations() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"Node","status":{"conditions":[{"type":"Ready","status":"False"}]}}),
        );
        assert_eq!(
            (m.status.as_str(), m.tone.as_str()),
            ("Not ready", "danger")
        );
        assert_eq!(
            facts(&m, "Node"),
            pairs(&[
                ("Roles", MISSING),
                ("Scheduling", "Schedulable"),
                ("Version", MISSING)
            ])
        );
        assert!(!titles(&m).contains(&"System") && !titles(&m).contains(&"Taints"));
        let unknown = project(&json!({"apiVersion":"v1","kind":"Node"}));
        assert_eq!(unknown.status, "Readiness not reported");
        let foreign = project(&json!({"apiVersion":"example.io/v1","kind":"Node"}));
        assert!(
            !titles(&foreign).contains(&"Node"),
            "a foreign Node is not a Node"
        );
    }
    #[test]
    fn namespace_shows_labels_finalizers_and_a_pending_deletion() {
        let m = project(&json!({"apiVersion":"v1","kind":"Namespace",
            "metadata":{"name":"team-a","labels":{"kubernetes.io/metadata.name":"team-a","team":"a"},"deletionTimestamp":"2026-11-17T10:00:00Z"},
            "spec":{"finalizers":["kubernetes"]},"status":{"phase":"Terminating",
                "conditions":[{"type":"NamespaceDeletionContentFailure","status":"True","reason":"ContentDeletionFailed"}]}}));
        assert_eq!(m.status, "Needs attention");
        assert_eq!(
            facts(&m, "Namespace"),
            pairs(&[
                ("Labels", "kubernetes.io/metadata.name=team-a\nteam=a"),
                ("Finalizers", "kubernetes"),
                ("Deletion requested", "2026-11-17T10:00:00Z"),
            ])
        );
        assert_eq!(field(&m, "Namespace", "Deletion requested").tone, "warning");
        assert_eq!(titles(&m)[..2], ["Namespace", "Conditions"]);
        let active =
            project(&json!({"apiVersion":"v1","kind":"Namespace","status":{"phase":"Active"}}));
        assert_eq!(
            (active.status.as_str(), active.tone.as_str()),
            ("Active", "success")
        );
        assert!(
            !titles(&active).contains(&"Namespace"),
            "nothing to say beyond the status"
        );
    }
    #[test]
    fn event_names_and_opens_its_object_and_reads_both_apis() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"Event","metadata":{"name":"e","namespace":"shop"},"type":"Warning","reason":"BackOff",
            "involvedObject":{"apiVersion":"v1","kind":"Pod","name":"web-1","namespace":"shop","uid":"pod-uid","fieldPath":"spec.containers{app}"},
            "message":"Back-off restarting failed container","count":12,"firstTimestamp":"2026-11-17T10:00:00Z","lastTimestamp":"2026-11-17T11:55:00Z",
            "source":{"component":"kubelet","host":"w1"}}),
        );
        assert_eq!((m.status.as_str(), m.tone.as_str()), ("Warning", "warning"));
        assert_eq!(
            facts(&m, "Event"),
            pairs(&[
                ("Reason", "BackOff"),
                ("Object", "Pod/web-1"),
                ("Field", "spec.containers{app}"),
                ("Message", "Back-off restarting failed container"),
                ("Count", "12"),
                ("First seen", "2026-11-17T10:00:00Z"),
                ("Last seen", "2026-11-17T11:55:00Z"),
                ("Source", "kubelet · w1"),
            ])
        );
        let object = field(&m, "Event", "Object");
        let link = &m.links[object.link as usize - 1];
        assert_eq!(
            (
                link.api_version.as_str(),
                link.kind.as_str(),
                link.namespace.as_str(),
                link.name.as_str(),
                link.uid.as_str()
            ),
            ("v1", "Pod", "shop", "web-1", "pod-uid")
        );
        let series = project(
            &json!({"apiVersion":"events.k8s.io/v1","kind":"Event","type":"Normal","note":"Volume unavailable",
            "regarding":{"apiVersion":"apps/v1","kind":"Deployment","name":"api","namespace":"shop"},
            "related":{"apiVersion":"v1","kind":"Node","name":"w1"},
            "eventTime":"2026-11-13T01:00:00Z","deprecatedCount":2,"reportingController":"kubelet","reportingInstance":"kubelet",
            "series":{"count":12,"lastObservedTime":"2026-11-13T01:02:00Z"}}),
        );
        assert_eq!(series.tone, "muted");
        let event = facts(&series, "Event");
        for expected in [
            ("Object", "Deployment/api"),
            ("Message", "Volume unavailable"),
            ("Count", "12"),
            ("First seen", "2026-11-13T01:00:00Z"),
            ("Last seen", "2026-11-13T01:02:00Z"),
            ("Source", "kubelet"),
            ("Related object", "Node/w1"),
        ] {
            assert!(
                event.contains(&(expected.0.into(), expected.1.into())),
                "{expected:?} in {event:?}"
            );
        }
        assert!(field(&series, "Event", "Related object").link > 0);
        let bare = project(&json!({"kind":"Event"}));
        assert_eq!(
            field(&bare, "Event", "Count").value,
            MISSING,
            "a singleton has no count"
        );
        assert_eq!(field(&bare, "Event", "Object").link, 0);
        let zero = project(&json!({"kind":"Event","deprecatedCount":0}));
        assert_eq!(field(&zero, "Event", "Count").value, "0");
    }
    #[test]
    fn priority_and_runtime_classes_are_concise() {
        let m = project(
            &json!({"apiVersion":"scheduling.k8s.io/v1","kind":"PriorityClass","value":1000000,"globalDefault":true,"description":"Production services"}),
        );
        assert_eq!(
            facts(&m, "Priority class"),
            pairs(&[
                ("Value", "1000000"),
                ("Global default", "Yes"),
                ("Preemption", MISSING),
                ("Description", "Production services"),
            ])
        );
        assert_eq!(titles(&m), ["Priority class", "Metadata"]);
        let r = project(
            &json!({"apiVersion":"node.k8s.io/v1","kind":"RuntimeClass","handler":"runsc",
            "overhead":{"podFixed":{"cpu":"250m","memory":"120Mi"}},
            "scheduling":{"nodeSelector":{"sandbox":"gvisor"},"tolerations":[{"key":"sandbox","operator":"Equal","value":"gvisor","effect":"NoSchedule"},{"operator":"Exists"}]}}),
        );
        assert_eq!(
            facts(&r, "Runtime class"),
            pairs(&[
                ("Handler", "runsc"),
                ("Overhead", "cpu 250m · memory 120Mi"),
                ("Node selector", "sandbox=gvisor"),
            ])
        );
        assert_eq!(field(&r, "Runtime class", "Node selector").tone, LABELS);
        assert_eq!(
            rows(&r, "Tolerations"),
            [
                ["sandbox", "Equal", "gvisor", "NoSchedule"],
                ["All taints", "Exists", MISSING, "All effects"],
            ]
        );
    }
    #[test]
    fn api_service_opens_its_service_and_reports_availability() {
        let m = project(
            &json!({"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService",
            "spec":{"group":"metrics.k8s.io","version":"v1beta1","service":{"namespace":"kube-system","name":"metrics-server","port":443},
                "groupPriorityMinimum":100,"versionPriority":100,"insecureSkipTLSVerify":true},
            "status":{"conditions":[{"type":"Available","status":"False","reason":"MissingEndpoints"}]}}),
        );
        assert_eq!(
            (m.status.as_str(), m.tone.as_str()),
            ("Unavailable · MissingEndpoints", "danger")
        );
        assert_eq!(
            facts(&m, "API service"),
            pairs(&[
                ("Group", "metrics.k8s.io"),
                ("Version", "v1beta1"),
                ("Service", "kube-system/metrics-server"),
                ("Group priority", "100"),
                ("Version priority", "100"),
                ("TLS verification", "Skipped"),
            ])
        );
        let service = field(&m, "API service", "Service");
        let link = &m.links[service.link as usize - 1];
        assert_eq!(
            (link.kind.as_str(), link.namespace.as_str()),
            ("Service", "kube-system")
        );
        let local = project(
            &json!({"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService","spec":{"version":"v1"},
            "status":{"conditions":[{"type":"Available","status":"True","reason":"Local"}]}}),
        );
        assert_eq!(local.status, "Available");
        assert_eq!(field(&local, "API service", "Group").value, "Core");
        assert_eq!(field(&local, "API service", "Service").value, "Local");
        assert_eq!(field(&local, "API service", "Service").link, 0);
    }
    #[test]
    fn csr_reads_its_request_and_condition_without_the_payload() {
        let m = project(
            &json!({"apiVersion":"certificates.k8s.io/v1","kind":"CertificateSigningRequest",
            "spec":{"signerName":"kubernetes.io/kube-apiserver-client","username":"alice","groups":["dev","system:authenticated"],
                "usages":["digital signature","client auth"],"expirationSeconds":86400,"request":"UFJJVkFURV9SRVFVRVNU"},
            "status":{"conditions":[{"type":"Approved","status":"True","reason":"AdminApproved"}],"certificate":"UFJJVkFURV9DRVJU"}}),
        );
        assert_eq!(
            (m.status.as_str(), m.tone.as_str()),
            ("Approved · Issued", "success")
        );
        assert_eq!(
            facts(&m, "Request"),
            pairs(&[
                ("Signer", "kubernetes.io/kube-apiserver-client"),
                ("Requestor", "alice"),
                ("Groups", "dev, system:authenticated"),
                ("Usages", "digital signature, client auth"),
                ("Requested duration", "1d"),
                ("Certificate", "Issued"),
            ])
        );
        assert!(
            !format!("{m:?}").contains("UFJJVkFURV"),
            "no request or certificate bytes"
        );
        let pending = project(
            &json!({"apiVersion":"certificates.k8s.io/v1","kind":"CertificateSigningRequest","spec":{"expirationSeconds":5400}}),
        );
        assert_eq!(
            (pending.status.as_str(), pending.tone.as_str()),
            ("Pending", "warning")
        );
        assert_eq!(
            field(&pending, "Request", "Requested duration").value,
            "90m"
        );
        assert_eq!(
            field(&pending, "Request", "Certificate").value,
            "Not issued"
        );
        let denied = project(
            &json!({"apiVersion":"certificates.k8s.io/v1","kind":"CertificateSigningRequest","status":{"conditions":[{"type":"Denied","status":"True"}]}}),
        );
        assert_eq!(
            (denied.status.as_str(), denied.tone.as_str()),
            ("Denied", "danger")
        );
    }
}
