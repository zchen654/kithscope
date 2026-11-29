//! ConfigMaps, Secrets, HorizontalPodAutoscalers, PodDisruptionBudgets,
//! ResourceQuotas and LimitRanges.
use super::{Align, Cell, CellTone, Column, Kind, SortKey, networking::selector_text};
use crate::metrics::quantity;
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
const fn end(key: &'static str, title: &'static str, width: f32, priority: u8) -> Column {
    Column {
        align: Align::End,
        ..column(key, title, width, priority, false)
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
/// A string or number as written (`2`, `"50%"`).
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
/// At most `limit` items joined by ", ", then "+N".
fn list(items: Vec<String>, limit: usize) -> String {
    let mut text = items
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > limit {
        text.push_str(&format!(" +{}", items.len() - limit));
    }
    text
}
fn yes_no(yes: bool) -> Cell {
    if yes {
        Cell::sorted("Yes", Some(SortKey::Number(0.)))
    } else {
        Cell::sorted("No", Some(SortKey::Number(1.)))
    }
}
/// `ready/total` sorted by ready, then total.
fn ratio_cell(ready: u64, total: u64) -> Cell {
    Cell::number(
        format!("{ready}/{total}"),
        ready as f64 + total as f64 / 1e6,
    )
}
/// "512 B", "1.5 KiB", "3 MiB".
pub fn bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64;
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    let text = format!("{value:.1}");
    format!("{} {unit}", text.strip_suffix(".0").unwrap_or(&text))
}

/// Top-level field a listed ConfigMap or Secret carries in place of its data
/// (`dynamic::redact_listed`): the key count and, for a ConfigMap, the total
/// bytes. Never a key name or value.
pub(crate) const DATA_SUMMARY: &str = "kithscope:data";
/// Adds [`DATA_SUMMARY`] to a core ConfigMap or Secret before its data is
/// dropped from a list snapshot.
pub(crate) fn summarize_data(object: &mut Value) {
    let secret = match object["kind"].as_str() {
        Some("Secret") => true,
        Some("ConfigMap") => false,
        _ => return,
    };
    if object["apiVersion"] != "v1" {
        return;
    }
    let mut keys = 0;
    let mut size = 0;
    for source in ["data", "binaryData", "stringData"] {
        for value in object[source]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
        {
            keys += 1;
            let text = value.as_str().unwrap_or_default();
            size += if source == "binaryData" {
                let padding = text.bytes().rev().take_while(|b| *b == b'=').count();
                (text.len() / 4 * 3).saturating_sub(padding)
            } else {
                text.len()
            };
        }
    }
    let summary = if secret {
        json!({"keys": keys})
    } else {
        json!({"keys": keys, "bytes": size})
    };
    if let Some(map) = object.as_object_mut() {
        map.insert(DATA_SUMMARY.into(), summary);
    }
}
/// Keys from the list summary, else counted from the data an object still has.
fn data_keys(o: &Value) -> Option<u64> {
    o[DATA_SUMMARY]["keys"].as_u64().or_else(|| {
        let maps: Vec<_> = ["data", "binaryData", "stringData"]
            .iter()
            .filter_map(|s| o[*s].as_object())
            .collect();
        (!maps.is_empty()).then(|| maps.iter().map(|m| m.len() as u64).sum())
    })
}
fn data_bytes(o: &Value) -> Option<u64> {
    o[DATA_SUMMARY]["bytes"].as_u64().or_else(|| {
        let mut summarized = o.clone();
        summarize_data(&mut summarized);
        o.get("data")
            .or_else(|| o.get("binaryData"))
            .and(summarized[DATA_SUMMARY]["bytes"].as_u64())
    })
}
fn keys_cell(o: &Value) -> Cell {
    data_keys(o).map_or_else(Cell::missing, |n| Cell::number(n.to_string(), n as f64))
}

pub(crate) static CONFIG_MAP: Kind = Kind {
    columns: &[
        end("keys", "Keys", 64., 1),
        end("size", "Size", 88., 2),
        column("immutable", "Immutable", 96., 3, true),
    ],
    cells: config_map,
};
fn config_map(o: &Value) -> Vec<Cell> {
    vec![
        keys_cell(o),
        data_bytes(o).map_or_else(Cell::missing, |n| Cell::number(bytes(n), n as f64)),
        yes_no(o["immutable"] == true),
    ]
}

pub(crate) static SECRET: Kind = Kind {
    columns: &[
        column("secret-type", "Type", 180., 1, false),
        end("keys", "Keys", 64., 1),
        column("immutable", "Immutable", 96., 3, true),
    ],
    cells: secret,
};
/// A Secret's type without the `kubernetes.io/` prefix users read past:
/// `tls`, `dockerconfigjson`, `service-account-token`; Opaque when unset.
pub(crate) fn secret_type(o: &Value) -> &str {
    let full = string(o, "/type").unwrap_or("Opaque");
    full.strip_prefix("kubernetes.io/").unwrap_or(full)
}
fn secret(o: &Value) -> Vec<Cell> {
    vec![
        Cell::text(secret_type(o)),
        keys_cell(o),
        yes_no(o["immutable"] == true),
    ]
}

/// One autoscaler metric: the spec's target paired with its status reading by
/// identity (source, name, selector, described object, container), never by
/// array position. Status readings without a target come last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metric {
    /// `cpu`, `requests-per-second`.
    pub name: String,
    /// `Resource`, `Container app`, `Pods`, `Ingress main`, `External`.
    pub source: String,
    /// `Utilization`, `AverageValue` or `Value`; empty when not reported.
    pub target_type: String,
    pub current: Option<String>,
    pub target: Option<String>,
    /// Current over target, when both are quantities.
    pub ratio: Option<f64>,
    /// Paths of the spec entry and its status reading.
    pub spec: Option<String>,
    pub status: Option<String>,
    /// More than one status reading matched the target.
    pub ambiguous: bool,
}
fn metric_body(metric: &Value) -> Option<(&str, &Value)> {
    let ty = metric["type"].as_str()?;
    let key = match ty {
        "Resource" => "resource",
        "ContainerResource" => "containerResource",
        "Pods" => "pods",
        "Object" => "object",
        "External" => "external",
        _ => return None,
    };
    Some((key, metric.get(key).filter(|b| b.is_object())?))
}
fn metric_identity(metric: &Value) -> Option<String> {
    let (key, body) = metric_body(metric)?;
    let mut identity = body.as_object()?.clone();
    identity.remove("target");
    identity.remove("current");
    Some(format!("{key}:{}", Value::Object(identity)))
}
fn describe(metric: &Value) -> (String, String) {
    let Some((key, body)) = metric_body(metric) else {
        return (
            metric["type"].as_str().unwrap_or("Unknown").into(),
            String::new(),
        );
    };
    let name = string(body, "/name")
        .or_else(|| string(body, "/metric/name"))
        .unwrap_or("?")
        .to_owned();
    let mut source = match key {
        "resource" => "Resource".to_owned(),
        "containerResource" => format!("Container {}", string(body, "/container").unwrap_or("?")),
        "pods" => "Pods".into(),
        "object" => format!(
            "{} {}",
            string(body, "/describedObject/kind").unwrap_or("Object"),
            string(body, "/describedObject/name").unwrap_or("?")
        ),
        _ => "External".into(),
    };
    let selector = selector_text(&body["metric"]["selector"]);
    if !selector.is_empty() {
        source.push_str(&format!(" · {selector}"));
    }
    (name, source)
}
/// The reading of `body` (a target or current) for a target type.
fn reading(body: &Value, target_type: &str) -> Option<String> {
    let (key, percent) = match target_type {
        "Utilization" => ("averageUtilization", true),
        "AverageValue" => ("averageValue", false),
        "Value" => ("value", false),
        _ => return None,
    };
    let value = scalar(&body[key])?;
    Some(if percent { format!("{value}%") } else { value })
}
fn amount(text: &str) -> Option<f64> {
    quantity(text.strip_suffix('%').unwrap_or(text))
}
/// An autoscaler's metrics, spec order, then unpaired status readings; at
/// most 32 of each. `autoscaling/v1` reads as one CPU utilization metric.
pub fn hpa_metrics(o: &Value) -> Vec<Metric> {
    let specs = array(o, "/spec/metrics");
    let observed = array(o, "/status/currentMetrics");
    let mut metrics = Vec::new();
    for (i, spec) in specs.iter().take(32).enumerate() {
        let (name, source) = describe(spec);
        let body = metric_body(spec).map(|(_, b)| b);
        let target_type = body
            .and_then(|b| string(b, "/target/type"))
            .unwrap_or_default()
            .to_owned();
        let id = metric_identity(spec);
        let mut matches = observed
            .iter()
            .enumerate()
            .filter(|(_, m)| id.is_some() && metric_identity(m) == id);
        let first = matches.next();
        let ambiguous = matches.next().is_some();
        let current = first.filter(|_| !ambiguous).and_then(|(_, m)| {
            metric_body(m).and_then(|(_, b)| reading(&b["current"], &target_type))
        });
        let target = body.and_then(|b| reading(&b["target"], &target_type));
        metrics.push(Metric {
            name,
            source,
            ratio: ratio(current.as_deref(), target.as_deref()),
            current,
            target,
            target_type,
            spec: Some(format!("/spec/metrics/{i}")),
            status: first.map(|(j, _)| format!("/status/currentMetrics/{j}")),
            ambiguous,
        });
    }
    for (j, metric) in observed.iter().take(32).enumerate() {
        let id = metric_identity(metric);
        if id.is_some() && specs.iter().any(|s| metric_identity(s) == id) {
            continue;
        }
        let (name, source) = describe(metric);
        let current = metric_body(metric).and_then(|(_, b)| {
            ["Utilization", "AverageValue", "Value"]
                .into_iter()
                .find_map(|t| reading(&b["current"], t))
        });
        metrics.push(Metric {
            name,
            source,
            current,
            status: Some(format!("/status/currentMetrics/{j}")),
            ..Default::default()
        });
    }
    if metrics.is_empty()
        && let Some(target) = o.pointer("/spec/targetCPUUtilizationPercentage")
    {
        let current = scalar(&o["status"]["currentCPUUtilizationPercentage"]).map(|c| c + "%");
        let target = scalar(target).map(|t| t + "%");
        metrics.push(Metric {
            name: "cpu".into(),
            source: "Resource".into(),
            target_type: "Utilization".into(),
            ratio: ratio(current.as_deref(), target.as_deref()),
            current,
            target,
            spec: Some("/spec/targetCPUUtilizationPercentage".into()),
            status: Some("/status/currentCPUUtilizationPercentage".into()),
            ambiguous: false,
        });
    }
    metrics
}
fn ratio(current: Option<&str>, target: Option<&str>) -> Option<f64> {
    let (c, t) = (amount(current?)?, amount(target?)?);
    (t > 0.).then_some(c / t)
}
/// `Deployment/web`, as kubectl's REFERENCE.
pub fn scale_target(o: &Value) -> Option<String> {
    let name = string(o, "/spec/scaleTargetRef/name")?;
    Some(format!(
        "{}/{name}",
        string(o, "/spec/scaleTargetRef/kind").unwrap_or("?")
    ))
}
/// Minimum replicas, 1 when unset (the API default).
pub fn min_replicas(o: &Value) -> u64 {
    o.pointer("/spec/minReplicas")
        .and_then(Value::as_u64)
        .unwrap_or(1)
}

