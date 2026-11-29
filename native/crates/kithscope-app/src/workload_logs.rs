//! Workload logs: every Pod a Deployment, StatefulSet, DaemonSet, ReplicaSet
//! or Job owns, in the one log session. The worker owns this state; the UI
//! sees only `WorkloadView`. Pods resolve through the workload's UID-owned
//! chain on its original connection, and at most eight stream at once.
//!
//! `Restarts` is shared with single-Pod sessions: a live stream that ends
//! while its Pod is present starts again (one that keeps failing a bounded
//! number of times, never once its container will not run again), a stream
//! that continues kept lines skips them, and markers say where it restarted
//! or resumed.
use kithscope_core::log_format::{MAX_AGGREGATE_STREAMS, parse_line};
use kithscope_core::log_session::{
    LogInstant, MAX_SESSION_SOURCES, Session, StreamState, Target as LogTarget,
};
use kithscope_kube::sessions::{SessionResource, WorkloadPod};
use kithscope_kube::{Connection, Error, Kind, LogStream, LogWindow, Target};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::time::Duration;

/// Pods streamed at once: the reader's bounded sources.
pub const MAX_STREAMED: usize = MAX_AGGREGATE_STREAMS;
/// Pods tracked over a session's life (joined and deleted ones included).
const MAX_KNOWN: usize = MAX_SESSION_SOURCES;
const MAX_MARKERS: usize = 16;
/// Following re-reads the workload's Pods at this bounded cadence.
pub const RESOLVE_EVERY: Duration = Duration::from_secs(4);
/// Restarts of a stream that fails in a row (its log denied, say) before it
/// is left. One that ends cleanly keeps following its container's restarts
/// while its Pod is present: a crash-looping container runs again.
const MAX_FAILED_RESTARTS: usize = 5;
/// A present Pod's ended stream starts again after these waits, the last one
/// repeating; new lines from it reset the wait.
pub const RESTART_BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
/// The six Pod tints cycle by Pod order.
pub const TINTS: u8 = 6;

/// Workload kinds whose Pods can be resolved through an owner UID.
pub fn supported(api_version: &str, kind: &str) -> bool {
    matches!(
        (api_version, kind),
        (
            "apps/v1",
            "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet"
        ) | ("batch/v1", "Job")
    )
}

/// The part of a Pod name that tells its siblings apart: after the last `-`.
pub fn short_name(name: &str) -> &str {
    let short = name.rsplit_once('-').map_or(name, |(_, tail)| tail);
    if short.is_empty() { name } else { short }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodChoice {
    pub name: String,
    pub uid: String,
    pub tint: u8,
    pub status: String,
    pub ready: bool,
    pub checked: bool,
    /// False once the workload no longer owns it; its lines stay.
    pub present: bool,
}
/// What happened to a Pod, as its marker says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Started,
    Deleted,
    Restarted,
    Resumed,
    /// Resumed after a gap longer than the resumed request's tail: the
    /// lines before its first one may be missing.
    ResumedAfterGap,
}
impl Change {
    pub fn verb(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Deleted => "deleted",
            Self::Restarted => "restarted",
            Self::Resumed => "resumed",
            Self::ResumedAfterGap => "resumed · earlier lines skipped",
        }
    }
}
/// A Pod joining, leaving, restarting or resuming, at the time it happened.
/// Markers stay outside the selectable text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub name: String,
    pub uid: String,
    pub tint: u8,
    pub change: Change,
    pub at: LogInstant,
}
/// A marker placed in one reader page: before the line starting at `offset`
/// (bytes), or after the last line when `offset` is the text's length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedMarker {
    pub offset: usize,
    pub name: String,
    pub tint: u8,
    pub change: Change,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkloadView {
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub pods: Vec<PodChoice>,
    /// Pods the workload owns now, tracked or not.
    pub total: usize,
    /// Checked Pods that are streaming.
    pub streamed: usize,
    pub containers: Vec<String>,
    pub container: String,
    pub follow: bool,
    pub only: Option<String>,
    pub markers: Vec<Marker>,
    pub resolved: bool,
    pub error: String,
}

struct Known {
    pod: WorkloadPod,
    tint: u8,
    checked: bool,
    present: bool,
}

/// One source's stream restarts: attempts since its last new line, failed
/// ones in a row, and when the next may start.
struct Retry {
    attempts: usize,
    failures: usize,
    due: tokio::time::Instant,
}

/// The wait before a source's next restart.
fn backoff(uid: &str, attempts: usize) -> Duration {
    let wait = RESTART_BACKOFF[attempts.min(RESTART_BACKOFF.len() - 1)];
    #[cfg(test)]
    if FAST_RESTARTS.lock().unwrap().iter().any(|fast| fast == uid) {
        return wait / 20;
    }
    let _ = uid;
    wait
}
/// Pod UIDs whose restarts wait a twentieth as long, so a service test can
/// watch many restarts without slowing the others.
#[cfg(test)]
pub(crate) static FAST_RESTARTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A stream's source within its session: Pod UID and container.
type SourceKey = (String, String);

fn source_key(source: &LogTarget) -> SourceKey {
    (source.uid.clone(), source.container.clone())
}

fn is_source(key: &SourceKey, uid: &str, container: &str) -> bool {
    key.0 == uid && key.1 == container
}

/// What a stream that continues kept lines may repeat: everything before the
/// newest kept line's time, and the kept lines at that time (counted by
/// content, so a line repeated again at that time still arrives).
struct Skip {
    at: LogInstant,
    kept: HashMap<u64, u32>,
    /// The request is tail-bounded (a Resume): a response that repeats no
    /// kept line was cut, and its first new line follows a gap.
    bounded: bool,
    /// A kept line arrived again: the response reached back to them.
    overlapped: bool,
}

fn line_hash(raw: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    raw.hash(&mut hasher);
    hasher.finish()
}

/// Stream continuity for one session, workload or single Pod. A live
/// stream of a present Pod that ends (a container restart) starts again
/// after a bounded backoff; a stream that continues kept lines skips them;
/// the first new line after a restart or resume is marked. Keys are bounded
/// by the session's sources.
#[derive(Default)]
pub struct Restarts {
    skip: BTreeMap<SourceKey, Skip>,
    retries: BTreeMap<SourceKey, Retry>,
    /// The marker due before a started stream's first new line.
    pending: BTreeMap<SourceKey, Marker>,
    /// Sources whose Pod finished, was deleted or replaced: not followed again.
    settled: BTreeSet<SourceKey>,
    /// Sources whose container exited and will not run again while its Pod
    /// runs on: not restarted, but a Resume may follow them again.
    exited: BTreeSet<SourceKey>,
    /// Streams starting now continue a resumed session.
    resuming: bool,
    markers: VecDeque<Marker>,
}

