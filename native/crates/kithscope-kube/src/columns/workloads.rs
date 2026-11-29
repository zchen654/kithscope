//! ReplicaSets, StatefulSets, DaemonSets, Jobs and CronJobs. Pods and
//! Deployments are native lists with their own columns.
use super::{Align, Cell, Column, Kind, SortKey};
use serde_json::Value;

const fn column(
    key: &'static str,
    title: &'static str,
    width: f32,
    priority: u8,
    grow: bool,
) -> Column {
    Column {
        key,
        title,
        width,
        align: Align::Start,
        sortable: true,
        priority,
        grow,
    }
}
/// A count-like column: numbers line up at the end.
const fn count(key: &'static str, title: &'static str, width: f32, priority: u8) -> Column {
    Column {
        align: Align::End,
        ..column(key, title, width, priority, false)
    }
}
fn array<'a>(object: &'a Value, pointer: &str) -> &'a [Value] {
    object
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn string<'a>(object: &'a Value, pointer: &str) -> Option<&'a str> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
/// At most `limit` items joined by ", ", then "+N".
fn list(items: impl IntoIterator<Item = String>, limit: usize) -> String {
    let items: Vec<String> = items.into_iter().collect();
    let mut text = items
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > limit {
        text.push_str(&format!(" +{}", items.len() - limit));
    }
    text
}
fn now() -> i64 {
    super::relative::now()
}
/// Unix seconds of an RFC 3339 timestamp field.
pub fn time(object: &Value, pointer: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(string(object, pointer)?)
        .ok()
        .map(|t| t.timestamp())
}
/// A status count. The API omits zero counts, so a reported status without the
/// field reads 0; an object without any status reads None.
pub fn status_count(object: &Value, field: &str) -> Option<u64> {
    let status = object["status"].as_object().filter(|s| !s.is_empty())?;
    Some(status.get(field).and_then(Value::as_u64).unwrap_or(0))
}
/// "ready/desired", sorted by ready then desired.
fn ready_cell(ready: u64, desired: u64) -> Cell {
    Cell::number(
        format!("{ready}/{desired}"),
        ready as f64 + desired as f64 / 1e6,
    )
}
fn number_cell(value: Option<u64>) -> Cell {
    value.map_or_else(Cell::missing, |n| Cell::number(n.to_string(), n as f64))
}
/// The controlling owner (or the first owner): kind and name.
pub(crate) fn owner(object: &Value) -> Option<(&str, &str)> {
    let owners = array(object, "/metadata/ownerReferences");
    let owner = owners
        .iter()
        .find(|o| o["controller"] == true)
        .or_else(|| owners.first())?;
    Some((string(owner, "/kind")?, string(owner, "/name")?))
}
/// The owner's name when it is the kind expected for this resource
/// (a ReplicaSet's Deployment, a Job's CronJob), else "Kind name".
fn owner_cell(object: &Value, expected: &str) -> Cell {
    match owner(object) {
        Some((kind, name)) if kind == expected => Cell::text(name),
        Some((kind, name)) => Cell::text(format!("{kind} {name}")),
        None => Cell::missing(),
    }
}
/// The distinct images of a Pod template's containers, in order.
pub(crate) fn images(template: &Value) -> Vec<String> {
    let mut images: Vec<String> = Vec::new();
    for container in array(template, "/spec/containers") {
        if let Some(image) = string(container, "/image")
            && !images.iter().any(|i| i == image)
        {
            images.push(image.to_owned());
        }
    }
    images
}
fn images_cell(template: &Value) -> Cell {
    let images = images(template);
    if images.is_empty() {
        Cell::missing()
    } else {
        Cell::text(list(images, 2))
    }
}
/// A label selector's terms, one chip each: `k=v` for `matchLabels`, then
/// `key in (a, b)`, `key notin (a)`, `key` or `!key` for expressions. Empty when
/// it selects everything.
pub fn selector_parts(selector: &Value) -> Vec<String> {
    let mut parts: Vec<String> = selector["matchLabels"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
        .collect();
    for expression in array(selector, "/matchExpressions") {
        let key = expression["key"].as_str().unwrap_or("?");
        let values: Vec<&str> = array(expression, "/values")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        parts.push(match expression["operator"].as_str().unwrap_or("?") {
            "Exists" => key.to_owned(),
            "DoesNotExist" => format!("!{key}"),
            operator => format!("{key} {} ({})", operator.to_lowercase(), values.join(", ")),
        });
    }
    parts
}
/// "k=v, k2=v2" for a plain label map; empty when it has none.
fn labels_text(map: &Value) -> String {
    list(
        map.as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default())),
        4,
    )
}

