//! Explicit connection service. All configuration, API, normalization and text work
//! runs on this owned runtime; the native thread only exchanges bounded snapshots.
use crate::overview_metrics::PodName;
use crate::worker::SharedRows;
use crate::workload_logs::Restarts;
use kithscope_core::{
    PodRow,
    log_format::{
        DisplayOptions, HighlightKind, HighlightSpan, MAX_AGGREGATE_STREAMS, SearchMode,
        SeverityFilter, format_line, parse_line, source_label,
    },
    log_session::{Session, StreamState, Target as LogTarget},
};
use kithscope_kube::{Connection, ErrorKind, Kind, Object, Stamp, State, Subscription, Target};
use kithscope_kube::{LogMessage, LogStream, LogWindow};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub path: PathBuf,
    pub context: String,
    pub epoch: u64,
    /// The user's approval of this context's credential plugin, if it has one.
    pub trust: Option<kithscope_kube::auth::ExecTrust>,
}
#[derive(Clone)]
pub enum LogAction {
    Follow(bool),
    JumpToTime(kithscope_core::log_format::Timestamp),
    Context,
    #[cfg(test)]
    Search(String),
    SearchOptions {
        query: String,
        mode: SearchMode,
        severity: SeverityFilter,
    },
    Display(DisplayOptions),
    Stop,
    /// Continue a stopped, ended or failed live session in place, on its
    /// original connection and target.
    Resume,
    Older,
    Newer,
    /// Workload logs: check or uncheck one Pod (UID); streaming follows checks.
    WorkloadPod {
        uid: String,
        checked: bool,
    },
    /// Workload logs: show only this Pod's lines, or all checked Pods.
    OnlyPod(Option<String>),
    /// Workload logs: re-read the workload's Pods so new ones join.
    FollowPods(bool),
}
/// A workload log session's original target and its stream choice.
#[derive(Clone)]
pub(crate) struct WorkloadRequest {
    origin: kithscope_kube::sessions::SessionResource,
    container: Option<String>,
    previous: bool,
}
/// One displayed line's Pod lane: its byte range in the page, tint and Pod UID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodLane {
    pub range: std::ops::Range<usize>,
    pub tint: u8,
    pub uid: String,
}
/// Concurrent log sessions. Each retains up to 8 MiB and eight streams, so
/// opening one more ends the session shown least recently.
pub const MAX_LOG_SESSIONS: usize = 4;
/// One log session's request: its original target, connection captured at
/// open, time window and pending controls.
#[derive(Clone)]
struct LogRequest {
    id: u64,
    log: Option<(Target, String, bool)>,
    /// Exclusive with `log`: a workload's Pods instead of one Pod.
    workload: Option<WorkloadRequest>,
    connection: Option<Connection>,
    /// Drawn from `Request::log_generation`, so unique across sessions: a
    /// control or export for one session's generation never applies to another.
    generation: u64,
    window: LogWindow,
    actions: Vec<(u64, LogAction)>,
    /// When it was last shown (or opened), for ending the oldest at the cap.
    shown: u64,
}
impl LogRequest {
    /// Whether opening this source again should show this session: the same
    /// Pod container or the same workload, on the same connection.
    fn same_source(
        &self,
        log: Option<&(Target, String, bool)>,
        workload: Option<&WorkloadRequest>,
    ) -> bool {
        match (&self.log, log, &self.workload, workload) {
            (Some((current, container, _)), Some((target, next, _)), _, _) => {
                current.uid == target.uid
                    && current.stamp.connection == target.stamp.connection
                    && current.stamp.epoch == target.stamp.epoch
                    && current.namespace == target.namespace
                    && container == next
            }
            (_, _, Some(current), Some(next)) => current.origin.same_session_target(&next.origin),
            _ => false,
        }
    }
}
#[derive(Clone)]
struct Request {
    config: Option<Config>,
    epoch: u64,
    kind: Kind,
    namespaces: Vec<String>,
    generation: u64,
    /// Changes when the live Pods and Deployments lists must start again: a
    /// new namespace scope or an explicit resubscribe, not a kind switch.
    lists: u64,
    detail: Option<Target>,
    detail_generation: u64,
    /// At most `MAX_LOG_SESSIONS`, in open order.
    logs: Vec<LogRequest>,
    /// The session the reader shows; controls and exports address it.
    selected_log: Option<u64>,
    /// The last issued log generation (every session's start or change).
    log_generation: u64,
    /// The last issued session id and shown stamp.
    log_serial: u64,
    quit: bool,
}
impl Request {
    fn selected_log(&self) -> Option<&LogRequest> {
        let id = self.selected_log?;
        self.logs.iter().find(|log| log.id == id)
    }
    fn selected_log_mut(&mut self) -> Option<&mut LogRequest> {
        let id = self.selected_log?;
        self.logs.iter_mut().find(|log| log.id == id)
    }
    fn next_log_generation(&mut self) -> u64 {
        self.log_generation = self.log_generation.wrapping_add(1);
        self.log_generation
    }
    fn next_log_serial(&mut self) -> u64 {
        self.log_serial = self.log_serial.wrapping_add(1);
        self.log_serial
    }
    /// The selected session's Pod source, for tests.
    #[cfg(test)]
    fn log(&self) -> Option<&(Target, String, bool)> {
        self.selected_log()?.log.as_ref()
    }
    #[cfg(test)]
    fn log_actions(&self) -> &[(u64, LogAction)] {
        self.selected_log().map_or(&[], |log| &log.actions)
    }
    /// Shows a source's session, starting it (or restarting a changed one)
    /// on `connection`. Opening an already open source with the same choice
    /// shows its retained session; at the cap, the least recently shown ends.
    fn admit_log(
        &mut self,
        log: Option<(Target, String, bool)>,
        workload: Option<WorkloadRequest>,
        connection: Option<Connection>,
    ) {
        let shown = self.next_log_serial();
        let existing = self
            .logs
            .iter()
            .position(|current| current.same_source(log.as_ref(), workload.as_ref()));
        if let Some(index) = existing {
            let unchanged = {
                let current = &self.logs[index];
                let same_target = match (&current.log, &log) {
                    (Some(a), Some(b)) => a.0 == b.0 && a.1 == b.1 && a.2 == b.2,
                    _ => {
                        current
                            .workload
                            .as_ref()
                            .map(|w| (&w.origin.uid, &w.origin.stamp))
                            == workload.as_ref().map(|w| (&w.origin.uid, &w.origin.stamp))
                    }
                };
                same_target
                    && current.connection.as_ref().map(|c| (&c.id, c.epoch))
                        == connection.as_ref().map(|c| (&c.id, c.epoch))
            };
            let generation = if unchanged {
                self.logs[index].generation
            } else {
                self.next_log_generation()
            };
            let current = &mut self.logs[index];
            current.shown = shown;
            if !unchanged {
                current.log = log;
                current.workload = workload;
                current.connection = connection;
                current.generation = generation;
                current.window = LogWindow::Live;
                current.actions.clear();
            }
            self.selected_log = Some(current.id);
            return;
        }
        while self.logs.len() >= MAX_LOG_SESSIONS {
            let oldest = self
                .logs
                .iter()
                .enumerate()
                .min_by_key(|(_, log)| log.shown)
                .map(|(index, _)| index)
                .unwrap_or(0);
            self.logs.remove(oldest);
        }
        let id = self.next_log_serial();
        let generation = self.next_log_generation();
        self.logs.push(LogRequest {
            id,
            log,
            workload,
            connection,
            generation,
            window: LogWindow::Live,
            actions: Vec::new(),
            shown,
        });
        self.selected_log = Some(id);
    }
}
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct ReplicaCounts {
    pub updated: Option<i32>,
    pub available: Option<i32>,
}
/// One Kubernetes Event for the inspected UID or an object it owns, already
/// bounded by the worker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventFact {
    pub warning: bool,
    pub kind: String,
    /// The owned object it is about (`Pod web-7d9c-x2h8n`); empty for the
    /// inspected UID itself.
    pub object: String,
    pub reason: String,
    pub message: String,
    pub count: Option<i32>,
    /// Seconds since the Unix epoch of the latest observation, when reported.
    pub last_seen: Option<u64>,
}
#[derive(Clone, Default)]
pub struct View {
    pub revision: u64,
    pub epoch: u64,
    pub generation: u64,
    /// A selected transport is constructed; connection_label reflects actual API state.
    pub connected: bool,
    /// A completed API list confirmed this connection epoch. Scope loading is
    /// independent of transport establishment and must not flicker Connecting.
    pub connection_confirmed: bool,
    /// A known transport/authentication failure survives changing list scope.
    pub connection_error: Option<kithscope_kube::ErrorKind>,
    /// The connection signs in through a credential plugin that can take
    /// input, so an authentication failure can offer Sign in.
    pub interactive_auth: bool,
    pub resource_state: Option<State>,
    /// The other native list's size while its watch is live, for the sidebar.
    pub other_count: Option<ListCount>,
    pub context: String,
    pub endpoint: String,
    pub status: String,
    pub resources_loading: bool,
    pub metrics: crate::overview_metrics::Status,
    pub metric_summary: crate::overview_metrics::Summary,
    /// Latest reported Pod usage; kept across refreshes and cleared when
    /// metrics are denied, missing or the scope changes.
    pub pod_usage: Arc<crate::overview_metrics::UsageMap>,
    /// Deployment UID → its matchLabels, for summing its Pods' usage.
    pub selectors: Arc<std::collections::HashMap<String, Vec<(String, String)>>>,
    pub namespaces: Vec<String>,
    pub namespace_error: String,
    pub rows: SharedRows,
    pub targets: Arc<Vec<Target>>,
    pub container_choices: Arc<std::collections::BTreeMap<String, Vec<String>>>,
    pub readiness: Arc<std::collections::BTreeMap<String, String>>,
    pub deployment_replicas: Arc<std::collections::BTreeMap<String, ReplicaCounts>>,
    pub detail_uid: Option<String>,
    pub detail_text: Arc<str>,
    pub detail_overview: Option<Arc<crate::inspection::Overview>>,
    pub yaml: Arc<str>,
    pub events: Arc<str>,
    /// Newest first; empty when `events` carries an empty or error message.
    pub event_items: Arc<Vec<EventFact>>,
    /// Owned objects' Events that could not be read or were bounded.
    pub event_notice: Arc<str>,
    /// Why the last read of `detail_uid` failed while its earlier values stay.
    pub detail_notice: Arc<str>,
    /// Supported related originals for `detail_uid` (its owning Deployment).
    pub related: Arc<Vec<Target>>,
    pub related_message: Arc<str>,
    pub containers: Vec<String>,
    /// Unix seconds when the shown list was last confirmed complete and live
    /// for its current scope. Kept through a later failure, so a notice can
    /// say how old the rows are.
    pub list_confirmed_at: Option<u64>,
}
/// A live native list's unfiltered size and the rows needing attention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListCount {
    pub kind: Kind,
    pub total: usize,
    pub issues: usize,
}
/// A list problem shown above the rows it qualifies, never as a footnote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListNotice {
    pub title: String,
    /// The cluster's reason, as reported.
    pub detail: String,
    /// How far to trust the rows still shown.
    pub trust: String,
    /// Only when nothing could be shown. A failure beside retained rows is a
    /// warning, matching the connection's "Limited access" state.
    pub danger: bool,
}

fn elapsed(seconds: u64) -> String {
    if seconds < 60 {
        "less than a minute".into()
    } else if seconds < 3600 {
        format!("{} min", seconds / 60)
    } else if seconds < 86400 {
        format!("{} h", seconds / 3600)
    } else {
        format!("{} d", seconds / 86400)
    }
}

impl View {
    /// What failed and how far to trust the rows still shown. `None` while the
    /// list is live, loading for the first time or refreshing normally.
    pub fn list_notice(&self, plural: &str, now: u64) -> Option<ListNotice> {
        use kithscope_kube::ErrorKind;
        let error = match self.resource_state.as_ref()? {
            State::Stale(e) | State::Degraded(e) | State::Capacity(e) => e,
            _ => return None,
        };
        let title = match error.kind {
            // The same title the generic lists use; the detail says why.
            ErrorKind::Forbidden if error.message.starts_with("Cannot list ") => {
                format!("Cannot list {plural}")
            }
            ErrorKind::Forbidden => format!("Cannot watch {plural}"),
            ErrorKind::Authentication | ErrorKind::UnsupportedAuth => {
                format!("Cannot list {plural} · authentication failed")
            }
            ErrorKind::Offline | ErrorKind::Timeout => {
                format!("Cannot reach the cluster · {plural} not updating")
            }
            ErrorKind::RateLimited | ErrorKind::Cancelled => {
                format!("{} updates paused · retrying", capitalized(plural))
            }
            ErrorKind::Capacity => {
                format!("{} list stopped at its size limit", capitalized(plural))
            }
            ErrorKind::Tls => format!("Cannot list {plural} · TLS verification failed"),
            ErrorKind::Configuration => format!("Cannot list {plural} · connection setup"),
            _ => format!("Cannot list {plural}"),
        };
        let shown = if self.rows.is_empty() {
            "No rows could be loaded.".to_owned()
        } else {
            match self.list_confirmed_at {
                Some(at) => format!(
                    "Showing the last complete list, confirmed {} ago. It may be out of date.",
                    elapsed(now.saturating_sub(at))
                ),
                None => "Rows may be incomplete or out of date.".into(),
            }
        };
        Some(ListNotice {
            title,
            detail: error.message.to_string(),
            trust: shown,
            danger: self.rows.is_empty()
                && !matches!(error.kind, ErrorKind::RateLimited | ErrorKind::Cancelled),
        })
    }
    pub fn connection_label(&self) -> &'static str {
        use kithscope_kube::ErrorKind;
        match self.resource_state.as_ref() {
            Some(State::Ready) => "LIVE",
            Some(State::Loading | State::Listing { .. }) => {
                if self.connection_confirmed {
                    self.connection_error
                        .as_ref()
                        .map_or("LIVE", connection_error_label)
                } else if self.rows.is_empty() {
                    "CONNECTING"
                } else {
                    "REFRESHING"
                }
            }
            Some(State::Stale(error) | State::Degraded(error) | State::Capacity(error)) => {
                match error.kind {
                    ErrorKind::Authentication | ErrorKind::UnsupportedAuth => "AUTH",
                    ErrorKind::Configuration => "SETUP",
                    ErrorKind::Capacity if !self.connected => "SETUP",
                    ErrorKind::Forbidden | ErrorKind::Capacity => "LIMITED",
                    ErrorKind::RateLimited | ErrorKind::Cancelled => "RETRYING",
                    ErrorKind::Offline | ErrorKind::Timeout => "OFFLINE",
                    ErrorKind::Tls => "TLS",
                    _ => "UNAVAILABLE",
                }
            }
            None if self.connection_confirmed => self
                .connection_error
                .as_ref()
                .map_or("LIVE", connection_error_label),
            None if self.resources_loading || self.connected => "CONNECTING",
            None => "OFFLINE",
        }
    }
}
fn connection_error_label(error: &kithscope_kube::ErrorKind) -> &'static str {
    use kithscope_kube::ErrorKind;
    match error {
        ErrorKind::Authentication | ErrorKind::UnsupportedAuth => "AUTH",
        ErrorKind::Configuration => "SETUP",
        ErrorKind::Offline | ErrorKind::Timeout => "OFFLINE",
        ErrorKind::Tls => "TLS",
        ErrorKind::RateLimited => "RETRYING",
        _ => "UNAVAILABLE",
    }
}
type ExportReply = tokio::sync::oneshot::Sender<Result<crate::log_export::Snapshot, String>>;