pub(crate) static HPA: Kind = Kind {
    columns: &[
        column("scale-target", "Target", 180., 1, false),
        column("metrics", "Metrics", 220., 2, true),
        end("replicas", "Replicas", 104., 1),
    ],
    cells: hpa,
};
fn hpa(o: &Value) -> Vec<Cell> {
    let metrics = hpa_metrics(o);
    // Readings without a target belong to the detail page.
    let shown: Vec<String> = metrics
        .iter()
        .filter(|m| m.spec.is_some())
        .map(|m| {
            format!(
                "{} {}/{}",
                m.name,
                m.current.as_deref().unwrap_or("?"),
                m.target.as_deref().unwrap_or("?")
            )
        })
        .collect();
    let pressure = metrics
        .iter()
        .filter_map(|m| m.ratio)
        .max_by(f64::total_cmp);
    let current = o.pointer("/status/currentReplicas").and_then(Value::as_u64);
    let desired = o.pointer("/status/desiredReplicas").and_then(Value::as_u64);
    let range = format!(
        "{}–{}",
        min_replicas(o),
        o.pointer("/spec/maxReplicas")
            .and_then(Value::as_u64)
            .map_or("?".into(), |n| n.to_string())
    );
    let replicas = match (current, desired) {
        (Some(c), Some(d)) if c != d => Cell::number(format!("{c}→{d} · {range}"), c as f64),
        (Some(c), _) => Cell::number(format!("{c} · {range}"), c as f64),
        (None, _) => Cell::sorted(range, None),
    };
    vec![
        scale_target(o).map_or_else(Cell::missing, Cell::text),
        if shown.is_empty() {
            Cell::missing()
        } else {
            Cell::sorted(list(shown, 2), pressure.map(SortKey::Number))
        },
        replicas,
    ]
}