pub(crate) static REPLICA_SET: Kind = Kind {
    columns: &[
        count("ready", "Ready", 72., 1),
        column("owner", "Owner", 150., 2, false),
        column("images", "Images", 200., 3, true),
    ],
    cells: replica_set,
};
/// Desired replicas; the API defaults an unset count to 1.
pub fn desired(object: &Value) -> u64 {
    object
        .pointer("/spec/replicas")
        .and_then(Value::as_u64)
        .unwrap_or(1)
}
fn replica_set(o: &Value) -> Vec<Cell> {
    vec![
        ready_cell(status_count(o, "readyReplicas").unwrap_or(0), desired(o)),
        owner_cell(o, "Deployment"),
        images_cell(&o["spec"]["template"]),
    ]
}

pub(crate) static STATEFUL_SET: Kind = Kind {
    columns: &[
        count("ready", "Ready", 72., 1),
        column("service", "Service", 140., 2, false),
        column("update-strategy", "Update strategy", 150., 3, false),
        column("images", "Images", 200., 4, true),
    ],
    cells: stateful_set,
};
/// A StatefulSet's or DaemonSet's update strategy: "RollingUpdate",
/// "RollingUpdate · partition 2", "RollingUpdate · max unavailable 1",
/// "OnDelete".
pub fn update_strategy(o: &Value) -> String {
    let strategy = &o["spec"]["updateStrategy"];
    let mut text = string(strategy, "/type")
        .unwrap_or("RollingUpdate")
        .to_owned();
    if text == "RollingUpdate" {
        if let Some(partition) = strategy
            .pointer("/rollingUpdate/partition")
            .and_then(Value::as_u64)
            .filter(|p| *p > 0)
        {
            text.push_str(&format!(" · partition {partition}"));
        }
        for (key, name) in [
            ("maxUnavailable", "max unavailable"),
            ("maxSurge", "max surge"),
        ] {
            if let Some(value) = strategy
                .pointer(&format!("/rollingUpdate/{key}"))
                .filter(|v| !v.is_null())
            {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                text.push_str(&format!(" · {name} {value}"));
            }
        }
    }
    text
}
fn stateful_set(o: &Value) -> Vec<Cell> {
    vec![
        ready_cell(status_count(o, "readyReplicas").unwrap_or(0), desired(o)),
        string(o, "/spec/serviceName").map_or_else(Cell::missing, Cell::text),
        Cell::text(update_strategy(o)),
        images_cell(&o["spec"]["template"]),
    ]
}

/// kubectl's counts in the room a list has beside the usage columns: Ready
/// over desired Pods ("3/4", as the other workloads read), Up-to-date and
/// Available, then the node selector. Current is in the inspector.
pub(crate) static DAEMON_SET: Kind = Kind {
    columns: &[
        count("ready", "Ready", 72., 1),
        count("up-to-date", "Up-to-date", 88., 2),
        count("available", "Available", 80., 2),
        column("node-selector", "Node selector", 170., 3, true),
    ],
    cells: daemon_set,
};
fn daemon_set(o: &Value) -> Vec<Cell> {
    let selector = labels_text(&o["spec"]["template"]["spec"]["nodeSelector"]);
    vec![
        match status_count(o, "desiredNumberScheduled") {
            Some(desired) => ready_cell(status_count(o, "numberReady").unwrap_or(0), desired),
            None => Cell::missing(),
        },
        number_cell(status_count(o, "updatedNumberScheduled")),
        number_cell(status_count(o, "numberAvailable")),
        if selector.is_empty() {
            Cell::missing()
        } else {
            Cell::text(selector)
        },
    ]
}