struct Shared {
    active_connection: Mutex<Option<Connection>>,
    /// The accepted connection's credential-plugin session, by epoch.
    authentication: Mutex<Option<(u64, kithscope_kube::auth::AuthSession)>>,
    /// A connection signed in before it was handed over (by epoch).
    signed_in: Mutex<Option<(u64, kithscope_kube::auth::AuthenticatedConnection)>>,
    request: Mutex<Request>,
    view: Mutex<Arc<View>>,
    /// The worker's sessions and each one's last published page, by id.
    log: Mutex<Vec<(u64, Session)>>,
    log_view: Mutex<Vec<(u64, Arc<LogView>)>>,
    export: Mutex<Option<(u64, ExportReply)>>,
    /// Wakes the worker after a scope change instead of at its next tick.
    wake: tokio::sync::Notify,
    /// The current scope, connection or published resource snapshot changed.
    presentation_wake: Arc<tokio::sync::Notify>,
}
#[derive(Clone, Default, PartialEq)]
pub struct LogView {
    pub generation: u64,
    pub text: String,
    pub first_id: Option<u64>,
    pub last_id: Option<u64>,
    pub has_older: bool,
    pub has_newer: bool,
    pub status: String,
    pub context: String,
    pub lines: usize,
    pub bytes: usize,
    pub evicted: u64,
    pub truncated: u64,
    pub unread: u64,
    pub highlights: Vec<HighlightSpan>,
    pub indents: Vec<[usize; 3]>,
    /// Retained record IDs and their UTF-16 starts on the displayed page.
    pub record_starts: Vec<(u64, u32)>,
    pub search_error: String,
    pub ordering: String,
    pub sources: Vec<String>,
    pub search_mode: SearchMode,
    pub severity: SeverityFilter,
    pub display_options: DisplayOptions,
    pub window: LogWindow,
    pub timeline: kithscope_core::log_session::LogTimeline,
    pub navigation_notice: String,
    pub history_limited: bool,
    /// A workload session's Pods, container choice and join/leave markers.
    pub workload: Option<crate::workload_logs::WorkloadView>,
    /// Structured workload pages: each line's Pod lane.
    pub pod_lanes: Vec<PodLane>,
    /// Pods starting, leaving, restarting and resuming, at their time among
    /// this page's lines (drawn outside the selectable text).
    pub markers: Vec<crate::workload_logs::PlacedMarker>,
    /// Ingestion runs (connecting or streaming): Stop applies.
    pub stoppable: bool,
    /// A stopped, ended or failed live session of the current instance on
    /// its original connection: Resume applies.
    pub resumable: bool,
}
pub struct Service {
    runtime: tokio::runtime::Handle,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}
#[cfg(test)]
pub(crate) fn synthetic_runtime_handle() -> tokio::runtime::Handle {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        })
        .handle()
        .clone()
}
impl Service {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            active_connection: Mutex::new(None),
            authentication: Mutex::new(None),
            signed_in: Mutex::new(None),
            request: Mutex::new(Request {
                config: None,
                epoch: 0,
                kind: Kind::Pods,
                namespaces: vec![],
                generation: 0,
                lists: 0,
                detail: None,
                detail_generation: 0,
                logs: Vec::new(),
                selected_log: None,
                log_generation: 0,
                log_serial: 0,
                quit: false,
            }),
            view: Mutex::new(Arc::new(View::default())),
            log: Mutex::new(Vec::new()),
            log_view: Mutex::new(Vec::new()),
            export: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
            presentation_wake: Arc::default(),
        });
        let service = shared.clone();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Kubernetes runtime");
        let handle = runtime.handle().clone();
        let thread = std::thread::spawn(move || {
            runtime.block_on(run(service));
            runtime.shutdown_timeout(Duration::from_secs(2));
        });
        Self {
            runtime: handle,
            shared,
            thread: Some(thread),
        }
    }
    pub(crate) fn scope_ready(&self, kind: Kind) -> bool {
        let request = self.shared.request.lock().unwrap();
        let view = self.shared.view.lock().unwrap();
        !request.quit
            && request.config.is_some()
            && view.connected
            && request.kind == kind
            && request.epoch == view.epoch
            && request.generation == view.generation
            && matches!(view.resource_state, Some(State::Ready))
    }
    pub fn connection_config(&self) -> Option<Config> {
        self.shared.request.lock().unwrap().config.clone()
    }
    pub fn edit_runtime(&self) -> tokio::runtime::Handle {
        self.runtime.clone()
    }
    /// Clone the accepted connection, independently of a resource-list generation.
    /// Scope changes invalidate rows and actions, not the connection's API catalogue.
    pub(crate) fn accepted_connection(&self) -> Option<Connection> {
        let request = self.shared.request.lock().ok()?;
        let view = self.shared.view.lock().ok()?;
        let active = self.shared.active_connection.lock().ok()?;
        let connection = active.as_ref()?;
        (!request.quit
            && request.config.is_some()
            && view.connected
            && request.epoch == view.epoch
            && connection.stamp(request.generation).epoch == request.epoch)
            .then(|| connection.clone())
    }
    /// Clone the accepted client; never reread a mutable kubeconfig for a draft.
    pub fn edit_connection(&self, target: &Target) -> Option<Connection> {
        let request = self.shared.request.lock().unwrap();
        let view = self.shared.view.lock().unwrap();
        let active = self.shared.active_connection.lock().unwrap();
        let connection = active.as_ref()?;
        if request.quit
            || request.config.is_none()
            || request.epoch != target.stamp.epoch
            || request.generation != target.stamp.generation
            || !view.connected
            || connection.stamp(request.generation) != target.stamp
            || !view.targets.iter().any(|t| {
                t.stamp == target.stamp
                    && t.kind == target.kind
                    && t.name == target.name
                    && t.namespace == target.namespace
                    && t.uid == target.uid
            })
        {
            return None;
        }
        Some(connection.clone())
    }
    #[cfg(test)]
    pub fn connect(&self, path: PathBuf, context: String, namespaces: Vec<String>) {
        self.connect_trusted(path, context, namespaces, None);
    }
    /// Connects with an approved credential plugin (see `connections::connect`).
    pub fn connect_trusted(
        &self,
        path: PathBuf,
        context: String,
        namespaces: Vec<String>,
        trust: Option<kithscope_kube::auth::ExecTrust>,
    ) {
        self.connect_with(path, context, namespaces, trust, None);
    }
    /// Connects with a connection whose plugin session already signed in
    /// interactively, instead of loading the kubeconfig again.
    pub fn connect_signed_in(
        &self,
        path: PathBuf,
        context: String,
        namespaces: Vec<String>,
        trust: Option<kithscope_kube::auth::ExecTrust>,
        signed_in: kithscope_kube::auth::AuthenticatedConnection,
    ) {
        self.connect_with(path, context, namespaces, trust, Some(signed_in));
    }
    fn connect_with(
        &self,
        path: PathBuf,
        context: String,
        namespaces: Vec<String>,
        trust: Option<kithscope_kube::auth::ExecTrust>,
        signed_in: Option<kithscope_kube::auth::AuthenticatedConnection>,
    ) {
        let mut r = self.shared.request.lock().unwrap();
        r.epoch += 1;
        let epoch = r.epoch;
        *self.shared.signed_in.lock().unwrap() = signed_in.map(|mut signed_in| {
            signed_in.connection.epoch = epoch;
            (epoch, signed_in)
        });
        r.config = Some(Config {
            path,
            context,
            epoch,
            trust,
        });
        r.namespaces = namespaces;
        r.generation += 1;
        r.detail = None;
        r.detail_generation += 1;
        self.shared.presentation_wake.notify_one();
        self.shared.wake.notify_one();
    }
    /// Opens only a target from the currently published connection and scope.
    /// Existing sessions use `change_log_source` and retain their original target.
    pub fn open_logs(&self, target: Target, container: String, previous: bool) -> bool {
        if !valid_container_name(&container) {
            return false;
        }
        let mut r = self.shared.request.lock().unwrap();
        if r.quit
            || r.kind != Kind::Pods
            || target.kind != Kind::Pods
            || target.uid.is_empty()
            || r.config.as_ref().is_none_or(|c| c.epoch != r.epoch)
            || target.stamp.epoch != r.epoch
            || target.stamp.generation != r.generation
        {
            return false;
        }
        // Match publish()/view() lock order. Holding the request lock makes
        // acceptance atomic with a concurrent connection/scope change.
        let view = self.shared.view.lock().unwrap();
        if !view.connected
            || view.epoch != r.epoch
            || view.generation != r.generation
            || !view.targets.iter().any(|current| {
                current.uid == target.uid
                    && current.stamp == target.stamp
                    && current.kind == target.kind
                    && current.namespace == target.namespace
                    && current.name == target.name
            })
        {
            return false;
        }
        // Capture at command acceptance, while navigation is excluded by the
        // request lock. The next worker poll may already see another connection.
        let connection = self
            .shared
            .active_connection
            .lock()
            .unwrap()
            .as_ref()
            .filter(|connection| {
                connection.id == target.stamp.connection && connection.epoch == target.stamp.epoch
            })
            .cloned();
        drop(view);
        r.admit_log(Some((target, container, previous)), None, connection);
        drop(r);
        self.shared.wake.notify_one();
        true
    }
    /// Workload logs for a Deployment row of the current published list.
    /// Its Pods resolve later through the Deployment's UID-owned ReplicaSets.
    pub fn open_workload_logs(&self, target: Target) -> bool {
        let mut r = self.shared.request.lock().unwrap();
        if r.quit
            || r.kind != Kind::Deployments
            || target.kind != Kind::Deployments
            || target.uid.is_empty()
            || r.config.as_ref().is_none_or(|c| c.epoch != r.epoch)
            || target.stamp.epoch != r.epoch
            || target.stamp.generation != r.generation
        {
            return false;
        }
        let view = self.shared.view.lock().unwrap();
        if !view.connected
            || view.epoch != r.epoch
            || view.generation != r.generation
            || !view.targets.iter().any(|current| current == &target)
        {
            return false;
        }
        let Some(connection) = self
            .shared
            .active_connection
            .lock()
            .unwrap()
            .as_ref()
            .filter(|connection| {
                connection.id == target.stamp.connection && connection.epoch == target.stamp.epoch
            })
            .cloned()
        else {
            return false;
        };
        drop(view);
        let origin = kithscope_kube::sessions::SessionResource {
            stamp: target.stamp,
            api_version: "apps/v1".into(),
            kind: "Deployment".into(),
            namespace: target.namespace,
            name: target.name,
            uid: target.uid,
        };
        let accepted = Self::start_workload(&mut r, connection, origin);
        drop(r);
        self.shared.wake.notify_one();
        accepted
    }
    /// Workload logs for a resource the generic browser captured with its
    /// own accepted connection.
    pub(crate) fn open_captured_workload_logs(
        &self,
        connection: Connection,
        origin: kithscope_kube::sessions::SessionResource,
    ) -> bool {
        if connection.id != origin.stamp.connection || connection.epoch != origin.stamp.epoch {
            return false;
        }
        let mut r = self.shared.request.lock().unwrap();
        if r.quit {
            return false;
        }
        let accepted = Self::start_workload(&mut r, connection, origin);
        drop(r);
        self.shared.wake.notify_one();
        accepted
    }
    fn start_workload(
        r: &mut Request,
        connection: Connection,
        origin: kithscope_kube::sessions::SessionResource,
    ) -> bool {
        if !crate::workload_logs::supported(&origin.api_version, &origin.kind)
            || origin.uid.is_empty()
            || origin.name.is_empty()
            || origin.namespace.is_empty()
        {
            return false;
        }
        r.admit_log(
            None,
            Some(WorkloadRequest {
                origin,
                container: None,
                previous: false,
            }),
            Some(connection),
        );
        true
    }
    /// Only the resource-page owner supplies this previously accepted client.
    /// The stream verifies the original UID before it requests any log body.
    pub(crate) fn open_captured_logs(
        &self,
        connection: Connection,
        target: Target,
        container: String,
        previous: bool,
    ) -> bool {
        if target.kind != Kind::Pods
            || target.uid.is_empty()
            || !valid_container_name(&container)
            || connection.id != target.stamp.connection
            || connection.epoch != target.stamp.epoch
        {
            return false;
        }
        let mut request = self.shared.request.lock().unwrap();
        if request.quit {
            return false;
        }
        request.admit_log(Some((target, container, previous)), None, Some(connection));
        drop(request);
        self.shared.wake.notify_one();
        true
    }
    /// The open log sessions, in open order.
    pub fn log_sessions(&self) -> Vec<u64> {
        let request = self.shared.request.lock().unwrap();
        request.logs.iter().map(|log| log.id).collect()
    }
    /// Each open session with its current generation: an open that leaves
    /// both unchanged showed a retained session.
    pub fn log_session_generations(&self) -> Vec<(u64, u64)> {
        let request = self.shared.request.lock().unwrap();
        request
            .logs
            .iter()
            .map(|log| (log.id, log.generation))
            .collect()
    }
    /// The session the reader shows, if any.
    pub fn selected_log_session(&self) -> Option<u64> {
        let request = self.shared.request.lock().unwrap();
        request.selected_log().map(|log| log.id)
    }
    /// Shows another open session. Its buffer, follow state and search are
    /// the ones it kept; nothing restarts.
    pub fn select_log_session(&self, id: u64) -> bool {
        let mut r = self.shared.request.lock().unwrap();
        if r.quit || !r.logs.iter().any(|log| log.id == id) {
            return false;
        }
        let shown = r.next_log_serial();
        r.selected_log = Some(id);
        if let Some(log) = r.selected_log_mut() {
            log.shown = shown;
        }
        drop(r);
        self.shared.wake.notify_one();
        true
    }
    /// Ends one session: its streams stop and its buffer is dropped.
    pub fn close_log_session(&self, id: u64) {
        let mut r = self.shared.request.lock().unwrap();
        let before = r.logs.len();
        r.logs.retain(|log| log.id != id);
        if r.logs.len() == before {
            return;
        }
        if r.selected_log == Some(id) {
            r.selected_log = None;
            r.next_log_generation();
        }
        drop(r);
        self.shared.wake.notify_one();
    }
    pub fn change_log_source(&self, container: String, previous: bool) {
        let mut r = self.shared.request.lock().unwrap();
        let has_workload = r.selected_log().is_some_and(|log| log.workload.is_some());
        let has_pod = r.selected_log().is_some_and(|log| log.log.is_some());
        if has_workload {
            let generation = r.next_log_generation();
            let log = r.selected_log_mut().unwrap();
            let workload = log.workload.as_mut().unwrap();
            // A workload keeps its Pods; an empty name keeps its container.
            if valid_container_name(&container) {
                workload.container = Some(container);
            }
            workload.previous = previous;
            log.generation = generation;
            return;
        }
        if !valid_container_name(&container) || !has_pod {
            return;
        }
        let generation = r.next_log_generation();
        let log = r.selected_log_mut().unwrap();
        if let Some((_, current, old_previous)) = log.log.as_mut() {
            *current = container;
            *old_previous = previous;
            log.generation = generation;
        }
    }
    /// Explicit aggregation of containers from the session's original Pod only.
    /// Browser navigation never supplies or redirects this target.
    pub fn change_log_aggregation(&self, containers: Vec<String>) -> Result<(), String> {
        if containers.is_empty() || containers.len() > MAX_AGGREGATE_STREAMS {
            return Err("Select between one and eight containers".into());
        }
        let mut unique = std::collections::BTreeSet::new();
        for name in &containers {
            if !valid_container_name(name) || !unique.insert(name) {
                return Err("Select distinct valid container names".into());
            }
        }
        let mut request = self.shared.request.lock().unwrap();
        if request.selected_log().is_none_or(|log| log.log.is_none()) {
            return Err("Open a Pod log session first".into());
        }
        let generation = request.next_log_generation();
        let log = request.selected_log_mut().unwrap();
        let (_, current, _) = log.log.as_mut().unwrap();
        // Commas are forbidden in Kubernetes container names. This bounded wire
        // value keeps the existing immutable request target contract intact.
        *current = containers.join(",");
        log.generation = generation;
        Ok(())
    }
    pub fn load_log_window(&self, window: LogWindow) -> Result<(), String> {
        window.validate().map_err(|error| error.message)?;
        // A continued live stream is the worker's own request, never a window.
        if matches!(window, LogWindow::LiveFrom(_) | LogWindow::ResumeFrom(_)) {
            return Err("Choose Live, a recent interval or an exact start time.".into());
        }
        let mut request = self.shared.request.lock().unwrap();
        if request.quit || request.selected_log().is_none() {
            return Err("Open a Pod log session first.".into());
        }
        let generation = request.next_log_generation();
        let log = request.selected_log_mut().unwrap();
        log.window = window;
        log.generation = generation;
        log.actions.clear();
        Ok(())
    }
    /// Ends the selected session.
    #[cfg(test)]
    pub fn close_logs(&self) {
        let selected = self.shared.request.lock().unwrap().selected_log;
        match selected {
            Some(id) => self.close_log_session(id),
            None => {
                self.shared.request.lock().unwrap().next_log_generation();
            }
        }
    }
    /// A control for the selected session's current generation.
    pub fn log_action(&self, action: LogAction) {
        let mut r = self.shared.request.lock().unwrap();
        let Some(log) = r.selected_log_mut() else {
            return;
        };
        // Bound pending controls while preserving an already queued Stop.
        if matches!(action, LogAction::Stop) {
            log.actions.retain(|(_, a)| !matches!(a, LogAction::Stop));
        }
        if log.actions.len() >= 32 {
            let oldest = log
                .actions
                .iter()
                .position(|(_, a)| !matches!(a, LogAction::Stop))
                .unwrap_or(0);
            log.actions.remove(oldest);
        }
        let generation = log.generation;
        log.actions.push((generation, action));
    }
    /// Snapshot all retained lines on the service thread, never on the UI thread.
    pub fn export_logs(
        &self,
        generation: u64,
    ) -> tokio::sync::oneshot::Receiver<Result<crate::log_export::Snapshot, String>> {
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut pending = self.shared.export.lock().unwrap();
        if pending.is_some() {
            let _ = send.send(Err("An export is already pending.".into()));
        } else {
            *pending = Some((generation, send));
        }
        receive
    }
    /// The selected session's last page. A page of an earlier generation
    /// (another container, instance or window) is never shown as this one.
    pub fn log_view(&self) -> Arc<LogView> {
        let request = self.shared.request.lock().unwrap();
        let Some(log) = request.selected_log() else {
            return Arc::new(LogView {
                generation: request.log_generation,
                ..Default::default()
            });
        };
        let views = self.shared.log_view.lock().unwrap();
        match views.iter().find(|(id, _)| *id == log.id) {
            Some((_, view)) if view.generation == log.generation => view.clone(),
            _ => Arc::new(LogView {
                generation: log.generation,
                status: "Connecting selected log source…".into(),
                window: log.window.clone(),
                stoppable: true,
                ..Default::default()
            }),
        }
    }
    /// The selected session's published page of its current generation;
    /// none before its first page.
    pub fn published_log_view(&self) -> Option<Arc<LogView>> {
        let request = self.shared.request.lock().unwrap();
        let log = request.selected_log()?;
        let views = self.shared.log_view.lock().unwrap();
        views
            .iter()
            .find(|(id, view)| *id == log.id && view.generation == log.generation)
            .map(|(_, view)| view.clone())
    }
    /// The current connection epoch; every connect or disconnect changes it.
    pub fn epoch(&self) -> u64 {
        self.shared.request.lock().unwrap().epoch
    }
    /// The credential-plugin session of the connection at `epoch`, while it
    /// is still the current one.
    pub fn auth_session(&self, epoch: u64) -> Option<kithscope_kube::auth::AuthSession> {
        let request = self.shared.request.lock().unwrap();
        if request.quit || request.config.is_none() || request.epoch != epoch {
            return None;
        }
        let authentication = self.shared.authentication.lock().unwrap();
        authentication
            .as_ref()
            .filter(|(at, _)| *at == epoch)
            .map(|(_, session)| session.clone())
    }
    /// Lists the current scope again (after signing in): the worker
    /// subscribes anew. False when the connection at `epoch` was replaced.
    pub fn resubscribe(&self, epoch: u64) -> bool {
        let mut r = self.shared.request.lock().unwrap();
        if r.quit || r.config.is_none() || r.epoch != epoch {
            return false;
        }
        r.generation += 1;
        r.lists += 1;
        r.detail_generation += 1;

        self.shared.presentation_wake.notify_one();
        self.shared.wake.notify_one();
        true
    }
    pub fn disconnect(&self) {
        let mut r = self.shared.request.lock().unwrap();
        r.epoch += 1;
        r.config = None;
        *self.shared.signed_in.lock().unwrap() = None;
        r.detail = None;
        r.detail_generation += 1;
        r.generation += 1;
        self.shared.presentation_wake.notify_one();
        self.shared.wake.notify_one();
    }
    pub fn scope(&self, kind: Kind, namespaces: Vec<String>) {
        let mut r = self.shared.request.lock().unwrap();
        if r.kind != kind || r.namespaces != namespaces {
            if r.namespaces != namespaces {
                r.lists += 1;
            }
            r.kind = kind;
            r.namespaces = namespaces;
            r.generation += 1;
            r.detail = None;
            r.detail_generation += 1;
            drop(r);
            self.shared.presentation_wake.notify_one();
            self.shared.wake.notify_one();
        }
    }
    /// Refresh a still-selected resource after an accepted write without changing
    /// browser connection, scope or selection to follow an old editor.
    pub fn refresh_selected(&self, target: &Target) -> bool {
        let mut request = self.shared.request.lock().unwrap();
        let Some(current) = request.detail.as_ref() else {
            return false;
        };
        if request.quit
            || request.config.is_none()
            || request.epoch != target.stamp.epoch
            || current.stamp.generation != request.generation
            || current.stamp.epoch != target.stamp.epoch
            || current.stamp.connection != target.stamp.connection
            || current.kind != target.kind
            || current.namespace != target.namespace
            || current.name != target.name
            || current.uid != target.uid
        {
            return false;
        }
        request.detail_generation += 1;

        self.shared.wake.notify_one();
        true
    }
    pub fn inspect(&self, target: Option<Target>) {
        let mut r = self.shared.request.lock().unwrap();
        r.detail = target;
        r.detail_generation += 1;
        self.shared.wake.notify_one();
    }
    pub(crate) fn presentation_wake(&self) -> Arc<tokio::sync::Notify> {
        self.shared.presentation_wake.clone()
    }
    pub fn view(&self) -> Arc<View> {
        let request = self.shared.request.lock().unwrap();
        if request.config.is_none() {
            return Arc::new(View {
                epoch: request.epoch,
                generation: request.generation,
                status: "Disconnected".into(),
                ..Default::default()
            });
        }
        let view = self.shared.view.lock().unwrap().clone();
        if request
            .config
            .as_ref()
            .is_some_and(|c| c.epoch == view.epoch)
            && request.generation == view.generation
        {
            view
        } else {
            Arc::new(View {
                epoch: request.epoch,
                generation: request.generation,
                connected: view.epoch == request.epoch && view.connected,
                connection_confirmed: view.epoch == request.epoch && view.connection_confirmed,
                connection_error: if view.epoch == request.epoch {
                    view.connection_error.clone()
                } else {
                    None
                },
                context: if view.epoch == request.epoch {
                    view.context.clone()
                } else {
                    String::new()
                },
                status: "Loading selected connection/scope…".into(),
                metrics: crate::overview_metrics::Status::Loading,
                resources_loading: true,
                ..Default::default()
            })
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.shared.request.lock().unwrap().quit = true;
        self.shared.wake.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
impl PartialEq for View {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.epoch == other.epoch
            && self.generation == other.generation
    }
}
fn valid_container_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

fn publish(shared: &Shared, view: &mut View) {
    let current = shared.request.lock().unwrap();
    if current
        .config
        .as_ref()
        .is_none_or(|c| c.epoch != view.epoch)
        || current.generation != view.generation
    {
        return;
    }
    view.revision += 1;
    *shared.view.lock().unwrap() = Arc::new(view.clone());
    shared.presentation_wake.notify_one();
}

/// Copies reported usage into Pod rows, so cells and sorting see it. A sample
/// naming another UID belongs to a replaced Pod and is not applied.
fn apply_usage(view: &mut View, kind: Kind) {
    let usage = &view.pod_usage;
    if usage.is_empty()
        && view
            .rows
            .iter()
            .all(|row| !row.cpu_reported && !row.memory_reported)
    {
        return;
    }
    let computed: Vec<(Option<u32>, Option<u32>)> = match kind {
        Kind::Pods => view.rows.iter().map(|row| row_usage(usage, row)).collect(),
        Kind::Deployments => {
            // Index samples by namespace once; each Deployment sums the Pods
            // its matchLabels select, as `kubectl top` does.
            let mut by_namespace: std::collections::HashMap<
                &str,
                Vec<&crate::overview_metrics::PodUsage>,
            > = std::collections::HashMap::new();
            for ((namespace, _), sample) in usage.iter() {
                by_namespace
                    .entry(namespace.as_str())
                    .or_default()
                    .push(sample);
            }
            view.rows
                .iter()
                .map(|row| {
                    let Some(selector) = view.selectors.get(&row.uid) else {
                        return (None, None);
                    };
                    let pods = by_namespace.get(row.namespace.as_str());
                    rounded_usage(crate::overview_metrics::sum_usage(
                        pods.into_iter()
                            .flatten()
                            .filter(|sample| {
                                selector
                                    .iter()
                                    .all(|(k, v)| sample.labels.get(k) == Some(v))
                            })
                            .map(|s| (s.cpu_cores, s.memory_bytes)),
                    ))
                })
                .collect()
        }
    };
    let unchanged = view
        .rows
        .iter()
        .zip(&computed)
        .all(|(row, &usage)| displayed_usage(row) == usage);
    if unchanged {
        return;
    }
    for (row, usage) in Arc::make_mut(&mut view.rows).iter_mut().zip(computed) {
        update_row_usage(row, usage);
    }
}

fn displayed_usage(row: &PodRow) -> (Option<u32>, Option<u32>) {
    (
        row.cpu_reported.then_some(row.cpu_milli),
        row.memory_reported.then_some(row.memory_mib),
    )
}

fn update_row_usage(row: &mut Arc<PodRow>, usage: (Option<u32>, Option<u32>)) {
    if displayed_usage(row) != usage {
        let row = Arc::make_mut(row);
        let (cpu, memory) = usage;
        (row.cpu_milli, row.cpu_reported) = (cpu.unwrap_or_default(), cpu.is_some());
        (row.memory_mib, row.memory_reported) = (memory.unwrap_or_default(), memory.is_some());
    }
}

fn rounded_usage((cpu, memory): (Option<f64>, Option<f64>)) -> (Option<u32>, Option<u32>) {
    (
        cpu.map(|v| (v * 1000.).round() as u32),
        memory.map(|v| (v / 1_048_576.).round() as u32),
    )
}
fn row_usage(
    usage: &crate::overview_metrics::UsageMap,
    row: &PodRow,
) -> (Option<u32>, Option<u32>) {
    usage
        .get(&PodName(&row.namespace, &row.name))
        .filter(|s| s.identity.matches(Some(&row.uid), row.created_at_ns))
        .map_or((None, None), |s| {
            rounded_usage((s.cpu_cores, s.memory_bytes))
        })
}

fn finish_metrics(
    shared: &Shared,
    view: &mut View,
    stamp: &Stamp,
    status: crate::overview_metrics::Status,
    summary: crate::overview_metrics::Summary,
    usage: Arc<crate::overview_metrics::UsageMap>,
    kind: Kind,
) {
    let accepted = shared
        .active_connection
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|connection| connection.stamp(view.generation) == *stamp);
    if accepted && view.epoch == stamp.epoch && view.generation == stamp.generation {
        use crate::overview_metrics::Status;
        view.metrics = status;
        view.metric_summary = summary;
        match status {
            Status::Available | Status::Stale => view.pod_usage = usage,
            // A failed read keeps the last known values; the rest have none.
            Status::Failed | Status::Loading => {}
            _ => view.pod_usage = Arc::default(),
        }
        apply_usage(view, kind);
        publish(shared, view);
    }
}

