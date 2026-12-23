use kithscope_core::{LogBuffer, PodRow, Query, fixtures, query};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
/// Explicit diagnostic schedules. Standard production behavior is unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FixtureLoad {
    #[default]
    Standard,
    Stress,
    Burst,
    Oversized,
}
impl FixtureLoad {
    pub fn parse(value: &str) -> Self {
        match value {
            "stress" => Self::Stress,
            "burst" => Self::Burst,
            "oversized" => Self::Oversized,
            _ => Self::Standard,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Stress => "stress",
            Self::Burst => "burst",
            Self::Oversized => "oversized",
        }
    }
    pub fn phase(self, completed_ticks: u64) -> &'static str {
        match self {
            Self::Stress if completed_ticks < 100 => "stress",
            Self::Stress => "recovery",
            Self::Burst if completed_ticks < 50 => "baseline",
            Self::Burst if completed_ticks < 60 => "burst",
            Self::Burst => "recovery",
            Self::Oversized if completed_ticks == 0 => "oversized",
            Self::Oversized => "recovery",
            Self::Standard => "standard",
        }
    }
    fn row_updates(self, tick: u64) -> usize {
        if self == Self::Stress && tick < 100 {
            100
        } else {
            10
        }
    }
    fn stream_lines(self, tick: u64, stream: usize) -> usize {
        if self == Self::Burst && (50..60).contains(&tick) && stream == 0 {
            1000
        } else {
            100
        }
    }
}
/// Per-UID list cells worked out with a set of live rows: each Pod's ready
/// containers and each Deployment's ready, updated and available replicas.
/// They travel with those rows and are published in the snapshot projected
/// from them, so a row's cells never mix two watch events.
#[derive(Clone, Default, PartialEq)]
pub struct RowFacts {
    /// Only measurements reported by metrics-server count for real rows.
    pub live: bool,
    pub readiness: Arc<std::collections::BTreeMap<String, String>>,
    pub replicas: Arc<std::collections::BTreeMap<String, crate::live::ReplicaCounts>>,
}
impl RowFacts {
    pub(crate) fn usage_shown(&self, pod: &PodRow, reported: bool) -> bool {
        if self.live {
            reported
        } else {
            crate::demo::metrics_available(pod)
        }
    }
}
pub type SharedRows = Arc<Vec<Arc<PodRow>>>;

pub(crate) fn share_rows(rows: Vec<PodRow>) -> SharedRows {
    Arc::new(rows.into_iter().map(Arc::new).collect())
}

#[derive(Clone, Default)]
pub struct Request {
    pub source_epoch: u64,
    external_revision: u64,
    external_rows: Option<SharedRows>,
    external_facts: RowFacts,
    pub generation: u64,
    pub query: Query,
    pub start: usize,
    pub selected: Option<String>,
    pending_index: Option<usize>,
    pub live: bool,
    pub logs: bool,
    pub log_epoch: u64,
    pub log_stopped: bool,
    pub log_paused: bool,
    pub log_search: String,
    pub stop: bool,
}
#[derive(Clone, Default, PartialEq)]
pub struct Snapshot {
    pub source_epoch: u64,
    pub source_revision: u64,
    /// False until the first fixture query completes: empty is not loading.
    pub ready: bool,
    pub generation: u64,
    pub revision: u64,
    pub count: usize,
    pub total: usize,
    /// Rows in the namespace scope, ignoring search, status and Needs
    /// attention: the list's own unfiltered size, for the sidebar.
    pub scope_total: usize,
    /// Rows needing attention (active or recently recovered) in that same
    /// scope: what Needs attention lists without a status filter.
    pub scope_issues: usize,
    pub attention: usize,
    pub ready_count: usize,
    pub active_issues: usize,
    pub recovered: usize,
    /// Up to five rows needing attention in the current query, active first,
    /// so Overview can name them rather than only count them.
    pub issues: Vec<(PodRow, kithscope_core::Attention)>,
    /// Rows per status in the current scope, ignoring the status filter, so
    /// the filter menu offers only statuses some row has, with counts.
    pub status_counts: Vec<(String, usize)>,
    /// Bounded chart series over the complete current query, not its display page.
    pub overview_status_counts: Vec<(String, usize)>,
    pub namespace_counts: Vec<(String, usize)>,
    pub start: usize,
    pub page: Vec<PodRow>,
    /// Live readiness and replica counts of the rows this was projected
    /// from (empty for fixture rows).
    pub facts: RowFacts,
    pub selected: Option<PodRow>,
    pub selected_index: Option<usize>,
    pub query: Query,
    pub log_epoch: u64,
    pub log_tail: String,
    pub log_stopped: bool,
    pub log_bytes: usize,
    pub log_lines: usize,
    pub log_evicted: u64,
    pub query_us: u128,
    pub updated_rows: u64,
    pub skipped_fixture_ticks: u64,
    pub fixture_ticks: u64,
    pub generated_lines: [u64; 4],
    pub burst_extra_lines: u64,
    pub log_truncated: u64,
    pub oversized_fixture_lines: u64,
}
type ExportReply =
    Box<dyn FnOnce(Result<kithscope_core::log_session::ExportSnapshot, String>) + Send>;

