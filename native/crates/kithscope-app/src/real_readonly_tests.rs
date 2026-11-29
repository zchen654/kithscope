//! Opt-in, read-only checks against a real cluster the user saved in the app.
//!
//! `KITHSCOPE_REAL_READONLY=<saved connection name>` selects one connection from
//! the app's own settings: its kubeconfig file reference, context and
//! namespaces, exactly as Connect uses them. The test only lists, watches,
//! inspects and reads logs; it never edits, executes, forwards or applies.
//! Output is counts, timings and status words: no names, values or log text.
use crate::live::Service;
use kithscope_kube::{Connection, Kind, dynamic::ResourceQuery};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

struct Saved {
    path: PathBuf,
    context: String,
    namespaces: Vec<String>,
}

fn saved(name: &str) -> Saved {
    let settings = std::env::var_os("KITHSCOPE_REAL_READONLY_SETTINGS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home).join("Library/Application Support/Kithscope/settings.json")
            })
        })
        .expect("settings path");
    let value: Value = serde_json::from_slice(&std::fs::read(&settings).expect("app settings"))
        .expect("settings JSON");
    let connection = value["connections"]
        .as_array()
        .and_then(|all| all.iter().find(|c| c["name"] == name))
        .unwrap_or_else(|| panic!("no saved connection named {name}"));
    let namespaces = match &connection["namespaces"] {
        Value::Array(list) => list
            .iter()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect(),
        Value::String(text) => text
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    Saved {
        path: PathBuf::from(connection["path"].as_str().expect("file reference")),
        context: connection["context"].as_str().expect("context").to_owned(),
        namespaces,
    }
}