pub(crate) static JOB: Kind = Kind {
    columns: &[
        count("completions", "Completions", 96., 1),
        count("duration", "Duration", 88., 2),
        column("owner", "Owner", 160., 3, true),
    ],
    cells: job,
};
/// Succeeded of required completions, as kubectl reads it: "3/5"; a work
/// queue without completions reads "1/1 of 3" with its parallelism.
pub(crate) fn completions(o: &Value) -> (String, f64) {
    let succeeded = status_count(o, "succeeded").unwrap_or(0);
    match o.pointer("/spec/completions").and_then(Value::as_u64) {
        Some(total) => (
            format!("{succeeded}/{total}"),
            succeeded as f64 + total as f64 / 1e6,
        ),
        None => {
            let parallelism = o
                .pointer("/spec/parallelism")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            (
                if parallelism > 1 {
                    format!("{succeeded}/1 of {parallelism}")
                } else {
                    format!("{succeeded}/1")
                },
                succeeded as f64 + 1e-6,
            )
        }
    }
}
/// Seconds a Job ran: start to completion (or to its failure), or to `now`
/// while it is active. None before it starts or when the times disagree.
pub fn job_seconds(o: &Value, now: i64) -> Option<i64> {
    let start = time(o, "/status/startTime")?;
    let failed = array(o, "/status/conditions")
        .iter()
        .find(|c| c["type"] == "Failed" && c["status"] == "True")
        .and_then(|c| time(c, "/lastTransitionTime"));
    let end = time(o, "/status/completionTime")
        .or(failed)
        .or_else(|| (status_count(o, "active").unwrap_or(0) > 0).then_some(now))?;
    (end >= start).then_some(end - start)
}
/// A duration as a list reads it: "45s", "2m 3s", "1h 5m", "2d 3h".
pub fn duration_text(seconds: i64) -> String {
    let s = seconds.max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else if s < 86400 {
        format!("{}h {}m", s / 3600, s / 60 % 60)
    } else {
        format!("{}d {}h", s / 86400, s / 3600 % 24)
    }
}
fn job(o: &Value) -> Vec<Cell> {
    job_at(o, now())
}
fn job_at(o: &Value, now: i64) -> Vec<Cell> {
    let (text, sort) = completions(o);
    let seconds = job_seconds(o, now);
    // A running Job's Duration grows until it ends.
    if let Some(s) = seconds
        && job_seconds(o, now + 1) != seconds
    {
        super::relative::note(super::relative::duration_due(s, now));
    }
    vec![
        Cell::number(text, sort),
        seconds.map_or_else(Cell::missing, |s| Cell::number(duration_text(s), s as f64)),
        owner_cell(o, "CronJob"),
    ]
}

