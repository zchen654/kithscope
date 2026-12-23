//! Typed presentation boundary. Credentials, Kubernetes objects, drafts and log
//! storage never enter the JS VM. Native widgets use the existing Rust services.
use crate::{appearance, workspace};
use nsh_core::prelude::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum WorkspaceAction {
    #[default]
    Overview,
    Pods,
    Deployments,
    Settings,
    Connections,
    Logs,
    Shell,
    SelectTab,
    CloseTab,
    Investigate,
    Resource,
    RefreshResource,
    EditResource,
    ResourceLogs,
    ResourceShell,
    ResourceAttach,
    OpenRelated,
    /// Open what a resource page's field names (`related` is its 1-based
    /// link in the page's detail model).
    OpenLink,
    Connect,
    CloseUtility,
    CloseSettings,
    /// Overview's named issue: open its list with that UID inspected.
    InspectIssue,
    /// Reopen the kept native resource draft.
    ResumeDraft,
    /// Close the kept draft's tab: discard a clean draft, or reopen it and
    /// ask before losing local changes.
    CloseDraft,
    /// Show or hide a resource page's literal environment values.
    ShowValues,
    HideValues,
    /// Port forwards (`tabId` is the forward's id): stop one (kept in
    /// Recent), stop all, start a recent one again, start a failed one again
    /// on its origin, and forget one.
    ForwardStop,
    ForwardStopAll,
    ForwardRestart,
    ForwardRetry,
    ForwardForget,
    /// Opens the user's terminal on the connection's context (`namespace`, else
    /// the Pods and Deployments scope when it is one namespace).
    OpenTerminal,
    /// Puts that terminal's `export KUBECONFIG=…` on the clipboard instead.
    CopyTerminalEnv,
    /// The connection failure's recovery (`tabId` is its 0-based index in
    /// `WorkspaceView.sign_in`, `related` its label): "Sign in with AWS",
    /// Try again, …
    SignIn,
}
/// The last Open Terminal outcome worth saying: a failure, or a copy.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct TerminalNotice {
    pub id: u32,
    pub text: String,
    pub failed: bool,
}
impl TerminalNotice {
    pub(crate) fn show(notice: Signal<Option<Self>>, text: String, failed: bool) {
        let id = notice.get_untracked().map_or(1, |n| n.id.wrapping_add(1));
        notice.set(Some(Self { id, text, failed }));
    }
}

#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WorkspaceCommand {
    pub sequence: u32,
    pub action: WorkspaceAction,
    pub tab_id: Option<u32>,
    pub container: Option<String>,
    pub previous: Option<bool>,
    pub related: Option<String>,
    /// Open Terminal's namespace; empty for the context's own.
    pub namespace: Option<String>,
}
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WorkTabView {
    pub id: u32,
    pub title: String,
    /// Original resource scope and identity for the retained tab's tooltip.
    pub context: String,
    pub route: WorkspaceAction,
    pub shell_id: Option<u32>,
}
/// A saved reference's opaque session key and display metadata, never its path.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SavedConnectionView {
    pub id: u32,
    pub name: String,
    pub context: String,
    /// Flavour badge ("EKS") and tint key; empty when unknown.
    pub badge: String,
    pub tint: String,
    /// The kubeconfig file, as `~/.kube/config`.
    pub file: String,
    /// Region and account, or server, for the picker and Overview.
    pub detail: String,
    /// AWS account when reported by the selected context.
    pub account: Option<String>,
    /// The selected namespace or a summary of a multi-namespace scope.
    pub scope: String,
    /// Position among recent connections (1 = newest); 0 when not recent.
    pub recent: u32,
    /// Unix seconds of the last connection, if recorded.
    pub last_used: Option<u64>,
    /// The browsing connection's context.
    pub live: bool,
}
/// A native list's unfiltered size on this connection, for the sidebar. Pods
/// and Deployments update in place while their watches run; a list dropped for
/// the memory budget keeps its last known count.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ListCountView {
    pub total: u32,
    /// Rows needing attention in the same scope (Pods), as Needs attention counts them.
    pub issues: u32,
}
/// Bounded worker summaries, never full resource objects or invented metric zeroes.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct OverviewView {
    pub scope_key: String,
    pub metrics: String,
    pub scope: String,
    pub kind: String,
    pub fixture: bool,
    pub loading: bool,
    pub total: Option<u32>,
    pub ready: Option<u32>,
    pub active_issues: Option<u32>,
    pub recovered: Option<u32>,
    /// Bounded named issues from the current query, active first.
    pub issues: Vec<OverviewIssueView>,
    pub states: Vec<OverviewCountView>,
    pub namespaces: Vec<OverviewCountView>,
    pub usage: crate::overview_metrics::Summary,
}
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct OverviewCountView {
    pub label: String,
    pub count: u32,
}
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct OverviewIssueView {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub recovered: bool,
}
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WorkspaceView {
    pub connection: String,
    pub connections: Vec<SavedConnectionView>,
    pub status: String,
    pub session: String,
    pub settings: bool,
    pub editing: bool,
    /// The browsing connection's state in words, empty while disconnected.
    pub connection_state: String,
    /// The kept native draft's resource, empty when none is kept.
    pub native_draft: String,
    /// The kept draft differs from its loaded base.
    pub native_draft_edited: bool,
    /// The app's version, for About.
    pub version: String,
    pub tabs: Vec<WorkTabView>,
    pub resources: Vec<u32>,
    pub active_resource: Option<u32>,
    pub shells: Vec<u32>,
    pub active_shell: Option<u32>,
    pub shell_expanded: bool,
    pub shell_focused: bool,
    pub resource_message: String,
    pub active_tab: Option<u32>,
    pub route: WorkspaceAction,
    pub overview: OverviewView,
    /// Port forwards: running or failed, and stopped ones kept to restart.
    pub forwards: Vec<crate::forwards::ForwardView>,
    pub recent_forwards: Vec<crate::forwards::RecentForwardView>,
    /// Pods and Deployments sizes for the sidebar, once known on this connection.
    pub pod_count: Option<ListCountView>,
    pub deployment_count: Option<ListCountView>,
    pub reduce_motion: bool,
    /// Solid chrome and menus instead of glass (Settings › Reduce transparency).
    pub reduce_transparency: bool,
    pub terminal_notice: Option<TerminalNotice>,
    /// The connection failure's recoveries, as the list notice offers them;
    /// empty when there is none.
    pub sign_in: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Props)]