/// Milliseconds until `ready`, or `None` after `limit`.
fn until(limit: Duration, mut ready: impl FnMut() -> bool) -> Option<u128> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if ready() {
            return Some(start.elapsed().as_millis());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn report(step: &str, value: Value) {
    eprintln!("REAL_READONLY {step} {value}");
}

#[test]
#[ignore = "Requires KITHSCOPE_REAL_READONLY naming a saved connection the user authorized for read-only use"]
fn real_cluster_readonly_daily_journey() {
    let name = std::env::var("KITHSCOPE_REAL_READONLY").expect("explicit saved connection name");
    let saved = saved(&name);
    let service = Service::new();
    let start = Instant::now();
    service.connect(
        saved.path.clone(),
        saved.context.clone(),
        saved.namespaces.clone(),
    );
    let confirmed = until(Duration::from_secs(60), || {
        service.view().connection_confirmed
    });
    let first_rows = until(Duration::from_secs(90), || !service.view().rows.is_empty());
    let complete = until(Duration::from_secs(120), || {
        matches!(
            service.view().resource_state,
            Some(kithscope_kube::State::Ready)
        )
    });
    let view = service.view();
    report(
        "pods",
        json!({
            "scoped_namespaces": saved.namespaces.len(),
            "confirmed_ms": confirmed,
            "first_rows_ms": first_rows,
            "complete_ms": complete,
            "rows": view.rows.len(),
            "permitted_namespaces": view.namespaces.len(),
            "namespace_error": !view.namespace_error.is_empty(),
            "label": view.connection_label(),
            "error": view.connection_error.as_ref().map(|e| format!("{e:?}")),
        }),
    );
    assert!(confirmed.is_some(), "connection was not confirmed");

    // Live usage from metrics-server reaches the Pod rows.
    let usage = until(Duration::from_secs(45), || {
        service
            .view()
            .rows
            .iter()
            .any(|row| row.cpu_reported || row.memory_reported)
    });
    let v = service.view();
    report(
        "usage",
        json!({
            "first_usage_ms": usage,
            "rows_with_usage": v.rows.iter().filter(|r| r.cpu_reported || r.memory_reported).count(),
            "rows": v.rows.len(),
            "metrics": format!("{:?}", v.metrics),
        }),
    );
    if matches!(v.metrics, crate::overview_metrics::Status::Available) {
        assert!(
            usage.is_some(),
            "metrics are available but no row shows usage"
        );
    }

    // A running Pod: detail, YAML, Events and current logs.
    let running = view
        .rows
        .iter()
        .filter(|row| row.status == "Running")
        .find_map(|row| view.targets.iter().find(|t| t.uid == row.uid).cloned());
    if let Some(target) = running.clone() {
        service.inspect(Some(target.clone()));
        // The server's YAML names the Pod's UID; Events settle to items or a
        // "No events reported" word, never a placeholder.
        let detail = until(Duration::from_secs(30), || {
            let v = service.view();
            v.detail_uid.as_deref() == Some(target.uid.as_str())
                && v.yaml.contains(target.uid.as_str())
                && v.detail_overview.is_some()
        });
        let events = until(Duration::from_secs(30), || {
            let v = service.view();
            !v.event_items.is_empty() || v.events.starts_with("No events reported")
        });
        let v = service.view();
        report(
            "inspect",
            json!({
                "detail_ms": detail,
                "events_ms": events,
                "yaml_bytes": v.yaml.len(),
                "event_items": v.event_items.len(),
                "related": v.related.len(),
                "containers": v.containers.len(),
            }),
        );
        let container = v
            .container_choices
            .get(&target.uid)
            .and_then(|c| c.first().cloned())
            .or_else(|| v.containers.first().cloned());
        if let Some(container) = container {
            let opened = service.open_logs(target.clone(), container, false);
            let lines = until(Duration::from_secs(30), || service.log_view().lines > 0);
            let log = service.log_view();
            report(
                "logs",
                json!({
                    "opened": opened,
                    "first_lines_ms": lines,
                    "lines": log.lines,
                    "bytes": log.bytes,
                    "truncated": log.truncated,
                }),
            );
            // Stop, then Resume in place: the kept lines stay and the stream
            // continues from the last kept time without repeating them.
            // Let the initial tail settle first (no new line for 2 s).
            let mut last = (service.log_view().lines, Instant::now());
            until(Duration::from_secs(20), || {
                let now = service.log_view().lines;
                if now != last.0 {
                    last = (now, Instant::now());
                }
                last.1.elapsed() > Duration::from_secs(2)
            });
            service.log_action(crate::live::LogAction::Stop);
            let stopped = until(Duration::from_secs(10), || service.log_view().resumable);
            let kept = service.log_view().lines;
            service.log_action(crate::live::LogAction::Resume);
            let resumed = until(Duration::from_secs(10), || service.log_view().stoppable);
            std::thread::sleep(Duration::from_secs(5));
            let after = service.log_view();
            // Identical non-empty page lines (timestamped): repeats a resume
            // would add. Counted, never printed.
            let mut seen = std::collections::HashSet::new();
            let repeated = after
                .text
                .lines()
                .filter(|l| !l.trim().is_empty() && !seen.insert(*l))
                .count();
            report(
                "log_resume",
                json!({
                    "resumable_ms": stopped,
                    "kept_lines": kept,
                    "streaming_again_ms": resumed,
                    "lines_after_5s": after.lines,
                    "repeated_page_lines": repeated,
                    "page_lines": after.text.lines().count(),
                    "status": after.status.split(" · ").next().unwrap_or_default(),
                }),
            );
            service.close_logs();
        }
    }

    // Deployments in the same scope.
    let switched = Instant::now();
    service.scope(Kind::Deployments, saved.namespaces.clone());
    let deployments = until(Duration::from_secs(60), || {
        let v = service.view();
        matches!(v.resource_state, Some(kithscope_kube::State::Ready))
            && !v.deployment_replicas.is_empty()
    });
    report(
        "deployments",
        json!({
            "ready_ms": deployments,
            "since_switch_ms": switched.elapsed().as_millis(),
            "rows": service.view().rows.len(),
            "with_usage_ms": until(Duration::from_secs(45), || {
                service.view().rows.iter().any(|row| row.cpu_reported || row.memory_reported)
            }),
            "rows_with_usage": service.view().rows.iter().filter(|r| r.cpu_reported || r.memory_reported).count(),
        }),
    );

    // Watch stability: back on Pods, nothing blanks for 30 seconds.
    service.scope(Kind::Pods, saved.namespaces.clone());
    until(Duration::from_secs(60), || {
        matches!(
            service.view().resource_state,
            Some(kithscope_kube::State::Ready)
        )
    });
    let watched = Instant::now();
    let (mut blank, mut errors, first_revision) = (0, 0, service.view().revision);
    while watched.elapsed() < Duration::from_secs(30) {
        let v = service.view();
        blank += usize::from(v.rows.is_empty());
        errors += usize::from(v.connection_error.is_some());
        std::thread::sleep(Duration::from_millis(100));
    }
    let v = service.view();
    report(
        "watch",
        json!({
            "seconds": 30,
            "blank_samples": blank,
            "error_samples": errors,
            "revisions": v.revision.saturating_sub(first_revision),
            "rows": v.rows.len(),
            "metrics": format!("{:?}", v.metrics),
        }),
    );
    assert_eq!(blank, 0, "a watch emptied the known list");
    service.disconnect();
    report("total", json!({"seconds": start.elapsed().as_secs()}));

    // Generic discovery and a few lists, as All resource types uses them.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let connection = Connection::load(&saved.path, &saved.context, 1)
            .await
            .expect("connection");
        report(
            "server",
            json!({"version": connection.server_version().await.ok()}),
        );
        let metrics = connection.metrics(false, None, 1, 300).await;
        report(
            "metric_labels",
            json!({
                "samples": metrics.resources.len(),
                "with_labels": metrics.resources.iter().filter(|m| !m.labels.is_empty()).count(),
                "state": format!("{:?}", metrics.state),
            }),
        );
        let began = Instant::now();
        let discovery = connection.discover_resources(1).await;
        report(
            "discovery",
            json!({
                "ms": began.elapsed().as_millis(),
                "types": discovery.resources.len(),
                "failures": discovery.failures.len(),
                "listable": discovery.resources.iter().filter(|r| r.supports("list")).count(),
            }),
        );
        let namespace = saved.namespaces.first().map(String::as_str);
        for kind in [
            "Service",
            "ConfigMap",
            "Event",
            "ReplicaSet",
            "Ingress",
            "Node",
        ] {
            let Some(resource) = discovery
                .resources
                .iter()
                .find(|r| r.kind == kind && r.supports("list"))
            else {
                continue;
            };
            let scope = if resource.namespaced { namespace } else { None };
            let began = Instant::now();
            let result = connection
                .resource_list(resource, scope, &ResourceQuery::default(), 1)
                .await;
            report(
                "list",
                json!({
                    "kind": kind,
                    "ms": began.elapsed().as_millis(),
                    "objects": result.as_ref().map(|l| l.objects.len()).ok(),
                    "error": result.err().map(|e| format!("{:?}", e.kind)),
                }),
            );
        }
        // Workload sums as the StatefulSet, DaemonSet and ReplicaSet lists show them.
        let began = Instant::now();
        let (_, status, _, usage) = crate::overview_metrics::read(
            connection.clone(),
            saved.namespaces.clone(),
            1,
            true,
        )
        .await;
        let usage_ms = began.elapsed().as_millis();
        let stamp = kithscope_kube::Stamp {
            connection: connection.id.clone(),
            epoch: 1,
            generation: 1,
        };
        for kind in ["StatefulSet", "DaemonSet", "ReplicaSet"] {
            let Some(resource) = discovery
                .resources
                .iter()
                .find(|r| r.group == "apps" && r.kind == kind && r.supports("list"))
            else {
                continue;
            };
            let objects = connection
                .resource_list(resource, namespace, &ResourceQuery::default(), 1)
                .await
                .map(|l| l.objects)
                .unwrap_or_default();
            let rows: Vec<_> = objects
                .iter()
                .filter_map(|o| kithscope_kube::backend::resource_row(&stamp, resource, o).ok())
                .collect();
            let summed = rows
                .iter()
                .filter(|row| {
                    row.selector.as_ref().is_some_and(|selector| {
                        usage.iter().any(|((ns, _), sample)| {
                            Some(ns) == row.namespace.as_ref()
                                && sample.cpu_cores.is_some()
                                && selector.iter().all(|(k, v)| sample.labels.get(k) == Some(v))
                        })
                    })
                })
                .count();
            report(
                "workload_usage",
                json!({
                    "kind": kind,
                    "read_ms": usage_ms,
                    "status": format!("{status:?}"),
                    "rows": rows.len(),
                    "with_selector": rows.iter().filter(|r| r.selector.is_some()).count(),
                    "summed": summed,
                }),
            );
        }
        // Node usage as the Nodes list and inspector show it.
        if let Some(resource) = discovery
            .resources
            .iter()
            .find(|r| r.group.is_empty() && r.kind == "Node" && r.supports("list"))
        {
            let began = Instant::now();
            let metrics = connection.metrics(true, None, 1, 300).await;
            let metrics_ms = began.elapsed().as_millis();
            let nodes = connection
                .resource_list(resource, None, &ResourceQuery::default(), 1)
                .await
                .map(|l| l.objects)
                .unwrap_or_default();
            let stamp = kithscope_kube::Stamp {
                connection: connection.id.clone(),
                epoch: 1,
                generation: 1,
            };
            let rows: Vec<_> = nodes
                .iter()
                .filter_map(|n| kithscope_kube::backend::resource_row(&stamp, resource, n).ok())
                .collect();
            report(
                "node_usage",
                json!({
                    "metrics_ms": metrics_ms,
                    "state": format!("{:?}", metrics.state),
                    "samples": metrics.resources.len(),
                    "nodes": rows.len(),
                    "with_allocatable": rows.iter().filter(|r| r.allocatable_cpu_milli.is_some() && r.allocatable_memory_bytes.is_some()).count(),
                    "with_sample": rows.iter().filter(|r| metrics.resources.iter().any(|m| m.name == r.name && m.usage.cpu_cores.is_some())).count(),
                    "summaries_with_version": rows.iter().filter(|r| r.summary.contains(" · v") || r.summary.starts_with('v')).count(),
                }),
            );
        }
    });
}

