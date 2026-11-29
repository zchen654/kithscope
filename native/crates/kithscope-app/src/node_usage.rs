//! Live usage beyond the native Pods and Deployments lists: the inspected
//! Node's sample, and the Nodes and workload lists' samples, each read every 15
//! seconds while shown. Missing or denied metrics show nothing; a failed
//! refresh keeps the last values.
use kithscope_kube::metrics::MetricState;
use nsh_core::prelude::*;
use std::time::Duration;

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
    let read = workflow
        .runtime()
        .spawn(async move { connection.metrics(true, None, 0, 300).await });
    let Ok(snapshot) = read.await else {
        return false;
    };
    match snapshot.state {
        MetricState::Denied | MetricState::Missing => {
            workflow.set_node_metrics(id.into(), None, true);
            return true;
        }
        MetricState::Failed => {}
        _ => workflow.set_node_metrics(
            id.into(),
            Some(
                snapshot
                    .resources
                    .into_iter()
                    .take(10_000)
                    .map(|m| (m.name, (m.usage.cpu_cores, m.usage.memory_bytes)))
                    .collect(),
            ),
            false,
        ),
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
    let read = workflow
        .runtime()
        .spawn(crate::overview_metrics::read(connection, scope, 0, true));
    let Ok((_, status, _, usage)) = read.await else {
        return false;
    };
    match status {
        Status::Denied | Status::Missing => {
            workflow.set_workload_metrics(id.into(), namespaces, None, true);
            true
        }
        Status::Available | Status::Stale | Status::Empty => {
            let mut pods: crate::resource_workflow::PodSamples = Default::default();
            let mut by_name: crate::resource_workflow::PodUsage = Default::default();
            for ((namespace, name), sample) in usage.iter() {
                pods.entry(namespace.clone()).or_default().push((
                    sample.labels.clone(),
                    sample.cpu_cores,
                    sample.memory_bytes,
                ));
                let Some(uid) = &sample.identity.uid else {
                    continue;
                };
                by_name.insert(
                    (namespace.clone(), name.clone(), uid.clone()),
                    (sample.cpu_cores, sample.memory_bytes),
                );
            }
            workflow.set_workload_metrics(id.into(), namespaces, Some((pods, by_name)), false);
            false
        }
        _ => false,
    }
}