impl Restarts {
    /// A new generation (container, instance or window): streams start
    /// afresh. Markers stay.
    pub fn clear(&mut self) {
        self.skip.clear();
        self.retries.clear();
        self.pending.clear();
        self.settled.clear();
        self.exited.clear();
        self.resuming = false;
    }
    /// A resume: every stream starts again now, after the lines kept, and
    /// each source's first new line is marked `resumed`.
    pub fn resume(&mut self) {
        self.clear();
        self.resuming = true;
    }
    /// The resumed session's streams have started.
    pub fn resumed(&mut self) {
        self.resuming = false;
    }

    /// A stream about to start for the session's source `index`. Lines it
    /// would repeat are skipped and, when it continues a restarted or
    /// resumed stream, its first new line is marked. A live stream of the
    /// current instance continues from the newest kept line's time (the
    /// request floors it to the second); after a Resume, at most Live's tail
    /// of it. Returns the stream's window.
    pub fn begin(
        &mut self,
        session: &Session,
        index: usize,
        window: &LogWindow,
        name: &str,
        tint: u8,
    ) -> LogWindow {
        let Some(source) = session.sources().get(index) else {
            return window.clone();
        };
        let key = source_key(source);
        self.pending.remove(&key);
        let Some(mut skip) = retained(session, index) else {
            self.skip.remove(&key);
            return window.clone();
        };
        let change = if self.resuming {
            Some(Change::Resumed)
        } else if self.retries.contains_key(&key) {
            Some(Change::Restarted)
        } else {
            None
        };
        if let Some(change) = change {
            self.pending.insert(
                key.clone(),
                Marker {
                    name: name.to_owned(),
                    uid: source.uid.clone(),
                    tint,
                    change,
                    at: skip.at,
                },
            );
        }
        let Some(from) = (matches!(window, LogWindow::Live) && !source.previous)
            .then(|| skip.at.rfc3339())
            .flatten()
        else {
            self.skip.insert(key, skip);
            return window.clone();
        };
        // An explicit Resume may follow a long gap: its catch-up is bounded.
        // A restart's gap is its short backoff.
        skip.bounded = self.resuming;
        self.skip.insert(key, skip);
        if self.resuming {
            LogWindow::ResumeFrom(from)
        } else {
            LogWindow::LiveFrom(from)
        }
    }

    /// Whether a started stream's line was already kept. Lines before the
    /// newest kept time were; at that time, only the kept ones. The first
    /// newer line ends the skip; when a bounded (resumed) response repeated
    /// no kept line, its tail was cut and that line is marked after a gap.
    pub fn already_retained(&mut self, source: &LogTarget, raw: &str) -> bool {
        if self.skip.is_empty() {
            return false;
        }
        let key = source_key(source);
        let Some(skip) = self.skip.get_mut(&key) else {
            return false;
        };
        let Some(stamp) = parse_line(raw).timestamp else {
            return false;
        };
        let at = LogInstant::from(&stamp);
        if at < skip.at {
            skip.overlapped = true;
            return true;
        }
        if at == skip.at
            && let Some(count) = skip.kept.get_mut(&line_hash(raw))
            && *count > 0
        {
            *count -= 1;
            skip.overlapped = true;
            return true;
        }
        if skip.bounded
            && !skip.overlapped
            && let Some(marker) = self.pending.get_mut(&key)
        {
            marker.change = Change::ResumedAfterGap;
        }
        self.skip.remove(&key);
        false
    }

    /// A new line from a source's stream: its backoff starts over and, after
    /// a restart or resume that followed kept lines, it is marked.
    pub fn line_arrived(&mut self, source: &LogTarget, raw: &str) {
        if self.retries.is_empty() && self.pending.is_empty() {
            return;
        }
        let key = source_key(source);
        self.retries.remove(&key);
        if let Some(mut marker) = self.pending.remove(&key) {
            marker.at = parse_line(raw)
                .timestamp
                .map_or_else(now_instant, |stamp| LogInstant::from(&stamp));
            push_marker(&mut self.markers, marker);
        }
    }

    /// A source whose Pod finished, was deleted or was replaced: its stream
    /// is not started again.
    pub fn settle(&mut self, source: &LogTarget) {
        let key = source_key(source);
        self.retries.remove(&key);
        self.settled.insert(key);
    }
    /// A source whose container exited and will not run again while its Pod
    /// runs on: its ended stream is not restarted, and a Resume may follow it.
    pub fn exited(&mut self, source: &LogTarget) {
        let key = source_key(source);
        self.retries.remove(&key);
        self.exited.insert(key);
    }
    /// Whether every source settled (a single Pod that finished or is gone).
    pub fn settled_all(&self, sources: &[LogTarget]) -> bool {
        !sources.is_empty()
            && sources.iter().all(|source| {
                self.settled
                    .iter()
                    .any(|key| is_source(key, &source.uid, &source.container))
            })
    }
    /// A Pod left: its streams do not restart.
    fn forget(&mut self, uid: &str) {
        self.retries.retain(|key, _| key.0 != uid);
    }
    /// A Pod's status changed (its container started again, say): its
    /// waiting streams may start at once, and one left after its failures
    /// gets one more try.
    fn retry_now(&mut self, uid: &str) {
        let now = tokio::time::Instant::now();
        for (_, retry) in self.retries.iter_mut().filter(|(key, _)| key.0 == uid) {
            retry.due = now;
            retry.failures = retry.failures.min(MAX_FAILED_RESTARTS - 1);
        }
    }

    /// Whether a stream that ended or failed waits to start again.
    pub fn waiting(&self, source: &LogTarget) -> bool {
        self.retries.iter().any(|(key, retry)| {
            is_source(key, &source.uid, &source.container) && retry.failures < MAX_FAILED_RESTARTS
        })
    }

