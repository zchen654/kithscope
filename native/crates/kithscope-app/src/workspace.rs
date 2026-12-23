//! Compact native resource browser, shared across appearance modes.
use crate::presentation::{TextStyle, Typeset};
use crate::{
    appearance as theme, demo,
    presentation::*,
    worker::{self, Snapshot, Worker},
};
use kithscope_core::{Attention, PodRow};
use nsh_base::{
    DataTable, DataTableAlign, DataTableApi, DataTableCell, DataTableColumn, DataTableRange,
    DataTableRows, DataTableSelection, DataTableSort, DataTableSortDirection, button, data_table,
};
use nsh_core::{
    element::{NativeEvent, scroll},
    prelude::*,
};
use std::sync::Arc;

pub struct ExportWrite {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    _thread: std::thread::JoinHandle<()>,
}
impl Drop for ExportWrite {
    fn drop(&mut self) {
        // Filesystem calls cannot be forcibly interrupted; the worker checks this
        // between writes and before publishing, then removes its temporary file.
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

/// A log tab's reader state. Its session (buffer, follow, search, display)
/// lives in the service; this keeps what the reader's controls show, so a
/// tab shown again restores them.
#[derive(Clone, Debug, PartialEq)]
pub struct LogTab {
    pub session: u64,
    pub title: String,
    pub target: Option<PodRow>,
    pub kind: String,
    pub origin: String,
    pub containers: Vec<String>,
    pub container: String,
    pub previous: bool,
    pub follow: bool,
    pub search: String,
}

#[derive(Clone, Copy)]
pub struct State {
    /// A retained shell work tab owns navigation and terminal keyboard input.
    pub shell_open: Signal<bool>,
    pub overview_open: Signal<bool>,
    /// A resource's Ports hold the keyboard (⌥⌘F): Return forwards, so the
    /// list's own Return stands aside.
    pub ports_keyboard: Signal<bool>,
    /// The retained generic resource route owns keyboard/focus while selected.
    pub generic_route: Signal<bool>,
    pub edit: crate::editing::Controller,
    pub developer_fixtures: bool,
    pub connections: Signal<crate::connections::Catalog>,
    pub connection_message: Signal<String>,
    pub(crate) cloud: crate::cloud_ui::Controller,
    pub(crate) import: crate::import_ui::Controller,
    pub(crate) identity: Signal<crate::connections_ui::Identity>,
    /// A credential plugin awaiting the user's review before it first runs.
    pub connect_intent: Stored<u64>,
    pub auth_review: Signal<Option<crate::connections::AuthReview>>,
    /// Plugins approved this app session, by review fingerprint; never saved.
    pub auth_approvals: Stored<Vec<(String, kithscope_kube::auth::ExecTrust)>>,
    /// Each remembered kubeconfig file as last read, by path.
    pub remembered_approvals: Signal<Vec<crate::connections_ui::ApprovalView>>,
    pub kubeconfigs:
        Signal<std::collections::BTreeMap<String, crate::connections_ui::FileContexts>>,
    /// The one interactive sign-in sheet for a credential plugin.
    pub sign_in: crate::sign_in::Controller,
    /// The last Open Terminal failure or copy, from any place that opens one.
    pub terminal_notice: Signal<Option<crate::tsx::TerminalNotice>>,
    pub connections_open: Signal<bool>,
    pub owner: Owner,
    pub export_busy: Signal<bool>,
    pub export_status: Signal<String>,
    pub export_write: Stored<Option<ExportWrite>>,
    pub log_live: Signal<bool>,
    pub log_origin_name: Signal<String>,
    /// The workload kind of a workload log session ("Deployment"), or empty
    /// for one Pod's logs.
    pub log_kind: Signal<String>,
    pub log_view: Signal<Arc<crate::live::LogView>>,
    pub logs_expanded: Signal<bool>,
    pub log_height: Signal<f32>,
    pub workspace_height: Signal<f32>,
    pub log_containers: Signal<Vec<String>>,
    pub log_container: Signal<String>,
    pub log_previous: Signal<bool>,
    pub log_search: Signal<String>,
    pub log_search_ref: ElementRef,
    pub log_follow: Signal<bool>,
    pub log_wrap: Signal<bool>,
    /// The live log session the reader shows; 0 with no live session (an
    /// empty Logs page or fixture logs).
    pub log_session: Signal<u64>,
    /// Every open live session's tab, in open order.
    pub log_tabs: Signal<Vec<LogTab>>,
    pub kube_service: Stored<crate::live::Service>,
    pub kube_view: Signal<Arc<crate::live::View>>,
    pub live_mode: Signal<bool>,
    pub resource_kind: Signal<kithscope_kube::Kind>,
    pub namespace_catalog: Signal<Vec<String>>,
    pub service: Stored<Worker>,
    pub snapshot: Signal<Arc<Snapshot>>,
    pub query_text: Signal<String>,
    pub status_filter: Signal<String>,
    pub spaces: Signal<Vec<SharedString>>,
    pub attention: Signal<bool>,
    pub details: Signal<bool>,
    pub workspace_width: Signal<f32>,
    pub inspector_width: Signal<f32>,
    pub drag_width: Stored<f32>,
    pub logs_open: Signal<bool>,
    pub live: Signal<bool>,
    pub session: Signal<String>,
    pub sort: Signal<Option<DataTableSort>>,
    pub search_ref: ElementRef,
    pub table_ref: ComponentRef<DataTable>,
    pub table_region_ref: ElementRef,
    pub table_shortcuts: Memo<bool>,
    pub settings: Signal<theme::Settings>,
    pub settings_warning: Signal<String>,
    pub detail_tab: Signal<u8>,
    pub session_target: Signal<Option<PodRow>>,
    pub settings_page_ref: ElementRef,
    pub route_focus_pending: Signal<u8>,
    pub settings_open: Signal<bool>,
    pub detail_full: Signal<bool>,
    /// Usage history: the session's range and each connection's Prometheus.
    pub history: crate::usage_history::Controller,
    /// The instant shown relative times (Age, "ago") read against.
    pub clock: crate::clock::Clock,
    /// The Pods or Deployments list is on screen (its tab is the active one).
    pub list_shown: Signal<bool>,
    /// The standalone live list receives worker publications without the workspace timer.
    pub list_events: Signal<bool>,
}
impl State {
    pub(crate) fn export_logs(self) {
        if self.export_busy.get() {
            return;
        }
        self.export_busy.set(true);
        self.export_status.set(
            "Capturing all retained lines; choose a new file. Search and display page do not limit export…".into(),
        );
        let receive = if self.log_live.get() {
            let generation = self.log_view.with(|v| v.generation);
            self.kube_service.with(|s| s.export_logs(generation))
        } else {
            let (send, receive) = tokio::sync::oneshot::channel();
            self.service.with(|s| {
                s.export_logs(move |result| {
                    let _ = send.send(result);
                })
            });
            receive
        };
        self.owner.run(|| spawn(async move {
            let result = async {
                let snapshot = receive.await.map_err(|_| "Log snapshot was cancelled.".to_owned())??;
                let dialog = nsh_core::file_dialog::SaveDialog::new()
                    .title("Export retained logs to a new file · search ignored")
                    .button_label("Export")
                    .file_name("kithscope-retained-logs.txt")
                    .filter(nsh_core::file_dialog::FileFilter::new("Text log", ["txt", "log"]));
                let path = nsh_core::element::pick_save_path(dialog).await
                    .map_err(|_| "The save dialog could not open.".to_owned())?;
                let Some(path) = path else { return Ok("Export cancelled.".to_owned()); };
                let count = snapshot.lines.len();
                let (send, receive) = tokio::sync::oneshot::channel();
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let worker_cancel = cancel.clone();
                let thread = std::thread::Builder::new().name("kithscope-log-export".into()).spawn(move || {
                    let _ = send.send(crate::log_export::write_snapshot_cancellable(&path, &snapshot, &worker_cancel));
                }).map_err(|_| "The export worker could not start.".to_owned())?;
                self.export_write.replace(Some(ExportWrite { cancel, _thread: thread }));
                receive.await.map_err(|_| "The export worker stopped.".to_owned())??;
                Ok::<_, String>(format!("Exported {count} retained lines from the captured session; unavailable and evicted history excluded."))
            }.await;
            self.export_write.replace(None);
            self.export_status.set(result.unwrap_or_else(|error| format!("Export failed: {error}")));
            self.export_busy.set(false);
        }));
    }

    pub(crate) fn focus_table(self) {
        if self.generic_route.get_untracked() {
            return;
        }
        self.table_region_ref.focus();
        if let Some(t) = self.table_ref.api::<DataTableApi>() {
            t.focus();
        }
    }
    pub(crate) fn blur_table(self) {
        if let Some(t) = self.table_ref.api::<DataTableApi>() {
            t.blur();
        }
    }
    pub(crate) fn query(self) {
        crate::connections::remember_scope(self);
        self.blur_table();
        if self.live_mode.get() {
            self.kube_service.with(|s| {
                s.scope(
                    self.resource_kind.get(),
                    self.spaces.get().iter().map(ToString::to_string).collect(),
                )
            });
        }
        self.service.with(|s| {
            s.change(|r| {
                r.query.text = self.query_text.get();
                r.query.namespaces = self.spaces.get().iter().map(ToString::to_string).collect();
                r.query.attention_only = self.attention.get();
                r.start = 0;
                r.selected = None;
            })
        });
        self.details.set(false);
        self.detail_full.set(false);
    }
    pub(crate) fn change_log_source(self) {
        // A different container/instance starts a fresh buffer. Keep its controls in sync.
        self.log_search.set(String::new());
        self.kube_service
            .with(|s| s.change_log_source(self.log_container.get(), self.log_previous.get()));
        self.log_follow.set(
            self.kube_service
                .with(|s| matches!(s.log_view().window, kithscope_kube::LogWindow::Live)),
        );
    }
    /// The shown session's reader state.
    fn capture_log_tab(self) -> LogTab {
        LogTab {
            session: self.log_session.get_untracked(),
            title: self.session.get_untracked(),
            target: self.session_target.get_untracked(),
            kind: self.log_kind.get_untracked(),
            origin: self.log_origin_name.get_untracked(),
            containers: self.log_containers.get_untracked(),
            container: self.log_container.get_untracked(),
            previous: self.log_previous.get_untracked(),
            follow: self.log_follow.get_untracked(),
            search: self.log_search.get_untracked(),
        }
    }
    /// Keeps the shown session's reader state in its tab.
    fn save_log_tab(self) {
        let shown = self.log_session.get_untracked();
        if shown == 0 || !self.log_live.get_untracked() {
            return;
        }
        let tab = self.capture_log_tab();
        // Only an open session's tab is kept; a closed one never returns.
        if self
            .log_tabs
            .with_untracked(|tabs| tabs.iter().any(|t| t.session == shown && *t != tab))
        {
            self.log_tabs.update(|tabs| {
                if let Some(current) = tabs.iter_mut().find(|t| t.session == shown) {
                    *current = tab;
                }
            });
        }
    }
    /// Drops tabs whose session ended (closed, or the oldest at the cap).
    fn sync_log_tabs(self) {
        let open = self.kube_service.with(|s| s.log_sessions());
        if self
            .log_tabs
            .with_untracked(|tabs| tabs.iter().any(|t| !open.contains(&t.session)))
        {
            self.log_tabs
                .update(|tabs| tabs.retain(|t| open.contains(&t.session)));
        }
    }
    /// Shows an open live session in the reader: its buffer, follow state and
    /// search are the ones it kept. Session 0 hides the live reader.
    pub(crate) fn show_log_session(self, id: u64) -> bool {
        if id == self.log_session.get_untracked() {
            return true;
        }
        if id == 0 {
            self.save_log_tab();
            self.clear_log_reader();
            return true;
        }
        let Some(tab) = self
            .log_tabs
            .with_untracked(|tabs| tabs.iter().find(|t| t.session == id).cloned())
        else {
            return false;
        };
        if !self.kube_service.with(|s| s.select_log_session(id)) {
            self.sync_log_tabs();
            return false;
        }
        self.save_log_tab();
        self.service.with(|s| s.change(|r| r.logs = false));
        self.log_live.set(true);
        self.log_origin_name.set(tab.origin);
        self.log_kind.set(tab.kind);
        self.log_containers.set(tab.containers);
        self.log_container.set(tab.container);
        self.log_previous.set(tab.previous);
        self.log_follow.set(tab.follow);
        self.log_search.set(tab.search);
        self.session_target.set(tab.target);
        self.log_session.set(id);
        self.log_view.set(self.kube_service.with(|s| s.log_view()));
        self.session.set(tab.title);
        self.logs_open.set(true);
        true
    }
    /// No session in the reader; open sessions keep running in their tabs.
    fn clear_log_reader(self) {
        self.logs_open.set(false);
        self.logs_expanded.set(false);
        self.session.set(String::new());
        self.session_target.set(None);
        self.log_session.set(0);
    }
    /// Ends one live session and its tab's state. The reader empties when it
    /// showed that session.
    pub(crate) fn close_log_session(self, id: u64) {
        self.kube_service.with(|s| s.close_log_session(id));
        if self.log_session.get_untracked() == id {
            self.clear_log_reader();
        }
        self.log_tabs
            .update(|tabs| tabs.retain(|t| t.session != id));
    }
    /// Ends the session the reader shows (its Close ×).
    pub(crate) fn close_shown_logs(self) {
        let shown = self.log_session.get_untracked();
        if shown != 0 {
            self.close_log_session(shown);
        } else {
            self.clear_log_reader();
        }
        self.service.with(|s| s.change(|r| r.logs = false));
    }
    /// After an accepted open: an already open source with the same choice
    /// keeps its session, so its tab is shown as it was left.
    pub(crate) fn reopened_log_session(self, before: &[(u64, u64)]) -> bool {
        let Some(id) = self.kube_service.with(|s| s.selected_log_session()) else {
            return false;
        };
        let generation = self.kube_service.with(|s| s.log_session_generations());
        let unchanged = generation
            .iter()
            .find(|(session, _)| *session == id)
            .is_some_and(|current| before.contains(current));
        unchanged
            && self
                .log_tabs
                .with_untracked(|tabs| tabs.iter().any(|t| t.session == id))
            && self.show_log_session(id)
    }
    pub(crate) fn activate_live_reader(
        self,
        pod: PodRow,
        origin: String,
        containers: Vec<String>,
        container: String,
        previous: bool,
    ) {
        self.save_log_tab();
        self.log_origin_name.set(origin);
        self.log_kind.set(String::new());
        self.log_wrap.set(!self.settings.get().unwrapped_logs);
        self.kube_service.with(|s| {
            s.log_action(crate::live::LogAction::Display(
                kithscope_core::log_format::DisplayOptions {
                    timestamps: if self.settings.get().hide_timestamps {
                        kithscope_core::log_format::TimestampDisplay::Hidden
                    } else {
                        kithscope_core::log_format::TimestampDisplay::Local
                    },
                    pretty_json: false,
                    structured: true,
                },
            ))
        });
        self.log_container.set(container);
        self.log_containers.set(containers);
        self.log_previous.set(previous);
        self.service.with(|s| s.change(|r| r.logs = false));
        self.log_live.set(true);
        self.log_follow.set(true);
        self.log_search.set(String::new());
        // The new session's tab state exists before the reader names it, so
        // no observer sees its tab without one.
        let id = self
            .kube_service
            .with(|s| s.selected_log_session())
            .unwrap_or(0);
        let open = self.kube_service.with(|s| s.log_sessions());
        let tab = LogTab {
            session: id,
            title: pod.name.clone(),
            target: Some(pod.clone()),
            ..self.capture_log_tab()
        };
        self.log_tabs.update(|tabs| {
            tabs.retain(|t| open.contains(&t.session));
            match tabs.iter_mut().find(|t| t.session == id) {
                Some(current) => *current = tab,
                None if id != 0 => tabs.push(tab),
                None => {}
            }
        });
        self.log_session.set(id);
        self.session.set(pod.name.clone());
        self.session_target.set(Some(pod));
        self.logs_open.set(true);
    }
    pub(crate) fn open_logs(self, pod: PodRow) {
        self.open_logs_for(pod, None);
    }
    /// Logs of every Pod a listed Deployment owns, on its original connection.
    pub(crate) fn open_workload_logs(self, row: PodRow) {
        if !self.live_mode.get() || self.resource_kind.get() != kithscope_kube::Kind::Deployments {
            return;
        }
        let shown = self.snapshot.get();
        let valid = self.service.with(|s| s.allows_target(&shown, &row.uid))
            || shown
                .page
                .iter()
                .position(|p| p.uid == row.uid)
                .is_some_and(|i| self.service.with(|s| s.select_row(i + shown.start, &shown)));
        if !valid {
            return;
        }
        let Some(target) = self.kube_view.with(|v| {
            v.targets
                .iter()
                .find(|t| t.uid == row.uid && t.kind == kithscope_kube::Kind::Deployments)
                .cloned()
        }) else {
            return;
        };
        let before = self.kube_service.with(|s| s.log_session_generations());
        if !self.kube_service.with(|s| s.open_workload_logs(target)) {
            return;
        }
        if self.reopened_log_session(&before) {
            return;
        }
        self.activate_workload_reader(
            row,
            self.kube_view.with(|v| v.context.to_string()),
            "Deployment",
        );
    }
    /// Workload logs for a resource the generic browser captured, with that
    /// browser's accepted connection.
    pub(crate) fn open_captured_workload_logs(
        self,
        connection: kithscope_kube::Connection,
        origin: kithscope_kube::sessions::SessionResource,
    ) -> bool {
        let context = connection.context.to_string();
        let row = PodRow {
            uid: origin.uid.clone(),
            name: origin.name.clone(),
            namespace: origin.namespace.clone(),
            status: String::new(),
            ready: false,
            restarts: 0,
            last_restart: None,
            cpu_milli: 0,
            memory_mib: 0,
            cpu_reported: false,
            memory_reported: false,
            created_at_ns: None,
            node: String::new(),
            created_at: 0,
            scheduling_failure: false,
            deleting_since: None,
            attachable: false,
            resource_version: None,
            previous_container: None,
        };
        let kind = origin.kind.clone();
        let before = self.kube_service.with(|s| s.log_session_generations());
        if !self
            .kube_service
            .with(|s| s.open_captured_workload_logs(connection, origin))
        {
            return false;
        }
        if !self.reopened_log_session(&before) {
            self.activate_workload_reader(row, context, &kind);
        }
        true
    }
    fn activate_workload_reader(self, row: PodRow, origin: String, kind: &str) {
        // The container is chosen once the Pods are known.
        self.activate_live_reader(row, origin, Vec::new(), String::new(), false);
        self.log_kind.set(kind.to_owned());
    }
    pub(crate) fn open_container_logs(self, pod: PodRow, name: String, previous: bool) {
        self.open_logs_for(pod, Some((name, previous)));
    }
    fn open_logs_for(self, pod: PodRow, requested: Option<(String, bool)>) {
        let shown = self.snapshot.get();
        let valid = self.service.with(|s| s.allows_target(&shown, &pod.uid))
            || shown
                .page
                .iter()
                .position(|p| p.uid == pod.uid)
                .is_some_and(|i| self.service.with(|s| s.select_row(i + shown.start, &shown)));
        if !valid {
            return;
        }
        if self.live_mode.get() {
            let view = self.kube_service.with(|s| s.view());
            if let Some(target) = view
                .targets
                .iter()
                .find(|t| t.uid == pod.uid && t.kind == kithscope_kube::Kind::Pods)
            {
                let containers = view
                    .container_choices
                    .get(&pod.uid)
                    .cloned()
                    .unwrap_or_default();
                let selected = requested
                    .as_ref()
                    .map(|(name, _)| name)
                    .or_else(|| containers.first());
                let previous = requested.as_ref().is_some_and(|(_, previous)| *previous);
                if let Some(container) = selected.filter(|name| containers.contains(name)) {
                    let before = self.kube_service.with(|s| s.log_session_generations());
                    if !self
                        .kube_service
                        .with(|s| s.open_logs(target.clone(), container.clone(), previous))
                    {
                        return;
                    }
                    if self.reopened_log_session(&before) {
                        return;
                    }
                    // Sessions name the kubeconfig context, as every identity line does.
                    self.activate_live_reader(
                        pod,
                        self.kube_view.with(|v| v.context.to_string()),
                        containers.clone(),
                        container.clone(),
                        previous,
                    );
                }
            }
            return;
        }
        if valid {
            // Fixture logs show in the reader; live sessions keep their tabs.
            self.save_log_tab();
            self.log_session.set(0);
            self.log_kind.set(String::new());
            self.log_live.set(false);
            self.log_follow.set(true);
            self.log_search.set(String::new());
            self.session.set(pod.name.clone());
            self.session_target.set(Some(pod));
            self.logs_open.set(true);
            self.service.with(|s| {
                s.change(|r| {
                    r.logs = true;
                    r.log_epoch = r.log_epoch.wrapping_add(1);
                    r.log_stopped = false;
                    r.log_paused = false;
                    r.log_search.clear();
                })
            });
        }
    }
}
/// Millicores below one core, then cores with a unit: "250m", "1.45 cores",
/// "1,920,000 cores" (virtual nodes advertise huge capacity).
pub(crate) fn cpu_text(milli: u32) -> String {
    if milli < 1000 {
        return format!("{milli}m");
    }
    let cores = f64::from(milli) / 1000.;
    if cores >= 1000. {
        format!("{} cores", grouped(cores.round() as u64))
    } else {
        let text = format!("{cores:.2}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        format!("{text} {}", if text == "1" { "core" } else { "cores" })
    }
}
/// MiB below 1 GiB, then GiB, TiB and PiB with one decimal.
pub(crate) fn memory_text(mib: u32) -> String {
    let mib = f64::from(mib);
    if mib < 1024. {
        return format!("{mib} MiB");
    }
    let mut value = mib / 1024.;
    for unit in ["GiB", "TiB"] {
        if value < 1024. {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.;
    }
    format!("{value:.1} PiB")
}
/// A request or limit as the app writes usage: "100m", "1.5 cores", "128 MiB".
/// Names it does not know and values it cannot read stay as the API gave them.
pub(crate) fn quantity_text(name: &str, raw: &str) -> String {
    let Some(value) = kithscope_kube::metrics::quantity(raw) else {
        return raw.to_owned();
    };
    match name {
        "cpu" => cpu_text((value * 1000.).round().min(f64::from(u32::MAX)) as u32),
        "memory" | "ephemeral-storage" if value >= 1_048_576. => {
            memory_text((value / 1_048_576.).round().min(f64::from(u32::MAX)) as u32)
        }
        _ => raw.to_owned(),
    }
}
/// Thousands separated by commas.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
// Keep definition identities stable across responsive layouts. NSH builds
// the header and its indicator when a column first mounts.
/// `metrics`: per-row CPU and memory exist (fixture rows, or live metrics).
fn columns(
    width: f32,
    scoped: bool,
    extras: u8,
    pods: bool,
    metrics: bool,
    live_workloads: bool,
) -> Vec<DataTableColumn> {
    let narrow = width < 950.;
    let small = width < 700.;
    let visible = |yes: bool, width: f32| if yes { width } else { 0. };
    let mut defs = vec![
        ("name", "Name", 0.),
        (
            "namespace",
            "Namespace",
            visible(!scoped, if small { 100. } else { 122. }),
        ),
        (
            // Deployments name their availability in words too, so a failing
            // rollout can be found by scanning, as a failing Pod can.
            "status",
            "Status",
            if small { 148. } else { 164. },
        ),
        (
            "ready",
            "Ready",
            visible(!small, if pods { 80. } else { 90. }),
        ),
        ("updated", "Up-to-date", visible(!pods && !small, 110.)),
        ("available", "Available", visible(!pods && !small, 110.)),
        ("restarts", "Restarts", visible(pods && !small, 128.)),
        (
            "cpu",
            "CPU",
            visible(metrics && !narrow && extras & 1 != 0, 68.),
        ),
        (
            "memory",
            "Memory",
            visible(metrics && !narrow && extras & 2 != 0, 96.),
        ),
        (
            "node",
            "Node",
            visible(pods && !narrow && extras & 4 != 0, 94.),
        ),
        ("age", "Age", visible(!small && extras & 8 != 0, 66.)),
        // Spare width belongs after the data, not to an oversized Name column.
        ("spacer", "", 0.),
        ("logs", "", visible(pods || live_workloads, 34.)),
        ("actions", "", if small { 0. } else { 38. }),
        // Native overlay scrollers must never cover the row actions.
        ("scrollbar", "", 20.),
    ];
    let other: f32 = defs.iter().map(|v| v.2).sum();
    defs[0].2 = (width - other).clamp(140., 320.);
    let spare = (width - other - defs[0].2).max(0.);
    if let Some(column) = defs.iter_mut().find(|c| c.0 == "node" && c.2 > 0.) {
        column.2 += spare.min(120.);
    }
    let used: f32 = defs.iter().map(|v| v.2).sum();
    if let Some(column) = defs.iter_mut().find(|c| c.0 == "spacer") {
        column.2 = (width - used - 3.).max(0.);
    }
    defs.into_iter()
        .map(|(key, title, width)| {
            let mut col = DataTableColumn::default();
            col.key = key.into();
            col.title = Some(title.into());
            col.width = Some(px(width));
            col.min_width = Some(px(if key == "spacer" {
                0.
            } else if key == "scrollbar" {
                20.
            } else if width == 0. {
                0.
            } else if key == "name" {
                120.
            } else {
                30.
            }));
            if width == 0. || matches!(key, "scrollbar" | "spacer") {
                col.max_width = Some(px(width));
                col.cell_class = Some(if width == 0. { "p-0 hidden" } else { "p-0" }.into());
                col.header_class = Some(if width == 0. { "p-0 hidden" } else { "p-0" }.into());
            }
            if key == "name" {
                col.cell_class = Some("px-[20px]".into());
            }
            if matches!(
                key,
                "cpu" | "memory" | "restarts" | "ready" | "updated" | "available" | "age"
            ) {
                col.align = DataTableAlign::End;
            }
            col.sortable = !matches!(key, "actions" | "logs" | "scrollbar" | "spacer");
            col.selectable = Some(col.sortable);
            col.resizable =
                Some(width > 0. && !matches!(key, "logs" | "actions" | "scrollbar" | "spacer"));
            col.movable = Some(false);
            col
        })
        .collect()
}
/// The instant the Pods or Deployments list formats Age and restart times at.
/// While the list is shown it follows the clock, ticking when the first
/// shown time next reads differently; hidden, it keeps its last instant.
fn list_clock(c: State) -> Memo<u64> {
    let shown = move || {
        c.list_shown.get()
            && !c.generic_route.get()
            && !c.detail_full.get()
            && !c.settings_open.get()
            && !c.connections_open.get()
    };
    c.clock.follow(move || {
        if !shown() {
            return None;
        }
        let now = c.clock.now();
        c.snapshot.with(|s| {
            crate::clock::earliest(s.page.iter().flat_map(|p| {
                [
                    p.creation_second().map(|at| crate::clock::due(at, now)),
                    p.last_restart
                        .filter(|_| p.restarts > 0)
                        .map(|at| crate::clock::due(at, now)),
                ]
            }))
        })
    });
    computed(move || {
        if shown() {
            c.clock.now()
        } else {
            untracked(|| c.clock.now())
        }
    })
}
/// The table's rows. Every cell reads the snapshot: live readiness and
/// replica counts come with the rows they were worked out from, so Status and
/// Ready always show the same watch event.
fn rows(s: &Snapshot, live: bool, now: u64) -> DataTableRows {
    let (readiness, replicas) = (&s.facts.readiness, &s.facts.replicas);
    DataTableRows::new(s.page.len())
        .texts("name", s.page.iter().map(|p| &p.name))
        .texts("namespace", s.page.iter().map(|p| &p.namespace))
        .texts("status", s.page.iter().map(resource_status))
        .texts(
            "ready",
            s.page.iter().map(|p| {
                if live {
                    readiness.get(&p.uid).cloned().unwrap_or_else(|| "—".into())
                } else {
                    demo::ready_text(p)
                }
            }),
        )
        .texts(
            "updated",
            s.page.iter().map(|pod| {
                replicas
                    .get(&pod.uid)
                    .and_then(|replicas| replicas.updated)
                    .map_or_else(|| "—".into(), |count| count.to_string())
            }),
        )
        .texts(
            "available",
            s.page.iter().map(|pod| {
                replicas
                    .get(&pod.uid)
                    .and_then(|replicas| replicas.available)
                    .map_or_else(|| "—".into(), |count| count.to_string())
            }),
        )
        .texts(
            "restarts",
            s.page.iter().map(|p| match p.last_restart {
                // How recent the last restart was is the investigation's question.
                Some(at) if p.restarts > 0 => {
                    format!("{} ({} ago)", p.restarts, age_at(at, now))
                }
                _ => p.restarts.to_string(),
            }),
        )
        .texts(
            "cpu",
            s.page.iter().map(|p| {
                if s.facts.usage_shown(p, p.cpu_reported) {
                    cpu_text(p.cpu_milli)
                } else {
                    "—".into()
                }
            }),
        )
        .texts(
            "memory",
            s.page.iter().map(|p| {
                if s.facts.usage_shown(p, p.memory_reported) {
                    memory_text(p.memory_mib)
                } else {
                    "—".into()
                }
            }),
        )
        .texts(
            "node",
            s.page
                .iter()
                .map(|p| if p.node.is_empty() { "—" } else { &p.node }),
        )
        .texts(
            "age",
            s.page.iter().map(|p| {
                p.creation_second()
                    .map_or_else(|| "—".into(), |at| age_at(at, now))
            }),
        )
        .texts("logs", s.page.iter().map(|p| &p.uid))
        .texts("actions", s.page.iter().map(|p| &p.uid))
}
fn cells(c: State, cell: Memo<Option<DataTableCell>>) -> AnyElement {
    let actions = use_context::<crate::resource_actions::Controller>();
    // Metadata projections can observe worker deadlines without rebuilding the
    // retained native subtree. Include evaluated recovery state: equal PodRows
    // can cross the recovery deadline while their displayed status stays equal.
    let metadata = computed(move || {
        let value = cell.get()?;
        if !matches!(value.key.as_str(), "status" | "logs" | "actions") {
            return None;
        }
        c.snapshot.with(|shown| {
            cell_metadata(
                &value,
                shown,
                c.resource_kind.get() == kithscope_kube::Kind::Pods
                    || (c.live_mode.get()
                        && c.resource_kind.get() == kithscope_kube::Kind::Deployments),
                worker::now(),
            )
        })
    });
    crate::resource_cell_compact::render(cell, metadata, move |kind, uid| {
        let shown = c.snapshot.get();
        let Some(pod) = shown.page.iter().find(|pod| pod.uid == uid).cloned() else {
            return;
        };
        match kind {
            crate::resource_cell::CellAction::Logs
                if c.resource_kind.get() == kithscope_kube::Kind::Pods =>
            {
                c.open_logs(pod)
            }
            crate::resource_cell::CellAction::Logs
                if c.resource_kind.get() == kithscope_kube::Kind::Deployments =>
            {
                c.open_workload_logs(pod)
            }
            crate::resource_cell::CellAction::Details
                if c.service
                    .with(|s| s.select_row(cell_index(&pod, &shown), &shown)) =>
            {
                if let Some(actions) = actions {
                    actions.show(c, cell_index(&pod, &shown) as u32, None);
                } else {
                    c.details.set(true);
                    c.focus_table();
                }
            }
            _ => {}
        }
    })
}

fn cell_metadata(
    cell: &DataTableCell,
    shown: &Snapshot,
    logs_allowed: bool,
    now: u64,
) -> Option<crate::resource_cell::CellMetadata> {
    if !matches!(cell.key.as_str(), "status" | "logs" | "actions") {
        return None;
    }
    let index = (cell.row as usize).checked_sub(shown.start)?;
    let indexed = shown.page.get(index)?;
    let pod = if cell.key.as_str() == "status" {
        (resource_status(indexed) == cell.text.as_str()).then_some(indexed)?
    } else {
        // A still-visible UID may move within a newer projection. Never alias
        // a replaced UID to the new occupant of its old position.
        shown
            .page
            .iter()
            .find(|pod| pod.uid == cell.text.as_str())?
    };
    Some(crate::resource_cell::CellMetadata {
        uid: pod.uid.clone(),
        name: pod.name.clone(),
        recovered: pod.attention(now) == Some(Attention::Recovered),
        logs_allowed,
    })
}

fn cell_index(p: &PodRow, s: &Snapshot) -> usize {
    s.page
        .iter()
        .position(|r| r.uid == p.uid)
        .map(|i| i + s.start)
        .unwrap_or(s.count)
}
/// The browser, inspector, dock and editor the TSX workspace hosts.
pub(crate) fn layout(c: State) -> impl IntoElement {
    provide_context(c.workspace_width);
    let page_request = use_context::<crate::resource_actions::PageRequest>();
    // Row actions: the "…" menu, right-click and Shift+F10.
    let actions = Some(crate::resource_actions::Controller::new(c));
    let details_prior = stored(None::<bool>);
    if let Some(actions) = actions {
        provide_context(actions);
    }
    let status = c.status_filter;
    let extras = signal(15u8);
    // Usage columns: fixture rows always; live rows once metrics-server has
    // answered for the scope. A memo, so a refresh never re-lays the columns.
    let usage_columns = computed(move || {
        use crate::overview_metrics::Status;
        !c.live_mode.get()
            || c.kube_view
                .with(|v| matches!(v.metrics, Status::Available | Status::Stale))
    });
    let header = crate::resource_header::render(c, status, extras);
    let menu = use_context::<crate::resource_actions::Controller>();
    let now = list_clock(c);
    // Kithscope Glass: a row whose status really changes (same UID, not first
    // sight, not a re-sort or an unchanged watch tick) shows its new tone as a
    // wash that steps down over about 1.8 s. Reduce Motion shows nothing.
    let transitions = stored(crate::surface_motion::StatusTransitions::default());
    let transition_scope = stored(None::<(kithscope_kube::Kind, u64, u64)>);
    let flashes = signal(std::collections::HashMap::<String, u8>::new());
    // The step timers end with this owner; keep a bounded set of their handles.
    let flash_tasks = stored(Vec::<Spawned<()>>::new());
    effect(move || {
        let scope = (
            c.resource_kind.get(),
            c.kube_view.with(|v| v.epoch),
            c.kube_view.with(|v| v.generation),
        );
        let reduced = reduce_motion() || c.settings.get().reduce_motion;
        if transition_scope.replace(Some(scope)) != Some(scope) {
            transitions.with(|t| t.reset());
        }
        let changed = c.snapshot.with(|s| {
            transitions
                .with(|t| t.observe(s.page.iter().map(|p| (p.uid.as_str(), p.status.as_str()))))
        });
        if reduced || changed.is_empty() {
            return;
        }
        flashes.update(|m| {
            for uid in &changed {
                m.insert(uid.clone(), 3);
            }
        });
        for uid in changed {
            for (ms, step) in [(600_u64, 2_u8), (1200, 1), (1800, 0)] {
                let uid = uid.clone();
                let task = set_timeout(std::time::Duration::from_millis(ms), move || {
                    flashes.update(|m| {
                        if step == 0 {
                            m.remove(&uid);
                        } else if m.contains_key(&uid) {
                            m.insert(uid.clone(), step);
                        }
                    })
                });
                flash_tasks.with(|tasks| {
                    if tasks.len() >= 96 {
                        tasks.drain(..32);
                    }
                    tasks.push(task);
                });
            }
        }
    });
    let table_columns = move || {
        let metrics = usage_columns.get();
        let defs = columns(
            c.workspace_width.get(),
            c.spaces.get().len() == 1,
            extras.get(),
            c.resource_kind.get() == kithscope_kube::Kind::Pods,
            metrics,
            c.live_mode.get() && c.resource_kind.get() == kithscope_kube::Kind::Deployments,
        );
        c.sort.with(|sort| {
            crate::table_sort::headings(defs, sort.as_ref().map_or("", |s| s.key.as_str()))
        })
    };
    let advance_sort = move |key: Option<&str>| {
        let sort = crate::table_sort::advance(c.sort.get_untracked().as_ref(), key);
        c.sort.set(sort.clone());
        c.service.with(|s| {
            s.change(|r| {
                r.query.sort = sort.as_ref().map(|v| v.key.to_string()).unwrap_or_default();
                r.query.descending = sort
                    .as_ref()
                    .is_some_and(|v| v.direction == DataTableSortDirection::Descending);
                r.start = 0;
            })
        });
        if let Some(table) = c.table_ref.api::<DataTableApi>() {
            table.scroll_to_row(0, Some(false));
        }
    };
    let table = data_table()
        .component_ref(&c.table_ref)
        .flex_1()
        .font_size(px(13.))
        .row_height(move || px(crate::presentation::ROW_HEIGHT))
        .header_height(px(32.))
        .classes(move || crate::presentation::table_classes_for(c.details.get()))
        .columns(table_columns)
        .row_classes(move || {
            let menu_uid = menu.and_then(|m| m.menu_uid());
            c.snapshot.with(|s| {
                s.page
                    .iter()
                    .map(|p| {
                        // Every row and the header reserve this 3pt lane
                        // (`table_classes`); attention only colours it, so no
                        // cell moves out of its column.
                        let lane = match p.attention(worker::now()) {
                            Some(a) => format!(
                                "border-l-[{}]",
                                hex(if a == Attention::Recovered {
                                    theme::warning()
                                } else {
                                    theme::danger()
                                })
                            ),
                            None => String::new(),
                        };
                        let wash = flashes.with(|m| m.get(&p.uid).copied()).map(|step| {
                            let tone = crate::presentation::status_tone(&resource_status(p));
                            format!(
                                " bg-[{}]",
                                hex(tone.opacity(match step {
                                    3 => 0.16,
                                    2 => 0.10,
                                    _ => 0.05,
                                }))
                            )
                        });
                        let lane = format!("{lane}{}", wash.unwrap_or_default());
                        // A row whose menu is open keeps an inset accent outline,
                        // distinct from the selection fill (finding N10).
                        if menu_uid.as_deref() == Some(p.uid.as_str()) {
                            format!("{lane} ring-2 ring-inset ring-[{}]", hex(theme::primary()))
                                .into()
                        } else {
                            lane.into()
                        }
                    })
                    .collect::<Vec<_>>()
            })
        })
        .data(move || {
            c.snapshot
                .with(|snapshot| rows(snapshot, c.live_mode.get(), now.get()))
        })
        .data_start(move || c.snapshot.with(|s| s.start as u32))
        .row_count(move || Some(c.snapshot.with(|s| s.count as u32)))
        .loading(move || {
            c.snapshot.with(|s| !s.ready)
                || (c.live_mode.get()
                    && c.kube_view
                        .with(|v| v.resources_loading && v.rows.is_empty()))
        })
        .selection(move || {
            let mut sel = DataTableSelection::default();
            sel.row = c.snapshot.with(|s| s.selected_index.map(|i| i as u32));
            Some(sel)
        })
        .column_selectable(false)
        .sort(c.sort)
        .accessibility_label(move || {
            Some(SharedString::from(
                if c.resource_kind.get() == kithscope_kube::Kind::Pods {
                    "Pods"
                } else {
                    "Deployments"
                },
            ))
        })
        .render_cell_reactive(move |value| cells(c, value))
        .empty(
            view()
                .p(px(30.))
                .items_center()
                .gap(px(8.))
                .child(
                    text(move || {
                        if !c.live_mode.get() && !c.developer_fixtures {
                            "No cluster connected"
                        } else if c.live_mode.get()
                            && c.kube_view.with(|v| {
                                matches!(
                                    v.resource_state.as_ref(),
                                    Some(
                                        kithscope_kube::State::Degraded(_)
                                            | kithscope_kube::State::Stale(_)
                                            | kithscope_kube::State::Capacity(_)
                                    )
                                )
                            })
                        {
                            // The list notice above already names the failure.
                            ""
                        } else {
                            // "Match" only when a search or filter narrowed the list.
                            let filtered = c.service.with(|s| {
                                let (_, q) = s.request_scope();
                                !q.text.trim().is_empty()
                                    || !q.status.is_empty()
                                    || q.attention_only
                            });
                            match (
                                c.resource_kind.get() == kithscope_kube::Kind::Pods,
                                filtered,
                            ) {
                                (true, true) => "No pods match",
                                (true, false) => "No pods",
                                (false, true) => "No deployments match",
                                (false, false) => "No deployments",
                            }
                        }
                    })
                    .typeset(TextStyle::Section)
                    .text_color(theme::text),
                )
                .child(caption(move || {
                    if !c.live_mode.get() && !c.developer_fixtures {
                        "Choose a connection, then Connect.".into()
                    } else if c.live_mode.get()
                        && c.kube_view.with(|v| {
                            matches!(
                                v.resource_state.as_ref(),
                                Some(
                                    kithscope_kube::State::Degraded(_)
                                        | kithscope_kube::State::Stale(_)
                                        | kithscope_kube::State::Capacity(_)
                                )
                            )
                        })
                    {
                        String::new()
                    } else if c.service.with(|s| {
                        let (_, q) = s.request_scope();
                        !q.text.trim().is_empty() || !q.status.is_empty() || q.attention_only
                    }) {
                        "Try another name, namespace or status.".into()
                    } else {
                        "None in the selected namespaces.".into()
                    }
                })),
        )
        .on_column_press(move |press: &nsh_base::DataTableColumnPress| {
            if let Some(key) = crate::table_sort::header(&table_columns(), press) {
                advance_sort(Some(&key));
            }
        })
        .on_sort_change(move |v: &Option<DataTableSort>| {
            advance_sort(v.as_ref().map(|s| s.key.as_str()));
        })
        .on_visible_rows_change(move |v: &DataTableRange| {
            c.service.with(|s| s.page(v.start as usize, v.end as usize))
        })
        .on_row_activate(move |row: &u32| {
            // Enter belongs to the table. Its index must still designate the
            // selected UID in the current cluster and query.
            let shown = c.snapshot.get_untracked();
            if c.table_shortcuts.get()
                && c.list_shown.get()
                && !c.logs_expanded.get()
                && !c.ports_keyboard.get()
                && shown.selected_index == Some(*row as usize)
                && let Some(pod) = &shown.selected
                && c.service.with(|s| s.allows_target(&shown, &pod.uid))
            {
                c.details.set(true);
            }
        })
        .on_context_menu(move |event: &nsh_base::DataTableContextMenu| {
            if let (Some(actions), Some(row)) = (actions, event.row) {
                actions.show(c, row, Some(Point::new(event.x, event.y)));
            }
        })
        .on_row_press(move |v: &nsh_base::DataTablePress| {
            let prior = details_prior.replace(None);
            if v.column == Some(12)
                && let Some(actions) = actions
            {
                // Row actions act on their row's captured target; they never
                // open a preview that was not already open.
                if let Some(open) = prior {
                    c.details.set(open);
                }
                actions.show(c, v.row, None);
                return;
            }
            // Pinned NSH custom cells are pointer-inert beneath its hit layer.
            // Route native column presses rather than relying on body buttons.
            if v.column == Some(11)
                && (c.resource_kind.get() == kithscope_kube::Kind::Pods
                    || (c.live_mode.get()
                        && c.resource_kind.get() == kithscope_kube::Kind::Deployments))
            {
                let shown = c.snapshot.get();
                if let Some(pod) = (v.row as usize)
                    .checked_sub(shown.start)
                    .and_then(|index| shown.page.get(index))
                    .cloned()
                {
                    if c.resource_kind.get() == kithscope_kube::Kind::Pods {
                        c.open_logs(pod);
                    } else {
                        c.open_workload_logs(pod);
                    }
                }
                return;
            }
            let shown = c.snapshot.get();
            if c.service.with(|s| s.select_row(v.row as usize, &shown)) {
                if v.clicks == 2
                    && let Some(request) = page_request
                    && let Some(row) = (v.row as usize)
                        .checked_sub(shown.start)
                        .and_then(|index| shown.page.get(index))
                        .cloned()
                {
                    // Selection is published asynchronously. Retain the accepted
                    // displayed UID, never whichever row the next snapshot selects.
                    request.0.set(Some(row));
                    // Focus leaves the list for the retained page. The table's own
                    // double-click handling can refocus it after the region's
                    // focus-out already blurred it, leaving its Escape binding live
                    // over the hidden list; blur it with the navigation.
                    c.blur_table();
                } else {
                    c.details.set(true);
                    c.focus_table();
                }
            }
        })
        .on_selection_change(move |v: &Option<DataTableSelection>| {
            if let Some(row) = v.and_then(|v| v.row) {
                // Remember whether a preview was open, so a row's "…" press
                // (which the table also selects) can leave it as it was.
                details_prior.replace(Some(c.details.get_untracked()));
                if c.service
                    .with(|s| s.select_row(row as usize, &c.snapshot.get()))
                {
                    c.details.set(true);
                }
            } else {
                c.service.with(|s| s.clear_selection());
            }
        });
    view()
        .flex_1()
        .flex_row()
        .label("Application shell")
        .bg(theme::background)
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::text)
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .label("Resource main")
                .on_layout(move |f: &Bounds<Points>| c.workspace_height.set(f.size.height.0))
                .child(header.style_when(
                    move || {
                        c.generic_route.get()
                            || c.overview_open.get()
                            || c.settings_open.get()
                            || c.connections_open.get()
                            || c.edit.open.get()
                            || c.detail_full.get()
                            || c.logs_expanded.get()
                    },
                    |s| s.invisible(),
                ))
                // Retained or cached rows are on screen while a newer list
                // arrives: one quiet accent line under the header, no "Loading".
                .child(view().h(px(0.)).flex_shrink_0().child(dynamic(move || {
                    let refreshing = c.live_mode.get()
                        && !c.generic_route.get()
                        && c.kube_view
                            .with(|v| v.resources_loading && !v.rows.is_empty());
                    refreshing.then(|| {
                        view()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(-2.))
                            .h(px(2.))
                            .bg(|| theme::accent().opacity(0.5))
                            .label("Refreshing list")
                    })
                })))
                .child(list_notice(c))
                .child(
                    view()
                        .flex_1()
                        .style_when(
                            move || {
                                c.generic_route.get()
                                    || c.overview_open.get()
                                    || c.settings_open.get()
                                    || c.connections_open.get()
                                    || c.edit.open.get()
                                    || c.detail_full.get()
                                    || c.logs_expanded.get()
                            },
                            |s| s.invisible(),
                        )
                        .on_layout(move |f: &Bounds<Points>| c.workspace_width.set(f.size.width.0))
                        .child(
                            view()
                                .flex_1()
                                .element_ref(&c.table_region_ref)
                                .focusable(true)
                                .label("Resource table workspace")
                                .child(table),
                        ),
                )
                .child(
                    view()
                        .h(move || {
                            // The dock card's height plus its 8pt bottom inset.
                            px(if c.logs_open.get() {
                                c.log_height.get() + 8.
                            } else {
                                0.
                            })
                        })
                        .flex_shrink_0(),
                )
                .child(dock(c))
                .child(inspector(c, true))
                .child(inspector(c, false)),
        )
        .child(actions.map(|actions| crate::resource_actions::surface(c, actions)))
        .child(crate::editing::panel(c))
}
fn heading(label: &'static str) -> impl IntoElement {
    text(label)
        .typeset(TextStyle::Label)
        .text_color(theme::muted)
        .mt(px(12.))
        .mb(px(8.))
}
fn fact(label: &'static str, value: String) -> impl IntoElement {
    fact_row(label, value)
}
fn live_details(c: State, pod: &PodRow, tab: u8) -> impl IntoElement {
    let uid = stored(pod.uid.clone());
    let content = move || {
        c.kube_view.with(|v| {
            if v.detail_uid.as_ref() != Some(&uid.get()) {
                return "Loading selected UID…".to_string();
            }
            match tab {
                1 => v.events.to_string(),
                2 => v.yaml.to_string(),
                _ => v.detail_text.to_string(),
            }
        })
    };
    let ready = move || {
        c.kube_view
            .with(|v| v.detail_uid.as_ref() == Some(&uid.get()) && !v.yaml.is_empty())
    };
    if tab == 2 {
        view()
            .w_full()
            .min_w(px(0.))
            .child(crate::editing::document_toolbar(
                content,
                ready,
                button()
                    .app_class(crate::presentation::outlined_control_class)
                    .h(px(30.))
                    .px(px(6.))
                    .accessibility_label("Edit selected resource YAML")
                    .disabled(move || !ready())
                    .on_press(move || {
                        if ready()
                            && let Some(target) = c
                                .kube_view
                                .with(|v| v.targets.iter().find(|t| t.uid == uid.get()).cloned())
                        {
                            c.edit.begin(c, target);
                        }
                    })
                    .child(control_content(0.).child(text("Edit").typeset(TextStyle::Caption))),
            ))
            // The inspector's header, tabs and toolbars take about 250pt.
            .child(crate::editing::yaml_view(
                content,
                "Resource YAML",
                move || c.workspace_height.get() - 16. - 250.,
                // Built only while the inspector's YAML tab is shown.
                || true,
            ))
            .into_element()
    } else if tab == 0 {
        crate::resource_overview::render(c, pod.clone()).into_element()
    } else {
        crate::resource_overview::events(c, pod.uid.clone()).into_element()
    }
}

/// The inspector card, or (`card == false`) the background strip that masks
/// the table's trailing 8pt gutter beside it, so no row glyph shows there.
fn inspector(c: State, card: bool) -> impl IntoElement {
    let selected = computed(move || c.snapshot.with(|s| s.selected.clone()));
    // The card is built per resource. A row update (metrics every 15 s, a watch
    // event) changes the selected row, never which resource it is: rebuilding
    // on it would reset the reader's scroll, find text and shown values.
    let selected_uid = computed(move || {
        c.snapshot
            .with(|s| s.selected.as_ref().map(|p| p.uid.clone()))
    });
    let motion = crate::surface_motion::SurfaceMotion::new(
        move || {
            c.details.get()
                && selected.get().is_some()
                && !c.detail_full.get()
                && !c.settings_open.get()
                && !c.connections_open.get()
                && !c.generic_route.get()
                && !c.overview_open.get()
                && !c.edit.open.get()
                && !c.logs_expanded.get()
        },
        c.settings,
        crate::presentation::motion::SURFACE_MS,
        crate::presentation::motion::INSPECTOR_TRAVEL,
    );
    dynamic(move || {
        if !motion.present.get()
            || c.detail_full.get()
            || c.settings_open.get()
            || c.connections_open.get()
            || c.generic_route.get()
            || c.overview_open.get()
            || c.edit.open.get()
            || c.logs_expanded.get()
        {
            return None;
        }
        if !card {
            return Some(
                view()
                    .absolute()
                    .right(px(0.))
                    .top(px(0.))
                    .bottom(px(0.))
                    .w(px(8.))
                    .bg(theme::background)
                    .bind_opacity(&motion.opacity)
                    .pointer_events(PointerEvents::None),
            );
        }
        selected_uid.get()?;
        let pod = selected.get_untracked()?;
        let detail = demo::detail(&pod);
        let p = pod.clone();
        // Kithscope Glass: the inspector starts below the 48pt list header, so the list
        // tools and search stay reachable while it is open.
        Some(view().absolute().right(px(8.)).top(px(crate::presentation::space::HEADER + 8.)).bottom(move ||px(8. + if c.logs_open.get(){c.log_height.get() + 8.}else{0.})).w(move ||px(super::bounded_inspector_width(c.inspector_width.get(),c.workspace_width.get())))
            .bind_opacity(&motion.opacity).bind_translate_x(&motion.offset)
            .pointer_events(move ||if motion.open.get(){PointerEvents::Auto}else{PointerEvents::None})
            .accessibility_elements_hidden(move ||!motion.open.get())
            .bg(theme::raised).rounded(px(14.)).border_1().border_color(theme::line).overflow_hidden().app_class("shadow-xl").label(move ||if c.resource_kind.get()==kithscope_kube::Kind::Pods {"Pod details"}else{"Deployment details"})
            .child(view().px(px(crate::presentation::space::INSPECTOR)).pt(px(14.)).pb(px(12.))
                // The name leads; its identity line sits beneath it, as on the
                // resource page, rather than an eyebrow above it.
                .child(view().flex_row().items_start().gap(px(4.)).child(text(pod.name.clone()).min_w(px(0.)).flex_1().mt(px(4.)).typeset(TextStyle::Title).selectable(true))
                    .child(quiet_button("Open resource in tab","maximize-2",move ||{c.blur_table();c.detail_full.set(true);}))
                    .child(quiet_button("Close","x",move ||{c.details.set(false);c.focus_table();})))
                .child(caption({let namespace=pod.namespace.clone();move ||format!("{} · {} / {}",if c.resource_kind.get()==kithscope_kube::Kind::Pods {"Pod"}else{"Deployment"},if c.live_mode.get(){c.kube_view.with(|v|v.context.clone())}else{"fixture-sg-01".into()},namespace)}).min_w(px(0.)).truncate().mt(px(4.)).mb(px(8.)))
                .child({
                    // Kithscope Glass: short facts the row already carries, beside the
                    // pill; both follow the live row in place.
                    let first=pod.clone();
                    let live=computed(move ||selected.get().unwrap_or_else(||first.clone()));
                    let row=move ||live.get();
                    let facts=move ||{
                        let row=row();
                        if c.resource_kind.get()==kithscope_kube::Kind::Pods {
                            let restarts=format!("{} restart{}",row.restarts,if row.restarts==1{""}else{"s"});
                            if row.node.is_empty(){restarts}else{format!("{restarts} · {}",row.node)}
                        } else {
                            // From the snapshot the row came in, as the list's Ready is.
                            let ready=if c.live_mode.get(){c.snapshot.with(|s|s.facts.readiness.get(&row.uid).cloned())}else{Some(demo::ready_text(&row))};
                            ready.filter(|r|r.as_str()!="—").map(|r|format!("{r} ready")).unwrap_or_default()
                        }
                    };
                    let status=computed(move ||resource_status(&row()));
                    view().flex_row().items_center().gap(px(10.)).min_w(px(0.)).child(dynamic(move ||{let status=status.get();let tone=crate::presentation::status_tone(&status);crate::presentation::status_text(status,tone)}))
                        .child(caption(facts).tabular_nums().min_w(px(0.)).flex_shrink(1.).truncate())})
            )
            .child(crate::presentation::section_tabs_counted(&[("Overview",0),("Events",1),("YAML",2)], c.detail_tab, "", 16., move |i|(i==1&&c.live_mode.get()).then(||c.kube_view.with(|v|v.event_items.len()))))
            .child(scroll().flex_1().px(px(16.)).py(px(18.)).child(dynamic(move ||{
                let tab=c.detail_tab.get();
                if c.live_mode.get() {return live_details(c,&p,tab).into_element();}
                // Sample data has no detail read: its facts follow the row.
                let pod=selected.get().unwrap_or_else(||p.clone()); let detail=if pod==p {detail.clone()} else {demo::detail(&pod)};
                if tab==2 {return view().py(px(14.)).child(text(detail.map(|d|d.yaml).unwrap_or_else(||"# Generated compact fixture; full manifest unavailable".into())).font_family("monospace").typeset(TextStyle::Meta)).into_element();}
                if tab==1 {return view().py(px(12.)).gap(px(10.)).child(heading("Events · newest first"))
                    .child(detail.map(|d|d.events.into_iter().map(|e|view().gap(px(5.)).py(px(9.)).border_b_1().border_color(theme::line)
                        .child(text(format!("{} · {} · {}m ago",e.event_type,e.reason,e.last_seen_minutes)).typeset(TextStyle::Caption).text_color(if e.event_type=="Warning"{theme::warning()}else{theme::muted()}))
                        .child(text(e.message).typeset(TextStyle::Caption)).child(caption(format!("{} occurrences · fixture event",e.count)))).collect::<Vec<_>>()).unwrap_or_default())
                    .child(caption("Sample events · no API request")).into_element();}
                let mut body=view().flex_shrink_0().gap(px(0.)).pt(px(16.));
                if let Some(d)=detail.as_ref() && let Some(title)=d.issue_title {let log=pod.clone();body=body.child(view().p(px(12.)).gap(px(9.)).rounded(px(5.)).border_1().border_color(theme::border).bg(if pod.attention(worker::now())==Some(Attention::Recovered){theme::warning_surface()}else{theme::danger_surface()})
                    .child(text(title).typeset(TextStyle::Label).text_color(theme::warning))
                    .child(text(d.issue_message.clone().unwrap_or_default()).typeset(TextStyle::Caption))
                    .child(button().app_class(crate::presentation::control_class).h(px(24.)).accessibility_label("Open sample logs").on_press(move ||c.open_logs(log.clone())).child(control_content(0.).child(text("Open sample logs").typeset(TextStyle::Meta).text_color(theme::selection_text)))));}
                body=body.child(heading("Pod")).child(fact("Namespace",pod.namespace.clone())).child(fact("Node",if pod.node.is_empty(){"Not scheduled".into()}else{pod.node.clone()}))
                    .child(fact("Controlled by",detail.as_ref().map(|d|d.owner_chain.iter().map(|o|format!("{} {}",o.kind,o.name)).collect::<Vec<_>>().join("\n")).filter(|v|!v.is_empty()).unwrap_or_else(||"—".into())))
                    .child(fact("Ready",demo::ready_text(&pod))).child(fact("Restarts",format!("{}{}",pod.restarts,pod.last_restart.map(|t|format!(" · last {} ago",age(t))).unwrap_or_default())))
                    .child(fact_row("Created",{let created=pod.creation_second();move ||created.map_or_else(|| "—".into(), |at|format!("{} ago",age_at(at,c.clock.now())))}));
                if let Some(d)=detail {body=body.child(heading("Containers")).child(d.containers.into_iter().map(move |container|{
                    let logs=pod.clone();let previous=container.last_termination.as_ref().map(|t|format!("Last terminated: {} · exit {} · {}m ago",t.reason,t.exit_code,t.minutes_ago));
                    view().py(px(9.)).gap(px(7.)).border_t_1().border_color(theme::line)
                        .child(view().flex_row().items_center().gap(px(7.)).child(icon("box")).child(text(format!("{}{}",container.name,if container.init{" (init)"}else{""})).typeset(TextStyle::Label).flex_1())
                            .child(caption(if container.ready{"Ready"}else{"Not ready"})))
                        .child(text(format!("{} · {} restarts",container.state,container.restarts)).typeset(TextStyle::Meta))
                        .child(dynamic(move ||previous.clone().map(|p|text(p).typeset(TextStyle::Meta).text_color(theme::warning))))
                        .child(caption(format!("{} · ports {}",container.image,container.ports.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))))
                        .child(button().app_class(crate::presentation::control_class).h(px(24.)).accessibility_label(format!("Logs for container {}",container.name)).on_press(move ||c.open_logs(logs.clone())).child(control_content(0.).child(text("Logs").typeset(TextStyle::Meta).text_color(theme::selection_text))))
                }));} else {let logs=pod.clone();body=body.child(heading("Generated fixture")).child(caption("Compact diagnostic data; container details are unavailable."))
                    .child(button().app_class(crate::presentation::control_class).h(px(28.)).accessibility_label("Open sample logs").on_press(move ||c.open_logs(logs.clone())).child(control_content(0.).child(text("Open sample logs").typeset(TextStyle::Caption))));}
                body.child(caption("Sample data · no cluster connected").mt(px(16.))).into_element()
            })))
            .child(super::details_resize(c.inspector_width,c.workspace_width,c.drag_width,320.)))
    })
}
fn log_resize(c: State) -> impl IntoElement {
    let focused = signal(false);
    let handle = element_ref();
    let drag = stored(250.0_f32);
    let bounded =
        move |height: f32| height.clamp(160., (c.workspace_height.get() - 100.).max(160.));
    effect(move || {
        if focused.get() && !c.generic_route.get() && !c.logs_expanded.get() {
            for (key, delta) in [
                ("up", 10.),
                ("down", -10.),
                ("home", f32::NEG_INFINITY),
                ("end", f32::INFINITY),
            ] {
                on_key_with(
                    key,
                    KeyOptions {
                        when: nsh_core::keymap::When::NotEditing,
                        repeat: true,
                        ..Default::default()
                    },
                    move |_| {
                        c.log_height.set(bounded(c.log_height.get() + delta));
                    },
                );
            }
        }
    });
    view()
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .right(px(0.))
        .h(px(9.))
        .element_ref(&handle)
        .focusable(true)
        .role(AccessibilityRole::Adjustable)
        .label("Resize log dock with keyboard")
        .hint("Up enlarges, Down shrinks, Home minimizes, End maximizes")
        .on_focus(move || focused.set(true))
        .on_blur(move || focused.set(false))
        .on_press(move || handle.focus())
        .style_when(c.logs_expanded, |s| s.invisible())
        .child(
            nsh_base::resize_handle()
                .axis(nsh_core::geometry::Axis::Vertical)
                .edge(nsh_base::HandleEdge::Leading)
                .disabled(c.logs_expanded)
                .accessibility_label(move || {
                    Some(format!("Resize log dock, {:.0} points", c.log_height.get()).into())
                })
                .on_drag_start(move || {
                    handle.focus();
                    drag.replace(c.log_height.get());
                })
                .on_drag_move(move |offset: &Points| {
                    c.log_height.set(bounded(drag.get() - offset.0))
                }),
        )
}