/// Answers a pending export from the selected session, when the worker runs
/// the generation it was requested for. `selected` is the worker's session
/// id, generation and workload kind.
fn finish_export(shared: &Shared, selected: Option<(u64, u64, Option<String>)>) {
    let pending = shared.export.lock().unwrap().take();
    let Some((expected, send)) = pending else {
        return;
    };
    if send.is_closed() {
        return;
    }
    let (id, active_generation, workload_kind) = selected.unwrap_or((0, u64::MAX, None));
    let valid = || {
        let request = shared.request.lock().unwrap();
        request
            .selected_log()
            .is_some_and(|log| log.id == id && log.generation == expected)
            && active_generation == expected
    };
    if !valid() {
        let _ = send.send(Err(
            "Log source changed. Export the selected session again.".into(),
        ));
        return;
    }
    let result = shared
        .log
        .lock()
        .unwrap()
        .iter()
        .find(|(session, _)| *session == id)
        .map(|(_, session)| session)
        .map(|session| {
            let t = session.target();
            let labelled = session.sources().len() > 1 || session.is_workload();
            crate::log_export::Snapshot {
                context: format!(
                    "{} / {}{} / {} · UID {} · {} instance · connection {} · epoch {}",
                    t.namespace,
                    workload_kind
                        .as_deref()
                        .map(|kind| format!("{kind} "))
                        .unwrap_or_default(),
                    t.pod,
                    t.container,
                    t.uid,
                    if t.previous { "previous" } else { "current" },
                    t.connection,
                    t.epoch
                ),
                lines: session
                    .buffer
                    .lines
                    .iter()
                    .map(|(_, line)| line.clone())
                    .collect(),
                source_labels: if labelled {
                    session.sources().iter().map(source_label).collect()
                } else {
                    Vec::new()
                },
                line_sources: if labelled {
                    session
                        .buffer
                        .lines
                        .iter()
                        .map(|(id, _)| session.source_index(*id))
                        .collect()
                } else {
                    Vec::new()
                },
                evicted: session.buffer.evicted,
                truncated: session.buffer.truncated,
            }
        })
        .ok_or_else(|| "No retained log session is available.".to_owned());
    let result = if valid() {
        result
    } else {
        Err("Log source changed. Export the selected session again.".into())
    };
    let _ = send.send(result);
}