    /// Streams of wanted sources that ended or failed on their own (a
    /// container restart ends its follow stream): once the source's backoff
    /// is due, drop the stream so the session starts it again on the
    /// original connection, skipping lines already kept. Only a live session
    /// of the current instance restarts, never a settled or exited source.
    /// A stream that ends cleanly keeps restarting (the last wait repeating)
    /// while its Pod is present, since its container runs again; one that
    /// fails `MAX_FAILED_RESTARTS` restarts in a row (a denied log) is left.
    /// Returns whether a stream was dropped.
    pub fn retire_ended<S>(
        &mut self,
        streams: &mut Vec<(LogTarget, S, StreamState)>,
        live: bool,
        wanted: impl Fn(&str) -> bool,
    ) -> bool {
        self.retire_ended_at(streams, live, wanted, tokio::time::Instant::now())
    }
    fn retire_ended_at<S>(
        &mut self,
        streams: &mut Vec<(LogTarget, S, StreamState)>,
        live: bool,
        wanted: impl Fn(&str) -> bool,
        now: tokio::time::Instant,
    ) -> bool {
        let (settled, exited) = (&self.settled, &self.exited);
        let wanted = |uid: &str, container: &str| {
            wanted(uid)
                && !settled
                    .iter()
                    .chain(exited)
                    .any(|key| is_source(key, uid, container))
        };
        self.retries
            .retain(|(uid, container), _| live && wanted(uid, container));
        if !live {
            return false;
        }
        let retries = &mut self.retries;
        let before = streams.len();
        streams.retain(|(source, _, state)| {
            if !matches!(state, StreamState::Ended | StreamState::Error(_))
                || !wanted(&source.uid, &source.container)
            {
                return true;
            }
            let failed = matches!(state, StreamState::Error(_));
            let retry = retries.entry(source_key(source)).or_insert(Retry {
                attempts: 0,
                failures: 0,
                due: now + backoff(&source.uid, 0),
            });
            // A stream that keeps failing stops after a few tries; one that
            // ends cleanly (a crash-looping container, say) keeps following
            // its restarts. A new line starts both counts over.
            if !failed {
                retry.failures = 0;
            } else if retry.failures >= MAX_FAILED_RESTARTS {
                return true;
            }
            if now < retry.due {
                return true;
            }
            retry.attempts += 1;
            retry.failures += usize::from(failed);
            retry.due = now + backoff(&source.uid, retry.attempts);
            false
        });
        streams.len() != before
    }

    /// Whether a stream waits to start again.
    #[cfg(test)]
    fn restarting(&self) -> bool {
        !self.retries.is_empty()
    }

    fn push(&mut self, marker: Marker) {
        push_marker(&mut self.markers, marker);
    }

    /// The markers one reader page shows, at their time: each before the
    /// page's first line at or after it. One before the page's first line
    /// belongs to an earlier page when there is one and `previous` (the time
    /// of the line just before this page) is at or after it; one after its
    /// last line belongs to a later page when there is one, and otherwise
    /// follows the last line. With `only`, only that Pod's markers show.
    pub fn place_markers(
        &self,
        only: Option<&str>,
        lines: &[(usize, Option<LogInstant>)],
        previous: Option<LogInstant>,
        text_len: usize,
        has_older: bool,
        has_newer: bool,
    ) -> Vec<PlacedMarker> {
        let mut placed: Vec<PlacedMarker> = self
            .markers
            .iter()
            .filter(|m| only.is_none_or(|only| only == m.uid))
            .filter_map(|m| {
                let index = lines
                    .iter()
                    .position(|(_, at)| at.is_some_and(|at| at >= m.at));
                let offset = match index {
                    // Before this page's first line: the older page's, unless
                    // it is after the line just before this page (the older
                    // page has no line at or after it, so it shows here).
                    Some(0) if has_older && previous.is_none_or(|p| m.at <= p) => return None,
                    Some(index) => lines[index].0,
                    None if has_newer => return None,
                    None => text_len,
                };
                Some(PlacedMarker {
                    offset,
                    name: m.name.clone(),
                    tint: m.tint,
                    change: m.change,
                })
            })
            .collect();
        // Markers at one place keep the order they happened in.
        placed.sort_by_key(|m| m.offset);
        placed
    }
}

type Resolution = tokio::task::JoinHandle<Result<Vec<WorkloadPod>, Error>>;

pub struct Workload {
    pub origin: SessionResource,
    pods: Vec<Known>,
    sequence: u64,
    total: usize,
    follow: bool,
    only: Option<String>,
    container: Option<String>,
    resolved: bool,
    error: Option<String>,
    /// A stream the session could not add (its Pod cap), kept apart from
    /// read errors so each 4 s re-read does not clear and reset it.
    stream_error: Option<String>,
    /// The resolution in flight and the log generation it was started for.
    task: Option<(u64, Resolution)>,
    due: tokio::time::Instant,
    /// Checks or Only changed since the session's sources were last filtered.
    filter_changed: bool,
    /// Restarts, skipped lines and markers of the Pods' streams.
    pub restarts: Restarts,
}

impl Drop for Workload {
    fn drop(&mut self) {
        if let Some((_, task)) = self.task.take() {
            task.abort();
        }
    }
}

impl Workload {
    pub fn new(origin: SessionResource) -> Self {
        Self {
            origin,
            pods: Vec::new(),
            sequence: 0,
            total: 0,
            follow: true,
            only: None,
            container: None,
            resolved: false,
            error: None,
            stream_error: None,
            task: None,
            due: tokio::time::Instant::now(),
            filter_changed: true,
            restarts: Restarts::default(),
        }
    }
    /// The same session: one connection, namespace and workload UID.
    pub fn same_origin(&self, other: &SessionResource) -> bool {
        let a = &self.origin;
        a.stamp.connection == other.stamp.connection
            && a.stamp.epoch == other.stamp.epoch
            && a.namespace == other.namespace
            && a.kind == other.kind
            && a.name == other.name
            && a.uid == other.uid
    }
    /// A new generation of the same session (container, instance or window):
    /// Pods, checks, tints and Follow stay; streams and pending reads restart.
    pub fn restart(&mut self, container: Option<String>) {
        if let Some((_, task)) = self.task.take() {
            task.abort();
        }
        self.container = container;
        self.restarts.clear();
        self.stream_error = None;
        self.filter_changed = true;
        self.due = tokio::time::Instant::now();
    }
    pub fn identity(&self, previous: bool) -> LogTarget {
        LogTarget {
            connection: self.origin.stamp.connection.to_string(),
            epoch: self.origin.stamp.epoch,
            namespace: self.origin.namespace.clone(),
            pod: self.origin.name.clone(),
            uid: self.origin.uid.clone(),
            container: self.container().unwrap_or_default(),
            previous,
        }
    }

    /// Containers every present Pod has, in the first Pod's order.
    pub fn containers(&self) -> Vec<String> {
        let mut present = self.pods.iter().filter(|k| k.present);
        let Some(first) = present.next() else {
            return Vec::new();
        };
        let rest: Vec<_> = present.collect();
        first
            .pod
            .containers
            .iter()
            .filter(|name| rest.iter().all(|k| k.pod.containers.contains(name)))
            .cloned()
            .collect()
    }
    /// The chosen container if every Pod has it, else the first app container.
    pub fn container(&self) -> Option<String> {
        let common = self.containers();
        self.container
            .clone()
            .filter(|name| common.contains(name) || (common.is_empty() && !self.resolved))
            .or_else(|| common.first().cloned())
            .or_else(|| {
                self.pods
                    .iter()
                    .find(|k| k.present)
                    .and_then(|k| k.pod.containers.first().cloned())
            })
    }