fn dock(c: State) -> impl IntoElement {
    let has_session = computed(move || !c.session.get().is_empty());
    dynamic(move || {
        has_session.get().then(|| {
            use kithscope_core::log_format::{SearchMode, Severity, SeverityFilter, DisplayOptions, TimestampDisplay, HighlightKind};
            let regex=signal(false);
            let severity=signal(SeverityFilter::All);
            let timeline=signal(false);
            let timestamps=signal(if c.settings.get_untracked().hide_timestamps {TimestampDisplay::Hidden}else{TimestampDisplay::Local});
            let structured=signal(true);
            let aggregation=signal(Vec::<String>::new());
            let aggregation_open=signal(false);
            let container_open=signal(false);
            let sources_open=signal(false);
            let workload=signal(None::<Arc<crate::workload_logs::WorkloadView>>);
            effect(move || {
                // A workload session's Pods stay shown while a new generation
                // (container, instance or time) has not published yet.
                if c.log_kind.get().is_empty() || !c.log_live.get() {
                    if workload.get_untracked().is_some() { workload.set(None); }
                    return;
                }
                let next = c.log_view.with(|v| v.workload.clone());
                if let Some(next) = next
                    && workload.with_untracked(|w| w.as_deref() != Some(&next))
                {
                    // The reader names the container the Pods resolved to.
                    if !next.container.is_empty() && c.log_container.get_untracked() != next.container {
                        c.log_container.set(next.container.clone());
                    }
                    workload.set(Some(Arc::new(next)));
                }
            });
            effect(move || {
                // A new Pod keeps the reader owner, but starts with the same
                // display/filter defaults that its former remount supplied. A
                // retained session shown again restores its own.
                let _pod = c.session.get();
                let _shown = c.log_session.get();
                let kept = if c.log_live.get_untracked() { c.kube_service.with(|s| s.published_log_view()) } else { None };
                regex.set(kept.as_ref().is_some_and(|v| v.search_mode == SearchMode::Regex));
                severity.set(kept.as_ref().map_or(SeverityFilter::All, |v| v.severity));
                timestamps.set(match &kept {
                    Some(v) => v.display_options.timestamps,
                    None if c.settings.get_untracked().hide_timestamps => TimestampDisplay::Hidden,
                    None => TimestampDisplay::Local,
                });
                structured.set(kept.as_ref().is_none_or(|v| v.display_options.structured));
                aggregation.set(Vec::new());
                aggregation_open.set(false);
                container_open.set(false);
                sources_open.set(false);
                workload.set(None);
            });
            let visible = move || !c.generic_route.get() && c.logs_open.get() && !c.overview_open.get() && !c.settings_open.get()
                && !c.connections_open.get() && !c.edit.open.get() && !c.detail_full.get();
            let motion=crate::surface_motion::SurfaceMotion::new(visible,c.settings,crate::presentation::motion::SURFACE_MS,crate::presentation::motion::DOCK_TRAVEL);
            effect(move || {
                // Popovers use root overlays, so hiding their trigger's subtree
                // does not close them. Routes and Hide preserve the reader but
                // must dismiss its floating controls.
                if !visible() || !c.log_live.get() {
                    container_open.set(false);
                    aggregation_open.set(false);
                    sources_open.set(false);
                }
            });
            let reader_highlights=signal(Vec::<serde_json::Value>::new());
            let reader_records=signal(Vec::<(u64,u32)>::new());
            let reader_indents=signal(Vec::<[usize;3]>::new());
            // Pods starting, leaving and restarting: drawn between the page's
            // lines at their time, outside the selectable text.
            let reader_markers=signal(Vec::<serde_json::Value>::new());
            let options=move || {
                c.kube_service.with(|s|s.log_action(crate::live::LogAction::SearchOptions {
                    query:c.log_search.get(),mode:if regex.get(){SearchMode::Regex}else{SearchMode::Literal},
                    severity:severity.get(),
                }));
                c.kube_service.with(|s|s.log_action(crate::live::LogAction::Display(DisplayOptions {
                    timestamps:timestamps.get(),pretty_json:false, structured:structured.get(),
                })));
            };
            let reader_text = signal(String::new());
            let reader_selection = signal((0_u32, 0_u32));
            let reader_generation = signal(0_u64);
            let reader_live = stored(false);
            let reader_session = stored(0_u64);
            let reader_reset = signal(0_u64);
            let reset_reader = move || {
                reader_selection.set((0, 0));
                reader_reset.set(reader_reset.get().wrapping_add(1));
            };
            let pause_follow = move || {
                c.log_follow.set(false);
                c.service.with(|s|s.change(|r|r.log_paused=true));
                c.kube_service.with(|s|s.log_action(crate::live::LogAction::Follow(false)));
            };
            let reader_focused = signal(false);
            let search_editing = signal(false);
            let search_composing = signal(false);
            effect(move || {
                if !c.generic_route.get() && (search_editing.get() || reader_focused.get()) && !search_composing.get() && c.logs_expanded.get() && c.logs_open.get() && !c.connections_open.get() && !c.edit.open.get() && !c.settings_open.get() && !c.detail_full.get() {
                    on_key_with("escape", KeyOptions { when: nsh_core::keymap::When::Always, repeat: false, ..Default::default() }, move |_| {
                        c.logs_expanded.set(false);
                        search_editing.set(false);
                        reader_focused.set(false);
                        c.log_search_ref.blur();
                        c.focus_table();
                    });
                }
            });
            effect(move || {
                let (generation, next) = if c.log_live.get() {
                    c.log_view.with(|v|(v.generation, v.text.clone()))
                } else {
                    c.snapshot.with(|v|(v.log_epoch, v.log_tail.clone()))
                };
                if reader_generation.get() != generation || reader_live.get()!=c.log_live.get() || reader_session.get()!=c.log_session.get() {
                    reader_session.replace(c.log_session.get());
                    reader_live.replace(c.log_live.get());
                    reader_generation.set(generation);
                    reset_reader();
                }
                // Freeze the bounded
                // displayed page while selected; ingestion continues in the session.
                let (start, end) = reader_selection.get();
                if start == end {
                    reader_text.set(next);
                    reader_records.set(if c.log_live.get(){c.log_view.with(|v|v.record_starts.clone())}else{vec![]});
                    reader_indents.set(c.log_view.with(|v|v.indents.clone()));
                    reader_markers.set(if c.log_live.get(){c.log_view.with(|v|v.markers.iter().map(|m|
                        serde_json::json!([m.offset,m.name,m.change.verb(),format!("pod{}",m.tint%crate::workload_logs::TINTS)])).collect())}else{vec![]});
                    reader_highlights.set(if c.log_live.get(){c.log_view.with(|v|{
                        // Pod lanes first: a tint and a link naming the Pod's UID.
                        let mut spans:Vec<serde_json::Value>=v.pod_lanes.iter().take(100).map(|lane|{
                            serde_json::json!([lane.range.start,lane.range.end,format!("pod{}",lane.tint%crate::workload_logs::TINTS),lane.uid])
                        }).collect();
                        spans.extend(v.highlights.iter().take(1024-spans.len()).map(|span|{
                        let kind=match span.kind{HighlightKind::Severity(Severity::Error|Severity::Fatal)=>"error",HighlightKind::Severity(Severity::Warn)=>"warn",HighlightKind::Severity(Severity::Info)=>"info",HighlightKind::Severity(_)=>"muted",HighlightKind::JsonKey=>"key",HighlightKind::JsonString=>"string",HighlightKind::JsonNumber=>"number",HighlightKind::Search=>"search",HighlightKind::Source=>"source",_=>"muted"};
                        serde_json::json!([span.range.start,span.range.end,kind])
                    }));
                        spans
                    })}else{vec![]});
                }
            });
            // Kithscope Glass: the utility pane is a raised card inset 8pt inside the
            // reserved dock lane (and inside the panel when expanded).
            view().label("Log workspace").absolute().bottom(px(8.)).left(px(8.)).right(px(8.))
                .bind_opacity(&motion.opacity).bind_translate_y(&motion.offset)
                .pointer_events(move ||if motion.open.get(){PointerEvents::Auto}else{PointerEvents::None})
                .accessibility_elements_hidden(move ||!motion.open.get())
                .h(move ||px(if c.logs_expanded.get(){c.workspace_height.get()-16.}else{c.log_height.get()}))
                .style_when(move || !motion.present.get(),|s|s.invisible())
                .bg(theme::raised).rounded(px(12.)).border_1().border_color(theme::line).overflow_hidden().app_class("shadow-xl")
                .child(crate::log_toolbar::header(c))
                .child(crate::log_toolbar::search(c, reset_reader, options, search_editing, search_composing,
                    crate::log_toolbar::SourceDisplay { regex, severity, timestamps, structured, timeline, aggregation, aggregation_open, container_open, workload, sources_open }))
                .child(crate::log_toolbar::timeline(c, timeline, timestamps, reset_reader))
                .child(dynamic(move || (!c.log_live.get()).then(|| caption(move || c.snapshot.with(|s| format!("{} · {} lines · fixture tail{}", if s.log_stopped {"Stopped"} else {"Streaming"}, s.log_lines, if reader_selection.get().0!=reader_selection.get().1 {" · selection frozen"}else{""}))).px(px(12.)).py(px(3.)))))
                .child(dynamic(move || c.log_view.with(|v| {
                    if !c.log_live.get() { return None; }
                    let mut notices = Vec::new();
                    if !v.navigation_notice.is_empty() { notices.push(v.navigation_notice.clone()); }
                    if v.history_limited { notices.push("History read limit reached. Choose a later start time to see more.".into()); }
                    if !v.search_error.is_empty() { notices.push(format!("{} · previous filter retained",v.search_error)); }
                    if v.evicted>0 { notices.push(format!("{} older lines no longer retained",v.evicted)); }
                    if v.truncated>0 { notices.push(format!("{} lines shortened",v.truncated)); }
                    (!notices.is_empty()).then(|| caption(notices.join(" · ")).text_color(theme::warning).px(px(12.)))
                })))
                .child(dynamic(move || (!c.export_status.get().is_empty()).then(|| caption(move || c.export_status.get()).px(px(12.)))))
                .child(view().flex_1().min_h(px(0.)).px(px(12.)).py(px(6.))
                    .child(crate::log_reader::reader(component_ref(),
                        move ||serde_json::json!({
                            "generation":reader_generation.get(), "reset":reader_reset.get(),
                            "text":reader_text.get(), "follow":c.log_follow.get() && c.log_search.with(|q|q.is_empty()),
                            "records":reader_records.get(), "wrap":c.log_wrap.get(), "highlights":reader_highlights.get(), "indents":reader_indents.get(), "markers":reader_markers.get(),
                            "colors":{"text":hex(theme::text()),"muted":hex(theme::muted()),"error":hex(theme::danger()),"warn":hex(theme::warning()),"info":hex(theme::code()),"key":hex(theme::accent()),"source":hex(theme::accent()),"string":hex(theme::code()),"number":hex(theme::warning()),"search":hex(theme::selection()),"searchText":hex(theme::selection_text()),
                                "pod0":hex(theme::pod_tint(0)),"pod1":hex(theme::pod_tint(1)),"pod2":hex(theme::pod_tint(2)),"pod3":hex(theme::pod_tint(3)),"pod4":hex(theme::pod_tint(4)),"pod5":hex(theme::pod_tint(5))}
                        }),
                        move || crate::log_reader::Layout {expanded:c.logs_expanded.get(), dock_height:c.log_height.get(), workspace_width:c.workspace_width.get(),workspace_height:c.workspace_height.get(), timeline:timeline.get(),visible:visible()},
                        move |event: &NativeEvent| {
                            if event.data["generation"].as_u64()!=Some(reader_generation.get())
                                || event.data["reset"].as_u64()!=Some(reader_reset.get()) {return;}
                            // A UI source action changes the request before the next
                            // worker snapshot poll. Reject callbacks from that interval.
                            let current_generation=if c.log_live.get(){
                                c.kube_service.with(|s|s.log_view().generation)
                            } else {c.service.with(|s|s.log_epoch())};
                            if event.data["generation"].as_u64()!=Some(current_generation){return;}
                            match event.name.as_ref() {
                                "selection" => {
                                    let a=event.data["value"]["start"].as_u64();
                                    let b=event.data["value"]["end"].as_u64();
                                    if let (Some(a),Some(b))=(a,b) {
                                        // The selected page can precede a newer publication;
                                        // an in-flight prop may contain a newer, shorter page.
                                        if a<=b && b<=32*1024 {
                                            reader_selection.set((a as u32,b as u32));
                                            if a!=b {pause_follow();}
                                        }
                                    }
                                }
                                "focus" => {reader_focused.set(event.data["value"].as_bool().unwrap_or(false));}
                                "pod" => {
                                    // A Pod lane: show only that Pod of this session.
                                    if let Some(uid)=event.data["value"].as_str()
                                        && workload.with(|w|w.as_ref().is_some_and(|w|w.pods.iter().any(|p|p.uid==uid))) {
                                        c.kube_service.with(|s|s.log_action(crate::live::LogAction::OnlyPod(Some(uid.to_owned()))));
                                    }
                                }
                                "escape" => {
                                    if c.generic_route.get()||c.connections_open.get()||c.edit.open.get()||c.settings_open.get()||c.detail_full.get(){return;}
                                    if c.logs_expanded.get() {c.logs_expanded.set(false);}
                                    reader_focused.set(false);
                                    c.focus_table();
                                }
                                _ => {}
                            }
                        })))
                .child(dynamic(move || c.log_live.get().then(|| crate::log_toolbar::paging(c, severity, options, reset_reader, move || reader_selection.get().0!=reader_selection.get().1))))
                // Last child keeps the drag band above the toolbar's hit surface.
                .child(log_resize(c))
        })
    })
}

