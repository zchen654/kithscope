//! Nodes, Namespaces, Events, PriorityClasses, RuntimeClasses, APIServices and
//! CertificateSigningRequests.
use super::{Align, Cell, CellTone, Column, Kind, SortKey, networking::selector_text};
use serde_json::{Value, json};

const fn column(
    key: &'static str,
    title: &'static str,
    width: f32,
    priority: u8,
    grow: bool,
) -> Column {
    Column {
        key,
        title,
        width,
        align: Align::Start,
        sortable: true,
        priority,
        grow,
    }
}
const fn end(column: Column) -> Column {
    Column {
        align: Align::End,
        ..column
    }
}
fn array<'a>(object: &'a Value, pointer: &str) -> &'a [Value] {
    object
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn string<'a>(object: &'a Value, pointer: &str) -> Option<&'a str> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn text_or_missing(value: Option<&str>) -> Cell {
    value.map_or_else(Cell::missing, Cell::text)
}
/// The status of the condition of `kind`, if reported.
pub fn condition<'a>(object: &'a Value, kind: &str) -> Option<&'a Value> {
    array(object, "/status/conditions")
        .iter()
        .find(|c| c["type"] == kind)
}
fn condition_is(object: &Value, kind: &str, status: &str) -> bool {
    condition(object, kind).is_some_and(|c| c["status"] == status)
}
/// IPv4 addresses sort numerically; anything else as lowercase text after them.
fn ip_key(address: &str) -> SortKey {
    match address.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => SortKey::Number(u32::from(v4) as f64),
        _ => SortKey::Text(address.to_lowercase()),
    }
}
/// A label map as "k=v, k2=v2" (the first eight, then "+N").
fn labels_text(labels: &serde_json::Map<String, Value>) -> String {
    selector_text(&json!({ "matchLabels": labels }))
}
fn timestamp(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp())
}

