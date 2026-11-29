//! Derived configured Pod budgets, reusing the existing init/sidecar/overhead
//! calculation. These are not live usage or a scheduler admission simulation.
use super::*;
use k8s_openapi::api::core::v1::Pod;

fn amount(value: f64, memory: bool) -> String {
    if memory {
        for (unit, size) in [
            ("GiB", 1024_f64.powi(3)),
            ("MiB", 1024_f64.powi(2)),
            ("KiB", 1024_f64),
        ] {
            if value >= size {
                return format!("{:.2} {unit}", value / size);
            }
        }
        format!("{value} B")
    } else if value > 0. && value < 0.001 {
        format!("{value:.3e} cores")
    } else {
        format!(
            "{} cores",
            format!("{value:.3}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    }
}
fn comparison(total: Option<f64>, raw: Option<&str>, memory: bool) -> String {
    let capacity = raw.and_then(crate::metrics::quantity);
    let allocatable = raw.unwrap_or("not reported");
    let Some(total) = total else {
        return format!("Unbounded or unavailable · allocatable {allocatable}");
    };
    let percent = capacity
        .filter(|v| *v > 0.)
        .map(|v| total / v * 100.)
        .filter(|v| v.is_finite())
        .map(|percent| {
            if percent == 0. {
                "0%".into()
            } else if percent < 0.1 {
                "< 0.1%".into()
            } else {
                format!("{percent:.1}%")
            }
        });
    format!(
        "≈ {} · allocatable {allocatable}{}",
        amount(total, memory),
        percent.map_or(String::new(), |p| format!(" · {p}"))
    )
}
fn budgets(node: &Value, rows: &[Value]) -> Vec<(String, String)> {
    let mut totals = [Some(0_f64); 4];
    for row in rows.iter().filter(|p| {
        !matches!(
            p.pointer("/status/phase").and_then(Value::as_str),
            Some("Succeeded" | "Failed")
        )
    }) {
        let pod = serde_json::from_value::<Pod>(row.clone())
            .ok()
            .filter(|p| p.spec.as_ref().is_some_and(|s| !s.containers.is_empty()));
        let values = pod
            .as_ref()
            .map(|p| {
                let (requests, limits) = crate::metrics::effective_pod_budget(p);
                [
                    requests.cpu_cores,
                    requests.memory_bytes,
                    limits.cpu_cores,
                    limits.memory_bytes,
                ]
            })
            .unwrap_or([None; 4]);
        for (total, value) in totals.iter_mut().zip(values) {
            *total = total
                .zip(value)
                .map(|(a, b)| a + b)
                .filter(|v| v.is_finite());
        }
    }
    let mut observations = Vec::new();
    for (i, name, key, memory) in [
        (0, "Configured CPU requests", "cpu", false),
        (1, "Configured memory requests", "memory", true),
        (2, "Configured CPU limits", "cpu", false),
        (3, "Configured memory limits", "memory", true),
    ] {
        observations.push((
            name.into(),
            comparison(
                totals[i],
                node.pointer(&format!("/status/allocatable/{key}"))
                    .and_then(Value::as_str),
                memory,
            ),
        ));
    }
    observations
}
pub(super) async fn collect(
    connection: &Connection,
    target: &ResourceTarget,
    discovery: &DiscoverySnapshot,
    node: &Value,
    result: &mut Relationships,
) {
    let Some(resource) = discovered(discovery, "v1", "Pod") else {
        unavailable(
            result,
            "Assigned Pods and budgets",
            "Pods were not discovered on this connection.",
        );
        return;
    };
    match connection
        .resource_list(
            &resource,
            None,
            &ResourceQuery {
                fields: format!("spec.nodeName={}", target.name),
                ..Default::default()
            },
            target.stamp.generation,
        )
        .await
    {
        Ok(list) => {
            let rows: Vec<_> = list
                .objects
                .into_iter()
                .filter(|p| p["spec"]["nodeName"].as_str() == Some(&target.name))
                .collect();
            result.observations.push((
                "Assigned Pods".into(),
                bounded_summary(&pod_observation(&rows)),
            ));
            result.observations.extend(budgets(node, &rows));
            add_links(target, &resource, rows, "node assignment", result);
        }
        Err(error) => unavailable(result, "Assigned Pods and budgets", &error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn value<'a>(facts: &'a [(String, String)], name: &str) -> &'a str {
        &facts.iter().find(|f| f.0 == name).unwrap().1
    }
    #[tokio::test]
    async fn assigned_pod_read_is_single_bounded_query_and_denial_is_unavailable() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let denied = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicUsize::new(0));
        let d = denied.clone();
        let r = reads.clone();
        let node = json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"worker","uid":"node-u","resourceVersion":"n1"},"status":{"allocatable":{"cpu":"4","memory":"8Gi"}}});
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), "GET");
            let body = if request.uri().path() == "/api/v1/nodes/worker" {
                node.clone()
            } else {
                assert_eq!(request.uri().path(), "/api/v1/pods");
                assert!(request.uri().query().unwrap().contains("fieldSelector="));
                assert!(request.uri().query().unwrap().contains("spec.nodeName"));
                r.fetch_add(1, Ordering::SeqCst);
                if d.load(Ordering::SeqCst) {
                    return (403,serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Status","reason":"Forbidden","code":403})).unwrap());
                }
                let pod = |name: &str, node: &str, phase: &str| json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"test","uid":format!("pod-{name}"),"resourceVersion":"p1"},"spec":{"nodeName":node,"containers":[{"name":"app","resources":{"requests":{"cpu":"500m","memory":"64Mi"}}}]},"status":{"phase":phase}});
                json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"p1"},"items":[pod("active","worker","Running"),pod("done","worker","Succeeded"),pod("foreign","other-node","Running")]})
            };
            (200, serde_json::to_vec(&body).unwrap())
        });
        let target = ResourceTarget {
            stamp: connection.stamp(1),
            resource: ResourceType {
                version: "v1".into(),
                plural: "nodes".into(),
                kind: "Node".into(),
                ..Default::default()
            },
            namespace: None,
            name: "worker".into(),
            uid: "node-u".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(1),
            resources: vec![ResourceType {
                version: "v1".into(),
                kind: "Pod".into(),
                plural: "pods".into(),
                namespaced: true,
                ..Default::default()
            }],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert!(value(&result.observations, "Configured CPU requests").contains("0.5 cores"));
        assert_eq!(
            result
                .references
                .iter()
                .filter(|r| r.role == "node assignment")
                .count(),
            2
        );
        denied.store(true, Ordering::SeqCst);
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(result.incomplete);
        assert!(
            result
                .observations
                .iter()
                .any(|o| o.0 == "Assigned Pods and budgets unavailable")
        );
        assert!(
            !result
                .observations
                .iter()
                .any(|o| o.0 == "Configured CPU requests")
        );
    }
    #[test]
    fn budgets_keep_zero_missing_terminal_exclusion_and_init_peaks() {
        let node = json!({"status":{"allocatable":{"cpu":"4","memory":"8Gi"}}});
        let row = json!({"apiVersion":"v1","kind":"Pod","spec":{"containers":[{"name":"app","resources":{"requests":{"cpu":"100m","memory":"128Mi"}}}],"initContainers":[{"name":"setup","resources":{"requests":{"cpu":"1"}}}],"overhead":{"cpu":"50m"}},"status":{"phase":"Running"}});
        let mut terminal = row.clone();
        terminal["status"]["phase"] = json!("Succeeded");
        let facts = budgets(&node, &[row, terminal]);
        assert!(value(&facts, "Configured CPU requests").contains("1.05 cores"));
        assert!(value(&facts, "Configured CPU requests").contains("26.2%"));
        assert!(value(&facts, "Configured memory limits").contains("Unbounded or unavailable"));
        let empty = budgets(&node, &[]);
        assert!(value(&empty, "Configured CPU requests").contains("0 cores"));
        assert!(value(&empty, "Configured CPU requests").contains("0%"));
        let invalid = budgets(&node, &[json!({"spec":{}})]);
        assert!(value(&invalid, "Configured CPU requests").contains("unavailable"));
        assert!(!comparison(Some(0.), Some("0"), false).contains('%'));
        assert!(!comparison(Some(1.), None, false).contains('%'));
        assert!(comparison(Some(0.001), Some("1000000"), false).contains("< 0.1%"));
    }
}
