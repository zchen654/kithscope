//! Retained, original-target Pod shells and attached containers. Only bounded
//! metadata crosses into TSX.
use crate::{
    pod_shell_worker::{Session, ShellWorker},
    workspace,
};
use k8s_openapi::api::core::v1::{ContainerStatus, Pod};
use kithscope_core::PodRow;
use kithscope_kube::{Connection, Object, Target, sessions::PodSessionTarget};
use nsh_base::{Terminal, TerminalApi, terminal};
use nsh_core::{element::create_root, prelude::*};
use std::sync::Arc;

const MAX_SHELLS: usize = 4;
// One bootstrap chooses an installed shell, then replaces itself. Exiting the
// chosen shell never launches another, and a transport failure is never replayed.
const AUTO_SHELL: &str = "for shell in bash ash sh; do if command -v \"$shell\" >/dev/null 2>&1; then exec \"$shell\"; fi; done; printf 'No supported shell found\\n' >&2; exit 127";

/// The session's command when it attaches to the container's own process.
const ATTACH: &str = "attach";

fn shell_command(mode: &str) -> Option<Vec<String>> {
    match mode {
        "auto" => Some(vec!["/bin/sh".into(), "-c".into(), AUTO_SHELL.into()]),
        "/bin/bash" | "/bin/ash" | "/bin/sh" => Some(vec![mode.into()]),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Surface {
    #[default]
    Hidden,
    Docked(u32),
    Expanded(u32),
}
impl Surface {
    pub fn id(self) -> Option<u32> {
        match self {
            Self::Hidden => None,
            Self::Docked(id) | Self::Expanded(id) => Some(id),
        }
    }
}

/// Whether a container can host the session: running, and for Attach also
/// keeping stdin open.
fn usable(container: &ContainerChoice, attach: bool) -> bool {
    container.running && (!attach || container.stdin)
}

fn default_container(pod: &Pod, containers: &[ContainerChoice], attach: bool) -> String {
    let annotated = pod
        .metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get("kubectl.kubernetes.io/default-container"));
    annotated
        .and_then(|name| {
            containers
                .iter()
                .find(|c| &c.name == name && usable(c, attach))
        })
        .or_else(|| {
            containers
                .iter()
                .find(|c| c.kind == "Container" && usable(c, attach))
        })
        .or_else(|| containers.iter().find(|c| usable(c, attach)))
        .map_or_else(String::new, |c| c.name.clone())
}

/// A running container keeps stdin open, so Attach has something to reach.
pub(crate) fn attachable(pod: &Pod) -> bool {
    let (Some(spec), Some(status)) = (&pod.spec, &pod.status) else {
        return false;
    };
    let running = |statuses: &Option<Vec<ContainerStatus>>, name: &str| {
        statuses.iter().flatten().any(|s| {
            s.name == name
                && s.state
                    .as_ref()
                    .is_some_and(|state| state.running.is_some())
        })
    };
    spec.containers
        .iter()
        .any(|c| c.stdin == Some(true) && running(&status.container_statuses, &c.name))
        || spec
            .init_containers
            .iter()
            .flatten()
            .any(|c| c.stdin == Some(true) && running(&status.init_container_statuses, &c.name))
        || spec.ephemeral_containers.iter().flatten().any(|c| {
            c.stdin == Some(true) && running(&status.ephemeral_container_statuses, &c.name)
        })
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ContainerChoice {
    pub name: String,
    pub kind: String,
    pub state: String,
    pub running: bool,
    /// The spec keeps stdin open (`stdin: true`).
    pub stdin: bool,
}

fn choices(pod: &Pod) -> Vec<ContainerChoice> {
    fn state(status: Option<&ContainerStatus>) -> (bool, String) {
        let Some(state) = status.and_then(|s| s.state.as_ref()) else {
            return (false, "State unavailable".into());
        };
        if state.running.is_some() {
            (true, "Running".into())
        } else if let Some(waiting) = &state.waiting {
            (
                false,
                waiting.reason.clone().unwrap_or_else(|| "Waiting".into()),
            )
        } else if let Some(terminated) = &state.terminated {
            (
                false,
                terminated
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Terminated".into()),
            )
        } else {
            (false, "State unavailable".into())
        }
    }
    let Some(spec) = &pod.spec else {
        return Vec::new();
    };
    let status = pod.status.as_ref();
    let mut result = Vec::new();
    for (name, kind, statuses, stdin) in spec
        .containers
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                "Container",
                status.and_then(|s| s.container_statuses.as_ref()),
                c.stdin,
            )
        })
        .chain(spec.init_containers.iter().flatten().map(|c| {
            (
                c.name.as_str(),
                "Init",
                status.and_then(|s| s.init_container_statuses.as_ref()),
                c.stdin,
            )
        }))
        .chain(spec.ephemeral_containers.iter().flatten().map(|c| {
            (
                c.name.as_str(),
                "Ephemeral",
                status.and_then(|s| s.ephemeral_container_statuses.as_ref()),
                c.stdin,
            )
        }))
        .take(128)
    {
        let (running, state) = state(statuses.and_then(|ss| ss.iter().find(|s| s.name == name)));
        result.push(ContainerChoice {
            name: name.into(),
            kind: kind.into(),
            running,
            state,
            stdin: stdin == Some(true),
        });
    }
    result
}

