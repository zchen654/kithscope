//! Small, explicit visual-review fixtures copied from the approved prototype.
//!
//! These are never inferred Kubernetes facts. Detail lookup requires an exact
//! demo identity; the large generated performance fixtures have no such detail.
use kithscope_core::PodRow;

#[derive(Clone, Debug)]
pub struct Owner {
    pub kind: &'static str,
    pub name: &'static str,
}

#[derive(Clone, Debug)]
pub struct Termination {
    pub reason: &'static str,
    pub exit_code: i32,
    pub minutes_ago: u64,
}

#[derive(Clone, Debug)]
pub struct Container {
    pub name: &'static str,
    pub image: &'static str,
    pub state: &'static str,
    pub ready: bool,
    pub restarts: u32,
    pub init: bool,
    pub ports: &'static [u16],
    pub last_termination: Option<Termination>,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub event_type: &'static str,
    pub reason: &'static str,
    pub message: &'static str,
    pub count: u32,
    pub last_seen_minutes: u64,
}

#[derive(Clone, Debug)]
pub struct DemoDetail {
    pub owner_chain: Vec<Owner>,
    pub containers: Vec<Container>,
    pub issue_title: Option<&'static str>,
    pub issue_message: Option<String>,
    pub events: Vec<Event>,
    pub yaml: String,
    pub metrics_available: bool,
}

struct Row {
    name: &'static str,
    status: &'static str,
    node: &'static str,
    cpu: u32,
    memory: u32,
    age_minutes: u64,
    restarts: u32,
    last_restart_minutes: Option<u64>,
}

const ROWS: [Row; 13] = [
    Row {
        name: "api-gateway-6f9c7b-x2h8n",
        status: "Running",
        node: "worker-01",
        cpu: 18,
        memory: 64,
        age_minutes: 2880,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "api-gateway-6f9c7b-z7m2q",
        status: "Running",
        node: "worker-02",
        cpu: 21,
        memory: 68,
        age_minutes: 2880,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "checkout-api-7d8f5c-9fpx3",
        status: "CrashLoopBackOff",
        node: "worker-03",
        cpu: 0,
        memory: 8,
        age_minutes: 14,
        restarts: 12,
        last_restart_minutes: Some(2),
    },
    Row {
        name: "checkout-api-7d8f5c-c8d7r",
        status: "Running",
        node: "worker-01",
        cpu: 43,
        memory: 128,
        age_minutes: 42,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "checkout-api-7d8f5c-m2q6z",
        status: "Running",
        node: "worker-02",
        cpu: 38,
        memory: 121,
        age_minutes: 39,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "daily-report-29145820-k2m7p",
        status: "Pending",
        node: "",
        cpu: 0,
        memory: 0,
        age_minutes: 2,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "ledger-api-84c9d7-r5x2m",
        status: "Init:CrashLoopBackOff",
        node: "worker-02",
        cpu: 0,
        memory: 0,
        age_minutes: 9,
        restarts: 6,
        last_restart_minutes: Some(1),
    },
    Row {
        name: "payment-worker-5b7d9c-k9p4r",
        status: "Running",
        node: "worker-02",
        cpu: 82,
        memory: 192,
        age_minutes: 1440,
        restarts: 1,
        last_restart_minutes: Some(1310),
    },
    Row {
        name: "payment-worker-5b7d9c-v3t8n",
        status: "Running",
        node: "worker-03",
        cpu: 76,
        memory: 184,
        age_minutes: 1440,
        restarts: 3,
        last_restart_minutes: Some(4),
    },
    Row {
        name: "redis-0",
        status: "Running",
        node: "worker-01",
        cpu: 12,
        memory: 256,
        age_minutes: 8640,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "scheduler-75d6f4-h8n2q",
        status: "Running",
        node: "worker-03",
        cpu: 5,
        memory: 48,
        age_minutes: 4320,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "webhook-6c5b8d-p4q7r",
        status: "Running",
        node: "worker-01",
        cpu: 14,
        memory: 72,
        age_minutes: 5760,
        restarts: 0,
        last_restart_minutes: None,
    },
    Row {
        name: "webhook-6c5b8d-w9t3v",
        status: "Running",
        node: "worker-02",
        cpu: 16,
        memory: 76,
        age_minutes: 5760,
        restarts: 0,
        last_restart_minutes: None,
    },
];