struct Shared {
    request: Mutex<Request>,
    wake: Condvar,
    snapshot: tokio::sync::watch::Sender<Arc<Snapshot>>,
    export: Mutex<Option<(u64, ExportReply)>>,
}
#[derive(Clone, Default)]
pub(crate) struct BrowserState {
    pub query: Query,
    pub source_epoch: u64,
    pub selected: Option<String>,
}
pub struct Worker {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
    pub fn new(count: usize) -> Self {
        Self::with_namespaces(count, 500)
    }
    pub fn with_namespaces(count: usize, namespace_count: usize) -> Self {
        Self::with_load(count, namespace_count, FixtureLoad::Standard)
    }
    pub fn with_load(count: usize, namespace_count: usize, load: FixtureLoad) -> Self {
        Self::start(count, namespace_count, load, None)
    }
    pub fn with_rows(rows: Vec<PodRow>) -> Self {
        Self::start(rows.len(), 1, FixtureLoad::Standard, Some(rows))
    }
    fn start(
        count: usize,
        namespace_count: usize,
        load: FixtureLoad,
        rows: Option<Vec<PodRow>>,
    ) -> Self {
        let shared = Arc::new(Shared {
            request: Mutex::new(Request::default()),
            wake: Condvar::new(),
            snapshot: tokio::sync::watch::Sender::new(Arc::new(Snapshot::default())),
            export: Mutex::new(None),
        });
        let worker = shared.clone();
        let thread = std::thread::spawn(move || {
            run(worker, count, namespace_count.clamp(1, 2000), load, rows)
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }
    /// Coalesces live projections into one slot. The worker owns copying/query work.
    /// A connection epoch change invalidates selection even when names/UIDs overlap.
    pub(crate) fn browser_state(&self) -> BrowserState {
        let request = self.shared.request.lock().unwrap();
        BrowserState {
            query: request.query.clone(),
            source_epoch: request.source_epoch,
            selected: request.selected.clone(),
        }
    }
    pub(crate) fn restore_selection(&self, saved: &BrowserState) {
        self.change(|request| {
            if request.source_epoch == saved.source_epoch {
                request.selected = saved.selected.clone();
            }
        });
    }
    pub fn replace_rows(&self, epoch: u64, rows: Arc<Vec<PodRow>>, facts: RowFacts) {
        self.replace_shared_rows(epoch, share_rows(Arc::unwrap_or_clone(rows)), facts);
    }
    pub fn replace_shared_rows(&self, epoch: u64, rows: SharedRows, facts: RowFacts) {
        self.change(|r| {
            if r.source_epoch != epoch {
                r.selected = None;
                r.pending_index = None;
                r.start = 0;
            }
            r.source_epoch = epoch;
            r.external_revision = r.external_revision.wrapping_add(1);
            r.external_rows = Some(rows);
            r.external_facts = facts;
            r.live = false;
        });
    }
    pub fn change(&self, f: impl FnOnce(&mut Request)) {
        let mut req = self.shared.request.lock().unwrap();
        let previous_query = req.query.clone();
        let previous_logs = req.logs;
        f(&mut req);
        if req.logs != previous_logs {
            req.log_epoch = req.log_epoch.wrapping_add(1);
        }
        if req.query != previous_query {
            req.pending_index = None;
        }
        req.generation += 1;
        self.shared.wake.notify_one();
    }
    pub fn select_row(&self, index: usize, shown: &Snapshot) -> bool {
        let mut req = self.shared.request.lock().unwrap();
        if !shown.ready
            || req.source_epoch != shown.source_epoch
            || req.query != shown.query
            || index >= shown.count
        {
            return false;
        }
        let uid = index
            .checked_sub(shown.start)
            .and_then(|i| shown.page.get(i))
            .map(|p| p.uid.clone());
        if req.external_revision != shown.source_revision {
            // A fresh projection may arrive between display and a click. Carry
            // the displayed UID, never reinterpret its old index. Only accept a
            // still-present, still-matching identity. Evaluate the existing query
            // predicate on that one row; full sorting/projection stays on the
            // worker. Off-page indices remain revision-strict.
            let retained = uid.as_ref().is_some_and(|uid| {
                req.external_rows.as_ref().is_some_and(|rows| {
                    rows.iter().find(|row| &row.uid == uid).is_some_and(|row| {
                        !query(std::slice::from_ref(row.as_ref()), &req.query, now()).is_empty()
                    })
                })
            });
            if !retained {
                return false;
            }
        }
        req.pending_index = uid.is_none().then_some(index);
        req.selected = uid;
        req.generation += 1;
        self.shared.wake.notify_one();
        true
    }
    /// Select by identity, for a named issue opened from Overview. The next
    /// snapshot selects it only if it is still in the current query.
    pub fn select_uid(&self, uid: String) {
        self.change(|r| {
            r.selected = Some(uid);
            r.pending_index = None;
        });
    }
    pub fn clear_selection(&self) {
        self.change(|r| {
            r.selected = None;
            r.pending_index = None;
        });
    }
    /// The connection epoch and query the list is asking for now.
    pub fn request_scope(&self) -> (u64, Query) {
        let req = self.shared.request.lock().unwrap();
        (req.source_epoch, req.query.clone())
    }
    pub fn current_snapshot(&self, shown: &Snapshot) -> bool {
        let req = self.shared.request.lock().unwrap();
        snapshot_current(&req, shown)
    }
    pub fn allows_target(&self, shown: &Snapshot, uid: &str) -> bool {
        let req = self.shared.request.lock().unwrap();
        snapshot_current(&req, shown) && req.selected.as_deref() == Some(uid)
    }
    pub fn page(&self, start: usize, end: usize) {
        let old = self.shared.request.lock().unwrap().start;
        if start < old || end > old + 200 {
            self.change(|r| r.start = start.saturating_sub(40));
        }
    }
    pub fn export_logs(
        &self,
        send: impl FnOnce(Result<kithscope_core::log_session::ExportSnapshot, String>) + Send + 'static,
    ) {
        let request = self.shared.request.lock().unwrap();
        let mut pending = self.shared.export.lock().unwrap();
        if pending.is_some() {
            drop(pending);
            drop(request);
            send(Err("An export is already pending.".into()));
        } else {
            *pending = Some((request.log_epoch, Box::new(send)));
            self.shared.wake.notify_one();
        }
    }
    pub fn log_epoch(&self) -> u64 {
        self.shared.request.lock().unwrap().log_epoch
    }
    pub(crate) fn publications(&self) -> tokio::sync::watch::Receiver<Arc<Snapshot>> {
        self.shared.snapshot.subscribe()
    }
    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        let req = self.shared.request.lock().unwrap();
        let snapshot = self.shared.snapshot.borrow().clone();
        (snapshot.generation == req.generation).then_some(snapshot)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.change(|r| r.stop = true);
        // The wake cancels any idle wait; joining confirms no fixture task is
        // leaked after its owning UI/model is released.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
// Fixture production follows wall-clock deadlines rather than sleeping again
// after query/formatting cost. A suspended app never replays an unbounded backlog.
const FIXTURE_PERIOD: Duration = Duration::from_millis(100);
const MAX_CATCHUP_TICKS: u32 = 10;
struct FixtureClock {
    next: Instant,
}
impl FixtureClock {
    fn new(now: Instant) -> Self {
        Self {
            next: now + FIXTURE_PERIOD,
        }
    }
    fn wait(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }
    fn take_due(&mut self, now: Instant) -> (u32, u64) {
        if now < self.next {
            return (0, 0);
        }
        let late = now.duration_since(self.next);
        let due = 1 + late.as_millis() / FIXTURE_PERIOD.as_millis();
        let execute = due.min(MAX_CATCHUP_TICKS as u128) as u32;
        if due > MAX_CATCHUP_TICKS as u128 {
            let remainder = (late.as_nanos() % FIXTURE_PERIOD.as_nanos()) as u64;
            self.next = now + FIXTURE_PERIOD - Duration::from_nanos(remainder);
        } else {
            self.next += FIXTURE_PERIOD * execute;
        }
        (
            execute,
            (due - execute as u128).min(u64::MAX as u128) as u64,
        )
    }
}
fn run(
    shared: Arc<Shared>,
    count: usize,
    namespace_count: usize,
    load: FixtureLoad,
    initial: Option<Vec<PodRow>>,
) {
    let mut rows = share_rows(initial.unwrap_or_else(|| fixtures(count, namespace_count, now())));
    let mut facts = RowFacts::default();
    let mut logs: Vec<_> = (0..4)
        .map(|_| LogBuffer::new(20_000, 8 * 1024 * 1024))
        .collect();
    let mut revision = 0u64;
    let mut last_generation = u64::MAX;
    let mut clock = FixtureClock::new(Instant::now());
    let mut workload_active = false;
    let mut logging_active = false;
    let mut log_epoch = 0;
    let mut skipped_fixture_ticks = 0u64;
    let mut sequence = 0usize;
    let mut fixture_ticks = 0u64;
    let mut generated_lines = [0u64; 4];
    let mut burst_extra_lines = 0u64;
    let mut oversized_fixture_lines = 0u64;
    let mut next_health_refresh = now();
    let mut external_revision = 0;
    let mut previous_sort = None;
    let mut scoped = Vec::new();
    let mut displayed_log = String::new();
    let mut displayed_search = String::new();
    loop {
        let request = {
            let guard = shared.request.lock().unwrap();
            let wait = if guard.live || (guard.logs && !guard.log_stopped) {
                clock.wait(Instant::now())
            } else {
                Duration::from_secs(next_health_refresh.saturating_sub(now()).max(1))
            };
            let guard = if guard.generation == last_generation
                && !guard.stop
                && shared.export.lock().unwrap().is_none()
            {
                shared.wake.wait_timeout(guard, wait).unwrap().0
            } else {
                guard
            };
            guard.clone()
        };
        if request.stop {
            shared.export.lock().unwrap().take();
            break;
        }
        let rows_changed = request.external_revision != external_revision;
        if rows_changed {
            if let Some(next) = &request.external_rows {
                rows = next.clone();
            }
            facts = request.external_facts.clone();
            external_revision = request.external_revision;
        }
        if (logging_active && !request.logs) || log_epoch != request.log_epoch {
            // Closing the pane ends its fixture session and releases payloads.
            // Navigation keeps logs=true, so it does not discard an active stream.
            for log in &mut logs {
                *log = LogBuffer::new(20_000, 8 * 1024 * 1024);
            }
        }
        log_epoch = request.log_epoch;
        let export = shared.export.lock().unwrap().take();
        if let Some((expected, send)) = export {
            {
                let result = if request.logs && expected == request.log_epoch {
                    Ok(kithscope_core::log_session::ExportSnapshot {
                        source_labels: Vec::new(),
                        line_sources: Vec::new(),
                        context:
                            "Generated sample stream 0 · fixture-sg-01 · no Kubernetes history"
                                .into(),
                        lines: logs[0].lines.iter().map(|(_, line)| line.clone()).collect(),
                        evicted: logs[0].evicted,
                        truncated: logs[0].truncated,
                    })
                } else {
                    Err("No retained fixture log session is available.".into())
                };
                let current = shared.request.lock().unwrap();
                let result = if current.logs && current.log_epoch == expected {
                    result
                } else {
                    Err("Fixture log source changed. Export again.".into())
                };
                drop(current);
                send(result);
            }
        }
        logging_active = request.logs;
        let active = request.live || (request.logs && !request.log_stopped);
        if active && !workload_active {
            clock = FixtureClock::new(Instant::now());
        }
        workload_active = active;
        let (ticks, skipped) = if active {
            clock.take_due(Instant::now())
        } else {
            (0, 0)
        };
        skipped_fixture_ticks = skipped_fixture_ticks.saturating_add(skipped);
        let now = now();
        let health_due = now >= next_health_refresh;
        if request.generation == last_generation && ticks == 0 && !health_due {
            continue;
        }
        for _ in 0..ticks {
            if request.live && !rows.is_empty() {
                let rows = Arc::make_mut(&mut rows);
                for _ in 0..load.row_updates(fixture_ticks) {
                    let i = sequence % rows.len();
                    let row = Arc::make_mut(&mut rows[i]);
                    row.cpu_milli = (row.cpu_milli + 7) % 250;
                    sequence += 1;
                }
            }
            if request.logs && !request.log_stopped {
                for (stream, log) in logs.iter_mut().enumerate() {
                    let lines = load.stream_lines(fixture_ticks, stream);
                    generated_lines[stream] += lines as u64;
                    if stream == 0 {
                        burst_extra_lines += lines.saturating_sub(100) as u64;
                    }
                    for line in 0..lines {
                        if load == FixtureLoad::Oversized
                            && fixture_ticks == 0
                            && stream == 0
                            && line + 1 == lines
                        {
                            let mut text = "界".repeat((1024 * 1024) / 3);
                            text.push('!');
                            log.push(text);
                            oversized_fixture_lines += 1;
                            continue;
                        }
                        let mut text = format!(
                            "{now} INFO stream={stream} request={sequence}-{line} fixture output · "
                        );
                        text.push_str(&"x".repeat(250usize.saturating_sub(text.len())));
                        log.push(text);
                    }
                }
            }
            fixture_ticks += 1;
        }
        let begin = Instant::now();
        // Text, status, scrolling and selection preserve the order of the
        // namespace scope. Only new rows, a new scope or a new sort replace it.
        let sort = Query {
            namespaces: request.query.namespaces.clone(),
            sort: request.query.sort.clone(),
            descending: request.query.descending,
            ..Query::default()
        };
        if rows_changed || (ticks > 0 && request.live) || previous_sort.as_ref() != Some(&sort) {
            scoped = kithscope_core::query_rows_with_values(&rows, &sort, now, |p| {
                let present = |reported| facts.usage_shown(p, reported);
                match sort.sort.as_str() {
                    "cpu" => present(p.cpu_reported).then_some(i64::from(p.cpu_milli)),
                    "memory" => present(p.memory_reported).then_some(i64::from(p.memory_mib)),
                    "updated" => facts.replicas.get(&p.uid)?.updated.map(i64::from),
                    "available" => facts.replicas.get(&p.uid)?.available.map(i64::from),
                    _ => None,
                }
            });
            previous_sort = Some(sort);
        }
        let filtered: Vec<usize>;
        let indices: &[usize] = if request.query.text.is_empty()
            && !request.query.attention_only
            && request.query.status.is_empty()
        {
            &scoped
        } else {
            let matches = request.query.row_filter(now);
            filtered = scoped
                .iter()
                .copied()
                .filter(|&i| matches(&rows[i]))
                .collect();
            &filtered
        };
        let start = request.start.min(indices.len().saturating_sub(1));
        let page = indices
            .iter()
            .skip(start)
            .take(200)
            .map(|&i| rows[i].as_ref().clone())
            .collect();
        let selected_index = request
            .pending_index
            .filter(|&i| i < indices.len())
            .or_else(|| {
                request
                    .selected
                    .as_ref()
                    .and_then(|uid| indices.iter().position(|&i| &rows[i].uid == uid))
            });
        let selected = selected_index.map(|i| rows[indices[i]].as_ref().clone());
        let mut ready_count = 0;
        let mut active_issues = 0;
        let mut recovered = 0;
        let mut active_rows = Vec::new();
        let mut recovered_rows = Vec::new();
        for &index in indices {
            let row = &rows[index];
            ready_count += usize::from(row.ready);
            match row.attention(now) {
                Some(kithscope_core::Attention::Active) => {
                    active_issues += 1;
                    if active_rows.len() < 5 {
                        active_rows.push(index);
                    }
                }
                Some(kithscope_core::Attention::Recovered) => {
                    recovered += 1;
                    if recovered_rows.len() < 5 {
                        recovered_rows.push(index);
                    }
                }
                None => {}
            }
        }
        let breakdown = |namespace: bool| {
            let mut counts = std::collections::BTreeMap::<&str, usize>::new();
            for &index in indices {
                let row = &rows[index];
                *counts
                    .entry(if namespace {
                        row.namespace.as_str()
                    } else {
                        row.status.as_str()
                    })
                    .or_default() += 1;
            }
            let mut counts: Vec<_> = counts.into_iter().collect();
            counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            if counts.len() > 6 {
                let other = counts[5..].iter().map(|v| v.1).sum();
                counts.truncate(5);
                counts.push((
                    if namespace {
                        "Other namespaces"
                    } else {
                        "Other statuses"
                    },
                    other,
                ));
            }
            counts
                .into_iter()
                .map(|(name, count)| (name.to_owned(), count))
                .collect()
        };
        let overview_status_counts = breakdown(false);
        let namespace_counts = breakdown(true);
        let issues = active_rows
            .into_iter()
            .map(|i| (rows[i].as_ref().clone(), kithscope_core::Attention::Active))
            .chain(recovered_rows.into_iter().map(|i| {
                (
                    rows[i].as_ref().clone(),
                    kithscope_core::Attention::Recovered,
                )
            }))
            .take(5)
            .collect();
        let mut status_counts: Vec<(String, usize)> = Vec::new();
        let scope_total = scoped.len();
        let (mut scope_issues, mut attention) = (0, 0);
        for &index in scoped.iter() {
            let row = &rows[index];
            let status = &row.status;
            if row.attention(now).is_some() {
                scope_issues += 1;
                if request.query.status.is_empty() || status == &request.query.status {
                    attention += 1;
                }
            }
            if let Some(found) = status_counts.iter().position(|(name, _)| name == status) {
                status_counts[found].1 += 1;
            } else if status_counts.len() < 64 {
                status_counts.push((status.clone(), 1));
            }
        }
        let query_us = begin.elapsed().as_micros();
        revision += 1;
        if !request.logs {
            displayed_log.clear();
        } else if !request.log_paused || displayed_search != request.log_search {
            displayed_log = if request.log_search.is_empty() {
                logs[0].tail(30)
            } else {
                let mut output = String::new();
                for (id, line) in logs[0]
                    .lines
                    .iter()
                    .filter(|(_, l)| l.contains(&request.log_search))
                    .take(100)
                {
                    let rendered = format!("{id:>6}  {line}\n");
                    if output.len() + rendered.len() > 32 * 1024 {
                        output.push_str("[Display page limited to 32 KiB]");
                        break;
                    }
                    output.push_str(&rendered);
                }
                output
            };
            displayed_search = request.log_search.clone();
        }
        let snapshot = Snapshot {
            source_epoch: request.source_epoch,
            source_revision: request.external_revision,
            ready: true,
            generation: request.generation,
            revision,
            count: indices.len(),
            total: rows.len(),
            scope_total,
            scope_issues,
            attention,
            ready_count,
            active_issues,
            recovered,
            issues,
            status_counts,
            overview_status_counts,
            namespace_counts,
            start,
            page,
            facts: facts.clone(),
            selected,
            selected_index,
            query: request.query.clone(),
            log_epoch: request.log_epoch,
            log_tail: displayed_log.clone(),
            log_stopped: request.log_stopped,
            log_bytes: logs.iter().map(|l| l.bytes).sum(),
            log_lines: logs.iter().map(|l| l.lines.len()).sum(),
            log_evicted: logs.iter().map(|l| l.evicted).sum(),
            query_us,
            updated_rows: sequence as u64,
            skipped_fixture_ticks,
            fixture_ticks,
            generated_lines,
            burst_extra_lines,
            log_truncated: logs.iter().map(|l| l.truncated).sum(),
            oversized_fixture_lines,
        };
        // A late query result is never published into a newer scope.
        let mut guard = shared.request.lock().unwrap();
        if guard.generation == request.generation {
            guard.selected = snapshot.selected.as_ref().map(|p| p.uid.clone());
            guard.pending_index = None;
            shared.snapshot.send_replace(Arc::new(snapshot));
        }
        if rows_changed || health_due {
            next_health_refresh = attention_deadline(&rows, now);
        }
        last_generation = request.generation;
    }
}

fn snapshot_current(request: &Request, shown: &Snapshot) -> bool {
    shown.ready
        && request.source_epoch == shown.source_epoch
        && request.external_revision == shown.source_revision
        && request.query == shown.query
}

// Quiet fixtures need no periodic projection or UI publication. Wake only when
// time can change a classification, or immediately when a request arrives.
fn attention_deadline(rows: &[Arc<PodRow>], now: u64) -> u64 {
    rows.iter()
        .filter_map(|row| {
            let at = match row.status.as_str() {
                "Running" if row.ready && row.restarts > 0 => {
                    let restarted = row.last_restart?;
                    if restarted > now {
                        restarted
                    } else {
                        restarted.saturating_add(kithscope_core::RECOVERY_SECONDS + 1)
                    }
                }
                "ContainerCreating" => row.created_at.saturating_add(601),
                "Terminating" => row.deleting_since?.saturating_add(301),
                _ => return None,
            };
            (at > now).then_some(at)
        })
        .min()
        .unwrap_or_else(|| now.saturating_add(3600))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn summaries_follow_the_query_and_obsolete_snapshots_are_not_current() {
        let at = now();
        let mut rows = kithscope_core::fixtures(3, 1, at);
        for row in &mut rows {
            row.status = "Running".into();
            row.ready = true;
            row.restarts = 0;
            row.last_restart = None;
            row.scheduling_failure = false;
        }
        rows[1].restarts = 1;
        rows[1].last_restart = Some(at);
        rows[2].status = "Pending".into();
        rows[2].ready = false;
        rows[2].scheduling_failure = true;
        let name = rows[0].name.clone();
        let worker = Worker::with_rows(rows.clone());
        let wait = |predicate: &dyn Fn(&Snapshot) -> bool| {
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(shown) = worker.snapshot()
                    && predicate(&shown)
                {
                    return shown;
                }
                assert!(Instant::now() < until, "worker summary did not settle");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let first = wait(&|s| s.ready && s.count == 3);
        assert!(worker.current_snapshot(&first));
        assert_eq!(
            first
                .namespace_counts
                .iter()
                .map(|(_, count)| count)
                .sum::<usize>(),
            3
        );
        assert_eq!(
            first
                .overview_status_counts
                .iter()
                .map(|(_, count)| count)
                .sum::<usize>(),
            3
        );
        assert_eq!(
            (
                first.ready_count,
                first.active_issues,
                first.recovered,
                first.attention
            ),
            (2, 1, 1, 2)
        );
        assert_eq!((first.scope_total, first.scope_issues), (3, 2));
        worker.change(|request| request.query.text = name);
        assert!(!worker.current_snapshot(&first));
        let filtered = wait(&|s| s.count == 1);
        assert_eq!(
            filtered
                .namespace_counts
                .iter()
                .map(|(_, count)| count)
                .sum::<usize>(),
            1
        );
        assert_eq!(filtered.overview_status_counts, vec![("Running".into(), 1)]);
        assert_eq!(
            (
                filtered.ready_count,
                filtered.active_issues,
                filtered.recovered
            ),
            (1, 0, 0)
        );
        assert_eq!(
            filtered.attention, 2,
            "legacy scope count stays independent of local search"
        );
        assert_eq!(
            (filtered.scope_total, filtered.scope_issues),
            (3, 2),
            "the sidebar's list size ignores search"
        );
        worker.change(|request| {
            request.query.text.clear();
            request.query.status = "Pending".into();
            request.query.attention_only = true;
        });
        let narrowed = wait(&|s| s.count == 1 && s.query.status == "Pending");
        assert_eq!(
            (narrowed.scope_total, narrowed.scope_issues),
            (3, 2),
            "and ignores the status filter and Needs attention"
        );
        worker.replace_rows(42, Arc::new(vec![rows[0].clone()]), RowFacts::default());
        assert!(!worker.current_snapshot(&filtered));
        let fresh = wait(&|s| s.source_epoch == 42);
        assert!(worker.current_snapshot(&fresh));
    }

    #[test]
    fn attention_clock_wakes_at_exact_expiry_without_repeated_idle_queries() {
        let mut row = fixtures(4, 1, 10_000).pop().unwrap();
        assert_eq!(attention_deadline(&[Arc::new(row.clone())], 10_000), 11_681);
        row.status = "ContainerCreating".into();
        row.created_at = 9_400;
        assert_eq!(attention_deadline(&[Arc::new(row.clone())], 10_000), 10_001);
        row.status = "Terminating".into();
        row.deleting_since = Some(9_700);
        assert_eq!(attention_deadline(&[Arc::new(row)], 10_000), 10_001);
    }
}

#[cfg(test)]
mod fixture_clock_tests {
    use super::*;
    #[test]
    fn deadlines_do_not_accumulate_processing_cost() {
        let start = Instant::now();
        let mut clock = FixtureClock::new(start);
        assert_eq!(clock.take_due(start + Duration::from_millis(99)), (0, 0));
        for tick in 1..=100 {
            // The thread wakes late and spends 17ms producing/projecting data.
            let woke = start + Duration::from_millis(tick * 100 + 20);
            assert_eq!(clock.take_due(woke), (1, 0));
            assert_eq!(
                clock.wait(woke + Duration::from_millis(17)),
                Duration::from_millis(63)
            );
        }
        assert_eq!(clock.next, start + Duration::from_millis(10_100));
    }
    #[test]
    fn long_suspension_has_bounded_catchup_and_reports_skipped_ticks() {
        let start = Instant::now();
        let mut clock = FixtureClock::new(start);
        assert_eq!(
            clock.take_due(start + Duration::from_millis(3_025)),
            (10, 20)
        );
        assert_eq!(
            clock.wait(start + Duration::from_millis(3_025)),
            Duration::from_millis(75)
        );
        assert_eq!(clock.take_due(start + Duration::from_millis(3_100)), (1, 0));
    }
}

#[cfg(test)]
mod load_profile_tests {
    use super::*;
    #[test]
    fn stress_delivers_ten_seconds_of_high_rate_then_recovers() {
        let profile = FixtureLoad::Stress;
        assert_eq!(profile.name(), "stress");
        assert_eq!(
            (0..100).map(|t| profile.row_updates(t)).sum::<usize>(),
            10_000
        );
        assert_eq!(profile.row_updates(99), 100);
        assert_eq!(profile.row_updates(100), 10);
        assert_eq!(profile.phase(99), "stress");
        assert_eq!(profile.phase(100), "recovery");
        assert_eq!(
            (100..200).map(|t| profile.row_updates(t)).sum::<usize>(),
            1_000
        );
    }
    #[test]
    fn one_stream_bursts_for_one_second_without_changing_others() {
        let profile = FixtureLoad::Burst;
        assert_eq!(profile.stream_lines(49, 0), 100);
        assert_eq!(profile.stream_lines(50, 0), 1_000);
        assert_eq!(profile.stream_lines(59, 0), 1_000);
        assert_eq!(profile.stream_lines(60, 0), 100);
        assert_eq!(
            (50..60)
                .map(|t| profile.stream_lines(t, 0) - 100)
                .sum::<usize>(),
            9_000
        );
        for stream in 1..4 {
            assert_eq!(
                (0..100)
                    .map(|t| profile.stream_lines(t, stream))
                    .sum::<usize>(),
                10_000
            );
        }
        assert_eq!(profile.phase(49), "baseline");
        assert_eq!(profile.phase(50), "burst");
        assert_eq!(profile.phase(60), "recovery");
    }
    #[test]
    fn unknown_profile_is_standard_and_does_not_raise_default_load() {
        assert_eq!(FixtureLoad::parse(""), FixtureLoad::Standard);
        assert_eq!(FixtureLoad::parse("typo"), FixtureLoad::Standard);
        for tick in [0, 49, 50, 99, 100, 1000] {
            assert_eq!(FixtureLoad::Standard.row_updates(tick), 10);
            assert_eq!(FixtureLoad::Standard.stream_lines(tick, 0), 100);
        }
    }
}