pub struct WorkspaceProps {
    /// Ordered UI intent; repeated sequences and unknown tab keys are rejected.
    pub command: Prop<Option<WorkspaceCommand>>,
    /// A TSX page or command palette covers the native work area.
    pub work_area_covered: Prop<bool>,
    /// TSX composes the shell and places retained native widgets below this owner.
    pub children: Prop<Children>,
}
#[derive(Debug, Clone, PartialEq, Event)]
pub enum WorkspaceEvent {
    /// Small accepted read model; excludes credentials, resource bodies and log buffers.
    Change(WorkspaceView),
}
pub(crate) fn bundle() -> nsh_engine::Bundle {
    // Only application-owned bytecode compiled for this exact pinned runtime.
    let mut bundle = unsafe {
        nsh_engine::Bundle::bytecode(include_bytes!("../../../ui/Workspace.qbc").to_vec())
    };
    let mut capabilities = nsh_core::access::Capabilities::default();
    capabilities.clipboard = true;
    capabilities.picker = true;
    // NSH gates the menu bar, quitting and window commands behind it (⌘W
    // hides the window; the app menu's items; the Dock reopen).
    capabilities.application = true;
    // Web pages only, opened on an explicit press (a forward's address, a
    // credential plugin's sign-in page).
    let mut open_url = nsh_core::access::OpenUrlGrant::default();
    open_url.schemes = vec!["https".into(), "http".into()];
    capabilities.open_url = Some(open_url);
    bundle.policy.declared = Some(capabilities.clone());
    bundle.policy.granted = Some(capabilities);
    bundle.app_id = Some(crate::APP_ID.into());
    // The window the user sees. Since NSH 0.7 the runner's own title and size
    // belong to the hidden app host (as `ui/nsh.json` `"window"`).
    bundle.with_main_window(Some(r#"{"title":"Kithscope"}"#))
}

/// The bundle the app runs: [`bundle`] with the window's launch size, which
/// headless tests leave to their own viewport.
pub(crate) fn app_bundle() -> nsh_engine::Bundle {
    bundle().with_main_window(Some(
        r#"{"title":"Kithscope","defaultSize":{"width":1440,"height":900}}"#,
    ))
}

/// What a Logs tab names: the shown session from the reader's own state,
/// another from its kept tab. None for an empty Logs page.
fn log_tab(c: crate::workspace::State, id: u64) -> Option<crate::workspace::LogTab> {
    if id == c.log_session.get() {
        let title = c.session.get();
        return (!title.is_empty()).then(|| crate::workspace::LogTab {
            session: id,
            title,
            target: c.session_target.get(),
            kind: c.log_kind.get(),
            origin: c.log_origin_name.get(),
            containers: Vec::new(),
            container: String::new(),
            previous: false,
            follow: false,
            search: String::new(),
        });
    }
    c.log_tabs
        .with(|tabs| tabs.iter().find(|t| t.session == id).cloned())
}

fn action_for(kind: crate::tabs::Kind) -> WorkspaceAction {
    match kind {
        crate::tabs::Kind::Pods => WorkspaceAction::Pods,
        crate::tabs::Kind::Deployments => WorkspaceAction::Deployments,
        crate::tabs::Kind::Logs(_) => WorkspaceAction::Logs,
        crate::tabs::Kind::Shell(_) => WorkspaceAction::Shell,
        crate::tabs::Kind::Resource(_) => WorkspaceAction::Resource,
    }
}

#[derive(Clone, Default)]
struct ListState {
    worker: crate::worker::BrowserState,
    sort: Option<nsh_base::DataTableSort>,
    first: u32,
    inspector: bool,
}
/// Switches the Pods/Deployments browser to `kind` within the current namespace
/// scope, retaining search, sort and position for the kind.
fn switch_list_kind(
    c: crate::workspace::State,
    lists: Stored<[Option<ListState>; 2]>,
    restoring: Stored<Option<ListState>>,
    kind: kithscope_kube::Kind,
    attention_only: bool,
) {
    if c.resource_kind.get_untracked() == kind {
        return;
    }
    let previous = ListState {
        worker: c.service.with(|s| s.browser_state()),
        sort: c.sort.get_untracked(),
        first: c
            .table_ref
            .api::<nsh_base::DataTableApi>()
            .map_or(0, |t| t.visible_rows().start),
        inspector: c.details.get_untracked(),
    };
    lists.with(|lists| lists[list_index(c.resource_kind.get_untracked())] = Some(previous));
    let mut saved = lists
        .with(|lists| lists[list_index(kind)].clone())
        .unwrap_or_default();
    let namespaces = c
        .spaces
        .with_untracked(|spaces| spaces.iter().map(ToString::to_string).collect::<Vec<_>>());
    if saved.worker.query.namespaces != namespaces {
        saved.worker.query.namespaces = namespaces;
        saved.worker.selected = None;
        saved.first = 0;
        saved.inspector = false;
    }
    if attention_only {
        saved.worker.query.attention_only = true;
    }
    c.resource_kind.set(kind);
    c.query_text.set(saved.worker.query.text.clone());
    c.status_filter.set(saved.worker.query.status.clone());
    c.attention.set(saved.worker.query.attention_only);
    c.sort.set(saved.sort.clone());
    c.query();
    c.service.with(|s| {
        s.change(|r| {
            r.query = saved.worker.query.clone();
            r.start = saved.first as usize;
        })
    });
    restoring.replace(Some(saved));
}

fn list_index(kind: kithscope_kube::Kind) -> usize {
    if kind == kithscope_kube::Kind::Pods {
        0
    } else {
        1
    }
}
fn bounded(s: &str) -> String {
    s.chars().take(256).collect()
}
/// Retained Rust widgets and services used by the native TSX workspace.
#[component]
pub fn Workspace(props: WorkspaceProps, cx: Scope<WorkspaceEvent>) -> impl IntoElement {
    // Tests choose the large dataset, the demo cluster or no fixtures (a
    // normal first start) per app start.
    #[cfg(test)]
    let fixtures = !tests::TEST_FRESH.load(std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(test))]
    let fixtures = std::env::var_os("KITHSCOPE_DEVELOPER_FIXTURES").is_some();
    #[cfg(test)]
    let demo = tests::TEST_DEMO.load(std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(test))]
    let demo = fixtures;
    let c = crate::create_state(demo, fixtures);
    provide_context(c);
    let shells = crate::pod_shell::Controller::new();
    provide_context(shells);
    let forwards = crate::forwards::Controller::new();
    provide_context(forwards);
    provide_context(crate::resource_operations::Controller::new());
    provide_context(crate::resource_workflow::Controller::new(
        c.kube_service.with(|s| s.edit_runtime()),
        c.clock,
    ));
    let pages = crate::resource_pages::Controller::new();
    provide_context(pages);
    effect(move || {
        if let Some(target) = c.edit.applied.get() {
            c.edit.applied.set(None);
            pages.refresh_applied(c, &target);
        }
    });
    let page_request = crate::resource_actions::PageRequest(signal(None));
    provide_context(page_request);
    let related_request = crate::resource_actions::RelatedRequest(signal(None));
    provide_context(related_request);
    let connection_views = signal(Vec::<SavedConnectionView>::new());
    // The browsing connection's (path, context). The service is not reactive:
    // follow each published view's epoch, so a switch between two connections
    // moves the live mark (and the sidebar's badge) without recomputing the
    // views on every refresh.
    let live_connection = signal(None::<(String, String)>);
    effect(move || {
        c.kube_view.with(|v| v.epoch);
        let live = crate::connections_ui::live_key(c);
        if live_connection.with_untracked(|known| *known != live) {
            live_connection.set(live);
        }
    });
    effect(move || {
        let catalog = c.connections.get();
        let listed = c
            .kubeconfigs
            .with(|read| crate::connections_ui::listed(&catalog, read));
        let live = live_connection.get();
        let views: Vec<SavedConnectionView> = listed
            .iter()
            .filter(|l| !l.hidden)
            .map(|l| {
                let recent = catalog
                    .recent
                    .iter()
                    .enumerate()
                    .find(|(_, r)| r.path == l.entry.path && r.context == l.entry.context);
                SavedConnectionView {
                    id: l.id,
                    name: bounded(&l.entry.name),
                    context: bounded(&l.entry.context),
                    badge: l.flavour.map(|f| f.badge.into()).unwrap_or_default(),
                    tint: l.flavour.map(|f| f.key.into()).unwrap_or_default(),
                    file: l
                        .entry
                        .cloud
                        .as_ref()
                        .map(|s| {
                            format!(
                                "{} · {}",
                                s.profile.provider.code(),
                                if s.profile.method == kithscope_kube::auth::cloud::Method::Cli {
                                    "CLI"
                                } else {
                                    "Browser"
                                }
                            )
                        })
                        .unwrap_or_else(|| crate::connections_ui::file_label(&l.file)),
                    detail: bounded(&l.short),
                    account: l.account.clone(),
                    scope: bounded(&crate::connections_ui::scope_label(&l.entry)),
                    recent: recent.map_or(0, |(i, _)| i as u32 + 1),
                    last_used: l
                        .entry
                        .last_used
                        .or_else(|| recent.and_then(|(_, r)| r.used_at)),
                    live: live
                        .as_ref()
                        .is_some_and(|(p, x)| *p == l.entry.path && *x == l.entry.context),
                }
            })
            .collect();
        // Opening the picker rereads the kubeconfigs; an unchanged list must not
        // resend the workspace model (or rebuild the open menu's rows).
        if connection_views.with_untracked(|v| *v != views) {
            connection_views.set(views);
        }
    });
    let lists = stored([None::<ListState>, None]);
    let restoring = stored(None::<ListState>);
    let tabs = signal(crate::tabs::Tabs::default());
    // Settings is a page in the workspace, not a work tab: it covers the content
    // while open, and the active tab stays where it was, ready to return to.
    effect(move || {
        let shown = c.snapshot.get();
        let kind = c.resource_kind.get();
        let live_generation = c.kube_view.with(|v| v.generation);
        let Some(saved) = restoring.get() else {
            return;
        };
        // A live list can be ready at once after a switch; wait until its rows
        // reached the browser worker too, not just the service.
        if !c.service.with(|s| s.current_snapshot(&shown))
            || c.live_mode.get()
                && (!c.kube_service.with(|s| s.scope_ready(kind))
                    || c.kube_service.with(|s| s.view().generation) != live_generation)
        {
            return;
        }
        restoring.replace(None);
        if shown.query != saved.worker.query {
            return;
        }
        c.service.with(|s| s.restore_selection(&saved.worker));
        c.details
            .set(saved.inspector && saved.worker.source_epoch == shown.source_epoch);
        if shown.count > 0
            && let Some(table) = c.table_ref.api::<nsh_base::DataTableApi>()
        {
            table.scroll_to_row(
                if saved.worker.source_epoch == shown.source_epoch {
                    saved.first.min((shown.count - 1) as u32)
                } else {
                    0
                },
                Some(false),
            );
        }
    });
    // An open Settings page hides Overview as a tab would.
    let overview = computed(move || {
        let page = c.settings_open.get() || c.connections_open.get();
        !page
            && tabs.with(|t| {
                t.active.is_none()
                    || matches!(
                        t.active_kind(),
                        Some(crate::tabs::Kind::Resource(_) | crate::tabs::Kind::Shell(_))
                    )
            })
    });
    effect(move || c.overview_open.set(overview.get()));
    // The Pods or Deployments list is on screen only under its own tab.
    let list_shown = computed(move || {
        tabs.with(|t| {
            matches!(
                t.active_kind(),
                Some(crate::tabs::Kind::Pods | crate::tabs::Kind::Deployments)
            )
        })
    });
    effect(move || c.list_shown.set(list_shown.get()));
    // Only the settled, standalone list receives all its publications from
    // the live service. Other screens and utility sessions keep their cadence.
    effect(move || {
        c.list_events.set(
            c.live_mode.get()
                && list_shown.get()
                && !props.work_area_covered.get()
                && !c.edit.open.get()
                && !c.generic_route.get()
                && !c.settings_open.get()
                && !c.connections_open.get()
                && !c.details.get()
                && !c.detail_full.get()
                && shells.surface.get().id().is_none()
                && !c.logs_open.get()
                && !c.log_live.get()
                && c.kube_view.with(|v| v.connected && !v.resources_loading),
        );
    });
    // Tests move relative times a minute ahead without waiting for one.
    #[cfg(test)]
    on_key_with(
        tests::ADVANCE_CLOCK,
        KeyOptions {
            when: nsh_core::keymap::When::Auto,
            repeat: false,
            ..Default::default()
        },
        move |_| c.clock.advance(60),
    );
    // Overview's warning times advance while it is shown.
    if let Some(workflow) = use_context::<crate::resource_workflow::Controller>() {
        c.clock.follow(move || {
            c.overview_open
                .get()
                .then(|| workflow.warnings_due(c.clock.now()))
                .flatten()
        });
        effect(move || {
            let now = c.clock.now();
            if c.overview_open.get() {
                workflow.reformat_warnings(now);
            }
        });
    }
    effect(move || c.shell_open.set(shells.focused.get().is_some()));
    // A log open takes the single utility position, preserving the hidden shell.
    effect(move || {
        if c.logs_open.get() {
            shells.hide();
        }
    });
    effect(move || {
        let Some((id, expanded)) = shells.requested.get() else {
            return;
        };
        shells.requested.set(None);
        let mut next = tabs.get_untracked();
        let active = next.active;
        if next.open(crate::tabs::Kind::Shell(id)) {
            next.active = active;
            c.settings_open.set(false);
            c.connections_open.set(false);
            c.logs_expanded.set(false);
            c.logs_open.set(false);
            c.detail_full.set(false);
            c.blur_table();
            tabs.set(next);
            shells.show(id, expanded);
        } else {
            shells.close(id);
        }
    });
    let terminal_notice = c.terminal_notice;
    let last_sequence = stored(None::<u32>);
    let workflow = use_context::<crate::resource_workflow::Controller>();
    effect(move || {
        let Some(command) = props.command.get() else {
            return;
        };
        if last_sequence.get() == Some(command.sequence) {
            return;
        }
        last_sequence.replace(Some(command.sequence));
        if command.action == WorkspaceAction::SignIn {
            // Only the button pressed: the failure may have changed since
            // it was drawn, moving another action to its index.
            let actions = crate::sign_in::Controller::notice_actions(c);
            if let Some((_, action)) = command
                .tab_id
                .and_then(|index| actions.into_iter().nth(index as usize))
                .filter(|(label, _)| command.related.as_ref() == Some(label))
            {
                c.sign_in.act(c, action);
            }
            return;
        }
        if matches!(
            command.action,
            WorkspaceAction::OpenTerminal | WorkspaceAction::CopyTerminalEnv
        ) {
            let namespace = match command.namespace {
                Some(namespace) => Some(namespace).filter(|n| !n.is_empty()),
                None => c
                    .spaces
                    .with_untracked(|spaces| (spaces.len() == 1).then(|| spaces[0].to_string())),
            }
            .filter(|n| crate::namespace::valid_namespace(n));
            crate::terminal::open(
                c,
                terminal_notice,
                command.action == WorkspaceAction::CopyTerminalEnv,
                namespace,
            );
            return;
        }
        let mut next = tabs.get_untracked();
        if command.action == WorkspaceAction::SelectTab
            && let Some(crate::tabs::Kind::Shell(id)) = command.tab_id.and_then(|id| next.kind(id))
        {
            c.settings_open.set(false);
            c.connections_open.set(false);
            c.logs_expanded.set(false);
            c.logs_open.set(false);
            c.blur_table();
            shells.show(id, true);
            return;
        }
        if matches!(
            command.action,
            WorkspaceAction::RefreshResource
                | WorkspaceAction::EditResource
                | WorkspaceAction::ResourceLogs
                | WorkspaceAction::ResourceShell
                | WorkspaceAction::ResourceAttach
                | WorkspaceAction::OpenRelated
                | WorkspaceAction::OpenLink
                | WorkspaceAction::ShowValues
                | WorkspaceAction::HideValues
        ) {
            let Some(id) = command.tab_id else {
                return;
            };
            if c.settings_open.get_untracked()
                || c.connections_open.get_untracked()
                || c.edit.open.get_untracked()
            {
                return;
            }
            if next.active_kind() != Some(crate::tabs::Kind::Resource(id)) {
                return;
            }
            if command.action == WorkspaceAction::OpenRelated {
                if let Some(uid) = command.related
                    && let Some(page) = pages.related(c, id, &uid)
                {
                    next.open(crate::tabs::Kind::Resource(page));
                    tabs.set(next);
                    c.logs_expanded.set(false);
                }
            } else if command.action == WorkspaceAction::OpenLink {
                if let (Some(workflow), Some(link)) = (
                    workflow,
                    command.related.as_deref().and_then(|l| l.parse().ok()),
                ) {
                    pages.open_link(workflow, id, link);
                }
            } else if command.action == WorkspaceAction::RefreshResource {
                pages.refresh(c, id);
            } else if matches!(
                command.action,
                WorkspaceAction::ShowValues | WorkspaceAction::HideValues
            ) {
                pages.show_values(id, command.action == WorkspaceAction::ShowValues);
            } else if command.action == WorkspaceAction::ResourceLogs {
                if let Some(name) = command.container {
                    pages.logs(c, id, &name, command.previous.unwrap_or(false));
                } else {
                    // A workload page: every Pod it owns.
                    pages.workload_logs(c, id);
                }
            } else if command.action == WorkspaceAction::ResourceShell {
                if let Some(page) = pages.get(id)
                    && let (Some(connection), Some(target)) = (page.connection, page.target)
                {
                    shells.open(c, connection, target, command.container);
                }
            } else if command.action == WorkspaceAction::ResourceAttach {
                if let Some(page) = pages.get(id)
                    && let (Some(connection), Some(target)) = (page.connection, page.target)
                {
                    shells.attach(c, connection, target, command.container);
                }
            } else if let Some(page) = pages.get(id)
                && let (Some(connection), Some(target)) = (page.connection, page.target)
            {
                c.edit.begin_captured(c, connection, target, page.origin);
            }
            return;
        }
        match (command.action, command.tab_id) {
            (WorkspaceAction::ForwardStop, Some(id)) => return forwards.stop(id),
            (WorkspaceAction::ForwardStopAll, _) => return forwards.stop_all(),
            (WorkspaceAction::ForwardRestart, Some(id)) => {
                forwards.restart(c, id);
                return;
            }
            (WorkspaceAction::ForwardRetry, Some(id)) => {
                forwards.retry(c, id);
                return;
            }
            (WorkspaceAction::ForwardForget, Some(id)) => return forwards.forget(id),
            (
                WorkspaceAction::ForwardStop
                | WorkspaceAction::ForwardRestart
                | WorkspaceAction::ForwardRetry
                | WorkspaceAction::ForwardForget,
                None,
            ) => return,
            _ => {}
        }
        if command.action == WorkspaceAction::CloseDraft {
            if c.edit.kept_title().is_some() {
                c.settings_open.set(false);
                c.connections_open.set(false);
                c.edit.close_draft();
            }
            return;
        }
        if command.action == WorkspaceAction::ResumeDraft {
            if c.edit.kept_title().is_some() {
                c.settings_open.set(false);
                c.connections_open.set(false);
                c.edit.resume();
            }
            return;
        }
        let action = match command.action {
            WorkspaceAction::Investigate | WorkspaceAction::InspectIssue => action_for(
                if c.resource_kind.get_untracked() == kithscope_kube::Kind::Pods {
                    crate::tabs::Kind::Pods
                } else {
                    crate::tabs::Kind::Deployments
                },
            ),
            WorkspaceAction::SelectTab => {
                let Some(id) = command.tab_id else { return };
                if let Some(crate::tabs::Kind::Logs(session)) = next.kind(id)
                    && !c.show_log_session(session)
                {
                    return;
                }
                if !next.select(id) {
                    return;
                }
                action_for(next.active_kind().unwrap())
            }
            WorkspaceAction::CloseTab => {
                let Some(id) = command.tab_id else { return };
                let was_active = next.active == Some(id);
                let closing = next.kind(id);
                if !next.close(id) {
                    return;
                }
                if c.edit.open.get_untracked() && was_active && !c.edit.dismiss() {
                    return;
                }
                if let Some(crate::tabs::Kind::Resource(page)) = closing {
                    pages.close(page);
                }
                if let Some(crate::tabs::Kind::Shell(id)) = closing {
                    shells.close(id);
                }
                match closing {
                    // Closing a session's tab ends that session only.
                    Some(crate::tabs::Kind::Logs(session)) if session != 0 => {
                        c.close_log_session(session);
                    }
                    Some(crate::tabs::Kind::Logs(_)) if c.log_session.get_untracked() == 0 => {
                        c.close_shown_logs();
                    }
                    _ => {}
                }
                if !was_active {
                    tabs.set(next);
                    return;
                }
                if let Some(crate::tabs::Kind::Logs(session)) = next.active_kind()
                    && !c.show_log_session(session)
                {
                    next.overview();
                }
                next.active_kind()
                    .map(action_for)
                    .unwrap_or(WorkspaceAction::Overview)
            }
            action => action,
        };
        let connection_entry = if action == WorkspaceAction::Connect {
            let Some(id) = command.tab_id else {
                return;
            };
            let Some((path, context)) = crate::connections_ui::key_for(id) else {
                return;
            };
            let catalog = c.connections.get_untracked();
            let Some(listed) = c.kubeconfigs.with_untracked(|read| {
                crate::connections_ui::listed(&catalog, read)
                    .into_iter()
                    .find(|l| l.entry.path == path && l.entry.context == context)
            }) else {
                return;
            };
            Some(listed)
        } else {
            None
        };
        if c.edit.open.get_untracked() && !c.edit.dismiss() {
            return;
        }
        // Browsing another destination collapses an expanded shell, retaining it.
        if !matches!(
            command.action,
            WorkspaceAction::CloseTab | WorkspaceAction::CloseDraft
        ) && let crate::pod_shell::Surface::Expanded(id) = shells.surface.get_untracked()
        {
            shells.show(id, false);
        }
        if matches!(
            command.action,
            WorkspaceAction::Investigate | WorkspaceAction::InspectIssue
        ) {
            c.attention.set(true);
            c.query();
        }
        match action {
            WorkspaceAction::Pods | WorkspaceAction::Deployments => {
                let kind = if action == WorkspaceAction::Pods {
                    kithscope_kube::Kind::Pods
                } else {
                    kithscope_kube::Kind::Deployments
                };
                if !next.open(if action == WorkspaceAction::Pods {
                    crate::tabs::Kind::Pods
                } else {
                    crate::tabs::Kind::Deployments
                }) {
                    return;
                }
                switch_list_kind(
                    c,
                    lists,
                    restoring,
                    kind,
                    matches!(
                        command.action,
                        WorkspaceAction::Investigate | WorkspaceAction::InspectIssue
                    ),
                );
                c.settings_open.set(false);
                c.connections_open.set(false);
                c.detail_full.set(false);
                c.logs_expanded.set(false);
            }
            WorkspaceAction::Resource | WorkspaceAction::Shell => {
                c.settings_open.set(false);
                c.connections_open.set(false);
                c.detail_full.set(false);
                c.logs_expanded.set(false);
            }
            WorkspaceAction::Connect => {
                crate::connections_ui::connect(c, &connection_entry.unwrap());
                c.settings_open.set(false);
            }
            WorkspaceAction::CloseUtility | WorkspaceAction::CloseSettings => {
                c.settings_open.set(false);
                if action == WorkspaceAction::CloseUtility {
                    c.connections_open.set(false);
                }
                if !c.connections_open.get_untracked()
                    && matches!(
                        next.active_kind(),
                        Some(crate::tabs::Kind::Pods | crate::tabs::Kind::Deployments)
                    )
                {
                    c.focus_table();
                }
            }
            WorkspaceAction::Settings => c.settings_open.set(true),
            WorkspaceAction::Connections => {
                c.connections_open.set(true);
                c.settings_open.set(false);
            }
            WorkspaceAction::Logs => {
                // Logs without a shown session shows the latest open one.
                if c.log_session.get_untracked() == 0
                    && c.session.get_untracked().is_empty()
                    && let Some(latest) = c
                        .log_tabs
                        .with_untracked(|tabs| tabs.last().map(|t| t.session))
                {
                    c.show_log_session(latest);
                }
                if !next.open(crate::tabs::Kind::Logs(c.log_session.get_untracked())) {
                    return;
                }
                c.settings_open.set(false);
                c.connections_open.set(false);
                c.detail_full.set(false);
                // Without a session the Logs destination is its empty page:
                // no reader to expand and no dock space to reserve.
                let has_session = !c.session.get_untracked().is_empty();
                c.logs_open.set(has_session);
                c.logs_expanded.set(has_session);
            }
            WorkspaceAction::Overview => {
                next.overview();
                // Overview summarizes Pods: after Deployments it returns to the
                // Pods list (its cached rows come back at once).
                switch_list_kind(c, lists, restoring, kithscope_kube::Kind::Pods, false);
                c.settings_open.set(false);
                c.connections_open.set(false);
                c.detail_full.set(false);
                c.logs_expanded.set(false);
            }
            WorkspaceAction::SelectTab
            | WorkspaceAction::CloseTab
            | WorkspaceAction::Investigate
            | WorkspaceAction::RefreshResource
            | WorkspaceAction::EditResource
            | WorkspaceAction::ResourceLogs
            | WorkspaceAction::ResourceShell
            | WorkspaceAction::ResourceAttach
            | WorkspaceAction::OpenRelated
            | WorkspaceAction::OpenLink
            | WorkspaceAction::InspectIssue
            | WorkspaceAction::ResumeDraft
            | WorkspaceAction::CloseDraft
            | WorkspaceAction::ShowValues
            | WorkspaceAction::HideValues
            | WorkspaceAction::ForwardStop
            | WorkspaceAction::ForwardStopAll
            | WorkspaceAction::ForwardRestart
            | WorkspaceAction::ForwardRetry
            | WorkspaceAction::ForwardForget
            | WorkspaceAction::OpenTerminal
            | WorkspaceAction::CopyTerminalEnv
            | WorkspaceAction::SignIn => unreachable!(),
        }
        if command.action == WorkspaceAction::InspectIssue
            && let Some(uid) = command.related.as_deref().filter(|uid| uid.len() <= 256)
        {
            // The worker selects only a UID still present in the attention
            // query; a vanished issue leaves the list without a selection.
            let uid = uid.to_owned();
            if let Some(mut saved) = restoring.get() {
                saved.worker.selected = Some(uid.clone());
                saved.inspector = true;
                restoring.replace(Some(saved));
            }
            c.service.with(|s| s.select_uid(uid));
            c.details.set(true);
        }
        tabs.set(next);
    });
    effect(move || {
        let Some((parent, related)) = related_request.0.get() else {
            return;
        };
        related_request.0.set(None);
        if let Some(id) = pages.open_related_from(c, &parent, related) {
            let mut next = tabs.get_untracked();
            if next.open(crate::tabs::Kind::Resource(id)) {
                tabs.set(next);
                c.details.set(false);
                c.logs_expanded.set(false);
            }
        }
    });
    effect(move || {
        let request = page_request.0.get();
        if c.detail_full.get() || request.is_some() {
            page_request.0.set(None);
            if let Some(id) =
                request.map_or_else(|| pages.open_selected(c), |row| pages.open_row(c, row))
            {
                let mut next = tabs.get_untracked();
                if next.open(crate::tabs::Kind::Resource(id)) {
                    tabs.set(next);
                    c.details.set(false);
                    c.logs_expanded.set(false);
                }
            }
            c.detail_full.set(false);
        }
    });
    let had_fixture = stored(false);
    effect(move || {
        let expanded = c.logs_expanded.get();
        let session = c.session.get();
        let shown = c.log_session.get();
        let open = c
            .log_tabs
            .with(|tabs| tabs.iter().map(|t| t.session).collect::<Vec<_>>());
        let mut next = tabs.get_untracked();
        let mut changed = false;
        // Only a session ending takes its tab with it (closed from the reader,
        // or the least recently shown one ended at the cap). An empty Logs
        // destination is an ordinary work tab: it stays until closed.
        let fixture = !session.is_empty() && shown == 0;
        let fixture_ended = had_fixture.get() && !fixture;
        had_fixture.replace(fixture);
        let ended = next
            .entries
            .iter()
            .filter(|t| match t.kind {
                crate::tabs::Kind::Logs(0) => fixture_ended,
                crate::tabs::Kind::Logs(id) => !open.contains(&id),
                _ => false,
            })
            .map(|t| t.id)
            .collect::<Vec<_>>();
        for id in ended {
            next.close(id);
            changed = true;
        }
        if let Some(crate::tabs::Kind::Logs(id)) = next.active_kind()
            && id != shown
            && id != 0
        {
            // The neighbour of a closed tab shows its own session.
            untracked(|| c.show_log_session(id));
            tabs.set(next);
            return;
        }
        if session.is_empty() {
            if changed {
                tabs.set(next);
            }
            // No reader exists, so nothing may keep reserving dock space.
            if c.logs_open.get_untracked() {
                c.logs_open.set(false);
            }
            if expanded {
                c.logs_expanded.set(false);
            }
            return;
        }
        let kind = crate::tabs::Kind::Logs(shown);
        if !next.entries.iter().any(|tab| tab.kind == kind) {
            // The work tab is the only retained-session navigation. Opening a
            // dock adds its tab without changing the current investigation;
            // an empty Logs page takes the new session in its place.
            if let Some(tab) = next
                .entries
                .iter_mut()
                .find(|tab| tab.kind == crate::tabs::Kind::Logs(0) && shown != 0)
            {
                tab.kind = kind;
            } else {
                let active = next.active;
                next.open(kind);
                next.active = active;
            }
            changed = true;
        }
        if expanded {
            if next.active_kind() != Some(kind) {
                next.open(kind);
                changed = true;
            }
        } else if next.active_kind() == Some(kind) {
            // The dock lives in the retained list workspace. Resource pages
            // cover that workspace, so return to its current kind explicitly.
            next.open(
                if c.resource_kind.get_untracked() == kithscope_kube::Kind::Pods {
                    crate::tabs::Kind::Pods
                } else {
                    crate::tabs::Kind::Deployments
                },
            );
            changed = true;
        }
        if changed {
            tabs.set(next);
        }
    });
    // The last known size of each native list, kept per connection identity.
    let list_counts = stored([None::<(String, ListCountView)>, None]);
    let emitted = stored(None::<WorkspaceView>);
    effect(move || {
        let navigation = tabs.get();
        let identity = list_identity(c);
        let watched = c.resource_kind.get();
        let known = snapshot_known(c);
        if known {
            let shown = c.snapshot.get();
            let seen = ListCountView {
                total: shown.scope_total.min(u32::MAX as usize) as u32,
                issues: shown.scope_issues.min(u32::MAX as usize) as u32,
            };
            list_counts.with(|counts| counts[list_index(watched)] = Some((identity.clone(), seen)));
        }
        // The other native list's watch is live too, until it is dropped
        // for the memory budget; then its last count stays as it was.
        let other = c
            .kube_view
            .with(|v| v.other_count.clone())
            .filter(|other| c.live_mode.get() && other.kind != watched);
        if let Some(other) = &other {
            let seen = ListCountView {
                total: other.total.min(u32::MAX as usize) as u32,
                issues: other.issues.min(u32::MAX as usize) as u32,
            };
            list_counts
                .with(|counts| counts[list_index(other.kind)] = Some((identity.clone(), seen)));
        }
        let count_for = |kind: kithscope_kube::Kind| {
            list_counts
                .get()
                .get(list_index(kind))
                .cloned()
                .flatten()
                .filter(|(owner, _)| owner == &identity)
                .map(|(_, count)| count)
        };
        let route = if c.settings_open.get() {
            WorkspaceAction::Settings
        } else if c.connections_open.get() {
            WorkspaceAction::Connections
        } else {
            navigation
                .active_kind()
                .map(action_for)
                .unwrap_or(WorkspaceAction::Overview)
        };
        let view = WorkspaceView {
            connection: if c.developer_fixtures && !c.live_mode.get() {
                "Developer fixtures".into()
            } else {
                bounded(&crate::connections::active_name(c))
            },
            connections: connection_views.get(),
            status: bounded(&c.kube_view.with(|v| v.status.clone())),
            session: bounded(&c.session.get()),
            editing: c.edit.open.get(),
            native_draft: c.edit.kept_title().unwrap_or_default(),
            native_draft_edited: c.edit.has_local_changes(),
            version: crate::desktop::app_version().into(),
            connection_state: crate::connections_ui::connection_state(c).into(),
            settings: c.settings_open.get() || c.connections_open.get(),
            tabs: navigation
                .entries
                .iter()
                .map(|t| WorkTabView {
                    id: t.id,
                    title: match t.kind {
                        crate::tabs::Kind::Resource(id) => pages.title(id),
                        crate::tabs::Kind::Shell(id) => shells.title(id),
                        // The Logs tab names what it shows, as resource tabs do.
                        crate::tabs::Kind::Logs(id) => log_tab(c, id).map_or_else(
                            || t.kind.title().into(),
                            |tab| bounded(&format!("Logs · {}", tab.title)),
                        ),
                        _ => t.kind.title().into(),
                    },
                    context: match t.kind {
                        crate::tabs::Kind::Resource(id) => pages.context(id),
                        crate::tabs::Kind::Shell(id) => shells.context(id),
                        crate::tabs::Kind::Logs(id) => {
                            log_tab(c, id).map_or_else(String::new, |tab| {
                                bounded(&format!(
                                    "{} {} · {} / {}",
                                    if tab.kind.is_empty() {
                                        "Pod"
                                    } else {
                                        tab.kind.as_str()
                                    },
                                    tab.title,
                                    tab.origin,
                                    tab.target
                                        .as_ref()
                                        .map_or(String::new(), |p| p.namespace.clone()),
                                ))
                            })
                        }
                        _ => String::new(),
                    },
                    route: action_for(t.kind),
                    shell_id: if let crate::tabs::Kind::Shell(id) = t.kind {
                        Some(id)
                    } else {
                        None
                    },
                })
                .collect(),
            resources: navigation
                .entries
                .iter()
                .filter_map(|t| {
                    if let crate::tabs::Kind::Resource(id) = t.kind {
                        Some(id)
                    } else {
                        None
                    }
                })
                .collect(),
            active_resource: match navigation.active_kind() {
                Some(crate::tabs::Kind::Resource(id)) => Some(id),
                _ => None,
            },
            shells: navigation
                .entries
                .iter()
                .filter_map(|t| {
                    if let crate::tabs::Kind::Shell(id) = t.kind {
                        Some(id)
                    } else {
                        None
                    }
                })
                .collect(),
            active_shell: shells.surface.get().id(),
            shell_expanded: matches!(shells.surface.get(), crate::pod_shell::Surface::Expanded(_)),
            shell_focused: shells.focused.get().is_some(),
            resource_message: if shells.message.get().is_empty() {
                pages.message.get()
            } else {
                shells.message.get()
            },
            active_tab: navigation.active,
            // On list routes the sidebar only reads the fixture flag. Opening
            // Overview builds its detailed values from the current worker view.
            overview: match route {
                WorkspaceAction::Pods | WorkspaceAction::Deployments => OverviewView {
                    fixture: c.developer_fixtures && !c.live_mode.get(),
                    ..Default::default()
                },
                _ => overview_model(c),
            },
            forwards: forwards.views.get(),
            recent_forwards: forwards.recent_views(c),
            pod_count: count_for(kithscope_kube::Kind::Pods),
            deployment_count: count_for(kithscope_kube::Kind::Deployments),
            reduce_motion: nsh_core::element::reduce_motion() || c.settings.get().reduce_motion,
            reduce_transparency: c.settings.get().reduce_transparency,
            terminal_notice: terminal_notice.get(),
            sign_in: crate::sign_in::Controller::notice_actions(c)
                .into_iter()
                .map(|(label, _)| label)
                .collect(),
            route,
        };
        if emitted.with(|last| last.as_ref() != Some(&view)) {
            emitted.replace(Some(view.clone()));
            cx.emit(WorkspaceEvent::Change(view));
        }
    });
    view().flex_1().min_w(px(0.)).child(props.children)
}