pub(crate) static CRON_JOB: Kind = Kind {
    columns: &[
        column("schedule", "Schedule", 140., 1, true),
        column("suspend", "Suspend", 80., 2, false),
        count("active", "Active", 72., 2),
        count("last-schedule", "Last schedule", 104., 1),
        count("last-success", "Last successful", 112., 3),
    ],
    cells: cron_job,
};
/// How long ago, as a list reads it: "45s ago", "5m ago", "3h ago", "12d ago".
pub fn ago(seconds: i64) -> String {
    format!("{} ago", super::age(seconds))
}
fn cron_job(o: &Value) -> Vec<Cell> {
    cron_job_at(o, now())
}
fn cron_job_at(o: &Value, now: i64) -> Vec<Cell> {
    let since = |pointer: &str| {
        time(o, pointer).map_or_else(Cell::missing, |t| {
            // Ascending is the most recent first, like Age.
            Cell::number(
                format!("{} ago", super::relative::since_at(t, now)),
                -(t as f64),
            )
        })
    };
    let schedule = string(o, "/spec/schedule");
    vec![
        schedule.map_or_else(Cell::missing, |s| {
            Cell::text(schedule_text(s).unwrap_or_else(|| s.to_owned()))
        }),
        if o.pointer("/spec/suspend") == Some(&Value::Bool(true)) {
            Cell::sorted("Yes", Some(SortKey::Number(0.)))
        } else {
            Cell::sorted("No", Some(SortKey::Number(1.)))
        },
        {
            let active = array(o, "/status/active").len();
            Cell::number(active.to_string(), active as f64)
        },
        since("/status/lastScheduleTime"),
        since("/status/lastSuccessfulTime"),
    ]
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// A plain decimal within `0..=max`.
fn plain(field: &str, max: u32) -> Option<u32> {
    if field.is_empty() || field.len() > 2 || !field.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    field.parse().ok().filter(|n| *n <= max)
}
/// `*/n`, with `*` as `*/1`.
fn every(field: &str) -> Option<u32> {
    match field {
        "*" => Some(1),
        _ => plain(field.strip_prefix("*/")?, 59).filter(|n| *n > 0),
    }
}
fn weekday(field: &str) -> Option<usize> {
    if let Some(n) = plain(field, 7) {
        return Some(n as usize % 7);
    }
    DAYS.iter().position(|d| d.eq_ignore_ascii_case(field))
}
/// Weekdays as "Mon", "Mon–Fri" or "Mon, Wed".
fn weekdays(field: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in field.split(',') {
        parts.push(match part.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (weekday(a)?, weekday(b)?);
                // 7 closes a range as Sunday ("5-7" is Fri–Sun).
                if a >= b && !(b == 0 && part.ends_with('7')) {
                    return None;
                }
                format!("{}–{}", DAYS[a], DAYS[b])
            }
            None => DAYS[weekday(part)?].to_owned(),
        });
    }
    Some(parts.join(", "))
}
/// A readable form of a CronJob schedule when it is exact and short: "Every
/// 5 min", "Hourly at :15", "Every 6 h at :00", "Daily 02:30", "Mon–Fri
/// 09:00", "Monthly (day 1) 00:00". None for anything else, which reads raw.
pub fn schedule_text(schedule: &str) -> Option<String> {
    let schedule = schedule.trim();
    if let Some(interval) = schedule.strip_prefix("@every ") {
        return Some(format!("Every {}", interval.trim()));
    }
    let expanded = match schedule {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        "@yearly" | "@annually" => return Some("Yearly (Jan 1) 00:00".into()),
        _ => schedule,
    };
    let fields: Vec<&str> = expanded.split_whitespace().collect();
    let [minute, hour, day, month, week] = fields[..] else {
        return None;
    };
    if month != "*" {
        return None;
    }
    let any = |f: &str| f == "*" || f == "?";
    if hour == "*" && any(day) && any(week) {
        if let Some(n) = every(minute).filter(|n| 60 % n == 0) {
            return Some(if n == 1 {
                "Every minute".into()
            } else {
                format!("Every {n} min")
            });
        }
        return plain(minute, 59).map(|m| format!("Hourly at :{m:02}"));
    }
    let minute = plain(minute, 59)?;
    if let Some(n) = hour
        .strip_prefix("*/")
        .and_then(|n| plain(n, 23))
        .filter(|n| *n > 0 && 24 % n == 0)
    {
        return (any(day) && any(week)).then(|| {
            if n == 1 {
                format!("Hourly at :{minute:02}")
            } else {
                format!("Every {n} h at :{minute:02}")
            }
        });
    }
    let at = format!("{:02}:{minute:02}", plain(hour, 23)?);
    match (any(day), any(week)) {
        (true, true) => Some(format!("Daily {at}")),
        (true, false) => Some(format!("{} {at}", weekdays(week)?)),
        (false, true) => plain(day, 31)
            .filter(|d| *d > 0)
            .map(|d| format!("Monthly (day {d}) {at}")),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MISSING, compare, sort_key};
    use super::*;
    use serde_json::json;
    fn texts(kind: &Kind, o: Value) -> Vec<String> {
        let cells = (kind.cells)(&o);
        assert_eq!(cells.len(), kind.columns.len());
        cells.into_iter().map(|c| c.text).collect()
    }
    const NOW: i64 = 1_763_380_800; // 2025-11-17T12:00:00Z
    #[test]
    fn replica_set_columns_read_ready_owner_and_images() {
        let o = json!({"metadata":{"ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"web","uid":"d","controller":true}]},
            "spec":{"replicas":3,"template":{"spec":{"containers":[{"name":"a","image":"nginx:1.27"},{"name":"b","image":"envoy:1.30"},{"name":"c","image":"nginx:1.27"}]}}},
            "status":{"replicas":3,"readyReplicas":2,"observedGeneration":1}});
        assert_eq!(
            texts(&REPLICA_SET, o),
            ["2/3", "web", "nginx:1.27, envoy:1.30"]
        );
        // An old ReplicaSet scaled to zero: the API omits zero counts.
        let old = json!({"spec":{"replicas":0,"template":{"spec":{"containers":[]}}},"status":{"replicas":0,"observedGeneration":4}});
        assert_eq!(texts(&REPLICA_SET, old), ["0/0", MISSING, MISSING]);
        let foreign = json!({"metadata":{"ownerReferences":[{"kind":"Rollout","name":"canary"}]},"spec":{"replicas":1}});
        assert_eq!(texts(&REPLICA_SET, foreign)[..2], ["0/1", "Rollout canary"]);
        let many = json!({"spec":{"template":{"spec":{"containers":[{"image":"a"},{"image":"b"},{"image":"c"},{"image":"d"}]}}}});
        assert_eq!(texts(&REPLICA_SET, many)[2], "a, b +2");
    }
    #[test]
    fn stateful_set_columns_read_service_and_partitioned_strategy() {
        let o = json!({"spec":{"replicas":3,"serviceName":"db","updateStrategy":{"type":"RollingUpdate","rollingUpdate":{"partition":2}},"template":{"spec":{"containers":[{"image":"postgres:17"}]}}},"status":{"readyReplicas":3}});
        assert_eq!(
            texts(&STATEFUL_SET, o),
            ["3/3", "db", "RollingUpdate · partition 2", "postgres:17"]
        );
        let on_delete = json!({"spec":{"replicas":2,"updateStrategy":{"type":"OnDelete"}}});
        assert_eq!(
            texts(&STATEFUL_SET, on_delete)[..3],
            ["0/2", MISSING, "OnDelete"]
        );
        let unavailable = json!({"spec":{"updateStrategy":{"rollingUpdate":{"partition":0,"maxUnavailable":"25%"}}}});
        assert_eq!(
            texts(&STATEFUL_SET, unavailable)[2],
            "RollingUpdate · max unavailable 25%"
        );
    }
    #[test]
    fn daemon_set_columns_count_like_kubectl_and_name_the_node_selector() {
        let o = json!({"spec":{"template":{"spec":{"nodeSelector":{"kubernetes.io/os":"linux"},"containers":[{"image":"fluent-bit:3"}]}}},
            "status":{"desiredNumberScheduled":5,"currentNumberScheduled":5,"numberReady":4,"updatedNumberScheduled":5,"numberAvailable":4}});
        assert_eq!(
            texts(&DAEMON_SET, o),
            ["4/5", "5", "4", "kubernetes.io/os=linux"]
        );
        // Zero counts are omitted by the API; no status at all reads "—".
        let none = json!({"status":{"desiredNumberScheduled":0,"observedGeneration":1}});
        assert_eq!(texts(&DAEMON_SET, none), ["0/0", "0", "0", MISSING]);
        assert_eq!(
            texts(&DAEMON_SET, json!({})),
            [MISSING, MISSING, MISSING, MISSING]
        );
    }
    #[test]
    fn selector_parts_are_one_chip_per_term() {
        let selector = json!({"matchLabels":{"app":"web"},"matchExpressions":[
            {"key":"tier","operator":"In","values":["a","b"]},
            {"key":"zone","operator":"NotIn","values":["x"]},
            {"key":"canary","operator":"DoesNotExist"},
            {"key":"team","operator":"Exists"}]});
        assert_eq!(
            selector_parts(&selector),
            [
                "app=web",
                "tier in (a, b)",
                "zone notin (x)",
                "!canary",
                "team"
            ]
        );
        assert!(selector_parts(&json!({})).is_empty());
        assert!(selector_parts(&Value::Null).is_empty());
    }
    #[test]
    fn job_columns_read_completions_duration_and_cron_owner() {
        let done = json!({"metadata":{"ownerReferences":[{"kind":"CronJob","name":"nightly","controller":true}]},
            "spec":{"completions":5,"parallelism":2},
            "status":{"succeeded":5,"startTime":"2025-11-17T11:00:00Z","completionTime":"2025-11-17T11:02:03Z"}});
        let cells = job_at(&done, NOW);
        assert_eq!(
            cells.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            ["5/5", "2m 3s", "nightly"]
        );
        assert_eq!(cells[1].sort, Some(SortKey::Number(123.)));
        let running = json!({"spec":{"completions":3},"status":{"active":1,"succeeded":1,"startTime":"2025-11-17T09:30:00Z"}});
        assert_eq!(
            job_at(&running, NOW)
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["1/3", "2h 30m", MISSING]
        );
        let failed = json!({"spec":{"parallelism":3},"status":{"failed":6,"startTime":"2025-11-17T11:59:00Z","conditions":[{"type":"Failed","status":"True","lastTransitionTime":"2025-11-17T11:59:45Z"}]}});
        assert_eq!(
            job_at(&failed, NOW)
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()[..2],
            ["0/1 of 3", "45s"]
        );
        let pending = json!({"spec":{"completions":1}});
        assert_eq!(job_at(&pending, NOW)[1].text, MISSING);
        assert_eq!(duration_text(2 * 86400 + 3 * 3600 + 59), "2d 3h");
    }
    #[test]
    fn cron_job_columns_read_schedule_suspend_active_and_recency() {
        let o = json!({"spec":{"schedule":"*/5 * * * *","suspend":false},
            "status":{"active":[{"name":"j1"}],"lastScheduleTime":"2025-11-17T11:55:00Z","lastSuccessfulTime":"2025-11-15T12:00:00Z"}});
        let cells = cron_job_at(&o, NOW);
        assert_eq!(
            cells.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            ["Every 5 min", "No", "1", "5m ago", "2d ago"]
        );
        let raw = json!({"spec":{"schedule":"0 0 */2 * MON","suspend":true}});
        assert_eq!(
            cron_job_at(&raw, NOW)
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["0 0 */2 * MON", "Yes", "0", MISSING, MISSING]
        );
    }
    #[test]
    fn relative_cells_reformat_at_a_later_instant_and_say_when() {
        use super::super::relative::at;
        let cron = json!({"apiVersion":"batch/v1","kind":"CronJob","spec":{"schedule":"*/5 * * * *"},
            "status":{"lastScheduleTime":"2025-11-17T11:55:10Z"}});
        let texts = |now| at(now, || (CRON_JOB.cells)(&cron)[3].text.clone());
        // 4m 50s: "5m" is 10 s away, but minutes re-read after 30 s.
        assert_eq!(texts(NOW), ("4m ago".into(), Some(NOW + 30)));
        assert_eq!(texts(NOW + 30).0, "5m ago");
        // A running Job's Duration re-reads every 5 s; a finished one never.
        let running = json!({"apiVersion":"batch/v1","kind":"Job","status":{"active":1,"startTime":"2025-11-17T11:59:00Z"}});
        let (cells, due) = at(NOW, || (JOB.cells)(&running));
        assert_eq!((cells[1].text.as_str(), due), ("1m 0s", Some(NOW + 5)));
        let done = json!({"apiVersion":"batch/v1","kind":"Job","status":{"succeeded":1,
            "startTime":"2025-11-17T11:00:00Z","completionTime":"2025-11-17T11:02:03Z"}});
        assert_eq!(at(NOW, || (JOB.cells)(&done)).1, None);
    }
    #[test]
    fn readable_schedules_are_exact_or_absent() {
        for (schedule, readable) in [
            ("* * * * *", Some("Every minute")),
            ("*/1 * * * *", Some("Every minute")),
            ("*/15 * * * *", Some("Every 15 min")),
            ("*/7 * * * *", None),
            ("15 * * * *", Some("Hourly at :15")),
            ("@hourly", Some("Hourly at :00")),
            ("0 */6 * * *", Some("Every 6 h at :00")),
            ("0 */5 * * *", None),
            ("30 2 * * *", Some("Daily 02:30")),
            ("@daily", Some("Daily 00:00")),
            ("0 9 * * 1-5", Some("Mon–Fri 09:00")),
            ("0 9 * * MON,wed", Some("Mon, Wed 09:00")),
            ("0 18 * * 5-7", Some("Fri–Sun 18:00")),
            ("@weekly", Some("Sun 00:00")),
            ("0 0 1 * *", Some("Monthly (day 1) 00:00")),
            ("@yearly", Some("Yearly (Jan 1) 00:00")),
            ("@every 1h30m", Some("Every 1h30m")),
            ("0 0 1 * 1", None),
            ("0 0 * 1 *", None),
            ("0 0 0 * * *", None),
            ("1-5 * * * *", None),
            ("60 * * * *", None),
            ("CRON_TZ=UTC 0 9 * * *", None),
        ] {
            assert_eq!(schedule_text(schedule).as_deref(), readable, "{schedule}");
        }
    }
    #[test]
    fn counts_and_recency_sort_by_value_with_missing_last() {
        let rs = |ready: u64, desired: u64| json!({"apiVersion":"apps/v1","kind":"ReplicaSet","spec":{"replicas":desired},"status":{"readyReplicas":ready}});
        assert_eq!(
            compare(
                &sort_key(&rs(2, 10), "ready"),
                &sort_key(&rs(10, 10), "ready"),
                false
            ),
            std::cmp::Ordering::Less,
            "2 before 10"
        );
        let cron = |last: Option<&str>| json!({"apiVersion":"batch/v1","kind":"CronJob","spec":{"schedule":"@daily"},"status":{"lastScheduleTime":last}});
        let (recent, older, never) = (
            sort_key(&cron(Some("2026-11-17T00:00:00Z")), "last-schedule"),
            sort_key(&cron(Some("2026-11-10T00:00:00Z")), "last-schedule"),
            sort_key(&cron(None), "last-schedule"),
        );
        assert_eq!(compare(&recent, &older, false), std::cmp::Ordering::Less);
        assert_eq!(compare(&never, &older, true), std::cmp::Ordering::Greater);
    }
}