    /// After a Resume, the first reconcile once the Pods have been read
    /// (at once when they were, else when the first read lands): the resumed
    /// streams have started, and any started later starts plainly. Returns
    /// whether that started nothing (no checked Pod present).
    pub fn finish_resume(&mut self, streaming: bool) -> bool {
        if !self.resolved || !self.restarts.resuming {
            return false;
        }
        self.restarts.resumed();
        !streaming
    }

    fn streaming(&self) -> usize {
        self.pods.iter().filter(|k| k.checked && k.present).count()
    }

    /// Start a read of the workload's Pods when one is due. Following reads
    /// again at a bounded cadence; otherwise the first read is the only one.
    pub fn poll_resolve(&mut self, connection: &Connection, generation: u64, live: bool) {
        if self.task.is_some() || tokio::time::Instant::now() < self.due {
            return;
        }
        if self.resolved && !(self.follow && live) {
            return;
        }
        let connection = connection.clone();
        let origin = self.origin.clone();
        self.task = Some((
            generation,
            tokio::spawn(async move { connection.resolve_workload_pods(&origin).await }),
        ));
    }
    /// A finished read for this generation; one started for an earlier
    /// generation or session is dropped unseen.
    pub async fn take_resolution(
        &mut self,
        generation: u64,
    ) -> Option<Result<Vec<WorkloadPod>, Error>> {
        if !self
            .task
            .as_ref()
            .is_some_and(|(_, task)| task.is_finished())
        {
            return None;
        }
        let (started, task) = self.task.take()?;
        self.due = tokio::time::Instant::now() + RESOLVE_EVERY;
        // Finished: this await returns at once.
        let result = task.await.ok()?;
        accept_resolution(started, generation, result)
    }

    /// Merge a read of the workload's Pods. Returns whether anything changed.
    pub fn apply(&mut self, result: Result<Vec<WorkloadPod>, Error>) -> bool {
        let pods = match result {
            Ok(pods) => pods,
            Err(error) => {
                let message = Some(error.message);
                let changed = self.error != message;
                self.error = message;
                return changed;
            }
        };
        let first = !self.resolved;
        let mut changed = first || self.error.is_some() || self.total != pods.len();
        self.resolved = true;
        self.error = None;
        self.total = pods.len();
        let now = now_instant();
        // Pods the workload no longer owns leave; their lines stay.
        for known in &mut self.pods {
            if known.present && !pods.iter().any(|p| p.uid == known.pod.uid) {
                known.present = false;
                changed = true;
                self.restarts.forget(&known.pod.uid);
                self.restarts.push(marker(known, Change::Deleted, now));
            }
        }
        // A first read lists Pods by name; ready ones stream first.
        let mut incoming = pods;
        if first {
            incoming.sort_by(|a, b| a.name.cmp(&b.name));
        }
        let mut joined = Vec::new();
        for pod in incoming {
            if let Some(known) = self.pods.iter_mut().find(|k| k.pod.uid == pod.uid) {
                if !known.present {
                    // Owned again (orphaned, then adopted): it streams again
                    // if it is still checked.
                    known.present = true;
                    changed = true;
                }
                if known.pod != pod {
                    // A Pod whose status changed (its container started
                    // again, say) need not wait out its backoff.
                    self.restarts.retry_now(&pod.uid);
                    known.pod = pod;
                    changed = true;
                }
                continue;
            }
            if self.pods.len() >= MAX_KNOWN {
                // Make room only by forgetting a Pod that already left.
                let Some(index) = self.pods.iter().position(|k| !k.present) else {
                    continue;
                };
                let gone = self.pods.remove(index);
                if self.only.as_deref() == Some(gone.pod.uid.as_str()) {
                    self.only = None;
                    self.filter_changed = true;
                }
            }
            let tint = (self.sequence % u64::from(TINTS)) as u8;
            self.sequence += 1;
            changed = true;
            // By UID: a later removal in this loop shifts positions.
            joined.push(pod.uid.clone());
            self.pods.push(Known {
                pod,
                tint,
                checked: false,
                present: true,
            });
        }
        let joined: Vec<usize> = joined
            .iter()
            .filter_map(|uid| self.pods.iter().position(|k| &k.pod.uid == uid))
            .collect();
        if first {
            let mut order: Vec<usize> = joined.clone();
            order.sort_by_key(|index| !self.pods[*index].pod.ready);
            for index in order.into_iter().take(MAX_STREAMED) {
                self.pods[index].checked = true;
            }
        } else {
            for index in joined {
                if self.streaming() < MAX_STREAMED {
                    self.pods[index].checked = true;
                }
                self.restarts
                    .push(marker(&self.pods[index], Change::Started, now));
            }
        }
        changed
    }

    /// Check or uncheck one Pod. Checking needs a free stream.
    pub fn set_checked(&mut self, uid: &str, checked: bool) -> bool {
        let free = self.streaming() < MAX_STREAMED;
        let Some(known) = self.pods.iter_mut().find(|k| k.pod.uid == uid) else {
            return false;
        };
        if known.checked == checked || (checked && known.present && !free) {
            return false;
        }
        known.checked = checked;
        self.filter_changed = true;
        if !checked && self.only.as_deref() == Some(uid) {
            self.only = None;
        }
        true
    }
    pub fn set_only(&mut self, uid: Option<String>) -> bool {
        // Only a checked Pod: an unchecked one's lines are hidden, so Only
        // would leave the reader empty.
        let uid = uid.filter(|uid| self.pods.iter().any(|k| &k.pod.uid == uid && k.checked));
        if self.only == uid {
            return false;
        }
        self.only = uid;
        self.filter_changed = true;
        true
    }
    pub fn set_follow(&mut self, follow: bool) -> bool {
        if self.follow == follow {
            return false;
        }
        self.follow = follow;
        self.due = tokio::time::Instant::now();
        true
    }

    /// Hide retained lines of unchecked Pods, or of all but the Only Pod.
    pub fn apply_visibility(&self, session: &mut Session) {
        for index in 0..session.sources().len() {
            let uid = session.sources()[index].uid.clone();
            let shown = self
                .pods
                .iter()
                .find(|k| k.pod.uid == uid)
                .is_none_or(|k| k.checked)
                && self.only.as_ref().is_none_or(|only| *only == uid);
            session.set_source_hidden(index, !shown);
        }
    }