pub(crate) static NODE: Kind = Kind {
    columns: &[
        column("node-conditions", "Conditions", 130., 1, true),
        column("roles", "Roles", 120., 2, false),
        column("instance-type", "Instance type", 120., 3, false),
        column("zone", "Zone", 120., 5, false),
        column("kubelet-version", "Version", 96., 2, false),
        column("internal-ip", "Internal IP", 116., 3, false),
        end(column("taints", "Taints", 64., 4, false)),
        end(column("allocatable", "Allocatable", 140., 5, false)),
        column("os-arch", "OS/arch", 110., 6, false),
    ],
    cells: node,
};
/// Roles from `node-role.kubernetes.io/<role>` labels (and the legacy
/// `kubernetes.io/role`), sorted.
pub fn node_roles(o: &Value) -> Vec<String> {
    let mut roles: Vec<String> = o["metadata"]["labels"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            key.strip_prefix("node-role.kubernetes.io/")
                .or_else(|| (key == "kubernetes.io/role").then(|| value.as_str().unwrap_or("")))
        })
        .filter(|role| !role.is_empty() && role.len() <= 63)
        .map(str::to_owned)
        .collect();
    roles.sort_unstable();
    roles.dedup();
    roles
}
/// The pressure and network conditions that are True.
pub(crate) fn node_pressures(o: &Value) -> Vec<&'static str> {
    [
        "MemoryPressure",
        "DiskPressure",
        "PIDPressure",
        "NetworkUnavailable",
    ]
    .into_iter()
    .filter(|name| condition_is(o, name, "True"))
    .collect()
}
/// "Ready", "Not ready" or "Unknown", then "Cordoned" and any pressure, as the
/// inspector's status reads; with a sort rank that puts healthy nodes first.
pub(crate) fn node_conditions(o: &Value) -> (String, f64) {
    let (ready, rank) = match condition(o, "Ready").and_then(|c| c["status"].as_str()) {
        Some("True") => ("Ready", 0.),
        Some("False") => ("Not ready", 30.),
        _ => ("Unknown", 20.),
    };
    let mut parts = vec![ready];
    let cordoned = o.pointer("/spec/unschedulable") == Some(&Value::Bool(true));
    if cordoned {
        parts.push("Cordoned");
    }
    let pressures = node_pressures(o);
    let rank = rank + 2. * pressures.len() as f64 + f64::from(u8::from(cordoned));
    parts.extend(pressures);
    (parts.join(" · "), rank)
}
/// Danger when the Ready condition reports False or Unknown; a warning when
/// the node is cordoned or under pressure; none while Ready is unreported.
pub(crate) fn node_tone(o: &Value) -> Option<CellTone> {
    match condition(o, "Ready").and_then(|c| c["status"].as_str()) {
        Some("False" | "Unknown") => Some(CellTone::Danger),
        _ if o.pointer("/spec/unschedulable") == Some(&Value::Bool(true))
            || !node_pressures(o).is_empty() =>
        {
            Some(CellTone::Warning)
        }
        _ => None,
    }
}
/// A version's numeric order: `v1.30.2-eks-1` sorts as 1.30.2.
fn version_key(version: &str) -> SortKey {
    let numbers: Vec<u64> = version
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .take(3)
        .map_while(|part| part.parse().ok())
        .collect();
    if numbers.is_empty() {
        return SortKey::Text(version.to_lowercase());
    }
    let at = |i: usize| numbers.get(i).copied().unwrap_or(0) as f64;
    SortKey::Number(at(0) * 1e8 + at(1) * 1e4 + at(2))
}
/// Cores as `500m`, `4` or `3.5`.
pub(crate) fn cores(value: f64) -> String {
    if value < 1. {
        format!("{}m", (value * 1000.).round())
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}
/// Bytes as `512 MiB` below 1 GiB, else `15.5 GiB`.
pub fn bytes(value: f64) -> String {
    let mib = value / 1_048_576.;
    if mib < 1024. {
        format!("{} MiB", mib.round())
    } else if mib < 1024. * 1024. {
        format!("{:.1} GiB", mib / 1024.)
    } else {
        format!("{:.1} TiB", mib / 1024. / 1024.)
    }
}
fn node(o: &Value) -> Vec<Cell> {
    let (conditions, rank) = node_conditions(o);
    let roles = node_roles(o);
    let version = string(o, "/status/nodeInfo/kubeletVersion");
    let internal = array(o, "/status/addresses")
        .iter()
        .find(|a| a["type"] == "InternalIP")
        .and_then(|a| string(a, "/address"));
    let taints = array(o, "/spec/taints").len();
    // Well-known labels, with their deprecated beta names as a fallback.
    let label = |keys: [&str; 2]| {
        keys.iter()
            .find_map(|k| o["metadata"]["labels"][*k].as_str())
            .filter(|v| !v.is_empty())
    };
    let instance = label([
        "node.kubernetes.io/instance-type",
        "beta.kubernetes.io/instance-type",
    ]);
    let zone = label([
        "topology.kubernetes.io/zone",
        "failure-domain.beta.kubernetes.io/zone",
    ]);
    let quantity = |key: &str| {
        o["status"]["allocatable"][key]
            .as_str()
            .and_then(crate::metrics::quantity)
    };
    let allocatable = match (quantity("cpu"), quantity("memory")) {
        (Some(cpu), Some(memory)) => Cell::number(
            format!("{} CPU · {}", cores(cpu), bytes(memory)),
            cpu * 1e6 + memory / 1_073_741_824.,
        ),
        (Some(cpu), None) => Cell::number(format!("{} CPU", cores(cpu)), cpu * 1e6),
        (None, Some(memory)) => Cell::number(bytes(memory), memory / 1_073_741_824.),
        (None, None) => Cell::missing(),
    };
    let platform = match (
        string(o, "/status/nodeInfo/operatingSystem"),
        string(o, "/status/nodeInfo/architecture"),
    ) {
        (Some(os), Some(arch)) => Cell::text(format!("{os}/{arch}")),
        (os, arch) => text_or_missing(os.or(arch)),
    };
    vec![
        Cell::number(conditions, rank).toned(node_tone(o)),
        if roles.is_empty() {
            Cell::missing()
        } else {
            Cell::text(roles.join(", "))
        },
        text_or_missing(instance),
        text_or_missing(zone),
        version.map_or_else(Cell::missing, |v| Cell::sorted(v, Some(version_key(v)))),
        internal.map_or_else(Cell::missing, |ip| Cell::sorted(ip, Some(ip_key(ip)))),
        Cell::number(taints.to_string(), taints as f64),
        allocatable,
        platform,
    ]
}

pub(crate) static NAMESPACE: Kind = Kind {
    columns: &[column("namespace-labels", "Labels", 240., 1, true)],
    cells: namespace,
};
/// The label every namespace carries with its own name.
pub(crate) const NAME_LABEL: &str = "kubernetes.io/metadata.name";
fn namespace(o: &Value) -> Vec<Cell> {
    let labels: serde_json::Map<String, Value> = o["metadata"]["labels"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() != NAME_LABEL)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    vec![if labels.is_empty() {
        Cell::missing()
    } else {
        Cell::text(labels_text(&labels))
    }]
}

pub(crate) static EVENT: Kind = Kind {
    columns: &[
        column("/type", "Type", 80., 2, false),
        column("/reason", "Reason", 140., 1, false),
        column("event-object", "Object", 180., 1, false),
        column("event-message", "Message", 240., 1, true),
        end(column("event-count", "Count", 64., 3, false)),
        end(column("last-seen", "Last seen", 80., 1, false)),
    ],
    cells: event,
};
/// The sort a list of this kind starts with when it has none: Events newest
/// first.
pub fn default_sort(group: &str, kind: &str) -> Option<&'static str> {
    (matches!(group, "" | "v1" | "events.k8s.io") && kind == "Event").then_some("last-seen")
}
/// What an Event is about: `regarding` (events.k8s.io) or `involvedObject`.
pub fn event_object(o: &Value) -> &Value {
    o.get("regarding")
        .filter(|v| v.is_object())
        .or_else(|| o.get("involvedObject"))
        .unwrap_or(&Value::Null)
}
/// The message: `note` (events.k8s.io) or `message`.
pub fn event_message(o: &Value) -> Option<&str> {
    string(o, "/note").or_else(|| string(o, "/message"))
}
/// How many times it occurred, when reported (a singleton has no count).
pub fn event_count(o: &Value) -> Option<u64> {
    ["/series/count", "/count", "/deprecatedCount"]
        .iter()
        .find_map(|p| o.pointer(p).and_then(Value::as_u64))
}
/// The latest occurrence: the series, else the last timestamp, else the event
/// time, else creation.
pub(crate) fn event_last_seen(o: &Value) -> Option<&str> {
    [
        "/series/lastObservedTime",
        "/lastTimestamp",
        "/deprecatedLastTimestamp",
        "/eventTime",
        "/metadata/creationTimestamp",
    ]
    .iter()
    .find_map(|p| string(o, p))
}
fn event(o: &Value) -> Vec<Cell> {
    event_cells(o, super::relative::now())
}
fn event_cells(o: &Value, now: i64) -> Vec<Cell> {
    let object = event_object(o);
    let named = match (string(object, "/kind"), string(object, "/name")) {
        (Some(kind), Some(name)) => Some(format!("{kind}/{name}")),
        (kind, name) => kind.or(name).map(str::to_owned),
    };
    let count = event_count(o);
    let last = event_last_seen(o).and_then(timestamp);
    // A Warning event's type and reason read as warnings.
    let warning = (string(o, "/type") == Some("Warning")).then_some(CellTone::Warning);
    vec![
        text_or_missing(string(o, "/type")).toned(warning),
        text_or_missing(string(o, "/reason")).toned(warning),
        named.map_or_else(Cell::missing, Cell::text),
        // Messages read on one line.
        event_message(o).map_or_else(Cell::missing, |m| {
            Cell::text(m.split_whitespace().collect::<Vec<_>>().join(" "))
        }),
        count.map_or_else(Cell::missing, |n| Cell::number(n.to_string(), n as f64)),
        // Ascending is newest first, as Age.
        last.map_or_else(Cell::missing, |t| {
            Cell::number(super::relative::since_at(t, now), -(t as f64))
        }),
    ]
}