#[derive(Debug, Clone)]
struct ListRow(Option<Arc<RowData>>);
#[derive(Debug)]
struct RowData {
    row: Arc<PodRow>,
    readiness: String,
    containers: Option<Vec<String>>,
    replicas: Option<ReplicaCounts>,
    selector: Option<Vec<(String, String)>>,
}
impl ListRow {
    // Targets are stamped per list. Within that stamp these are all fields
    // consumed by the action targets, container choices and native cell facts.
    fn same_target_and_facts(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.row.uid == b.row.uid
                        && a.row.name == b.row.name
                        && a.row.namespace == b.row.namespace
                        && a.readiness == b.readiness
                        && a.containers == b.containers
                        && a.replicas == b.replicas
                        && a.selector == b.selector)
            }
            (None, None) => true,
            _ => false,
        }
    }
}
impl kithscope_kube::ListProjection for ListRow {
    fn from_object(object: Object) -> Self {
        Self(RowData::from_object(&object).map(Arc::new))
    }
}
impl RowData {
    fn from_object(object: &Object) -> Option<Self> {
        let row = normalize_row(object)?;
        let fraction = match object {
            Object::Pod(pod) => pod.spec.as_ref().and_then(|spec| {
                let statuses = pod.status.as_ref()?.container_statuses.as_ref()?;
                let ready = spec
                    .containers
                    .iter()
                    .filter(|container| {
                        statuses
                            .iter()
                            .any(|status| status.name == container.name && status.ready)
                    })
                    .count();
                Some(format!("{ready}/{}", spec.containers.len()))
            }),
            Object::Deployment(deployment) => {
                deployment.status.as_ref().and_then(|status| {
                    if status.ready_replicas.is_none()
                        && status.observed_generation.is_none()
                        && status.replicas.is_none()
                    {
                        return None;
                    }
                    // Kubernetes omits zero-valued status counts. A reported/observed
                    // status makes that zero distinct from a wholly missing status.
                    let ready = status.ready_replicas.unwrap_or(0);
                    let desired = deployment.spec.as_ref()?.replicas.unwrap_or(1);
                    Some(format!("{ready}/{desired}"))
                })
            }
        }
        .unwrap_or_else(|| "—".into());

        let (containers, replicas, selector) = match object {
            Object::Pod(pod) => (
                pod.spec.as_ref().map(|spec| {
                    spec.containers
                        .iter()
                        .chain(spec.init_containers.iter().flatten())
                        .map(|c| c.name.clone())
                        .chain(
                            spec.ephemeral_containers
                                .iter()
                                .flatten()
                                .map(|c| c.name.clone()),
                        )
                        .take(64)
                        .collect()
                }),
                None,
                None,
            ),
            Object::Deployment(deployment) => {
                let selector = deployment
                    .spec
                    .as_ref()
                    .map(|s| &s.selector)
                    .filter(|s| s.match_expressions.as_ref().is_none_or(Vec::is_empty))
                    .and_then(|s| s.match_labels.as_ref())
                    .filter(|labels| !labels.is_empty())
                    .map(|labels| labels.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
                (
                    None,
                    Some(ReplicaCounts {
                        updated: deployment.status.as_ref().and_then(|s| s.updated_replicas),
                        available: deployment
                            .status
                            .as_ref()
                            .and_then(|s| s.available_replicas),
                    }),
                    selector,
                )
            }
        };
        Some(Self {
            row: Arc::new(row),
            readiness: fraction,
            containers,
            replicas,
            selector,
        })
    }
}
// Status-only list progress retains the complete collection's Arc. Reuse its
// projection too, so every new page does not re-normalize/re-sort old rows.
struct ResourceProjection {
    stamp: Stamp,
    kind: Kind,
    objects: Arc<Vec<ListRow>>,
}

/// The last complete rows of a few kind/scope pairs on the current
/// connection. Returning to one shows them at once; the live list replaces
/// them in place once it is complete. They are display only: their targets
/// carry the old generation, so guarded commands reject them until then.
struct CachedRows {
    kind: Kind,
    namespaces: Vec<String>,
    rows: SharedRows,
    targets: Arc<Vec<Target>>,
    container_choices: Arc<std::collections::BTreeMap<String, Vec<String>>>,
    readiness: Arc<std::collections::BTreeMap<String, String>>,
    deployment_replicas: Arc<std::collections::BTreeMap<String, ReplicaCounts>>,
    selectors: Arc<std::collections::HashMap<String, Vec<(String, String)>>>,
}
const ROW_CACHE: usize = 4;

fn remember_rows(cache: &mut Vec<CachedRows>, kind: Kind, namespaces: &[String], view: &View) {
    cache.retain(|c| !(c.kind == kind && c.namespaces == namespaces));
    cache.insert(
        0,
        CachedRows {
            kind,
            namespaces: namespaces.to_vec(),
            rows: view.rows.clone(),
            targets: view.targets.clone(),
            container_choices: view.container_choices.clone(),
            readiness: view.readiness.clone(),
            deployment_replicas: view.deployment_replicas.clone(),
            selectors: view.selectors.clone(),
        },
    );
    cache.truncate(ROW_CACHE);
}

fn restore_rows(cache: &[CachedRows], kind: Kind, namespaces: &[String], view: &mut View) -> bool {
    let Some(hit) = cache
        .iter()
        .find(|c| c.kind == kind && c.namespaces == namespaces)
    else {
        return false;
    };
    view.rows = hit.rows.clone();
    view.selectors = hit.selectors.clone();
    apply_usage(view, kind);
    view.targets = hit.targets.clone();
    view.container_choices = hit.container_choices.clone();
    view.readiness = hit.readiness.clone();
    view.deployment_replicas = hit.deployment_replicas.clone();
    true
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Returns whether subscribers need a new view. A quiet renewal only changes
/// the time a later stale-data notice reports as the last confirmation.
fn apply_resource_snapshot(
    view: &mut View,
    projected: &mut Option<ResourceProjection>,
    snapshot: &kithscope_kube::Snapshot<ListRow>,
    kind: Kind,
) -> bool {
    let same_objects = projected.as_ref().is_some_and(|previous| {
        previous.stamp == snapshot.stamp
            && previous.kind == kind
            && Arc::ptr_eq(&previous.objects, &snapshot.objects)
    });
    let same_scope = projected
        .as_ref()
        .is_some_and(|previous| previous.stamp == snapshot.stamp && previous.kind == kind);
    // Rows restored from the cache stay until this subscription's first
    // complete list; an incomplete fresh list holds no objects yet.
    let keep_restored = projected.is_none()
        && snapshot.objects.is_empty()
        && !view.rows.is_empty()
        && matches!(snapshot.state, State::Loading | State::Listing { .. });
    if matches!(snapshot.state, State::Ready) {
        view.list_confirmed_at = Some(crate::worker::now());
        if same_objects && matches!(view.resource_state, Some(State::Ready)) {
            return false;
        }
    } else if !same_scope {
        view.list_confirmed_at = None;
    }
    if !same_objects && !keep_restored {
        let entries = || {
            snapshot
                .objects
                .iter()
                .filter_map(|entry| entry.0.as_deref())
        };
        let same_facts = same_scope
            && projected.as_ref().is_some_and(|previous| {
                previous.objects.len() == snapshot.objects.len()
                    && previous
                        .objects
                        .iter()
                        .zip(snapshot.objects.iter())
                        .all(|(a, b)| a.same_target_and_facts(b))
            });
        if !same_facts {
            let mut targets = Vec::with_capacity(snapshot.objects.len());
            let mut containers = std::collections::BTreeMap::new();
            let mut readiness = std::collections::BTreeMap::new();
            let mut deployment_replicas = std::collections::BTreeMap::new();
            let mut selectors = std::collections::HashMap::new();
            for entry in entries() {
                let row = &entry.row;
                targets.push(row_target(row, &snapshot.stamp, kind));
                if let Some(selector) = &entry.selector {
                    selectors.insert(row.uid.clone(), selector.clone());
                }
                if let Some(names) = &entry.containers {
                    containers.insert(row.uid.clone(), names.clone());
                }
                if let Some(counts) = &entry.replicas {
                    deployment_replicas.insert(row.uid.clone(), counts.clone());
                }
                readiness.insert(row.uid.clone(), entry.readiness.clone());
            }
            view.targets = Arc::new(targets);
            view.container_choices = Arc::new(containers);
            view.readiness = Arc::new(readiness);
            view.deployment_replicas = Arc::new(deployment_replicas);
            view.selectors = Arc::new(selectors);
        }
        // The published row may carry newer metrics than its source. Retain it
        // only for the same object in this scope. A moved/replaced row starts
        // from its current source and gets the same identity-checked metrics.
        let mut prior = projected
            .iter()
            .filter(|_| same_scope)
            .flat_map(|previous| {
                previous
                    .objects
                    .iter()
                    .filter_map(|entry| entry.0.as_deref())
            })
            .zip(view.rows.iter());
        view.rows = Arc::new(
            entries()
                .map(|entry| {
                    if let Some((old, shown)) = prior.next()
                        && std::ptr::eq(old, entry)
                    {
                        return shown.clone();
                    }
                    let mut row = entry.row.clone();
                    if kind == Kind::Pods && !view.pod_usage.is_empty() {
                        let usage = row_usage(&view.pod_usage, &row);
                        update_row_usage(&mut row, usage);
                    }
                    row
                })
                .collect(),
        );
        if kind == Kind::Deployments {
            apply_usage(view, kind);
        }
        *projected = Some(ResourceProjection {
            stamp: snapshot.stamp.clone(),
            kind,
            objects: snapshot.objects.clone(),
        });
    }
    view.resource_state = Some(snapshot.state.clone());
    if matches!(snapshot.state, State::Ready) {
        view.connection_confirmed = true;
        view.connection_error = None;
    } else if let State::Stale(error) | State::Degraded(error) | State::Capacity(error) =
        &snapshot.state
    {
        use kithscope_kube::ErrorKind;
        view.connection_error = matches!(
            error.kind,
            ErrorKind::Authentication
                | ErrorKind::UnsupportedAuth
                | ErrorKind::Configuration
                | ErrorKind::Offline
                | ErrorKind::Timeout
                | ErrorKind::Tls
                | ErrorKind::RateLimited
        )
        .then(|| error.kind.clone());
    }
    view.resources_loading = matches!(snapshot.state, State::Loading | State::Listing { .. });
    view.status = match &snapshot.state {
        State::Loading => "Loading resources…".into(),
        State::Listing { received, .. } => {
            if snapshot.objects.is_empty() {
                format!("Loading resources · {received} received · list incomplete")
            } else {
                format!(
                    "Refreshing resources · {received} received · showing previous complete list"
                )
            }
        }
        State::Ready => "Live · resources ready".into(),
        State::Stale(e) => format!("Stale · {}", e.message),
        State::Degraded(e) => format!("Access/error · {}", e.message),
        State::Capacity(e) => format!("Capacity limit · {}", e.message),
    };
    true
}

/// Pods and Deployments stay live together on the current connection and
/// namespace scope, so a kind switch shows the other list at once.
struct LiveList {
    subscription: Subscription<ListRow>,
    /// The generation it was subscribed under; its snapshots carry it.
    generation: u64,
    /// The last snapshot revision applied to the view or to the hidden count.
    seen: u64,
}
fn live_slot(kind: Kind) -> usize {
    match kind {
        Kind::Pods => 0,
        Kind::Deployments => 1,
    }
}
fn other_kind(kind: Kind) -> Kind {
    match kind {
        Kind::Pods => Kind::Deployments,
        Kind::Deployments => Kind::Pods,
    }
}
fn live_list(conn: &Connection, kind: Kind, namespaces: &[String], generation: u64) -> LiveList {
    LiveList {
        subscription: conn.subscribe_projected(kind, namespaces.to_vec(), generation),
        generation,
        seen: u64::MAX,
    }
}
/// The latest snapshot of one of this connection's live lists, stamped for
/// the request generation it is shown under. `None` for a foreign stamp.
fn current_snapshot(
    list: &mut LiveList,
    conn: &Connection,
    generation: u64,
) -> Option<kithscope_kube::Snapshot<ListRow>> {
    let snapshot = list.subscription.receiver.borrow_and_update().clone();
    list.seen = snapshot.revision;
    // Only a kind switch moved the generation on since it subscribed: the
    // same connection, epoch and namespace scope. Anything else resubscribes.
    (snapshot.stamp == conn.stamp(list.generation)).then(|| kithscope_kube::Snapshot {
        stamp: conn.stamp(generation),
        ..snapshot
    })
}
/// The hidden list's rows, projected at most once a second for its count
/// and the row cache.
struct HiddenRows {
    view: View,
    projection: Option<ResourceProjection>,
    due: tokio::time::Instant,
}
impl HiddenRows {
    fn new() -> Self {
        Self {
            view: View::default(),
            projection: None,
            due: tokio::time::Instant::now(),
        }
    }
    /// The hidden list's live count, or `None` while it is not complete and
    /// live. Its complete rows join the row cache.
    fn update(
        &mut self,
        snapshot: &kithscope_kube::Snapshot<ListRow>,
        kind: Kind,
        namespaces: &[String],
        row_cache: &mut Vec<CachedRows>,
    ) -> Option<ListCount> {
        apply_resource_snapshot(&mut self.view, &mut self.projection, snapshot, kind);
        self.due = tokio::time::Instant::now() + Duration::from_secs(1);
        if matches!(snapshot.state, State::Ready | State::Degraded(_)) {
            remember_rows(row_cache, kind, namespaces, &self.view);
        }
        let now = crate::worker::now();
        matches!(snapshot.state, State::Ready).then(|| ListCount {
            kind,
            total: self.view.rows.len(),
            issues: self
                .view
                .rows
                .iter()
                .filter(|row| row.attention(now).is_some())
                .count(),
        })
    }
}
/// The live-object budget of one connection. Tests lower it per kubeconfig.
fn retained_budget(config: Option<&Config>) -> usize {
    #[cfg(test)]
    if let Some(config) = config
        && let Some((_, budget)) = TEST_BUDGETS
            .lock()
            .unwrap()
            .iter()
            .find(|(path, _)| *path == config.path)
    {
        return *budget;
    }
    let _ = config;
    kithscope_kube::RETAINED_OBJECT_BUDGET
}
#[cfg(test)]
static TEST_BUDGETS: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());
/// Lowers the retained-object budget for connections to this kubeconfig.
#[cfg(test)]
pub(crate) fn limit_retained_objects(config: &std::path::Path, budget: usize) {
    TEST_BUDGETS
        .lock()
        .unwrap()
        .push((config.to_owned(), budget));
}

/// The shortest time between two reads of one inspected resource.
const FOLLOW_SPACING: Duration = Duration::from_secs(5);
/// The open inspector follows its row: a newer resourceVersion reads the
/// detail again in place (same UID, values kept until the read lands), at
/// most every `FOLLOW_SPACING`, with one trailing read for the versions that
/// arrived in between. Metrics samples leave the version alone.
/// When the namespace choices load again after a failure that RBAC did not
/// cause; the delay doubles from 5 s to a minute, and a 429 sets its floor.
struct NamespaceRetry {
    due: tokio::time::Instant,
    delay: Duration,
}

impl NamespaceRetry {
    fn after(previous: Option<&NamespaceRetry>, error: &kithscope_kube::Error) -> Option<Self> {
        use kithscope_kube::ErrorKind::{Forbidden, NotFound};
        if matches!(error.kind, Forbidden | NotFound) {
            return None;
        }
        let delay = previous
            .map_or(Duration::from_secs(5), |r| r.delay * 2)
            .min(Duration::from_secs(60))
            .max(error.retry_after.unwrap_or_default());
        Some(Self {
            due: tokio::time::Instant::now() + delay,
            delay,
        })
    }
}

#[derive(Default)]
struct DetailFollow {
    uid: String,
    /// The row's version when the detail was last read.
    read: Option<String>,
    read_at: Option<std::time::Instant>,
    /// The row has moved past `read`.
    waiting: bool,
}
impl DetailFollow {
    /// A detail read of `uid` was issued while its row was at `version`.
    fn reading(&mut self, uid: &str, version: Option<&str>, now: std::time::Instant) {
        if self.uid != uid {
            self.uid = uid.to_owned();
        }
        self.read = version.map(str::to_owned);
        self.read_at = Some(now);
        self.waiting = false;
    }
    /// The inspected `uid`'s row is now at `version` (`None`: gone or
    /// unversioned, which reads nothing).
    fn observe(&mut self, uid: &str, version: Option<&str>) {
        self.waiting = self.uid == uid && version.is_some_and(|v| self.read.as_deref() != Some(v));
    }
    /// Whether to read again now: a newer version waits, no read is in
    /// flight (a slow read lands rather than being replaced) and the spacing
    /// since the last read has passed. Taking it clears the wait.
    fn take_due(&mut self, in_flight: bool, now: std::time::Instant) -> bool {
        let due = self.waiting
            && !in_flight
            && self
                .read_at
                .is_none_or(|at| now.saturating_duration_since(at) >= FOLLOW_SPACING);
        if due {
            self.waiting = false;
        }
        due
    }
}
fn row_version<'a>(view: &'a View, uid: &str) -> Option<&'a str> {
    view.rows
        .iter()
        .find(|row| row.uid == uid)
        .and_then(|row| row.resource_version.as_deref())
}

