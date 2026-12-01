//! Bounded, factual presentation data prepared on the Kubernetes service worker.
//! Missing API fields remain unavailable; a Deployment template is not Pod runtime state.
use k8s_openapi::{
    api::core::v1::{ContainerStatus, PodSpec},
    apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference},
};
use kithscope_kube::{Detail, Object};

const MAX_CONTAINERS: usize = 64;
const MAX_CONDITIONS: usize = 32;
const MAX_LABELS: usize = 32;
const MAX_TEXT_BYTES: usize = 2048;
const UNAVAILABLE: &str = "Unavailable";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overview {
    pub detail: crate::detail_model::DetailModel,
    /// Literal environment values for `detail`, shown only on explicit request.
    pub protected: crate::detail_model::ProtectedValues,
    pub kind: String,
    pub facts: Vec<(String, String)>,
    pub conditions: Vec<Condition>,
    pub containers: Vec<Container>,
    pub issue: Option<Issue>,
    /// `key=value` labels, sorted and bounded, for the page's label chips.
    pub labels: Vec<String>,
}
/// The path of the "Controlled by" field `replace_owner_chain` writes.
pub(crate) const OWNER_CHAIN_PATH: &str = "/metadata/ownerReferences (UID-checked chain)";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub name: String,
    pub status: String,
    pub reason: String,
    pub message: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub resources: String,
    pub allocations: Vec<(String, String, String)>,
    pub ports: String,
    /// The declared ports as (name, number, protocol), for forwarding.
    pub port_list: Vec<(String, u16, String)>,
    pub probes: String,
    pub init: bool,
    pub ephemeral: bool,
    pub state: String,
    pub ready: Option<bool>,
    pub restarts: Option<i32>,
    pub previous: Option<String>,
    /// The spec keeps stdin open (`stdin: true`), so Attach can reach it.
    pub stdin: bool,
    /// The spec allocates a TTY for the container's process.
    pub tty: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub title: String,
    pub message: String,
}
fn bounded(text: &str) -> String {
    kithscope_kube::ellipsize(text, MAX_TEXT_BYTES)
}
fn value(text: Option<&str>) -> String {
    text.filter(|text| !text.is_empty())
        .map_or_else(|| UNAVAILABLE.into(), bounded)
}
/// The API omits zero counts, so an absent count is reported as absent rather
/// than invented, and never reads "Unavailable replicas: Unavailable".
const NOT_REPORTED: &str = "Not reported";
fn count(number: Option<i32>) -> String {
    number.map_or_else(|| NOT_REPORTED.into(), |number| number.to_string())
}
fn fact(facts: &mut Vec<(String, String)>, name: &str, text: impl AsRef<str>) {
    facts.push((name.into(), bounded(text.as_ref())));
}
fn base(kind: &str, meta: &ObjectMeta) -> Overview {
    let mut result = Overview {
        detail: Default::default(),
        protected: Default::default(),
        kind: kind.into(),
        facts: Vec::new(),
        conditions: Vec::new(),
        containers: Vec::new(),
        issue: None,
        labels: meta
            .labels
            .iter()
            .flatten()
            .take(MAX_LABELS)
            .map(|(key, value)| bounded(&format!("{key}={value}")))
            .collect(),
    };
    for (name, text) in [
        ("Namespace", meta.namespace.as_deref()),
        ("UID", meta.uid.as_deref()),
        ("Resource version", meta.resource_version.as_deref()),
    ] {
        fact(&mut result.facts, name, value(text));
    }
    fact(
        &mut result.facts,
        "Created",
        meta.creation_timestamp
            .as_ref()
            .map_or_else(|| UNAVAILABLE.into(), |time| time.0.to_string()),
    );
    fact(
        &mut result.facts,
        "Controlled by",
        owner_chain(meta.owner_references.as_deref().unwrap_or_default()),
    );
    result
}
fn owner_chain(owners: &[OwnerReference]) -> String {
    if owners.is_empty() {
        return "None recorded".into();
    }
    let mut description = owners
        .iter()
        .take(8)
        .map(|owner| format!("{} {}", bounded(&owner.kind), bounded(&owner.name)))
        .collect::<Vec<_>>()
        .join(" → ");
    if owners.len() > 8 {
        description.push_str(" → …");
    }
    bounded(&description)
}
/// The service already fetched this UID-checked controller chain; preserve it
/// as structured facts rather than parsing the diagnostic text.
pub(crate) fn replace_owner_chain(overview: &mut Overview, owners: &[OwnerReference]) {
    if let Some((_, value)) = overview
        .facts
        .iter_mut()
        .find(|(name, _)| name == "Controlled by")
    {
        *value = owner_chain(owners);
    }
    if overview
        .detail
        .sections
        .iter()
        .map(crate::detail_model::DetailSection::cell_count)
        .sum::<usize>()
        >= crate::detail_model::MAX_FIELDS
        && let Some(section) = overview
            .detail
            .sections
            .iter_mut()
            .rev()
            .find(|s| s.advanced && !s.fields.is_empty())
    {
        section.fields.pop();
        overview.detail.limited = true;
    }
    // Each owner opens by name and UID; a Node (a static Pod's) is cluster-scoped.
    let namespace = overview
        .facts
        .iter()
        .find(|(name, _)| name == "Namespace")
        .map(|(_, value)| value.clone())
        .filter(|value| value != UNAVAILABLE);
    overview.detail.owners = owners
        .iter()
        .take(8)
        .map(|owner| {
            overview.detail.link(
                &owner.api_version,
                &owner.kind,
                namespace.as_deref().filter(|_| owner.kind != "Node"),
                &owner.name,
                Some(&owner.uid),
            )
        })
        .take_while(|link| *link != 0)
        .collect();
    let link = overview.detail.owners.first().copied().unwrap_or(0);
    if let Some(section) = overview.detail.sections.first_mut() {
        section.fields.retain(|f| f.name != "Controlled by");
        section.fields.push(crate::detail_model::DetailField {
            id: 512,
            name: "Controlled by".into(),
            value: if owners.is_empty() {
                MISSING.into()
            } else {
                owner_chain(owners)
            },
            path: OWNER_CHAIN_PATH.into(),
            tone: crate::detail_model::CHAIN.into(),
            group: vec![],
            link,
        });
    }
}
/// What a projection shows for an absent value.
const MISSING: &str = "—";
fn state(status: Option<&ContainerStatus>) -> String {
    let Some(state) = status.and_then(|status| status.state.as_ref()) else {
        return UNAVAILABLE.into();
    };
    if let Some(waiting) = &state.waiting {
        let reason = waiting.reason.as_deref().unwrap_or("reason unavailable");
        return bounded(&format!("Waiting · {reason}"));
    }
    if let Some(running) = &state.running {
        return bounded(
            &running
                .started_at
                .as_ref()
                .map_or_else(|| "Running".into(), |at| format!("Running since {}", at.0)),
        );
    }
    if let Some(terminated) = &state.terminated {
        return bounded(&format!(
            "Terminated · exit {}{}",
            terminated.exit_code,
            terminated
                .reason
                .as_ref()
                .map_or(String::new(), |reason| format!(" · {reason}"))
        ));
    }
    UNAVAILABLE.into()
}
fn previous(status: Option<&ContainerStatus>) -> Option<String> {
    let last = status?.last_state.as_ref()?;
    if let Some(terminated) = &last.terminated {
        let mut description = format!("Terminated · exit {}", terminated.exit_code);
        if let Some(reason) = &terminated.reason {
            description.push_str(&format!(" · {}", bounded(reason)));
        }
        if let Some(at) = &terminated.finished_at {
            // Relative first (what an investigation asks), then a readable
            // UTC time rather than raw RFC 3339.
            description.push_str(&format!(
                " · finished {} ago ({})",
                crate::presentation::age(at.0.as_second().max(0) as u64),
                at.0.strftime("%b %-d, %H:%M:%S UTC")
            ));
        }
        if let Some(message) = &terminated.message {
            description.push_str(&format!(" · {}", bounded(message)));
        }
        return Some(bounded(&description));
    }
    if let Some(waiting) = &last.waiting {
        return Some(bounded(&format!(
            "Waiting · {}",
            value(waiting.reason.as_deref())
        )));
    }
    if last.running.is_some() {
        return Some("Running (previous state reported by API)".into());
    }
    None
}
fn containers(
    spec: Option<&PodSpec>,
    statuses: Option<&[ContainerStatus]>,
    init_statuses: Option<&[ContainerStatus]>,
    ephemeral_statuses: Option<&[ContainerStatus]>,
    template: bool,
) -> Vec<Container> {
    let Some(spec) = spec else {
        return Vec::new();
    };
    let configuration = serde_json::to_value(spec).unwrap_or_default();
    spec.init_containers
        .iter()
        .flatten()
        .map(|c| (c.name.as_str(), c.image.as_deref(), true, false))
        .chain(
            spec.containers
                .iter()
                .map(|c| (c.name.as_str(), c.image.as_deref(), false, false)),
        )
        .chain(
            spec.ephemeral_containers
                .iter()
                .flatten()
                .map(|c| (c.name.as_str(), c.image.as_deref(), false, true)),
        )
        .take(MAX_CONTAINERS)
        .map(|(name, image, init, ephemeral)| {
            let statuses = if init {
                init_statuses
            } else if ephemeral {
                ephemeral_statuses
            } else {
                statuses
            };
            let status = statuses
                .and_then(|items| items.iter().take(MAX_CONTAINERS).find(|s| s.name == name));
            let source = if init {
                "initContainers"
            } else if ephemeral {
                "ephemeralContainers"
            } else {
                "containers"
            };
            let configured = configuration[source]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| c["name"] == name)
                .unwrap_or(&serde_json::Value::Null);
            let summary = crate::detail_model::workloads::summarize(configured);
            Container {
                resources: summary.resources,
                allocations: summary.allocations,
                ports: summary.ports,
                port_list: declared_ports(configured),
                probes: crate::detail_model::workloads::encode_probes(&summary.probe_rows),
                name: bounded(name),
                image: value(image),
                init,
                ephemeral,
                state: if template {
                    "Pod template".into()
                } else {
                    state(status)
                },
                ready: status.map(|s| s.ready),
                restarts: status.map(|s| s.restart_count),
                previous: previous(status),
                stdin: configured["stdin"].as_bool().unwrap_or(false),
                tty: configured["tty"].as_bool().unwrap_or(false),
            }
        })
        .collect()
}