pub fn pods(now: u64) -> Vec<PodRow> {
    ROWS.iter()
        .map(|r| PodRow {
            uid: format!("demo-uid-{}", r.name),
            name: r.name.into(),
            namespace: "payments".into(),
            status: r.status.into(),
            ready: r.status == "Running",
            restarts: r.restarts,
            last_restart: r
                .last_restart_minutes
                .map(|minutes| now.saturating_sub(minutes * 60)),
            cpu_milli: r.cpu,
            memory_mib: r.memory,
            cpu_reported: false,
            memory_reported: false,
            created_at_ns: None,
            node: r.node.into(),
            created_at: now.saturating_sub(r.age_minutes * 60),
            scheduling_failure: r.name == "daily-report-29145820-k2m7p",
            deleting_since: None,
            attachable: false,
            resource_version: None,
            previous_container: None,
        })
        .collect()
}

fn running(name: &'static str, image: &'static str, ports: &'static [u16]) -> Container {
    Container {
        name,
        image,
        state: "Running",
        ready: true,
        restarts: 0,
        init: false,
        ports,
        last_termination: None,
    }
}

fn deployment(name: &'static str, replica_set: &'static str) -> Vec<Owner> {
    vec![
        Owner {
            kind: "ReplicaSet",
            name: replica_set,
        },
        Owner {
            kind: "Deployment",
            name,
        },
    ]
}

fn known(pod: &PodRow) -> bool {
    pod.namespace == "payments"
        && pod.uid.strip_prefix("demo-uid-") == Some(pod.name.as_str())
        && ROWS.iter().any(|r| r.name == pod.name)
}

/// App-container readiness; init containers are deliberately excluded.
pub fn ready_text(pod: &PodRow) -> String {
    if known(pod) && pod.name.starts_with("webhook-") {
        "2/2".into()
    } else if pod.ready {
        "1/1".into()
    } else {
        "0/1".into()
    }
}

/// Unknown values for the two unstarted fixtures are not observed zero metrics.
/// This lookup does not construct inspector details or YAML in a table render.
pub fn metrics_available(pod: &PodRow) -> bool {
    !known(pod)
        || !matches!(
            pod.name.as_str(),
            "daily-report-29145820-k2m7p" | "ledger-api-84c9d7-r5x2m"
        )
}