async fn next_list_change(list: &mut Option<LiveList>, throttled: bool) {
    if let Some(list) = list
        && !throttled
        && list.subscription.receiver.changed().await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

async fn run(shared: Arc<Shared>) {
    let mut config = None;
    let mut loading: Option<tokio::task::JoinHandle<_>> = None;
    let mut connection: Option<Connection> = None;
    let mut namespace_task: Option<tokio::task::JoinHandle<kithscope_kube::NamespaceResult>> = None;
    // The namespace choices failed for a reason a sign-in or reconnect can
    // fix (not RBAC): they load again as soon as a list reads again (after a
    // sign-in), else after a delay that grows to a minute.
    let mut namespace_retry: Option<NamespaceRetry> = None;
    let mut list_read = false;
    let mut live: [Option<LiveList>; 2] = [None, None];
    let mut lists = u64::MAX;
    let mut hidden = HiddenRows::new();
    let mut detail_task: Option<tokio::task::JoinHandle<_>> = None;
    let mut metrics_task: Option<tokio::task::JoinHandle<crate::overview_metrics::Read>> = None;
    let mut metrics_due = tokio::time::Instant::now();
    let mut generation = u64::MAX;
    let mut detail_generation = u64::MAX;
    let mut follow = DetailFollow::default();
    let mut projected_resources = None;
    let mut row_cache: Vec<CachedRows> = Vec::new();
    let mut view = View::default();
    let mut log_workers: Vec<LogWorker> = Vec::new();
    loop {
        let request = {
            let mut r = shared.request.lock().unwrap();
            let next = r.clone();
            for log in &mut r.logs {
                log.actions.clear();
            }
            next
        };
        if request.quit {
            shared.export.lock().unwrap().take();
            break;
        }
        if config != request.config {
            if let Some(task) = metrics_task.take() {
                task.abort();
            }
            if let Some(t) = loading.take() {
                t.abort();
            }
            if let Some(t) = detail_task.take() {
                t.abort();
            }
            if let Some(t) = namespace_task.take() {
                t.abort();
            }
            namespace_retry = None;
            list_read = false;
            connection = None;
            *shared.active_connection.lock().unwrap() = None;
            *shared.authentication.lock().unwrap() = None;
            live = [None, None];
            lists = u64::MAX;
            hidden = HiddenRows::new();
            projected_resources = None;
            row_cache.clear();
            config = request.config.clone();
            generation = u64::MAX;
            view = View {
                revision: view.revision,
                status: "Loading explicit connection…".into(),
                metrics: if config.is_some() {
                    crate::overview_metrics::Status::Loading
                } else {
                    crate::overview_metrics::Status::Disconnected
                },
                resources_loading: true,
                ..Default::default()
            };
            if let Some(c) = config.clone() {
                view.epoch = c.epoch;
                view.context = c.context.clone();
                view.generation = request.generation;
                let signed_in = shared
                    .signed_in
                    .lock()
                    .unwrap()
                    .take_if(|(epoch, _)| *epoch == c.epoch)
                    .map(|(_, signed_in)| signed_in);
                loading = Some(tokio::spawn(async move {
                    if let Some(signed_in) = signed_in {
                        return Ok(signed_in);
                    }
                    if c.path.to_string_lossy().starts_with("cloud:") {
                        return Err(kithscope_kube::Error {
                            kind: kithscope_kube::ErrorKind::Cancelled,
                            message: "The cloud session ended. Reconnect.".into(),
                            retry_after: None,
                        });
                    }
                    Connection::load_selected(
                        std::slice::from_ref(&c.path),
                        &c.context,
                        c.epoch,
                        c.trust.clone(),
                    )
                    .await
                }));
            }
            publish(&shared, &mut view);
        }
        if loading.as_ref().is_some_and(|t| t.is_finished()) {
            match loading.take().unwrap().await {
                Ok(Ok(kithscope_kube::auth::AuthenticatedConnection {
                    connection: conn,
                    authentication,
                })) => {
                    view.interactive_auth = authentication
                        .as_ref()
                        .is_some_and(|session| session.accepts_input());
                    *shared.authentication.lock().unwrap() =
                        authentication.map(|session| (conn.epoch, session));
                    view.context = conn.context.to_string();
                    view.endpoint = conn.endpoint.to_string();
                    view.connected = true;
                    let catalog = conn.clone();
                    namespace_task = Some(tokio::spawn(async move { catalog.namespaces(0).await }));
                    *shared.active_connection.lock().unwrap() = Some(conn.clone());
                    connection = Some(conn);
                }
                Ok(Err(e)) => {
                    view.metrics = crate::overview_metrics::Status::Failed;
                    view.resources_loading = false;
                    view.resource_state = Some(State::Stale(e.clone()));
                    view.status = e.message;
                }
                Err(_) => {
                    view.metrics = crate::overview_metrics::Status::Failed;
                    view.resources_loading = false;
                    view.status = "Connection task cancelled. Reconnect explicitly.".into();
                }
            }
            publish(&shared, &mut view);
        }
        if connection.is_none() && view.generation != request.generation {
            view.generation = request.generation;
            publish(&shared, &mut view);
        }
        if let Some(conn) = &connection {
            let mut changed = false;
            let hidden_kind = other_kind(request.kind);
            if generation != request.generation {
                if let Some(task) = metrics_task.take() {
                    task.abort();
                }
                view.metrics = crate::overview_metrics::Status::Loading;
                view.metric_summary = Default::default();
                view.pod_usage = Arc::default();
                metrics_due = tokio::time::Instant::now();
                if lists != request.lists {
                    // A new scope (or an explicit resubscribe) starts both
                    // lists again; drop the old ones first to free their watches.
                    live = [None, None];
                    for kind in [request.kind, hidden_kind] {
                        live[live_slot(kind)] = Some(live_list(
                            conn,
                            kind,
                            &request.namespaces,
                            request.generation,
                        ));
                    }
                    lists = request.lists;
                } else if live[live_slot(request.kind)].is_none() {
                    // Dropped over budget while hidden: back with its cached rows.
                    live[live_slot(request.kind)] = Some(live_list(
                        conn,
                        request.kind,
                        &request.namespaces,
                        request.generation,
                    ));
                }
                // Show the visible list's latest snapshot now, and count the
                // newly hidden one now rather than after its next change.
                for list in live.iter_mut().flatten() {
                    list.seen = u64::MAX;
                }
                hidden = HiddenRows::new();
                view.other_count = None;
                generation = request.generation;
                view.generation = generation;
                projected_resources = None;
                view.container_choices = Arc::default();
                view.readiness = Arc::default();
                view.deployment_replicas = Arc::default();
                view.rows = Arc::new(vec![]);
                view.targets = Arc::new(vec![]);
                restore_rows(&row_cache, request.kind, &request.namespaces, &mut view);
                view.status = "Loading resources…".into();
                view.resources_loading = true;
                view.resource_state = None;
                view.detail_uid = None;
                view.detail_text = Arc::from("");
                view.detail_overview = None;
                view.yaml = Arc::from("");
                view.events = Arc::from("");
                view.event_items = Arc::default();
                view.event_notice = Arc::from("");
                view.related = Arc::default();
                view.related_message = Arc::from("");
                view.containers.clear();
                changed = true;
            }
            if let Some(list) = live[live_slot(request.kind)].as_mut()
                && list.subscription.receiver.borrow().revision != list.seen
                && let Some(snapshot) = current_snapshot(list, conn, request.generation)
            {
                changed |= apply_resource_snapshot(
                    &mut view,
                    &mut projected_resources,
                    &snapshot,
                    request.kind,
                );
                // Any complete list: watched, or polled after a denied watch.
                if matches!(snapshot.state, State::Ready | State::Degraded(_)) {
                    remember_rows(&mut row_cache, request.kind, &request.namespaces, &view);
                }
                if let Some(target) = &request.detail {
                    follow.observe(&target.uid, row_version(&view, &target.uid));
                }
            }
            if let Some(list) = live[live_slot(hidden_kind)].as_mut() {
                let listed = !list.subscription.receiver.borrow().objects.is_empty();
                let dropping = listed && conn.retained_objects() > retained_budget(config.as_ref());
                // Before dropping it, keep its latest complete rows for the
                // next switch.
                if list.subscription.receiver.borrow().revision != list.seen
                    && (dropping || tokio::time::Instant::now() >= hidden.due)
                    && let Some(snapshot) = current_snapshot(list, conn, request.generation)
                {
                    let count =
                        hidden.update(&snapshot, hidden_kind, &request.namespaces, &mut row_cache);
                    if view.other_count != count {
                        view.other_count = count;
                        changed = true;
                    }
                }
                if dropping {
                    live[live_slot(hidden_kind)] = None;
                    hidden = HiddenRows::new();
                    if view.other_count.take().is_some() {
                        changed = true;
                    }
                }
            }
            if changed {
                publish(&shared, &mut view);
            }
            if metrics_task.is_none() && tokio::time::Instant::now() >= metrics_due {
                metrics_task = Some(tokio::spawn(crate::overview_metrics::read(
                    conn.clone(),
                    request.namespaces.clone(),
                    request.generation,
                    request.kind == Kind::Deployments,
                )));
            }
            if detail_generation != request.detail_generation {
                if let Some(task) = detail_task.take() {
                    task.abort();
                }
                detail_generation = request.detail_generation;
                // Another resource starts blank; the same one (a refresh after a
                // write, a new list generation) keeps its values until the new
                // read lands, so a refresh never flickers.
                let uid = request.detail.as_ref().map(|t| t.uid.clone());
                if view.detail_uid != uid {
                    view.detail_uid = uid;
                    set_detail_message(&mut view, "Loading details…");
                    view.containers.clear();
                }
                if let Some(target) = request.detail.clone() {
                    follow.reading(
                        &target.uid,
                        row_version(&view, &target.uid),
                        std::time::Instant::now(),
                    );
                    let conn = conn.clone();
                    let serial = detail_generation;
                    detail_task = Some(tokio::spawn(async move {
                        (serial, target.clone(), inspect(conn, target).await)
                    }));
                }
                publish(&shared, &mut view);
            }
            // The inspected row moved to a newer version: read the same target
            // again through the request, so an older read is rejected.
            if follow.take_due(detail_task.is_some(), std::time::Instant::now()) {
                let mut r = shared.request.lock().unwrap();
                if !r.quit && r.detail.as_ref().is_some_and(|t| t.uid == follow.uid) {
                    r.detail_generation += 1;
                    drop(r);
                    shared.wake.notify_one();
                }
            }
        }
        if metrics_task.as_ref().is_some_and(|task| task.is_finished()) {
            match metrics_task.take().unwrap().await {
                Ok((stamp, status, summary, usage)) => finish_metrics(
                    &shared,
                    &mut view,
                    &stamp,
                    status,
                    summary,
                    usage,
                    request.kind,
                ),
                Err(_) => {
                    view.metrics = crate::overview_metrics::Status::Failed;
                    publish(&shared, &mut view);
                }
            }
            // metrics-server resolves about every 15s; lists follow it.
            metrics_due = tokio::time::Instant::now() + Duration::from_secs(15);
        }
        let reads = matches!(view.resource_state, Some(State::Ready | State::Degraded(_)));
        let read_again = reads && !list_read;
        list_read = reads;
        if namespace_task.is_none()
            && reads
            && namespace_retry
                .as_ref()
                .is_some_and(|r| read_again || tokio::time::Instant::now() >= r.due)
            && let Some(conn) = &connection
        {
            let catalog = conn.clone();
            namespace_task = Some(tokio::spawn(async move { catalog.namespaces(0).await }));
        }
        if namespace_task.as_ref().is_some_and(|t| t.is_finished())
            && let Ok(catalog) = namespace_task.take().unwrap().await
            && connection
                .as_ref()
                .is_some_and(|c| c.id == catalog.stamp.connection && c.epoch == catalog.stamp.epoch)
        {
            namespace_retry = catalog
                .error
                .as_ref()
                .and_then(|e| NamespaceRetry::after(namespace_retry.as_ref(), e));
            // A failed reload keeps the names already known.
            if catalog.error.is_none() || view.namespaces.is_empty() {
                view.namespaces = catalog.names;
            }
            view.namespace_error = catalog.error.map(|e| e.message).unwrap_or_default();
            publish(&shared, &mut view);
        }
        if detail_task.as_ref().is_some_and(|t| t.is_finished())
            && let Ok((serial, target, result)) = detail_task.take().unwrap().await
        {
            finish_detail(&shared, &mut view, serial, &target, result);
        }
        let selected = request
            .selected_log
            .filter(|id| request.logs.iter().any(|log| log.id == *id));
        finish_export(
            &shared,
            selected
                .and_then(|id| log_workers.iter().find(|worker| worker.id == id))
                .map(|worker| {
                    (
                        worker.id,
                        worker.generation,
                        worker.workload.as_ref().map(|w| w.origin.kind.clone()),
                    )
                }),
        );
        // Closed and evicted sessions end here: dropping their streams cancels them.
        let open = |id: u64| request.logs.iter().any(|log| log.id == id);
        log_workers.retain(|worker| open(worker.id));
        shared.log.lock().unwrap().retain(|(id, _)| open(*id));
        shared.log_view.lock().unwrap().retain(|(id, _)| open(*id));
        for log in &request.logs {
            let index = match log_workers.iter().position(|worker| worker.id == log.id) {
                Some(index) => index,
                None => {
                    log_workers.push(LogWorker::new(log.id));
                    log_workers.len() - 1
                }
            };
            let worker = &mut log_workers[index];
            if worker.generation != log.generation {
                worker.start(&shared, log, connection.as_ref());
            }
            // A finished read of the workload's Pods, outside the session lock.
            // One started for an earlier generation or session is rejected.
            let resolution = match worker.workload.as_mut() {
                Some(state) => state.take_resolution(worker.generation).await,
                None => None,
            };
            worker.poll(&shared, log, resolution, selected == Some(log.id));
        }
        // While streams or short-lived tasks need servicing, retain their bounded
        // poll cadence. A quiet workspace waits for the actual list or user event.
        let now = tokio::time::Instant::now();
        let pending = loading.is_some()
            || namespace_task.is_some()
            || metrics_task.is_some()
            || detail_task.is_some()
            || follow.waiting
            || !request.logs.is_empty();
        let mut delay = if pending {
            Duration::from_millis(25)
        } else if connection.is_some() {
            metrics_due.saturating_duration_since(now)
        } else {
            Duration::from_secs(60)
        };
        if let Some(retry) = &namespace_retry
            && reads
            && namespace_task.is_none()
        {
            delay = delay.min(retry.due.saturating_duration_since(now));
        }
        let hidden_slot = live_slot(other_kind(request.kind));
        let hidden_pending = live[hidden_slot]
            .as_ref()
            .is_some_and(|list| list.subscription.receiver.borrow().revision != list.seen);
        if hidden_pending {
            delay = delay.min(hidden.due.saturating_duration_since(now));
        }
        let [pods, deployments] = &mut live;
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = shared.wake.notified() => {}
            _ = next_list_change(pods, hidden_pending && hidden_slot == 0) => {}
            _ = next_list_change(deployments, hidden_pending && hidden_slot == 1) => {}
        }
    }
    if let Some(t) = loading {
        t.abort();
    }
    if let Some(t) = detail_task {
        t.abort();
    }
    if let Some(t) = namespace_task {
        t.abort();
    }
    if let Some(task) = metrics_task {
        task.abort();
    }
    drop(live);
}
/// The worker's side of one log session: its streams, the connection it
/// started on and, for a workload, its Pods.
struct LogWorker {
    id: u64,
    generation: u64,
    /// The session generation the current streams were started for. Stop
    /// and Resume move the session on, so anything still queued for earlier
    /// streams is refused.
    streaming: u64,
    /// This generation's streams could start (an original connection and
    /// valid sources): only such a session resumes.
    started: bool,
    connection: Option<Connection>,
    streams: Vec<(LogTarget, LogStream, StreamState)>,
    /// A workload session's Pods; kept across its own generations (container,
    /// instance, time window).
    workload: Option<crate::workload_logs::Workload>,
    /// A single-Pod session's restarts, skipped lines and markers (a
    /// workload keeps its own with its Pods).
    restarts: Restarts,
    /// A control, start or resolution changed the page: published on the
    /// next poll. Only the shown session formats a page; the others keep
    /// ingesting.
    dirty: bool,
    /// Stream input arrived since the page was last published. Busy streams
    /// publish at most every `LINE_PAGE_INTERVAL`, so the reader lays out a
    /// handful of pages a second instead of one per poll.
    lines_pending: bool,
    published: Option<std::time::Instant>,
}
/// The shortest time between pages published for arriving lines alone.
const LINE_PAGE_INTERVAL: Duration = Duration::from_millis(200);
impl LogWorker {
    fn new(id: u64) -> Self {
        Self {
            id,
            generation: u64::MAX,
            streaming: u64::MAX,
            started: false,
            connection: None,
            streams: Vec::new(),
            workload: None,
            restarts: Restarts::default(),
            dirty: true,
            lines_pending: false,
            published: None,
        }
    }
    fn store(&self, shared: &Shared, session: Session) {
        let mut sessions = shared.log.lock().unwrap();
        match sessions.iter_mut().find(|(id, _)| *id == self.id) {
            Some((_, current)) => *current = session,
            None => sessions.push((self.id, session)),
        }
    }
    /// A new session, or a new generation of this one (container, instance
    /// or time window): a fresh buffer on the original connection.
    fn start(&mut self, shared: &Shared, log: &LogRequest, current: Option<&Connection>) {
        self.dirty = true;
        self.streams.clear();
        self.generation = log.generation;
        self.streaming = log.generation;
        self.started = false;
        self.restarts = Restarts::default();
        shared
            .log_view
            .lock()
            .unwrap()
            .retain(|(id, _)| *id != self.id);
        if !log.workload.as_ref().is_some_and(|next| {
            self.workload
                .as_ref()
                .is_some_and(|current| current.same_origin(&next.origin))
        }) {
            self.workload = log
                .workload
                .as_ref()
                .map(|next| crate::workload_logs::Workload::new(next.origin.clone()));
        }
        if let (Some(next), Some(state)) = (&log.workload, self.workload.as_mut()) {
            state.restart(next.container.clone());
            let mut session = Session::new_workload(state.identity(next.previous), self.generation);
            session.follow = matches!(log.window, LogWindow::Live);
            let stamp = &next.origin.stamp;
            if let Some(conn) = log
                .connection
                .as_ref()
                .or(current)
                .filter(|c| c.id == stamp.connection && c.epoch == stamp.epoch)
            {
                self.connection = Some(conn.clone());
            }
            if let Some(conn) = self
                .connection
                .as_ref()
                .filter(|c| c.id == stamp.connection && c.epoch == stamp.epoch)
            {
                // Known Pods stream at once; a fresh read follows.
                state.reconcile(&mut session, &mut self.streams, conn, &log.window);
                self.started = true;
            } else {
                session.state = StreamState::Error(
                    "Original connection is unavailable. Open a new session explicitly.".into(),
                );
            }
            self.store(shared, session);
        }
        if let Some((target, container, previous)) = &log.log {
            let containers = container.split(',').collect::<Vec<_>>();
            let identity = LogTarget {
                connection: target.stamp.connection.to_string(),
                epoch: target.stamp.epoch,
                namespace: target.namespace.clone(),
                pod: target.name.clone(),
                uid: target.uid.clone(),
                container: containers.first().copied().unwrap_or(container).to_owned(),
                previous: *previous,
            };
            let sources = containers
                .iter()
                .map(|container| LogTarget {
                    container: (*container).to_owned(),
                    ..identity.clone()
                })
                .collect::<Vec<_>>();
            let mut session = Session::new(identity, self.generation);
            session.follow = matches!(log.window, LogWindow::Live);
            if let Err(error) = session.configure_sources(sources) {
                session.state = StreamState::Error(error);
            }
            if let Some(conn) = log
                .connection
                .as_ref()
                .or(current)
                .filter(|c| c.id == target.stamp.connection && c.epoch == target.stamp.epoch)
            {
                self.connection = Some(conn.clone());
            }
            if self
                .connection
                .as_ref()
                .is_some_and(|c| c.id == target.stamp.connection && c.epoch == target.stamp.epoch)
            {
                if !matches!(session.state, StreamState::Error(_)) {
                    self.started = self.start_pod_streams(&session, log);
                }
            } else {
                session.state = StreamState::Error(
                    "Original connection is unavailable. Open a new session explicitly.".into(),
                );
            }
            self.store(shared, session);
        }
    }
    /// Starts a stream for each source of a single-Pod session that has
    /// none, on the original connection and Pod UID. A stream that continues
    /// kept lines skips them and follows from the newest one's time. Returns
    /// whether one started.
    fn start_pod_streams(&mut self, session: &Session, log: &LogRequest) -> bool {
        let Some((target, _, previous)) = &log.log else {
            return false;
        };
        let Some(conn) = self
            .connection
            .as_ref()
            .filter(|c| c.id == target.stamp.connection && c.epoch == target.stamp.epoch)
        else {
            return false;
        };
        let several = session.sources().len() > 1;
        let mut started = false;
        for (index, source) in session.sources().iter().enumerate() {
            if self.streams.iter().any(|(current, _, _)| current == source) {
                continue;
            }
            let name = if several {
                source_label(source)
            } else {
                source.pod.clone()
            };
            let window = self.restarts.begin(
                session,
                index,
                &log.window,
                &name,
                session.source_tint(index),
            );
            let stream =
                conn.logs_with_window(target.clone(), source.container.clone(), *previous, window);
            self.streams
                .push((source.clone(), stream, StreamState::Connecting));
            started = true;
        }
        self.restarts.resumed();
        started
    }
    /// Whether the session can continue in place: a stopped, ended or failed
    /// live session of the current instance whose original connection is
    /// still held, and (a single Pod) that has not finished or gone.
    fn resumable(&self, session: &Session, log: &LogRequest) -> bool {
        let stamp = match (&self.workload, &log.log) {
            (Some(workload), _) => &workload.origin.stamp,
            (None, Some((target, _, _))) => &target.stamp,
            (None, None) => return false,
        };
        self.started
            && session.finished()
            && matches!(log.window, LogWindow::Live)
            && !session.target().previous
            && self
                .connection
                .as_ref()
                .is_some_and(|c| c.id == stamp.connection && c.epoch == stamp.epoch)
            && (self.workload.is_some() || !self.restarts.settled_all(session.sources()))
    }
    /// Continues the session in place: its buffer, search, follow and tab
    /// stay; its streams start again after the lines kept, under a new
    /// generation that refuses anything the earlier streams still queued.
    fn resume(&mut self, session: &mut Session, log: &LogRequest) {
        if !self.resumable(session, log) {
            return;
        }
        let Some(generation) = session.resume() else {
            return;
        };
        // Dropping the earlier streams cancels them with their queues.
        self.streams.clear();
        self.streaming = generation;
        match self.workload.as_mut() {
            // The checked Pods start again in `reconcile` once read.
            Some(state) => state.restarts.resume(),
            None => {
                self.restarts.resume();
                self.start_pod_streams(session, log);
            }
        }
    }
    /// Applies this generation's controls, ingests a bounded batch and, when
    /// shown, publishes the page.
    fn poll(
        &mut self,
        shared: &Shared,
        log: &LogRequest,
        resolution: Option<
            Result<Vec<kithscope_kube::sessions::WorkloadPod>, kithscope_kube::Error>,
        >,
        shown: bool,
    ) {
        let mut guard = shared.log.lock().unwrap();
        let Some((_, session)) = guard.iter_mut().find(|(id, _)| *id == self.id) else {
            return;
        };
        {
            for (generation, action) in &log.actions {
                if *generation != self.generation {
                    continue;
                }
                self.dirty = true;
                if matches!(action, LogAction::Resume) {
                    self.resume(session, log);
                    continue;
                }
                match (action, self.workload.as_mut()) {
                    (LogAction::WorkloadPod { uid, checked }, Some(state)) => {
                        state.set_checked(uid, *checked);
                    }
                    (LogAction::OnlyPod(uid), Some(state)) => {
                        state.set_only(uid.clone());
                    }
                    (LogAction::FollowPods(follow), Some(state)) => {
                        state.set_follow(*follow);
                    }
                    (
                        LogAction::WorkloadPod { .. }
                        | LogAction::OnlyPod(_)
                        | LogAction::FollowPods(_),
                        None,
                    ) => {}
                    _ => apply_log_action(session, action),
                }
            }
            if matches!(session.state, StreamState::Stopped) {
                self.streams.clear();
            } else if let Some(state) = self.workload.as_mut()
                && session.generation() == self.streaming
                && let Some(conn) = self.connection.as_ref().filter(|c| {
                    c.id == state.origin.stamp.connection && c.epoch == state.origin.stamp.epoch
                })
            {
                if let Some(result) = resolution {
                    state.apply(result);
                    self.dirty = true;
                }
                let live = matches!(log.window, LogWindow::Live) && !session.target().previous;
                state.poll_resolve(conn, self.generation, live);
                if state.reconcile(session, &mut self.streams, conn, &log.window) {
                    self.dirty = true;
                }
                // Resumed with no checked Pod present (on the first read
                // after the Resume, when none had landed): nothing streams.
                // It ends again (still resumable); a Pod that joins later
                // streams with a plain start.
                if state.finish_resume(!self.streams.is_empty()) {
                    session.state = StreamState::Ended;
                }
            }
            let restarts = match self.workload.as_mut() {
                Some(state) => &mut state.restarts,
                None => &mut self.restarts,
            };
            let stream_budget = 128 / self.streams.len().max(1);
            for (source, stream, state) in &mut self.streams {
                // Selected streams share one per-tick budget of 128 messages.
                for _ in 0..stream_budget {
                    let message = match stream.receiver.try_recv() {
                        Ok(message) => message,
                        Err(_) => break,
                    };
                    match &message {
                        LogMessage::Line { text, .. } => {
                            if restarts.already_retained(source, text) {
                                continue;
                            }
                            restarts.line_arrived(source, text);
                        }
                        // A Pod that finished, was deleted or was replaced is
                        // not followed again; its session never retargets.
                        LogMessage::Finished => restarts.settle(source),
                        // Its container will not run again; Resume may still
                        // follow it.
                        LogMessage::Exited => restarts.exited(source),
                        LogMessage::Error(error)
                            if matches!(error.kind, ErrorKind::Replaced | ErrorKind::NotFound) =>
                        {
                            restarts.settle(source)
                        }
                        _ => {}
                    }
                    self.lines_pending = true;
                    ingest_log_message(
                        session,
                        source,
                        self.streaming,
                        &log.window,
                        state,
                        message,
                    );
                }
            }
            // A present Pod's stream that ended on its own (a container
            // restart) starts again after a bounded backoff, unless its
            // container will not run again or it keeps failing.
            if session.generation() == self.streaming
                && !matches!(session.state, StreamState::Stopped)
            {
                let live = matches!(log.window, LogWindow::Live) && !session.target().previous;
                let retired = match self.workload.as_mut() {
                    // `reconcile` starts the Pod again on the next poll.
                    Some(state) => state.retire_ended(&mut self.streams, live),
                    None => {
                        self.restarts
                            .retire_ended(&mut self.streams, live, |_| true)
                            && self.start_pod_streams(session, log)
                    }
                };
                self.dirty |= retired;
            }
            // Streams waiting to start again keep the session going.
            let restarts = match self.workload.as_ref() {
                Some(state) => &state.restarts,
                None => &self.restarts,
            };
            if !self.streams.is_empty()
                && self.streams.iter().all(|(source, _, state)| {
                    matches!(state, StreamState::Ended | StreamState::Error(_))
                        && !restarts.waiting(source)
                })
            {
                session.state = self
                    .streams
                    .iter()
                    .find_map(|(_, _, state)| {
                        if let StreamState::Error(error) = state {
                            Some(StreamState::Error(error.clone()))
                        } else {
                            None
                        }
                    })
                    .unwrap_or(StreamState::Ended);
            }
            // Continue polling/cancellation and unrelated view work while quiet,
            // but scan/format the retained buffer only after an owned input.
            let lines_due = self.lines_pending
                && self
                    .published
                    .is_none_or(|at| at.elapsed() >= LINE_PAGE_INTERVAL);
            if (self.dirty || lines_due) && shown {
                self.dirty = false;
                self.lines_pending = false;
                self.published = Some(std::time::Instant::now());
                let page = log_page(session, None);
                let target = session.target();
                let mut state: String = match &session.state {
                    StreamState::Connecting => "Connecting".into(),
                    StreamState::Streaming if !matches!(log.window, LogWindow::Live) => {
                        "Loading history".into()
                    }
                    StreamState::Streaming => "Streaming".into(),
                    StreamState::Ended if !matches!(log.window, LogWindow::Live) => {
                        "History loaded".into()
                    }
                    StreamState::Ended => "End of available stream".into(),
                    StreamState::Stopped => "Stopped · retained buffer".into(),
                    StreamState::Error(e) => format!("Error · {e}"),
                };
                let failed_sources = self
                    .streams
                    .iter()
                    .filter(|(_, _, state)| matches!(state, StreamState::Error(_)))
                    .count();
                if failed_sources > 0 && self.streams.len() > 1 {
                    state.push_str(&format!(
                        " · {failed_sources}/{} sources unavailable",
                        self.streams.len()
                    ));
                }
                let workload_view = self.workload.as_ref().map(|w| w.view());
                if let Some(w) = &workload_view {
                    let pods = |n: usize| if n == 1 { "Pod" } else { "Pods" };
                    if w.only.is_some() {
                        state.push_str(&format!(" · 1 of {} {}", w.streamed, pods(w.streamed)));
                    } else if w.resolved {
                        state.push_str(&format!(" · {} {}", w.streamed, pods(w.streamed)));
                    }
                }
                if session.anchor_evicted {
                    state.push_str(" · paused anchor was evicted");
                }
                let markers = match &self.workload {
                    Some(w) => w.place_markers(
                        &page.times,
                        page.previous,
                        page.text.len(),
                        page.has_older,
                        page.has_newer,
                    ),
                    None => self.restarts.place_markers(
                        None,
                        &page.times,
                        page.previous,
                        page.text.len(),
                        page.has_older,
                        page.has_newer,
                    ),
                };
                let stoppable = matches!(
                    session.state,
                    StreamState::Connecting | StreamState::Streaming
                );
                let resumable = self.resumable(session, log);
                let next = LogView {
                    generation: self.generation,
                    text: page.text,
                    record_starts: page.record_starts,
                    first_id: page.first_id,
                    last_id: page.last_id,
                    has_older: page.has_older,
                    has_newer: page.has_newer,
                    status: state,
                    context: format!(
                        "{} / {} / {}{} / {} · {}",
                        self.connection
                            .as_ref()
                            .map_or("original connection", |c| c.context.as_ref()),
                        target.namespace,
                        workload_view
                            .as_ref()
                            .map(|w| format!("{} ", w.kind))
                            .unwrap_or_default(),
                        target.pod,
                        if session.is_workload() {
                            target.container.clone()
                        } else if session.sources().len() > 1 {
                            format!("{} containers", session.sources().len())
                        } else {
                            target.container.clone()
                        },
                        if target.previous {
                            "previous"
                        } else {
                            "current"
                        }
                    ),
                    lines: session.buffer.lines.len(),
                    bytes: session.buffer.bytes,
                    evicted: session.buffer.evicted,
                    truncated: session.buffer.truncated,
                    unread: session.unread,
                    highlights: page.highlights,
                    indents: page.indents,
                    search_error: session.search_error.clone().unwrap_or_default(),
                    ordering: page.ordering,
                    sources: session.sources().iter().map(source_label).collect(),
                    search_mode: session.search_mode(),
                    severity: session.severity_filter(),
                    display_options: session.display_options,
                    window: log.window.clone(),
                    timeline: session.timeline(),
                    navigation_notice: session.navigation_notice.clone().unwrap_or_default(),
                    history_limited: session.history_limited,
                    workload: workload_view,
                    pod_lanes: page
                        .lanes
                        .into_iter()
                        .map(|(range, source)| PodLane {
                            range,
                            tint: session.source_tint(source),
                            uid: session.sources()[source].uid.clone(),
                        })
                        .collect(),
                    markers,
                    stoppable,
                    resumable,
                };
                let mut published = shared.log_view.lock().unwrap();
                match published.iter_mut().find(|(id, _)| *id == self.id) {
                    Some((_, view)) if **view == next => {}
                    Some((_, view)) => *view = Arc::new(next),
                    None => published.push((self.id, Arc::new(next))),
                }
            }
        }
    }
}
/// One ingestion path for every selected immutable source, with explicit late-result guards.
fn ingest_log_message(
    session: &mut Session,
    source: &LogTarget,
    generation: u64,
    window: &LogWindow,
    state: &mut StreamState,
    message: LogMessage,
) -> bool {
    if session.generation() != generation
        || !session.sources().contains(source)
        || matches!(
            session.state,
            StreamState::Stopped | StreamState::Ended | StreamState::Error(_)
        )
    {
        return false;
    }
    match message {
        LogMessage::Connected => {
            *state = StreamState::Streaming;
            session.state = StreamState::Streaming;
        }
        LogMessage::Line { text, truncated } => {
            if !session.ingest(source, generation, text) {
                return false;
            }
            // A finite snapshot is requested history, not newly arriving live
            // output while paused. Its records must not inflate the unread badge.
            if !matches!(window, LogWindow::Live) || source.previous {
                session.unread = 0;
            }
            *state = StreamState::Streaming;
            if truncated {
                session.buffer.truncated += 1;
            }
        }
        LogMessage::End => *state = StreamState::Ended,
        LogMessage::HistoryLimit => session.history_limited = true,
        LogMessage::Finished | LogMessage::Exited => {}
        LogMessage::Error(error) => *state = StreamState::Error(error.message),
    }
    true
}