/// The current failure of one container, in words, with the step that helps.
fn container_issue(status: &ContainerStatus) -> Option<Issue> {
    let name = bounded(&status.name);
    let current = status.state.as_ref()?;
    let last_exit = status
        .last_state
        .as_ref()
        .and_then(|state| state.terminated.as_ref())
        .map(|t| match t.reason.as_deref() {
            Some(reason) => format!("last exit {} ({reason})", t.exit_code),
            None => format!("last exit {}", t.exit_code),
        });
    if let Some(waiting) = &current.waiting {
        let reason = waiting.reason.as_deref().unwrap_or("");
        let detail = waiting.message.as_deref().map(bounded);
        let (title, advice) = match reason {
            "CrashLoopBackOff" => (
                format!("Container {name} keeps crashing"),
                "Open Previous logs to read the last run before it exited.",
            ),
            "ImagePullBackOff" | "ErrImagePull" | "InvalidImageName" => (
                format!("Container {name} cannot pull its image"),
                "Check the image name and tag, and the registry credentials.",
            ),
            "CreateContainerConfigError" | "CreateContainerError" => (
                format!("Container {name} cannot start"),
                "Check the referenced ConfigMaps, Secrets and environment.",
            ),
            _ => (format!("Container {name} is waiting"), ""),
        };
        let mut parts = Vec::new();
        if reason == "CrashLoopBackOff" {
            parts.push(format!("Restarted {} times", status.restart_count));
            parts.extend(last_exit);
        } else if let Some(detail) = detail.clone() {
            parts.push(detail);
        } else if !reason.is_empty() {
            parts.push(reason.to_owned());
        }
        let mut message = parts.join(" · ");
        if !advice.is_empty() {
            if !message.is_empty() {
                message.push_str(". ");
            }
            message.push_str(advice);
        }
        return Some(Issue {
            title: bounded(&title),
            message: if message.is_empty() {
                value(None)
            } else {
                bounded(&message)
            },
        });
    }
    let terminated = current
        .terminated
        .as_ref()
        .filter(|terminated| terminated.exit_code != 0)?;
    Some(Issue {
        title: bounded(&format!(
            "Container {name} exited with code {}",
            terminated.exit_code
        )),
        message: value(
            terminated
                .message
                .as_deref()
                .or(terminated.reason.as_deref()),
        ),
    })
}
fn issue_from_condition(conditions: &[Condition], name: &str, title: &str) -> Option<Issue> {
    let condition = conditions
        .iter()
        .find(|condition| condition.name == name && condition.status == "False")?;
    let message = if !condition.message.is_empty() {
        condition.message.clone()
    } else if !condition.reason.is_empty() {
        condition.reason.clone()
    } else {
        "API condition is False; no further reason was reported.".into()
    };
    Some(Issue {
        title: title.into(),
        message,
    })
}
fn record_limits(overview: &mut Overview, spec: Option<&PodSpec>, conditions: usize) {
    let count = spec.map_or(0, |spec| {
        spec.containers.len()
            + spec.init_containers.as_ref().map_or(0, Vec::len)
            + spec.ephemeral_containers.as_ref().map_or(0, Vec::len)
    });
    if count > MAX_CONTAINERS || conditions > MAX_CONDITIONS {
        fact(
            &mut overview.facts,
            "Display limits",
            format!(
                "Showing up to {MAX_CONTAINERS} containers and {MAX_CONDITIONS} conditions. Complete API YAML remains available."
            ),
        );
    }
}
/// Build only from the UID-checked server Detail, never a normalized table row.
pub fn from_detail(detail: &Detail) -> Overview {
    let mut overview = match &detail.object {
        Object::Pod(pod) => {
            let mut result = base("Pod", &pod.metadata);
            let spec = pod.spec.as_ref();
            let status = pod.status.as_ref();
            fact(
                &mut result.facts,
                "Phase",
                value(status.and_then(|status| status.phase.as_deref())),
            );
            fact(
                &mut result.facts,
                "Node",
                value(spec.and_then(|spec| spec.node_name.as_deref())),
            );
            fact(
                &mut result.facts,
                "Pod IP",
                value(status.and_then(|status| status.pod_ip.as_deref())),
            );
            fact(
                &mut result.facts,
                "Host IP",
                value(status.and_then(|status| status.host_ip.as_deref())),
            );
            fact(
                &mut result.facts,
                "QoS class",
                value(status.and_then(|status| status.qos_class.as_deref())),
            );
            fact(
                &mut result.facts,
                "Service account",
                value(spec.and_then(|spec| spec.service_account_name.as_deref())),
            );
            let conditions = status.and_then(|status| status.conditions.as_ref());
            result.conditions = conditions
                .into_iter()
                .flatten()
                .take(MAX_CONDITIONS)
                .map(|condition| Condition {
                    name: bounded(&condition.type_),
                    status: bounded(&condition.status),
                    reason: condition.reason.as_deref().map(bounded).unwrap_or_default(),
                    message: condition
                        .message
                        .as_deref()
                        .map(bounded)
                        .unwrap_or_default(),
                })
                .collect();
            result.containers = containers(
                spec,
                status.and_then(|status| status.container_statuses.as_deref()),
                status.and_then(|status| status.init_container_statuses.as_deref()),
                status.and_then(|status| status.ephemeral_container_statuses.as_deref()),
                false,
            );
            // A container's own failure names the problem and the next step; the
            // Pod's Ready condition only summarises it, so it is the fallback.
            result.issue = issue_from_condition(
                &result.conditions,
                "PodScheduled",
                "Pod could not be scheduled",
            )
            .or_else(|| {
                status
                    .and_then(|status| status.container_statuses.as_ref())
                    .into_iter()
                    .flatten()
                    .take(MAX_CONTAINERS)
                    .find_map(container_issue)
            })
            .or_else(|| issue_from_condition(&result.conditions, "Ready", "Pod is not ready"));
            record_limits(&mut result, spec, conditions.map_or(0, Vec::len));
            result
        }
        Object::Deployment(deployment) => {
            let mut result = base("Deployment", &deployment.metadata);
            let spec = deployment.spec.as_ref();
            let status = deployment.status.as_ref();
            fact(
                &mut result.facts,
                "Desired replicas",
                count(spec.and_then(|spec| spec.replicas)),
            );
            for (name, number) in [
                (
                    "Observed replicas",
                    status.and_then(|status| status.replicas),
                ),
                (
                    "Ready replicas",
                    status.and_then(|status| status.ready_replicas),
                ),
                (
                    "Updated replicas",
                    status.and_then(|status| status.updated_replicas),
                ),
                (
                    "Available replicas",
                    status.and_then(|status| status.available_replicas),
                ),
                (
                    "Unavailable replicas",
                    status.and_then(|status| status.unavailable_replicas),
                ),
            ] {
                fact(&mut result.facts, name, count(number));
            }
            let strategy = spec.and_then(|spec| spec.strategy.as_ref());
            fact(
                &mut result.facts,
                "Strategy",
                value(strategy.and_then(|strategy| strategy.type_.as_deref())),
            );
            let rolling = strategy.and_then(|strategy| strategy.rolling_update.as_ref());
            let int_or_percent =
                |v: Option<&k8s_openapi::apimachinery::pkg::util::intstr::IntOrString>| {
                    v.map_or_else(
                        || UNAVAILABLE.to_string(),
                        |v| match v {
                            k8s_openapi::apimachinery::pkg::util::intstr::IntOrString::Int(n) => {
                                n.to_string()
                            }
                            k8s_openapi::apimachinery::pkg::util::intstr::IntOrString::String(
                                s,
                            ) => s.clone(),
                        },
                    )
                };
            fact(
                &mut result.facts,
                "Max surge",
                int_or_percent(rolling.and_then(|r| r.max_surge.as_ref())),
            );
            fact(
                &mut result.facts,
                "Max unavailable",
                int_or_percent(rolling.and_then(|r| r.max_unavailable.as_ref())),
            );
            fact(
                &mut result.facts,
                "Revision",
                value(
                    deployment
                        .metadata
                        .annotations
                        .as_ref()
                        .and_then(|a| a.get("deployment.kubernetes.io/revision"))
                        .map(String::as_str),
                ),
            );
            let conditions = status.and_then(|status| status.conditions.as_ref());
            result.conditions = conditions
                .into_iter()
                .flatten()
                .take(MAX_CONDITIONS)
                .map(|condition| Condition {
                    name: bounded(&condition.type_),
                    status: bounded(&condition.status),
                    reason: condition.reason.as_deref().map(bounded).unwrap_or_default(),
                    message: condition
                        .message
                        .as_deref()
                        .map(bounded)
                        .unwrap_or_default(),
                })
                .collect();
            let template = spec.and_then(|spec| spec.template.spec.as_ref());
            result.containers = containers(template, None, None, None, true);
            result.issue =
                issue_from_condition(&result.conditions, "Available", "Deployment is unavailable")
                    .or_else(|| {
                        issue_from_condition(
                            &result.conditions,
                            "Progressing",
                            "Deployment is not progressing",
                        )
                    });
            record_limits(&mut result, template, conditions.map_or(0, Vec::len));
            result
        }
    };
    let object = match &detail.object {
        Object::Pod(pod) => serde_json::to_value(pod.as_ref()),
        Object::Deployment(deployment) => serde_json::to_value(deployment.as_ref()),
    };
    if let Ok(value) = object {
        (overview.detail, overview.protected) = crate::detail_model::project_protected(&value);
    }
    overview
}