    /// Stream exactly the checked, present Pods: stop the others' streams
    /// without touching the rest, and start missing ones on the original
    /// connection. Returns whether the stream set changed.
    pub fn reconcile(
        &mut self,
        session: &mut Session,
        streams: &mut Vec<(LogTarget, LogStream, StreamState)>,
        connection: &Connection,
        window: &LogWindow,
    ) -> bool {
        let Some(container) = self.container() else {
            return false;
        };
        let previous = session.target().previous;
        let wanted: Vec<usize> = self
            .pods
            .iter()
            .enumerate()
            .filter(|(_, k)| k.checked && k.present)
            .map(|(index, _)| index)
            .take(MAX_STREAMED)
            .collect();
        let before = streams.len();
        streams.retain(|(source, _, _)| {
            source.container == container
                && wanted
                    .iter()
                    .any(|index| self.pods[*index].pod.uid == source.uid)
        });
        let mut changed = streams.len() != before;
        for index in wanted {
            let known = &self.pods[index];
            if streams
                .iter()
                .any(|(source, _, _)| source.uid == known.pod.uid)
            {
                continue;
            }
            if !known.pod.containers.contains(&container) {
                continue;
            }
            let source = LogTarget {
                container: container.clone(),
                pod: known.pod.name.clone(),
                uid: known.pod.uid.clone(),
                ..session.target().clone()
            };
            let index = match session.add_source(source.clone(), known.tint) {
                Ok(index) => index,
                Err(error) => {
                    self.stream_error = Some(error);
                    continue;
                }
            };
            // A Pod that already has lines continues after them.
            let window = self
                .restarts
                .begin(session, index, window, &known.pod.name, known.tint);
            let target = Target {
                stamp: self.origin.stamp.clone(),
                kind: Kind::Pods,
                namespace: source.namespace.clone(),
                name: source.pod.clone(),
                uid: source.uid.clone(),
            };
            let stream = connection.logs_with_window(target, container.clone(), previous, window);
            streams.push((source, stream, StreamState::Connecting));
            changed = true;
        }
        if changed && matches!(session.state, StreamState::Ended | StreamState::Error(_)) {
            // A Pod that joins a finished session streams again.
            session.state = StreamState::Connecting;
        }
        if changed || self.filter_changed {
            self.apply_visibility(session);
            self.filter_changed = false;
        }
        changed
    }

    /// Streams of present, checked Pods that ended or failed on their own
    /// start again after their backoff (see `Restarts::retire_ended`). A Pod
    /// that finished (its containers will not run again) keeps its ended
    /// stream: there is nothing more to follow.
    pub fn retire_ended<S>(
        &mut self,
        streams: &mut Vec<(LogTarget, S, StreamState)>,
        live: bool,
    ) -> bool {
        self.retire_ended_at(streams, live, tokio::time::Instant::now())
    }
    fn retire_ended_at<S>(
        &mut self,
        streams: &mut Vec<(LogTarget, S, StreamState)>,
        live: bool,
        now: tokio::time::Instant,
    ) -> bool {
        let pods = &self.pods;
        let wanted = |uid: &str| {
            pods.iter().any(|k| {
                k.pod.uid == uid
                    && k.checked
                    && k.present
                    && !matches!(k.pod.status.as_str(), "Succeeded" | "Failed" | "Completed")
            })
        };
        self.restarts.retire_ended_at(streams, live, wanted, now)
    }

    /// The markers one reader page shows (see `Restarts::place_markers`);
    /// with Only on, only that Pod's.
    pub fn place_markers(
        &self,
        lines: &[(usize, Option<LogInstant>)],
        previous: Option<LogInstant>,
        text_len: usize,
        has_older: bool,
        has_newer: bool,
    ) -> Vec<PlacedMarker> {
        self.restarts.place_markers(
            self.only.as_deref(),
            lines,
            previous,
            text_len,
            has_older,
            has_newer,
        )
    }

    pub fn view(&self) -> WorkloadView {
        WorkloadView {
            kind: self.origin.kind.clone(),
            namespace: self.origin.namespace.clone(),
            name: self.origin.name.clone(),
            uid: self.origin.uid.clone(),
            pods: self
                .pods
                .iter()
                .map(|k| PodChoice {
                    name: k.pod.name.clone(),
                    uid: k.pod.uid.clone(),
                    tint: k.tint,
                    status: if k.present {
                        k.pod.status.clone()
                    } else {
                        "Deleted".into()
                    },
                    ready: k.pod.ready && k.present,
                    checked: k.checked,
                    present: k.present,
                })
                .collect(),
            total: self.total,
            streamed: self.streaming().min(MAX_STREAMED),
            containers: self.containers(),
            container: self.container().unwrap_or_default(),
            follow: self.follow,
            only: self.only.clone(),
            markers: self.restarts.markers.iter().cloned().collect(),
            resolved: self.resolved,
            error: self
                .error
                .clone()
                .or_else(|| self.stream_error.clone())
                .unwrap_or_default(),
        }
    }
}

/// A resolution belongs to the generation that started it; any other is stale.
pub fn accept_resolution<T>(started: u64, current: u64, result: T) -> Option<T> {
    (started == current).then_some(result)
}

fn marker(known: &Known, change: Change, at: LogInstant) -> Marker {
    Marker {
        name: known.pod.name.clone(),
        uid: known.pod.uid.clone(),
        tint: known.tint,
        change,
        at,
    }
}

/// Now, on the clock log timestamps use.
fn now_instant() -> LogInstant {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    LogInstant {
        seconds: i64::try_from(now.as_secs()).unwrap_or(i64::MAX),
        nanos: now.subsec_nanos(),
    }
}

fn push_marker(markers: &mut VecDeque<Marker>, marker: Marker) {
    if markers.len() >= MAX_MARKERS {
        markers.pop_front();
    }
    markers.push_back(marker);
}

