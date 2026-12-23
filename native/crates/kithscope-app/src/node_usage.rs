//! Live usage beyond the native Pods and Deployments lists: the inspected
//! Node's sample, and the Nodes and workload lists' samples, each read every 15
//! seconds while shown. Missing or denied metrics show nothing; a failed
//! refresh keeps the last values.
use kithscope_kube::metrics::MetricState;
use nsh_core::prelude::*;
use std::time::Duration;

/// Only the five visible node summaries cross the presentation bridge.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct NodePreview {
    pub uid: String,
    pub name: String,
    // Keep sub-percent differences on large virtual nodes until display.
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
    pub stale: bool,
}

impl NodePreview {
    /// A partial metrics response can omit a node or one dimension.
    /// Carry only its own previous sample and identify it as stale.
    fn preserve_missing(&mut self, prior: &Self) {
        if prior.uid != self.uid {
            return;
        }
        if self.cpu.is_none() && prior.cpu.is_some() {
            self.cpu = prior.cpu;
            self.stale = true;
        }
        if self.memory.is_none() && prior.memory.is_some() {
            self.memory = prior.memory;
            self.stale = true;
        }
    }
}

#[test]
fn partial_overview_sample_keeps_only_values_from_the_same_node() {
    let old = NodePreview {
        uid: "a".into(),
        name: "node".into(),
        cpu: Some(80.),
        memory: Some(42.),
        stale: false,
    };
    let mut sample = NodePreview {
        uid: "a".into(),
        name: "node".into(),
        cpu: Some(0.),
        ..Default::default()
    };
    sample.preserve_missing(&old);
    assert_eq!(
        (sample.cpu, sample.memory, sample.stale),
        (Some(0.), Some(42.), true)
    );
    let mut replaced = NodePreview {
        uid: "b".into(),
        name: "node".into(),
        ..Default::default()
    };
    replaced.preserve_missing(&old);
    assert_eq!(
        (replaced.cpu, replaced.memory, replaced.stale),
        (None, None, false)
    );
}

pub(crate) struct Allocation {
    pub row: NodePreview,
    created: Option<i128>,
    cpu: Option<f64>,
    memory: Option<f64>,
}

pub(crate) fn overview_nodes(objects: &[serde_json::Value]) -> Vec<Allocation> {
    use kithscope_kube::metrics::quantity;
    objects
        .iter()
        .filter_map(|object| {
            let name = object["metadata"]["name"].as_str()?;
            let uid = object["metadata"]["uid"].as_str()?;
            if uid.is_empty() || uid.len() > 256 || name.is_empty() || name.len() > 253 {
                return None;
            }
            let created = object["metadata"]["creationTimestamp"]
                .as_str()
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                .map(|t| t.as_nanosecond());
            let allocatable = &object["status"]["allocatable"];
            Some(Allocation {
                row: NodePreview {
                    uid: uid.into(),
                    name: name.into(),
                    ..Default::default()
                },
                created,
                cpu: allocatable["cpu"].as_str().and_then(quantity),
                memory: allocatable["memory"].as_str().and_then(quantity),
            })
        })
        .collect()
}