/// Retained browser, inspector, editor and reader using the enclosing workspace owner.
#[component]
pub fn WorkspaceContent() -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("WorkspaceContent belongs in Workspace");
    view()
        .flex_1()
        .min_w(px(0.))
        .bg(appearance::background)
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .style_when(
                    move || {
                        c.overview_open.get()
                            && !c.settings_open.get()
                            && !c.connections_open.get()
                            && !c.edit.open.get()
                    },
                    |style| style.invisible(),
                )
                .child(workspace::layout(c)),
        )
}
/// The connection a remembered list size belongs to; fixtures are their own.
fn list_identity(c: workspace::State) -> String {
    if !c.live_mode.get() {
        return "fixtures".into();
    }
    c.kube_service
        .with(|s| s.connection_config())
        .map_or_else(String::new, |config| {
            format!("{}\n{}", config.path.display(), config.context)
        })
}
/// The shown snapshot answers the current request on the current connection.
fn snapshot_known(c: workspace::State) -> bool {
    let shown = c.snapshot.get();
    // Workspace's change effect tracks kube_view revisions. Read the service's
    // immediate scope/connection guard too, before the next polling tick.
    let live = c.kube_service.with(|s| s.view());
    c.service.with(|s| s.current_snapshot(&shown))
        && (!c.live_mode.get() && c.developer_fixtures
            || c.live_mode.get()
                && matches!(live.resource_state, Some(kithscope_kube::State::Ready))
                && live.epoch == shown.source_epoch)
}
fn overview_scope_key(epoch: u64, query: &kithscope_core::Query) -> String {
    serde_json::json!([
        epoch,
        query.namespaces,
        query.text,
        query.status,
        query.attention_only
    ])
    .to_string()
}
#[cfg(test)]
#[test]
fn overview_cache_distinguishes_connections_and_complete_namespace_sets() {
    let mut query = kithscope_core::Query {
        namespaces: ["a", "b", "c", "east"].map(String::from).to_vec(),
        ..Default::default()
    };
    let east = overview_scope_key(1, &query);
    assert_ne!(east, overview_scope_key(2, &query));
    query.namespaces[3] = "west".into();
    assert_ne!(east, overview_scope_key(1, &query));
}

