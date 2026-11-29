//! Usage history from a Prometheus the cluster already runs: found through the
//! API service proxy with read-only Service lists, queried with cadvisor
//! expressions whose names are escaped, and bounded series. Nothing is
//! installed and no endpoint outside the cluster's API is contacted.
use super::*;
use crate::metrics::{HistoricalMetrics, MetricState, Prometheus, PrometheusRange};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// Services that commonly front Prometheus, in the order they are preferred.
pub(crate) const SERVICE_NAMES: [&str; 5] = [
    "prometheus-operated",
    "prometheus-server",
    "kube-prometheus-stack-prometheus",
    "prometheus-k8s",
    "prometheus",
];
/// Namespaces those Services commonly live in, in the order they are read.
pub(crate) const NAMESPACES: [&str; 5] = [
    "monitoring",
    "prometheus",
    "kube-prometheus",
    "observability",
    "default",
];
/// A workload's history covers at most this many Pods.
pub(crate) const MAX_PODS: usize = 200;
/// A series keeps at most this many samples.
pub(crate) const MAX_SAMPLES: usize = 2000;
/// Candidates tried before giving up on a connection.
const MAX_PROBES: usize = 4;
/// Longest expression sent; a longer one (very many Pods) has no history.
pub(crate) const MAX_EXPRESSION: usize = 16 * 1024;

/// The contents of a PromQL double-quoted string literal for `value`.
pub(crate) fn promql_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// An RE2 pattern matching exactly one of `values` (each literal), ready for
/// a PromQL string literal after [`promql_string`].
pub(crate) fn promql_alternation<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    values
        .into_iter()
        .map(|value| {
            let mut out = String::with_capacity(value.len());
            for c in value.chars() {
                if "\\.+*?()|[]{}^$".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// Whose usage a history plots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Pod {
        namespace: String,
        name: String,
    },
    /// A workload: the Pods its selector currently matches.
    Pods {
        namespace: String,
        names: Vec<String>,
    },
    Node {
        name: String,
    },
}
impl Subject {
    /// The CPU (cores) and memory (bytes) expressions.
    pub fn expressions(&self) -> (String, String) {
        let containers = r#"container!="",container!="POD""#;
        let pods = match self {
            Subject::Pod { namespace, name } => format!(
                r#"namespace="{}",pod="{}",{containers}"#,
                promql_string(namespace),
                promql_string(name)
            ),
            Subject::Pods { namespace, names } => format!(
                r#"namespace="{}",pod=~"{}",{containers}"#,
                promql_string(namespace),
                promql_string(&promql_alternation(names.iter().map(String::as_str)))
            ),
            Subject::Node { name } => format!(r#"node="{}",container!="""#, promql_string(name)),
        };
        (
            format!("sum(rate(container_cpu_usage_seconds_total{{{pods}}}[5m]))"),
            format!("sum(container_memory_working_set_bytes{{{pods}}})"),
        )
    }
}

/// What an inspected resource's history plots, and its limits (cores, bytes)
/// when every Pod has one.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryPlan {
    pub subject: Subject,
    pub cpu_limit: Option<f64>,
    pub memory_limit: Option<f64>,
}

/// The inspected original: its API root (`/api/v1`, `/apis/apps/v1`), plural,
/// namespace, name and UID.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HistoryTarget {
    pub api: String,
    pub plural: String,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: String,
}
impl HistoryTarget {
    fn path(&self) -> Result<String, Error> {
        let api_ok = self.api == "/api/v1"
            || self.api.strip_prefix("/apis/").is_some_and(|rest| {
                let parts: Vec<_> = rest.split('/').collect();
                parts.len() == 2 && parts.iter().all(|p| crate::dynamic::segment(p))
            });
        if !api_ok
            || !crate::dynamic::segment(&self.plural)
            || !crate::dynamic::segment(&self.name)
            || self.uid.is_empty()
            || self
                .namespace
                .as_deref()
                .is_some_and(|n| !valid_namespace(n))
        {
            return Err(err(ErrorKind::Validation, "Invalid usage history target."));
        }
        Ok(match &self.namespace {
            Some(namespace) => format!(
                "{}/namespaces/{namespace}/{}/{}",
                self.api, self.plural, self.name
            ),
            None => format!("{}/{}/{}", self.api, self.plural, self.name),
        })
    }
}