pub(crate) static PDB: Kind = Kind {
    columns: &[
        end("min-available", "Min available", 104., 2),
        end("max-unavailable", "Max unavailable", 120., 2),
        end("allowed-disruptions", "Allowed disruptions", 136., 1),
        end("healthy", "Healthy", 80., 1),
        column("pdb-selector", "Selector", 160., 3, true),
    ],
    cells: pdb,
};
/// `2` sorts as 2; `50%` after every absolute number.
fn budget(value: Option<&Value>) -> Cell {
    match value.and_then(scalar) {
        None => Cell::missing(),
        Some(text) => match value.and_then(Value::as_f64) {
            Some(n) => Cell::number(text, n),
            None => {
                let sort = text
                    .strip_suffix('%')
                    .and_then(|p| p.parse::<f64>().ok())
                    .map(|p| SortKey::Number(1e9 + p));
                Cell::sorted(text, sort)
            }
        },
    }
}
/// What a budget's selector selects: `app=web`; for `{}`, "All Pods" (or
/// "No Pods" in `policy/v1beta1`). None when unset: it selects no Pods.
pub fn pdb_selector(o: &Value) -> Option<String> {
    let selector = o.pointer("/spec/selector").filter(|s| s.is_object())?;
    let text = selector_text(selector);
    Some(if !text.is_empty() {
        text
    } else if o["apiVersion"] == "policy/v1beta1" {
        "No Pods".into()
    } else {
        "All Pods".into()
    })
}
fn pdb(o: &Value) -> Vec<Cell> {
    let status = |key: &str| o["status"][key].as_u64();
    vec![
        budget(o.pointer("/spec/minAvailable")),
        budget(o.pointer("/spec/maxUnavailable")),
        status("disruptionsAllowed")
            .map_or_else(Cell::missing, |n| Cell::number(n.to_string(), n as f64)),
        match (status("currentHealthy"), status("desiredHealthy")) {
            (Some(c), Some(d)) => ratio_cell(c, d),
            _ => Cell::missing(),
        },
        match pdb_selector(o) {
            Some(text) if text == "All Pods" => {
                Cell::sorted(text, Some(SortKey::Text(String::new())))
            }
            Some(text) => Cell::text(text),
            None => Cell::missing(),
        },
    ]
}