const LOG_PAGE_BYTES: usize = 32 * 1024;
const LOG_PAGE_LINES: usize = 100;
struct LogPage {
    text: String,
    highlights: Vec<HighlightSpan>,
    indents: Vec<[usize; 3]>,
    record_starts: Vec<(u64, u32)>,
    ordering: String,
    first_id: Option<u64>,
    last_id: Option<u64>,
    has_older: bool,
    has_newer: bool,
    /// Workload pages: each line's Pod lane range and its source index.
    lanes: Vec<(std::ops::Range<usize>, usize)>,
    /// Each line's start and timestamp, for markers.
    times: Vec<(usize, Option<kithscope_core::log_session::LogInstant>)>,
    /// The timestamp of the line just before this page.
    previous: Option<kithscope_core::log_session::LogInstant>,
}
/// A workload line's Pod lane: the short name, padded to the session's
/// widest, between the timestamp and the level. Spans after it move right.
fn insert_pod_lane(
    rendered: &mut kithscope_core::log_format::FormattedLine,
    short: &str,
    width: usize,
) -> std::ops::Range<usize> {
    let mut at = rendered
        .spans
        .iter()
        .find(|span| span.range.start == 0 && span.kind == HighlightKind::Timestamp)
        .map_or(0, |span| span.range.end);
    while rendered.text[at..].starts_with(' ') {
        at += 1;
    }
    let pad = width.saturating_sub(short.chars().count());
    let lane = format!("{short}{}  ", " ".repeat(pad));
    rendered.text.insert_str(at, &lane);
    for span in &mut rendered.spans {
        if span.range.start >= at {
            span.range = span.range.start + lane.len()..span.range.end + lane.len();
        }
    }
    if rendered.message_offset >= at {
        rendered.message_offset += lane.len();
    }
    at..at + short.len()
}
/// A Pod's short name for its lane, bounded to twelve characters.
fn lane_name(pod: &str) -> String {
    let short = crate::workload_logs::short_name(pod);
    if short.chars().count() > 12 {
        let mut kept: String = short.chars().take(11).collect();
        kept.push('…');
        kept
    } else {
        short.to_owned()
    }
}
/// `before` fills the page immediately preceding that displayed first ID.
/// Follow fills backward from the newest match; paused pages fill forward
/// from their stable first ID. Neither navigation assumes 100 visible IDs.
fn log_page(session: &Session, before: Option<u64>) -> LogPage {
    let matching: Vec<_> = session
        .buffer
        .lines
        .iter()
        .filter(|(id, line)| session.matches_record(*id, line))
        .collect();
    let reverse = before.is_some() || session.follow;
    let boundary = if let Some(before) = before {
        matching.partition_point(|(id, _)| *id < before)
    } else if session.follow {
        matching.len()
    } else {
        matching.partition_point(|(id, _)| *id < session.anchor.unwrap_or(0))
    };
    let candidates: Box<dyn Iterator<Item = usize>> = if reverse {
        Box::new((0..boundary).rev())
    } else {
        Box::new(boundary..matching.len())
    };
    let workload = session.is_workload();
    let aggregate = session.sources().len() > 1 || workload;
    // Structured workload pages carry a Pod lane; Raw adds nothing.
    let lanes = workload && session.display_options.structured;
    let lane_width = session
        .sources()
        .iter()
        .map(|source| lane_name(&source.pod).chars().count())
        .max()
        .unwrap_or(1);
    let mut chosen = Vec::new();
    let mut bytes = 0;
    let budget = LOG_PAGE_BYTES;
    for index in candidates {
        let (id, line) = matching[index];
        let mut rendered = format_line(line, &session.display_options);
        if rendered.truncated {
            rendered.text.push_str(" [format limited; raw retained]");
        }
        let source = session.source_index(*id);
        let lane = lanes.then(|| {
            insert_pod_lane(
                &mut rendered,
                &lane_name(&session.sources()[source].pod),
                lane_width,
            )
        });
        let label = if aggregate && !workload {
            format!(
                "[{}] ",
                source_label(&session.sources()[session.source_index(*id)])
            )
        } else {
            String::new()
        };
        let size = if session.display_options.structured {
            0
        } else {
            format!("{id:>6}  ").len()
        } + label.len()
            + rendered.text.len()
            + 1;
        if chosen.is_empty() && size > budget {
            chosen.push((index, rendered, label, lane));
            bytes = budget;
            break;
        }
        if chosen.len() >= LOG_PAGE_LINES || bytes + size > budget {
            break;
        }
        chosen.push((index, rendered, label, lane));
        bytes += size;
    }
    if reverse {
        chosen.reverse();
    }
    let first = chosen.first().map(|(index, _, _, _)| *index);
    let last = chosen.last().map(|(index, _, _, _)| *index);
    let has_older = first.is_some_and(|index| index > 0);
    let has_newer = last.is_some_and(|index| index + 1 < matching.len());
    let previous = has_older
        .then(|| first.and_then(|index| parse_line(&matching[index - 1].1).timestamp))
        .flatten()
        .map(|stamp| kithscope_core::log_session::LogInstant::from(&stamp));
    let known_timestamps = aggregate
        && chosen
            .iter()
            .all(|(index, _, _, _)| parse_line(&matching[*index].1).timestamp.is_some());
    if known_timestamps {
        chosen.sort_by_key(|(index, _, _, _)| {
            let timestamp = parse_line(&matching[*index].1).timestamp.unwrap();
            (timestamp.unix_seconds, timestamp.nanos, matching[*index].0)
        });
    }
    let mut text = String::with_capacity(bytes);
    let mut highlights = Vec::new();
    let mut indents = Vec::new();
    let mut lane_ranges = Vec::new();
    let mut times = Vec::new();
    let mut record_starts = Vec::with_capacity(chosen.len());
    let mut units = 0;
    for (index, rendered, label, lane) in &chosen {
        let (id, raw) = matching[*index];
        let prefix = if session.display_options.structured {
            String::new()
        } else {
            format!("{id:>6}  ")
        };
        let start = text.len();
        record_starts.push((*id, units));
        times.push((
            start,
            parse_line(raw)
                .timestamp
                .map(|stamp| kithscope_core::log_session::LogInstant::from(&stamp)),
        ));
        text.push_str(&prefix);
        highlights.push(HighlightSpan {
            range: start..text.len(),
            kind: parse_line(raw)
                .severity
                .map_or(HighlightKind::Timestamp, HighlightKind::Severity),
        });
        if !label.is_empty() {
            let start = text.len();
            text.push_str(label);
            highlights.push(HighlightSpan {
                range: start..text.len(),
                kind: HighlightKind::Source,
            });
        }
        let offset = text.len();
        let body = &rendered.text;
        let end = if text.len() + body.len() + 1 > budget {
            const CLIPPED: &str = " [line clipped for display]";
            let end =
                body.floor_char_boundary(budget.saturating_sub(text.len() + CLIPPED.len() + 1));
            text.push_str(&body[..end]);
            text.push_str(CLIPPED);
            end
        } else {
            text.push_str(body);
            body.len()
        };
        if let Some(lane) = lane.clone().filter(|lane| lane.end <= end) {
            lane_ranges.push((
                lane.start + offset..lane.end + offset,
                session.source_index(*id),
            ));
        }
        highlights.extend(
            rendered
                .spans
                .iter()
                .filter(|span| span.range.end <= end)
                .take(4096usize.saturating_sub(highlights.len()))
                .map(|span| HighlightSpan {
                    range: span.range.start + offset..span.range.end + offset,
                    kind: span.kind,
                }),
        );
        highlights.extend(
            session
                .search_matcher()
                .spans(&body[..end])
                .into_iter()
                .take(4096usize.saturating_sub(highlights.len()))
                .map(|range| HighlightSpan {
                    range: range.start + offset..range.end + offset,
                    kind: HighlightKind::Search,
                }),
        );
        indents.push([
            start,
            text.len(),
            (offset - start) + rendered.message_offset.min(end),
        ]);
        text.push('\n');
        units += text[start..].encode_utf16().count() as u32;
    }
    // Display text and native attribute work are both bounded independently.
    highlights.truncate(4096);
    LogPage {
        text,
        highlights,
        indents,
        record_starts,
        ordering: if known_timestamps {
            "Timestamp order within this retained page; later arrivals may be older"
        } else if aggregate {
            "Arrival order; some lines have no recognized timestamp"
        } else {
            "Retained stream order"
        }
        .into(),
        first_id: first.map(|i| matching[i].0),
        last_id: last.map(|i| matching[i].0),
        has_older,
        has_newer,
        lanes: lane_ranges,
        times,
        previous,
    }
}
fn apply_log_action(session: &mut Session, action: &LogAction) {
    match action {
        LogAction::JumpToTime(stamp) => {
            let visible_first = log_page(session, None).first_id;
            let was_following = session.follow;
            session.navigation_notice = if session.jump_to_time(stamp).is_none() {
                if was_following {
                    session.anchor = visible_first;
                }
                session.pause_follow();
                Some("No matching loaded logs at or after this time. Load history from the Time menu, or change the filters.".into())
            } else {
                None
            };
        }
        LogAction::Context => {
            let first = log_page(session, None).first_id;
            session
                .set_search_options("", SearchMode::Literal, SeverityFilter::All)
                .expect("empty literal filter");
            session.pause_follow();
            session.anchor = first.map(|id| id.saturating_sub(10));
            session.selection = None;
            session.navigation_notice = None;
        }
        LogAction::Stop => session.stop(),
        LogAction::Display(options) => session.display_options = *options,
        LogAction::SearchOptions {
            query,
            mode,
            severity,
        } => {
            let changed = session.search() != kithscope_core::log_session::bounded_query(query)
                || session.search_mode() != *mode
                || session.severity_filter() != *severity;
            if session.set_search_options(query, *mode, *severity).is_ok() && changed {
                session.selection = None;
                session.navigation_notice = None;
                if !session.follow {
                    session.anchor = session
                        .buffer
                        .lines
                        .iter()
                        .find(|(id, line)| session.matches_record(*id, line))
                        .map(|(id, _)| *id);
                    session.anchor_evicted = false;
                }
            }
        }
        #[cfg(test)]
        LogAction::Search(query) => {
            let changed = session.search() != query;
            session.set_search(query);
            session.selection = None;
            if changed && !session.follow {
                session.anchor = session
                    .buffer
                    .lines
                    .iter()
                    .find(|(id, line)| session.matches_record(*id, line))
                    .map(|(id, _)| *id);
                session.anchor_evicted = false;
            }
        }
        LogAction::Follow(true) => {
            session.navigation_notice = None;
            session.selection = None;
            session.jump_to_latest();
        }
        LogAction::Follow(false) => {
            if session.follow {
                session.anchor = log_page(session, None).first_id;
            }
            session.pause_follow();
        }
        // The worker applies these with its streams and Pods.
        LogAction::Resume
        | LogAction::WorkloadPod { .. }
        | LogAction::OnlyPod(_)
        | LogAction::FollowPods(_) => {}
        LogAction::Older | LogAction::Newer => {
            let current = log_page(session, None);
            let next = if matches!(action, LogAction::Older) {
                if current.has_older {
                    log_page(session, current.first_id).first_id
                } else {
                    current.first_id
                }
            } else if current.has_newer {
                current.last_id.and_then(|last| {
                    session
                        .buffer
                        .lines
                        .iter()
                        .find(|(id, line)| *id > last && session.matches_record(*id, line))
                        .map(|(id, _)| *id)
                })
            } else {
                current.first_id
            };
            session.pause_follow();
            session.selection = None;
            session.anchor = next;
            session.anchor_evicted = false;
        }
    }
}
#[derive(Clone, PartialEq)]
pub(crate) struct Inspection {
    pub text: String,
    pub yaml: String,
    pub events: String,
    pub event_items: Vec<EventFact>,
    pub event_notice: String,
    pub containers: Vec<String>,
    pub overview: Arc<crate::inspection::Overview>,
    pub row: PodRow,
    pub related: Vec<Target>,
    pub related_summaries: std::collections::BTreeMap<String, String>,
    pub related_message: String,
}
/// Bounded Event facts for one UID and the objects it owns, newest first
/// (unreported times last). An owned object's Event names its object.
pub(crate) fn event_facts(
    events: &[k8s_openapi::api::core::v1::Event],
    origin: &str,
) -> Vec<EventFact> {
    let mut facts: Vec<EventFact> = events
        .iter()
        .map(|event| event_fact_about(event, origin))
        .collect();
    facts.sort_by_key(|fact| std::cmp::Reverse(fact.last_seen));
    facts
}
/// One bounded Event fact; an Event about another object than `origin`
/// names it (`Pod web-7d9c-x2h8n`).
pub(crate) fn event_fact_about(
    event: &k8s_openapi::api::core::v1::Event,
    origin: &str,
) -> EventFact {
    let mut fact = event_fact(event);
    let about = &event.involved_object;
    if about.uid.as_deref() != Some(origin) {
        fact.object = format!(
            "{} {}",
            about.kind.as_deref().unwrap_or("Object"),
            about.name.as_deref().unwrap_or_default()
        )
        .chars()
        .take(512)
        .collect();
    }
    fact
}
fn event_fact(event: &k8s_openapi::api::core::v1::Event) -> EventFact {
    let bounded = |value: Option<&String>| -> String {
        value.map_or_else(String::new, |v| v.chars().take(4096).collect())
    };
    let series = event.series.as_ref();
    let last_seen = series
        .and_then(|s| s.last_observed_time.as_ref().map(|t| t.0))
        .or_else(|| event.last_timestamp.as_ref().map(|t| t.0))
        .or_else(|| event.event_time.as_ref().map(|t| t.0))
        .or_else(|| event.first_timestamp.as_ref().map(|t| t.0))
        .or_else(|| event.metadata.creation_timestamp.as_ref().map(|t| t.0))
        .map(|t| t.as_second().max(0) as u64);
    let kind = bounded(event.type_.as_ref());
    EventFact {
        warning: kind == "Warning",
        kind: if kind.is_empty() {
            "Unknown".into()
        } else {
            kind
        },
        object: String::new(),
        reason: bounded(event.reason.as_ref()),
        message: bounded(event.message.as_ref()),
        count: series.and_then(|s| s.count).or(event.count),
        last_seen,
    }
}
fn set_detail_message(view: &mut View, message: &str) {
    view.detail_overview = None;
    view.detail_notice = Arc::from("");
    let message: Arc<str> = message.into();
    view.detail_text = message.clone();
    view.yaml = message.clone();
    view.events = message;
    view.event_items = Arc::default();
    view.event_notice = Arc::from("");
    view.related = Arc::default();
    view.related_message = Arc::from("");
}
fn finish_detail(
    shared: &Shared,
    view: &mut View,
    serial: u64,
    target: &Target,
    result: Result<Inspection, kithscope_kube::Error>,
) {
    let current = shared.request.lock().unwrap().clone();
    if serial != current.detail_generation
        || target.stamp.epoch != current.epoch
        || target.stamp.generation != current.generation
        || !current.detail.as_ref().is_some_and(|t| {
            t.uid == target.uid
                && t.stamp == target.stamp
                && t.name == target.name
                && t.namespace == target.namespace
                && t.kind == target.kind
        })
    {
        return;
    }
    match result {
        Ok(inspection) => {
            view.detail_text = inspection.text.into();
            view.detail_overview = Some(inspection.overview);
            view.yaml = inspection.yaml.into();
            view.events = inspection.events.into();
            view.event_items = Arc::new(inspection.event_items);
            view.event_notice = inspection.event_notice.into();
            view.related = Arc::new(inspection.related);
            view.related_message = inspection.related_message.into();
            view.containers = inspection.containers;
            view.detail_notice = Arc::from("");
        }
        // A re-read of the object already shown keeps its values under the reason.
        Err(error) if view.detail_overview.is_some() => {
            view.detail_notice = Arc::from(error.message.as_str());
        }
        Err(error) => set_detail_message(view, &error.message),
    }
    publish(shared, view);
}
fn display_text(mut text: String) -> String {
    const LIMIT: usize = 64 * 1024;
    if text.len() > LIMIT {
        text.truncate(text.floor_char_boundary(LIMIT));
        text.push_str("\n[Display limited to 64 KiB; additional API content omitted]");
        text.shrink_to_fit();
    }
    text
}
/// A Pod's own Events; a Deployment's with its ReplicaSets' and Pods' (UID
/// chain, bounded), and a notice for owned reads that were denied or bounded.
async fn target_events(
    conn: &Connection,
    target: &Target,
) -> (
    Result<Vec<k8s_openapi::api::core::v1::Event>, kithscope_kube::Error>,
    String,
) {
    if target.kind != Kind::Deployments {
        return (conn.events(target).await.map(|e| e.events), String::new());
    }
    let resource = kithscope_kube::dynamic::ResourceTarget {
        stamp: target.stamp.clone(),
        resource: kithscope_kube::dynamic::ResourceType {
            group: "apps".into(),
            version: "v1".into(),
            plural: "deployments".into(),
            kind: "Deployment".into(),
            namespaced: true,
            ..Default::default()
        },
        namespace: Some(target.namespace.clone()),
        name: target.name.clone(),
        uid: target.uid.clone(),
    };
    match conn.object_events(&resource).await {
        Ok(result) => {
            let notice = result.notice();
            (
                Ok(result
                    .objects
                    .into_iter()
                    .filter_map(|event| serde_json::from_value(event).ok())
                    .collect()),
                notice,
            )
        }
        Err(error) => (Err(error), String::new()),
    }
}
pub(crate) async fn inspect(
    conn: Connection,
    target: Target,
) -> Result<Inspection, kithscope_kube::Error> {
    let detail = conn.detail(&target).await?;
    let row = normalize(&detail.object, &target.stamp, target.kind)
        .map(|(row, _)| row)
        .ok_or_else(|| kithscope_kube::Error {
            kind: kithscope_kube::ErrorKind::Offline,
            message: "Resource identity was missing from its API response.".into(),
            retry_after: None,
        })?;
    let mut overview = crate::inspection::from_detail(&detail);
    let mut related = Vec::new();
    let mut related_message = String::new();
    let owners = conn
        .owners(&target)
        .await
        .map(|o| {
            crate::inspection::replace_owner_chain(&mut overview, &o.references);
            related.extend(
                o.references
                    .iter()
                    .filter(|owner| owner.api_version == "apps/v1" && owner.kind == "Deployment")
                    .map(|owner| Target {
                        stamp: target.stamp.clone(),
                        kind: Kind::Deployments,
                        namespace: target.namespace.clone(),
                        name: owner.name.clone(),
                        uid: owner.uid.clone(),
                    }),
            );
            o.references
                .iter()
                .map(|r| format!("{} / {} (UID {})", r.kind, r.name, r.uid))
                .collect::<Vec<_>>()
                .join(" → ")
        })
        .unwrap_or_else(|e| {
            related_message = format!("Owner lookup unavailable: {}", e.message);
            e.message
        });
    let (listed, event_notice) = target_events(&conn, &target).await;
    let event_items = listed
        .as_ref()
        .map(|e| event_facts(e, &target.uid))
        .unwrap_or_default();
    let events = listed
        .map(|_| {
            event_items
                .iter()
                .map(|e| {
                    let mut line = format!("{} · {}", e.kind, e.reason);
                    if !e.object.is_empty() {
                        line.push_str(&format!(" · {}", e.object));
                    }
                    format!("{line} · {}", e.message)
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|e| e.message);
    let (status, containers) = match &detail.object {
        Object::Pod(p) => (
            serde_json::to_string_pretty(&p.status).unwrap_or_default(),
            p.spec
                .as_ref()
                .map(|s| {
                    s.init_containers
                        .iter()
                        .flatten()
                        .chain(s.containers.iter())
                        .map(|c| c.name.clone())
                        .chain(
                            s.ephemeral_containers
                                .iter()
                                .flatten()
                                .map(|c| c.name.clone()),
                        )
                        .take(64)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        Object::Deployment(d) => (
            serde_json::to_string_pretty(&d.status).unwrap_or_default(),
            vec![],
        ),
    };
    Ok(Inspection {
        text: display_text(format!(
            "UID: {}\nOwners: {}\n\nStatus and conditions (API facts):\n{}",
            target.uid,
            if owners.is_empty() { "None" } else { &owners },
            status
        )),
        yaml: display_text(detail.yaml),
        event_items,
        event_notice,
        events: display_text(if events.is_empty() {
            "No events reported".into()
        } else {
            events
        }),
        containers,
        overview: Arc::new(overview),
        row,
        related,
        related_summaries: Default::default(),
        related_message,
    })
}
/// Related Pod scans belong only to a requested full investigation page.
pub(crate) async fn inspect_page(
    conn: Connection,
    target: Target,
) -> Result<Inspection, kithscope_kube::Error> {
    let mut inspection = inspect(conn.clone(), target.clone()).await?;
    if target.kind == Kind::Deployments {
        match conn.related_pods(&target).await {
            Ok(result) => {
                let resource = kithscope_kube::dynamic::ResourceType {
                    version: "v1".into(),
                    kind: "Pod".into(),
                    plural: "pods".into(),
                    namespaced: true,
                    ..Default::default()
                };
                for pod in result.items {
                    let summary = serde_json::to_value(&pod)
                        .map(|value| {
                            kithscope_kube::relationships::child_summary(
                                &target.stamp,
                                &resource,
                                &value,
                            )
                        })
                        .unwrap_or_default();
                    if let Some((_, related)) =
                        normalize(&Object::Pod(Arc::new(pod)), &target.stamp, Kind::Pods)
                    {
                        inspection
                            .related_summaries
                            .insert(related.uid.clone(), summary);
                        inspection.related.push(related);
                    }
                }
                if result.limited {
                    inspection.related_message="Related Pods are a partial namespace result (up to 128 ReplicaSets and 128 Pods scanned).".into();
                }
            }
            Err(error) => {
                inspection.related_message = format!("Related Pods unavailable: {}", error.message)
            }
        }
    }
    Ok(inspection)
}

fn normalize(object: &Object, stamp: &Stamp, kind: Kind) -> Option<(PodRow, Target)> {
    let row = normalize_row(object)?;
    let target = row_target(&row, stamp, kind);
    Some((row, target))
}
fn row_target(row: &PodRow, stamp: &Stamp, kind: Kind) -> Target {
    Target {
        stamp: stamp.clone(),
        kind,
        namespace: row.namespace.clone(),
        name: row.name.clone(),
        uid: row.uid.clone(),
    }
}
fn normalize_row(object: &Object) -> Option<PodRow> {
    let meta = object.metadata();
    let uid = meta.uid.clone()?;
    let name = meta.name.clone()?;
    let namespace = meta.namespace.clone()?;
    let mut row = PodRow {
        uid,
        name,
        namespace,
        status: "Unknown".into(),
        ready: false,
        restarts: 0,
        last_restart: None,
        cpu_milli: 0,
        memory_mib: 0,
        cpu_reported: false,
        memory_reported: false,
        created_at_ns: meta
            .creation_timestamp
            .as_ref()
            .map(|t| t.0.as_nanosecond()),
        node: "—".into(),
        created_at: meta
            .creation_timestamp
            .as_ref()
            .map_or(0, |t| t.0.as_second().max(0) as u64),
        scheduling_failure: false,
        deleting_since: meta
            .deletion_timestamp
            .as_ref()
            .map(|t| t.0.as_second().max(0) as u64),
        attachable: false,
        resource_version: meta
            .resource_version
            .as_ref()
            .filter(|v| !v.is_empty() && v.len() <= kithscope_core::MAX_RESOURCE_VERSION_BYTES)
            .cloned(),
        previous_container: None,
    };
    match object {
        Object::Pod(p) => {
            if let Some(spec) = &p.spec {
                row.node = spec.node_name.clone().unwrap_or_else(|| "—".into());
                row.attachable = crate::pod_shell::attachable(p);
            }
            if let Some(status) = &p.status {
                row.status = status.phase.clone().unwrap_or_else(|| "Unknown".into());
                row.ready = status
                    .conditions
                    .iter()
                    .flatten()
                    .any(|c| c.type_ == "Ready" && c.status == "True");
                row.scheduling_failure = status.conditions.iter().flatten().any(|c| {
                    c.type_ == "PodScheduled"
                        && c.status == "False"
                        && c.reason.as_deref() == Some("Unschedulable")
                });
                let mut waiting: Option<(u8, String)> = None;
                let mut latest_end: Option<u64> = None;
                for (c, init) in status
                    .init_container_statuses
                    .iter()
                    .flatten()
                    .map(|c| (c, true))
                    .chain(
                        status
                            .container_statuses
                            .iter()
                            .flatten()
                            .map(|c| (c, false)),
                    )
                {
                    row.restarts = row.restarts.saturating_add(c.restart_count.max(0) as u32);
                    let ended = c.last_state.as_ref().and_then(|s| s.terminated.as_ref());
                    let at = ended
                        .and_then(|t| t.finished_at.as_ref())
                        .map(|at| at.0.as_second().max(0) as u64);
                    if let Some(at) = at {
                        row.last_restart = row.last_restart.max(Some(at));
                    }
                    // The container whose last instance ended most recently.
                    if ended.is_some() && (row.previous_container.is_none() || at > latest_end) {
                        row.previous_container = Some(c.name.clone());
                        latest_end = at;
                    }
                    if let Some(reason) = c
                        .state
                        .as_ref()
                        .and_then(|s| s.waiting.as_ref())
                        .and_then(|s| s.reason.as_ref())
                    {
                        let ordinary =
                            matches!(reason.as_str(), "ContainerCreating" | "PodInitializing");
                        let rank = if ordinary { 1 } else { 3 } + u8::from(init);
                        let label = if init && !ordinary {
                            format!("Init:{reason}")
                        } else {
                            reason.clone()
                        };
                        if waiting.as_ref().is_none_or(|(score, _)| rank > *score) {
                            waiting = Some((rank, label));
                        }
                    }
                }
                if let Some((_, reason)) = waiting {
                    row.status = reason;
                }
                if row.deleting_since.is_some() {
                    row.status = "Terminating".into();
                }
            }
        }
        Object::Deployment(d) => {
            let desired = d.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
            let ready = d
                .status
                .as_ref()
                .and_then(|s| s.ready_replicas)
                .unwrap_or(0);
            row.ready = ready >= desired;
            // Deployments are available or not; "Running" is a Pod phase. One
            // asked for no replicas says so rather than "Available".
            row.status = if desired == 0 {
                "Scaled to 0"
            } else if row.ready {
                "Available"
            } else {
                "Unavailable"
            }
            .into();
        }
    }
    Some(row)
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "stale_log_action_tests.rs"]
mod stale_log_action_tests;

#[cfg(test)]
mod pod_sample_tests {
    use super::*;
    use crate::overview_metrics::{PodUsage, sum_usage};
    #[test]
    fn sample_window_and_dimensions_follow_the_list_row() {
        let mut view = View::default();
        let mut row = kithscope_core::fixtures(1, 1, 100)[0].clone();
        row.created_at_ns = Some(100_000_000_001);
        let key = (row.namespace.clone(), row.name.clone());
        let mut sample = PodUsage::default();
        sample.identity.window_start_ns = Some(100_000_000_000);
        sample.cpu_cores = Some(0.);
        view.rows = crate::worker::share_rows(vec![row]);
        view.pod_usage = Arc::new([(key.clone(), sample.clone())].into_iter().collect());
        apply_usage(&mut view, Kind::Pods);
        assert!(!view.rows[0].cpu_reported);
        sample.identity.window_start_ns = view.rows[0].created_at_ns;
        view.pod_usage = Arc::new([(key.clone(), sample.clone())].into_iter().collect());
        apply_usage(&mut view, Kind::Pods);
        assert!(view.rows[0].cpu_reported && !view.rows[0].memory_reported);
        assert_eq!(view.rows[0].cpu_milli, 0);
        view.pod_usage = Arc::default();
        apply_usage(&mut view, Kind::Pods);
        assert!(!view.rows[0].cpu_reported && !view.rows[0].memory_reported);
        let unchanged = view.rows.clone();
        apply_usage(&mut view, Kind::Pods);
        assert!(Arc::ptr_eq(&unchanged, &view.rows));
        sample.identity.uid = Some("previous-uid".into());
        view.pod_usage = Arc::new([(key, sample)].into_iter().collect());
        apply_usage(&mut view, Kind::Pods);
        assert!(!view.rows[0].cpu_reported);
        assert_eq!(
            sum_usage([(None, Some(1.)), (Some(0.), Some(2.))].into_iter()),
            (None, Some(3.))
        );
    }
}
