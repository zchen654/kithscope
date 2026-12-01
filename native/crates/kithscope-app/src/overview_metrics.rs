//! Optional Overview availability, not a filtered-table usage aggregate.
use kithscope_kube::{Connection, Stamp, metrics::MetricState};
use nsh_core::prelude::JsObject;

/// One Pod's reported usage, with its containers, for list cells and inspectors.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PodUsage {
    /// The reported Pod UID, when metrics-server names one: a replaced Pod with
    /// the same name never inherits its predecessor's usage.
    pub identity: kithscope_kube::metrics::SampleIdentity,
    pub cpu_cores: Option<f64>,
    pub memory_bytes: Option<f64>,
    pub containers: Vec<(String, Option<f64>, Option<f64>)>,
    /// The Pod's labels, for workloads that select it.
    pub labels: std::collections::BTreeMap<String, String>,
}
/// Usage by (namespace, name), bounded like the lists it serves.
pub(crate) type UsageMap = hashbrown::HashMap<(String, String), PodUsage, std::hash::RandomState>;

/// Hashes the same namespace/name pair as an owned key when reading a sample.
#[derive(Hash)]
pub(crate) struct PodName<'a>(pub &'a str, pub &'a str);

impl hashbrown::Equivalent<(String, String)> for PodName<'_> {
    fn equivalent(&self, key: &(String, String)) -> bool {
        self.0 == key.0 && self.1 == key.1
    }
}
const MAX_USAGE_PODS: usize = 20_000;
/// One metrics read: its stamp, status, Overview summary and per-Pod usage.
pub(crate) type Read = (Stamp, Status, Summary, std::sync::Arc<UsageMap>);

pub(crate) fn sum_usage(
    mut samples: impl Iterator<Item = (Option<f64>, Option<f64>)>,
) -> (Option<f64>, Option<f64>) {
    let Some(first) = samples.next() else {
        return (None, None);
    };
    samples.fold(first, |(cpu, memory), (c, m)| {
        (
            cpu.zip(c).map(|(a, b)| a + b),
            memory.zip(m).map(|(a, b)| a + b),
        )
    })
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v >= 0.)
}

/// A bounded ranking of reported usage, not a percentage of capacity.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct Sample {
    pub name: String,
    pub namespace: String,
    pub value: f64,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct Summary {
    pub samples: u32,
    pub cpu_cores: Option<f64>,
    pub memory_bytes: Option<f64>,
    pub cpu: Vec<Sample>,
    pub memory: Vec<Sample>,
}
impl Summary {
    fn add(&mut self, sample: &kithscope_kube::metrics::ResourceMetric) {
        self.samples = self.samples.saturating_add(1);
        for (value, total, top) in [
            (sample.usage.cpu_cores, &mut self.cpu_cores, &mut self.cpu),
            (
                sample.usage.memory_bytes,
                &mut self.memory_bytes,
                &mut self.memory,
            ),
        ] {
            let value = value.filter(|v| v.is_finite() && *v >= 0.);
            *total = match (*total, value) {
                (Some(sum), Some(value)) => Some(sum + value),
                _ => None,
            };
            if let Some(value) = value {
                // Equal values can still enter the top five by namespace and name.
                if top
                    .get(4)
                    .is_some_and(|fifth| value.total_cmp(&fifth.value).is_lt())
                {
                    continue;
                }
                top.push(Sample {
                    name: sample.name.chars().take(256).collect(),
                    namespace: sample
                        .namespace
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(63)
                        .collect(),
                    value,
                });
                top.sort_by(|a, b| {
                    b.value
                        .total_cmp(&a.value)
                        .then(a.namespace.cmp(&b.namespace))
                        .then(a.name.cmp(&b.name))
                });
                top.truncate(5);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    #[default]
    Disconnected,
    Loading,
    Available,
    Empty,
    Missing,
    Denied,
    Stale,
    Failed,
}
impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "Metrics: not requested. Connect a cluster to load them.",
            Self::Loading => "Loading Pod metrics…",
            Self::Available => {
                "Metrics: Pod usage for the namespace scope. Table filters do not apply to it."
            }
            Self::Empty => "Metrics: the metrics API returned no Pod samples.",
            Self::Missing => "Metrics: this cluster serves no metrics API.",
            Self::Denied => "Metrics: access denied. Ask for permission to read Pod metrics.",
            Self::Stale => "Metrics: last samples are stale. Waiting for fresh ones.",
            Self::Failed => "Metrics: the request failed. Check the connection.",
        }
    }
}