/// One source's newest kept time and its lines at that time.
fn retained(session: &Session, index: usize) -> Option<Skip> {
    let mut lines = session
        .buffer
        .lines
        .iter()
        .rev()
        .filter(|(id, _)| session.source_index(*id) == index)
        .filter_map(|(_, raw)| {
            parse_line(raw)
                .timestamp
                .map(|stamp| (LogInstant::from(&stamp), raw))
        });
    let (at, raw) = lines.next()?;
    let mut kept = HashMap::new();
    *kept.entry(line_hash(raw)).or_insert(0) += 1;
    for (_, raw) in lines.take_while(|(other, _)| *other == at) {
        *kept.entry(line_hash(raw)).or_insert(0) += 1;
    }
    Some(Skip {
        at,
        kept,
        bounded: false,
        overlapped: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> SessionResource {
        SessionResource {
            stamp: kithscope_kube::Stamp {
                connection: "explicit-fixture#chosen".into(),
                epoch: 3,
                generation: 1,
            },
            api_version: "apps/v1".into(),
            kind: "Deployment".into(),
            namespace: "payments".into(),
            name: "api-gateway".into(),
            uid: "deployment-uid".into(),
        }
    }
    fn pod(suffix: &str, ready: bool) -> WorkloadPod {
        WorkloadPod {
            name: format!("api-gateway-6f9c7b-{suffix}"),
            uid: format!("uid-{suffix}"),
            ready,
            status: if ready { "Running" } else { "Pending" }.into(),
            containers: vec!["app".into(), "istio-proxy".into()],
        }
    }

    #[test]
    fn large_workloads_stream_eight_ready_pods_first_and_checks_respect_the_limit() {
        let mut workload = Workload::new(origin());
        let mut pods: Vec<_> = (0..10).map(|i| pod(&format!("p{i:02}"), i != 1)).collect();
        pods.reverse();
        assert!(workload.apply(Ok(pods)));
        let view = workload.view();
        assert_eq!((view.total, view.streamed), (10, MAX_STREAMED));
        // Name order, and tints cycle by that order.
        assert_eq!(view.pods[0].name, "api-gateway-6f9c7b-p00");
        assert_eq!(
            view.pods.iter().map(|p| p.tint).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4, 5, 0, 1, 2, 3]
        );
        // The not-ready Pod waits; ready ones fill the eight streams.
        assert!(!view.pods[1].checked);
        assert_eq!(view.pods.iter().filter(|p| p.checked).count(), 8);
        let unchecked = view.pods.iter().find(|p| !p.checked && p.ready).unwrap();
        assert!(
            !workload.set_checked(&unchecked.uid, true),
            "a ninth needs a free stream"
        );
        assert!(workload.set_checked(&view.pods[0].uid, false));
        assert!(workload.set_checked(&unchecked.uid, true));
        assert!(view.markers.is_empty(), "a first read has no markers");
        assert_eq!(view.containers, vec!["app", "istio-proxy"]);
        assert_eq!(view.container, "app");
    }

    #[test]
    fn following_marks_joined_and_deleted_pods_and_keeps_tints() {
        let mut workload = Workload::new(origin());
        workload.apply(Ok(vec![pod("x2h8n", true), pod("z7m2q", true)]));
        assert!(workload.apply(Ok(vec![pod("x2h8n", true), pod("r5t8k", true)])));
        let view = workload.view();
        assert_eq!(
            view.markers
                .iter()
                .map(|m| (m.name.as_str(), m.uid.as_str(), m.tint, m.change))
                .collect::<Vec<_>>(),
            vec![
                ("api-gateway-6f9c7b-z7m2q", "uid-z7m2q", 1, Change::Deleted),
                ("api-gateway-6f9c7b-r5t8k", "uid-r5t8k", 2, Change::Started),
            ]
        );
        assert!(view.markers[0].at <= view.markers[1].at);
        assert!(view.markers[0].at.seconds > 1_700_000_000, "wall clock");
        let deleted = view.pods.iter().find(|p| p.uid == "uid-z7m2q").unwrap();
        assert!(!deleted.present && deleted.checked, "its lines stay shown");
        assert_eq!(deleted.status, "Deleted");
        assert!(
            view.pods
                .iter()
                .find(|p| p.uid == "uid-r5t8k")
                .unwrap()
                .checked
        );
        assert_eq!(view.streamed, 2);
        // Only a known Pod can be the Only filter.
        assert!(!workload.set_only(Some("uid-unknown".into())));
        assert!(workload.set_only(Some("uid-x2h8n".into())));
        assert_eq!(workload.view().only.as_deref(), Some("uid-x2h8n"));
    }

    #[test]
    fn containers_are_those_every_present_pod_shares() {
        let mut workload = Workload::new(origin());
        let mut other = pod("b", true);
        other.containers = vec!["istio-proxy".into(), "worker".into()];
        workload.apply(Ok(vec![pod("a", true), other]));
        assert_eq!(workload.containers(), vec!["istio-proxy"]);
        assert_eq!(workload.container().as_deref(), Some("istio-proxy"));
        workload.restart(Some("worker".into()));
        assert_eq!(workload.container().as_deref(), Some("istio-proxy"));
    }

    fn at(seconds: i64) -> LogInstant {
        LogInstant { seconds, nanos: 0 }
    }

    #[test]
    fn markers_sit_before_the_first_line_at_or_after_their_time() {
        let mut workload = Workload::new(origin());
        workload.apply(Ok(vec![pod("x2h8n", true), pod("z7m2q", true)]));
        let known = |uid: &str| workload.pods.iter().find(|k| k.pod.uid == uid).unwrap();
        let markers = [
            marker(known("uid-z7m2q"), Change::Deleted, at(100)),
            marker(known("uid-x2h8n"), Change::Restarted, at(120)),
            marker(known("uid-x2h8n"), Change::Started, at(300)),
            marker(known("uid-z7m2q"), Change::Started, at(10)),
        ];
        workload.restarts.markers = markers.into_iter().collect();
        // Lines start at 0, 40, 80 and 120 (one without a timestamp); text
        // ends at 160.
        let lines = [
            (0, Some(at(50))),
            (40, Some(at(110))),
            (80, None),
            (120, Some(at(120))),
        ];
        let placed = workload.place_markers(&lines, None, 160, false, false);
        assert_eq!(
            placed
                .iter()
                .map(|m| (m.offset, m.change, m.tint))
                .collect::<Vec<_>>(),
            vec![
                (0, Change::Started, 1),
                (40, Change::Deleted, 1),
                (120, Change::Restarted, 0),
                (160, Change::Started, 0),
            ]
        );
        // Before an older page's first line, or after a newer page's last
        // line, a marker belongs to another page.
        let placed = workload.place_markers(&lines, None, 160, true, true);
        assert_eq!(
            placed.iter().map(|m| m.offset).collect::<Vec<_>>(),
            vec![40, 120]
        );
        // One between the older page's last line (at 5) and this page's
        // first shows here: the older page has no line at or after it.
        let placed = workload.place_markers(&lines, Some(at(5)), 160, true, true);
        assert_eq!(
            placed.iter().map(|m| m.offset).collect::<Vec<_>>(),
            vec![0, 40, 120]
        );
        // Only one Pod: only its markers.
        assert!(workload.set_only(Some("uid-x2h8n".into())));
        let placed = workload.place_markers(&lines, None, 160, false, false);
        assert!(placed.iter().all(|m| m.name.ends_with("x2h8n")));
        assert_eq!(placed.len(), 2);
        // An empty page shows every marker at its end.
        assert_eq!(workload.place_markers(&[], None, 0, false, false).len(), 2);
    }

    #[test]
    fn finished_pods_and_failing_streams_stop_restarting() {
        let mut workload = Workload::new(origin());
        let mut done = pod("x2h8n", true);
        done.status = "Succeeded".into();
        workload.apply(Ok(vec![done, pod("z7m2q", true)]));
        let source = |suffix: &str| LogTarget {
            connection: "explicit-fixture#chosen".into(),
            epoch: 3,
            namespace: "payments".into(),
            pod: format!("api-gateway-6f9c7b-{suffix}"),
            uid: format!("uid-{suffix}"),
            container: "app".into(),
            previous: false,
        };
        let mut streams = vec![
            (source("x2h8n"), (), StreamState::Ended),
            (source("z7m2q"), (), StreamState::Error("denied".into())),
        ];
        let mut now = tokio::time::Instant::now();
        let mut restarts = 0;
        for _ in 0..4000 {
            now += Duration::from_millis(100);
            if workload.retire_ended_at(&mut streams, true, now) {
                restarts += 1;
                streams.push((source("z7m2q"), (), StreamState::Error("denied".into())));
            }
        }
        // The finished Pod never restarts; the failing one stops after five.
        assert_eq!(restarts, MAX_FAILED_RESTARTS);
        assert!(streams.iter().any(|(s, _, _)| s.uid == "uid-x2h8n"));
        let z7m2q = source("z7m2q");
        assert!(!workload.restarts.waiting(&z7m2q));
        // A changed Pod status (its container started again) gets one more.
        let mut changed = pod("z7m2q", true);
        changed.status = "Running · 1 restart".into();
        let mut done = pod("x2h8n", true);
        done.status = "Succeeded".into();
        workload.apply(Ok(vec![done, changed]));
        assert!(workload.restarts.waiting(&z7m2q));
        assert!(workload.retire_ended_at(&mut streams, true, now));
        streams.push((z7m2q.clone(), (), StreamState::Error("denied".into())));
        now += Duration::from_secs(600);
        assert!(!workload.retire_ended_at(&mut streams, true, now));
        assert!(!workload.restarts.waiting(&z7m2q));
    }

    #[test]
    fn pods_joining_as_others_are_forgotten_each_get_one_marker() {
        let mut workload = Workload::new(origin());
        let names: Vec<String> = (0..MAX_KNOWN).map(|i| format!("p{i:03}")).collect();
        workload.apply(Ok(names.iter().map(|n| pod(n, true)).collect()));
        // Two leave; then two new Pods arrive in one read.
        let mut staying: Vec<WorkloadPod> = names[2..].iter().map(|n| pod(n, true)).collect();
        workload.apply(Ok(staying.clone()));
        staying.push(pod("new-a", true));
        staying.push(pod("new-b", true));
        workload.apply(Ok(staying));
        let started: Vec<String> = workload
            .view()
            .markers
            .iter()
            .filter(|m| m.change == Change::Started)
            .map(|m| m.name.clone())
            .collect();
        assert_eq!(
            started,
            vec!["api-gateway-6f9c7b-new-a", "api-gateway-6f9c7b-new-b"]
        );
        // A Pod read as gone and then owned again is present again.
        let mut workload = Workload::new(origin());
        workload.apply(Ok(vec![pod("x2h8n", true)]));
        workload.apply(Ok(vec![]));
        assert!(!workload.view().pods[0].present);
        workload.apply(Ok(vec![pod("x2h8n", true)]));
        assert!(workload.view().pods[0].present);
    }

    #[test]
    fn ended_streams_of_present_pods_restart_with_bounded_backoff() {
        let mut workload = Workload::new(origin());
        workload.apply(Ok(vec![pod("x2h8n", true), pod("z7m2q", true)]));
        let source = |suffix: &str| LogTarget {
            connection: "explicit-fixture#chosen".into(),
            epoch: 3,
            namespace: "payments".into(),
            pod: format!("api-gateway-6f9c7b-{suffix}"),
            uid: format!("uid-{suffix}"),
            container: "app".into(),
            previous: false,
        };
        // The stream itself is not read here.
        let stream = || ();
        let mut streams = vec![
            (source("x2h8n"), stream(), StreamState::Ended),
            (source("z7m2q"), stream(), StreamState::Streaming),
        ];
        let mut now = tokio::time::Instant::now();
        // Not live (a time window or Previous): nothing restarts.
        assert!(!workload.retire_ended_at(&mut streams, false, now));
        assert!(!workload.restarts.restarting());
        // Live: the ended stream waits out its first backoff.
        assert!(!workload.retire_ended_at(&mut streams, true, now));
        assert!(workload.restarts.restarting());
        let mut waits = Vec::new();
        let mut last = now;
        for _ in 0..MAX_FAILED_RESTARTS + 3 {
            loop {
                now += Duration::from_millis(100);
                if workload.retire_ended_at(&mut streams, true, now) {
                    break;
                }
            }
            waits.push((now - last).as_secs());
            last = now;
            assert_eq!(streams.len(), 1, "only the ended stream is dropped");
            // Started again, and ended again with nothing new.
            streams.push((source("x2h8n"), stream(), StreamState::Ended));
        }
        // A crash-looping container ends its stream with nothing new each
        // time; it keeps being followed at the last wait.
        assert_eq!(waits, vec![1, 2, 5, 10, 30, 30, 30, 30], "bounded backoff");
        let x2h8n = source("x2h8n");
        assert!(workload.restarts.waiting(&x2h8n));
        // A stream that fails in between does not end that: a clean end
        // starts its failures over.
        streams.pop();
        streams.push((
            source("x2h8n"),
            stream(),
            StreamState::Error("denied".into()),
        ));
        now += Duration::from_secs(30);
        assert!(workload.retire_ended_at(&mut streams, true, now));
        streams.push((source("x2h8n"), stream(), StreamState::Ended));
        assert!(workload.restarts.waiting(&x2h8n));
        // A new line after lines already kept: one restarted marker, and the
        // backoff starts over.
        let known = workload
            .pods
            .iter()
            .find(|k| k.pod.uid == "uid-x2h8n")
            .unwrap();
        let pending = marker(known, Change::Restarted, at(0));
        workload
            .restarts
            .pending
            .insert(source_key(&source("x2h8n")), pending);
        workload
            .restarts
            .line_arrived(&x2h8n, "2026-11-18T01:42:09Z INFO again");
        workload
            .restarts
            .line_arrived(&x2h8n, "2026-11-18T01:42:10Z INFO more");
        let markers = workload.view().markers;
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].change, Change::Restarted);
        assert_eq!(markers[0].at.seconds, 1_794_966_129, "at its first line");
        assert!(!workload.restarts.restarting());
        assert!(!workload.retire_ended_at(&mut streams, true, now));
        now += Duration::from_millis(1100);
        assert!(
            workload.retire_ended_at(&mut streams, true, now),
            "reset to 1 s"
        );
        // A stream started again before any line was kept marks nothing.
        streams.push((source("x2h8n"), stream(), StreamState::Ended));
        assert!(!workload.retire_ended_at(&mut streams, true, now));
        now += Duration::from_secs(2);
        assert!(workload.retire_ended_at(&mut streams, true, now));
        workload
            .restarts
            .line_arrived(&x2h8n, "2026-11-18T01:42:11Z INFO first");
        assert_eq!(workload.view().markers.len(), 1);
        // Unchecked or deleted Pods never restart.
        streams.push((source("x2h8n"), stream(), StreamState::Ended));
        assert!(workload.set_checked("uid-x2h8n", false));
        now += Duration::from_secs(60);
        assert!(!workload.retire_ended_at(&mut streams, true, now));
        assert!(!workload.restarts.restarting());
        streams[0].2 = StreamState::Error("gone".into());
        workload.apply(Ok(vec![pod("x2h8n", true)]));
        now += Duration::from_secs(60);
        assert!(!workload.retire_ended_at(&mut streams, true, now));
        assert!(!workload.restarts.restarting());
    }

    #[test]
    fn a_continued_stream_skips_kept_lines_by_time_and_content_only() {
        let source = LogTarget {
            connection: "explicit-fixture#chosen".into(),
            epoch: 3,
            namespace: "payments".into(),
            pod: "web".into(),
            uid: "uid-web".into(),
            container: "app".into(),
            previous: false,
        };
        let mut session = Session::new(source.clone(), 1);
        for line in [
            "2026-11-18T01:42:01Z INFO one",
            "2026-11-18T01:42:02Z INFO two",
            "2026-11-18T01:42:02Z INFO two",
            "2026-11-18T01:42:02Z INFO three",
        ] {
            assert!(session.ingest(&source, 1, line.into()));
        }
        let mut restarts = Restarts::default();
        // A restarted live stream continues from the newest kept line's
        // time; a resumed one too, with Live's tail as its bound.
        restarts.retries.insert(
            source_key(&source),
            Retry {
                attempts: 1,
                failures: 0,
                due: tokio::time::Instant::now(),
            },
        );
        assert_eq!(
            restarts.begin(&session, 0, &LogWindow::Live, "web", 0),
            LogWindow::LiveFrom("2026-11-18T01:42:02Z".into())
        );
        restarts.resume();
        assert_eq!(
            restarts.begin(&session, 0, &LogWindow::Live, "web", 0),
            LogWindow::ResumeFrom("2026-11-18T01:42:02Z".into())
        );
        restarts.resumed();
        // The overlap repeats: older lines and the kept ones at that time
        // are skipped, a third `two` at that time is new.
        for line in [
            "2026-11-18T01:42:01Z INFO one",
            "2026-11-18T01:42:02Z INFO two",
            "2026-11-18T01:42:02Z INFO two",
            "2026-11-18T01:42:02Z INFO three",
        ] {
            assert!(restarts.already_retained(&source, line), "{line}");
        }
        assert!(!restarts.already_retained(&source, "2026-11-18T01:42:02Z INFO two"));
        restarts.line_arrived(&source, "2026-11-18T01:42:02Z INFO two");
        assert!(!restarts.already_retained(&source, "2026-11-18T01:42:01Z INFO one"));
        let markers: Vec<_> = restarts.markers.iter().map(|m| m.change).collect();
        assert_eq!(markers, [Change::Resumed]);
        // A time window keeps its own request.
        assert_eq!(
            restarts.begin(&session, 0, &LogWindow::Recent(300), "web", 0),
            LogWindow::Recent(300)
        );
        // A resumed response that repeats no kept line was cut by its tail:
        // its first line is marked after a gap.
        restarts.resume();
        restarts.begin(&session, 0, &LogWindow::Live, "web", 0);
        restarts.resumed();
        let first = "2026-11-18T01:59:00Z INFO much later";
        assert!(!restarts.already_retained(&source, first));
        restarts.line_arrived(&source, first);
        assert!(!restarts.already_retained(&source, "2026-11-18T01:42:02Z INFO two"));
        let markers: Vec<_> = restarts.markers.iter().map(|m| m.change).collect();
        assert_eq!(markers, [Change::Resumed, Change::ResumedAfterGap]);
        assert_eq!(
            Change::ResumedAfterGap.verb(),
            "resumed · earlier lines skipped"
        );
        // A restart is not bounded: nothing is cut, nothing is marked so.
        restarts.clear();
        restarts.retries.insert(
            source_key(&source),
            Retry {
                attempts: 1,
                failures: 0,
                due: tokio::time::Instant::now(),
            },
        );
        restarts.begin(&session, 0, &LogWindow::Live, "web", 0);
        assert!(!restarts.already_retained(&source, first));
        restarts.line_arrived(&source, first);
        assert_eq!(
            restarts.markers.back().map(|m| m.change),
            Some(Change::Restarted)
        );
        // A container that will not run again is not restarted, yet the
        // session stays resumable; Resume forgets it.
        let later = tokio::time::Instant::now() + Duration::from_secs(60);
        let mut streams = vec![(source.clone(), (), StreamState::Ended)];
        restarts.exited(&source);
        assert!(!restarts.retire_ended_at(&mut streams, true, |_| true, later));
        assert!(!restarts.waiting(&source));
        assert!(!restarts.settled_all(std::slice::from_ref(&source)));
        restarts.resume();
        assert!(!restarts.retire_ended_at(&mut streams, true, |_| true, later));
        let due = later + RESTART_BACKOFF[0];
        assert!(restarts.retire_ended_at(&mut streams, true, |_| true, due));
        // A source whose Pod finished or is gone never starts again.
        let mut streams = vec![(source.clone(), (), StreamState::Ended)];
        restarts.settle(&source);
        assert!(restarts.settled_all(std::slice::from_ref(&source)));
        assert!(!restarts.retire_ended_at(&mut streams, true, |_| true, later));
        assert!(!restarts.waiting(&source));
    }

    #[test]
    fn a_resolution_for_another_generation_is_rejected() {
        assert_eq!(accept_resolution(4, 4, "pods"), Some("pods"));
        assert_eq!(accept_resolution(3, 4, "pods"), None);
    }

    #[test]
    fn short_names_and_supported_kinds() {
        assert_eq!(short_name("api-gateway-6f9c7b-x2h8n"), "x2h8n");
        assert_eq!(short_name("db-0"), "0");
        assert_eq!(short_name("single"), "single");
        assert_eq!(short_name("trailing-"), "trailing-");
        assert!(supported("apps/v1", "StatefulSet") && supported("batch/v1", "Job"));
        assert!(!supported("v1", "Pod") && !supported("batch/v1", "CronJob"));
    }
}