pub fn detail(pod: &PodRow) -> Option<DemoDetail> {
    if !known(pod) {
        return None;
    }
    let mut result = DemoDetail {
        owner_chain: Vec::new(),
        containers: Vec::new(),
        issue_title: None,
        issue_message: None,
        events: Vec::new(),
        yaml: String::new(),
        metrics_available: true,
    };
    match pod.name.as_str() {
        "api-gateway-6f9c7b-x2h8n" | "api-gateway-6f9c7b-z7m2q" => {
            result.owner_chain = deployment("api-gateway", "api-gateway-6f9c7b");
            result.containers.push(running(
                "api-gateway",
                "registry.example.com/api-gateway:2.4.0",
                &[8443],
            ));
        }
        "checkout-api-7d8f5c-9fpx3" | "checkout-api-7d8f5c-c8d7r" | "checkout-api-7d8f5c-m2q6z" => {
            result.owner_chain = deployment("checkout-api", "checkout-api-7d8f5c");
            let mut c = running(
                "checkout-api",
                "registry.example.com/checkout:1.8.2",
                &[8080],
            );
            if pod.name.ends_with("9fpx3") {
                c.state = "Waiting · CrashLoopBackOff";
                c.ready = false;
                c.restarts = 12;
                c.last_termination = Some(Termination {
                    reason: "Error",
                    exit_code: 1,
                    minutes_ago: 2,
                });
                result.issue_title = Some("Container keeps restarting");
                result.issue_message = Some("checkout-api exited 1 (Error) 2m ago. 12 restarts. The current request returns the last terminated instance while the container waits.".into());
                result.events = vec![
                    Event {
                        event_type: "Warning",
                        reason: "BackOff",
                        message: "Back-off restarting failed container checkout-api in pod checkout-api-7d8f5c-9fpx3",
                        count: 58,
                        last_seen_minutes: 0,
                    },
                    Event {
                        event_type: "Normal",
                        reason: "Pulled",
                        message: "Container image registry.example.com/checkout:1.8.2 already present on machine",
                        count: 13,
                        last_seen_minutes: 2,
                    },
                ];
            }
            result.containers.push(c);
        }
        "daily-report-29145820-k2m7p" => {
            result.owner_chain = vec![
                Owner {
                    kind: "Job",
                    name: "daily-report-29145820",
                },
                Owner {
                    kind: "CronJob",
                    name: "daily-report",
                },
            ];
            let mut c = running("report", "registry.example.com/report:1.3.0", &[]);
            c.state = "Not started";
            c.ready = false;
            result.containers.push(c);
            result.metrics_available = false;
            result.issue_title = Some("Pod cannot be scheduled");
            result.issue_message = Some("0/3 nodes are available: 3 Insufficient memory. Requests: 500m CPU · 2 GiB memory.".into());
            result.events.push(Event { event_type: "Warning", reason: "FailedScheduling", message: "0/3 nodes are available: 3 Insufficient memory. preemption: 0/3 nodes are available: 3 No preemption victims found for incoming pod.", count: 4, last_seen_minutes: 1 });
        }
        "ledger-api-84c9d7-r5x2m" => {
            result.owner_chain = deployment("ledger-api", "ledger-api-84c9d7");
            let mut init = running("migrate", "registry.example.com/ledger-migrate:3.2.0", &[]);
            init.state = "Waiting · CrashLoopBackOff";
            init.ready = false;
            init.init = true;
            init.restarts = 6;
            init.last_termination = Some(Termination {
                reason: "Error",
                exit_code: 1,
                minutes_ago: 1,
            });
            let mut app = running(
                "ledger-api",
                "registry.example.com/ledger-api:3.2.0",
                &[8080],
            );
            app.state = "Waiting · PodInitializing";
            app.ready = false;
            result.containers = vec![init, app];
            result.metrics_available = false;
            result.issue_title = Some("Init container keeps restarting");
            result.issue_message = Some("migrate (init) exited 1 (Error) 1m ago. 6 restarts. The app container is waiting for initialization.".into());
            result.events.push(Event { event_type: "Warning", reason: "BackOff", message: "Back-off restarting failed container migrate in pod ledger-api-84c9d7-r5x2m", count: 21, last_seen_minutes: 1 });
        }
        "payment-worker-5b7d9c-k9p4r" | "payment-worker-5b7d9c-v3t8n" => {
            result.owner_chain = deployment("payment-worker", "payment-worker-5b7d9c");
            let recent = pod.name.ends_with("v3t8n");
            let mut c = running(
                "payment-worker",
                "registry.example.com/payment-worker:4.0.1",
                &[],
            );
            c.restarts = if recent { 3 } else { 1 };
            c.last_termination = Some(Termination {
                reason: "OOMKilled",
                exit_code: 137,
                minutes_ago: if recent { 4 } else { 1310 },
            });
            result.containers.push(c);
            if recent {
                result.issue_title = Some("Recently recovered");
                result.issue_message = Some("payment-worker is running and ready. It last exited 137 (OOMKilled) 4m ago. Review the previous instance's logs and its 256 MiB memory limit.".into());
                result.events.push(Event {
                    event_type: "Normal",
                    reason: "Started",
                    message: "Started container payment-worker",
                    count: 3,
                    last_seen_minutes: 4,
                });
            }
        }
        "redis-0" => {
            result.owner_chain.push(Owner {
                kind: "StatefulSet",
                name: "redis",
            });
            result.containers.push(running(
                "redis",
                "registry.example.com/redis:7.2.5",
                &[6379],
            ));
        }
        "scheduler-75d6f4-h8n2q" => {
            result.owner_chain = deployment("scheduler", "scheduler-75d6f4");
            result.containers.push(running(
                "scheduler",
                "registry.example.com/scheduler:1.1.0",
                &[],
            ));
        }
        "webhook-6c5b8d-p4q7r" | "webhook-6c5b8d-w9t3v" => {
            result.owner_chain = deployment("webhook", "webhook-6c5b8d");
            result.containers = vec![
                running("webhook", "registry.example.com/webhook:0.9.3", &[9443]),
                running("envoy", "registry.example.com/envoy:1.31.2", &[15090]),
            ];
        }
        _ => return None,
    }
    result.yaml = manifest(pod, &result);
    Some(result)
}