fn overview_model(c: workspace::State) -> OverviewView {
    let shown = c.snapshot.get();
    let live = c.kube_service.with(|s| s.view());
    let known = snapshot_known(c);
    let namespaces = c.spaces.get();
    let scope = if namespaces.is_empty() {
        "All permitted namespaces".to_owned()
    } else if namespaces.len() > 3 {
        format!("{} namespaces", namespaces.len())
    } else {
        namespaces
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut scope_parts = vec![scope];
    if !shown.query.status.is_empty() {
        scope_parts.push(shown.query.status.clone());
    }
    if !shown.query.text.is_empty() {
        scope_parts.push(format!(
            "Search: {}",
            shown.query.text.chars().take(64).collect::<String>()
        ));
    }
    if shown.query.attention_only {
        scope_parts.push("Needs investigation".into());
    }
    OverviewView {
        scope_key: overview_scope_key(live.epoch, &c.service.with(|s| s.request_scope().1)),
        metrics: if c.developer_fixtures && !c.live_mode.get() {
            "Metrics: not requested for developer fixtures.".into()
        } else {
            live.metrics.label().into()
        },
        scope: bounded(&scope_parts.join(" · ")),
        kind: if c.resource_kind.get() == kithscope_kube::Kind::Pods {
            "Pods"
        } else {
            "Deployments"
        }
        .into(),
        fixture: c.developer_fixtures && !c.live_mode.get(),
        loading: !known
            && (c.live_mode.get()
                && (live.resources_loading
                    || matches!(live.resource_state, Some(kithscope_kube::State::Ready)))
                || c.developer_fixtures && !c.live_mode.get()),
        total: known.then_some(shown.count as u32),
        ready: known.then_some(shown.ready_count as u32),
        active_issues: known.then_some(shown.active_issues as u32),
        recovered: known.then_some(shown.recovered as u32),
        issues: if known {
            shown
                .issues
                .iter()
                .map(|(row, attention)| OverviewIssueView {
                    uid: row.uid.clone(),
                    name: bounded(&row.name),
                    namespace: bounded(&row.namespace),
                    status: bounded(&row.status),
                    recovered: *attention == kithscope_core::Attention::Recovered,
                })
                .collect()
        } else {
            Vec::new()
        },
        states: if known {
            shown
                .overview_status_counts
                .iter()
                .map(|(label, count)| OverviewCountView {
                    label: bounded(label),
                    count: *count as u32,
                })
                .collect()
        } else {
            Vec::new()
        },
        namespaces: if known {
            shown
                .namespace_counts
                .iter()
                .map(|(label, count)| OverviewCountView {
                    label: bounded(label),
                    count: *count as u32,
                })
                .collect()
        } else {
            Vec::new()
        },
        usage: if matches!(live.metrics, crate::overview_metrics::Status::Available) {
            live.metric_summary.clone()
        } else {
            Default::default()
        },
    }
}

/// The privileged native content selected by the TSX Settings navigation.
#[derive(Clone, Debug, PartialEq, Props)]
pub struct SettingsPaneProps {
    /// Connections (true) or appearance (false); navigation belongs to TSX.
    pub connections: Prop<bool>,
    /// Shell & logs instead of appearance (ignored while `connections`).
    pub shell: Prop<bool>,
}
/// Native settings and connection form backed by the enclosing workspace.
#[component]
pub fn SettingsPane(props: SettingsPaneProps) -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("Settings belong in Workspace");
    view()
        .flex_1()
        .min_w(px(0.))
        .label("Settings page")
        .element_ref(&c.settings_page_ref)
        .focusable(true)
        .on_layout(move |_: &Bounds<Points>| {
            if c.route_focus_pending.get_untracked() == 1 {
                c.route_focus_pending.set(0);
                c.settings_page_ref.focus();
            }
        })
        .child(
            nsh_core::element::scroll()
                .flex_1()
                .px(px(28.))
                .pb(px(28.))
                .style_when(
                    move || props.connections.get() || props.shell.get(),
                    |s| s.invisible(),
                )
                .child(crate::settings::appearance_controls(
                    c.settings,
                    c.settings_warning,
                )),
        )
        .child(
            nsh_core::element::scroll()
                .absolute()
                .inset_0()
                .px(px(28.))
                .pb(px(28.))
                .style_when(
                    move || props.connections.get() || !props.shell.get(),
                    |s| s.invisible(),
                )
                .child(crate::settings::shell_controls(
                    c.settings,
                    c.settings_warning,
                )),
        )
}