/// Precompute the visible five in each direction on the reader task. A
/// header press can then change the card immediately, without another read.
#[derive(Default)]
pub(crate) struct NodeRanks {
    rows: Vec<NodePreview>,
    heads: std::collections::BTreeMap<(&'static str, bool), Vec<usize>>,
}
impl NodeRanks {
    pub(crate) fn new(rows: Vec<NodePreview>) -> Self {
        let mut heads = std::collections::BTreeMap::new();
        let mut ids: Vec<_> = (0..rows.len()).collect();
        for key in ["name", "cpu", "memory"] {
            for descending in [false, true] {
                let compare = |&i: &usize, &j: &usize| {
                    let (a, b) = (&rows[i], &rows[j]);
                    let pair = match key {
                        "cpu" => (a.cpu, b.cpu),
                        "memory" => (a.memory, b.memory),
                        _ => (None, None),
                    };
                    let order = match pair {
                        (Some(x), Some(y)) => x.total_cmp(&y),
                        (Some(_), None) => return std::cmp::Ordering::Less,
                        (None, Some(_)) => return std::cmp::Ordering::Greater,
                        _ if key == "name" => a.name.cmp(&b.name),
                        _ => std::cmp::Ordering::Equal,
                    };
                    (if descending { order.reverse() } else { order })
                        .then_with(|| a.name.cmp(&b.name))
                        .then_with(|| a.uid.cmp(&b.uid))
                };
                if ids.len() > 5 {
                    ids.select_nth_unstable_by(5, compare);
                }
                let mut visible = ids[..ids.len().min(5)].to_vec();
                visible.sort_unstable_by(compare);
                heads.insert((key, descending), visible);
            }
        }
        Self { rows, heads }
    }
    pub(crate) fn visible(&self, key: &str, descending: bool) -> Vec<NodePreview> {
        if let Some(indices) = self.heads.get(&(key, descending)) {
            indices.iter().map(|i| self.rows[*i].clone()).collect()
        } else {
            self.rows.iter().take(5).cloned().collect()
        }
    }
}

pub(crate) async fn overview_metrics(
    connection: kithscope_kube::Connection,
    token: u64,
    nodes: Vec<Allocation>,
    previous: std::sync::Arc<NodeRanks>,
) -> Result<(NodeRanks, String), String> {
    let snapshot = connection
        .background()
        .metrics(true, None, token, 300)
        .await;
    let message = match snapshot.state {
        MetricState::Denied => "Access denied",
        MetricState::Missing => "Metrics unavailable",
        MetricState::Failed => "Could not refresh metrics",
        _ => "",
    };
    let prior: std::collections::HashMap<_, _> =
        previous.rows.iter().map(|p| (&p.uid, p)).collect();
    let samples: std::collections::HashMap<_, _> =
        snapshot.resources.iter().map(|m| (&m.name, m)).collect();
    let percent = |amount: Option<f64>, capacity: Option<f64>| {
        let (n, d) = amount.zip(capacity)?;
        let value = n * 100. / d;
        (d > 0. && value.is_finite() && value >= 0.).then_some(value)
    };
    let rows = nodes
        .into_iter()
        .map(|mut n| {
            if message.is_empty()
                && let Some(m) = samples.get(&n.row.name)
                && m.identity().matches(Some(&n.row.uid), n.created)
            {
                n.row.cpu = percent(m.usage.cpu_cores, n.cpu);
                n.row.memory = percent(m.usage.memory_bytes, n.memory);
                n.row.stale = m.state == MetricState::Stale;
            }
            if let Some(old) = prior.get(&n.row.uid) {
                n.row.preserve_missing(old);
            }
            n.row
        })
        .collect();
    Ok((NodeRanks::new(rows), message.into()))
}

pub(crate) const REFRESH: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });

/// Reads the inspected Node's usage while mounted; the workflow shows it as
/// the Overview's Usage section. Renders nothing itself.
#[component]
pub fn NodeUsage() -> impl IntoElement {
    let Some(workflow) = use_context::<crate::resource_workflow::Controller>() else {
        return view().into_element();
    };
    let shown = use_context::<crate::workspace::State>().map(|c| c.generic_route);
    // Only while the generic workspace is on screen.
    let inspected = computed(move || {
        shown
            .is_none_or(|s| s.get())
            .then(|| workflow.node_usage_target().map(|(_, uid, _)| uid))
            .flatten()
    });
    effect(move || {
        let Some(uid) = inspected.get() else { return };
        // Ends when another Node is inspected or the Overview goes.
        spawn(async move {
            loop {
                let Some((connection, current, name)) = untracked(|| workflow.node_usage_target())
                else {
                    return;
                };
                if current != uid {
                    return;
                }
                let read = workflow
                    .runtime()
                    .spawn(async move { connection.metrics(true, None, 0, 300).await });
                let sample = match read.await {
                    Ok(snapshot) => match snapshot.state {
                        MetricState::Denied | MetricState::Missing => {
                            workflow.set_node_usage(uid, None);
                            return;
                        }
                        MetricState::Failed => None,
                        _ => snapshot.resources.iter().find(|m| m.name == name).map(|m| {
                            (
                                m.usage.cpu_cores,
                                m.usage.memory_bytes,
                                m.state == MetricState::Stale,
                            )
                        }),
                    },
                    Err(_) => None,
                };
                workflow.set_node_usage(uid.clone(), sample);
                timer(REFRESH).await;
            }
        });
    });
    view().into_element()
}

