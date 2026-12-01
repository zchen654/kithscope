//! Optional metrics: absence, denial and staleness stay distinct from zero usage.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum MetricState {
    Available,
    Missing,
    Denied,
    Stale,
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Usage {
    pub cpu_cores: Option<f64>,
    pub memory_bytes: Option<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContainerMetric {
    pub name: String,
    pub usage: Usage,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceMetric {
    pub namespace: Option<String>,
    pub name: String,
    pub uid: Option<String>,
    pub timestamp: Option<String>,
    pub window: Option<String>,
    pub state: MetricState,
    pub containers: Vec<ContainerMetric>,
    pub usage: Usage,
    /// The Pod's labels as metrics-server reports them, bounded, so workloads
    /// can sum their Pods by selector without another read.
    #[serde(default)]
    pub labels: std::collections::BTreeMap<String, String>,
}
#[derive(Clone, Debug)]
pub struct MetricsSnapshot {
    pub stamp: Stamp,
    pub state: MetricState,
    pub resources: Vec<ResourceMetric>,
    pub error: Option<Error>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ContainerRole {
    Application,
    Init,
    RestartableSidecar,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceBudget {
    pub container: String,
    pub role: ContainerRole,
    pub requests: Usage,
    pub limits: Usage,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkloadMetrics {
    pub pod_count: usize,
    pub observed_pods: usize,
    pub usage: Usage,
    pub requests: Usage,
    pub limits: Usage,
    pub complete: bool,
}
fn none_usage() -> Usage {
    Usage {
        cpu_cores: None,
        memory_bytes: None,
    }
}
/// Kubernetes decimal/binary quantity, including exponent and fractional suffix forms.
pub fn quantity(text: &str) -> Option<f64> {
    let (number, multiplier) = [
        ("Ki", 1024_f64),
        ("Mi", 1024_f64.powi(2)),
        ("Gi", 1024_f64.powi(3)),
        ("Ti", 1024_f64.powi(4)),
        ("Pi", 1024_f64.powi(5)),
        ("Ei", 1024_f64.powi(6)),
        ("n", 1e-9),
        ("u", 1e-6),
        ("m", 1e-3),
        ("k", 1e3),
        ("K", 1e3),
        ("M", 1e6),
        ("G", 1e9),
        ("T", 1e12),
        ("P", 1e15),
        ("E", 1e18),
    ]
    .into_iter()
    .find_map(|(suffix, m)| text.strip_suffix(suffix).map(|n| (n, m)))
    .unwrap_or((text, 1.));
    let value = number.parse::<f64>().ok()? * multiplier;
    (value.is_finite() && value >= 0.).then_some(value)
}
fn usage(value: &Value) -> Usage {
    Usage {
        cpu_cores: value["cpu"].as_str().and_then(quantity),
        memory_bytes: value["memory"].as_str().and_then(quantity),
    }
}
fn aggregate(values: impl Iterator<Item = Usage>) -> Usage {
    values
        .reduce(|total, next| Usage {
            cpu_cores: total.cpu_cores.zip(next.cpu_cores).map(|(a, b)| a + b),
            memory_bytes: total
                .memory_bytes
                .zip(next.memory_bytes)
                .map(|(a, b)| a + b),
        })
        .unwrap_or_else(none_usage)
}
fn metric(value: &Value, node: bool, now: i64, max_age_secs: u64) -> ResourceMetric {
    let timestamp = value["timestamp"].as_str().map(str::to_owned);
    let age = timestamp
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| now - t.timestamp());
    let state = if age.is_some_and(|age| age >= 0 && age <= max_age_secs as i64) {
        MetricState::Available
    } else {
        MetricState::Stale
    };
    let containers = value["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| ContainerMetric {
            name: c["name"].as_str().unwrap_or_default().into(),
            usage: usage(&c["usage"]),
        })
        .collect::<Vec<_>>();
    let usage = if node {
        usage(&value["usage"])
    } else {
        aggregate(containers.iter().map(|c| c.usage.clone()))
    };
    ResourceMetric {
        uid: value
            .pointer("/metadata/uid")
            .and_then(Value::as_str)
            .map(str::to_owned),
        namespace: value
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .map(str::to_owned),
        name: value
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        timestamp,
        window: value["window"].as_str().map(str::to_owned),
        state,
        containers,
        usage,
        labels: value
            .pointer("/metadata/labels")
            .and_then(Value::as_object)
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .filter(|(k, v)| k.len() <= 316 && v.len() <= 63)
                    .take(64)
                    .collect()
            })
            .unwrap_or_default(),
    }
}
const MAX_LABELLED_PODS: usize = 20_000;
impl Connection {
    /// Pod labels only (metadata-only list, paged and bounded), for summing a
    /// workload's usage by its selector: metrics-server omits Pod labels.
    pub async fn pod_labels(&self, namespace: Option<&str>) -> Result<Vec<ObjectMeta>, Error> {
        use k8s_openapi::api::core::v1::Pod;
        let api: kube::Api<Pod> = match namespace {
            Some(namespace) => kube::Api::namespaced(self.client.clone(), namespace),
            None => kube::Api::all(self.client.clone()),
        };
        let mut out = Vec::new();
        let mut params = kube::api::ListParams::default().limit(500);
        loop {
            let page = bounded_request(api.list_metadata(&params))
                .await
                .map_err(api_error)?;
            for item in page.items {
                if out.len() >= MAX_LABELLED_PODS {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Pod metadata list exceeded the usage limit.",
                    ));
                }
                let meta = item.metadata;
                out.push(ObjectMeta {
                    namespace: meta.namespace,
                    name: meta.name,
                    uid: meta.uid,
                    creation_timestamp: meta.creation_timestamp,
                    labels: meta
                        .labels
                        .map(|labels| labels.into_iter().take(64).collect()),
                    ..Default::default()
                });
            }
            match page.metadata.continue_.filter(|token| !token.is_empty()) {
                Some(token) => params = params.continue_token(&token),
                None => return Ok(out),
            }
        }
    }
    /// Reads metrics-server only; never installs monitoring or substitutes missing values.
    pub async fn metrics(
        &self,
        nodes: bool,
        namespace: Option<&str>,
        generation: u64,
        max_age_secs: u64,
    ) -> MetricsSnapshot {
        let stamp = Stamp {
            connection: self.id.clone(),
            epoch: self.epoch,
            generation,
        };
        let result = self.metrics_inner(nodes, namespace, max_age_secs).await;
        match result {
            Ok(resources) => MetricsSnapshot {
                stamp,
                state: if resources.iter().any(|m| m.state == MetricState::Stale) {
                    MetricState::Stale
                } else {
                    MetricState::Available
                },
                resources,
                error: None,
            },
            Err(error) => MetricsSnapshot {
                stamp,
                state: match error.kind {
                    ErrorKind::Forbidden => MetricState::Denied,
                    ErrorKind::NotFound => MetricState::Missing,
                    _ => MetricState::Failed,
                },
                resources: Vec::new(),
                error: Some(error),
            },
        }
    }
    async fn metrics_inner(
        &self,
        nodes: bool,
        namespace: Option<&str>,
        max_age_secs: u64,
    ) -> Result<Vec<ResourceMetric>, Error> {
        if max_age_secs == 0 || max_age_secs > 86400 {
            return Err(err(
                ErrorKind::Validation,
                "Metrics freshness must be between one second and one day.",
            ));
        }
        if namespace.is_some_and(|ns| !valid_namespace(ns)) || nodes && namespace.is_some() {
            return Err(err(ErrorKind::Validation, "Choose a valid metric scope."));
        }
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let route = match (nodes, namespace) {
            (true, _) => "/apis/metrics.k8s.io/v1beta1/nodes".into(),
            (false, Some(ns)) => format!("/apis/metrics.k8s.io/v1beta1/namespaces/{ns}/pods"),
            (false, None) => "/apis/metrics.k8s.io/v1beta1/pods".into(),
        };
        let mut token = String::new();
        let mut pagination = Pagination::default();
        let mut resources = Vec::new();
        let mut bytes = 0;
        loop {
            let uri = format!(
                "{route}?limit={PAGE_SIZE}&continue={}",
                encode_query(&token)
            );
            let request = http::Request::get(uri)
                .body(Vec::new())
                .map_err(|_| err(ErrorKind::Configuration, "Invalid metrics route."))?;
            let page: Value = bounded_request(self.client.request(request))
                .await
                .map_err(|error| operation_error(error, "read metrics", &route))?;
            // Assess observations after receiving them. A server timestamp can
            // cross a second boundary while the request is in flight.
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            pagination.check_version(
                page.pointer("/metadata/resourceVersion")
                    .and_then(Value::as_str),
            )?;
            let items = page["items"].as_array().ok_or_else(|| {
                err(
                    ErrorKind::Offline,
                    "Metrics API returned an invalid collection.",
                )
            })?;
            for value in items {
                bytes += encoded_size(value)?;
                if resources.len() >= MAX_OBJECTS || bytes > MAX_CACHE_BYTES {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Metrics collection exceeds its bound; choose a narrower namespace.",
                    ));
                }
                resources.push(metric(value, nodes, now, max_age_secs));
            }
            token = pagination.next(
                page.pointer("/metadata/continue")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )?;
            if token.is_empty() {
                break;
            }
        }
        Ok(resources)
    }
}
pub(crate) fn pod_budgets(pod: &Pod) -> Vec<ResourceBudget> {
    pod.spec
        .iter()
        .flat_map(|s| {
            s.containers
                .iter()
                .map(|c| (c, ContainerRole::Application))
                .chain(s.init_containers.iter().flatten().map(|c| {
                    (
                        c,
                        if c.restart_policy.as_deref() == Some("Always") {
                            ContainerRole::RestartableSidecar
                        } else {
                            ContainerRole::Init
                        },
                    )
                }))
        })
        .map(|(c, role)| {
            let values = |limits: bool| {
                let map = c.resources.as_ref().and_then(|r| {
                    if limits {
                        r.limits.as_ref()
                    } else {
                        r.requests.as_ref()
                    }
                });
                Usage {
                    cpu_cores: map.and_then(|m| m.get("cpu")).and_then(|q| quantity(&q.0)),
                    memory_bytes: map
                        .and_then(|m| m.get("memory"))
                        .and_then(|q| quantity(&q.0)),
                }
            };
            ResourceBudget {
                container: c.name.clone(),
                role,
                requests: values(false),
                limits: values(true),
            }
        })
        .collect()
}
/// Pairs each Pod with its first named sample for the detail row. Aggregate
/// totals use its first available sample from the current incarnation.
pub(crate) fn workload_metrics<'m>(
    pods: &[Pod],
    metrics: &'m [ResourceMetric],
) -> (WorkloadMetrics, Vec<Option<&'m ResourceMetric>>) {
    let mut targets = std::collections::HashMap::new();
    for (index, pod) in pods.iter().enumerate() {
        let name = pod
            .metadata
            .name
            .as_deref()
            .or(pod.metadata.generate_name.as_deref())
            .unwrap_or_default();
        targets
            .entry((pod.metadata.namespace.as_deref(), name))
            .or_insert_with(Vec::new)
            .push(index);
    }
    let mut first = vec![None; pods.len()];
    let mut current = vec![None; pods.len()];
    let mut observed = 0;
    for metric in metrics {
        if observed == pods.len() {
            break;
        }
        let Some(indices) = targets.get(&(metric.namespace.as_deref(), metric.name.as_str()))
        else {
            continue;
        };
        for &index in indices {
            first[index].get_or_insert(metric);
            if current[index].is_none()
                && metric.state == MetricState::Available
                && metric_matches_pod(metric, &pods[index])
            {
                current[index] = Some(metric);
                observed += 1;
            }
        }
    }
    let complete = !pods.is_empty() && observed == pods.len();
    let usage = if complete {
        aggregate(current.into_iter().flatten().map(|m| m.usage.clone()))
    } else {
        none_usage()
    };
    let budgets: Vec<_> = pods.iter().map(effective_pod_budget).collect();
    (
        WorkloadMetrics {
            pod_count: pods.len(),
            observed_pods: observed,
            usage,
            requests: aggregate(budgets.iter().map(|b| b.0.clone())),
            limits: aggregate(budgets.iter().map(|b| b.1.clone())),
            complete,
        },
        first,
    )
}