/// A Prometheus found through the API service proxy.
#[derive(Clone)]
pub struct Detected {
    pub source: Prometheus,
    pub namespace: String,
    pub service: String,
    pub port: String,
}
impl Detected {
    /// `monitoring/prometheus-operated:web`.
    pub fn label(&self) -> String {
        format!("{}/{}:{}", self.namespace, self.service, self.port)
    }
}

/// The port to proxy to: a conventional web port, else 9090, else the first
/// TCP port; by name when it has one.
fn service_port(service: &Value) -> Option<String> {
    let ports: Vec<&Value> = service
        .pointer("/spec/ports")
        .and_then(Value::as_array)?
        .iter()
        .filter(|p| p["protocol"].as_str().is_none_or(|p| p == "TCP"))
        .collect();
    let named = |p: &Value| {
        p["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
    };
    let chosen = ports
        .iter()
        .find(|p| matches!(p["name"].as_str(), Some("web" | "http" | "http-web")))
        .or_else(|| ports.iter().find(|p| p["port"].as_u64() == Some(9090)))
        .or_else(|| ports.first())?;
    named(chosen).or_else(|| chosen["port"].as_u64().map(|p| p.to_string()))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The first series of a range answer as (seconds, value) pairs, a missing
/// value NaN, keeping the newest [`MAX_SAMPLES`].
pub fn series(history: &HistoricalMetrics) -> Vec<(f64, f64)> {
    let Some(first) = history.series.first() else {
        return Vec::new();
    };
    let skip = first.samples.len().saturating_sub(MAX_SAMPLES);
    first
        .samples
        .iter()
        .skip(skip)
        .map(|(t, v)| (*t, v.unwrap_or(f64::NAN)))
        .collect()
}

impl Connection {
    /// Looks for Prometheus in [`NAMESPACES`] with read-only Service lists and
    /// keeps the first [`SERVICE_NAMES`] match that answers a range query.
    /// `Ok(None)`: none found. An error other than a denied or missing list
    /// leaves the answer open, so it can be looked for again later.
    pub async fn detect_prometheus(&self) -> Result<Option<Detected>, Error> {
        let mut candidates = Vec::new();
        let mut failure = None;
        for (ns_rank, namespace) in NAMESPACES.iter().enumerate() {
            match self
                .json_get(&format!(
                    "/api/v1/namespaces/{namespace}/services?limit=500"
                ))
                .await
            {
                Ok(list) => {
                    for item in list["items"].as_array().into_iter().flatten().take(500) {
                        let Some(rank) = item
                            .pointer("/metadata/name")
                            .and_then(Value::as_str)
                            .and_then(|n| SERVICE_NAMES.iter().position(|s| *s == n))
                        else {
                            continue;
                        };
                        candidates.push((rank, ns_rank, item.clone()));
                    }
                }
                Err(error)
                    if matches!(
                        error.kind,
                        ErrorKind::Forbidden | ErrorKind::NotFound | ErrorKind::Validation
                    ) => {}
                Err(error) => failure = Some(error),
            }
        }
        candidates.sort_by_key(|(rank, ns_rank, _)| (*rank, *ns_rank));
        for (rank, ns_rank, service) in candidates.into_iter().take(MAX_PROBES) {
            let (Some(uid), Some(port)) = (
                service.pointer("/metadata/uid").and_then(Value::as_str),
                service_port(&service),
            ) else {
                continue;
            };
            let (namespace, name) = (NAMESPACES[ns_rank], SERVICE_NAMES[rank]);
            let Ok(source) = Prometheus::through_service(
                self.clone(),
                namespace.into(),
                name.into(),
                uid.into(),
                port.clone(),
                String::new(),
            )
            .await
            else {
                continue;
            };
            let end = now();
            let probe = source
                .query_range(&PrometheusRange {
                    expression: "vector(1)".into(),
                    start: end - 60,
                    end,
                    step_seconds: 30,
                })
                .await;
            if probe.is_ok_and(|h| h.state == MetricState::Available) {
                return Ok(Some(Detected {
                    source,
                    namespace: namespace.into(),
                    service: name.into(),
                    port,
                }));
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }

    /// What `target`'s history plots, read again for its UID: a Pod, the
    /// Pods a workload's `matchLabels` select (at most [`MAX_PODS`]), or a
    /// Node. `Ok(None)`: nothing to plot (a selector by expressions, no
    /// Pods, or more Pods than one expression can name).
    pub async fn history_plan(&self, target: &HistoryTarget) -> Result<Option<HistoryPlan>, Error> {
        let object = self.json_get(&target.path()?).await?;
        if object.pointer("/metadata/uid").and_then(Value::as_str) != Some(&target.uid) {
            return Err(err(
                ErrorKind::Replaced,
                "The inspected resource was replaced.",
            ));
        }
        let plan = match (
            target.api.as_str(),
            target.plural.as_str(),
            &target.namespace,
        ) {
            ("/api/v1", "nodes", None) => HistoryPlan {
                subject: Subject::Node {
                    name: target.name.clone(),
                },
                cpu_limit: None,
                memory_limit: None,
            },
            ("/api/v1", "pods", Some(namespace)) => {
                let pod: k8s_openapi::api::core::v1::Pod = serde_json::from_value(object)
                    .map_err(|_| err(ErrorKind::Offline, "Invalid Pod."))?;
                let (_, limits) = crate::metrics::effective_pod_budget(&pod);
                HistoryPlan {
                    subject: Subject::Pod {
                        namespace: namespace.clone(),
                        name: target.name.clone(),
                    },
                    cpu_limit: limits.cpu_cores,
                    memory_limit: limits.memory_bytes,
                }
            }
            (_, _, Some(namespace)) => {
                let selector = object.pointer("/spec/selector");
                if selector
                    .and_then(|s| s.get("matchExpressions"))
                    .and_then(Value::as_array)
                    .is_some_and(|e| !e.is_empty())
                {
                    return Ok(None);
                }
                let labels: BTreeMap<String, String> = selector
                    .and_then(|s| s.get("matchLabels"))
                    .and_then(Value::as_object)
                    .map(|m| {
                        m.iter()
                            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                            .collect()
                    })
                    .unwrap_or_default();
                if labels.is_empty() || labels.len() > 64 {
                    return Ok(None);
                }
                let query = labels
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(",");
                let list = self
                    .json_get(&format!(
                        "/api/v1/namespaces/{namespace}/pods?labelSelector={}&limit={}",
                        crate::metrics::encode_query(&query),
                        MAX_PODS + 1
                    ))
                    .await?;
                let pods: Vec<k8s_openapi::api::core::v1::Pod> = list["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| {
                        labels
                            .iter()
                            .all(|(k, v)| item["metadata"]["labels"][k].as_str() == Some(v))
                    })
                    .take(MAX_PODS + 1)
                    .filter_map(|item| serde_json::from_value(item.clone()).ok())
                    .collect();
                if pods.is_empty() || pods.len() > MAX_PODS {
                    return Ok(None);
                }
                let mut limits = (Some(0.), Some(0.));
                for pod in &pods {
                    let (_, limit) = crate::metrics::effective_pod_budget(pod);
                    limits.0 = limits.0.zip(limit.cpu_cores).map(|(a, b)| a + b);
                    limits.1 = limits.1.zip(limit.memory_bytes).map(|(a, b)| a + b);
                }
                HistoryPlan {
                    subject: Subject::Pods {
                        namespace: namespace.clone(),
                        names: pods
                            .iter()
                            .filter_map(|p| p.metadata.name.clone())
                            .collect(),
                    },
                    cpu_limit: limits.0,
                    memory_limit: limits.1,
                }
            }
            _ => return Ok(None),
        };
        let (cpu, memory) = plan.subject.expressions();
        Ok((cpu.len().max(memory.len()) <= MAX_EXPRESSION).then_some(plan))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_escape_quotes_backslashes_and_controls() {
        assert_eq!(promql_string("web-0"), "web-0");
        assert_eq!(promql_string(r#"a"b\c"#), r#"a\"b\\c"#);
        assert_eq!(promql_string("a\nb\u{1}"), "a\\nb\\u0001");
        // A crafted name never closes the literal or adds a matcher.
        let (cpu, _) = Subject::Pod {
            namespace: "ns".into(),
            name: r#"x",namespace=~".*"#.into(),
        }
        .expressions();
        assert!(cpu.contains(r#"pod="x\",namespace=~\".*""#), "{cpu}");
        assert_eq!(cpu.matches(r#"namespace=""#).count(), 1);
    }

    #[test]
    fn alternations_match_each_name_literally() {
        assert_eq!(promql_alternation(["a", "b-1"]), "a|b-1");
        assert_eq!(promql_alternation(["web.1", "x|y"]), r"web\.1|x\|y");
        // In the literal, each regex escape is itself escaped.
        assert_eq!(promql_string(&promql_alternation(["web.1"])), r"web\\.1");
    }

    #[test]
    fn expressions_follow_the_cadvisor_metrics() {
        let pod = Subject::Pod {
            namespace: "shop".into(),
            name: "api-0".into(),
        };
        assert_eq!(
            pod.expressions(),
            (
                r#"sum(rate(container_cpu_usage_seconds_total{namespace="shop",pod="api-0",container!="",container!="POD"}[5m]))"#.into(),
                r#"sum(container_memory_working_set_bytes{namespace="shop",pod="api-0",container!="",container!="POD"})"#.into(),
            )
        );
        let pods = Subject::Pods {
            namespace: "shop".into(),
            names: vec!["api-0".into(), "api.1".into()],
        };
        assert!(pods.expressions().0.contains(r#"pod=~"api-0|api\\.1""#));
        let node = Subject::Node {
            name: "node-a".into(),
        };
        assert_eq!(
            node.expressions().1,
            r#"sum(container_memory_working_set_bytes{node="node-a",container!=""})"#
        );
    }

    #[test]
    fn ports_prefer_the_web_port_by_name() {
        let service = |ports: Value| serde_json::json!({"spec":{"ports":ports}});
        assert_eq!(
            service_port(&service(
                serde_json::json!([{"name":"grpc","port":10901},{"name":"web","port":9090}])
            )),
            Some("web".into())
        );
        assert_eq!(
            service_port(&service(serde_json::json!([{"port":8080},{"port":9090}]))),
            Some("9090".into())
        );
        assert_eq!(
            service_port(&service(serde_json::json!([{"port":53,"protocol":"UDP"}]))),
            None
        );
    }

    #[test]
    fn series_are_bounded_and_keep_gaps() {
        let history = HistoricalMetrics {
            state: MetricState::Available,
            series: vec![crate::metrics::HistoricalSeries {
                labels: Default::default(),
                samples: (0..2500)
                    .map(|i| (i as f64, (i % 2 == 0).then_some(1.)))
                    .collect(),
            }],
        };
        let points = series(&history);
        assert_eq!(points.len(), MAX_SAMPLES);
        assert_eq!(points[0].0, 500.);
        assert!(points[1].1.is_nan());
    }
}