pub(crate) static PRIORITY_CLASS: Kind = Kind {
    columns: &[
        end(column("priority-value", "Value", 110., 1, false)),
        column("global-default", "Global default", 110., 2, false),
        column("/preemptionPolicy", "Preemption", 170., 3, false),
        column("/description", "Description", 200., 4, true),
    ],
    cells: priority_class,
};
fn yes_no(yes: bool) -> Cell {
    if yes {
        Cell::sorted("Yes", Some(SortKey::Number(0.)))
    } else {
        Cell::sorted("No", Some(SortKey::Number(1.)))
    }
}
fn priority_class(o: &Value) -> Vec<Cell> {
    vec![
        o["value"]
            .as_i64()
            .map_or_else(Cell::missing, |v| Cell::number(v.to_string(), v as f64)),
        yes_no(o["globalDefault"] == true),
        text_or_missing(string(o, "/preemptionPolicy")),
        text_or_missing(
            string(o, "/description")
                .map(|d| d.lines().next().unwrap_or_default())
                .filter(|d| !d.is_empty()),
        ),
    ]
}

pub(crate) static RUNTIME_CLASS: Kind = Kind {
    columns: &[
        column("/handler", "Handler", 140., 1, false),
        column("overhead", "Overhead", 170., 2, false),
        column("runtime-node-selector", "Node selector", 200., 3, true),
    ],
    cells: runtime_class,
};
/// Pod overhead as "cpu 250m · memory 120Mi", in the API's own quantities.
pub fn overhead(o: &Value) -> Option<String> {
    let fixed = o.pointer("/overhead/podFixed")?.as_object()?;
    let parts: Vec<String> = fixed
        .iter()
        .map(|(k, v)| format!("{k} {}", v.as_str().unwrap_or("?")))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}