fn metric_matches_pod(metric: &ResourceMetric, pod: &Pod) -> bool {
    metric_matches_resource(metric, &pod.metadata)
}
/// A metrics sample may attach only to the original resource incarnation.
/// For APIs omitting UID, its complete sampling window must follow creation.
pub(crate) fn metric_matches_resource(metric: &ResourceMetric, metadata: &ObjectMeta) -> bool {
    metric.identity().matches(
        metadata.uid.as_deref(),
        metadata
            .creation_timestamp
            .as_ref()
            .map(|t| t.0.as_nanosecond()),
    )
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SampleIdentity {
    pub uid: Option<String>,
    pub window_start_ns: Option<i128>,
}
impl SampleIdentity {
    pub fn matches(&self, uid: Option<&str>, created_ns: Option<i128>) -> bool {
        if let Some(reported) = self.uid.as_deref() {
            return Some(reported) == uid;
        }
        self.window_start_ns
            .zip(created_ns)
            .is_some_and(|(start, created)| start >= created)
    }
}
impl ResourceMetric {
    pub fn identity(&self) -> SampleIdentity {
        SampleIdentity {
            uid: self.uid.clone(),
            window_start_ns: self.window_start_ns(),
        }
    }
    fn window_start_ns(&self) -> Option<i128> {
        let timestamp = chrono::DateTime::parse_from_rfc3339(self.timestamp.as_deref()?).ok()?;
        let at = i128::from(timestamp.timestamp()) * 1_000_000_000
            + i128::from(timestamp.timestamp_subsec_nanos());
        let window = self
            .window
            .as_deref()?
            .strip_suffix('s')?
            .parse::<f64>()
            .ok()?;
        (0. ..=86400.)
            .contains(&window)
            .then(|| at - (window * 1_000_000_000.).ceil() as i128)
    }
}
/// Effective Pod scheduling budgets include init/restartable-sidecar peaks,
/// Pod-level overrides and overhead. Omitted request falls back to its limit,
/// then zero reservation; an omitted limit is unbounded (None), never zero.
pub(crate) fn effective_pod_budget(pod: &Pod) -> (Usage, Usage) {
    let Some(spec) = &pod.spec else {
        return (none_usage(), none_usage());
    };
    let budget = |limits: bool, key: &str| -> Option<f64> {
        let amount = |c: &k8s_openapi::api::core::v1::Container| -> Option<f64> {
            let resources = c.resources.as_ref();
            let value = resources
                .and_then(|r| {
                    if limits {
                        r.limits.as_ref()
                    } else {
                        r.requests.as_ref()
                    }
                })
                .and_then(|m| m.get(key));
            if let Some(value) = value {
                return quantity(&value.0);
            }
            if limits {
                return None;
            }
            resources
                .and_then(|r| r.limits.as_ref())
                .and_then(|m| m.get(key))
                .map_or(Some(0.), |q| quantity(&q.0))
        };
        let mut steady = Some(0.);
        for c in &spec.containers {
            steady = steady.zip(amount(c)).map(|(a, b)| a + b);
        }
        let mut sidecars = Some(0_f64);
        let mut peak = Some(0_f64);
        for c in spec.init_containers.iter().flatten() {
            let current = amount(c);
            if c.restart_policy.as_deref() == Some("Always") {
                sidecars = sidecars.zip(current).map(|(a, b)| a + b);
                peak = peak.zip(sidecars).map(|(a, b)| a.max(b));
            } else {
                let stage = sidecars.zip(current).map(|(a, b)| a + b);
                peak = peak.zip(stage).map(|(a, b)| a.max(b));
            }
        }
        let final_value = steady
            .zip(sidecars)
            .map(|(a, b)| a + b)
            .zip(peak)
            .map(|(a, b)| a.max(b));
        let level = spec
            .resources
            .as_ref()
            .and_then(|r| {
                if limits {
                    r.limits.as_ref()
                } else {
                    r.requests.as_ref()
                }
            })
            .and_then(|m| m.get(key))
            .map(|q| quantity(&q.0))
            .unwrap_or(final_value);
        let overhead = spec
            .overhead
            .as_ref()
            .and_then(|m| m.get(key))
            .map_or(Some(0.), |q| quantity(&q.0));
        level.zip(overhead).map(|(a, b)| a + b)
    };
    (
        Usage {
            cpu_cores: budget(false, "cpu"),
            memory_bytes: budget(false, "memory"),
        },
        Usage {
            cpu_cores: budget(true, "cpu"),
            memory_bytes: budget(true, "memory"),
        },
    )
}

pub(crate) fn encode_query(value: &str) -> String {
    value
        .bytes()
        .flat_map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                vec![b as char]
            } else {
                format!("%{b:02X}").chars().collect()
            }
        })
        .collect()
}
#[derive(Clone, Debug)]
pub struct PrometheusRange {
    pub expression: String,
    pub start: i64,
    pub end: i64,
    pub step_seconds: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoricalSeries {
    pub labels: BTreeMap<String, String>,
    pub samples: Vec<(f64, Option<f64>)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoricalMetrics {
    pub state: MetricState,
    pub series: Vec<HistoricalSeries>,
}
/// Explicit endpoint and optional secret bearer; no environment or kubeconfig discovery.
#[derive(Clone)]
pub struct Prometheus {
    transport: PrometheusTransport,
}
#[derive(Clone)]
enum PrometheusTransport {
    External {
        endpoint: reqwest::Url,
        client: reqwest::Client,
        bearer: Option<String>,
    },
    Kubernetes {
        connection: Box<Connection>,
        namespace: String,
        service: String,
        uid: String,
        port: String,
        prefix: String,
    },
}
#[cfg(test)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum MetricsSourceIdentity {
    External {
        endpoint: String,
    },
    KubernetesService {
        connection: String,
        epoch: u64,
        namespace: String,
        service: String,
        uid: String,
        port: String,
        prefix: String,
    },
}
impl Prometheus {
    pub fn new(
        endpoint: &str,
        ca_pem: Option<&[u8]>,
        bearer: Option<String>,
    ) -> Result<Self, Error> {
        let mut endpoint = reqwest::Url::parse(endpoint).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Choose an explicit Prometheus HTTPS URL.",
            )
        })?;
        if endpoint.scheme() != "https"
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(err(
                ErrorKind::Configuration,
                "Prometheus requires a verified HTTPS endpoint without URL credentials/query/fragment.",
            ));
        }
        if !endpoint.path().ends_with('/') {
            let path = format!("{}/", endpoint.path());
            endpoint.set_path(&path);
        }
        if bearer
            .as_ref()
            .is_some_and(|s| s.len() > 64 * 1024 || s.bytes().any(|b| b == b'\n' || b == b'\r'))
        {
            return Err(err(
                ErrorKind::Configuration,
                "Invalid Prometheus bearer credential.",
            ));
        }
        let mut builder = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(pem) = ca_pem {
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(pem).map_err(
                |_| {
                    err(
                        ErrorKind::Configuration,
                        "Invalid Prometheus CA certificate.",
                    )
                },
            )?);
        }
        let client = builder.build().map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Cannot configure verified Prometheus transport.",
            )
        })?;
        Ok(Self {
            transport: PrometheusTransport::External {
                endpoint,
                client,
                bearer,
            },
        })
    }
    /// An explicit existing Service proxy uses accepted Kubernetes TLS, auth/RBAC
    /// and request budgets. No monitoring installation or insecure external URL.
    pub async fn through_service(
        connection: Connection,
        namespace: String,
        service: String,
        uid: String,
        port: String,
        prefix: String,
    ) -> Result<Self, Error> {
        if !valid_namespace(&namespace)
            || !crate::dynamic::segment(&service)
            || uid.is_empty()
            || uid.len() > 256
            || port.is_empty()
            || port.len() > 63
            || !port
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().ok().is_none_or(|p| p == 0)
            || prefix.len() > 1024
            || !prefix.is_empty()
                && (!prefix.starts_with('/')
                    || prefix[1..]
                        .split('/')
                        .any(|s| !crate::dynamic::segment(s) || s == "." || s == ".."))
        {
            return Err(err(
                ErrorKind::Validation,
                "Choose an explicit namespace, Service UID, TCP service port and valid optional proxy prefix.",
            ));
        }
        let object = connection
            .json_get(&format!(
                "/api/v1/namespaces/{namespace}/services/{service}"
            ))
            .await?;
        if object.pointer("/metadata/uid").and_then(Value::as_str) != Some(&uid) {
            return Err(err(
                ErrorKind::Replaced,
                "Original Prometheus Service was replaced.",
            ));
        }
        if !object
            .pointer("/spec/ports")
            .and_then(Value::as_array)
            .is_some_and(|ports| {
                ports.iter().any(|p| {
                    (p["name"].as_str() == Some(&port)
                        || p["port"].as_u64().map(|p| p.to_string()).as_deref() == Some(&port))
                        && p["protocol"].as_str().is_none_or(|p| p == "TCP")
                })
            })
        {
            return Err(err(
                ErrorKind::NotFound,
                "Requested Prometheus Service TCP port is unavailable.",
            ));
        }
        Ok(Self {
            transport: PrometheusTransport::Kubernetes {
                connection: Box::new(connection),
                namespace,
                service,
                uid,
                port,
                prefix,
            },
        })
    }
    #[cfg(test)]
    pub(crate) fn source_identity(&self) -> MetricsSourceIdentity {
        match &self.transport {
            PrometheusTransport::External { endpoint, .. } => MetricsSourceIdentity::External {
                endpoint: endpoint.to_string(),
            },
            PrometheusTransport::Kubernetes {
                connection,
                namespace,
                service,
                uid,
                port,
                prefix,
            } => MetricsSourceIdentity::KubernetesService {
                connection: connection.id.to_string(),
                epoch: connection.epoch,
                namespace: namespace.clone(),
                service: service.clone(),
                uid: uid.clone(),
                port: port.clone(),
                prefix: prefix.clone(),
            },
        }
    }
    pub async fn query_range(&self, range: &PrometheusRange) -> Result<HistoricalMetrics, Error> {
        let duration = range
            .end
            .checked_sub(range.start)
            .filter(|d| *d > 0)
            .ok_or_else(|| {
                err(
                    ErrorKind::Validation,
                    "Prometheus range endpoints are invalid.",
                )
            })?;
        if range.expression.is_empty()
            || range.expression.len() > crate::history::MAX_EXPRESSION
            || range.step_seconds == 0
            || duration > 31 * 86400
            || duration as u64 / range.step_seconds > 11000
        {
            return Err(err(
                ErrorKind::Validation,
                "Prometheus range must be bounded to 31 days and 11000 steps.",
            ));
        }
        let (endpoint, client, bearer) = match &self.transport {
            PrometheusTransport::External {
                endpoint,
                client,
                bearer,
            } => (endpoint, client, bearer),
            PrometheusTransport::Kubernetes {
                connection,
                namespace,
                service,
                uid,
                port,
                prefix,
            } => {
                let object = connection
                    .json_get(&format!(
                        "/api/v1/namespaces/{namespace}/services/{service}"
                    ))
                    .await?;
                if object.pointer("/metadata/uid").and_then(Value::as_str) != Some(uid) {
                    return Err(err(
                        ErrorKind::Replaced,
                        "Original Prometheus Service was replaced; choose its replacement explicitly.",
                    ));
                }
                let path = format!(
                    "/api/v1/namespaces/{namespace}/services/http:{service}:{port}/proxy{prefix}/api/v1/query_range?query={}&start={}&end={}&step={}",
                    encode_query(&range.expression),
                    range.start,
                    range.end,
                    range.step_seconds
                );
                let response = connection.json_get(&path).await;
                let current = connection
                    .json_get(&format!(
                        "/api/v1/namespaces/{namespace}/services/{service}"
                    ))
                    .await?;
                if current.pointer("/metadata/uid").and_then(Value::as_str) != Some(uid) {
                    return Err(err(
                        ErrorKind::Replaced,
                        "Prometheus Service was replaced during the query.",
                    ));
                }
                return match response {
                    Ok(value) => parse_history(&serde_json::to_vec(&value).map_err(|_| {
                        err(ErrorKind::Capacity, "Cannot decode historical metrics.")
                    })?),
                    Err(error) if error.kind == ErrorKind::Forbidden => Ok(HistoricalMetrics {
                        state: MetricState::Denied,
                        series: Vec::new(),
                    }),
                    Err(error) if error.kind == ErrorKind::NotFound => Ok(HistoricalMetrics {
                        state: MetricState::Missing,
                        series: Vec::new(),
                    }),
                    Err(error) => Err(error),
                };
            }
        };
        let url = endpoint
            .join("api/v1/query_range")
            .map_err(|_| err(ErrorKind::Configuration, "Invalid Prometheus base URL."))?;
        let mut request = client.get(url).query(&[
            ("query", range.expression.clone()),
            ("start", range.start.to_string()),
            ("end", range.end.to_string()),
            ("step", range.step_seconds.to_string()),
        ]);
        if let Some(token) = bearer {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|_| {
            err(
                ErrorKind::Offline,
                "Prometheus HTTPS request failed; verify endpoint, CA and connectivity.",
            )
        })?;
        match response.status().as_u16() {
            401 => {
                return Err(err(
                    ErrorKind::Authentication,
                    "Prometheus credential was rejected.",
                ));
            }
            403 => {
                return Ok(HistoricalMetrics {
                    state: MetricState::Denied,
                    series: Vec::new(),
                });
            }
            404 => {
                return Ok(HistoricalMetrics {
                    state: MetricState::Missing,
                    series: Vec::new(),
                });
            }
            429 => {
                return Err(err(
                    ErrorKind::RateLimited,
                    "Prometheus rate limit reached; retry explicitly later.",
                ));
            }
            status if !(200..300).contains(&status) => {
                return Err(err(
                    ErrorKind::Offline,
                    "Prometheus rejected the historical query.",
                ));
            }
            _ => {}
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk =
                chunk.map_err(|_| err(ErrorKind::Offline, "Prometheus response disconnected."))?;
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(err(
                    ErrorKind::Capacity,
                    "Prometheus response exceeds 16 MiB; narrow the range/query.",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        parse_history(&bytes)
    }
}
fn parse_history(bytes: &[u8]) -> Result<HistoricalMetrics, Error> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| err(ErrorKind::Offline, "Invalid Prometheus response."))?;
    if value["status"] != "success"
        || value.pointer("/data/resultType").and_then(Value::as_str) != Some("matrix")
    {
        return Err(err(
            ErrorKind::Validation,
            "Prometheus range query did not return a matrix.",
        ));
    }
    let rows = value
        .pointer("/data/result")
        .and_then(Value::as_array)
        .ok_or_else(|| err(ErrorKind::Offline, "Invalid Prometheus matrix."))?;
    if rows.len() > 1000 {
        return Err(err(
            ErrorKind::Capacity,
            "Prometheus query returned more than 1000 series.",
        ));
    }
    let mut series = Vec::new();
    let mut total = 0;
    for row in rows {
        let labels: BTreeMap<String, String> = serde_json::from_value(row["metric"].clone())
            .map_err(|_| err(ErrorKind::Offline, "Invalid Prometheus labels."))?;
        let values = row["values"]
            .as_array()
            .ok_or_else(|| err(ErrorKind::Offline, "Invalid Prometheus samples."))?;
        total += values.len();
        if total > 100000 {
            return Err(err(
                ErrorKind::Capacity,
                "Prometheus result exceeds 100000 samples.",
            ));
        }
        let samples = values
            .iter()
            .map(|pair| {
                let time = pair[0]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| err(ErrorKind::Offline, "Invalid sample timestamp."))?;
                let value = pair[1]
                    .as_str()
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| v.is_finite());
                Ok((time, value))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        series.push(HistoricalSeries { labels, samples });
    }
    Ok(HistoricalMetrics {
        state: if series.is_empty() {
            MetricState::Missing
        } else {
            MetricState::Available
        },
        series,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quantities_and_unknowns() {
        assert_eq!(quantity("123m"), Some(0.123));
        assert_eq!(quantity("2Gi"), Some(2147483648.));
        assert_eq!(quantity("1e3"), Some(1000.));
        assert_eq!(quantity("-1"), None);
        assert_eq!(quantity("NaN"), None);
        assert_eq!(
            aggregate(
                [
                    Usage {
                        cpu_cores: Some(1.),
                        memory_bytes: None
                    },
                    none_usage()
                ]
                .into_iter()
            )
            .cpu_cores,
            None
        );
    }
    #[test]
    fn container_totals_distinguish_empty_unknown_and_reported_zero() {
        let total = |containers: Value| {
            metric(&serde_json::json!({"containers": containers}), false, 0, 60).usage
        };
        let empty = total(serde_json::json!([]));
        assert_eq!((empty.cpu_cores, empty.memory_bytes), (None, None));
        let partial = total(serde_json::json!([
            {"usage":{"cpu":"0","memory":"1Mi"}},
            {"usage":{"cpu":"0"}}
        ]));
        assert_eq!((partial.cpu_cores, partial.memory_bytes), (Some(0.), None));
        let partial = total(serde_json::json!([
            {"usage":{"memory":"1Mi"}},
            {"usage":{"cpu":"0","memory":"2Mi"}}
        ]));
        assert_eq!(
            (partial.cpu_cores, partial.memory_bytes),
            (None, Some(3145728.))
        );
    }
    #[test]
    fn workload_rows_and_totals_preserve_sample_order_and_pod_identity() {
        let pod = |namespace: &str, name: &str, uid: &str| Pod {
            metadata: ObjectMeta {
                namespace: Some(namespace.into()),
                name: Some(name.into()),
                uid: Some(uid.into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let sample = |namespace: &str, name: &str, uid: &str, cpu: u32| {
            metric(
                &serde_json::json!({
                    "metadata": {"namespace": namespace, "name": name, "uid": uid},
                    "timestamp":"1970-01-01T00:00:00Z",
                    "containers":[{"name":"a","usage":{"cpu":cpu.to_string(),"memory":"1Mi"}}]
                }),
                false,
                0,
                120,
            )
        };
        let pods = [
            pod("a", "p", "new"),
            pod("b", "p", "other"),
            pod("a", "p", "old"),
        ];
        let mut stale = sample("a", "p", "new", 100);
        stale.state = MetricState::Stale;
        let metrics = [
            sample("b", "p", "other", 2),
            sample("a", "p", "old", 3),
            stale,
            sample("a", "p", "new", 5),
            sample("a", "p", "new", 7),
        ];
        let (total, first) = workload_metrics(&pods, &metrics);
        assert!(total.complete);
        assert_eq!(total.usage.cpu_cores, Some(10.));
        assert_eq!(
            first
                .iter()
                .map(|s| s.unwrap().uid.as_deref())
                .collect::<Vec<_>>(),
            [Some("old"), Some("other"), Some("old")]
        );
        let missing = [pod("a", "p", "replacement"), pod("c", "p", "other")];
        let (total, first) = workload_metrics(&missing, &metrics);
        assert_eq!(total.observed_pods, 0);
        assert!(!total.complete);
        assert_eq!(total.usage.cpu_cores, None);
        assert!(first[0].is_some_and(|m| !metric_matches_pod(m, &missing[0])));
        assert!(first[1].is_none());
    }
    #[test]
    fn stale_and_nan_are_never_zero() {
        let value = serde_json::json!({"metadata":{"name":"p"},"timestamp":"2000-01-01T00:00:00Z","containers":[{"name":"c","usage":{"cpu":"0","memory":"1Mi"}}]});
        assert_eq!(
            metric(&value, false, 2000000000, 60).state,
            MetricState::Stale
        );
        let history=parse_history(br#"{"status":"success","data":{"resultType":"matrix","result":[{"metric":{"pod":"p"},"values":[[1,"NaN"],[2,"0"]]}]}}"#).unwrap();
        assert_eq!(history.series[0].samples, vec![(1., None), (2., Some(0.))]);
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;
    struct TlsFixture {
        child: std::process::Child,
        path: std::path::PathBuf,
    }
    impl Drop for TlsFixture {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
    #[tokio::test]
    async fn actual_prometheus_verified_tls_prefix_denials_and_unknown_samples() {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        use sha2::{Digest, Sha256};
        let path = std::env::temp_dir().join(format!(
            "kithscope-metrics-fixture-{:x}",
            Sha256::digest(random)
        ));
        std::fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-api/metrics_tls_fixture.py");
        let child = std::process::Command::new("python3")
            .arg(script)
            .arg(&path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let fixture = TlsFixture { child, path };
        let ready = fixture.path.join("ready.json");
        tokio::time::timeout(Duration::from_secs(15), async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let info: Value = serde_json::from_slice(&std::fs::read(ready).unwrap()).unwrap();
        let endpoint = info["endpoint"].as_str().unwrap();
        let ca = std::fs::read(fixture.path.join("ca.crt")).unwrap();
        let service = Prometheus::new(endpoint, Some(&ca), None).unwrap();
        let range = |expression: &str| PrometheusRange {
            expression: expression.into(),
            start: 1,
            end: 10,
            step_seconds: 1,
        };
        let result = service
            .query_range(&range("sum(rate(fixture[1m]))"))
            .await
            .unwrap();
        assert_eq!(result.state, MetricState::Available);
        assert_eq!(
            result.series[0].samples,
            vec![(1., None), (2., Some(0.)), (3., Some(1.5))]
        );
        assert_eq!(
            service.query_range(&range("denied")).await.unwrap().state,
            MetricState::Denied
        );
        assert_eq!(
            service.query_range(&range("missing")).await.unwrap().state,
            MetricState::Missing
        );
        assert_eq!(
            service
                .query_range(&range("limited"))
                .await
                .unwrap_err()
                .kind,
            ErrorKind::RateLimited
        );
        assert!(
            Prometheus::new(endpoint, None, None)
                .unwrap()
                .query_range(&range("x"))
                .await
                .is_err()
        );
        assert_eq!(
            service
                .query_range(&PrometheusRange {
                    expression: "x".into(),
                    start: i64::MIN,
                    end: i64::MAX,
                    step_seconds: 1
                })
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Validation
        );
    }
    #[test]
    fn replacement_sample_windows_and_effective_scheduling_budgets() {
        let pod:Pod=serde_json::from_value(serde_json::json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"p","namespace":"test","uid":"new","creationTimestamp":"2026-11-06T00:00:30Z"},"spec":{"containers":[{"name":"app","image":"fixture","resources":{"requests":{"cpu":"100m"},"limits":{"cpu":"1"}}}],"initContainers":[{"name":"sidecar","image":"fixture","restartPolicy":"Always","resources":{"requests":{"cpu":"200m"},"limits":{"cpu":"1"}}},{"name":"init","image":"fixture","resources":{"requests":{"cpu":"2"},"limits":{"cpu":"3"}}}],"overhead":{"cpu":"50m"}}})).unwrap();
        let metric = ResourceMetric {
            namespace: Some("test".into()),
            name: "p".into(),
            uid: None,
            timestamp: Some("2026-11-06T00:00:40Z".into()),
            window: Some("30s".into()),
            state: MetricState::Available,
            containers: Vec::new(),
            usage: Usage {
                cpu_cores: Some(1.),
                memory_bytes: Some(1.),
            },
            labels: Default::default(),
        };
        assert!(
            !workload_metrics(std::slice::from_ref(&pod), std::slice::from_ref(&metric))
                .0
                .complete
        );
        let mut current = metric;
        current.timestamp = Some("2026-11-06T00:01:10Z".into());
        assert!(
            workload_metrics(std::slice::from_ref(&pod), &[current])
                .0
                .complete
        );
        let (requests, limits) = effective_pod_budget(&pod);
        assert_eq!(requests.cpu_cores, Some(2.25));
        assert_eq!(limits.cpu_cores, Some(4.05));
        assert_eq!(limits.memory_bytes, None);
        assert_eq!(requests.memory_bytes, Some(0.));
    }
}

#[cfg(test)]
mod service_proxy_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[tokio::test]
    async fn service_proxy_keeps_original_connection_uid_prefix_and_permission_state() {
        let replaced = Arc::new(AtomicBool::new(false));
        let flag = replaced.clone();
        let service = tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let flag = flag.clone();
            async move {
                let path = request.uri().path();
                let (code, value) = if path == "/api/v1/namespaces/test/services/prometheus" {
                    (
                        200,
                        serde_json::json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"prometheus","namespace":"test","uid":if flag.load(Ordering::SeqCst){"new"}else{"original"}},"spec":{"ports":[{"name":"web","port":9090,"protocol":"TCP"}]}}),
                    )
                } else {
                    assert_eq!(
                        path,
                        "/api/v1/namespaces/test/services/http:prometheus:web/proxy/prometheus/api/v1/query_range"
                    );
                    let denied = request.uri().query().unwrap_or_default().contains("denied");
                    if denied {
                        (
                            403,
                            serde_json::json!({"apiVersion":"v1","kind":"Status","reason":"Forbidden","code":403,"status":"Failure"}),
                        )
                    } else {
                        (
                            200,
                            serde_json::json!({"status":"success","data":{"resultType":"matrix","result":[{"metric":{"pod":"fixture"},"values":[[1,"2"]]}]}}),
                        )
                    }
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .body(kube::client::Body::from(
                            serde_json::to_vec(&value).unwrap(),
                        ))
                        .unwrap(),
                )
            }
        });
        let client = Client::new(service, "test");
        let connection = Connection {
            client: client.clone(),
            log_client: client,
            id: "original-prometheus-fixture".into(),
            context: "fixture".into(),
            endpoint: "fixture.invalid".into(),
            shell: None,
            epoch: 8,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        };
        let metrics = Prometheus::through_service(
            connection,
            "test".into(),
            "prometheus".into(),
            "original".into(),
            "web".into(),
            "/prometheus".into(),
        )
        .await
        .unwrap();
        assert!(matches!(
            metrics.source_identity(),
            MetricsSourceIdentity::KubernetesService { epoch: 8, .. }
        ));
        let range = |expression: &str| PrometheusRange {
            expression: expression.into(),
            start: 1,
            end: 5,
            step_seconds: 1,
        };
        assert_eq!(
            metrics.query_range(&range("fixture")).await.unwrap().series[0].samples,
            vec![(1., Some(2.))]
        );
        assert_eq!(
            metrics.query_range(&range("denied")).await.unwrap().state,
            MetricState::Denied
        );
        replaced.store(true, Ordering::SeqCst);
        assert_eq!(
            metrics
                .query_range(&range("fixture"))
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Replaced
        );
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PodUsage {
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub state: MetricState,
    pub metric: Option<ResourceMetric>,
    pub containers: Vec<ResourceBudget>,
    pub requests: Usage,
    pub limits: Usage,
    pub reason: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkloadUsage {
    pub connection: String,
    pub epoch: u64,
    pub generation: u64,
    pub target_uid: String,
    pub aggregate: WorkloadMetrics,
    pub pods: Vec<PodUsage>,
    pub metric_state: MetricState,
    pub metric_error: Option<String>,
}
impl Connection {
    /// Complete UID-owned workload query independent of the eight-source session cap.
    /// Metric APIs do not atomically bind samples to Pod UID; absent UID requires a
    /// whole sample window after the currently listed Pod's creation timestamp.
    pub async fn workload_usage(
        &self,
        target: &crate::dynamic::ResourceTarget,
        generation: u64,
    ) -> Result<WorkloadUsage, Error> {
        use crate::dynamic::{ResourceQuery, ResourceType};
        let _original = self.resource_get(target).await?;
        let namespace = target.namespace.as_deref().ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "Workload metrics require an explicit namespace.",
            )
        })?;
        let mut owners = std::collections::BTreeSet::new();
        owners.insert(target.uid.clone());
        let intermediary = match (
            target.resource.group.as_str(),
            target.resource.kind.as_str(),
        ) {
            ("", "Pod") => None,
            ("apps", "Deployment") => Some(ResourceType {
                group: "apps".into(),
                version: "v1".into(),
                plural: "replicasets".into(),
                kind: "ReplicaSet".into(),
                namespaced: true,
                ..Default::default()
            }),
            ("batch", "CronJob") => Some(ResourceType {
                group: "batch".into(),
                version: "v1".into(),
                plural: "jobs".into(),
                kind: "Job".into(),
                namespaced: true,
                ..Default::default()
            }),
            ("apps", "StatefulSet" | "DaemonSet" | "ReplicaSet")
            | ("batch", "Job")
            | ("", "ReplicationController") => None,
            _ => {
                return Err(err(
                    ErrorKind::Validation,
                    "This resource has no supported Pod workload metrics projection.",
                ));
            }
        };
        if let Some(intermediary) = intermediary {
            let children = self
                .resource_list(
                    &intermediary,
                    Some(namespace),
                    &ResourceQuery::default(),
                    generation,
                )
                .await?;
            owners = children
                .objects
                .iter()
                .filter(|object| {
                    object
                        .pointer("/metadata/ownerReferences")
                        .and_then(Value::as_array)
                        .is_some_and(|refs| {
                            refs.iter().any(|owner| {
                                owner["controller"].as_bool() == Some(true)
                                    && owner["uid"].as_str() == Some(&target.uid)
                            })
                        })
                })
                .filter_map(|object| {
                    object
                        .pointer("/metadata/uid")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect();
        }
        let pods = if target.resource.kind == "Pod" {
            vec![
                serde_json::from_value::<Pod>(self.resource_get(target).await?)
                    .map_err(|_| err(ErrorKind::Offline, "Invalid Pod metrics target."))?,
            ]
        } else {
            let resource = ResourceType {
                version: "v1".into(),
                plural: "pods".into(),
                kind: "Pod".into(),
                namespaced: true,
                ..Default::default()
            };
            let list = self
                .resource_list(
                    &resource,
                    Some(namespace),
                    &ResourceQuery::default(),
                    generation,
                )
                .await?;
            list.objects
                .into_iter()
                .filter(|object| {
                    object
                        .pointer("/metadata/ownerReferences")
                        .and_then(Value::as_array)
                        .is_some_and(|refs| {
                            refs.iter().any(|owner| {
                                owner["controller"].as_bool() == Some(true)
                                    && owner["uid"]
                                        .as_str()
                                        .is_some_and(|uid| owners.contains(uid))
                            })
                        })
                })
                .map(|value| {
                    serde_json::from_value::<Pod>(value)
                        .map_err(|_| err(ErrorKind::Offline, "Invalid owned Pod metrics object."))
                })
                .collect::<Result<Vec<_>, Error>>()?
        };
        let snapshot = self.metrics(false, Some(namespace), generation, 120).await;
        // Revalidate the workload identity after the independent metrics request.
        self.resource_get(target).await?;
        let (aggregate, candidates) = workload_metrics(&pods, &snapshot.resources);
        let usage = pods.iter().zip(candidates).map(|(pod, candidate)| {
            let (state, metric, reason) = match candidate {
                Some(metric) if !metric_matches_pod(metric, pod) => (
                    MetricState::Stale,
                    None,
                    Some("Metric identity/sample window does not match the current Pod incarnation.".into()),
                ),
                Some(metric) => (metric.state.clone(), Some(metric.clone()), None),
                None => (
                    if matches!(snapshot.state, MetricState::Available | MetricState::Stale) {
                        MetricState::Missing
                    } else {
                        snapshot.state.clone()
                    },
                    None,
                    snapshot.error.as_ref().map(|e| e.message.clone()),
                ),
            };
            let (requests, limits) = effective_pod_budget(pod);
            PodUsage {
                namespace: pod.namespace().unwrap_or_default(), name: pod.name_any(),
                uid: pod.uid().unwrap_or_default(), state, metric, containers: pod_budgets(pod),
                requests, limits, reason,
            }
        }).collect();
        Ok(WorkloadUsage {
            connection: self.id.to_string(),
            epoch: self.epoch,
            generation,
            target_uid: target.uid.clone(),
            aggregate,
            pods: usage,
            metric_state: snapshot.state,
            metric_error: snapshot.error.map(|e| e.message),
        })
    }
}

#[cfg(test)]
mod workload_tests {
    use super::*;
    use crate::dynamic::{ResourceTarget, ResourceType};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[tokio::test]
    async fn production_workload_usage_paginates_uid_owned_pods_beyond_session_cap_and_keeps_denial_unknown()
     {
        let denied = Arc::new(AtomicBool::new(false));
        let flag = denied.clone();
        let service = tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let flag = flag.clone();
            async move {
                let path = request.uri().path();
                let next = request
                    .uri()
                    .query()
                    .unwrap_or_default()
                    .contains("continue=second");
                let timestamp = chrono::Utc::now().to_rfc3339();
                let (code, value) = match path {
                    "/apis/apps/v1/namespaces/test/deployments/workload" => (
                        200,
                        json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"workload","namespace":"test","uid":"workload-uid","resourceVersion":"opaque"},"spec":{"replicas":9}}),
                    ),
                    "/apis/apps/v1/namespaces/test/replicasets" => (
                        200,
                        json!({"apiVersion":"apps/v1","kind":"ReplicaSetList","metadata":{"resourceVersion":"sets"},"items":[{"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"set","namespace":"test","uid":"set-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"workload","uid":"workload-uid","controller":true}]}}]}),
                    ),
                    "/api/v1/namespaces/test/pods" => {
                        let range = if next { 5..10 } else { 0..5 };
                        let items:Vec<_>=range.map(|i|json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":format!("pod-{i}"),"namespace":"test","uid":format!("uid-{i}"),"creationTimestamp":"2000-01-01T00:00:00Z","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"set","uid":if i==9{"unrelated-set"}else{"set-uid"},"controller":true}]},"spec":{"containers":[{"name":"app","image":"fixture","resources":{"requests":{"cpu":"200m"}}}]}})).collect();
                        (
                            200,
                            json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"pods","continue":if next{""}else{"second"}},"items":items}),
                        )
                    }
                    "/apis/metrics.k8s.io/v1beta1/namespaces/test/pods"
                        if flag.load(Ordering::SeqCst) =>
                    {
                        (
                            403,
                            json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Forbidden","code":403}),
                        )
                    }
                    "/apis/metrics.k8s.io/v1beta1/namespaces/test/pods" => (
                        200,
                        json!({"apiVersion":"metrics.k8s.io/v1beta1","kind":"PodMetricsList","metadata":{"resourceVersion":"metrics"},"items":(0..10).map(|i|json!({"metadata":{"name":format!("pod-{i}"),"namespace":"test"},"timestamp":timestamp,"window":"30s","containers":[{"name":"app","usage":{"cpu":"100m","memory":"1Mi"}}]})).collect::<Vec<_>>()}),
                    ),
                    _ => panic!("Unexpected metrics fixture route: {path}"),
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .body(kube::client::Body::from(
                            serde_json::to_vec(&value).unwrap(),
                        ))
                        .unwrap(),
                )
            }
        });
        let client = Client::new(service, "test");
        let connection = Connection {
            client: client.clone(),
            log_client: client,
            id: "workload-usage-fixture".into(),
            context: "fixture".into(),
            endpoint: "fixture.invalid".into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        };
        let target = ResourceTarget {
            stamp: connection.stamp(1),
            resource: ResourceType {
                group: "apps".into(),
                version: "v1".into(),
                plural: "deployments".into(),
                kind: "Deployment".into(),
                namespaced: true,
                ..Default::default()
            },
            namespace: Some("test".into()),
            name: "workload".into(),
            uid: "workload-uid".into(),
        };
        let result = connection.workload_usage(&target, 2).await.unwrap();
        assert_eq!(result.pods.len(), 9);
        assert_eq!(result.aggregate.observed_pods, 9);
        assert!(result.aggregate.complete);
        assert!((result.aggregate.usage.cpu_cores.unwrap() - 0.9).abs() < 1e-9);
        assert_eq!(result.aggregate.limits.cpu_cores, None);
        denied.store(true, Ordering::SeqCst);
        let result = connection.workload_usage(&target, 3).await.unwrap();
        assert_eq!(result.metric_state, MetricState::Denied);
        assert_eq!(result.aggregate.usage.cpu_cores, None);
        assert!(result.pods.iter().all(|p| p.state == MetricState::Denied));
    }
}