/// Return and Escape for a confirmation the workspace draws, while it is mounted.
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ConfirmKeysProps {
    /// Children drawn in place; the keys belong to the confirmation's lifetime.
    pub children: Prop<Children>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum ConfirmKeysEvent {
    /// `"enter"` or `"escape"`.
    Key(String),
}
/// Native shortcuts outrank the app's own (NSH's keymap prefers its newest
/// Rust bindings), and a focused terminal takes plain keys; bound here, while
/// mounted, Return and Escape answer the confirmation whatever has the focus.
#[component]
pub fn ConfirmKeys(props: ConfirmKeysProps, cx: Scope<ConfirmKeysEvent>) -> impl IntoElement {
    for key in ["enter", "escape"] {
        on_key_with(
            key,
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                repeat: false,
                ..Default::default()
            },
            move |_| cx.emit(ConfirmKeysEvent::Key(key.into())),
        );
    }
    view().child(props.children)
}

/// Native text entry for small presentation filters; resource documents stay in Rust.
#[derive(Debug, Clone, PartialEq, Props)]
pub struct WorkspaceSearchProps {
    /// Hidden retained layers disable input and leave the keyboard focus order.
    pub disabled: Prop<bool>,
    /// Accessible name for the filter field.
    pub label: Prop<SharedString>,
    /// Prompt shown before entering a query.
    pub placeholder: Prop<SharedString>,
    /// Current bounded presentation query.
    pub value: Prop<SharedString>,
    /// Focus this actual native filter with Cmd/Ctrl+F while it is enabled.
    pub find_shortcut: Prop<Option<bool>>,
    /// A library field handles its own navigation while mounted.
    pub cluster_search: Prop<Option<bool>>,
    /// Focus the visible resource catalogue's filter with Cmd/Ctrl+K.
    pub list_shortcut: Prop<Option<bool>>,
}
#[derive(Debug, Clone, PartialEq, Event)]
pub enum WorkspaceSearchEvent {
    /// Updated query, limited to 1024 characters.
    Change(String),
    /// Arrow or Return pressed in the cluster library.
    Key(String),
}
/// Styled native input for catalogue and Help search.
#[component]
pub fn WorkspaceSearch(
    props: WorkspaceSearchProps,
    cx: Scope<WorkspaceSearchEvent>,
) -> impl IntoElement {
    let field = element_ref();
    let composing = signal(false);
    effect(move || {
        let library = props.cluster_search.get().unwrap_or(false);
        if (library || props.list_shortcut.get().unwrap_or(false)) && !props.disabled.get() {
            on_key_with(
                "mod+k",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| field.focus(),
            );
        }
        if library && !props.disabled.get() && !composing.get() {
            for key in ["up", "down", "enter"] {
                on_key_with(
                    key,
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        repeat: key != "enter",
                        ..Default::default()
                    },
                    move |_| cx.emit(WorkspaceSearchEvent::Key(key.into())),
                );
            }
        }
        if props.find_shortcut.get().unwrap_or(false) && !props.disabled.get() {
            on_key_with(
                "mod+f",
                KeyOptions {
                    when: nsh_core::keymap::When::Auto,
                    ..Default::default()
                },
                move |_| field.focus(),
            );
        }
    });
    view()
        .h(px(32.))
        .min_w(px(0.))
        .child(
            nsh_core::element::input()
                .element_ref(&field)
                .app_class(crate::presentation::field_class)
                .label(props.label)
                .on_composition_change(move |value: &Composition| composing.set(value.composing))
                .disabled(props.disabled)
                .placeholder(move || props.placeholder.get().to_string())
                .value(move || props.value.get().to_string())
                .h(px(32.))
                .min_w(px(0.))
                .on_change(move |value: &str| {
                    cx.emit(WorkspaceSearchEvent::Change(
                        value.chars().take(1024).collect(),
                    ))
                }),
        )
        .child(crate::input_focus::dismiss_outside(field))
}

/// The supported icon for a TSX name; unknown names draw the resource icon.
fn icon_name(name: &str) -> &'static str {
    match name {
        "cluster-art" => "cluster-art",
        "cloud" => "cloud",
        "star" => "star",
        "pencil" => "pencil",
        "user" => "user",
        "pin" => "pin",
        "key" => "key",
        "logout" => "logout",
        "briefcase" => "briefcase",
        "globe" => "globe",
        "sort" => "sort",
        "calendar" => "calendar",
        "star-fill" => "star-fill",
        "arrow-left" => "arrow-left",
        "clock" => "clock",
        "activity" => "activity",
        "list-filter" => "list-filter",
        "x" => "x",
        "server" => "server",
        "settings" => "settings",
        "layers" => "layers",
        "terminal" => "terminal",
        "square-terminal" => "square-terminal",
        "arrow-left-right" => "arrow-left-right",
        "square" => "square",
        "workflow" => "workflow",
        "chevron-down" => "chevron-down",
        "chevron-right" => "chevron-right",
        "database" => "database",
        "network" => "network",
        "cluster" => "cluster",
        "file-text" => "file-text",
        "shield" => "shield",
        "search" => "search",
        "triangle-alert" => "triangle-alert",
        "history" => "history",
        "refresh-cw" => "refresh-cw",
        "download" => "download",
        "rotate-ccw" => "rotate-ccw",
        "layout-dashboard" => "layout-dashboard",
        "compass" => "compass",
        "logs" => "logs",
        "box" => "box",
        "copy" => "copy",
        "arrow-right" => "arrow-right",
        "check" => "check",
        "info" => "info",
        "circle-help" => "circle-help",
        "palette" => "palette",
        "folder" => "folder",
        "sliders-horizontal" => "sliders-horizontal",
        "maximize-2" => "maximize-2",
        "minimize-2" => "minimize-2",
        "ellipsis" => "ellipsis",
        "chevrons-up-down" => "chevrons-up-down",
        "plus" => "plus",
        "hexagon" => "hexagon",
        _ => "box",
    }
}