/// A container's declared ports, bounded, in declaration order.
pub(crate) fn declared_ports(container: &serde_json::Value) -> Vec<(String, u16, String)> {
    container["ports"]
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .filter_map(|port| {
            let number = u16::try_from(port["containerPort"].as_u64()?).ok()?;
            Some((
                bounded(port["name"].as_str().unwrap_or_default()),
                number,
                port["protocol"].as_str().unwrap_or("TCP").to_owned(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kithscope_kube::Stamp;
    use serde_json::{Value, json};
    use std::sync::Arc;
    fn detail(value: Value, deployment: bool) -> Detail {
        let object = if deployment {
            Object::Deployment(Arc::new(serde_json::from_value(value).unwrap()))
        } else {
            Object::Pod(Arc::new(serde_json::from_value(value).unwrap()))
        };
        Detail {
            stamp: Stamp {
                connection: "explicit-fixture".into(),
                epoch: 1,
                generation: 2,
            },
            object,
            yaml: "actual fixture YAML".into(),
        }
    }
    fn pod() -> Value {
        json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"actual-pod","namespace":"lab","uid":"actual-uid","resourceVersion":"rv-opaque"},"spec":{"nodeName":"node-a","serviceAccountName":"reader","containers":[{"name":"app","image":"fixture:v1"}]}})
    }
    #[test]
    fn ephemeral_containers_use_their_own_status_and_share_the_projection_bound() {
        let mut value = pod();
        value["spec"]["ephemeralContainers"] = json!([{"name":"debugger","image":"debug:v1"}]);
        value["status"] = json!({"ephemeralContainerStatuses":[{"name":"debugger","image":"debug:v1","imageID":"debug-id","ready":false,"restartCount":0,"state":{"running":{}},"lastState":{}}]});
        let overview = from_detail(&detail(value.clone(), false));
        assert_eq!(overview.containers.len(), 2);
        let debug = &overview.containers[1];
        assert!(debug.ephemeral && !debug.init);
        assert_eq!(debug.image, "debug:v1");
        assert_eq!(debug.state, "Running");
        assert_eq!(debug.ready, Some(false));
        assert!(debug.previous.is_none());
        assert_eq!(overview.containers[0].ready, None);
        value["spec"]["ephemeralContainers"] = Value::Array(
            (0..80)
                .map(|i| json!({"name":format!("debug-{i}"),"image":"debug:v1"}))
                .collect(),
        );
        let bounded = from_detail(&detail(value, false));
        assert_eq!(bounded.containers.len(), MAX_CONTAINERS);
        assert!(read_fact(&bounded, "Display limits").contains("64 containers"));
    }
    fn status() -> Value {
        json!({"name":"app","ready":false,"restartCount":1,"image":"fixture:v1","imageID":"fixture-image-id","state":{"running":{"startedAt":"2026-11-05T00:00:00Z"}},"lastState":{"terminated":{"exitCode":42,"reason":"Error","finishedAt":"2026-11-04T23:59:59Z"}}})
    }
    fn read_fact<'a>(overview: &'a Overview, name: &str) -> &'a str {
        overview
            .facts
            .iter()
            .find(|(key, _)| key == name)
            .unwrap()
            .1
            .as_str()
    }
    #[test]
    fn a_crash_looping_container_names_itself_and_the_next_step() {
        let mut value = pod();
        let mut crashing = status();
        crashing["state"] = json!({"waiting":{"reason":"CrashLoopBackOff","message":"back-off 5m0s restarting failed container"}});
        crashing["lastState"] = json!({"terminated":{"exitCode":1,"reason":"Error"}});
        crashing["restartCount"] = json!(12);
        value["status"] = json!({"phase":"Running","containerStatuses":[crashing],"conditions":[{"type":"Ready","status":"False","reason":"ContainersNotReady"}]});
        let overview = from_detail(&detail(value, false));
        let issue = overview.issue.unwrap();
        assert_eq!(issue.title, "Container app keeps crashing");
        assert_eq!(
            issue.message,
            "Restarted 12 times · last exit 1 (Error). Open Previous logs to read the last run before it exited."
        );
    }
    #[test]
    fn current_readiness_failure_is_separate_from_previous_termination_and_owner_chain() {
        let mut value = pod();
        value["status"] = json!({"phase":"Running","podIP":"10.0.0.2","containerStatuses":[status()],"conditions":[{"type":"Ready","status":"False","reason":"ContainersNotReady","message":"containers with unready status: [app]"}]});
        let mut overview = from_detail(&detail(value, false));
        assert_eq!(read_fact(&overview, "UID"), "actual-uid");
        assert_eq!(read_fact(&overview, "Node"), "node-a");
        assert_eq!(read_fact(&overview, "Phase"), "Running");
        assert_eq!(overview.conditions[0].reason, "ContainersNotReady");
        let current = &overview.containers[0];
        assert_eq!(current.image, "fixture:v1");
        assert_eq!(current.ready, Some(false));
        assert_eq!(current.restarts, Some(1));
        assert!(current.state.starts_with("Running since"));
        assert!(current.previous.as_ref().unwrap().contains("exit 42"));
        assert_eq!(overview.issue.as_ref().unwrap().title, "Pod is not ready");
        assert!(
            !overview
                .issue
                .as_ref()
                .unwrap()
                .message
                .contains("CrashLoop")
        );
        let owners: Vec<OwnerReference> = serde_json::from_value(json!([
            {"apiVersion":"apps/v1","kind":"ReplicaSet","name":"actual-rs","uid":"rs-uid"},
            {"apiVersion":"apps/v1","kind":"Deployment","name":"actual-deployment","uid":"deployment-uid"}
        ])).unwrap();
        replace_owner_chain(&mut overview, &owners);
        assert_eq!(
            read_fact(&overview, "Controlled by"),
            "ReplicaSet actual-rs → Deployment actual-deployment"
        );
    }
    fn linked<'a>(
        overview: &'a Overview,
        section: &str,
        name: &str,
    ) -> Vec<&'a crate::detail_model::DetailLink> {
        overview
            .detail
            .sections
            .iter()
            .filter(|s| s.title == section)
            .flat_map(|s| &s.fields)
            .filter(|f| f.name == name && f.link > 0)
            .map(|f| &overview.detail.links[f.link as usize - 1])
            .collect()
    }
    #[test]
    fn named_node_account_owners_claims_and_sources_open_by_name_and_owner_uid() {
        let mut value = pod();
        value["spec"]["containers"][0]["env"] = json!([
            {"name":"TOKEN","valueFrom":{"secretKeyRef":{"name":"creds","key":"token"}}},
            {"name":"REGION","valueFrom":{"configMapKeyRef":{"name":"settings","key":"region"}}},
            {"name":"MODE","value":"literal"}
        ]);
        value["spec"]["containers"][0]["envFrom"] = json!([{"secretRef":{"name":"bulk"}}]);
        value["spec"]["volumes"] = json!([
            {"name":"data","persistentVolumeClaim":{"claimName":"data-claim"}},
            {"name":"conf","configMap":{"name":"app-config"}},
            {"name":"keys","secret":{"secretName":"tls"}},
            {"name":"bundle","projected":{"sources":[{"configMap":{"name":"ca"}},{"secret":{"name":"bundle-key"}}]}},
            {"name":"scratch","emptyDir":{}}
        ]);
        let mut overview = from_detail(&detail(value, false));
        let node = linked(&overview, "Runtime", "Node");
        assert_eq!(
            (
                node[0].kind.as_str(),
                node[0].name.as_str(),
                node[0].namespace.as_str()
            ),
            ("Node", "node-a", "")
        );
        let account = linked(&overview, "Runtime", "Service account");
        assert_eq!(
            (account[0].kind.as_str(), account[0].namespace.as_str()),
            ("ServiceAccount", "lab")
        );
        let names = |section: &str, name: &str| -> Vec<(String, String, String)> {
            linked(&overview, section, name)
                .into_iter()
                .map(|l| (l.kind.clone(), l.name.clone(), l.namespace.clone()))
                .collect()
        };
        let lab = |kind: &str, name: &str| (kind.to_owned(), name.to_owned(), "lab".to_owned());
        assert_eq!(
            names("Volumes", "Source"),
            [
                lab("PersistentVolumeClaim", "data-claim"),
                lab("ConfigMap", "app-config"),
                lab("Secret", "tls")
            ]
        );
        assert_eq!(names("Volumes", "ConfigMap"), [lab("ConfigMap", "ca")]);
        assert_eq!(names("Volumes", "Secret"), [lab("Secret", "bundle-key")]);
        assert!(
            names("Volumes", "Type").is_empty(),
            "a volume's type opens nothing"
        );
        assert_eq!(
            names(crate::detail_model::ENVIRONMENT, "TOKEN"),
            [lab("Secret", "creds")]
        );
        assert_eq!(
            names(crate::detail_model::ENVIRONMENT, "REGION"),
            [lab("ConfigMap", "settings")]
        );
        assert_eq!(
            names(crate::detail_model::ENVIRONMENT, "All of Secret bulk"),
            [lab("Secret", "bulk")]
        );
        assert!(names(crate::detail_model::ENVIRONMENT, "MODE").is_empty());
        // The UID-checked chain: each owner opens by name and its UID.
        let owners: Vec<OwnerReference> = serde_json::from_value(json!([
            {"apiVersion":"apps/v1","kind":"ReplicaSet","name":"web-rs","uid":"rs-uid"},
            {"apiVersion":"apps/v1","kind":"Deployment","name":"web","uid":"deployment-uid"}
        ]))
        .unwrap();
        replace_owner_chain(&mut overview, &owners);
        let chain: Vec<_> = overview
            .detail
            .owners
            .iter()
            .map(|i| &overview.detail.links[*i as usize - 1])
            .map(|l| {
                (
                    l.kind.as_str(),
                    l.name.as_str(),
                    l.namespace.as_str(),
                    l.uid.as_str(),
                )
            })
            .collect();
        assert_eq!(
            chain,
            [
                ("ReplicaSet", "web-rs", "lab", "rs-uid"),
                ("Deployment", "web", "lab", "deployment-uid")
            ]
        );
        let field = overview
            .detail
            .sections
            .iter()
            .flat_map(|s| &s.fields)
            .find(|f| f.path == OWNER_CHAIN_PATH)
            .unwrap();
        assert_eq!(field.value, "ReplicaSet web-rs → Deployment web");
        assert_eq!(field.link, overview.detail.owners[0]);
        // Without owners the chain reads "—" and opens nothing.
        replace_owner_chain(&mut overview, &[]);
        assert!(overview.detail.owners.is_empty());
        let field = overview
            .detail
            .sections
            .iter()
            .flat_map(|s| &s.fields)
            .find(|f| f.path == OWNER_CHAIN_PATH)
            .unwrap();
        assert_eq!((field.value.as_str(), field.link), ("—", 0));
    }
    #[test]
    fn deployment_selector_is_chips_with_expressions_whole() {
        let value = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"web","namespace":"lab","uid":"deployment-uid"},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"web"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]}]},"template":{"spec":{"containers":[{"name":"app","image":"fixture:v1"}]}}}});
        let overview = from_detail(&detail(value, true));
        let selector = overview
            .detail
            .sections
            .iter()
            .flat_map(|s| &s.fields)
            .find(|f| f.name == "Selector")
            .unwrap();
        assert_eq!(selector.tone, crate::detail_model::LABELS);
        assert_eq!(
            selector.value.split('\n').collect::<Vec<_>>(),
            ["app=web", "tier in (a, b)"]
        );
    }
    #[test]
    fn missing_status_is_unavailable_and_completed_history_does_not_invent_current_failure() {
        let overview = from_detail(&detail(pod(), false));
        assert_eq!(read_fact(&overview, "Phase"), UNAVAILABLE);
        assert_eq!(overview.containers[0].state, UNAVAILABLE);
        assert_eq!(overview.containers[0].ready, None);
        assert_eq!(overview.containers[0].restarts, None);
        assert!(overview.issue.is_none());
        let mut value = pod();
        let mut current = status();
        current["ready"] = json!(true);
        value["status"] = json!({"phase":"Running","containerStatuses":[current],"conditions":[{"type":"Ready","status":"True"}]});
        let overview = from_detail(&detail(value, false));
        assert!(
            overview.issue.is_none(),
            "historic nonzero exit must not be reported as current failure"
        );
        assert!(overview.containers[0].previous.is_some());
    }
    #[test]
    fn scheduling_reason_and_current_waiting_state_remain_api_facts() {
        let mut value = pod();
        let mut current = status();
        current["state"] =
            json!({"waiting":{"reason":"ImagePullBackOff","message":"image pull failed"}});
        value["status"] = json!({"phase":"Pending","containerStatuses":[current],"conditions":[{"type":"PodScheduled","status":"False","reason":"Unschedulable","message":"No eligible nodes"}]});
        let overview = from_detail(&detail(value, false));
        assert_eq!(
            overview.issue.as_ref().unwrap().title,
            "Pod could not be scheduled"
        );
        assert_eq!(
            overview.issue.as_ref().unwrap().message,
            "No eligible nodes"
        );
        assert_eq!(overview.containers[0].state, "Waiting · ImagePullBackOff");
    }
    #[test]
    fn deployment_counts_and_template_images_do_not_invent_pod_runtime() {
        let value = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"actual-deployment","namespace":"lab","uid":"deployment-uid"},"spec":{"replicas":2,"selector":{"matchLabels":{"app":"fixture"}},"strategy":{"type":"RollingUpdate"},"template":{"spec":{"initContainers":[{"name":"setup","image":"setup:v2"}],"containers":[{"name":"app","image":"fixture:v3"}]}}},"status":{"replicas":2,"readyReplicas":1,"updatedReplicas":2,"availableReplicas":0,"conditions":[{"type":"Available","status":"False","reason":"MinimumReplicasUnavailable","message":"Minimum availability is not met"}]}});
        let overview = from_detail(&detail(value, true));
        assert_eq!(overview.kind, "Deployment");
        assert_eq!(read_fact(&overview, "Desired replicas"), "2");
        assert_eq!(read_fact(&overview, "Available replicas"), "0");
        assert_eq!(read_fact(&overview, "Unavailable replicas"), NOT_REPORTED);
        assert_eq!(
            overview.issue.unwrap().message,
            "Minimum availability is not met"
        );
        assert!(overview.containers[0].init);
        assert_eq!(overview.containers[1].image, "fixture:v3");
        assert!(
            overview
                .containers
                .iter()
                .all(|container| container.ready.is_none()
                    && container.restarts.is_none()
                    && container.previous.is_none()
                    && container.state == "Pod template")
        );
    }
    #[test]
    fn model_bounds_are_utf8_safe_and_disclosed() {
        let mut value = pod();
        value["spec"]["containers"] = Value::Array(
            (0..80)
                .map(|index| json!({"name":format!("container-{index}"),"image":"界".repeat(4096)}))
                .collect(),
        );
        value["status"] = json!({"conditions":(0..40).map(|index|json!({"type":format!("Custom{index}"),"status":"Unknown","message":"界".repeat(4096)})).collect::<Vec<_>>()});
        let overview = from_detail(&detail(value, false));
        assert_eq!(overview.containers.len(), MAX_CONTAINERS);
        assert_eq!(overview.conditions.len(), MAX_CONDITIONS);
        assert!(
            read_fact(&overview, "Display limits").contains("Complete API YAML remains available")
        );
        assert!(
            overview
                .containers
                .iter()
                .all(|container| container.image.len() <= MAX_TEXT_BYTES
                    && container.image.ends_with('…'))
        );
        assert!(
            overview
                .conditions
                .iter()
                .all(|condition| condition.message.len() <= MAX_TEXT_BYTES
                    && condition.message.ends_with('…'))
        );
        assert!(
            overview
                .facts
                .iter()
                .all(|(_, value)| value.len() <= MAX_TEXT_BYTES)
        );
    }
}
