//! ConfigMaps, Secrets, HorizontalPodAutoscalers, PodDisruptionBudgets,
//! ResourceQuotas and LimitRanges: summary facts, then their tables. The list
//! columns share their readings (`kithscope_kube::columns::configuration`).
//! Data keys come from the payload-free inventory ([`data_keys`]); values stay
//! in the Data section's explicit reveal.
use super::networking::{Cell, table};
use super::*;
use kithscope_kube::columns::{MISSING, configuration as list};
use kithscope_kube::dynamic::{DataKey, data_key_inventory};

/// The kinds this module owns; their generic fact list and tables are skipped.
pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "ConfigMap"
            | "Secret"
            | "HorizontalPodAutoscaler"
            | "PodDisruptionBudget"
            | "ResourceQuota"
            | "LimitRange"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    match kind {
        "ConfigMap" | "Secret" => data(b, o, kind),
        "HorizontalPodAutoscaler" => hpa(b, o),
        "PodDisruptionBudget" => pdb(b, o),
        "ResourceQuota" => quota(b, o),
        "LimitRange" => limit_range(b, o),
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
fn number(o: &Value, path: &str) -> Option<String> {
    o.pointer(path)
        .and_then(Value::as_u64)
        .map(|n| n.to_string())
}
/// A string or number as written; None when absent.
fn written(o: &Value, path: &str) -> Option<String> {
    match o.pointer(path)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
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
fn summary(title: &str) -> DetailSection {
    DetailSection {
        title: title.into(),
        ..Default::default()
    }
}

/// The ConfigMap/Secret summary section and the path of its key count, which
/// [`data_keys`] fills from the inventory once the page has it.
const SUMMARY: &str = "Configuration";
const KEYS_PATH: &str = "(key inventory)";
const SIZE_PATH: &str = "(key inventory) bytes";
/// Field ids for inventory facts and rows, apart from the builder's and
/// the volume layout's.
const INVENTORY_IDS: u32 = 4096;

fn data(b: &mut Builder, o: &Value, kind: &str) {
    let mut s = summary(SUMMARY);
    if kind == "Secret" {
        fact(
            b,
            &mut s,
            "Type",
            "/type",
            Some(string(o, "/type").unwrap_or("Opaque").into()),
            "",
            0,
        );
    }
    // Filled from the key inventory (`data_keys`).
    fact(b, &mut s, "Keys", KEYS_PATH, Some(MISSING.into()), "", 0);
    if kind == "ConfigMap" {
        fact(b, &mut s, "Size", SIZE_PATH, Some(MISSING.into()), "", 0);
    }
    fact(
        b,
        &mut s,
        "Immutable",
        "/immutable",
        Some(if o["immutable"] == true { "Yes" } else { "No" }.into()),
        "",
        0,
    );
    finish(b, s);
    // A projection of a document that still holds its data (an explicit
    // reveal, or a test) reads its keys the same way; values never enter.
    let keys = data_key_inventory(o);
    if !keys.is_empty() {
        data_keys(&mut b.model, &keys);
    }
}
/// A ConfigMap's or Secret's keys from the payload-free inventory: the count
/// (and a ConfigMap's size) in the summary, then the Keys table (name, size,
/// and its field when not `data`). No-op for other kinds' pages.
pub(super) fn data_keys(model: &mut DetailModel, keys: &[DataKey]) {
    let summary =
        |s: &DetailSection| s.title == SUMMARY && s.fields.iter().any(|f| f.path == KEYS_PATH);
    if !model.sections.iter().any(summary) {
        return;
    }
    model.sections.retain(|s| s.title != "Keys");
    let Some(at) = model.sections.iter().position(summary) else {
        return;
    };
    let total: Option<usize> = keys.iter().map(|k| k.bytes).sum();
    for field in &mut model.sections[at].fields {
        if field.path == KEYS_PATH {
            field.value = if keys.len() >= 128 {
                "128+".into()
            } else {
                keys.len().to_string()
            };
        } else if field.path == SIZE_PATH {
            field.value = total.map_or_else(|| MISSING.into(), |n| list::bytes(n as u64));
        }
    }
    if keys.is_empty() {
        return;
    }
    let sourced = keys.iter().any(|k| k.source != "data");
    let mut columns = vec!["Key", "Size"];
    if sourced {
        columns.push("Field");
    }
    let available =
        MAX_FIELDS.saturating_sub(model.sections.iter().map(DetailSection::cell_count).sum());
    let shown = (available / columns.len()).min(keys.len());
    model.limited |= shown < keys.len() || keys.len() >= 128;
    let mut id = INVENTORY_IDS;
    let mut next = |name: &str, value: String, path: String| {
        id += 1;
        DetailField {
            id,
            name: name.into(),
            value: text(&value),
            path: text(&path),
            ..Default::default()
        }
    };
    let rows = keys
        .iter()
        .take(shown)
        .map(|key| {
            let path = key.path();
            let mut cells = vec![
                next("Key", key.name.clone(), path.clone()),
                next(
                    "Size",
                    key.bytes
                        .map_or_else(|| MISSING.into(), |n| list::bytes(n as u64)),
                    path.clone(),
                ),
            ];
            if sourced {
                cells.push(next("Field", key.source.clone(), path));
            }
            DetailRow { cells }
        })
        .collect();
    model.sections.insert(
        at + 1,
        DetailSection {
            title: "Keys".into(),
            columns: columns.into_iter().map(String::from).collect(),
            rows,
            ..Default::default()
        },
    );
}

fn hpa(b: &mut Builder, o: &Value) {
    let mut s = summary("Scaling");
    let namespace = string(o, "/metadata/namespace");
    let link = match (
        string(o, "/spec/scaleTargetRef/kind"),
        string(o, "/spec/scaleTargetRef/name"),
    ) {
        (Some(kind), Some(name)) => b.model.link(
            string(o, "/spec/scaleTargetRef/apiVersion").unwrap_or("apps/v1"),
            kind,
            namespace,
            name,
            None,
        ),
        _ => 0,
    };
    fact(
        b,
        &mut s,
        "Target",
        "/spec/scaleTargetRef",
        Some(list::scale_target(o).unwrap_or_else(|| MISSING.into())),
        "",
        link,
    );
    let current = number(o, "/status/currentReplicas");
    let desired = number(o, "/status/desiredReplicas");
    fact(
        b,
        &mut s,
        "Replicas",
        "/status/currentReplicas",
        Some(match (&current, &desired) {
            (Some(c), Some(d)) if c != d => format!("{c} → {d}"),
            (Some(c), _) => c.clone(),
            (None, _) => MISSING.into(),
        }),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Min replicas",
        "/spec/minReplicas",
        Some(list::min_replicas(o).to_string()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Max replicas",
        "/spec/maxReplicas",
        Some(number(o, "/spec/maxReplicas").unwrap_or_else(|| MISSING.into())),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Last scaled",
        "/status/lastScaleTime",
        string(o, "/status/lastScaleTime").map(str::to_owned),
        "",
        0,
    );
    finish(b, s);
    let metrics = list::hpa_metrics(o);
    b.model.limited |=
        array_len(o, "/spec/metrics") > 32 || array_len(o, "/status/currentMetrics") > 32;
    table(
        b,
        "Metrics",
        &["Metric", "Current", "Target"],
        metrics.iter().map(|m| {
            let spec = m.spec.clone().unwrap_or_else(|| "/spec/metrics".into());
            let status = m
                .status
                .clone()
                .unwrap_or_else(|| "/status/currentMetrics".into());
            let name = if m.source == "Resource" || m.source.is_empty() {
                m.name.clone()
            } else {
                format!("{} · {}", m.name, m.source)
            };
            vec![
                cell(name, &spec),
                cell(
                    if m.ambiguous {
                        "Several readings".into()
                    } else {
                        m.current.clone().unwrap_or_else(|| MISSING.into())
                    },
                    status,
                ),
                cell(m.target.as_deref().unwrap_or(MISSING), &spec),
            ]
        }),
    );
    let behavior = &o["spec"]["behavior"];
    if behavior.is_object() {
        table(
            b,
            "Behavior",
            &["Direction", "Stabilization", "Policies"],
            [("Scale up", "scaleUp"), ("Scale down", "scaleDown")]
                .into_iter()
                .filter(|(_, key)| behavior[*key].is_object())
                .map(|(direction, key)| {
                    let rules = &behavior[key];
                    let at = format!("/spec/behavior/{key}");
                    let policies: Vec<String> = rules["policies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(8)
                        .map(|p| {
                            let value = p["value"].as_u64().map_or("?".into(), |n| n.to_string());
                            format!(
                                "{} {value}{} per {}s",
                                p["type"].as_str().unwrap_or("?"),
                                if p["type"] == "Percent" { "%" } else { "" },
                                p["periodSeconds"].as_u64().unwrap_or(0)
                            )
                        })
                        .collect();
                    vec![
                        cell(direction, &at),
                        cell(
                            rules["stabilizationWindowSeconds"]
                                .as_u64()
                                .map_or_else(|| MISSING.into(), |n| format!("{n}s")),
                            format!("{at}/stabilizationWindowSeconds"),
                        ),
                        // "Min: Percent 50% per 60s, Pods 4 per 15s".
                        cell(
                            match (string(rules, "/selectPolicy"), policies.is_empty()) {
                                (Some("Disabled"), _) => "Disabled".into(),
                                (_, true) => MISSING.into(),
                                (Some(select), false) => {
                                    format!("{select}: {}", policies.join(", "))
                                }
                                (None, false) => policies.join(", "),
                            },
                            format!("{at}/policies"),
                        ),
                    ]
                }),
        );
    }
}
fn array_len(o: &Value, path: &str) -> usize {
    o.pointer(path)
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn pdb(b: &mut Builder, o: &Value) {
    let mut s = summary("Budget");
    let min = written(o, "/spec/minAvailable");
    let max = written(o, "/spec/maxUnavailable");
    if min.is_none() && max.is_none() {
        fact(
            b,
            &mut s,
            "Min available",
            "/spec/minAvailable",
            Some(MISSING.into()),
            "",
            0,
        );
    }
    fact(b, &mut s, "Min available", "/spec/minAvailable", min, "", 0);
    fact(
        b,
        &mut s,
        "Max unavailable",
        "/spec/maxUnavailable",
        max,
        "",
        0,
    );
    let status = |key: &str| o["status"][key].as_u64();
    let expected = status("expectedPods");
    fact(
        b,
        &mut s,
        "Allowed disruptions",
        "/status/disruptionsAllowed",
        Some(status("disruptionsAllowed").map_or_else(|| MISSING.into(), |n| n.to_string())),
        if status("disruptionsAllowed") == Some(0) && expected.is_some_and(|n| n > 0) {
            "warning"
        } else {
            ""
        },
        0,
    );
    let (current, desired) = (status("currentHealthy"), status("desiredHealthy"));
    fact(
        b,
        &mut s,
        "Healthy",
        "/status/currentHealthy",
        Some(match (current, desired) {
            (Some(c), Some(d)) => format!("{c} of {d}"),
            (Some(c), None) => c.to_string(),
            _ => MISSING.into(),
        }),
        if current.zip(desired).is_some_and(|(c, d)| c < d) {
            "warning"
        } else {
            ""
        },
        0,
    );
    fact(
        b,
        &mut s,
        "Expected Pods",
        "/status/expectedPods",
        Some(expected.map_or_else(|| MISSING.into(), |n| n.to_string())),
        "",
        0,
    );
    let selector = list::pdb_selector(o);
    fact(
        b,
        &mut s,
        "Selector",
        "/spec/selector",
        Some(match selector.as_deref() {
            Some("All Pods") => "All Pods in namespace".into(),
            Some("No Pods") => "No Pods".into(),
            Some(text) => text.replace(", ", "\n"),
            None => MISSING.into(),
        }),
        if selector
            .as_deref()
            .is_some_and(|t| !matches!(t, "All Pods" | "No Pods"))
        {
            LABELS
        } else {
            ""
        },
        0,
    );
    fact(
        b,
        &mut s,
        "Unhealthy Pod eviction",
        "/spec/unhealthyPodEvictionPolicy",
        Some(
            string(o, "/spec/unhealthyPodEvictionPolicy")
                .unwrap_or("IfHealthyBudget")
                .into(),
        ),
        "",
        0,
    );
    let disrupted: Vec<&String> = o["status"]["disruptedPods"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .collect();
    fact(
        b,
        &mut s,
        "Disrupted Pods",
        "/status/disruptedPods",
        (!disrupted.is_empty()).then(|| {
            let mut names = disrupted
                .iter()
                .take(8)
                .map(|n| n.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if disrupted.len() > 8 {
                names.push_str(&format!(" +{}", disrupted.len() - 8));
            }
            names
        }),
        "",
        0,
    );
    finish(b, s);
}

/// The share at which a quota resource reads as nearly exhausted: the
/// list's, so the Usage cell and the detail warning agree.
const NEAR_LIMIT: f64 = kithscope_kube::columns::configuration::QUOTA_NEAR_LIMIT;
fn quota(b: &mut Builder, o: &Value) {
    let rows = list::quota_usage(o);
    let mut s = summary("Quota");
    let near: Vec<&str> = rows
        .iter()
        .filter(|r| r.ratio.is_some_and(|r| r >= NEAR_LIMIT))
        .map(|r| r.resource.as_str())
        .collect();
    fact(
        b,
        &mut s,
        "Near or at limit",
        "/status/used",
        (!near.is_empty()).then(|| near.join(", ")),
        "warning",
        0,
    );
    let scopes: Vec<&str> = o["spec"]["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    fact(
        b,
        &mut s,
        "Scopes",
        "/spec/scopes",
        (!scopes.is_empty()).then(|| scopes.join(", ")),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Scope selector",
        "/spec/scopeSelector",
        o.pointer("/spec/scopeSelector/matchExpressions")
            .is_some()
            .then(|| {
                let without_scopes =
                    serde_json::json!({"spec":{"scopeSelector":o["spec"]["scopeSelector"]}});
                list::quota_scope(&without_scopes).unwrap_or_else(|| MISSING.into())
            }),
        "",
        0,
    );
    finish(b, s);
    let hard_root = if o["status"]["hard"]
        .as_object()
        .is_some_and(|m| !m.is_empty())
    {
        "/status/hard"
    } else {
        "/spec/hard"
    };
    // Used and % used read like the list's Usage cell: a warning from 90%,
    // danger at or over the limit.
    let tones: Vec<&str> = rows
        .iter()
        .map(|r| cell_tone(r.ratio.and_then(list::quota_tone)))
        .collect();
    let before = b.model.sections.len();
    table(
        b,
        "Usage",
        &["Resource", "Used / hard", "% used"],
        rows.iter().map(|r| {
            let key = r.resource.replace('~', "~0").replace('/', "~1");
            let used = format!("/status/used/{key}");
            let hard = format!("{hard_root}/{key}");
            vec![
                cell(&r.resource, &hard),
                cell(
                    format!(
                        "{} / {}",
                        r.used.as_deref().unwrap_or(MISSING),
                        r.hard.as_deref().unwrap_or(MISSING)
                    ),
                    &used,
                ),
                cell(
                    r.ratio.map_or_else(|| MISSING.into(), list::percent),
                    format!("{used} ÷ {hard}"),
                ),
            ]
        }),
    );
    if b.model.sections.len() > before
        && let Some(section) = b.model.sections.last_mut()
    {
        for (row, tone) in section.rows.iter_mut().zip(tones) {
            for cell in row.cells.iter_mut().skip(1) {
                cell.tone = tone.into();
            }
        }
    }
}

/// One table per limit type: a row per constraint that is set, a column per
/// resource, so a narrow inspector shows every value.
fn limit_range(b: &mut Builder, o: &Value) {
    let items = o["spec"]["limits"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    b.model.limited |= items.len() > 8;
    const CONSTRAINTS: [(&str, &str); 5] = [
        ("min", "Min"),
        ("max", "Max"),
        ("defaultRequest", "Default request"),
        ("default", "Default limit"),
        ("maxLimitRequestRatio", "Max limit/request"),
    ];
    for (i, item) in items.iter().take(8).enumerate() {
        let at = format!("/spec/limits/{i}");
        let resources: Vec<&String> = CONSTRAINTS
            .iter()
            .flat_map(|(f, _)| item[*f].as_object().into_iter().flat_map(|m| m.keys()))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .take(8)
            .collect();
        if resources.is_empty() {
            continue;
        }
        let mut columns = vec!["Constraint"];
        columns.extend(resources.iter().map(|r| r.as_str()));
        let title = match item["type"].as_str() {
            Some("PersistentVolumeClaim") => "PVC limits".to_owned(),
            Some(t) if !t.is_empty() => format!("{t} limits"),
            _ => "Limits".to_owned(),
        };
        let rows = CONSTRAINTS
            .iter()
            .filter(|(field, _)| item[*field].as_object().is_some_and(|m| !m.is_empty()))
            .map(|(field, name)| {
                let mut row = vec![cell(*name, format!("{at}/{field}"))];
                for resource in &resources {
                    let key = resource.replace('~', "~0").replace('/', "~1");
                    let path = format!("{at}/{field}/{key}");
                    row.push(cell(
                        written(o, &path).unwrap_or_else(|| MISSING.into()),
                        path,
                    ));
                }
                row
            })
            .collect::<Vec<_>>();
        table(b, &title, &columns, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn section<'a>(m: &'a DetailModel, title: &str) -> &'a DetailSection {
        m.sections
            .iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| {
                panic!(
                    "{title} in {:?}",
                    m.sections.iter().map(|s| &s.title).collect::<Vec<_>>()
                )
            })
    }
    fn facts(m: &DetailModel, title: &str) -> Vec<(String, String)> {
        section(m, title)
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.value.clone()))
            .collect()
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
    #[test]
    fn config_map_summarizes_keys_and_size_then_lists_keys_without_values() {
        let o = json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"settings","namespace":"n"},"data":{"app.conf":"x".repeat(1536),"mode":"blue"},"binaryData":{"logo":"AP8B"}});
        let m = project(&o);
        assert_eq!(
            facts(&m, "Configuration"),
            pairs(&[("Keys", "3"), ("Size", "1.5 KiB"), ("Immutable", "No")])
        );
        assert_eq!(section(&m, "Keys").columns, ["Key", "Size", "Field"]);
        assert_eq!(
            rows(&m, "Keys"),
            [
                ["app.conf", "1.5 KiB", "data"],
                ["mode", "4 B", "data"],
                ["logo", "3 B", "binaryData"]
            ]
        );
        assert_eq!(&titles(&m)[..2], ["Configuration", "Keys"]);
        assert!(!format!("{m:?}").contains("blue"));
        assert!(m.sections.iter().all(|s| s.note.is_empty()));
        // The page's masked document has no data: the inventory fills it in.
        let masked = json!({"apiVersion":"v1","kind":"ConfigMap","immutable":true});
        let mut m = project(&masked);
        assert_eq!(
            facts(&m, "Configuration"),
            pairs(&[("Keys", MISSING), ("Size", MISSING), ("Immutable", "Yes")])
        );
        inventory(&mut m, &data_key_inventory(&o));
        assert_eq!(
            facts(&m, "Configuration")[..2],
            pairs(&[("Keys", "3"), ("Size", "1.5 KiB")])
        );
        assert_eq!(rows(&m, "Keys").len(), 3);
        let mut empty = project(&masked);
        inventory(&mut empty, &[]);
        assert_eq!(
            facts(&empty, "Configuration")[..2],
            pairs(&[("Keys", "0"), ("Size", "0 B")])
        );
        assert!(!empty.sections.iter().any(|s| s.title == "Keys"));
    }
    #[test]
    fn secret_names_type_and_keys_and_never_carries_a_value() {
        let o = json!({"apiVersion":"v1","kind":"Secret","type":"kubernetes.io/tls","data":{"tls.crt":"Y2VydGlmaWNhdGU=","tls.key":"UFJJVkFURQ=="},"metadata":{"annotations":{"kubectl.kubernetes.io/last-applied-configuration":"PRIVATE"}}});
        let m = project(&o);
        assert_eq!(
            facts(&m, "Configuration"),
            pairs(&[
                ("Type", "kubernetes.io/tls"),
                ("Keys", "2"),
                ("Immutable", "No")
            ])
        );
        assert_eq!(section(&m, "Keys").columns, ["Key", "Size"]);
        assert_eq!(rows(&m, "Keys"), [["tls.crt", "11 B"], ["tls.key", "7 B"]]);
        let printed = format!("{m:?}");
        for secret in ["Y2VydGlmaWNhdGU", "certificate", "UFJJVkFURQ", "PRIVATE"] {
            assert!(!printed.contains(secret), "{secret}");
        }
        assert!(
            !m.sections
                .iter()
                .any(|s| s.title == "Configuration and observations"),
            "no generic leftovers"
        );
    }
    #[test]
    fn hpa_leads_with_target_and_replicas_then_paired_metrics_and_behavior() {
        let o = json!({"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","metadata":{"name":"web","namespace":"shop"},
            "spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"web"},"minReplicas":2,"maxReplicas":10,
                "metrics":[{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":70}}},
                           {"type":"Object","object":{"metric":{"name":"requests"},"describedObject":{"kind":"Ingress","name":"main"},"target":{"type":"Value","value":"10k"}}}],
                "behavior":{"scaleDown":{"stabilizationWindowSeconds":300,"policies":[{"type":"Percent","value":50,"periodSeconds":60}],"selectPolicy":"Min"}}},
            "status":{"currentReplicas":3,"desiredReplicas":5,"lastScaleTime":"2026-11-17T08:00:00Z",
                "currentMetrics":[{"type":"Resource","resource":{"name":"cpu","current":{"averageUtilization":91}}}],
                "conditions":[{"type":"AbleToScale","status":"True"},{"type":"ScalingActive","status":"True"},{"type":"ScalingLimited","status":"False"}]}});
        let m = project(&o);
        assert_eq!(
            facts(&m, "Scaling"),
            pairs(&[
                ("Target", "Deployment/web"),
                ("Replicas", "3 → 5"),
                ("Min replicas", "2"),
                ("Max replicas", "10"),
                ("Last scaled", "2026-11-17T08:00:00Z"),
            ])
        );
        let target = &section(&m, "Scaling").fields[0];
        let link = &m.links[target.link as usize - 1];
        assert_eq!(
            (
                link.api_version.as_str(),
                link.kind.as_str(),
                link.namespace.as_str(),
                link.name.as_str()
            ),
            ("apps/v1", "Deployment", "shop", "web")
        );
        assert_eq!(
            rows(&m, "Metrics"),
            [
                ["cpu", "91%", "70%"],
                ["requests · Ingress main", MISSING, "10k"]
            ]
        );
        assert_eq!(
            rows(&m, "Behavior"),
            [["Scale down", "300s", "Min: Percent 50% per 60s"]]
        );
        assert_eq!(
            &titles(&m)[..4],
            ["Scaling", "Metrics", "Behavior", "Conditions"]
        );
        assert!(m.sections.iter().all(|s| s.note.is_empty()));
        let bare = project(
            &json!({"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","spec":{"maxReplicas":3}}),
        );
        assert_eq!(
            facts(&bare, "Scaling")[..3],
            pairs(&[
                ("Target", MISSING),
                ("Replicas", MISSING),
                ("Min replicas", "1")
            ])
        );
        assert!(
            !bare
                .sections
                .iter()
                .any(|s| s.title == "Metrics" || s.title == "Behavior")
        );
    }
    #[test]
    fn pdb_reads_budget_allowance_health_and_selector() {
        let o = json!({"apiVersion":"policy/v1","kind":"PodDisruptionBudget","metadata":{"namespace":"n"},"spec":{"minAvailable":"50%","selector":{"matchLabels":{"app":"web","tier":"fe"}}},
            "status":{"disruptionsAllowed":0,"currentHealthy":1,"desiredHealthy":2,"expectedPods":3,"disruptedPods":{"web-1":"2026-11-17T08:00:00Z"},
                "conditions":[{"type":"DisruptionAllowed","status":"False","reason":"InsufficientPods"}]}});
        let m = project(&o);
        assert_eq!(
            facts(&m, "Budget"),
            pairs(&[
                ("Min available", "50%"),
                ("Allowed disruptions", "0"),
                ("Healthy", "1 of 2"),
                ("Expected Pods", "3"),
                ("Selector", "app=web\ntier=fe"),
                ("Unhealthy Pod eviction", "IfHealthyBudget"),
                ("Disrupted Pods", "web-1"),
            ])
        );
        let tones: Vec<_> = section(&m, "Budget")
            .fields
            .iter()
            .map(|f| f.tone.as_str())
            .collect();
        assert_eq!(&tones[1..5], ["warning", "warning", "", LABELS]);
        assert_eq!(&titles(&m)[..2], ["Budget", "Conditions"]);
        let all = project(
            &json!({"apiVersion":"policy/v1","kind":"PodDisruptionBudget","spec":{"maxUnavailable":1,"selector":{}}}),
        );
        assert_eq!(
            facts(&all, "Budget"),
            pairs(&[
                ("Max unavailable", "1"),
                ("Allowed disruptions", MISSING),
                ("Healthy", MISSING),
                ("Expected Pods", MISSING),
                ("Selector", "All Pods in namespace"),
                ("Unhealthy Pod eviction", "IfHealthyBudget"),
            ])
        );
        let none = project(
            &json!({"apiVersion":"policy/v1","kind":"PodDisruptionBudget","spec":{"selector":null}}),
        );
        assert!(facts(&none, "Budget").contains(&("Selector".into(), MISSING.into())));
        assert!(facts(&none, "Budget").contains(&("Min available".into(), MISSING.into())));
        let legacy = project(
            &json!({"apiVersion":"policy/v1beta1","kind":"PodDisruptionBudget","spec":{"selector":{}}}),
        );
        assert!(facts(&legacy, "Budget").contains(&("Selector".into(), "No Pods".into())));
    }
    #[test]
    fn quota_lists_used_against_hard_most_used_first_and_warns_near_limit() {
        let o = json!({"apiVersion":"v1","kind":"ResourceQuota","spec":{"hard":{"pods":"12"},"scopes":["NotTerminating"]},
            "status":{"hard":{"requests.cpu":"4","requests.memory":"1Gi","pods":"12","count/jobs.batch":"0"},"used":{"requests.cpu":"3800m","requests.memory":"512Mi","count/jobs.batch":"0"}}});
        let m = project(&o);
        assert_eq!(
            facts(&m, "Quota"),
            pairs(&[
                ("Near or at limit", "requests.cpu"),
                ("Scopes", "NotTerminating")
            ])
        );
        assert_eq!(section(&m, "Quota").fields[0].tone, "warning");
        assert_eq!(
            rows(&m, "Usage"),
            [
                ["requests.cpu", "3800m / 4", "95%"],
                ["requests.memory", "512Mi / 1Gi", "50%"],
                ["count/jobs.batch", "0 / 0", MISSING],
                ["pods", "— / 12", MISSING],
            ]
        );
        let usage = section(&m, "Usage");
        let tones = |m: &DetailModel, row: usize| -> Vec<String> {
            section(m, "Usage").rows[row]
                .cells
                .iter()
                .map(|c| c.tone.clone())
                .collect()
        };
        // Used and % used warn from 90%; the resource name keeps the text colour.
        assert_eq!(tones(&m, 0), ["", "warning", "warning"]);
        assert_eq!(tones(&m, 1), ["", "", ""]);
        assert_eq!(tones(&m, 3), ["", "", ""], "a missing share is never toned");
        // At or over the limit (and a used zero limit) is danger.
        let over = project(
            &json!({"apiVersion":"v1","kind":"ResourceQuota","spec":{"hard":{"pods":"10"}},"status":{"hard":{"pods":"10","services":"0"},"used":{"pods":"12","services":"1"}}}),
        );
        assert_eq!(
            rows(&over, "Usage"),
            [["services", "1 / 0", ">999%"], ["pods", "12 / 10", "120%"]]
        );
        assert_eq!(tones(&over, 0), ["", "danger", "danger"]);
        assert_eq!(tones(&over, 1), ["", "danger", "danger"]);
        assert_eq!(usage.rows[0].cells[1].path, "/status/used/requests.cpu");
        assert_eq!(
            usage.rows[2].cells[0].path,
            "/status/hard/count~1jobs.batch"
        );
        assert_eq!(&titles(&m)[..2], ["Quota", "Usage"]);
        let pending = project(
            &json!({"apiVersion":"v1","kind":"ResourceQuota","spec":{"hard":{"pods":"10"},"scopeSelector":{"matchExpressions":[{"scopeName":"PriorityClass","operator":"In","values":["high"]}]}}}),
        );
        assert_eq!(
            facts(&pending, "Quota"),
            pairs(&[("Scope selector", "PriorityClass in (high)")])
        );
        assert_eq!(rows(&pending, "Usage"), [["pods", "— / 10", MISSING]]);
        assert_eq!(
            section(&pending, "Usage").rows[0].cells[0].path,
            "/spec/hard/pods"
        );
    }
    #[test]
    fn limit_range_is_one_narrow_table_per_type() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"LimitRange","spec":{"limits":[
            {"type":"Container","defaultRequest":{"cpu":"100m"},"default":{"cpu":"1","memory":"512Mi"},"max":{"cpu":"2"},"maxLimitRequestRatio":{"cpu":"10"}},
            {"type":"PersistentVolumeClaim","min":{"storage":"1Gi"},"max":{"storage":"10Gi"}}]}}),
        );
        assert_eq!(
            section(&m, "Container limits").columns,
            ["Constraint", "cpu", "memory"]
        );
        assert_eq!(
            rows(&m, "Container limits"),
            [
                ["Max", "2", MISSING],
                ["Default request", "100m", MISSING],
                ["Default limit", "1", "512Mi"],
                ["Max limit/request", "10", MISSING],
            ]
        );
        assert_eq!(rows(&m, "PVC limits"), [["Min", "1Gi"], ["Max", "10Gi"]]);
        assert_eq!(&titles(&m)[..2], ["Container limits", "PVC limits"]);
        assert!(m.sections.iter().all(|s| s.note.is_empty()));
    }
}