#[derive(Debug, Clone, PartialEq, Props)]
pub struct AppMarkProps {
    /// Empty content slot.
    pub children: Prop<Children>,
}
/// The Overview uses the same scope and bounded multi-select as the lists.
#[component]
pub fn OverviewScope() -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("Overview belongs in Workspace");
    crate::namespace::namespace_picker_named(
        c.spaces,
        move || c.query(),
        || {},
        move || c.overview_open.get() && !c.generic_route.get(),
        "Overview namespaces",
        "Overview namespace scope",
        "Overview namespace suggestions",
    )
}

/// The bundled Kithscope icon in the utility sidebar.
#[component]
pub fn AppMark(_props: AppMarkProps) -> impl IntoElement {
    use base64::Engine as _;
    let icon = include_bytes!("../../../assets/app-icon/Kithscope.iconset/icon_128x128.png");
    let data = base64::engine::general_purpose::STANDARD.encode(icon);
    nsh_core::element::image(format!("data:image/png;base64,{data}"))
        .w_full()
        .h_full()
        .accessibility_elements_hidden(true)
}

/// Icons drawn natively, sharing the workspace's semantic ink.
#[derive(Debug, Clone, PartialEq, Props)]
pub struct WorkspaceIconProps {
    /// One of the app's supported icon names; unknown names use a resource icon.
    pub name: Prop<SharedString>,
    /// Draw in the primary role's foreground, for a glyph on a primary fill.
    pub inverse: Prop<Option<bool>>,
    /// Draw in the sidebar accent role for a glyph on a pale accent fill.
    pub accent: Prop<Option<bool>>,
    /// Semantic status ink for cluster and cloud glyphs.
    pub tone: Prop<Option<SharedString>>,
}
/// A native glyph using shared semantic ink.
#[component]
pub fn WorkspaceIcon(props: WorkspaceIconProps) -> impl IntoElement {
    dynamic(move || {
        let name = props.name.get();
        let name = icon_name(name.as_str());
        Some(
            crate::presentation::icon(name)
                .w_full()
                .h_full()
                .text_color(move || {
                    if props.inverse.get().unwrap_or(false) {
                        nsh_base::theme().primary_foreground
                    } else if props.accent.get().unwrap_or(false) {
                        crate::appearance::accent()
                    } else {
                        match props.tone.get().as_deref() {
                            Some("muted") => crate::appearance::muted(),
                            Some("success") => crate::appearance::success(),
                            Some("warning") => crate::appearance::warning(),
                            _ => nsh_base::theme().foreground,
                        }
                    }
                }),
        )
    })
}

pub fn registry() -> Registry {
    let mut registry = Registry::ui_set("kithscope/workspace");
    registry
        .register::<crate::resource_operations::ResourceOperationHost>()
        .register::<crate::sign_in::SignInHost>()
        .register::<crate::connections_ui::ConnectionsHost>()
        .register::<crate::sign_in::SignInField>()
        .register::<ConfirmKeys>()
        .register::<crate::forwards::WorkflowForwardPorts>()
        .register::<crate::node_usage::NodeUsage>()
        .register::<crate::usage_history::UsageHistory>()
        .register::<crate::forwards::PageForwardPorts>()
        .register::<crate::pod_shell::PodShellHost>()
        .register::<crate::pod_shell::PodShellTerminal>()
        .register::<crate::pod_shell::PodShellLayout>()
        .register::<crate::pod_shell::PodShellDock>()
        .register::<crate::pod_shell::PodShellToolbar>()
        .register::<crate::pod_shell::PodShellAction>()
        .register::<crate::resource_workflow_ui::WorkloadLogsAction>()
        .register::<crate::resource_overview::ContainerImage>()
        .register::<crate::resource_overview::ContainerAllocations>()
        .register::<crate::resource_overview::ContainerProbes>()
        .register::<Workspace>()
        .register::<WorkspaceContent>()
        .register::<SettingsPane>()
        .register::<crate::resource_pages::ResourcePageHost>()
        .register::<crate::resource_pages::ResourcePageAge>()
        .register::<crate::resource_pages::ResourceDocument>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowHost>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowInspector>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowTable>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowScope>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowSearch>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowDocument>()
        .register::<crate::resource_workflow_ui::ResourceDataCopy>()
        .register::<crate::resource_workflow_ui::ResourceDataValue>()
        .register::<crate::workspace_sidebar::WorkspaceSidebar>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowEditor>()
        .register::<crate::resource_workflow_ui::ResourceWorkflowDiff>()
        .register::<crate::helm_ui::HelmHost>()
        .register::<crate::helm_ui::HelmDocument>()
        .register::<crate::helm_ui::HelmReviewDiff>()
        .register::<crate::helm_ui::HelmValues>()
        .register::<crate::helm_ui::HelmRegistryPassword>()
        .register::<WorkspaceIcon>()
        .register::<AppMark>()
        .register::<crate::import_ui::KubeconfigDrop>()
        .register::<OverviewScope>()
        .register::<WorkspaceSearch>();
    registry
}
pub fn base_registry() -> Registry {
    nsh_base::registry()
}

#[cfg(test)]
pub(crate) mod tests {
    /// The shown window carries the app's title and size, not the hidden host.
    #[test]
    fn main_window_is_titled_and_sized() {
        let shared = super::bundle()
            .main_window
            .expect("main window options parse");
        assert_eq!(shared.attributes.title.as_deref(), Some("Kithscope"));
        assert!(
            shared.default_size.is_none(),
            "tests keep their own viewport"
        );
        let window = super::app_bundle()
            .main_window
            .expect("app window options parse");
        assert_eq!(window.attributes.title.as_deref(), Some("Kithscope"));
        let size = window.default_size.expect("default size");
        assert_eq!((size.width.0, size.height.0), (1440., 900.));
    }