/// One quota resource: used against hard, with the share used when both
/// are quantities (hard from status, else spec).
#[derive(Clone, Debug, PartialEq)]
pub struct QuotaUse {
    pub resource: String,
    pub used: Option<String>,
    pub hard: Option<String>,
    pub ratio: Option<f64>,
}
/// Every resource a quota limits, the most used first, then by name.
pub fn quota_usage(o: &Value) -> Vec<QuotaUse> {
    let hard = o["status"]["hard"]
        .as_object()
        .filter(|m| !m.is_empty())
        .or_else(|| o["spec"]["hard"].as_object());
    let mut rows: Vec<QuotaUse> = hard
        .into_iter()
        .flatten()
        .take(128)
        .map(|(resource, hard)| {
            let used = scalar(&o["status"]["used"][resource]);
            let hard = scalar(hard);
            let ratio = match (
                used.as_deref().and_then(quantity),
                hard.as_deref().and_then(quantity),
            ) {
                (Some(u), Some(h)) if h > 0. => Some(u / h),
                (Some(u), Some(_)) if u > 0. => Some(f64::INFINITY),
                _ => None,
            };
            QuotaUse {
                resource: resource.clone(),
                used,
                hard,
                ratio,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.ratio
            .unwrap_or(-1.)
            .total_cmp(&a.ratio.unwrap_or(-1.))
            .then_with(|| a.resource.cmp(&b.resource))
    });
    rows
}
/// "80%", ">999%" for a hard limit of zero that is used.
pub fn percent(ratio: f64) -> String {
    if ratio.is_finite() && ratio < 10. {
        format!("{}%", (ratio * 100.).round())
    } else {
        ">999%".into()
    }
}
/// `requests.cpu 3200m/4 · 80%`.
pub(crate) fn quota_line(row: &QuotaUse) -> String {
    let mut text = format!(
        "{} {}/{}",
        row.resource,
        row.used.as_deref().unwrap_or("?"),
        row.hard.as_deref().unwrap_or("?")
    );
    if let Some(ratio) = row.ratio {
        text.push_str(&format!(" · {}", percent(ratio)));
    }
    text
}
/// Scopes, else the scope selector's expressions.
pub fn quota_scope(o: &Value) -> Option<String> {
    let scopes: Vec<String> = array(o, "/spec/scopes")
        .iter()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect();
    let selector: Vec<String> = array(o, "/spec/scopeSelector/matchExpressions")
        .iter()
        .map(|e| {
            let name = e["scopeName"].as_str().unwrap_or("?");
            let operator = e["operator"].as_str().unwrap_or("?");
            let values: Vec<String> = array(e, "/values").iter().filter_map(scalar).collect();
            if values.is_empty() {
                format!("{name} {}", operator.to_lowercase())
            } else {
                format!("{name} {} ({})", operator.to_lowercase(), values.join(", "))
            }
        })
        .collect();
    let all: Vec<String> = scopes.into_iter().chain(selector).collect();
    (!all.is_empty()).then(|| list(all, 4))
}

pub(crate) static RESOURCE_QUOTA: Kind = Kind {
    columns: &[
        column("usage", "Usage", 220., 1, true),
        end("resources", "Resources", 88., 3),
        column("scope", "Scope", 140., 2, false),
    ],
    cells: resource_quota,
};
/// The share of a quota at which a resource reads as nearly exhausted.
pub const QUOTA_NEAR_LIMIT: f64 = 0.9;
/// A share at or over its hard limit is danger; from [`QUOTA_NEAR_LIMIT`], a
/// warning.
pub fn quota_tone(ratio: f64) -> Option<CellTone> {
    if ratio >= 1. {
        Some(CellTone::Danger)
    } else if ratio >= QUOTA_NEAR_LIMIT {
        Some(CellTone::Warning)
    } else {
        None
    }
}
fn resource_quota(o: &Value) -> Vec<Cell> {
    let rows = quota_usage(o);
    vec![
        rows.first()
            .filter(|r| r.used.is_some())
            .map_or_else(Cell::missing, |r| {
                Cell::sorted(quota_line(r), r.ratio.map(SortKey::Number))
                    .toned(r.ratio.and_then(quota_tone))
            }),
        if rows.is_empty() {
            Cell::missing()
        } else {
            Cell::number(rows.len().to_string(), rows.len() as f64)
        },
        quota_scope(o).map_or_else(Cell::missing, Cell::text),
    ]
}

/// `Container`, `Pod`, `PVC` for PersistentVolumeClaim.
pub(crate) fn limit_type(item: &Value) -> &str {
    match item["type"].as_str() {
        Some("PersistentVolumeClaim") => "PVC",
        Some(t) if !t.is_empty() => t,
        _ => "?",
    }
}
/// `cpu 500m`, `memory 512Mi` from one limit map.
fn resources(map: &Value) -> Vec<String> {
    map.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| scalar(v).map(|v| format!("{k} {v}")))
        .collect()
}