/// The list's failure, above the rows: what failed and how old the rows are.
fn list_notice(c: State) -> impl IntoElement {
    let expanded = signal(false);
    // Keep the pressed button mounted when another resource publishes a
    // snapshot. A new connection or list must still replace its actions.
    let content = computed(move || {
        let covered = c.generic_route.get()
            || c.overview_open.get()
            || c.settings_open.get()
            || c.connections_open.get()
            || c.edit.open.get()
            || c.detail_full.get()
            || c.logs_expanded.get();
        if covered || !c.live_mode.get() {
            return None;
        }
        let plural = if c.resource_kind.get() == kithscope_kube::Kind::Deployments {
            "deployments"
        } else {
            "pods"
        };
        let (epoch, generation, notice) = c.kube_view.with(|v| {
            let notice = v.list_notice(plural, crate::worker::now()).or_else(|| {
                (!v.namespace_error.is_empty()).then(|| crate::live::ListNotice {
                    title: "Cannot load namespace choices".into(),
                    detail: v.namespace_error.clone(),
                    trust: "You can still enter a namespace you have permission to read.".into(),
                    danger: false,
                })
            })?;
            Some((v.epoch, v.generation, notice))
        })?;
        let actions = crate::sign_in::Controller::notice_actions(c);
        Some((epoch, generation, notice, actions))
    });
    dynamic(move || {
        let (_, _, notice, actions) = content.get()?;
        let watch_denied = notice.title.starts_with("Cannot watch ");
        let danger = notice.danger;
        Some(
            view()
                .label("List notice")
                .flex_row()
                .items_start()
                .gap(px(10.))
                .ml(px(12.))
                // Wrap beside an open inspector instead of running under it.
                .mr(move || {
                    px(12.
                        + if c.details.get() && c.snapshot.with(|s| s.selected.is_some()) {
                            super::bounded_inspector_width(
                                c.inspector_width.get(),
                                c.workspace_width.get(),
                            ) + 8.
                        } else {
                            0.
                        })
                })
                .mt(px(8.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(move || {
                    if danger {
                        theme::danger_surface()
                    } else {
                        theme::warning_surface()
                    }
                })
                .child(icon("triangle-alert").mt(px(1.)).text_color(move || {
                    if danger {
                        theme::danger()
                    } else {
                        theme::warning()
                    }
                }))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(
                            text(if watch_denied {
                                format!("Live updates denied · {}", notice.trust)
                            } else {
                                notice.title
                            })
                            .typeset(TextStyle::BodyStrong)
                            .selectable(true),
                        )
                        .child(
                            text(notice.detail)
                                .style_when(move || watch_denied && !expanded.get(), |s| s.hidden())
                                .typeset(TextStyle::Caption)
                                .text_color(theme::muted)
                                .selectable(true),
                        )
                        .child(
                            text(notice.trust)
                                .style_when(move || watch_denied, |s| s.hidden())
                                .typeset(TextStyle::Caption)
                                .text_color(theme::text)
                                .selectable(true),
                        ),
                )
                .child(watch_denied.then(|| {
                    button()
                        .app_class(crate::presentation::control_class)
                        .accessibility_label("Watch error details")
                        .on_press(move || expanded.set(!expanded.get()))
                        .child(text(move || {
                            if expanded.get() {
                                "Hide details"
                            } else {
                                "Details"
                            }
                        }))
                }))
                .children(actions.into_iter().map(|(label, action)| {
                    // The toolbar has its own "Open Terminal".
                    let name = match action {
                        crate::sign_in::NoticeAction::Terminal => {
                            "Open Terminal for sign-in".to_owned()
                        }
                        _ => label.clone(),
                    };
                    button()
                        .app_class(outlined_control_class)
                        .h(px(28.))
                        .px(px(10.))
                        .flex_shrink_0()
                        .accessibility_label(name)
                        .on_press(move || c.sign_in.act(c, action))
                        .child(control_content(0.).child(text(label).typeset(TextStyle::Caption)))
                })),
        )
    })
}

#[cfg(test)]
mod notice_tests {
    use super::*;
    use kithscope_kube::{Error, ErrorKind, State as ListState};

    #[component]
    fn NoticeFixture() -> impl IntoElement {
        let mut c = crate::create_state(false, true);
        // Drive this component directly, independently of the service poller.
        c.live_mode = signal(true);
        c.kube_view = signal(Arc::new(crate::live::View {
            resource_state: Some(ListState::Stale(Error {
                kind: ErrorKind::Authentication,
                message: "AWS profile p: EKS rejected the token.".into(),
                retry_after: None,
            })),
            ..Default::default()
        }));
        view().child(list_notice(c)).child(
            button()
                .accessibility_label("Publish snapshot")
                .on_press(move || {
                    let mut next = c.kube_view.get().as_ref().clone();
                    next.revision += 1;
                    match next.revision {
                        1 => next.metrics = crate::overview_metrics::Status::Available,
                        2 => next.generation += 1,
                        3 => next.epoch += 1,
                        _ => next.resource_state = Some(ListState::Ready),
                    }
                    c.kube_view.set(Arc::new(next));
                })
                .child(text("Publish snapshot")),
        )
    }

    #[test]
    fn sign_in_button_survives_metrics_refresh_but_never_crosses_a_list_or_connection() {
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_core::element::Root::of::<NoticeFixture>(),
        ))
        .unwrap();
        app.first_render().unwrap();
        let check = "label:Check AWS credentials";
        app.wait_for(check).unwrap();
        let button = app.screen().id(check).unwrap();
        app.press("label:Publish snapshot").unwrap();
        assert_eq!(app.screen().id(check).unwrap(), button);
        app.press("label:Publish snapshot").unwrap();
        let new_list = app.screen().id(check).unwrap();
        assert_ne!(new_list, button);
        app.press("label:Publish snapshot").unwrap();
        assert_ne!(app.screen().id(check).unwrap(), new_list);
        app.press("label:Publish snapshot").unwrap();
        assert!(!app.screen().matches(check).unwrap());
    }
}