/// Reads usage every 15 seconds while a list whose rows show it is shown: every
/// Node's sample for the Nodes list, or the scope's Pod samples with labels
/// for a workload list to sum by selector.
pub(crate) fn poll_list(workflow: crate::resource_workflow::Controller, shown: Signal<bool>) {
    // The generic page stays mounted under native routes; read only while shown.
    // Each listed connection (the browsing one and any cluster beside it) has
    // one reader; it stops when its connection or scope leaves the list.
    let listed = computed(move || {
        if !shown.get() {
            return vec![];
        }
        workflow
            .usage_lists()
            .into_iter()
            .map(|(k, scope)| (k.id.to_string(), scope))
            .collect::<Vec<_>>()
    });
    let running = stored(std::collections::BTreeSet::<String>::new());
    effect(move || {
        for (id, scope) in listed.get() {
            let key = format!("{id}|{scope:?}");
            if !running.with(|r| r.insert(key.clone())) {
                continue;
            }
            spawn(async move {
                loop {
                    let current = untracked(|| {
                        if shown.get() {
                            workflow.usage_lists()
                        } else {
                            vec![]
                        }
                    });
                    let Some((connection, _)) = current
                        .into_iter()
                        .find(|(c, sc)| *c.id == *id && *sc == scope)
                    else {
                        break;
                    };
                    let done = match &scope {
                        None => read_nodes(workflow, connection, &id).await,
                        Some(namespaces) => {
                            read_workloads(workflow, connection, &id, namespaces.clone()).await
                        }
                    };
                    if done {
                        break;
                    }
                    timer(REFRESH).await;
                }
                running.with(|r| r.remove(&key));
            });
        }
    });
}

/// True when metrics are denied or missing: the columns go and reading stops.
async fn read_nodes(
    workflow: crate::resource_workflow::Controller,
    connection: kithscope_kube::Connection,
    id: &str,
) -> bool {
    let read = workflow.runtime().spawn(async move {
        let snapshot = connection.metrics(true, None, 0, 300).await;
        let samples = snapshot
            .resources
            .into_iter()
            .take(10_000)
            .map(|m| {
                let identity = m.identity();
                (
                    m.name,
                    (identity, (m.usage.cpu_cores, m.usage.memory_bytes)),
                )
            })
            .collect();
        (snapshot.state, samples)
    });
    let Ok((state, samples)) = read.await else {
        return false;
    };
    match state {
        MetricState::Denied | MetricState::Missing => {
            workflow.set_node_metrics(id.into(), None, true);
            return true;
        }
        MetricState::Failed => {}
        _ => workflow.set_node_metrics(id.into(), Some(samples), false),
    }
    false
}

async fn read_workloads(
    workflow: crate::resource_workflow::Controller,
    connection: kithscope_kube::Connection,
    id: &str,
    namespaces: Vec<String>,
) -> bool {
    use crate::overview_metrics::Status;
    let scope = namespaces.clone();
    let read = workflow.runtime().spawn(async move {
        let (_, status, _, usage) = crate::overview_metrics::read(connection, scope, 0, true).await;
        (status, crate::resource_workflow::PodSamples::index(usage))
    });
    let Ok((status, pods)) = read.await else {
        return false;
    };
    match status {
        Status::Denied | Status::Missing => {
            workflow.set_workload_metrics(id.into(), namespaces, None, true);
            true
        }
        Status::Available | Status::Stale | Status::Empty => {
            workflow.set_workload_metrics(id.into(), namespaces, Some(pods), false);
            false
        }
        _ => false,
    }
}
