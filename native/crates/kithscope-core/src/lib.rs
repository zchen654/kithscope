//! UI-independent feasibility model. Fixtures never read kubeconfig.
pub mod condition;
pub mod log_format;
pub mod log_session;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

pub const RECOVERY_SECONDS: u64 = 30 * 60;
pub const MAX_RETAINED_LOG_LINE_BYTES: usize = 64 * 1024;
pub const MAX_VISIBLE_LOG_TAIL_BYTES: usize = 32 * 1024;

const INGESTION_TRUNCATED: &str = " [ingestion truncated]";
const DISPLAY_TRUNCATED: &str = " [display truncated]";
const OLDER_LINES_OMITTED: &str = "[older log lines omitted]\n";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PodRow {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub ready: bool,
    pub restarts: u32,
    pub last_restart: Option<u64>,
    pub cpu_milli: u32,
    pub memory_mib: u32,
    /// Live usage from metrics-server reached this row; fixture rows carry
    /// their own values.
    #[serde(default)]
    pub cpu_reported: bool,
    #[serde(default)]
    pub memory_reported: bool,
    #[serde(default)]
    pub created_at_ns: Option<i128>,
    pub node: String,
    pub created_at: u64,
    pub scheduling_failure: bool,
    pub deleting_since: Option<u64>,
    /// A running container keeps stdin open (`stdin: true`), so Attach can
    /// reach it.
    #[serde(default)]
    pub attachable: bool,
    /// The object's `metadata.resourceVersion` (at most
    /// `MAX_RESOURCE_VERSION_BYTES`), which changes exactly when the object
    /// does; `None` when absent or longer.
    #[serde(default)]
    pub resource_version: Option<String>,
    /// The container whose last instance ended most recently, so its previous
    /// logs can be read; `None` when no container has restarted.
    #[serde(default)]
    pub previous_container: Option<String>,
}
/// The longest resourceVersion a row carries.
pub const MAX_RESOURCE_VERSION_BYTES: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Active,
    Recovered,
}
impl PodRow {
    /// Creation time, including compact rows written before nanoseconds were stored.
    pub fn creation_second(&self) -> Option<u64> {
        (self.created_at != 0 || self.created_at_ns.is_some()).then_some(self.created_at)
    }

    pub fn attention(&self, now: u64) -> Option<Attention> {
        match self.status.as_str() {
            // "Available" is a ready Deployment; "Scaled to 0" asked for none.
            "Succeeded" | "Completed" | "Available" | "Scaled to 0" => None,
            "Running" if !self.ready => Some(Attention::Active),
            "Running"
                if self.restarts > 0
                    && self
                        .last_restart
                        .is_some_and(|at| at <= now && now - at <= RECOVERY_SECONDS) =>
            {
                Some(Attention::Recovered)
            }
            "Running" => None,
            "Pending" => self.scheduling_failure.then_some(Attention::Active),
            "ContainerCreating" => {
                (now.saturating_sub(self.created_at) > 600).then_some(Attention::Active)
            }
            "Terminating" => self
                .deleting_since
                .filter(|at| now.saturating_sub(*at) > 300)
                .map(|_| Attention::Active),
            s if s.starts_with("Init:")
                && s[5..]
                    .split_once('/')
                    .is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok()) =>
            {
                None
            }
            _ => Some(Attention::Active),
        }
    }
}

