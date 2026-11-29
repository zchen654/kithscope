//! Readable workload configuration from the captured object; no extra API calls.
use super::{Builder, DetailSection, ENVIRONMENT, HIDDEN_VALUE, PROTECTED, scalar, text};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContainerSummary {
    pub resources: String,
    pub allocations: Vec<(String, String, String)>,
    pub ports: String,
    pub probes: String,
    /// One row per configured probe: name, check kind, target, delay, period, timeout.
    pub probe_rows: Vec<ProbeRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProbeRow {
    pub name: String,
    pub check: String,
    pub target: String,
    pub delay: String,
    pub every: String,
    pub timeout: String,
}
impl ProbeRow {
    /// One line of the tab-separated form the probe tables read.
    pub fn encode(&self) -> String {
        [
            &self.name,
            &self.check,
            &self.target,
            &self.delay,
            &self.every,
            &self.timeout,
        ]
        .map(|s| s.replace(['\t', '\n'], " "))
        .join("\t")
    }
}
pub(crate) fn encode_probes(rows: &[ProbeRow]) -> String {
    rows.iter()
        .map(ProbeRow::encode)
        .collect::<Vec<_>>()
        .join("\n")
}

fn allocations(value: Option<&Value>) -> String {
    let mut result = value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .take(16)
                .map(|(name, value)| format!("{} {}", text(name), scalar(value)))
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Not set".into());
    if let Some(extra) = value
        .and_then(Value::as_object)
        .map(|m| m.len().saturating_sub(16))
        .filter(|n| *n > 0)
    {
        result.push_str(&format!(" · {extra} more resources in YAML"));
    }
    result
}

fn probe(name: &str, value: &Value) -> ProbeRow {
    let (check, target) = if let Some(http) = value.get("httpGet") {
        (
            http["scheme"].as_str().unwrap_or("HTTP").to_string(),
            format!(
                "GET {} → {}",
                http["path"].as_str().unwrap_or("/"),
                scalar(&http["port"])
            ),
        )
    } else if let Some(tcp) = value.get("tcpSocket") {
        ("TCP".into(), format!("→ {}", scalar(&tcp["port"])))
    } else if let Some(grpc) = value.get("grpc") {
        (
            "gRPC".into(),
            format!(
                "→ {}{}",
                scalar(&grpc["port"]),
                grpc["service"]
                    .as_str()
                    .map_or(String::new(), |s| format!(" · {}", text(s)))
            ),
        )
    } else if value.get("exec").is_some() {
        ("Exec".into(), String::new())
    } else {
        ("Not reported".into(), String::new())
    };
    let seconds = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .map_or_else(|| "—".into(), |n| format!("{n}s"))
    };
    ProbeRow {
        name: name.into(),
        check,
        target: text(&target),
        delay: seconds("initialDelaySeconds"),
        every: seconds("periodSeconds"),
        timeout: seconds("timeoutSeconds"),
    }
}