/// At most 32 sequential, bounded backend queries, one per selected namespace.
/// No node metrics, monitoring installation, totals, or fallback to broader scope.
pub(crate) async fn read(
    connection: Connection,
    namespaces: Vec<String>,
    generation: u64,
    with_labels: bool,
) -> Read {
    let stamp = connection.stamp(generation);
    let mut usage = UsageMap::default();
    let result = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        if namespaces.len() > 32 {
            return (Status::Failed, Summary::default());
        }
        let usage = &mut usage;
        let scopes: Vec<_> = if namespaces.is_empty() {
            vec![None]
        } else {
            namespaces.iter().map(|ns| Some(ns.as_str())).collect()
        };
        let mut summary = Summary {
            cpu_cores: Some(0.),
            memory_bytes: Some(0.),
            ..Default::default()
        };
        let mut stale = false;
        for scope in scopes {
            let snapshot = connection.metrics(false, scope, generation, 120).await;
            match snapshot.state {
                MetricState::Missing => return (Status::Missing, Summary::default()),
                MetricState::Denied => return (Status::Denied, Summary::default()),
                MetricState::Failed => return (Status::Failed, Summary::default()),
                MetricState::Stale => stale = true,
                MetricState::Available => {}
            }
            for mut sample in snapshot.resources {
                summary.add(&sample);
                if usage.len() < MAX_USAGE_PODS
                    && let Some(namespace) = sample.namespace.take()
                {
                    let identity = sample.identity();
                    usage.insert(
                        (namespace, sample.name),
                        PodUsage {
                            identity,
                            cpu_cores: finite(sample.usage.cpu_cores),
                            memory_bytes: finite(sample.usage.memory_bytes),
                            containers: sample
                                .containers
                                .into_iter()
                                .take(64)
                                .map(|c| {
                                    (
                                        c.name,
                                        finite(c.usage.cpu_cores),
                                        finite(c.usage.memory_bytes),
                                    )
                                })
                                .collect(),
                            labels: Default::default(),
                        },
                    );
                }
            }
        }
        if stale {
            (Status::Stale, Summary::default())
        } else if summary.samples > 0 {
            (Status::Available, summary)
        } else {
            (Status::Empty, Summary::default())
        }
    })
    .await
    .unwrap_or((Status::Failed, Summary::default()));
    // Stale samples still describe the Pods; the status says they are old.
    let mut usage = if matches!(result.0, Status::Available | Status::Stale) {
        usage
    } else {
        UsageMap::default()
    };
    // Workload sums need Pod labels, which metrics-server omits: a
    // metadata-only list supplies them. A denied list leaves sums absent.
    if with_labels && !usage.is_empty() {
        let scopes: Vec<Option<&str>> = if namespaces.is_empty() {
            vec![None]
        } else {
            namespaces.iter().map(|ns| Some(ns.as_str())).collect()
        };
        let mut verified = UsageMap::default();
        for scope in scopes {
            let pods = match tokio::time::timeout(
                std::time::Duration::from_secs(20),
                connection.pod_labels(scope),
            )
            .await
            {
                Ok(Ok(pods)) => pods,
                Ok(Err(e)) if e.kind == kithscope_kube::ErrorKind::Forbidden => {
                    return (stamp, Status::Denied, result.1, Default::default());
                }
                _ => return (stamp, Status::Failed, result.1, Default::default()),
            };
            for meta in pods {
                let (Some(namespace), Some(name), Some(uid)) =
                    (meta.namespace, meta.name, meta.uid)
                else {
                    return (stamp, Status::Failed, result.1, Default::default());
                };
                if verified.len() >= MAX_USAGE_PODS {
                    return (stamp, Status::Failed, result.1, Default::default());
                }
                let key = (namespace, name);
                let created = meta
                    .creation_timestamp
                    .as_ref()
                    .map(|t| t.0.as_nanosecond());
                let mut sample = usage
                    .remove(&key)
                    .filter(|s| s.identity.matches(Some(&uid), created))
                    .unwrap_or_default();
                sample.identity.uid = Some(uid);
                sample.labels = meta.labels.unwrap_or_default();
                verified.insert(key, sample);
            }
        }
        usage = verified;
    }
    (stamp, result.0, result.1, std::sync::Arc::new(usage))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usage_rankings_are_bounded_and_missing_dimensions_are_not_zero() {
        let mut summary = Summary {
            cpu_cores: Some(0.),
            memory_bytes: Some(0.),
            ..Default::default()
        };
        let sample = |namespace: &str, name: String, cpu_cores, memory_bytes| {
            kithscope_kube::metrics::ResourceMetric {
                labels: Default::default(),
                name,
                namespace: Some(namespace.into()),
                uid: None,
                timestamp: None,
                window: None,
                state: MetricState::Available,
                containers: Vec::new(),
                usage: kithscope_kube::metrics::Usage {
                    cpu_cores,
                    memory_bytes,
                },
            }
        };
        for n in 0..9 {
            summary.add(&sample(
                "test",
                format!("pod-{n}"),
                (n != 8).then_some(n as f64),
                Some(1000. * n as f64),
            ));
        }
        assert_eq!(summary.samples, 9);
        assert_eq!(summary.cpu_cores, None);
        assert_eq!(summary.memory_bytes, Some(36_000.));
        assert_eq!(summary.cpu.len(), 5);
        assert_eq!(summary.cpu[0].name, "pod-7");
        assert_eq!(summary.memory[0].name, "pod-8");
        assert!(Summary::default().cpu_cores.is_none());
        for (namespace, name) in [("test", "a"), ("earlier", "z"), ("earlier", "a")] {
            summary.add(&sample(namespace, name.into(), Some(3.), None));
        }
        let fifth = &summary.cpu[4];
        assert_eq!(
            (fifth.namespace.as_str(), fifth.name.as_str()),
            ("earlier", "a")
        );
    }
}