pub(crate) static LIMIT_RANGE: Kind = Kind {
    columns: &[
        column("limit-types", "Types", 150., 1, false),
        column("default-limits", "Default limits", 200., 2, true),
        column("max-limits", "Max", 180., 3, true),
    ],
    cells: limit_range,
};
fn limit_range(o: &Value) -> Vec<Cell> {
    let items = array(o, "/spec/limits");
    let mut types: Vec<String> = Vec::new();
    for item in items {
        let t = limit_type(item).to_owned();
        if !types.contains(&t) {
            types.push(t);
        }
    }
    let defaults = items
        .iter()
        .find(|i| i["type"] == "Container")
        .map(|i| resources(&i["default"]))
        .unwrap_or_default();
    let mut max: Vec<String> = Vec::new();
    for item in items {
        for entry in resources(&item["max"]) {
            let name = entry.split(' ').next().unwrap_or_default().to_owned();
            if !max.iter().any(|m| m.split(' ').next() == Some(&name)) {
                max.push(entry);
            }
        }
    }
    let text = |items: Vec<String>| {
        if items.is_empty() {
            Cell::missing()
        } else {
            Cell::text(list(items, 4))
        }
    };
    vec![text(types), text(defaults), text(max)]
}

#[cfg(test)]
mod tests {
    use super::super::{MISSING, compare, sort_key};
    use super::*;
    fn texts(kind: &Kind, o: Value) -> Vec<String> {
        let cells = (kind.cells)(&o);
        assert_eq!(cells.len(), kind.columns.len());
        cells.into_iter().map(|c| c.text).collect()
    }
    fn listed(o: Value) -> Value {
        crate::dynamic::redact_listed(o)
    }
    #[test]
    fn config_maps_count_keys_and_bytes_from_the_list_summary_without_values() {
        let o = json!({"apiVersion":"v1","kind":"ConfigMap","data":{"a.conf":"x".repeat(2000),"b":"yz"},"binaryData":{"bin":"AP8B"},"immutable":true});
        let row = listed(o.clone());
        assert!(row.get("data").is_none() && row.get("binaryData").is_none());
        assert_eq!(row[DATA_SUMMARY], json!({"keys":3,"bytes":2005}));
        assert!(!row.to_string().contains("a.conf"), "no key names");
        assert_eq!(texts(&CONFIG_MAP, row), ["3", "2 KiB", "Yes"]);
        assert_eq!(
            texts(&CONFIG_MAP, o),
            ["3", "2 KiB", "Yes"],
            "raw objects too"
        );
        let empty = listed(json!({"apiVersion":"v1","kind":"ConfigMap"}));
        assert_eq!(texts(&CONFIG_MAP, empty), ["0", "0 B", "No"]);
        assert_eq!(
            texts(&CONFIG_MAP, json!({"kind":"ConfigMap"})),
            [MISSING, MISSING, "No"],
            "an unsummarized, redacted object never claims zero keys"
        );
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(3 * 1024 * 1024), "3 MiB");
    }
    #[test]
    fn secrets_show_short_type_and_key_count_never_values_or_sizes() {
        let o = json!({"apiVersion":"v1","kind":"Secret","type":"kubernetes.io/tls","data":{"tls.crt":"Y2VydA==","tls.key":"a2V5"}});
        let row = listed(o);
        assert_eq!(row[DATA_SUMMARY], json!({"keys":2}));
        assert!(!row.to_string().contains("Y2VydA"));
        assert_eq!(texts(&SECRET, row), ["tls", "2", "No"]);
        let opaque = listed(json!({"apiVersion":"v1","kind":"Secret","immutable":true}));
        assert_eq!(texts(&SECRET, opaque), ["Opaque", "0", "Yes"]);
        let helm = json!({"apiVersion":"v1","kind":"Secret","type":"helm.sh/release.v1"});
        assert_eq!(texts(&SECRET, helm)[0], "helm.sh/release.v1");
        let foreign = json!({"apiVersion":"example.io/v1","kind":"Secret","data":{"a":"b"}});
        let mut summarized = foreign.clone();
        summarize_data(&mut summarized);
        assert_eq!(summarized, foreign, "only core Secrets and ConfigMaps");
    }
    #[test]
    fn hpa_pairs_metrics_by_identity_and_reads_like_kubectl() {
        let o = json!({"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler",
            "spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"web"},"minReplicas":2,"maxReplicas":10,
                "metrics":[{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":70}}},
                           {"type":"Resource","resource":{"name":"memory","target":{"type":"AverageValue","averageValue":"256Mi"}}},
                           {"type":"External","external":{"metric":{"name":"queue","selector":{"matchLabels":{"queue":"a"}}},"target":{"type":"Value","value":"10"}}}]},
            "status":{"currentReplicas":3,"desiredReplicas":5,
                "currentMetrics":[{"type":"Resource","resource":{"name":"memory","current":{"averageValue":"128Mi"}}},
                                  {"type":"Resource","resource":{"name":"cpu","current":{"averageUtilization":91,"averageValue":"910m"}}},
                                  {"type":"External","external":{"metric":{"name":"queue","selector":{"matchLabels":{"queue":"b"}}},"current":{"value":"9"}}}]}});
        assert_eq!(
            texts(&HPA, o.clone()),
            [
                "Deployment/web",
                "cpu 91%/70%, memory 128Mi/256Mi +1",
                "3→5 · 2–10"
            ]
        );
        let metrics = hpa_metrics(&o);
        assert_eq!(
            metrics.len(),
            4,
            "the unmatched queue=b reading is kept apart"
        );
        assert_eq!(metrics[2].current, None);
        assert_eq!(metrics[2].source, "External · queue=a");
        assert_eq!(metrics[3].target, None);
        assert_eq!(metrics[3].current.as_deref(), Some("9"));
        assert_eq!(
            metrics[0].status.as_deref(),
            Some("/status/currentMetrics/1")
        );
        // Sorted by the metric closest to (or past) its target.
        let calm = json!({"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","spec":{"metrics":[{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":80}}}]},"status":{"currentMetrics":[{"type":"Resource","resource":{"name":"cpu","current":{"averageUtilization":40}}}]}});
        assert_eq!(
            compare(&sort_key(&calm, "metrics"), &sort_key(&o, "metrics"), false),
            std::cmp::Ordering::Less
        );
        let bare = json!({"spec":{"scaleTargetRef":{"kind":"StatefulSet","name":"db"},"maxReplicas":3,"metrics":[{"type":"Pods","pods":{"metric":{"name":"rps"},"target":{"type":"AverageValue","averageValue":"1k"}}}]}});
        assert_eq!(texts(&HPA, bare), ["StatefulSet/db", "rps ?/1k", "1–3"]);
        assert_eq!(texts(&HPA, json!({})), [MISSING, MISSING, "1–?"]);
    }
    #[test]
    fn hpa_v1_reads_cpu_and_duplicates_stay_unavailable() {
        let v1 = json!({"apiVersion":"autoscaling/v1","spec":{"scaleTargetRef":{"kind":"Deployment","name":"api"},"maxReplicas":4,"targetCPUUtilizationPercentage":60},"status":{"currentReplicas":1,"desiredReplicas":1,"currentCPUUtilizationPercentage":0}});
        assert_eq!(texts(&HPA, v1), ["Deployment/api", "cpu 0%/60%", "1 · 1–4"]);
        let twice = json!({"spec":{"metrics":[{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":50}}}]},"status":{"currentMetrics":[{"type":"Resource","resource":{"name":"cpu","current":{"averageUtilization":10}}},{"type":"Resource","resource":{"name":"cpu","current":{"averageUtilization":90}}}]}});
        let metrics = hpa_metrics(&twice);
        assert!(metrics[0].ambiguous && metrics[0].current.is_none());
        assert_eq!(metrics.len(), 1);
    }
    #[test]
    fn pdb_columns_read_budget_allowance_health_and_selector() {
        let o = json!({"apiVersion":"policy/v1","kind":"PodDisruptionBudget","spec":{"minAvailable":2,"selector":{"matchLabels":{"app":"web"}}},"status":{"disruptionsAllowed":0,"currentHealthy":2,"desiredHealthy":2,"expectedPods":2}});
        assert_eq!(texts(&PDB, o), ["2", MISSING, "0", "2/2", "app=web"]);
        let percent = json!({"spec":{"maxUnavailable":"25%","selector":{}},"status":{"disruptionsAllowed":1,"currentHealthy":3,"desiredHealthy":4}});
        assert_eq!(
            texts(&PDB, percent.clone()),
            [MISSING, "25%", "1", "3/4", "All Pods"]
        );
        assert_eq!(
            texts(&PDB, json!({"spec":{}}))[2..],
            [MISSING, MISSING, MISSING]
        );
        let legacy = json!({"apiVersion":"policy/v1beta1","spec":{"selector":{}}});
        assert_eq!(texts(&PDB, legacy)[4], "No Pods");
        let pdb = |v: Value| json!({"apiVersion":"policy/v1","kind":"PodDisruptionBudget","spec":{"maxUnavailable":v}});
        assert_eq!(
            compare(
                &sort_key(&pdb(json!(3)), "max-unavailable"),
                &sort_key(&pdb(json!("10%")), "max-unavailable"),
                false
            ),
            std::cmp::Ordering::Less,
            "absolute numbers before percentages"
        );
    }
    #[test]
    fn quota_names_the_most_used_resource_and_its_scope() {
        let o = json!({"apiVersion":"v1","kind":"ResourceQuota","spec":{"hard":{"pods":"12"},"scopes":["NotTerminating"]},"status":{"hard":{"requests.cpu":"4","requests.memory":"1Gi","pods":"12","count/jobs.batch":"0"},"used":{"requests.cpu":"3200m","requests.memory":"512Mi","pods":"3","count/jobs.batch":"0"}}});
        assert_eq!(
            texts(&RESOURCE_QUOTA, o.clone()),
            ["requests.cpu 3200m/4 · 80%", "4", "NotTerminating"]
        );
        let rows = quota_usage(&o);
        assert_eq!(
            rows.iter().map(|r| r.resource.as_str()).collect::<Vec<_>>(),
            [
                "requests.cpu",
                "requests.memory",
                "pods",
                "count/jobs.batch"
            ]
        );
        assert_eq!(
            rows[3].ratio, None,
            "a zero hard limit unused is not a share"
        );
        let pending = json!({"spec":{"hard":{"pods":"10"},"scopeSelector":{"matchExpressions":[{"scopeName":"PriorityClass","operator":"In","values":["high"]}]}}});
        assert_eq!(
            texts(&RESOURCE_QUOTA, pending),
            [MISSING, "1", "PriorityClass in (high)"]
        );
        let over = json!({"status":{"hard":{"pods":"0"},"used":{"pods":"2"}}});
        assert_eq!(texts(&RESOURCE_QUOTA, over)[0], "pods 2/0 · >999%");
        assert_eq!(
            texts(&RESOURCE_QUOTA, json!({})),
            [MISSING, MISSING, MISSING]
        );
    }
    #[test]
    fn quota_usage_warns_from_ninety_percent_and_is_danger_at_the_limit() {
        let usage = |used: &str, hard: &str| {
            let o = json!({"status":{"hard":{"pods":hard},"used":{"pods":used}}});
            let cell = (RESOURCE_QUOTA.cells)(&o).remove(0);
            (cell.text, cell.tone)
        };
        assert_eq!(usage("8", "10"), ("pods 8/10 · 80%".into(), None));
        assert_eq!(
            usage("9", "10"),
            ("pods 9/10 · 90%".into(), Some(CellTone::Warning))
        );
        assert_eq!(
            usage("10", "10"),
            ("pods 10/10 · 100%".into(), Some(CellTone::Danger))
        );
        assert_eq!(
            usage("12", "10"),
            ("pods 12/10 · 120%".into(), Some(CellTone::Danger))
        );
        assert_eq!(usage("2", "0").1, Some(CellTone::Danger), "used past zero");
        // Nothing used of a zero limit, or a share that is not a quantity.
        assert_eq!(usage("0", "0").1, None);
        assert_eq!(usage("x", "10").1, None);
        let pending = json!({"spec":{"hard":{"pods":"10"}}});
        assert!(
            (RESOURCE_QUOTA.cells)(&pending)
                .iter()
                .all(|c| c.tone.is_none())
        );
    }
    #[test]
    fn limit_ranges_summarize_types_defaults_and_maximums() {
        let o = json!({"spec":{"limits":[
            {"type":"Container","default":{"cpu":"500m","memory":"512Mi"},"defaultRequest":{"cpu":"100m"},"max":{"cpu":"2"}},
            {"type":"Pod","max":{"cpu":"4","memory":"2Gi"}},
            {"type":"PersistentVolumeClaim","max":{"storage":"10Gi"}}]}});
        assert_eq!(
            texts(&LIMIT_RANGE, o),
            [
                "Container, Pod, PVC",
                "cpu 500m, memory 512Mi",
                "cpu 2, memory 2Gi, storage 10Gi"
            ]
        );
        assert_eq!(texts(&LIMIT_RANGE, json!({})), [MISSING, MISSING, MISSING]);
    }
}