/// A crash-looping Pod's live logs keep following its restarts: the stream
/// ends when the container exits and starts again when it runs, with a
/// `restarted` marker, while Stop stays offered. Read-only (GET logs).
#[test]
#[ignore = "Requires KITHSCOPE_REAL_READONLY naming a saved connection with a crash-looping Pod in scope"]
fn real_cluster_crash_looping_logs_keep_following() {
    let name = std::env::var("KITHSCOPE_REAL_READONLY").expect("explicit saved connection name");
    let saved = saved(&name);
    let service = Service::new();
    service.connect(
        saved.path.clone(),
        saved.context.clone(),
        saved.namespaces.clone(),
    );
    until(Duration::from_secs(120), || {
        matches!(
            service.view().resource_state,
            Some(kithscope_kube::State::Ready)
        )
    });
    let view = service.view();
    let crashing = view
        .rows
        .iter()
        .filter(|row| row.status.contains("CrashLoop") || row.restarts > 0)
        // A Pod waiting in CrashLoopBackOff first, then the most restarts.
        .max_by_key(|row| (row.status.contains("CrashLoop"), row.restarts))
        .and_then(|row| view.targets.iter().find(|t| t.uid == row.uid).cloned())
        .expect("a crash-looping Pod in scope");
    let restarts_before = view
        .rows
        .iter()
        .find(|row| row.uid == crashing.uid)
        .map_or(0, |row| row.restarts);
    service.inspect(Some(crashing.clone()));
    until(Duration::from_secs(30), || {
        service.view().detail_uid.as_deref() == Some(crashing.uid.as_str())
    });
    let v = service.view();
    let container = v
        .container_choices
        .get(&crashing.uid)
        .and_then(|c| c.first().cloned())
        .or_else(|| v.containers.first().cloned())
        .expect("a container");
    assert!(service.open_logs(crashing.clone(), container, false));
    let started = Instant::now();
    let mut stop_always = true;
    let mut ended_seen = false;
    let mut most_markers = 0;
    // Long enough for the kubelet's backoff (at most 5 minutes) to restart
    // the container at least twice more.
    while started.elapsed() < Duration::from_secs(660) {
        let log = service.log_view();
        stop_always &= log.stoppable;
        ended_seen |= log.status.starts_with("End of available stream");
        most_markers = most_markers.max(
            log.markers
                .iter()
                .filter(|m| matches!(m.change, crate::workload_logs::Change::Restarted))
                .count(),
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    let restarts_after = service
        .view()
        .rows
        .iter()
        .find(|row| row.uid == crashing.uid)
        .map_or(0, |row| row.restarts);
    let log = service.log_view();
    report(
        "crash_loop_logs",
        json!({
            "pod_restarts_during": restarts_after.saturating_sub(restarts_before),
            "crash_loop_status": view.rows.iter().any(|r| r.uid == crashing.uid && r.status.contains("CrashLoop")),
            "restarted_markers": most_markers,
            "stop_offered_throughout": stop_always,
            "ended_shown": ended_seen,
            "lines": log.lines,
            "status": log.status.split(" · ").next().unwrap_or_default(),
        }),
    );
    if restarts_after > restarts_before {
        assert!(
            most_markers > 0,
            "the Pod restarted but the log did not follow it"
        );
    }
    assert!(stop_always, "the session stopped following");
    service.close_logs();
}