#[cfg(test)]
mod cell_metadata_tests {
    use super::*;

    #[test]
    fn retained_metadata_observes_time_expiry_and_rejects_replaced_or_off_page_slots() {
        let mut pod = demo::pods(3_000).remove(0);
        pod.restarts = 1;
        pod.last_restart = Some(2_000);
        let mut shown = Snapshot {
            start: 100,
            count: 101,
            page: vec![pod.clone()],
            ..Default::default()
        };
        let mut cell = DataTableCell::default();
        cell.row = 100;
        cell.key = "status".into();
        cell.text = "Running".into();
        let before = cell_metadata(&cell, &shown, true, 3_800).unwrap();
        let after = cell_metadata(&cell, &shown, true, 3_801).unwrap();
        assert!(before.recovered);
        assert!(!after.recovered);
        assert_ne!(
            before, after,
            "Equal PodRows must not suppress an expired indicator"
        );
        cell.row = 99;
        assert!(cell_metadata(&cell, &shown, true, 3_000).is_none());
        cell.row = 101;
        assert!(cell_metadata(&cell, &shown, true, 3_000).is_none());
        cell.row = 100;
        cell.key = "logs".into();
        cell.text = pod.uid.clone().into();
        assert_eq!(
            cell_metadata(&cell, &shown, true, 3_000).unwrap().uid,
            pod.uid
        );
        shown.page[0].uid = "replacement-uid".into();
        assert!(cell_metadata(&cell, &shown, true, 3_000).is_none());
        cell.text = "replacement-uid".into();
        assert_eq!(
            cell_metadata(&cell, &shown, true, 3_000).unwrap().name,
            pod.name
        );
        cell.row = 99;
        assert!(cell_metadata(&cell, &shown, true, 3_000).is_none());
    }
}