#[derive(Clone)]
struct Entry {
    id: u32,
    owner: Owner,
    connection: Connection,
    target: Target,
    containers: Signal<Vec<ContainerChoice>>,
    selected: Signal<String>,
    command: Signal<String>,
    loading: Signal<bool>,
    message: Signal<String>,
    revision: Signal<u64>,
    worker: Stored<Option<Arc<ShellWorker>>>,
    load: Stored<Option<tokio::task::AbortHandle>>,
    controls: ElementRef,
}
impl Entry {
    /// Attached to the container's own process rather than running a shell.
    fn attach(&self) -> bool {
        self.command.with_untracked(|c| c == ATTACH)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Controller {
    entries: Stored<Vec<Entry>>,
    next: Stored<u32>,
    /// A newly opened shell asks the enclosing work-tab owner for navigation.
    pub requested: Signal<Option<(u32, bool)>>,
    pub message: Signal<String>,
    pub surface: Signal<Surface>,
    pub focused: Signal<Option<u32>>,
    height: Signal<f32>,
    /// The workspace owner, where a closed shell's exit is awaited.
    owner: Owner,
}
impl Controller {
    pub fn new() -> Self {
        let controller = Self {
            entries: stored(Vec::new()),
            next: stored(1),
            requested: signal(None),
            message: signal(String::new()),
            surface: signal(Surface::Hidden),
            focused: signal(None),
            height: signal(300.),
            owner: Owner::current(),
        };
        cleanup(move || {
            for entry in controller.entries.replace(Vec::new()) {
                let _ = Self::dispose(entry);
            }
        });
        controller
    }
    fn get(self, id: u32) -> Option<Entry> {
        self.entries
            .with(|entries| entries.iter().find(|e| e.id == id).cloned())
    }
    /// Ends the session; returns how a graceful ending turns out, if one started.
    fn dispose(entry: Entry) -> Option<tokio::sync::watch::Receiver<Option<bool>>> {
        if let Some(load) = entry.load.replace(None) {
            load.abort();
        }
        let ending = entry.worker.replace(None).and_then(|worker| worker.stop());
        entry.owner.dispose();
        ending
    }
    pub fn show(self, id: u32, expanded: bool) {
        if self.get(id).is_some() {
            self.surface.set(if expanded {
                Surface::Expanded(id)
            } else {
                Surface::Docked(id)
            });
        }
    }
    pub fn hide(self) {
        self.surface.set(Surface::Hidden);
    }
    pub fn close(self, id: u32) {
        if self.surface.get_untracked().id() == Some(id) {
            self.hide();
        }
        if self.focused.get_untracked() == Some(id) {
            self.focused.set(None);
        }
        let entry = self.entries.with(|entries| {
            entries
                .iter()
                .position(|e| e.id == id)
                .map(|at| entries.remove(at))
        });
        self.message.set(String::new());
        let Some(entry) = entry else { return };
        let pod = entry.target.name.clone();
        let Some(mut ending) = Self::dispose(entry) else {
            return;
        };
        // The connection is dropped either way; say so when the remote side never
        // confirmed its exit, since what ran there may still be running.
        let message = self.message;
        self.owner.run(|| {
            spawn(async move {
                while ending.borrow().is_none() {
                    if ending.changed().await.is_err() {
                        break;
                    }
                }
                if *ending.borrow() != Some(true) {
                    message.set(format!(
                        "The shell on {pod} closed without confirming its exit. Anything it started may still be running."
                    ));
                }
            })
        });
    }
    pub fn title(self, id: u32) -> String {
        self.get(id).map_or_else(
            || "Shell".into(),
            |e| {
                let kind = if e.attach() { "Attach" } else { "Shell" };
                format!("{kind} · {}", e.target.name)
            },
        )
    }
    pub fn context(self, id: u32) -> String {
        self.get(id).map_or_else(String::new, |e| {
            format!(
                "{} / {} / {} · UID {}",
                e.connection.context, e.target.namespace, e.target.name, e.target.uid
            )
        })
    }
    pub fn open_row(self, c: workspace::State, row: &PodRow, container: Option<String>) {
        let shell = c.settings.get_untracked().default_shell.key();
        self.open_row_with(c, row, container, shell.into());
    }
    /// Attaches to a container of the row's Pod (`kubectl attach -i`).
    pub fn attach_row(self, c: workspace::State, row: &PodRow, container: Option<String>) {
        self.open_row_with(c, row, container, ATTACH.into());
    }
    fn open_row_with(
        self,
        c: workspace::State,
        row: &PodRow,
        container: Option<String>,
        command: String,
    ) {
        if c.resource_kind.get_untracked() != kithscope_kube::Kind::Pods
            || !c.live_mode.get_untracked()
        {
            return;
        }
        let shown = c.snapshot.get_untracked();
        if !c.service.with(|s| s.allows_target(&shown, &row.uid)) {
            return;
        }
        let Some(target) = c.kube_view.with_untracked(|v| {
            v.targets
                .iter()
                .find(|t| t.uid == row.uid && t.kind == kithscope_kube::Kind::Pods)
                .cloned()
        }) else {
            return;
        };
        let Some(connection) = c.kube_service.with(|s| s.edit_connection(&target)) else {
            return;
        };
        self.open_with_command(c, connection, target, container, command);
    }
    pub fn open(
        self,
        c: workspace::State,
        connection: Connection,
        target: Target,
        container: Option<String>,
    ) {
        let shell = c.settings.get_untracked().default_shell.key();
        self.open_with_command(c, connection, target, container, shell.into());
    }
    /// Attaches to a container of the original Pod (`kubectl attach -i`).
    pub fn attach(
        self,
        c: workspace::State,
        connection: Connection,
        target: Target,
        container: Option<String>,
    ) {
        self.open_with_command(c, connection, target, container, ATTACH.into());
    }
    fn open_with_command(
        self,
        c: workspace::State,
        connection: Connection,
        target: Target,
        container: Option<String>,
        command: String,
    ) {
        if target.kind != kithscope_kube::Kind::Pods
            || target.stamp.connection != connection.id
            || target.stamp.epoch != connection.epoch
        {
            return;
        }
        if self.entries.with(|entries| entries.len() >= MAX_SHELLS) {
            self.message
                .set("Close a shell tab before opening another (4 open).".into());
            return;
        }
        let id = self.next.get();
        let Some(next) = id.checked_add(1) else {
            return;
        };
        self.next.replace(next);
        let (owner, entry) = create_root(|| Entry {
            id,
            owner: Owner::current(),
            connection: connection.clone(),
            target: target.clone(),
            containers: signal(Vec::new()),
            selected: signal(container.unwrap_or_default()),
            command: signal(command),
            loading: signal(true),
            message: signal(String::new()),
            revision: signal(0),
            worker: stored(None),
            load: stored(None),
            controls: element_ref(),
        });
        let entry = Entry { owner, ..entry };
        self.entries.with(|entries| entries.push(entry.clone()));
        self.message.set(String::new());
        self.requested.set(Some((
            id,
            matches!(self.surface.get_untracked(), Surface::Expanded(_)),
        )));
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let attach = entry.attach();
        let job = runtime.spawn(async move {
            let detail = connection.detail(&target).await?;
            Ok::<_, kithscope_kube::Error>(match detail.object {
                Object::Pod(pod) => {
                    let containers = choices(&pod);
                    let selected = default_container(&pod, &containers, attach);
                    (containers, selected)
                }
                _ => (Vec::new(), String::new()),
            })
        });
        entry.load.replace(Some(job.abort_handle()));
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                let Some(entry) = self.get(id) else { return };
                entry.load.replace(None);
                entry.loading.set(false);
                match result {
                    Ok(Ok((containers, default))) => {
                        if entry.selected.get_untracked().is_empty() {
                            entry.selected.set(default);
                        }
                        entry.containers.set(containers);
                        self.start(c, &entry);
                    }
                    Ok(Err(error)) => entry.message.set(error.message),
                    Err(_) => entry.message.set(
                        "Could not load the original Pod. Open a new shell from its current row."
                            .into(),
                    ),
                }
            })
        });
    }
    pub fn open_dynamic(
        self,
        c: workspace::State,
        connection: Connection,
        target: kithscope_kube::dynamic::ResourceTarget,
    ) {
        if target.resource.group.is_empty()
            && target.resource.plural == "pods"
            && target.resource.kind == "Pod"
            && let Some(namespace) = target.namespace
        {
            self.open(
                c,
                connection,
                Target {
                    stamp: target.stamp,
                    kind: kithscope_kube::Kind::Pods,
                    namespace,
                    name: target.name,
                    uid: target.uid,
                },
                None,
            );
        }
    }
    fn start(self, c: workspace::State, entry: &Entry) {
        if entry.loading.get_untracked() || entry.worker.get().is_some() {
            return;
        }
        let attach = entry.attach();
        if !entry.containers.with_untracked(|cs| {
            cs.iter()
                .any(|c| c.name == entry.selected.get_untracked() && usable(c, attach))
        }) {
            entry.message.set(if attach {
                "No running container keeps stdin open.".into()
            } else {
                "No running container available. Use logs to inspect stopped containers.".into()
            });
            return;
        }
        let session = if attach {
            Session::Attach
        } else {
            let Some(command) = shell_command(&entry.command.get_untracked()) else {
                return;
            };
            Session::Exec(command)
        };
        let worker = ShellWorker::start(
            c.kube_service.with(|s| s.edit_runtime()),
            entry.connection.clone(),
            PodSessionTarget {
                target: entry.target.clone(),
                container: entry.selected.get_untracked(),
            },
            session,
        );
        // The view redraws when the worker publishes, never on a poll; a
        // replaced worker's wake stops following it.
        let wake = worker.wake();
        let (slot, revision) = (entry.worker, entry.revision);
        entry.owner.run(|| {
            spawn(async move {
                loop {
                    wake.changed().await;
                    if !slot.with(|w| w.as_ref().is_some_and(|w| wake.follows(w))) {
                        break;
                    }
                    revision.update(|r| *r += 1);
                }
            })
        });
        entry.worker.replace(Some(Arc::new(worker)));
        entry.message.set(String::new());
        entry.revision.update(|r| *r += 1);
    }
    fn command(self, c: workspace::State, entry: &Entry, command: ShellCommand) {
        match command.action.as_str() {
            "expand" => self.show(entry.id, true),
            "collapse" => self.show(entry.id, false),
            // Stop detaches an attached session and keeps its tab; the
            // container's process keeps running.
            "stop" => {
                if entry.attach()
                    && let Some(worker) = entry.worker.get()
                {
                    let _ = worker.stop();
                    entry.revision.update(|r| *r += 1);
                }
            }
            "container" => {
                let attach = entry.attach();
                if let Some(name) = command.value.filter(|name| {
                    entry.containers.with_untracked(|cs| {
                        cs.iter().any(|c| &c.name == name && usable(c, attach))
                    })
                }) && name != entry.selected.get_untracked()
                {
                    self.open_with_command(
                        c,
                        entry.connection.clone(),
                        entry.target.clone(),
                        Some(name),
                        entry.command.get_untracked(),
                    );
                }
            }
            "shell" => {
                if let Some(shell) = command.value.filter(|s| shell_command(s).is_some())
                    && shell != entry.command.get_untracked()
                {
                    self.open_with_command(
                        c,
                        entry.connection.clone(),
                        entry.target.clone(),
                        Some(entry.selected.get_untracked()),
                        shell,
                    );
                }
            }
            "new" => self.open_with_command(
                c,
                entry.connection.clone(),
                entry.target.clone(),
                Some(entry.selected.get_untracked()),
                entry.command.get_untracked(),
            ),
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ShellCommand {
    pub sequence: u32,
    pub action: String,
    pub value: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ShellView {
    pub name: String,
    pub namespace: String,
    pub origin: String,
    pub uid: String,
    pub containers: Vec<ContainerChoice>,
    pub container: String,
    pub shell: String,
    /// Attached to the container's own process (no shell).
    pub attach: bool,
    pub loading: bool,
    pub started: bool,
    pub active: bool,
    pub running: bool,
    /// The shell exited with status 0 (`exit`, Ctrl-D): its tab closes like
    /// Close. An unsuccessful exit stays, with its status, output and Retry.
    pub exited_cleanly: bool,
    pub status: String,
    pub message: String,
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct PodShellHostProps {
    /// Original shell session key allocated by the workspace owner.
    pub session_id: Prop<u32>,
    /// Whether the shell work tab is visible and interactive.
    pub active: Prop<bool>,
    /// Ordered setup or lifecycle intent. Input/output remains native Rust.
    pub command: Prop<Option<ShellCommand>>,
    /// Presentation children inheriting the retained session owner.
    pub children: Prop<Children>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum PodShellHostEvent {
    /// Bounded setup, target and lifecycle metadata for this shell only.
    Change(ShellView),
}
/// Metadata and lifecycle of one original-target shell; no terminal text enters JS.
#[component]
pub fn PodShellHost(props: PodShellHostProps, cx: Scope<PodShellHostEvent>) -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("shell belongs in Workspace");
    let controller = use_context::<Controller>().expect("shell owner");
    let entry = controller
        .get(props.session_id.get_untracked())
        .expect("accepted shell key");
    provide_context(entry.clone());
    let last = stored(None);
    let command_entry = entry.clone();
    effect(move || {
        if !props.active.get() {
            return;
        }
        let Some(command) = props.command.get() else {
            return;
        };
        if last.get() == Some(command.sequence) {
            return;
        }
        last.replace(Some(command.sequence));
        controller.command(c, &command_entry, command);
    });
    // Only the session's metadata reaches TSX, and only when it changes: an
    // echo redraws the native terminal without any script work.
    let emitted = stored(None::<ShellView>);
    effect(move || {
        entry.revision.get();
        let snapshot = entry.worker.get().map(|w| w.snapshot());
        let attach = entry.command.with(|c| c == ATTACH);
        let container = entry.selected.get();
        let view = ShellView {
            name: entry.target.name.clone(),
            namespace: entry.target.namespace.clone(),
            origin: entry.connection.context.to_string(),
            uid: entry.target.uid.clone(),
            containers: entry.containers.get(),
            container,
            shell: entry.command.get(),
            attach,
            loading: entry.loading.get(),
            started: snapshot.is_some(),
            active: snapshot.as_ref().is_some_and(|s| s.status.is_active()),
            running: snapshot.as_ref().is_some_and(|s| s.status.is_running()),
            exited_cleanly: !attach
                && snapshot.as_ref().is_some_and(|s| {
                    matches!(
                        s.status,
                        crate::pod_shell_worker::Status::Exited { success: true, .. }
                    )
                }),
            status: snapshot
                .as_ref()
                .map_or_else(|| "Loading containers…".into(), |s| s.status.label(attach)),
            message: if entry.message.get().is_empty() {
                controller.message.get()
            } else {
                entry.message.get()
            },
        };
        if emitted.with(|last| last.as_ref() != Some(&view)) {
            emitted.replace(Some(view.clone()));
            cx.emit(PodShellHostEvent::Change(view));
        }
    });
    view().flex_1().min_w(px(0.)).child(props.children)
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct PodShellTerminalProps {
    /// Active shell work tab; hidden sessions must not own keyboard input.
    pub active: Prop<bool>,
}
/// Native terminal renderer attached directly to its retained Rust worker.
#[component]
pub fn PodShellTerminal(props: PodShellTerminalProps) -> impl IntoElement {
    // Settings › Shell & logs; a new terminal takes the size in effect when it opens.
    let text_size = use_context::<workspace::State>()
        .map_or(12., |c| c.settings.get_untracked().terminal_text.points());
    let entry = use_context::<Entry>().expect("terminal belongs in PodShellHost");
    let worker = entry.worker.get().expect("started terminal");
    let resize_worker = worker.clone();
    provide_context(worker.factory());
    let terminal_ref = component_ref::<Terminal>();
    let controls = entry.controls;
    let controller = use_context::<Controller>().expect("shell owner");
    let id = entry.id;
    let running = computed({
        let entry = entry.clone();
        move || {
            entry.revision.get();
            entry
                .worker
                .get()
                .is_some_and(|w| w.snapshot().status.is_running())
        }
    });
    let active = move || props.active.get() && running.get();
    let refresh_entry = entry.clone();
    effect(move || {
        refresh_entry.revision.get();
        if let Some(terminal) = terminal_ref.api::<TerminalApi>() {
            terminal.write(String::new());
        }
    });
    let focused = stored(false);
    let laid_out = signal(false);

    effect(move || {
        let active = active();
        if !active {
            if let Some(terminal) = terminal_ref.api::<TerminalApi>() {
                terminal.blur();
            }
            focused.replace(false);
            if controller.focused.get_untracked() == Some(id) {
                controller.focused.set(None);
            }
        } else if laid_out.get()
            && !focused.get()
            && let Some(terminal) = terminal_ref.api::<TerminalApi>()
        {
            terminal.focus();
            focused.replace(true);
        }
    });
    // Terminal sends Tab/Escape to the remote program. This explicit route
    // returns to normal application controls without stopping the session.
    effect(move || {
        if props.active.get() {
            on_key_with(
                "mod+escape",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if let Some(terminal) = terminal_ref.api::<TerminalApi>() {
                        terminal.blur();
                    }
                    controls.focus();
                },
            );
        }
    });
    let input_entry = entry.clone();
    let label = if entry.attach() {
        "Attached terminal"
    } else {
        "Pod shell terminal"
    };
    view()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .on_layout(move |bounds: &Bounds<Points>| {
            // A retained hidden tab reports zero bounds. Wait for a nonzero
            // layout before requesting keyboard ownership. Layout is not an
            // acknowledgment that native focus has completed.
            laid_out.set(bounds.size.width.0 > 0. && bounds.size.height.0 > 0.);
        })
        .child(
            terminal()
                .component_ref(&terminal_ref)
                .flex_1()
                .min_h(px(0.))
                .min_w(px(0.))
                .px(px(12.))
                .pt(px(6.))
                .pb(px(8.))
                .font_size(px(text_size))
                .line_height(px((text_size * 1.5).round()))
                .scrollback(1000)
                .max_cols(crate::pod_shell_worker::MAX_COLS as u32)
                .max_rows(crate::pod_shell_worker::MAX_ROWS as u32)
                .active(active)
                .accessibility_label(label)
                .cursor_class("bg-foreground/50")
                .on_focus_change(move |has_focus: &bool| {
                    // Track real focus, so a terminal that lost the keyboard
                    // (to a confirmation, a menu) takes it again when shown.
                    focused.replace(*has_focus);
                    if *has_focus {
                        controller.focused.set(Some(id));
                    } else if controller.focused.get_untracked() == Some(id) {
                        controller.focused.set(None);
                    }
                })
                .on_resize(move |event: &nsh_base::TerminalEvent| {
                    if let nsh_base::TerminalEvent::Resize(cols, rows) = event {
                        resize_worker.resize(*cols as u16, *rows as u16);
                    }
                })
                .on_data(move |data: &SharedString| {
                    if active()
                        && let Err(message) = worker.send(data.as_str())
                    {
                        input_entry.message.set(message);
                    }
                }),
        )
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct PodShellLayoutProps {
    /// Resource area and retained utility children.
    pub children: Prop<Children>,
}
#[derive(Clone, Copy)]
struct AvailableHeight(Signal<f32>);
/// The outer utility area measures once, independently of its dock allocation.
#[component]
pub fn PodShellLayout(props: PodShellLayoutProps) -> impl IntoElement {
    let height = signal(0.);
    provide_context(AvailableHeight(height));
    view()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .on_layout(move |b: &Bounds<Points>| height.set(b.size.height.0))
        .child(props.children)
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct PodShellDockProps {
    /// Whether this dock participates in the workspace layout.
    pub active: Prop<bool>,
    /// Whether the shell occupies all available workspace height.
    pub expanded: Prop<bool>,
    /// Retained original-target shell pages.
    pub children: Prop<Children>,
}
/// One resizable shell pane, independent of the browsing resource.
#[component]
pub fn PodShellDock(props: PodShellDockProps) -> impl IntoElement {
    let controller = use_context::<Controller>().expect("shell owner");
    let available = use_context::<AvailableHeight>().expect("shell layout").0;
    let focused = signal(false);
    let handle = element_ref();
    let drag = stored(300.);
    let bounded = move |h: f32| h.clamp(160., (available.get() - 120.).max(160.));
    effect(move || {
        if focused.get() && props.active.get() && !props.expanded.get() {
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
                        controller
                            .height
                            .set(bounded(controller.height.get() + delta))
                    },
                );
            }
        }
    });
    effect(move || {
        if (!props.active.get() || props.expanded.get()) && focused.get_untracked() {
            handle.blur();
            focused.set(false);
        }
    });
    // Like the log reader, the shell pane is a raised card inset
    // 8pt (sides and bottom) inside the content panel, collapsed or expanded.
    let inset = 8.;
    view()
        .accessibility_elements_hidden(move || !props.active.get())
        .flex_shrink_0()
        .min_w(px(0.))
        .overflow_hidden()
        .app_class(move || {
            props.active.get().then(|| {
                if props.expanded.get() {
                    "m-2 rounded-xl border border-line bg-raised shadow-xl".into()
                } else {
                    "mx-2 mb-2 rounded-xl border border-line bg-raised shadow-xl".into()
                }
            })
        })
        .h(move || {
            px(if !props.active.get() {
                0.
            } else if props.expanded.get() {
                (available.get() - inset * 2.).max(0.)
            } else {
                bounded(controller.height.get()).min((available.get() - inset).max(0.))
            })
        })
        .child(props.children)
        .child(
            view()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(7.))
                .app_class(move || {
                    if props.active.get() && !props.expanded.get() {
                        None
                    } else {
                        Some("hidden".into())
                    }
                })
                .element_ref(&handle)
                .accessibility_elements_hidden(move || !props.active.get() || props.expanded.get())
                .focusable(move || props.active.get() && !props.expanded.get())
                .role(AccessibilityRole::Adjustable)
                .label("Resize shell pane with keyboard")
                .hint("Up enlarges, Down shrinks, Home minimizes, End maximizes")
                .on_focus(move || focused.set(true))
                .on_blur(move || focused.set(false))
                .on_press(move || handle.focus())
                .child(
                    nsh_base::resize_handle()
                        .axis(nsh_core::geometry::Axis::Vertical)
                        .edge(nsh_base::HandleEdge::Leading)
                        .disabled(move || !props.active.get() || props.expanded.get())
                        .accessibility_label(move || {
                            Some(
                                format!("Resize shell pane, {:.0} points", controller.height.get())
                                    .into(),
                            )
                        })
                        .on_drag_start(move || {
                            handle.focus();
                            drag.replace(controller.height.get());
                        })
                        .on_drag_move(move |by: &Points| {
                            controller.height.set(bounded(drag.get() - by.0))
                        }),
                ),
        )
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct PodShellToolbarProps {
    /// A visible toolbar accepts keyboard focus.
    pub active: Prop<bool>,
    /// Compact shell identity and session controls.
    pub children: Prop<Children>,
}
/// Keyboard return target for the native terminal escape route.
#[component]
pub fn PodShellToolbar(props: PodShellToolbarProps) -> impl IntoElement {
    let entry = use_context::<Entry>().expect("shell toolbar");
    view()
        .element_ref(&entry.controls)
        .focusable(props.active)
        .label("Shell controls")
        .app_class("focus:bg-hover focus:outline-2 focus:outline-ring")
        .child(props.children)
}

/// Shell setup for the original Pod displayed in a generic retained detail view.
#[component]
pub fn PodShellAction() -> impl IntoElement {
    use crate::presentation::{TextStyle, Typeset};
    let c = use_context::<workspace::State>().expect("workspace action");
    let workflow = use_context::<crate::resource_workflow::Controller>().expect("resource owner");
    let shells = use_context::<Controller>().expect("shell owner");
    dynamic(move || {
        let (_, target) = workflow.operation_current()?;
        if !target.resource.group.is_empty()
            || target.resource.plural != "pods"
            || target.resource.kind != "Pod"
        {
            return None;
        }
        Some(
            view()
                .px(px(16.))
                .py(px(8.))
                .items_start()
                .flex_shrink_0()
                .child(
                    nsh_base::button()
                        .app_class(crate::presentation::outlined_control_class)
                        .h(px(30.))
                        .px(px(8.))
                        .accessibility_label("Shell for this Pod")
                        .disabled(move || {
                            !c.generic_route.get()
                                || c.settings_open.get()
                                || c.connections_open.get()
                                || workflow.view().editing
                                || workflow.operation_current().is_none()
                        })
                        .on_press(move || {
                            if c.generic_route.get_untracked()
                                && !c.settings_open.get_untracked()
                                && let Some((connection, target)) = workflow.operation_current()
                            {
                                shells.open_dynamic(c, connection, target);
                            }
                        })
                        .child(
                            crate::presentation::control_content(6.)
                                .child(crate::presentation::icon("square-terminal"))
                                .child(text("Shell").typeset(TextStyle::Caption)),
                        ),
                ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correct_status_collection_determines_running_containers() {
        let pod: Pod = serde_json::from_value(serde_json::json!({"metadata":{"name":"p"},"spec":{"containers":[{"name":"main","image":"x"},{"name":"missing","image":"x"}],"initContainers":[{"name":"setup","image":"x"}],"ephemeralContainers":[{"name":"debugger","image":"x"}]},"status":{"containerStatuses":[{"name":"main","image":"x","imageID":"x","ready":false,"restartCount":0,"state":{"running":{}}}],"initContainerStatuses":[{"name":"setup","image":"x","imageID":"x","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0,"reason":"Completed"}}}],"ephemeralContainerStatuses":[{"name":"debugger","image":"x","imageID":"x","ready":false,"restartCount":0,"state":{"running":{}}}]}})).unwrap();
        let containers = choices(&pod);
        assert!(
            containers
                .iter()
                .find(|c| c.name == "main")
                .unwrap()
                .running
        );
        assert!(
            containers
                .iter()
                .find(|c| c.name == "debugger")
                .unwrap()
                .running
        );
        assert!(
            !containers
                .iter()
                .find(|c| c.name == "missing")
                .unwrap()
                .running
        );
        assert_eq!(
            containers.iter().find(|c| c.name == "setup").unwrap().state,
            "Completed"
        );
    }
}

#[cfg(test)]
mod defaults_tests {
    use super::*;
    #[test]
    fn default_container_uses_only_running_targets_and_regular_containers_first() {
        let pod: Pod = serde_json::from_value(serde_json::json!({
            "metadata":{"annotations":{"kubectl.kubernetes.io/default-container":"sidecar"}},
            "spec":{"containers":[{"name":"app"},{"name":"sidecar"}],"initContainers":[{"name":"init"}]},
            "status":{"containerStatuses":[
                {"name":"app","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}},
                {"name":"sidecar","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}}],
                "initContainerStatuses":[{"name":"init","image":"fixture","imageID":"fixture","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0}}}]}
        })).unwrap();
        let mut inventory = choices(&pod);
        assert_eq!(default_container(&pod, &inventory, false), "sidecar");
        inventory
            .iter_mut()
            .find(|c| c.name == "sidecar")
            .unwrap()
            .running = false;
        assert_eq!(default_container(&pod, &inventory, false), "app");
        inventory.iter_mut().for_each(|c| c.running = false);
        assert!(default_container(&pod, &inventory, false).is_empty());
        assert!(shell_command("untrusted executable").is_none());
        assert!(shell_command(ATTACH).is_none());
    }
    #[test]
    fn attach_defaults_only_to_running_containers_that_keep_stdin_open() {
        let pod: Pod = serde_json::from_value(serde_json::json!({
            "metadata":{"annotations":{"kubectl.kubernetes.io/default-container":"app"}},
            "spec":{"containers":[{"name":"app"},{"name":"repl","stdin":true,"tty":true},{"name":"idle","stdin":true}]},
            "status":{"containerStatuses":[
                {"name":"app","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}},
                {"name":"repl","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}},
                {"name":"idle","image":"fixture","imageID":"fixture","ready":false,"restartCount":0,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}
        })).unwrap();
        let inventory = choices(&pod);
        let repl = inventory.iter().find(|c| c.name == "repl").unwrap();
        assert!(repl.stdin);
        assert_eq!(default_container(&pod, &inventory, false), "app");
        assert_eq!(default_container(&pod, &inventory, true), "repl");
        assert!(attachable(&pod));
        let mut stopped = pod.clone();
        stopped
            .status
            .as_mut()
            .unwrap()
            .container_statuses
            .as_mut()
            .unwrap()[1]
            .state = Some(Default::default());
        assert!(!attachable(&stopped));
    }
    #[cfg(unix)]
    #[test]
    fn auto_bootstrap_executes_first_available_shell_once_even_after_nonzero_exit() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "kithscope-shell-defaults-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        let log = path.join("chosen");
        for shell in ["bash", "ash", "sh"] {
            let file = path.join(shell);
            std::fs::write(
                &file,
                format!(
                    "#!/bin/sh\nprintf '{shell}\\n' >> \\\"$KITHSCOPE_TEST_SHELL_LOG\\\"\nexit 7\n"
                )
                .replace("\\\"", "\""),
            )
            .unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for expected in ["bash", "ash", "sh"] {
            let command = shell_command("auto").unwrap();
            let exit = std::process::Command::new(&command[0])
                .args(&command[1..])
                .env("PATH", &path)
                .env("KITHSCOPE_TEST_SHELL_LOG", &log)
                .status()
                .unwrap();
            assert_eq!(exit.code(), Some(7));
            assert_eq!(
                std::fs::read_to_string(&log).unwrap(),
                format!("{expected}\n")
            );
            std::fs::remove_file(&log).unwrap();
            std::fs::remove_file(path.join(expected)).unwrap();
        }
        let command = shell_command("auto").unwrap();
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(127));
        assert!(String::from_utf8_lossy(&output.stderr).contains("No supported shell found"));
        std::fs::remove_dir_all(path).unwrap();
    }
}
