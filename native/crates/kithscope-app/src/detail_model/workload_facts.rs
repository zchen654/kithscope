//! Pods, Deployments, ReplicaSets, StatefulSets, DaemonSets, Jobs and CronJobs:
//! summary facts, then the Pod template's containers and the kind's own tables,
//! ahead of Conditions. Owners, Nodes, Services, ServiceAccounts, classes and
//! Jobs a workload names open them (`DetailField::link`). The list columns share
//! their readings (`kithscope_kube::columns::workloads`). Environment, mounts and
//! the remaining controller settings stay in `workloads`.
use super::networking::{Cell, table};
use super::*;
use kithscope_kube::columns::{MISSING, workloads as list};

/// The kinds this module owns; their generic fact list is skipped.
pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "Pod" | "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet" | "Job" | "CronJob"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    let now = i64::try_from(crate::worker::now()).unwrap_or(i64::MAX);
    match kind {
        "Pod" => pod(b, o, now),
        "Deployment" => deployment(b, o),
        "ReplicaSet" => replica_set(b, o),
        "StatefulSet" => stateful_set(b, o),
        "DaemonSet" => daemon_set(b, o),
        "Job" => job(b, o, now),
        "CronJob" => cron_job(b, o, now),
        _ => return,
    }
    containers(b, o, kind);
    match kind {
        "StatefulSet" => claim_templates(b, o),
        "DaemonSet" => tolerations(b, o, "/spec/template/spec"),
        "CronJob" => active_jobs(b, o),
        _ => {}
    }
}