fn runtime_class(o: &Value) -> Vec<Cell> {
    let selector = o
        .pointer("/scheduling/nodeSelector")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty());
    vec![
        text_or_missing(string(o, "/handler")),
        overhead(o).map_or_else(Cell::missing, Cell::text),
        selector.map_or_else(Cell::missing, |m| Cell::text(labels_text(m))),
    ]
}

pub(crate) static API_SERVICE: Kind = Kind {
    columns: &[
        column("apiservice-service", "Service", 200., 1, true),
        column("apiservice-available", "Available", 150., 1, false),
        column("group-version", "Group/version", 180., 3, false),
    ],
    cells: api_service,
};
/// The backing Service as "namespace/name" (with a port other than 443), or
/// "Local" when the kube-apiserver serves the group itself.
pub fn api_service_backend(o: &Value) -> String {
    let service = &o["spec"]["service"];
    match (string(service, "/namespace"), string(service, "/name")) {
        (Some(ns), Some(name)) => {
            let mut text = format!("{ns}/{name}");
            if let Some(port) = service["port"].as_u64().filter(|p| *p != 443) {
                text.push_str(&format!(":{port}"));
            }
            text
        }
        _ => "Local".into(),
    }
}
/// kubectl's AVAILABLE: "True", or "False (Reason)".
pub(crate) fn api_service_available(o: &Value) -> Option<(String, f64)> {
    let c = condition(o, "Available")?;
    let status = c["status"].as_str().unwrap_or("Unknown");
    let rank = match status {
        "False" => 0.,
        "True" => 2.,
        _ => 1.,
    };
    Some(match string(c, "/reason").filter(|_| status != "True") {
        Some(reason) => (format!("{status} ({reason})"), rank),
        None => (status.to_owned(), rank),
    })
}
fn api_service(o: &Value) -> Vec<Cell> {
    let backend = api_service_backend(o);
    let group = string(o, "/spec/group");
    let version = string(o, "/spec/version");
    vec![
        if backend == "Local" {
            // Local services sort before any namespace.
            Cell::sorted(backend, Some(SortKey::Text(String::new())))
        } else {
            Cell::text(backend)
        },
        api_service_available(o).map_or_else(Cell::missing, |(t, r)| Cell::number(t, r)),
        match (group, version) {
            (Some(g), Some(v)) => Cell::text(format!("{g}/{v}")),
            (None, Some(v)) => Cell::text(v),
            _ => Cell::missing(),
        },
    ]
}