    /// Every icon the TSX names is drawn as itself, never the fallback.
    #[test]
    fn every_tsx_icon_name_is_supported() {
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
        let mut files = vec![ui.join("Workspace.tsx")];
        for dir in ["components", "pages"] {
            for entry in std::fs::read_dir(ui.join(dir)).unwrap() {
                files.push(entry.unwrap().path());
            }
        }
        let mut missing = Vec::new();
        for file in files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e == "tsx"))
        {
            let text = std::fs::read_to_string(file).unwrap();
            for marker in ["icon=\"", "icon:\"", "WorkspaceIcon name=\""] {
                for part in text.split(marker).skip(1) {
                    let name: String = part
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .collect();
                    if !name.is_empty() && name != "box" && super::icon_name(&name) == "box" {
                        missing.push(name);
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "icons drawn as the fallback: {missing:?}"
        );
    }
    use super::*;
    use crate::test_wait::StateWait;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    #[component]
    fn ObsoleteOverviewMetrics() -> impl IntoElement {
        let c = crate::create_state(false, false);
        c.live_mode.set(true);
        // Simulate the old published view before the next native polling tick.
        // The service has already disconnected; no file or API is accessed.
        c.kube_view.set(std::sync::Arc::new(crate::live::View {
            revision: 99,
            epoch: 7,
            generation: 11,
            connected: true,
            metrics: crate::overview_metrics::Status::Available,
            ..Default::default()
        }));
        view().child(text(overview_model(c).metrics))
    }

    #[test]
    fn overview_rejects_cached_metrics_immediately_after_disconnect() {
        let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<
            ObsoleteOverviewMetrics,
        >()))
        .unwrap();
        app.first_render().unwrap();
        app.wait_state("text:Metrics: not requested. Connect a cluster to load them.")
            .unwrap();
        assert!(!app.shows(crate::overview_metrics::Status::Available.label()));
    }

    pub(crate) fn start() -> Headless {
        start_profile(
            nsh_core::Size::new(px(1280.), px(720.)),
            nsh_core::platform::ColorScheme::Light,
        )
    }

    fn observe_window_hides(
        app: &mut Headless,
    ) -> (
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let closes = Arc::new(AtomicUsize::new(0));
        let observed = closes.clone();
        let retained = Arc::new(AtomicUsize::new(0));
        let pods_tab = retained.clone();
        app.observe(move |_, batch| {
            for item in &batch.items {
                if matches!(item, nsh_core::MountItem::Command { command: nsh_core::Command::Desktop(command), .. } if **command == nsh_core::desktop::DesktopCommand::Request(nsh_core::desktop::WindowRequest::Hide)) {
                    observed.fetch_add(1, Ordering::Relaxed);
                }
                match item {
                    nsh_core::MountItem::ViewProps { id, props } if props.accessibility.label.as_deref() == Some("Work tab Pods") => pods_tab.store(*id as usize, Ordering::Relaxed),
                    nsh_core::MountItem::Delete { id } if pods_tab.load(Ordering::Relaxed) == *id as usize => pods_tab.store(0, Ordering::Relaxed),
                    _ => {},
                }
            }
        });
        (closes, retained)
    }

    /// Moves the app's relative-time clock a minute ahead (tests only).
    pub(crate) const ADVANCE_CLOCK: &str = "ctrl+alt+shift+f9";
    pub(crate) const REFOCUS_TABLE: &str = "ctrl+alt+shift+f8";

    /// Restore the native table's keyboard bindings after the surrounding
    /// region has focus, as can happen when paging while closing a preview.
    pub(crate) fn bind_table_refocus(
        table: ComponentRef<nsh_base::DataTable>,
        focused: Signal<bool>,
    ) {
        effect(move || {
            if focused.get() {
                on_key_with(REFOCUS_TABLE, KeyOptions::default(), move |_| {
                    if let Some(api) = table.api::<nsh_base::DataTableApi>() {
                        api.blur();
                        nsh_core::element::after_answer(move || {
                            if focused.get_untracked()
                                && let Some(api) = table.api::<nsh_base::DataTableApi>()
                            {
                                api.focus();
                            }
                        });
                    }
                });
            }
        });
    }

    /// Whether the next app start uses the demo cluster; read during its
    /// first render, which `TEST_START` serializes across parallel tests.
    pub(crate) static TEST_DEMO: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    /// Whether the next app start has no fixtures, as a normal first start.
    pub(crate) static TEST_FRESH: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static TEST_START: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The TSX app as a normal first start: no fixtures, no connection.
    pub(crate) fn start_fresh() -> Headless {
        let _start = TEST_START.lock().unwrap_or_else(|e| e.into_inner());
        TEST_FRESH.store(true, std::sync::atomic::Ordering::SeqCst);
        let config = EngineConfig {
            viewport: nsh_core::Size::new(px(1280.), px(720.)),
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                ..Default::default()
            },
            ui_sets: vec![nsh_base::registry(), registry()],
            ..EngineConfig::new(super::bundle())
        };
        // Restores the default even when the start panics.
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                TEST_FRESH.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _reset = Reset;
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.wait_state("text:Clusters").unwrap();
        app
    }

    /// The TSX app on the demo cluster (api-gateway, checkout-api, …), on Pods.
    pub(crate) fn start_demo() -> Headless {
        let mut app = start_with(
            nsh_core::Size::new(px(1440.), px(900.)),
            nsh_core::platform::ColorScheme::Light,
            true,
        );
        app.press("label:Pods").unwrap();
        app.wait_state("text:api-gateway-6f9c7b-x2h8n").unwrap();
        app
    }

    pub(crate) fn start_profile(
        viewport: nsh_core::Size<Points>,
        color_scheme: nsh_core::platform::ColorScheme,
    ) -> Headless {
        start_with(viewport, color_scheme, false)
    }

    fn start_with(
        viewport: nsh_core::Size<Points>,
        color_scheme: nsh_core::platform::ColorScheme,
        demo: bool,
    ) -> Headless {
        let environment = nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            color_scheme,
            ..Default::default()
        };
        start_observed(viewport, environment, demo, |_| {})
    }

    /// Starts the TSX app; `before` runs ahead of the first render, so a
    /// batch observer sees the initial mount frames.
    pub(crate) fn start_observed(
        viewport: nsh_core::Size<Points>,
        environment: nsh_core::platform::Environment,
        demo: bool,
        before: impl FnOnce(&mut Headless),
    ) -> Headless {
        start_storing(viewport, environment, demo, before, None)
    }

    /// The TSX app (not the demo) keeping Recent forwards in `store`.
    pub(crate) fn start_with_forward_store(store: std::path::PathBuf) -> Headless {
        let environment = nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            ..Default::default()
        };
        start_storing(
            nsh_core::Size::new(px(1280.), px(720.)),
            environment,
            false,
            |_| {},
            Some(store),
        )
    }

    fn start_storing(
        viewport: nsh_core::Size<Points>,
        environment: nsh_core::platform::Environment,
        demo: bool,
        before: impl FnOnce(&mut Headless),
        store: Option<std::path::PathBuf>,
    ) -> Headless {
        let _start = TEST_START.lock().unwrap_or_else(|e| e.into_inner());
        // Read once, by the first render; every other start keeps none.
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                *crate::forwards::TEST_STORE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _clear = Clear;
        *crate::forwards::TEST_STORE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
        TEST_DEMO.store(demo, std::sync::atomic::Ordering::SeqCst);
        let bundle = super::bundle();
        let config = EngineConfig {
            viewport,
            environment,
            ui_sets: vec![nsh_base::registry(), registry()],
            ..EngineConfig::new(bundle)
        };
        let mut app = Headless::start(config).unwrap();
        before(&mut app);
        app.first_render().unwrap();
        app.wait_state("text:Overview").unwrap();
        if !demo {
            app.wait_state("text:10000 in scope").unwrap();
        }
        TEST_DEMO.store(false, std::sync::atomic::Ordering::SeqCst);
        app
    }

    #[test]
    fn resource_work_tab_retains_uid_and_list_filter_and_can_close() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
        app.press_key("escape").unwrap();
        app.press_key("down").unwrap();
        app.wait_state("label:Pod details").unwrap();
        app.press("label:Open resource in tab").unwrap();
        app.wait_state("label:Resource overview").unwrap();
        app.wait_state(
            "text:Explicit developer fixture · API details unavailable for this generated row.",
        )
        .unwrap();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.type_text("label:Search pods", "checkout-api-000040")
            .unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.press("label:Work tab Pod · checkout-api-000000-a7f9c")
            .unwrap();
        app.wait_state(
            "text:Explicit developer fixture · API details unavailable for this generated row.",
        )
        .unwrap();
        app.press("label:Close Pod · checkout-api-000000-a7f9c")
            .unwrap();
        app.wait_for_gone(
            "label:Close Pod · checkout-api-000000-a7f9c",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
    }

    #[test]
    fn help_search_filters_and_about_shows_project_links() {
        let mut app = start();
        app.press("label:Settings").unwrap();
        app.press("label:Settings Help").unwrap();
        app.wait_state("label:Search Help").unwrap();
        app.type_text("label:Search Help", "UID").unwrap();
        app.wait_state("text:Change a resource safely").unwrap();
        assert!(!app.screen().matches("text:Connect to a cluster").unwrap());
        app.clear("label:Search Help").unwrap();
        app.type_text("label:Search Help", "not-a-help-topic")
            .unwrap();
        app.wait_state("text:No matching help").unwrap();
        app.press("label:Clear search").unwrap();
        app.wait_state("text:Connect to a cluster").unwrap();
        app.press("label:Settings About").unwrap();
        app.wait_state("role:header[About Kithscope]").unwrap();
        app.wait_state("text:By zchen654 and contributors").unwrap();
        app.wait_state("role:link[GitHub repository]").unwrap();
        app.wait_state("role:link[Apache 2.0 license]").unwrap();
        app.press("label:Settings Help").unwrap();
        app.wait_state("label:Search Help").unwrap();
    }

    #[test]
    fn settings_connections_path_survives_sections_and_close_returns_to_the_list() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.press("label:Developer fixtures").unwrap();
        app.press("label:Manage connections").unwrap();
        app.wait_until(
            "Connections shown",
            std::time::Duration::from_secs(5),
            |s| s.selected("label:Settings Connections").unwrap_or(false),
        )
        .unwrap();
        app.type_text("label:Kubeconfig path", "/unsaved/kubeconfig")
            .unwrap();
        app.press("label:Settings Appearance").unwrap();
        app.wait_state("label:Appearance System").unwrap();
        app.press("label:Reduce motion").unwrap();
        app.idle(std::time::Duration::from_millis(100)).unwrap();
        assert!(
            app.screen().selected("label:Settings Appearance").unwrap(),
            "workspace read-model updates must preserve the local Settings section"
        );
        app.wait_state("label:Appearance System").unwrap();
        app.press("label:Settings About").unwrap();
        app.wait_state("role:link[GitHub repository]").unwrap();
        app.press("label:Settings Connections").unwrap();
        assert_eq!(
            app.screen().input_text("label:Kubeconfig path").unwrap(),
            Some("/unsaved/kubeconfig")
        );
        assert!(!app.screen().matches("label:Work tab Settings").unwrap());
        app.press("label:Close settings").unwrap();
        app.wait_state("label:Search pods").unwrap();
        assert!(app.screen().selected("label:Work tab Pods").unwrap());
    }

    #[test]
    fn list_tabs_keep_their_independent_filters_and_selected_uid() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.type_text("label:Search pods", "checkout-api-000040")
            .unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.press("label:Actions for checkout-api-000040-a7f9c")
            .unwrap();
        app.press("label:Inspect resource").unwrap();
        app.wait_state("label:Pod details").unwrap();
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Search deployments").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search deployments").unwrap(),
            Some("")
        );
        app.type_text("label:Search deployments", "checkout-api-000008")
            .unwrap();
        app.wait_state("text:checkout-api-000008-a7f9c").unwrap();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.wait_state("label:Pod details").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search pods").unwrap(),
            Some("checkout-api-000040")
        );
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Search deployments").unwrap();
        app.wait_state("text:checkout-api-000008-a7f9c").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search deployments").unwrap(),
            Some("checkout-api-000008")
        );
    }

    #[test]
    fn shared_resource_menu_targets_uid_and_restores_keyboard_focus() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.press("label:Actions for checkout-api-000000-a7f9c")
            .unwrap();
        app.wait_state("label:Copy resource name").unwrap();
        app.press("label:Copy resource name").unwrap();
        assert_eq!(app.screen().clipboard(), Some("checkout-api-000000-a7f9c"));
        app.wait_for_gone(
            "label:Copy resource name",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        app.wait(std::time::Duration::from_millis(160)).unwrap();
        app.press_key("shift+f10").unwrap();
        app.wait_state("label:Copy namespace").unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:Copy namespace", std::time::Duration::from_secs(2))
            .unwrap();
        app.right_click("text:checkout-api-000002-a7f9c").unwrap();
        app.wait_state("label:Copy resource name").unwrap();
        app.press("label:Copy resource name").unwrap();
        assert_eq!(app.screen().clipboard(), Some("checkout-api-000002-a7f9c"));
        app.wait(std::time::Duration::from_millis(160)).unwrap();
        app.press("label:Actions for checkout-api-000002-a7f9c")
            .unwrap();
        app.press("label:Open in tab").unwrap();
        app.wait_state("label:Close Pod · checkout-api-000002-a7f9c")
            .unwrap();
        app.wait_state("label:Resource overview").unwrap();
    }

    #[test]
    fn closing_inspector_cannot_remove_a_reopened_investigation() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.press("label:Actions for checkout-api-000000-a7f9c")
            .unwrap();
        app.press("label:Inspect resource").unwrap();
        app.wait_state("label:Pod details").unwrap();
        app.press("label:Close").unwrap();
        app.press("label:Actions for checkout-api-000002-a7f9c")
            .unwrap();
        app.press("label:Inspect resource").unwrap();
        app.wait(std::time::Duration::from_millis(200)).unwrap();
        app.wait_state("label:Pod details").unwrap();
        app.press("label:Open resource in tab").unwrap();
        app.wait_state("label:Close Pod · checkout-api-000002-a7f9c")
            .unwrap();
    }

    #[test]
    fn resource_menu_dismissal_keeps_search_focus() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.press("label:Actions for checkout-api-000000-a7f9c")
            .unwrap();
        app.wait_state("label:Copy namespace").unwrap();
        app.type_text("label:Search pods", "").unwrap();
        app.wait(std::time::Duration::from_millis(160)).unwrap();
        app.wait_for_gone("label:Copy namespace", std::time::Duration::from_secs(2))
            .unwrap();
        app.press_key("down").unwrap();
        app.wait(std::time::Duration::from_millis(100)).unwrap();
        assert!(
            !app.screen().matches("label:Pod details").unwrap(),
            "the closed menu must not take search focus back to the table"
        );
    }

    #[test]
    fn final_tab_close_button_returns_to_overview_and_cmd_w_there_hides() {
        let mut app = start();
        let (closes, _retained) = observe_window_hides(&mut app);
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
        // The last tab closes to Overview, which has no tab: the window stays.
        app.press("label:Close pods").unwrap();
        app.wait_for_gone("label:Work tab Pods", std::time::Duration::from_secs(2))
            .unwrap();
        app.wait(std::time::Duration::from_millis(200)).unwrap();
        assert_eq!(closes.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(app.window_state("main").unwrap().unwrap().visible);
        // ⌘W on Overview, with nothing left to close, hides the window.
        app.press_key("mod+w").unwrap();
        app.wait_until(
            "Overview's ⌘W hides the window",
            std::time::Duration::from_secs(2),
            |_| closes.load(std::sync::atomic::Ordering::Relaxed) == 1,
        )
        .unwrap();
        assert!(!app.window_state("main").unwrap().unwrap().visible);
    }

    #[test]
    fn sidebar_drag_and_keyboard_resize_share_the_bounded_width() {
        let mut app = start();
        app.wait_state("label:Resize sidebar, 224 points").unwrap();
        app.drag(
            "label:Resize sidebar, 224 points",
            Point::new(px(80.), px(0.)),
            nsh_testing::DragOptions::default(),
        )
        .unwrap();
        app.wait_state("label:Resize sidebar, 304 points").unwrap();
        app.press("label:Resize sidebar with keyboard").unwrap();
        app.press_key("right").unwrap();
        app.wait_state("label:Resize sidebar, 320 points").unwrap();
        app.press_key("home").unwrap();
        app.wait_state("label:Resize sidebar, 200 points").unwrap();
        app.press_key("end").unwrap();
        app.wait_state("label:Resize sidebar, 440 points").unwrap();
    }

    #[test]
    fn standard_navigation_is_visible_without_discovery_and_never_guesses_capabilities() {
        let mut app = start();
        for (section, destinations) in [
            (
                "Networking",
                vec!["Services", "Ingresses", "NetworkPolicies"],
            ),
            ("Configuration", vec!["Secrets", "ConfigMaps"]),
            ("Storage", vec!["PersistentVolumes", "StorageClasses"]),
            ("Access control", vec!["Roles", "RoleBindings"]),
        ] {
            app.press(&format!("label:{section}")).unwrap();
            for name in destinations {
                app.wait_state(&format!("label:{name}")).unwrap();
                assert!(
                    !app.screen().enabled(&format!("label:{name}")).unwrap(),
                    "No accepted API descriptor means no guessed action"
                );
            }
        }
        assert!(
            !app.screen()
                .texts()
                .join("\n")
                .contains("No types discovered")
        );
    }

    #[test]
    fn overview_names_issues_and_opens_one_inspected() {
        let mut app = start();
        app.wait_state("label:Named issues").unwrap();
        app.wait_state("text:Needs attention").unwrap();
        assert!(
            app.screen().count("label:/^Inspect /").unwrap() <= 5,
            "Overview names at most five issues"
        );
        app.press("label:/^Inspect / >> nth=0").unwrap();
        app.wait_until(
            "the named issue opens inside the Needs attention view",
            crate::test_wait::STATE_GUARD,
            |screen| screen.selected("label:Needs attention") == Ok(true),
        )
        .unwrap();
        app.wait_state("label:Pod details").unwrap();
    }

    #[test]
    fn tabs_switch_by_number_and_by_step() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Work tab Pods").unwrap();
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Work tab Deployments").unwrap();
        let selected = |app: &mut Headless, tab: &str| {
            app.wait_until(tab, std::time::Duration::from_secs(5), |s| {
                s.selected(&format!("label:Work tab {tab}"))
                    .unwrap_or(false)
            })
            .unwrap();
        };
        selected(&mut app, "Deployments");
        app.press_key("mod+1").unwrap();
        selected(&mut app, "Pods");
        app.press_key("mod+shift+]").unwrap();
        selected(&mut app, "Deployments");
        // Next from the last wraps to the first; ⌘9 is always the last.
        app.press_key("mod+shift+]").unwrap();
        selected(&mut app, "Pods");
        app.press_key("mod+9").unwrap();
        selected(&mut app, "Deployments");
        app.press_key("mod+shift+[").unwrap();
        selected(&mut app, "Pods");
    }

    #[test]
    fn overview_summarizes_pods_after_deployments_without_blanking() {
        let mut app = start();
        app.wait_state("text:10000 in scope").unwrap();
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Work tab Deployments").unwrap();
        app.press("label:Overview").unwrap();
        // Every frame on the way back shows the Pods answer, never a reload card.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            let screen = app.screen();
            assert!(!screen.matches("text:Loading resources").unwrap());
            if screen.matches("label:Cluster health").unwrap() {
                assert!(screen.matches("text:10000 in scope").unwrap());
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        app.wait_state("text:10000 in scope").unwrap();
    }

    #[test]
    fn overview_investigation_is_a_reversible_supported_list_filter() {
        let mut app = start();
        app.press("label:Investigate Pods").unwrap();
        app.wait_state("text:1250").unwrap();
        // The Pods header carries the user-approved All / Needs attention
        // switch; investigating selects it, and All reverses it.
        assert!(
            app.screen().selected("label:Needs attention").unwrap(),
            "investigating selects the Needs attention view"
        );
        app.press("label:All").unwrap();
        app.wait_state("text:10000").unwrap();
        app.wait_state("label:Search pods").unwrap();
    }

    #[test]
    fn settings_is_a_page_that_keeps_an_unsaved_path_across_work_tabs() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.press("label:Settings").unwrap();
        app.wait_state("label:Settings Connections").unwrap();
        // Settings covers the content without adding a tab or selecting one.
        assert!(!app.screen().matches("label:Work tab Settings").unwrap());
        assert!(!app.screen().matches("label:Work tab Pods").unwrap());
        app.press("label:Settings Connections").unwrap();
        app.type_text("label:Kubeconfig path", "/keep/this/kubeconfig")
            .unwrap();
        app.press("label:Close settings").unwrap();
        app.wait_state("label:Search pods").unwrap();
        assert!(app.screen().selected("label:Work tab Pods").unwrap());
        app.press("label:Settings").unwrap();
        app.wait_state("label:Kubeconfig path").unwrap();
        assert_eq!(
            app.screen().input_text("label:Kubeconfig path").unwrap(),
            Some("/keep/this/kubeconfig")
        );
    }

    #[test]
    fn linux_and_windows_open_the_fixture_workspace_and_close_the_last_window() {
        use nsh_core::platform::{Environment, Os};

        for os in [Os::Linux, Os::Windows] {
            let mut app = start_observed(
                nsh_core::Size::new(px(1280.), px(720.)),
                Environment {
                    os,
                    ..Default::default()
                },
                false,
                |_| {},
            );
            app.press("label:Pods").unwrap();
            app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
            assert!(!app.screen().matches("label:Open Terminal").unwrap());
            app.press_key("mod+w").unwrap();
            app.wait_for_gone("label:Work tab Pods", std::time::Duration::from_secs(2))
                .unwrap();
            assert!(app.window_state("main").unwrap().unwrap().visible);
            app.press_key("mod+w").unwrap();
            assert!(
                app.window_state("main").unwrap().is_none(),
                "{os:?} should close its last window"
            );
        }
    }

    #[test]
    fn cmd_w_closes_tabs_to_overview_then_hides_the_window() {
        use std::sync::atomic::Ordering;
        let mut app = start();
        let (closes, _retained) = observe_window_hides(&mut app);
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Search deployments").unwrap();
        app.press("label:Settings").unwrap();
        app.wait_state("label:Settings Connections").unwrap();
        // ⌘W closes Settings first and returns to the tab behind it.
        app.press_key("mod+w").unwrap();
        app.wait_state("label:Search deployments").unwrap();
        assert!(app.screen().selected("label:Work tab Deployments").unwrap());
        app.press_key("mod+w").unwrap();
        app.wait_for_gone(
            "label:Work tab Deployments",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        app.wait_state("label:Work tab Pods").unwrap();
        // The last tab closes to Overview; only ⌘W there hides the window.
        app.press_key("mod+w").unwrap();
        app.wait_for_gone("label:Work tab Pods", std::time::Duration::from_secs(2))
            .unwrap();
        app.wait(std::time::Duration::from_millis(200)).unwrap();
        assert_eq!(closes.load(Ordering::Relaxed), 0);
        app.press_key("mod+w").unwrap();
        app.wait_until(
            "Overview's ⌘W hides the window",
            std::time::Duration::from_secs(2),
            |_| closes.load(Ordering::Relaxed) == 1,
        )
        .unwrap();
        assert!(!app.window_state("main").unwrap().unwrap().visible);
        // A Dock click shows it again.
        app.reopen().unwrap();
        app.wait(std::time::Duration::from_millis(200)).unwrap();
        assert!(app.window_state("main").unwrap().unwrap().visible);
    }

    #[test]
    fn sidebar_counts_ignore_filters_and_keep_the_last_known_value() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        // The list's own unfiltered size, and the Needs attention count as a badge.
        app.wait_state("label:Pods >> text:10000").unwrap();
        assert!(app.screen().matches("label:Pods >> text:1250").unwrap());
        assert!(
            app.screen()
                .matches("label:Needs attention >> text:1250")
                .unwrap()
        );
        app.type_text("label:Search pods", "checkout-api-000040")
            .unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        assert!(
            app.screen().matches("label:Pods >> text:10000").unwrap(),
            "search does not change the sidebar count"
        );
        // Another list is watched now: Pods keeps its last known count and
        // Deployments gains its own.
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Search deployments").unwrap();
        app.wait_state("label:Deployments >> text:10000").unwrap();
        assert!(app.screen().matches("label:Pods >> text:10000").unwrap());
        assert!(app.screen().matches("label:Pods >> text:1250").unwrap());
    }

    #[test]
    fn settings_shortcut_and_close_keep_the_accepted_tab_and_filter() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.type_text("label:Search pods", "checkout-api-000040")
            .unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.press_key("mod+,").unwrap();
        app.wait_state("label:Settings page").unwrap();
        assert!(app.screen().selected("label:Settings Appearance").unwrap());
        app.press("label:Close settings").unwrap();
        app.wait_state("label:Close pods").unwrap();
        app.wait_state("text:checkout-api-000040-a7f9c").unwrap();
        app.wait_for_gone(
            "text:checkout-api-000000-a7f9c",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
    }

    #[test]
    fn tsx_host_routes_selected_uid_to_native_inspector_and_logs() {
        let mut app = start();
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
        app.press_key("escape").unwrap();
        app.press_key("down").unwrap();
        app.wait_state("label:Pod details").unwrap();
        app.press("Open sample logs").unwrap();
        // The Logs tab names its source.
        app.wait_state("text:Logs · checkout-api-000000-a7f9c")
            .unwrap();
        app.wait_state("text:Logs · payments / checkout-api-000000-a7f9c")
            .unwrap();
        app.press("label:Open resource in tab").unwrap();
        app.wait_state("label:Resource overview").unwrap();
        app.press("label:/^Work tab Logs/").unwrap();
        app.wait_state("label:Close logs").unwrap();
        app.press("role:button[Expand or collapse logs]").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.wait_state("label:Retained log reader").unwrap();
        app.wait_state("label:Close pods").unwrap();
        app.wait_state("text:Logs · payments / checkout-api-000000-a7f9c")
            .unwrap();
    }

    #[test]
    fn sidebar_has_no_sessions_and_dock_adds_a_retained_log_tab() {
        let mut app = start();
        assert!(!app.screen().matches("text:Sessions").unwrap());
        assert!(!app.screen().matches("label:Logs").unwrap());
        app.press("label:Pods").unwrap();
        app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
        app.press_key("escape").unwrap();
        app.press_key("down").unwrap();
        app.wait_state("label:Pod details").unwrap();
        app.press("Open sample logs").unwrap();
        app.wait_state("label:/^Work tab Logs/").unwrap();
        assert!(app.screen().selected("label:Work tab Pods").unwrap());
        assert!(!app.screen().matches("label:Hide logs").unwrap());
        app.press("label:/^Work tab Logs/").unwrap();
        app.wait_state("label:Close logs").unwrap();
        app.press("label:Deployments").unwrap();
        app.wait_state("label:Search deployments").unwrap();
        assert!(app.screen().matches("label:/^Work tab Logs/").unwrap());
        app.press("label:/^Close Logs/").unwrap();
        assert!(!app.screen().matches("label:/^Work tab Logs/").unwrap());
        assert!(!app.screen().matches("label:Pod log reader").unwrap());
    }
}