/// Where a kind keeps its Pod spec.
pub(super) fn pod_spec(kind: &str) -> Option<&'static str> {
    match kind {
        "Pod" => Some("/spec"),
        "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job" => {
            Some("/spec/template/spec")
        }
        "CronJob" => Some("/spec/jobTemplate/spec/template/spec"),
        _ => None,
    }
}
fn cell(value: impl AsRef<str>, path: impl AsRef<str>) -> Cell {
    Cell(text(value.as_ref()), text(path.as_ref()), 0)
}
fn string<'a>(o: &'a Value, path: &str) -> Option<&'a str> {
    o.pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn array<'a>(o: &'a Value, path: &str) -> &'a [Value] {
    o.pointer(path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn number(o: &Value, path: &str) -> Option<u64> {
    o.pointer(path).and_then(Value::as_u64)
}
fn namespace(o: &Value) -> Option<&str> {
    string(o, "/metadata/namespace")
}
/// The facts section a kind leads with.
struct Facts(DetailSection);
impl Facts {
    fn new(title: &str) -> Self {
        Self(DetailSection {
            title: title.into(),
            ..Default::default()
        })
    }
    /// One fact; skipped when `value` is None.
    fn add(
        &mut self,
        b: &mut Builder,
        name: &str,
        path: &str,
        value: Option<String>,
        tone: &str,
        link: u32,
    ) {
        let Some(value) = value else {
            return;
        };
        b.push(&mut self.0.fields, name, path, text(&value), tone);
        if let Some(field) = self.0.fields.last_mut().filter(|f| f.path == text(path)) {
            field.link = link;
        }
    }
    /// A fact that always shows, "—" when absent.
    fn always(&mut self, b: &mut Builder, name: &str, path: &str, value: Option<String>) {
        self.add(
            b,
            name,
            path,
            Some(value.unwrap_or_else(|| MISSING.into())),
            "",
            0,
        );
    }
    /// A count that shows only when set.
    fn count(&mut self, b: &mut Builder, name: &str, o: &Value, path: &str) {
        self.add(b, name, path, number(o, path).map(|n| n.to_string()), "", 0);
    }
    /// Seconds that show only when set: "30s".
    fn seconds(&mut self, b: &mut Builder, name: &str, o: &Value, path: &str) {
        self.add(
            b,
            name,
            path,
            number(o, path).map(|n| format!("{n}s")),
            "",
            0,
        );
    }
    /// "2 of 3", in the warning tone while fewer are ready.
    fn ready(&mut self, b: &mut Builder, path: &str, ready: u64, desired: u64) {
        self.add(
            b,
            "Ready",
            path,
            Some(format!("{ready} of {desired}")),
            if ready < desired { "warning" } else { "" },
            0,
        );
    }
    /// A label selector as chips, "—" when it selects nothing in particular.
    fn selector(&mut self, b: &mut Builder, name: &str, o: &Value, path: &str) {
        let parts = list::selector_parts(o.pointer(path).unwrap_or(&Value::Null));
        self.add(
            b,
            name,
            path,
            Some(if parts.is_empty() {
                MISSING.into()
            } else {
                parts.join("\n")
            }),
            LABELS,
            0,
        );
    }
    /// A plain label map (a node selector) as chips; skipped when empty.
    fn labels(&mut self, b: &mut Builder, name: &str, o: &Value, path: &str) {
        let Some(map) = o
            .pointer(path)
            .and_then(Value::as_object)
            .filter(|m| !m.is_empty())
        else {
            return;
        };
        let chips = map
            .iter()
            .take(32)
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        self.add(b, name, path, Some(chips), LABELS, 0);
    }
    /// The controlling owner, which opens; skipped without one.
    fn owner(&mut self, b: &mut Builder, o: &Value) {
        let owners = array(o, "/metadata/ownerReferences");
        let Some((i, owner)) = owners
            .iter()
            .enumerate()
            .find(|(_, r)| r["controller"] == true)
            .or_else(|| owners.iter().enumerate().next())
        else {
            return;
        };
        let (Some(kind), Some(name)) = (string(owner, "/kind"), string(owner, "/name")) else {
            return;
        };
        let scope = (kind != "Node").then(|| namespace(o)).flatten();
        let link = b.model.link(
            string(owner, "/apiVersion").unwrap_or("v1"),
            kind,
            scope,
            name,
            string(owner, "/uid"),
        );
        self.add(
            b,
            "Controlled by",
            &format!("/metadata/ownerReferences/{i}"),
            Some(format!("{kind} {name}")),
            "",
            link,
        );
    }
    /// A named resource that opens; skipped when the name is absent.
    #[allow(clippy::too_many_arguments)]
    fn named(
        &mut self,
        b: &mut Builder,
        name: &str,
        path: &str,
        target: Option<&str>,
        api_version: &str,
        kind: &str,
        scope: Option<&str>,
    ) {
        let Some(target) = target else {
            return;
        };
        let link = b.model.link(api_version, kind, scope, target, None);
        self.add(b, name, path, Some(target.into()), "", link);
    }
    /// When something happened, as its timestamp and how long ago.
    fn time(&mut self, b: &mut Builder, name: &str, o: &Value, path: &str, now: i64) {
        self.add(b, name, path, when(o, path, now), "", 0);
    }
    fn finish(self, b: &mut Builder) {
        if !self.0.fields.is_empty() {
            b.model.sections.push(self.0);
        }
    }
}
/// "2026-11-17T08:00:00Z · 5m ago".
fn when(o: &Value, path: &str, now: i64) -> Option<String> {
    let at = list::time(o, path)?;
    Some(format!(
        "{} · {}",
        string(o, path).unwrap_or_default(),
        list::ago(now - at)
    ))
}

fn pod(b: &mut Builder, o: &Value, now: i64) {
    let mut s = Facts::new("Runtime");
    let ns = namespace(o);
    s.always(
        b,
        "Phase",
        "/status/phase",
        string(o, "/status/phase").map(str::to_owned),
    );
    let ready = {
        let statuses = array(o, "/status/containerStatuses");
        let expected = o
            .pointer("/spec/containers")
            .and_then(Value::as_array)
            .map(Vec::len);
        if statuses.is_empty() {
            None
        } else {
            let ready = statuses.iter().filter(|c| c["ready"] == true).count();
            Some(match expected {
                Some(total) if total != statuses.len() => {
                    format!("{ready} of {total} · {} statuses reported", statuses.len())
                }
                Some(total) => format!("{ready} of {total}"),
                None => format!("{ready} of {} reported", statuses.len()),
            })
        }
    };
    s.always(
        b,
        "Containers ready",
        "derived:/status/containerStatuses/*/ready",
        ready,
    );
    let node = string(o, "/spec/nodeName");
    let link = node.map_or(0, |n| b.model.link("v1", "Node", None, n, None));
    s.add(
        b,
        "Node",
        "/spec/nodeName",
        Some(node.unwrap_or(MISSING).into()),
        "",
        link,
    );
    let ips: Vec<&str> = array(o, "/status/podIPs")
        .iter()
        .filter_map(|ip| string(ip, "/ip"))
        .collect();
    s.always(
        b,
        "Pod IP",
        "/status/podIPs",
        if ips.is_empty() {
            string(o, "/status/podIP").map(str::to_owned)
        } else {
            Some(ips.join(", "))
        },
    );
    s.add(
        b,
        "Host IP",
        "/status/hostIP",
        string(o, "/status/hostIP").map(str::to_owned),
        "",
        0,
    );
    s.always(
        b,
        "QoS class",
        "/status/qosClass",
        string(o, "/status/qosClass").map(str::to_owned),
    );
    s.owner(b, o);
    s.named(
        b,
        "Service account",
        "/spec/serviceAccountName",
        string(o, "/spec/serviceAccountName"),
        "v1",
        "ServiceAccount",
        ns,
    );
    s.named(
        b,
        "Priority class",
        "/spec/priorityClassName",
        string(o, "/spec/priorityClassName"),
        "scheduling.k8s.io/v1",
        "PriorityClass",
        None,
    );
    s.time(b, "Started", o, "/status/startTime", now);
    s.finish(b);
}

/// Desired, Ready "2 of 3", Updated and Available for a replicated workload.
fn replicas(s: &mut Facts, b: &mut Builder, o: &Value, updated: bool) {
    let desired = list::desired(o);
    s.add(
        b,
        "Desired",
        "/spec/replicas",
        Some(desired.to_string()),
        "",
        0,
    );
    let count = |field: &str| list::status_count(o, field);
    s.ready(
        b,
        "/status/readyReplicas",
        count("readyReplicas").unwrap_or(0),
        desired,
    );
    if updated {
        s.always(
            b,
            "Updated",
            "/status/updatedReplicas",
            count("updatedReplicas").map(|n| n.to_string()),
        );
    }
    s.always(
        b,
        "Available",
        "/status/availableReplicas",
        count("availableReplicas").map(|n| n.to_string()),
    );
}
fn revision(s: &mut Facts, b: &mut Builder, o: &Value) {
    s.add(
        b,
        "Revision",
        "derived:/metadata/annotations/deployment.kubernetes.io~1revision",
        string(
            o,
            "/metadata/annotations/deployment.kubernetes.io~1revision",
        )
        .filter(|r| r.parse::<u64>().is_ok())
        .map(str::to_owned),
        "",
        0,
    );
}
fn minimum_ready(s: &mut Facts, b: &mut Builder, o: &Value) {
    s.add(
        b,
        "Minimum ready",
        "/spec/minReadySeconds",
        number(o, "/spec/minReadySeconds")
            .filter(|n| *n > 0)
            .map(|n| format!("{n}s")),
        "",
        0,
    );
}

fn deployment(b: &mut Builder, o: &Value) {
    let mut s = Facts::new("Rollout");
    replicas(&mut s, b, o, true);
    revision(&mut s, b, o);
    s.add(
        b,
        "Strategy",
        "/spec/strategy",
        o.pointer("/spec/strategy")
            .map(super::workloads::strategy_summary),
        "",
        0,
    );
    s.add(
        b,
        "Paused",
        "/spec/paused",
        (o.pointer("/spec/paused") == Some(&Value::Bool(true))).then(|| "Yes".into()),
        "warning",
        0,
    );
    s.selector(b, "Selector", o, "/spec/selector");
    minimum_ready(&mut s, b, o);
    s.finish(b);
}

fn replica_set(b: &mut Builder, o: &Value) {
    let mut s = Facts::new("Replicas");
    replicas(&mut s, b, o, false);
    s.owner(b, o);
    revision(&mut s, b, o);
    s.selector(b, "Selector", o, "/spec/selector");
    minimum_ready(&mut s, b, o);
    s.finish(b);
}

fn stateful_set(b: &mut Builder, o: &Value) {
    let mut s = Facts::new("Rollout");
    replicas(&mut s, b, o, true);
    let current = string(o, "/status/currentRevision");
    let update = string(o, "/status/updateRevision");
    s.add(
        b,
        "Revision",
        "/status/updateRevision",
        match (current, update) {
            (Some(current), Some(update)) if current != update => {
                Some(format!("{current} → {update}"))
            }
            (current, update) => update.or(current).map(str::to_owned),
        },
        if current.zip(update).is_some_and(|(c, u)| c != u) {
            "warning"
        } else {
            ""
        },
        0,
    );
    let ns = namespace(o);
    let service = string(o, "/spec/serviceName");
    let link = service.map_or(0, |name| b.model.link("v1", "Service", ns, name, None));
    s.add(
        b,
        "Service",
        "/spec/serviceName",
        Some(service.unwrap_or(MISSING).into()),
        "",
        link,
    );
    s.add(
        b,
        "Update strategy",
        "/spec/updateStrategy",
        Some(list::update_strategy(o)),
        "",
        0,
    );
    s.add(
        b,
        "Pod management",
        "/spec/podManagementPolicy",
        Some(
            string(o, "/spec/podManagementPolicy")
                .unwrap_or("OrderedReady")
                .into(),
        ),
        "",
        0,
    );
    s.count(b, "First ordinal", o, "/spec/ordinals/start");
    let retention = &o["spec"]["persistentVolumeClaimRetentionPolicy"];
    s.add(
        b,
        "Claim retention",
        "/spec/persistentVolumeClaimRetentionPolicy",
        retention.is_object().then(|| {
            format!(
                "Deleted: {} · Scaled: {}",
                retention["whenDeleted"].as_str().unwrap_or("Retain"),
                retention["whenScaled"].as_str().unwrap_or("Retain")
            )
        }),
        "",
        0,
    );
    s.owner(b, o);
    s.selector(b, "Selector", o, "/spec/selector");
    minimum_ready(&mut s, b, o);
    s.finish(b);
}

fn daemon_set(b: &mut Builder, o: &Value) {
    let mut s = Facts::new("Rollout");
    let count = |field: &str| list::status_count(o, field);
    let desired = count("desiredNumberScheduled");
    s.always(
        b,
        "Desired",
        "/status/desiredNumberScheduled",
        desired.map(|n| n.to_string()),
    );
    s.always(
        b,
        "Current",
        "/status/currentNumberScheduled",
        count("currentNumberScheduled").map(|n| n.to_string()),
    );
    s.ready(
        b,
        "/status/numberReady",
        count("numberReady").unwrap_or(0),
        desired.unwrap_or(0),
    );
    s.always(
        b,
        "Updated",
        "/status/updatedNumberScheduled",
        count("updatedNumberScheduled").map(|n| n.to_string()),
    );
    s.always(
        b,
        "Available",
        "/status/numberAvailable",
        count("numberAvailable").map(|n| n.to_string()),
    );
    s.add(
        b,
        "Misscheduled",
        "/status/numberMisscheduled",
        count("numberMisscheduled")
            .filter(|n| *n > 0)
            .map(|n| n.to_string()),
        "warning",
        0,
    );
    s.add(
        b,
        "Update strategy",
        "/spec/updateStrategy",
        Some(list::update_strategy(o)),
        "",
        0,
    );
    s.labels(b, "Node selector", o, "/spec/template/spec/nodeSelector");
    s.selector(b, "Selector", o, "/spec/selector");
    minimum_ready(&mut s, b, o);
    s.finish(b);
}

/// A Job's state in words and tone: Complete, Failed, Suspended, Running or
/// Pending.
pub(super) fn job_state(o: &Value) -> (&'static str, &'static str) {
    let condition = |name: &str| {
        array(o, "/status/conditions")
            .iter()
            .any(|c| c["type"] == name && c["status"] == "True")
    };
    if condition("Complete") {
        ("Complete", "success")
    } else if condition("Failed") {
        ("Failed", "danger")
    } else if o.pointer("/spec/suspend") == Some(&Value::Bool(true)) {
        ("Suspended", "muted")
    } else if number(o, "/status/active").is_some_and(|n| n > 0) {
        ("Running", "warning")
    } else {
        ("Pending", "warning")
    }
}
fn job(b: &mut Builder, o: &Value, now: i64) {
    let (state, tone) = job_state(o);
    b.model.status = state.into();
    b.model.tone = tone.into();
    let mut s = Facts::new("Execution");
    let succeeded = list::status_count(o, "succeeded").unwrap_or(0);
    s.add(
        b,
        "Completions",
        "/spec/completions",
        Some(match number(o, "/spec/completions") {
            Some(total) => format!("{succeeded} of {total}"),
            None => format!("{succeeded} succeeded"),
        }),
        "",
        0,
    );
    s.count(b, "Parallelism", o, "/spec/parallelism");
    s.always(
        b,
        "Active",
        "/status/active",
        list::status_count(o, "active").map(|n| n.to_string()),
    );
    let failed = list::status_count(o, "failed").unwrap_or(0);
    s.add(
        b,
        "Failed",
        "/status/failed",
        Some(failed.to_string()),
        if failed > 0 { "warning" } else { "" },
        0,
    );
    s.count(b, "Backoff limit", o, "/spec/backoffLimit");
    s.time(b, "Started", o, "/status/startTime", now);
    s.time(b, "Completed", o, "/status/completionTime", now);
    s.add(
        b,
        "Duration",
        "derived:/status/startTime",
        list::job_seconds(o, now).map(list::duration_text),
        "",
        0,
    );
    s.owner(b, o);
    s.add(
        b,
        "Completion mode",
        "/spec/completionMode",
        string(o, "/spec/completionMode")
            .filter(|m| *m != "NonIndexed")
            .map(str::to_owned),
        "",
        0,
    );
    s.seconds(b, "Active deadline", o, "/spec/activeDeadlineSeconds");
    s.seconds(b, "TTL after finished", o, "/spec/ttlSecondsAfterFinished");
    s.finish(b);
}

fn cron_job(b: &mut Builder, o: &Value, now: i64) {
    let mut s = Facts::new("Schedule");
    let schedule = string(o, "/spec/schedule");
    s.always(b, "Schedule", "/spec/schedule", schedule.map(str::to_owned));
    s.add(
        b,
        "Runs",
        "derived:/spec/schedule",
        schedule.and_then(super::cron::description),
        "",
        0,
    );
    s.always(
        b,
        "Time zone",
        "/spec/timeZone",
        string(o, "/spec/timeZone").map(str::to_owned),
    );
    s.always(
        b,
        "Next run",
        "derived:/spec/schedule + /spec/timeZone",
        super::cron::estimate(o, u64::try_from(now).unwrap_or_default()),
    );
    let suspended = o.pointer("/spec/suspend") == Some(&Value::Bool(true));
    s.add(
        b,
        "Suspended",
        "/spec/suspend",
        Some(if suspended { "Yes" } else { "No" }.into()),
        if suspended { "warning" } else { "" },
        0,
    );
    s.add(
        b,
        "Concurrency",
        "/spec/concurrencyPolicy",
        Some(
            string(o, "/spec/concurrencyPolicy")
                .unwrap_or("Allow")
                .into(),
        ),
        "",
        0,
    );
    s.always(
        b,
        "Last scheduled",
        "/status/lastScheduleTime",
        when(o, "/status/lastScheduleTime", now),
    );
    s.always(
        b,
        "Last successful",
        "/status/lastSuccessfulTime",
        when(o, "/status/lastSuccessfulTime", now),
    );
    s.add(
        b,
        "History limits",
        "/spec/successfulJobsHistoryLimit",
        Some(format!(
            "{} successful · {} failed",
            number(o, "/spec/successfulJobsHistoryLimit").unwrap_or(3),
            number(o, "/spec/failedJobsHistoryLimit").unwrap_or(1)
        )),
        "",
        0,
    );
    s.seconds(b, "Starting deadline", o, "/spec/startingDeadlineSeconds");
    s.finish(b);
}
/// A CronJob's running Jobs, which open by name and UID.
fn active_jobs(b: &mut Builder, o: &Value) {
    let ns = namespace(o).map(str::to_owned);
    let rows: Vec<Vec<Cell>> = array(o, "/status/active")
        .iter()
        .enumerate()
        .take(33)
        .filter_map(|(i, job)| {
            let name = string(job, "/name")?;
            let link = b.model.link(
                "batch/v1",
                "Job",
                string(job, "/namespace").or(ns.as_deref()),
                name,
                string(job, "/uid"),
            );
            Some(vec![Cell(text(name), format!("/status/active/{i}"), link)])
        })
        .collect();
    if !rows.is_empty() {
        table(b, "Active Jobs", &["Job"], rows);
    }
}

/// Requests or limits: "cpu 250m · memory 128Mi".
fn quantities(map: &Value) -> String {
    let text = map
        .as_object()
        .into_iter()
        .flatten()
        .take(16)
        .map(|(k, v)| format!("{k} {}", scalar(v)))
        .collect::<Vec<_>>()
        .join(" · ");
    if text.is_empty() {
        MISSING.into()
    } else {
        text
    }
}
/// Declared ports: "http 8080/TCP, 9090/TCP".
fn ports(container: &Value) -> String {
    let ports = array(container, "/ports");
    if ports.is_empty() {
        return MISSING.into();
    }
    let mut text = ports
        .iter()
        .take(8)
        .map(|p| {
            let port = format!(
                "{}/{}",
                scalar(&p["containerPort"]),
                p["protocol"].as_str().unwrap_or("TCP")
            );
            match string(p, "/name") {
                Some(name) => format!("{name} {port}"),
                None => port,
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    if ports.len() > 8 {
        text.push_str(&format!(" +{}", ports.len() - 8));
    }
    text
}
/// A Pod container's readiness: "Yes", or "No · CrashLoopBackOff".
fn readiness(status: &Value) -> String {
    if status.is_null() {
        return MISSING.into();
    }
    if status["ready"] == true {
        return "Yes".into();
    }
    let state = &status["state"];
    let reason = string(state, "/waiting/reason").or_else(|| string(state, "/terminated/reason"));
    match reason {
        Some(reason) => format!("No · {reason}"),
        None => "No".into(),
    }
}
/// The Pod template's (or Pod's) containers, then their probes.
fn containers(b: &mut Builder, o: &Value, kind: &str) {
    let Some(root) = pod_spec(kind) else {
        return;
    };
    let pod = kind == "Pod";
    let mut columns = vec!["Container", "Image"];
    if pod {
        columns.extend(["Ready", "Restarts"]);
    }
    columns.extend(["Ports", "Requests", "Limits"]);
    let mut rows = Vec::new();
    let mut probes = Vec::new();
    for (source, statuses, suffix) in [
        ("initContainers", "initContainerStatuses", " (init)"),
        ("containers", "containerStatuses", ""),
    ] {
        for (i, c) in array(o, &format!("{root}/{source}"))
            .iter()
            .enumerate()
            .take(33)
        {
            let at = format!("{root}/{source}/{i}");
            let name = format!("{}{suffix}", c["name"].as_str().unwrap_or(MISSING));
            let mut row = vec![
                cell(&name, format!("{at}/name")),
                cell(
                    string(c, "/image").unwrap_or(MISSING),
                    format!("{at}/image"),
                ),
            ];
            if pod {
                let found = array(o, &format!("/status/{statuses}"))
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s["name"] == c["name"]);
                let reported = format!(
                    "/status/{statuses}/{}",
                    found.map_or_else(|| "(not reported)".into(), |(j, _)| j.to_string())
                );
                let status = found.map_or(&Value::Null, |(_, s)| s);
                row.push(cell(readiness(status), format!("{reported}/ready")));
                row.push(cell(
                    status["restartCount"]
                        .as_u64()
                        .map_or_else(|| MISSING.into(), |n| n.to_string()),
                    format!("{reported}/restartCount"),
                ));
            }
            row.extend([
                cell(ports(c), format!("{at}/ports")),
                cell(
                    quantities(&c["resources"]["requests"]),
                    format!("{at}/resources"),
                ),
                cell(
                    quantities(&c["resources"]["limits"]),
                    format!("{at}/resources (limits)"),
                ),
            ]);
            rows.push(row);
            for row in super::workloads::summarize(c).probe_rows {
                let key = match row.name.as_str() {
                    "Startup" => "startupProbe",
                    "Readiness" => "readinessProbe",
                    _ => "livenessProbe",
                };
                probes.push(vec![
                    cell(&name, format!("{at}/name (probe)")),
                    cell(&row.name, format!("{at}/{key}")),
                    cell(&row.check, format!("{at}/{key} (check)")),
                    cell(
                        if row.target.is_empty() {
                            MISSING
                        } else {
                            &row.target
                        },
                        format!("{at}/{key} (target)"),
                    ),
                    cell(&row.delay, format!("{at}/{key}/initialDelaySeconds")),
                    cell(&row.every, format!("{at}/{key}/periodSeconds")),
                ]);
            }
        }
    }
    if !rows.is_empty() {
        table(b, "Containers", &columns, rows);
    }
    if !probes.is_empty() {
        table(
            b,
            "Probes",
            &["Container", "Probe", "Check", "Target", "Delay", "Every"],
            probes,
        );
    }
}

/// A StatefulSet's volume claim templates: size, class (which opens) and modes.
fn claim_templates(b: &mut Builder, o: &Value) {
    let rows: Vec<Vec<Cell>> = array(o, "/spec/volumeClaimTemplates")
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, t)| {
            let at = format!("/spec/volumeClaimTemplates/{i}");
            let class = string(t, "/spec/storageClassName");
            vec![
                cell(
                    string(t, "/metadata/name").unwrap_or(MISSING),
                    format!("{at}/metadata/name"),
                ),
                Cell(
                    text(class.unwrap_or(MISSING)),
                    format!("{at}/spec/storageClassName"),
                    class.map_or(0, |name| {
                        b.model
                            .link("storage.k8s.io/v1", "StorageClass", None, name, None)
                    }),
                ),
                cell(
                    string(t, "/spec/resources/requests/storage").unwrap_or(MISSING),
                    format!("{at}/spec/resources"),
                ),
                cell(
                    {
                        let modes = array(t, "/spec/accessModes")
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ");
                        if modes.is_empty() {
                            MISSING.into()
                        } else {
                            modes
                        }
                    },
                    format!("{at}/spec/accessModes"),
                ),
            ]
        })
        .collect();
    if !rows.is_empty() {
        table(
            b,
            "Volume claim templates",
            &["Name", "Storage class", "Size", "Access modes"],
            rows,
        );
        b.covered.insert("/spec/volumeClaimTemplates".into());
    }
}

/// Tolerations, one row each: an empty key with Exists tolerates every taint.
fn tolerations(b: &mut Builder, o: &Value, root: &str) {
    let path = format!("{root}/tolerations");
    let rows: Vec<Vec<Cell>> = array(o, &path)
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, t)| {
            let at = format!("{path}/{i}");
            vec![
                cell(string(t, "/key").unwrap_or("All"), format!("{at}/key")),
                cell(
                    string(t, "/operator").unwrap_or("Equal"),
                    format!("{at}/operator"),
                ),
                cell(
                    string(t, "/value").unwrap_or(MISSING),
                    format!("{at}/value"),
                ),
                cell(
                    string(t, "/effect").unwrap_or("All"),
                    format!("{at}/effect"),
                ),
            ]
        })
        .collect();
    if !rows.is_empty() {
        table(
            b,
            "Tolerations",
            &["Key", "Operator", "Value", "Effect"],
            rows,
        );
        b.covered.insert(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn section<'a>(m: &'a DetailModel, title: &str) -> &'a DetailSection {
        m.sections
            .iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| panic!("{title} in {:?}", titles(m)))
    }
    fn fact<'a>(m: &'a DetailModel, title: &str, name: &str) -> &'a DetailField {
        section(m, title)
            .fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} in {:?}", section(m, title).fields))
    }
    fn names(m: &DetailModel, title: &str) -> Vec<String> {
        section(m, title)
            .fields
            .iter()
            .map(|f| f.name.clone())
            .collect()
    }
    fn rows(m: &DetailModel, title: &str) -> Vec<Vec<String>> {
        section(m, title)
            .rows
            .iter()
            .map(|r| r.cells.iter().map(|c| c.value.clone()).collect())
            .collect()
    }
    fn titles(m: &DetailModel) -> Vec<&str> {
        m.sections.iter().map(|s| s.title.as_str()).collect()
    }
    fn link(m: &DetailModel, field: &DetailField) -> (String, String, String, String, String) {
        assert!(field.link > 0, "{} opens", field.name);
        let l = &m.links[field.link as usize - 1];
        (
            l.api_version.clone(),
            l.kind.clone(),
            l.namespace.clone(),
            l.name.clone(),
            l.uid.clone(),
        )
    }
    /// Summary, the main tables, Conditions, then secondary sections and
    /// Metadata; no notes and no field shown twice.
    fn assert_page(m: &DetailModel, lead: &[&str]) {
        let t = titles(m);
        assert_eq!(&t[..lead.len()], lead, "{t:?}");
        assert_eq!(t.last(), Some(&"Metadata"));
        assert!(!t.contains(&"Container configuration"), "{t:?}");
        assert!(m.sections.iter().all(|s| s.note.is_empty()), "{t:?}");
        let mut paths = std::collections::BTreeSet::new();
        for f in m
            .sections
            .iter()
            .flat_map(|s| s.fields.iter().chain(s.rows.iter().flat_map(|r| &r.cells)))
            .filter(|f| !f.path.starts_with("(summary)"))
        {
            assert!(
                paths.insert((f.path.clone(), f.name.clone())),
                "{} twice",
                f.path
            );
        }
    }
    fn template(extra: Value) -> Value {
        let mut spec = json!({"containers":[{"name":"web","image":"nginx:1.27","ports":[{"name":"http","containerPort":8080}],
            "resources":{"requests":{"cpu":"250m","memory":"128Mi"},"limits":{"memory":"256Mi"}},
            "env":[{"name":"TOKEN","value":"PRIVATE_WORKLOAD_VALUE"}],
            "readinessProbe":{"httpGet":{"path":"/ready","port":"http"},"periodSeconds":5}}]});
        if let (Some(spec), Some(extra)) = (spec.as_object_mut(), extra.as_object()) {
            spec.extend(extra.clone());
        }
        json!({"metadata":{"labels":{"app":"web"}},"spec":spec})
    }
    #[test]
    fn replica_set_leads_with_replicas_owner_link_selector_chips_and_containers() {
        let m = project(&json!({"apiVersion":"apps/v1","kind":"ReplicaSet",
            "metadata":{"name":"web-7d9f","namespace":"shop","uid":"rs-uid","generation":1,"annotations":{"deployment.kubernetes.io/revision":"4"},
                "ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"web","uid":"dep-uid","controller":true}]},
            "spec":{"replicas":3,"selector":{"matchLabels":{"app":"web"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]}]},"template":template(json!({}))},
            "status":{"replicas":3,"fullyLabeledReplicas":3,"readyReplicas":2,"availableReplicas":2,"observedGeneration":1}}));
        assert_page(&m, &["Replicas", "Containers", "Probes"]);
        assert_eq!(
            names(&m, "Replicas"),
            [
                "Desired",
                "Ready",
                "Available",
                "Controlled by",
                "Revision",
                "Selector"
            ]
        );
        let ready = fact(&m, "Replicas", "Ready");
        assert_eq!(
            (ready.value.as_str(), ready.tone.as_str()),
            ("2 of 3", "warning")
        );
        let owner = fact(&m, "Replicas", "Controlled by");
        assert_eq!(owner.value, "Deployment web");
        assert_eq!(
            link(&m, owner),
            (
                "apps/v1".into(),
                "Deployment".into(),
                "shop".into(),
                "web".into(),
                "dep-uid".into()
            )
        );
        let selector = fact(&m, "Replicas", "Selector");
        assert_eq!(
            (selector.value.as_str(), selector.tone.as_str()),
            ("app=web\ntier in (a, b)", LABELS)
        );
        assert_eq!(
            section(&m, "Containers").columns,
            ["Container", "Image", "Ports", "Requests", "Limits"]
        );
        assert_eq!(
            rows(&m, "Containers"),
            [[
                "web",
                "nginx:1.27",
                "http 8080/TCP",
                "cpu 250m · memory 128Mi",
                "memory 256Mi"
            ]]
        );
        assert_eq!(
            rows(&m, "Probes"),
            [["web", "Readiness", "HTTP", "GET /ready → http", "—", "5s"]]
        );
        assert!(!format!("{m:?}").contains("PRIVATE_WORKLOAD_VALUE"));
        assert_eq!(m.status, "Progressing");
    }
    #[test]
    fn stateful_set_names_service_revisions_strategy_and_claim_templates() {
        let m = project(&json!({"apiVersion":"apps/v1","kind":"StatefulSet",
            "metadata":{"name":"db","namespace":"shop","uid":"db-uid","generation":2},
            "spec":{"replicas":3,"serviceName":"db-headless","podManagementPolicy":"Parallel",
                "updateStrategy":{"type":"RollingUpdate","rollingUpdate":{"partition":1}},
                "persistentVolumeClaimRetentionPolicy":{"whenDeleted":"Delete"},
                "selector":{"matchLabels":{"app":"db"}},"template":template(json!({})),
                "volumeClaimTemplates":[{"metadata":{"name":"data"},"spec":{"storageClassName":"fast","accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"10Gi"}}}}]},
            "status":{"replicas":3,"readyReplicas":3,"updatedReplicas":2,"availableReplicas":3,"currentRevision":"db-6d4f","updateRevision":"db-7a1c","observedGeneration":2}}));
        assert_page(
            &m,
            &["Rollout", "Containers", "Probes", "Volume claim templates"],
        );
        assert_eq!(fact(&m, "Rollout", "Ready").tone, "");
        let revision = fact(&m, "Rollout", "Revision");
        assert_eq!(
            (revision.value.as_str(), revision.tone.as_str()),
            ("db-6d4f → db-7a1c", "warning")
        );
        let service = link(&m, fact(&m, "Rollout", "Service"));
        assert_eq!(
            (service.1.as_str(), service.3.as_str()),
            ("Service", "db-headless")
        );
        assert_eq!(
            fact(&m, "Rollout", "Update strategy").value,
            "RollingUpdate · partition 1"
        );
        assert_eq!(fact(&m, "Rollout", "Pod management").value, "Parallel");
        assert_eq!(
            fact(&m, "Rollout", "Claim retention").value,
            "Deleted: Delete · Scaled: Retain"
        );
        assert_eq!(
            rows(&m, "Volume claim templates"),
            [["data", "fast", "10Gi", "ReadWriteOnce"]]
        );
        let class = &section(&m, "Volume claim templates").rows[0].cells[1];
        assert_eq!(
            link(&m, class),
            (
                "storage.k8s.io/v1".into(),
                "StorageClass".into(),
                String::new(),
                "fast".into(),
                String::new()
            )
        );
    }
    #[test]
    fn daemon_set_counts_nodes_and_lists_tolerations_once() {
        let m = project(
            &json!({"apiVersion":"apps/v1","kind":"DaemonSet","metadata":{"name":"agent","namespace":"ops"},
            "spec":{"selector":{"matchLabels":{"app":"agent"}},"updateStrategy":{"type":"RollingUpdate","rollingUpdate":{"maxUnavailable":1}},
                "template":template(json!({"nodeSelector":{"kubernetes.io/os":"linux"},"tolerations":[{"operator":"Exists"},{"key":"gpu","operator":"Equal","value":"true","effect":"NoSchedule"}]}))},
            "status":{"desiredNumberScheduled":4,"currentNumberScheduled":4,"numberReady":3,"updatedNumberScheduled":4,"numberAvailable":3,"numberMisscheduled":1}}),
        );
        assert_page(&m, &["Rollout", "Containers", "Probes", "Tolerations"]);
        assert_eq!(
            names(&m, "Rollout"),
            [
                "Desired",
                "Current",
                "Ready",
                "Updated",
                "Available",
                "Misscheduled",
                "Update strategy",
                "Node selector",
                "Selector"
            ]
        );
        assert_eq!(fact(&m, "Rollout", "Ready").value, "3 of 4");
        assert_eq!(fact(&m, "Rollout", "Misscheduled").tone, "warning");
        assert_eq!(
            fact(&m, "Rollout", "Update strategy").value,
            "RollingUpdate · max unavailable 1"
        );
        assert_eq!(fact(&m, "Rollout", "Node selector").tone, LABELS);
        assert_eq!(
            rows(&m, "Tolerations"),
            [
                ["All", "Exists", "—", "All"],
                ["gpu", "Equal", "true", "NoSchedule"]
            ]
        );
        assert!(
            !m.sections
                .iter()
                .filter(|s| s.title != "Tolerations")
                .flat_map(|s| &s.fields)
                .any(|f| f.path.contains("tolerations"))
        );
    }
    #[test]
    fn job_reads_its_state_completions_duration_and_cron_owner() {
        let failed = json!({"apiVersion":"batch/v1","kind":"Job",
            "metadata":{"name":"nightly-1","namespace":"ops","ownerReferences":[{"apiVersion":"batch/v1","kind":"CronJob","name":"nightly","uid":"cron-uid","controller":true}]},
            "spec":{"completions":5,"parallelism":2,"backoffLimit":6,"template":template(json!({"restartPolicy":"Never"}))},
            "status":{"succeeded":3,"failed":2,"startTime":"2026-11-13T01:00:00Z",
                "conditions":[{"type":"Failed","status":"True","reason":"BackoffLimitExceeded","lastTransitionTime":"2026-11-13T01:02:03Z"}]}});
        let m = project(&failed);
        assert_page(&m, &["Execution", "Containers", "Probes", "Conditions"]);
        assert_eq!((m.status.as_str(), m.tone.as_str()), ("Failed", "danger"));
        assert_eq!(fact(&m, "Execution", "Completions").value, "3 of 5");
        assert_eq!(fact(&m, "Execution", "Failed").tone, "warning");
        assert_eq!(fact(&m, "Execution", "Duration").value, "2m 3s");
        assert!(
            fact(&m, "Execution", "Started")
                .value
                .starts_with("2026-11-13T01:00:00Z · ")
        );
        let owner = link(&m, fact(&m, "Execution", "Controlled by"));
        assert_eq!(
            (owner.1.as_str(), owner.4.as_str()),
            ("CronJob", "cron-uid")
        );
        let state = |o: Value| job_state(&o).0;
        assert_eq!(
            state(json!({"status":{"conditions":[{"type":"Complete","status":"True"}]}})),
            "Complete"
        );
        assert_eq!(state(json!({"spec":{"suspend":true}})), "Suspended");
        assert_eq!(state(json!({"status":{"active":1}})), "Running");
        assert_eq!(state(json!({})), "Pending");
        let work_queue = project(
            &json!({"apiVersion":"batch/v1","kind":"Job","spec":{"parallelism":3},"status":{"succeeded":1}}),
        );
        assert_eq!(
            fact(&work_queue, "Execution", "Completions").value,
            "1 succeeded"
        );
    }
    #[test]
    fn cron_job_reads_its_schedule_without_notes_and_opens_active_jobs() {
        let m = project(
            &json!({"apiVersion":"batch/v1","kind":"CronJob","metadata":{"name":"nightly","namespace":"ops"},
            "spec":{"schedule":"*/5 * * * *","suspend":true,"jobTemplate":{"spec":{"template":template(json!({}))}}},
            "status":{"active":[{"apiVersion":"batch/v1","kind":"Job","name":"nightly-29","namespace":"ops","uid":"job-uid"}],"lastScheduleTime":"2026-11-13T01:00:00Z"}}),
        );
        assert_page(&m, &["Schedule", "Containers", "Probes", "Active Jobs"]);
        assert_eq!(
            names(&m, "Schedule"),
            [
                "Schedule",
                "Runs",
                "Time zone",
                "Next run",
                "Suspended",
                "Concurrency",
                "Last scheduled",
                "Last successful",
                "History limits"
            ]
        );
        assert_eq!(fact(&m, "Schedule", "Runs").value, "Every 5 min");
        assert_eq!(fact(&m, "Schedule", "Time zone").value, MISSING);
        assert_eq!(fact(&m, "Schedule", "Next run").value, MISSING);
        assert_eq!(fact(&m, "Schedule", "Suspended").tone, "warning");
        assert_eq!(fact(&m, "Schedule", "Concurrency").value, "Allow");
        assert_eq!(fact(&m, "Schedule", "Last successful").value, MISSING);
        assert_eq!(
            fact(&m, "Schedule", "History limits").value,
            "3 successful · 1 failed"
        );
        let job = &section(&m, "Active Jobs").rows[0].cells[0];
        assert_eq!(
            link(&m, job),
            (
                "batch/v1".into(),
                "Job".into(),
                "ops".into(),
                "nightly-29".into(),
                "job-uid".into()
            )
        );
        assert!(m.status.is_empty(), "a CronJob reports no health");
    }
    #[test]
    fn pod_runtime_opens_node_owner_and_account_and_lists_container_state() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"web-1","namespace":"shop",
                "ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"web-7d9f","uid":"rs-uid","controller":true}]},
            "spec":{"nodeName":"node-a","serviceAccountName":"web","containers":[{"name":"web","image":"nginx:1.27"},{"name":"sidecar","image":"envoy:1.30"}]},
            "status":{"phase":"Running","podIP":"10.1.0.4","podIPs":[{"ip":"10.1.0.4"}],"qosClass":"Burstable",
                "containerStatuses":[{"name":"web","ready":true,"restartCount":0},{"name":"sidecar","ready":false,"restartCount":7,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}}),
        );
        assert_page(&m, &["Runtime", "Containers"]);
        assert_eq!(
            names(&m, "Runtime"),
            [
                "Phase",
                "Containers ready",
                "Node",
                "Pod IP",
                "QoS class",
                "Controlled by",
                "Service account"
            ]
        );
        assert_eq!(fact(&m, "Runtime", "Containers ready").value, "1 of 2");
        assert_eq!(link(&m, fact(&m, "Runtime", "Node")).1, "Node");
        assert_eq!(link(&m, fact(&m, "Runtime", "Service account")).2, "shop");
        assert_eq!(link(&m, fact(&m, "Runtime", "Controlled by")).4, "rs-uid");
        assert_eq!(
            section(&m, "Containers").columns,
            [
                "Container",
                "Image",
                "Ready",
                "Restarts",
                "Ports",
                "Requests",
                "Limits"
            ]
        );
        assert_eq!(
            rows(&m, "Containers")[1][..4],
            ["sidecar", "envoy:1.30", "No · CrashLoopBackOff", "7"]
        );
        let pending = project(
            &json!({"apiVersion":"v1","kind":"Pod","spec":{"containers":[{"name":"a"}]},"status":{"phase":"Pending"}}),
        );
        assert_eq!(fact(&pending, "Runtime", "Node").value, MISSING);
        assert_eq!(fact(&pending, "Runtime", "Node").link, 0);
    }
    #[test]
    fn deployment_rollout_keeps_strategy_and_selector_and_paused_only_when_true() {
        let o = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"web","namespace":"shop","generation":1},
            "spec":{"replicas":0,"selector":{"matchLabels":{"app":"web"}},"strategy":{"type":"Recreate"},"template":template(json!({}))},
            "status":{"observedGeneration":1}});
        let m = project(&o);
        assert_page(&m, &["Rollout", "Containers", "Probes"]);
        assert_eq!(
            names(&m, "Rollout"),
            [
                "Desired",
                "Ready",
                "Updated",
                "Available",
                "Strategy",
                "Selector"
            ]
        );
        assert_eq!(fact(&m, "Rollout", "Ready").value, "0 of 0");
        assert_eq!(fact(&m, "Rollout", "Updated").value, "0");
        let mut paused = o.clone();
        paused["spec"]["paused"] = json!(true);
        assert_eq!(fact(&project(&paused), "Rollout", "Paused").value, "Yes");
    }
}