fn manifest(pod: &PodRow, detail: &DemoDetail) -> String {
    let mut yaml = format!(
        "# Explicit sample manifest · no cluster connection\napiVersion: v1\nkind: Pod\nmetadata:\n  name: {}\n  namespace: {}\n",
        pod.name, pod.namespace
    );
    if let Some(owner) = detail.owner_chain.first() {
        let api = if matches!(owner.kind, "Job" | "CronJob") {
            "batch/v1"
        } else {
            "apps/v1"
        };
        yaml.push_str(&format!("  ownerReferences:\n    - apiVersion: {api}\n      kind: {}\n      name: {}\n      uid: sample-owner-{}\n      controller: true\n", owner.kind, owner.name, owner.name));
    }
    yaml.push_str("spec:\n");
    if !pod.node.is_empty() {
        yaml.push_str(&format!("  nodeName: {}\n", pod.node));
    }
    for (init, key) in [(true, "initContainers"), (false, "containers")] {
        if !detail.containers.iter().any(|c| c.init == init) {
            continue;
        }
        yaml.push_str(&format!("  {key}:\n"));
        for c in detail.containers.iter().filter(|c| c.init == init) {
            yaml.push_str(&format!(
                "    - name: {}\n      image: {}\n",
                c.name, c.image
            ));
            if !c.ports.is_empty() {
                yaml.push_str("      ports:\n");
                for port in c.ports {
                    yaml.push_str(&format!("        - containerPort: {port}\n"));
                }
            }
            if c.name == "report" {
                yaml.push_str("      resources:\n        requests:\n          cpu: 500m\n          memory: 2Gi\n");
            } else if c.name == "payment-worker" {
                yaml.push_str("      resources:\n        limits:\n          memory: 256Mi\n");
            }
        }
    }
    yaml
}

#[cfg(test)]
mod tests {
    use super::*;
    use kithscope_core::Attention;

    const NOW: u64 = 10_000_000;

    #[test]
    fn visual_fixture_has_thirteen_pods_and_four_attention_cases() {
        let rows = pods(NOW);
        assert_eq!(rows.len(), 13);
        assert!(rows.iter().all(|p| p.namespace == "payments"));
        assert_eq!(
            rows.iter().filter(|p| p.attention(NOW).is_some()).count(),
            4
        );
        assert_eq!(
            rows.iter()
                .filter(|p| p.attention(NOW) == Some(Attention::Recovered))
                .count(),
            1
        );
        assert_eq!(
            rows.iter()
                .filter(|p| p.attention(NOW) == Some(Attention::Active))
                .count(),
            3
        );
    }

    #[test]
    fn old_restart_stays_healthy_and_recent_restart_preserves_running() {
        let rows = pods(NOW);
        let old = rows.iter().find(|p| p.name.ends_with("k9p4r")).unwrap();
        let recent = rows.iter().find(|p| p.name.ends_with("v3t8n")).unwrap();
        assert_eq!(old.restarts, 1);
        assert_eq!(old.attention(NOW), None);
        assert_eq!(recent.status, "Running");
        assert!(recent.ready);
        assert_eq!(recent.attention(NOW), Some(Attention::Recovered));
    }

    #[test]
    fn init_restarts_and_multi_container_readiness_are_explicit() {
        let rows = pods(NOW);
        let ledger = rows.iter().find(|p| p.name.starts_with("ledger")).unwrap();
        let d = detail(ledger).unwrap();
        assert_eq!(d.containers[0].restarts, 6);
        assert!(d.containers[0].init);
        assert_eq!(ready_text(ledger), "0/1");
        assert!(d.yaml.contains("initContainers:\n"));
        let webhook = rows.iter().find(|p| p.name.starts_with("webhook")).unwrap();
        assert_eq!(ready_text(webhook), "2/2");
    }

    #[test]
    fn unknown_identity_never_inherits_fixture_facts() {
        let mut row = pods(NOW).remove(0);
        row.uid = "replacement-uid".into();
        assert!(detail(&row).is_none());
        assert!(detail(&kithscope_core::fixtures(1, 1, NOW)[0]).is_none());
    }

    #[test]
    fn absent_metrics_are_distinct_from_observed_zero_cpu() {
        let rows = pods(NOW);
        let pending = rows.iter().find(|p| p.status == "Pending").unwrap();
        let crashed = rows
            .iter()
            .find(|p| p.status == "CrashLoopBackOff")
            .unwrap();
        assert!(!detail(pending).unwrap().metrics_available);
        assert!(detail(crashed).unwrap().metrics_available);
        assert_eq!(crashed.cpu_milli, 0);
        assert_eq!(pending.node, "");
        assert!(!detail(pending).unwrap().yaml.contains("nodeName:"));
    }
}