pub fn namespaces(count: usize) -> Vec<String> {
    (0..count)
        .map(|i| {
            if i == 0 {
                "payments".into()
            } else if i == 1 {
                "kube-system".into()
            } else {
                format!("team-{i:04}")
            }
        })
        .collect()
}
pub fn fixtures(count: usize, namespace_count: usize, now: u64) -> Vec<PodRow> {
    let spaces = namespaces(namespace_count.max(1));
    (0..count)
        .map(|i| {
            let case = i % 40;
            PodRow {
                uid: format!("fixture-uid-{i:08}"),
                name: format!(
                    "{}-{:06}-a7f9c",
                    if i % 2 == 0 {
                        "checkout-api"
                    } else {
                        "payment-worker"
                    },
                    i
                ),
                namespace: spaces[i % spaces.len()].clone(),
                status: match case {
                    0 => "CrashLoopBackOff",
                    1 => "Pending",
                    2 => "Init:CrashLoopBackOff",
                    _ => "Running",
                }
                .into(),
                ready: case > 2 && case != 4,
                restarts: if case == 0 {
                    12
                } else if case == 3 {
                    3
                } else {
                    0
                },
                last_restart: (case == 0 || case == 3).then_some(now.saturating_sub(120)),
                cpu_milli: (i % 120) as u32,
                memory_mib: 32 + (i % 240) as u32,
                cpu_reported: false,
                memory_reported: false,
                created_at_ns: None,
                node: format!("worker-{:02}", i % 20),
                created_at: now.saturating_sub(3600 + i as u64 * 13),
                scheduling_failure: case == 1,
                deleting_since: None,
                attachable: false,
                resource_version: None,
                previous_container: None,
            }
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub namespaces: Vec<String>,
    pub attention_only: bool,
    pub status: String,
    pub sort: String,
    pub descending: bool,
}
impl Query {
    /// Filters within an already selected namespace scope, in its existing order.
    pub fn row_filter(&self, now: u64) -> impl Fn(&PodRow) -> bool + '_ {
        let text = self.text.trim().to_lowercase();
        move |row| {
            (!self.attention_only || row.attention(now).is_some())
                && (self.status.is_empty() || row.status == self.status)
                && (text.is_empty()
                    || row.name.contains(&text)
                    || row.namespace.contains(&text)
                    || row.status.to_lowercase().contains(&text))
        }
    }
}
pub fn query(rows: &[PodRow], request: &Query, now: u64) -> Vec<usize> {
    query_rows(rows, request, now)
}

/// Projects either owned or shared rows without copying their payloads.
pub fn query_rows<R: std::borrow::Borrow<PodRow>>(
    rows: &[R],
    request: &Query,
    now: u64,
) -> Vec<usize> {
    query_rows_with_values(rows, request, now, |row| match request.sort.as_str() {
        "cpu" => Some(i64::from(row.cpu_milli)),
        "memory" => Some(i64::from(row.memory_mib)),
        _ => None,
    })
}

/// The browser knows which live cells have measurements and which replica
/// counts belong to this publication. Extract those keys once per row.
pub fn query_rows_with_values<R: std::borrow::Borrow<PodRow>>(
    rows: &[R],
    request: &Query,
    now: u64,
    value: impl Fn(&PodRow) -> Option<i64>,
) -> Vec<usize> {
    let matches = request.row_filter(now);
    let mut indices: Vec<_> = rows
        .iter()
        .map(|row| row.borrow())
        .enumerate()
        .filter(|(_, row)| {
            (request.namespaces.is_empty() || request.namespaces.contains(&row.namespace))
                && matches(row)
        })
        .map(|(i, _)| i)
        .collect();
    if matches!(
        request.sort.as_str(),
        "cpu" | "memory" | "updated" | "available"
    ) {
        indices.sort_by_cached_key(|&index| {
            let row = rows[index].borrow();
            let number = value(row);
            // Keep absent samples last, including when zero is a real sample.
            let rank = number.map(|v| if request.descending { !v } else { v });
            (rank.is_none(), rank, row.name.as_str(), row.uid.as_str())
        });
        return indices;
    }
    indices.sort_unstable_by(|&a, &b| {
        let (a, b) = (rows[a].borrow(), rows[b].borrow());
        let order = match request.sort.as_str() {
            "restarts" => a.restarts.cmp(&b.restarts),
            "namespace" => a.namespace.cmp(&b.namespace),
            "status" => a.status.cmp(&b.status),
            // Not-ready rows first when ascending: the column exists to find them.
            "ready" => a.ready.cmp(&b.ready).then_with(|| a.name.cmp(&b.name)),
            "node" => a.node.cmp(&b.node).then_with(|| a.name.cmp(&b.name)),
            "age" => b.created_at.cmp(&a.created_at),
            _ => a.name.cmp(&b.name),
        }
        .then_with(|| a.uid.cmp(&b.uid));
        if request.descending {
            order.reverse()
        } else {
            order
        }
    });
    indices
}

/// Retained payload and visible tails have separate byte bounds. Both clip only at UTF-8 boundaries.
pub struct LogBuffer {
    pub lines: VecDeque<(u64, String)>,
    pub bytes: usize,
    pub evicted: u64,
    pub truncated: u64,
    max_lines: usize,
    max_bytes: usize,
    next: u64,
    truncated_lines: BTreeSet<u64>,
}
impl LogBuffer {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        assert!(max_lines > 0 && max_bytes > 0);
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            evicted: 0,
            truncated: 0,
            max_lines,
            max_bytes,
            next: 1,
            truncated_lines: BTreeSet::new(),
        }
    }
    pub fn push(&mut self, mut line: String) {
        let line_limit = self.max_bytes.min(MAX_RETAINED_LOG_LINE_BYTES);
        if line.len() > line_limit {
            let end = line.floor_char_boundary(line_limit);
            line.truncate(end);
            // Truncation alone retains the oversized allocation. Retained payload
            // limits would otherwise hide unbounded capacity for adversarial lines.
            line.shrink_to_fit();
            self.truncated += 1;
            self.truncated_lines.insert(self.next);
        }
        // A short line can also arrive in a much larger reusable input buffer.
        // Do not retain that spare allocation for every ring-buffer entry.
        if line.capacity() > line_limit || line.capacity() > line.len().saturating_mul(2) {
            line.shrink_to_fit();
        }
        while self.lines.len() >= self.max_lines || line.len() > self.max_bytes - self.bytes {
            if let Some((id, old)) = self.lines.pop_front() {
                self.bytes -= old.len();
                self.evicted += 1;
                self.truncated_lines.remove(&id);
            }
        }
        self.bytes += line.len();
        self.lines.push_back((self.next, line));
        self.next += 1;
    }
    pub fn tail(&self, count: usize) -> String {
        let count = count.min(self.lines.len());
        if count == 0 {
            return String::new();
        }
        let selected = self.lines.iter().rev().take(count);
        let full_bytes = selected.clone().fold(count - 1, |bytes, (id, line)| {
            bytes
                .saturating_add(format!("{id:>6}  ").len())
                .saturating_add(line.len())
                .saturating_add(if self.truncated_lines.contains(id) {
                    INGESTION_TRUNCATED.len()
                } else {
                    0
                })
        });
        // Reserve space for a visible omission notice before selecting newest
        // lines. No intermediate rendered allocation exceeds the display budget.
        let limited = full_bytes > MAX_VISIBLE_LOG_TAIL_BYTES;
        let mut remaining = MAX_VISIBLE_LOG_TAIL_BYTES
            - if limited {
                OLDER_LINES_OMITTED.len()
            } else {
                0
            };
        let mut rendered = Vec::new();
        for (id, line) in selected {
            let prefix = format!("{id:>6}  ");
            let ingestion_marker = if self.truncated_lines.contains(id) {
                INGESTION_TRUNCATED
            } else {
                ""
            };
            let separator = usize::from(!rendered.is_empty());
            let full_size = prefix.len() + line.len() + ingestion_marker.len() + separator;
            if full_size <= remaining {
                rendered.push(format!("{prefix}{line}{ingestion_marker}"));
                remaining -= full_size;
                continue;
            }
            let overhead =
                prefix.len() + ingestion_marker.len() + DISPLAY_TRUNCATED.len() + separator;
            if overhead <= remaining {
                let end = line.floor_char_boundary(remaining - overhead);
                rendered.push(format!(
                    "{prefix}{}{ingestion_marker}{DISPLAY_TRUNCATED}",
                    &line[..end]
                ));
            }
            break;
        }
        let omitted = rendered.len() < count;
        rendered.reverse();
        let mut output = String::with_capacity(MAX_VISIBLE_LOG_TAIL_BYTES.min(full_bytes));
        if omitted {
            output.push_str(OLDER_LINES_OMITTED);
        }
        for (index, line) in rendered.iter().enumerate() {
            if index != 0 {
                output.push('\n');
            }
            output.push_str(line);
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn creation_second_distinguishes_missing_epoch_and_legacy_seconds() {
        let mut row = fixtures(1, 1, 10_000).pop().unwrap();
        row.created_at = 0;
        row.created_at_ns = None;
        assert_eq!(row.creation_second(), None);
        row.created_at_ns = Some(0);
        assert_eq!(row.creation_second(), Some(0));
        row.created_at_ns = None;
        row.created_at = 100;
        assert_eq!(row.creation_second(), Some(100));
    }

    #[test]
    fn recovery_expires_and_active_issue_wins() {
        let mut p = fixtures(4, 1, 10_000).pop().unwrap();
        assert_eq!(p.attention(10_000), Some(Attention::Recovered));
        assert_eq!(p.attention(11_681), None);
        p.ready = false;
        assert_eq!(p.attention(10_000), Some(Attention::Active));
        p.ready = true;
        p.last_restart = None;
        p.restarts = 99;
        assert_eq!(p.attention(10_000), None);
    }
    #[test]
    fn ordinary_pending_and_completed_jobs_are_not_failures() {
        let mut p = fixtures(1, 1, 10_000).pop().unwrap();
        p.status = "Pending".into();
        p.scheduling_failure = false;
        assert_eq!(p.attention(10_000), None);
        p.scheduling_failure = true;
        assert_eq!(p.attention(10_000), Some(Attention::Active));
        p.status = "Succeeded".into();
        assert_eq!(p.attention(10_000), None);
    }
    #[test]
    fn numeric_sort_scope_and_stable_uid() {
        let rows = fixtures(1_000, 50, 10_000);
        let q = Query {
            namespaces: vec!["payments".into()],
            sort: "cpu".into(),
            ..Default::default()
        };
        let ids = query(&rows, &q, 10_000);
        assert_eq!(ids.len(), 20);
        assert!(
            ids.windows(2)
                .all(|w| rows[w[0]].cpu_milli <= rows[w[1]].cpu_milli)
        );
        assert!(ids.iter().all(|i| rows[*i].namespace == "payments"));
    }
    #[test]
    fn ready_and_node_sort_by_their_own_values() {
        let mut rows = fixtures(40, 2, 10_000);
        for (i, row) in rows.iter_mut().enumerate() {
            row.ready = i % 3 != 0;
            row.node = format!("worker-{:02}", 40 - i);
        }
        let ready = query(
            &rows,
            &Query {
                sort: "ready".into(),
                ..Default::default()
            },
            10_000,
        );
        let first_ready = ready.iter().position(|&i| rows[i].ready).unwrap();
        assert!(ready[..first_ready].iter().all(|&i| !rows[i].ready));
        assert!(ready[first_ready..].iter().all(|&i| rows[i].ready));
        let node = query(
            &rows,
            &Query {
                sort: "node".into(),
                ..Default::default()
            },
            10_000,
        );
        assert!(node.windows(2).all(|w| rows[w[0]].node <= rows[w[1]].node));
    }
    #[test]
    fn log_bounds_unicode_and_original_line_numbers() {
        let mut logs = LogBuffer::new(3, 10);
        logs.push("你好世界".into());
        assert_eq!(logs.bytes, 9);
        assert_eq!(logs.truncated, 1);
        for _ in 0..10 {
            logs.push("ab".into());
        }
        assert!(logs.bytes <= 10 && logs.lines.len() <= 3);
        assert_eq!(logs.lines.front().unwrap().0, 9);
        assert_eq!(logs.evicted, 8);
    }
    #[test]
    fn oversized_log_allocation_is_released() {
        let mut logs = LogBuffer::new(10, 16);
        logs.push("x".repeat(1024 * 1024));
        assert_eq!(logs.bytes, 16);
        assert!(logs.lines.front().unwrap().1.capacity() <= 16);
        logs.push("你好世界".into());
        assert!(logs.bytes <= 16);
        assert_eq!(logs.evicted, 1);
        let mut spare = String::with_capacity(1024 * 1024);
        spare.push_str("ok");
        logs.push(spare);
        assert!(logs.lines.back().unwrap().1.capacity() <= 4);
    }
    #[test]
    fn megabyte_ascii_line_has_separate_retention_and_display_bounds() {
        let mut logs = LogBuffer::new(10, 1024 * 1024);
        logs.push("x".repeat(1024 * 1024));
        let (id, retained) = logs.lines.front().unwrap();
        assert_eq!(*id, 1);
        assert_eq!(retained.len(), MAX_RETAINED_LOG_LINE_BYTES);
        assert!(retained.capacity() <= MAX_RETAINED_LOG_LINE_BYTES);
        assert_eq!(logs.bytes, MAX_RETAINED_LOG_LINE_BYTES);
        assert_eq!(logs.truncated, 1);
        let tail = logs.tail(30);
        assert!(tail.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
        assert!(tail.starts_with("     1  x"));
        assert!(tail.ends_with(" [ingestion truncated] [display truncated]"));
        // Rendering never modifies retained data or the ingestion counter.
        assert_eq!(
            logs.lines.front().unwrap().1.len(),
            MAX_RETAINED_LOG_LINE_BYTES
        );
        assert_eq!(logs.truncated, 1);
    }
    #[test]
    fn megabyte_unicode_line_clips_at_both_utf8_boundaries() {
        let line = "界🦀".repeat(1024 * 1024 / 7 + 1);
        assert!(line.len() > 1024 * 1024);
        let mut logs = LogBuffer::new(10, 1024 * 1024);
        logs.push(line.clone());
        let retained = &logs.lines.front().unwrap().1;
        assert!(retained.len() <= MAX_RETAINED_LOG_LINE_BYTES);
        assert_eq!(retained, &line[..retained.len()]);
        assert!(retained.capacity() <= MAX_RETAINED_LOG_LINE_BYTES);
        assert_eq!(logs.truncated, 1);
        let tail = logs.tail(1);
        assert!(tail.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
        assert!(tail.contains("界🦀"));
        assert!(tail.ends_with(" [ingestion truncated] [display truncated]"));
        assert!(!tail.contains('\u{fffd}'));
    }
    #[test]
    fn retained_line_limit_releases_spare_capacity_without_counting_truncation() {
        let mut logs = LogBuffer::new(10, 1024 * 1024);
        let mut line = String::with_capacity(1024 * 1024);
        line.push_str(&"x".repeat(MAX_RETAINED_LOG_LINE_BYTES - 1));
        logs.push(line);
        assert!(logs.lines.front().unwrap().1.capacity() <= MAX_RETAINED_LOG_LINE_BYTES);
        assert_eq!(logs.truncated, 0);
    }
    #[test]
    fn display_budget_keeps_newest_original_id_and_reports_omitted_lines() {
        let mut logs = LogBuffer::new(10, 3 * MAX_RETAINED_LOG_LINE_BYTES);
        logs.next = 1_000_000;
        for _ in 0..10 {
            logs.push("x".repeat(MAX_RETAINED_LOG_LINE_BYTES));
        }
        assert_eq!(logs.bytes, 3 * MAX_RETAINED_LOG_LINE_BYTES);
        assert_eq!(logs.lines.front().unwrap().0, 1_000_007);
        assert_eq!(logs.lines.back().unwrap().0, 1_000_009);
        assert_eq!(logs.evicted, 7);
        assert_eq!(logs.truncated, 0);
        let tail = logs.tail(30);
        assert!(tail.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
        assert!(tail.starts_with("[older log lines omitted]\n1000009  x"));
        assert!(tail.ends_with(" [display truncated]"));
        assert!(!tail.contains("1000007"));
        assert!(!tail.contains("ingestion truncated"));
    }
    #[test]
    fn normal_lines_remain_intact_and_zero_count_is_empty() {
        let mut logs = LogBuffer::new(200, 1024 * 1024);
        let line = "x".repeat(250);
        for _ in 0..100 {
            logs.push(line.clone());
        }
        let tail = logs.tail(100);
        let expected = (1..=100)
            .map(|id| format!("{id:>6}  {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(tail, expected);
        assert!(tail.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
        assert_eq!(logs.truncated, 0);
        assert!(logs.tail(0).is_empty());
        assert!(LogBuffer::new(10, 1024).tail(30).is_empty());
    }
    #[test]
    fn many_display_lines_include_prefixes_separators_and_markers_in_budget() {
        let mut logs = LogBuffer::new(200, 1024 * 1024);
        let line = "x".repeat(500);
        for _ in 0..100 {
            logs.push(line.clone());
        }
        let tail = logs.tail(100);
        assert!(tail.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
        assert!(tail.starts_with(OLDER_LINES_OMITTED));
        assert!(tail.contains(DISPLAY_TRUNCATED));
        assert!(tail.ends_with(&format!("   100  {line}")));
        assert_eq!(logs.bytes, 50_000);
        assert_eq!(logs.truncated, 0);
    }
    #[test]
    fn small_ingestion_limit_remains_visible_and_eviction_clears_metadata() {
        let mut logs = LogBuffer::new(1, 10);
        logs.push("你好世界".into());
        assert_eq!(logs.tail(1), "     1  你好世 [ingestion truncated]");
        logs.push("ok".into());
        assert_eq!(logs.tail(1), "     2  ok");
        assert_eq!(logs.truncated, 1);
        assert!(logs.truncated_lines.is_empty());
    }
    #[test]
    fn stuck_thresholds_and_normal_init_are_distinct() {
        let mut p = fixtures(1, 1, 10_000).pop().unwrap();
        p.status = "ContainerCreating".into();
        p.created_at = 9_400;
        assert_eq!(p.attention(10_000), None);
        assert_eq!(p.attention(10_001), Some(Attention::Active));
        p.status = "Terminating".into();
        p.deleting_since = Some(9_700);
        assert_eq!(p.attention(10_000), None);
        assert_eq!(p.attention(10_001), Some(Attention::Active));
        p.status = "Init:1/2".into();
        assert_eq!(p.attention(10_000), None);
        p.status = "Init:CrashLoopBackOff".into();
        assert_eq!(p.attention(10_000), Some(Attention::Active));
    }
}