pub(crate) fn summarize(container: &Value) -> ContainerSummary {
    let resources = format!(
        "Requests: {}\nLimits: {}",
        allocations(container.pointer("/resources/requests")),
        allocations(container.pointer("/resources/limits"))
    );
    let mut ports = container["ports"]
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .map(|port| {
            let mut result = format!(
                "{}{} / {}",
                port["name"]
                    .as_str()
                    .map_or(String::new(), |n| format!("{} · ", text(n))),
                scalar(&port["containerPort"]),
                port["protocol"].as_str().unwrap_or("TCP (default)")
            );
            if let Some(host) = port.get("hostPort") {
                result.push_str(&format!(
                    " · host {}:{}",
                    port["hostIP"].as_str().unwrap_or("unspecified IP"),
                    scalar(host)
                ));
            }
            result
        })
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(extra) = container["ports"]
        .as_array()
        .map(|p| p.len().saturating_sub(32))
        .filter(|n| *n > 0)
    {
        ports.push_str(&format!("\n{extra} more ports in YAML"));
    }
    let probe_rows: Vec<ProbeRow> = [
        ("startupProbe", "Startup"),
        ("readinessProbe", "Readiness"),
        ("livenessProbe", "Liveness"),
    ]
    .into_iter()
    .filter_map(|(key, name)| container.get(key).map(|p| probe(name, p)))
    .collect();
    let probes = probe_rows
        .iter()
        .map(|p| {
            let mut line = format!("{} · {}", p.name, p.check);
            if !p.target.is_empty() {
                line.push_str(&format!(" {}", p.target));
            }
            for (label, value) in [
                ("delay", &p.delay),
                ("every", &p.every),
                ("timeout", &p.timeout),
            ] {
                if value != "—" {
                    line.push_str(&format!(" · {label} {value}"));
                }
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    let requests = container
        .pointer("/resources/requests")
        .and_then(Value::as_object);
    let limits = container
        .pointer("/resources/limits")
        .and_then(Value::as_object);
    let names: std::collections::BTreeSet<_> = requests
        .into_iter()
        .chain(limits)
        .flat_map(|map| map.keys())
        .collect();
    let extra_allocations = names.len().saturating_sub(16);
    let mut allocations: Vec<_> = names
        .into_iter()
        .take(16)
        .map(|name| {
            (
                text(name),
                requests
                    .and_then(|m| m.get(name))
                    .map_or_else(|| "Not set".into(), scalar),
                limits
                    .and_then(|m| m.get(name))
                    .map_or_else(|| "Not set".into(), scalar),
            )
        })
        .collect();
    if extra_allocations > 0 {
        allocations.push((
            format!("{extra_allocations} more resources"),
            "See YAML".into(),
            "See YAML".into(),
        ));
    }
    ContainerSummary {
        allocations,
        resources: text(&resources),
        ports: text(&ports),
        probes: if probes.is_empty() {
            "Not configured".into()
        } else {
            text(&probes)
        },
        probe_rows,
    }
}

pub(super) fn add(builder: &mut Builder, object: &Value, kind: &str) {
    let root = match kind {
        "Pod" => "/spec",
        "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job" => "/spec/template/spec",
        "CronJob" => "/spec/jobTemplate/spec/template/spec",
        _ => return,
    };
    let mut environment = DetailSection {
        title: ENVIRONMENT.into(),
        advanced: true,
        ..Default::default()
    };
    let mut mounts = DetailSection {
        title: "Mounts".into(),
        advanced: true,
        ..Default::default()
    };
    for source in ["initContainers", "containers", "ephemeralContainers"] {
        let path = format!("{root}/{source}");
        if let Some(containers) = object.pointer(&path).and_then(Value::as_array) {
            builder.model.limited |= containers.len() > 32;
            for (index, container) in containers.iter().take(32).enumerate() {
                let name = container["name"].as_str().unwrap_or("Unnamed");
                let category = match source {
                    "initContainers" => "init",
                    "ephemeralContainers" => "ephemeral",
                    _ => "app",
                };
                // Summary rows own these paths, so the detail walker does not repeat them.
                for key in ["name", "readinessProbe", "livenessProbe", "startupProbe"] {
                    builder.covered.insert(format!("{path}/{index}/{key}"));
                }
                for key in ["env", "envFrom", "volumeMounts"] {
                    if let Some(items) = container[key].as_array() {
                        builder.model.limited |= items.len() > 32;
                        for (j, item) in items.iter().take(32).enumerate() {
                            // A literal value stays in Rust until the page is
                            // explicitly asked to show values.
                            let literal = (key == "env")
                                .then(|| item.get("value"))
                                .flatten()
                                .map(scalar);
                            let (label, value) = match key {
                                "env" => {
                                    let value = if literal.is_some() {
                                        HIDDEN_VALUE.into()
                                    } else if let Some(reference) =
                                        item.pointer("/valueFrom/secretKeyRef")
                                    {
                                        format!(
                                            "Secret {} / {}",
                                            scalar(&reference["name"]),
                                            scalar(&reference["key"])
                                        )
                                    } else if let Some(reference) =
                                        item.pointer("/valueFrom/configMapKeyRef")
                                    {
                                        format!(
                                            "ConfigMap {} / {}",
                                            scalar(&reference["name"]),
                                            scalar(&reference["key"])
                                        )
                                    } else if let Some(reference) =
                                        item.pointer("/valueFrom/fieldRef/fieldPath")
                                    {
                                        scalar(reference)
                                    } else if let Some(reference) =
                                        item.pointer("/valueFrom/resourceFieldRef/resource")
                                    {
                                        scalar(reference)
                                    } else {
                                        "Source not reported".into()
                                    };
                                    (scalar(&item["name"]), value)
                                }
                                "envFrom" => {
                                    let (kind, reference) =
                                        if let Some(reference) = item.get("secretRef") {
                                            ("Secret", reference)
                                        } else {
                                            ("ConfigMap", &item["configMapRef"])
                                        };
                                    (
                                        format!("All of {kind} {}", scalar(&reference["name"])),
                                        item["prefix"]
                                            .as_str()
                                            .map_or("All keys".into(), |prefix| {
                                                format!("Prefix {prefix}")
                                            }),
                                    )
                                }
                                _ => (
                                    scalar(&item["name"]),
                                    format!(
                                        "{}{}{}",
                                        scalar(&item["mountPath"]),
                                        if item["readOnly"] == true {
                                            " (read-only)"
                                        } else {
                                            ""
                                        },
                                        item["subPath"]
                                            .as_str()
                                            .map_or(String::new(), |p| format!(" · subpath {p}"))
                                    ),
                                ),
                            };
                            let section = if key == "volumeMounts" {
                                &mut mounts
                            } else {
                                &mut environment
                            };
                            let field_path = format!("{path}/{index}/{key}/{j}");
                            builder.push(
                                &mut section.fields,
                                &format!("{name} ({category}) · {label}"),
                                &field_path,
                                text(&value),
                                if literal.is_some() { PROTECTED } else { "" },
                            );
                            if let Some(literal) = literal
                                && let Some(field) =
                                    section.fields.last().filter(|f| f.path == field_path)
                            {
                                builder.protected.push((field.id, literal));
                            }
                        }
                        builder.covered.insert(format!("{path}/{index}/{key}"));
                    }
                }
            }
        }
    }
    if !environment.fields.is_empty() {
        builder.model.sections.push(environment);
    }
    if !mounts.fields.is_empty() {
        builder.model.sections.push(mounts);
    }
    let options: &[(&str, &str)] = match kind {
        // The summary facts (`workload_facts`) carry selectors, strategies,
        // limits and policies; these are the remaining controller settings.
        "Deployment" => &[
            ("Progress deadline", "/spec/progressDeadlineSeconds"),
            ("Revision history limit", "/spec/revisionHistoryLimit"),
            ("Observed generation", "/status/observedGeneration"),
        ],
        "StatefulSet" | "DaemonSet" => &[
            ("Revision history limit", "/spec/revisionHistoryLimit"),
            ("Observed generation", "/status/observedGeneration"),
        ],
        "ReplicaSet" => &[("Observed generation", "/status/observedGeneration")],
        "Job" => &[
            ("Failure policy", "/spec/podFailurePolicy"),
            ("Success policy", "/spec/successPolicy"),
            ("Pod replacement policy", "/spec/podReplacementPolicy"),
            ("Selector", "/spec/selector"),
        ],
        "CronJob" => &[("Job options", "/spec/jobTemplate/spec")],
        _ => &[],
    };
    builder.section("Controller options", "", true, options, object);
}

/// One line for a Deployment strategy: its type and any rolling-update bounds.
pub(super) fn strategy_summary(strategy: &Value) -> String {
    let mut parts = vec![
        strategy["type"]
            .as_str()
            .map_or_else(|| "Type not reported".into(), text),
    ];
    for (key, name) in [
        ("maxSurge", "max surge"),
        ("maxUnavailable", "max unavailable"),
    ] {
        if let Some(value) = strategy.pointer(&format!("/rollingUpdate/{key}"))
            && !value.is_null()
        {
            parts.push(format!("{name} {}", scalar(value)));
        }
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn summaries_keep_units_named_ports_and_probe_handlers_without_commands() {
        let value = summarize(
            &json!({"resources":{"requests":{"cpu":"250m","memory":"128Mi"},"limits":{"memory":"1Gi"}},"ports":[{"name":"http","containerPort":8080}],"readinessProbe":{"httpGet":{"path":"/ready","port":"http"},"periodSeconds":5},"livenessProbe":{"exec":{"command":["sensitive-fixture-command"]}}}),
        );
        assert!(value.resources.contains("cpu 250m"));
        assert!(value.resources.contains("memory 1Gi"));
        assert_eq!(
            value.allocations,
            vec![
                ("cpu".into(), "250m".into(), "Not set".into()),
                ("memory".into(), "128Mi".into(), "1Gi".into())
            ]
        );
        assert!(value.ports.contains("http · 8080 / TCP (default)"));
        assert!(value.probes.contains("HTTP GET /ready → http · every 5s"));
        assert!(
            value
                .probe_rows
                .iter()
                .any(|p| p.check == "Exec" && p.target.is_empty())
        );
        assert!(!format!("{value:?}").contains("sensitive-fixture-command"));
    }
}