pub(crate) static CERTIFICATE_SIGNING_REQUEST: Kind = Kind {
    columns: &[
        column("/spec/signerName", "Signer", 220., 1, true),
        column("/spec/username", "Requestor", 200., 2, false),
        column("csr-condition", "Condition", 130., 1, false),
        column("usages", "Usages", 200., 4, false),
    ],
    cells: certificate_signing_request,
};
/// kubectl's CONDITION ("Approved, Issued", "Denied", "Pending") and its sort
/// rank: Pending first.
pub fn csr_condition(o: &Value) -> (String, f64) {
    let mut parts: Vec<&str> = ["Approved", "Denied", "Failed"]
        .into_iter()
        .filter(|kind| condition_is(o, kind, "True"))
        .collect();
    let issued = string(o, "/status/certificate").is_some();
    let rank = if parts.contains(&"Failed") {
        4.
    } else if parts.contains(&"Denied") {
        3.
    } else if parts.contains(&"Approved") {
        if issued { 2. } else { 1. }
    } else {
        0.
    };
    if parts.is_empty() {
        parts.push("Pending");
    }
    if issued {
        parts.push("Issued");
    }
    (parts.join(", "), rank)
}
fn certificate_signing_request(o: &Value) -> Vec<Cell> {
    let (condition, rank) = csr_condition(o);
    let usages: Vec<&str> = array(o, "/spec/usages")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    vec![
        text_or_missing(string(o, "/spec/signerName")),
        text_or_missing(string(o, "/spec/username")),
        Cell::number(condition, rank).toned(
            (condition_is(o, "Denied", "True") || condition_is(o, "Failed", "True"))
                .then_some(CellTone::Danger),
        ),
        if usages.is_empty() {
            Cell::missing()
        } else {
            Cell::text(usages.join(", "))
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::super::{MISSING, compare, sort_key};
    use super::*;
    use serde_json::json;
    fn texts(kind: &Kind, o: Value) -> Vec<String> {
        let cells = (kind.cells)(&o);
        assert_eq!(cells.len(), kind.columns.len());
        cells.into_iter().map(|c| c.text).collect()
    }
    fn order(a: &Value, b: &Value, key: &str) -> std::cmp::Ordering {
        compare(&sort_key(a, key), &sort_key(b, key), false)
    }
    #[test]
    fn node_columns_read_conditions_roles_version_address_and_capacity() {
        let worker = json!({"apiVersion":"v1","kind":"Node","metadata":{"labels":{"node-role.kubernetes.io/worker":"","node-role.kubernetes.io/infra":"","kubernetes.io/os":"linux",
            "beta.kubernetes.io/instance-type":"m7g.large","topology.kubernetes.io/zone":"zone-a"}},
            "spec":{"taints":[{"key":"dedicated","value":"infra","effect":"NoSchedule"}]},
            "status":{"conditions":[{"type":"Ready","status":"True"},{"type":"DiskPressure","status":"False"}],
                "addresses":[{"type":"Hostname","address":"w1"},{"type":"InternalIP","address":"10.0.0.12"}],
                "allocatable":{"cpu":"3500m","memory":"16264948Ki","pods":"110"},
                "nodeInfo":{"kubeletVersion":"v1.30.2","operatingSystem":"linux","architecture":"arm64"}}});
        assert_eq!(
            texts(&NODE, worker),
            [
                "Ready",
                "infra, worker",
                "m7g.large",
                "zone-a",
                "v1.30.2",
                "10.0.0.12",
                "1",
                "3.5 CPU · 15.5 GiB",
                "linux/arm64"
            ]
        );
        let troubled = json!({"metadata":{"labels":{"kubernetes.io/role":"master"}},"spec":{"unschedulable":true},
            "status":{"conditions":[{"type":"Ready","status":"False"},{"type":"MemoryPressure","status":"True"},{"type":"PIDPressure","status":"True"}],
                "allocatable":{"cpu":"250m"}}});
        assert_eq!(
            texts(&NODE, troubled),
            [
                "Not ready · Cordoned · MemoryPressure · PIDPressure",
                "master",
                MISSING,
                MISSING,
                MISSING,
                MISSING,
                "0",
                "250m CPU",
                MISSING
            ]
        );
        assert_eq!(
            texts(&NODE, json!({}))[..2],
            ["Unknown", MISSING],
            "no Ready condition reads Unknown"
        );
    }
    #[test]
    fn nodes_sort_healthy_first_versions_numerically_and_addresses_by_value() {
        let node = |ready: &str, cordoned: bool, version: &str, ip: &str| {
            json!({"apiVersion":"v1","kind":"Node","spec":{"unschedulable":cordoned},
            "status":{"conditions":[{"type":"Ready","status":ready}],"addresses":[{"type":"InternalIP","address":ip}],"nodeInfo":{"kubeletVersion":version}}})
        };
        let ready = node("True", false, "v1.9.0", "10.0.0.9");
        let cordoned = node("True", true, "v1.30.1-eks-1", "10.0.0.10");
        let down = node("False", false, "v1.30.0", "10.0.0.2");
        use std::cmp::Ordering::Less;
        assert_eq!(order(&ready, &cordoned, "node-conditions"), Less);
        assert_eq!(order(&cordoned, &down, "node-conditions"), Less);
        assert_eq!(order(&ready, &down, "kubelet-version"), Less, "1.9 < 1.30");
        assert_eq!(order(&down, &cordoned, "kubelet-version"), Less);
        assert_eq!(order(&down, &ready, "internal-ip"), Less);
        assert_eq!(order(&ready, &cordoned, "internal-ip"), Less, "9 < 10");
    }
    #[test]
    fn namespace_labels_skip_the_name_label() {
        let o = json!({"metadata":{"labels":{"kubernetes.io/metadata.name":"team-a","team":"a","istio-injection":"enabled"}}});
        assert_eq!(texts(&NAMESPACE, o), ["istio-injection=enabled, team=a"]);
        let bare = json!({"metadata":{"labels":{"kubernetes.io/metadata.name":"default"}}});
        assert_eq!(texts(&NAMESPACE, bare), [MISSING]);
    }
    #[test]
    fn event_columns_read_both_apis_and_last_seen_sorts_newest_first() {
        let now = timestamp("2026-11-17T12:00:00Z").unwrap();
        let core = json!({"apiVersion":"v1","kind":"Event","type":"Warning","reason":"BackOff",
            "involvedObject":{"kind":"Pod","name":"web-1","namespace":"shop"},
            "message":"Back-off restarting\nfailed container","count":12,
            "firstTimestamp":"2026-11-17T10:00:00Z","lastTimestamp":"2026-11-17T11:55:00Z"});
        assert_eq!(
            event_cells(&core, now)
                .into_iter()
                .map(|c| c.text)
                .collect::<Vec<_>>(),
            [
                "Warning",
                "BackOff",
                "Pod/web-1",
                "Back-off restarting failed container",
                "12",
                "5m"
            ]
        );
        let series = json!({"apiVersion":"events.k8s.io/v1","kind":"Event","type":"Normal","reason":"Pulled",
            "regarding":{"kind":"Pod","name":"api-0"},"note":"Image pulled","eventTime":"2026-11-15T00:00:00.000000Z",
            "series":{"count":3,"lastObservedTime":"2026-11-17T09:00:00.123456Z"}});
        let cells: Vec<_> = event_cells(&series, now)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(cells[2..], ["Pod/api-0", "Image pulled", "3", "3h"]);
        let single = json!({"apiVersion":"events.k8s.io/v1","kind":"Event","eventTime":"2026-11-14T12:00:00Z"});
        let cells: Vec<_> = event_cells(&single, now)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(cells, [MISSING, MISSING, MISSING, MISSING, MISSING, "3d"]);
        assert_eq!(
            order(&core, &series, "last-seen"),
            std::cmp::Ordering::Less,
            "ascending is newest first"
        );
        assert_eq!(
            compare(
                &sort_key(&json!({"apiVersion":"v1","kind":"Event"}), "last-seen"),
                &sort_key(&core, "last-seen"),
                true
            ),
            std::cmp::Ordering::Greater,
            "an Event without a time stays last"
        );
        assert_eq!(default_sort("", "Event"), Some("last-seen"));
        assert_eq!(default_sort("events.k8s.io", "Event"), Some("last-seen"));
        assert_eq!(default_sort("", "Node"), None);
    }
    #[test]
    fn priority_and_runtime_classes_read_values_defaults_and_overhead() {
        let system = json!({"apiVersion":"scheduling.k8s.io/v1","kind":"PriorityClass","value":2000001000,"globalDefault":false,"preemptionPolicy":"PreemptLowerPriority","description":"Critical\nsecond line"});
        assert_eq!(
            texts(&PRIORITY_CLASS, system.clone()),
            ["2000001000", "No", "PreemptLowerPriority", "Critical"]
        );
        let low = json!({"apiVersion":"scheduling.k8s.io/v1","kind":"PriorityClass","value":-10,"globalDefault":true});
        assert_eq!(
            texts(&PRIORITY_CLASS, low.clone()),
            ["-10", "Yes", MISSING, MISSING]
        );
        assert_eq!(
            order(&low, &system, "priority-value"),
            std::cmp::Ordering::Less
        );
        let gvisor = json!({"handler":"runsc","overhead":{"podFixed":{"cpu":"250m","memory":"120Mi"}},"scheduling":{"nodeSelector":{"sandbox":"gvisor"}}});
        assert_eq!(
            texts(&RUNTIME_CLASS, gvisor),
            ["runsc", "cpu 250m · memory 120Mi", "sandbox=gvisor"]
        );
        assert_eq!(
            texts(&RUNTIME_CLASS, json!({"handler":"runc"})),
            ["runc", MISSING, MISSING]
        );
    }
    #[test]
    fn api_services_name_their_backend_and_availability() {
        let metrics = json!({"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService","spec":{"group":"metrics.k8s.io","version":"v1beta1","service":{"namespace":"kube-system","name":"metrics-server","port":443}},
            "status":{"conditions":[{"type":"Available","status":"False","reason":"MissingEndpoints"}]}});
        assert_eq!(
            texts(&API_SERVICE, metrics.clone()),
            [
                "kube-system/metrics-server",
                "False (MissingEndpoints)",
                "metrics.k8s.io/v1beta1"
            ]
        );
        let local = json!({"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService","spec":{"version":"v1"},"status":{"conditions":[{"type":"Available","status":"True","reason":"Local"}]}});
        assert_eq!(texts(&API_SERVICE, local.clone()), ["Local", "True", "v1"]);
        let custom = json!({"spec":{"service":{"namespace":"x","name":"y","port":8443}}});
        assert_eq!(texts(&API_SERVICE, custom), ["x/y:8443", MISSING, MISSING]);
        assert_eq!(
            order(&metrics, &local, "apiservice-available"),
            std::cmp::Ordering::Less,
            "unavailable first"
        );
        assert_eq!(
            order(&local, &metrics, "apiservice-service"),
            std::cmp::Ordering::Less,
            "Local first"
        );
    }
    #[test]
    fn csr_conditions_read_like_kubectl_and_pending_sorts_first() {
        let csr = |conditions: Value, cert: bool| {
            let mut o = json!({"apiVersion":"certificates.k8s.io/v1","kind":"CertificateSigningRequest",
                "spec":{"signerName":"kubernetes.io/kube-apiserver-client","username":"alice","usages":["digital signature","client auth"]},
                "status":{"conditions":conditions}});
            if cert {
                o["status"]["certificate"] = json!("LS0t");
            }
            o
        };
        let issued = csr(json!([{"type":"Approved","status":"True"}]), true);
        assert_eq!(
            texts(&CERTIFICATE_SIGNING_REQUEST, issued.clone()),
            [
                "kubernetes.io/kube-apiserver-client",
                "alice",
                "Approved, Issued",
                "digital signature, client auth"
            ]
        );
        let pending = csr(json!([]), false);
        assert_eq!(
            texts(&CERTIFICATE_SIGNING_REQUEST, pending.clone())[2],
            "Pending"
        );
        let denied = csr(json!([{"type":"Denied","status":"True"}]), false);
        assert_eq!(
            texts(&CERTIFICATE_SIGNING_REQUEST, denied.clone())[2],
            "Denied"
        );
        let approved = csr(json!([{"type":"Approved","status":"True"}]), false);
        assert_eq!(
            texts(&CERTIFICATE_SIGNING_REQUEST, approved.clone())[2],
            "Approved"
        );
        use std::cmp::Ordering::Less;
        assert_eq!(order(&pending, &approved, "csr-condition"), Less);
        assert_eq!(order(&approved, &issued, "csr-condition"), Less);
        assert_eq!(order(&issued, &denied, "csr-condition"), Less);
        assert_eq!(
            texts(&CERTIFICATE_SIGNING_REQUEST, json!({})),
            [MISSING, MISSING, "Pending", MISSING]
        );
    }
    fn tones(kind: &Kind, o: Value) -> Vec<Option<CellTone>> {
        (kind.cells)(&o).into_iter().map(|c| c.tone).collect()
    }
    #[test]
    fn node_conditions_are_danger_when_not_ready_and_warn_when_cordoned_or_pressed() {
        let ready = |status: &str| json!({"type":"Ready","status":status});
        let node = |conditions: Value, cordoned: bool| json!({"spec":{"unschedulable":cordoned},"status":{"conditions":conditions}});
        let tone = |o: Value| tones(&NODE, o)[0];
        assert_eq!(tone(node(json!([ready("True")]), false)), None);
        assert_eq!(
            tone(node(json!([ready("False")]), false)),
            Some(CellTone::Danger)
        );
        assert_eq!(
            tone(node(json!([ready("Unknown")]), true)),
            Some(CellTone::Danger),
            "not ready outranks cordoned"
        );
        assert_eq!(
            tone(node(json!([ready("True")]), true)),
            Some(CellTone::Warning)
        );
        assert_eq!(
            tone(node(
                json!([ready("True"),{"type":"DiskPressure","status":"True"}]),
                false
            )),
            Some(CellTone::Warning)
        );
        assert_eq!(
            tone(node(
                json!([ready("True"),{"type":"DiskPressure","status":"False"}]),
                false
            )),
            None
        );
        // Without a Ready condition the node reads Unknown, untoned.
        assert_eq!(tone(node(json!([]), false)), None);
        assert!(
            tones(&NODE, node(json!([ready("False")]), true))[1..]
                .iter()
                .all(Option::is_none)
        );
    }
    #[test]
    fn warning_events_warn_on_type_and_reason_only() {
        let event = |kind: &str| json!({"type":kind,"reason":"BackOff","message":"m","count":3});
        const W: Option<CellTone> = Some(CellTone::Warning);
        assert_eq!(
            tones(&EVENT, event("Warning")),
            [W, W, None, None, None, None]
        );
        assert!(tones(&EVENT, event("Normal")).iter().all(Option::is_none));
        // A Warning without a reason leaves the missing Reason untoned.
        let bare = json!({"type":"Warning"});
        assert_eq!(tones(&EVENT, bare)[..2], [W, None]);
    }
    #[test]
    fn denied_or_failed_signing_requests_are_danger() {
        let csr = |conditions: Value| json!({"spec":{"signerName":"s"},"status":{"conditions":conditions}});
        let tone = |o: Value| tones(&CERTIFICATE_SIGNING_REQUEST, o)[2];
        assert_eq!(
            tone(csr(json!([{"type":"Denied","status":"True"}]))),
            Some(CellTone::Danger)
        );
        assert_eq!(
            tone(csr(
                json!([{"type":"Approved","status":"True"},{"type":"Failed","status":"True"}])
            )),
            Some(CellTone::Danger)
        );
        assert_eq!(
            tone(csr(json!([{"type":"Approved","status":"True"}]))),
            None
        );
        assert_eq!(tone(csr(json!([]))), None, "Pending is not toned");
        assert_eq!(tone(csr(json!([{"type":"Denied","status":"False"}]))), None);
    }
}
