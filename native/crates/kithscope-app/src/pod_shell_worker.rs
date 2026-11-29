//! Original-target Pod shells and attached containers. Transport, parsing and
//! retained output stay on the Rust service runtime; the native terminal reads one
//! latched immutable snapshot.
use k8s_openapi::api::core::v1::Pod;
use kithscope_kube::sessions::{TerminalEvent, TerminalInput, TerminalMode, TerminalRequest};
use kithscope_kube::{Connection, ErrorKind, Object, sessions::PodSessionTarget};
use nsh_base::{
    TerminalCursor, TerminalEmulator, TerminalEmulatorEvent, TerminalEmulatorFactory, TerminalLine,
    TerminalModes, TerminalSize, VtEmulator,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

pub(crate) const MAX_COLS: u16 = 240;
pub(crate) const MAX_ROWS: u16 = 100;
const MAX_CELLS: usize = 128_000;
// Old scrollback rows retain their original width after a resize. Budget every
// row at the maximum width, including both primary and alternate screens.
const HISTORY_ROWS: usize = MAX_CELLS / MAX_COLS as usize - 2 * MAX_ROWS as usize;
/// Typed keys queue here while the worker is busy (a resize reflow); a full
/// queue stops the shell rather than dropping keys. It matches the session's
/// queue, and `MAX_INPUT` bounds each action (4 MiB in all).
const INPUT_ACTIONS: usize = 64;
const MAX_INPUT: usize = 64 * 1024;
/// One display frame: output reaches the terminal within a frame of arriving,
/// and a burst is still coalesced into one snapshot per frame.
const SNAPSHOT_PERIOD: Duration = Duration::from_millis(16);

/// What one session runs: an explicit command, or the container's own process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    Exec(Vec<String>),
    /// `kubectl attach -i`: no command; the TTY follows the container's spec.
    Attach,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Connecting,
    Running,
    Exited {
        success: bool,
        code: Option<i32>,
    },
    Stopped,
    /// An attach session ended (Stop, or the stream closed); the container
    /// keeps running.
    Detached,
    /// The original Pod's UID no longer answers to its name.
    Replaced,
    Failed(String),
}
impl Status {
    /// The status as the session's header says it.
    pub(crate) fn label(&self, attach: bool) -> String {
        match self {
            Self::Running if attach => "Attached".into(),
            _ => self.text(),
        }
    }
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Connecting => "Connecting".into(),
            Self::Running => "Running".into(),
            Self::Detached => "Detached".into(),
            Self::Replaced => "Pod replaced".into(),
            Self::Exited {
                code: Some(code), ..
            } => format!("Exited · code {code}"),
            Self::Exited { success: true, .. } => "Exited".into(),
            Self::Exited { .. } => "Exited · unsuccessful".into(),
            Self::Stopped => "Stopped".into(),
            Self::Failed(message) => format!("Failed · {message}"),
        }
    }
    pub(crate) fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }
    pub(crate) fn is_active(&self) -> bool {
        matches!(self, Self::Connecting | Self::Running)
    }
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) revision: u64,
    pub(crate) size: TerminalSize,
    pub(crate) status: Status,
    lines: Arc<[TerminalLine]>,
    cursor: Option<TerminalCursor>,
    modes: TerminalModes,
}
impl Snapshot {
    fn initial() -> Self {
        Self {
            revision: 0,
            size: TerminalSize::default(),
            status: Status::Connecting,
            lines: Arc::from([]),
            cursor: None,
            modes: TerminalModes::default(),
        }
    }
}

struct Published {
    snapshot: Arc<Snapshot>,
    closed: bool,
    accepting_input: bool,
}
/// The published screen and input state, and the UI's wake-up: each publish
/// wakes the shell's view at once instead of waiting for a poll.
struct Shared(Mutex<Published>, tokio::sync::Notify);
impl Shared {
    fn new() -> Self {
        Self(
            Mutex::new(Published {
                snapshot: Arc::new(Snapshot::initial()),
                closed: false,
                accepting_input: false,
            }),
            tokio::sync::Notify::new(),
        )
    }
    fn snapshot(&self) -> Arc<Snapshot> {
        self.0.lock().unwrap().snapshot.clone()
    }
    fn publish(&self, mut snapshot: Snapshot) {
        let mut published = self.0.lock().unwrap();
        if published.closed {
            return;
        }
        snapshot.revision = published.snapshot.revision.saturating_add(1);
        if !snapshot.status.is_active() {
            published.closed = true;
            published.accepting_input = false;
        }
        published.snapshot = Arc::new(snapshot);
        drop(published);
        self.1.notify_one();
    }
    fn close(&self, status: Status) {
        let mut published = self.0.lock().unwrap();
        if published.closed {
            return;
        }
        let mut snapshot = (*published.snapshot).clone();
        snapshot.revision = snapshot.revision.saturating_add(1);
        snapshot.status = status;
        snapshot.cursor = None;
        published.snapshot = Arc::new(snapshot);
        published.closed = true;
        published.accepting_input = false;
        drop(published);
        self.1.notify_one();
    }
    fn closed(&self) -> bool {
        self.0.lock().unwrap().closed
    }
}

/// Resolves after each publish of one session's screen.
pub(crate) struct ShellWake(Arc<Shared>);
impl ShellWake {
    /// After the next publish, or at once if one happened since the last wait.
    pub(crate) async fn changed(&self) {
        self.0.1.notified().await;
    }
    /// Whether `worker` is the session this wakes for.
    pub(crate) fn follows(&self, worker: &ShellWorker) -> bool {
        Arc::ptr_eq(&self.0, &worker.shared)
    }
}

pub(crate) struct ShellWorker {
    shared: Arc<Shared>,
    /// Attached to the container's own process: stopping only detaches.
    attach: bool,
    input: mpsc::Sender<Vec<u8>>,
    size: watch::Sender<TerminalSize>,
    /// Set once on close: the session ends itself gracefully before the transport.
    ending: watch::Sender<bool>,
    /// How a graceful ending went: `Some(true)` once the remote exit is
    /// confirmed or the session ended by itself, `Some(false)` when it was not
    /// confirmed in time. A worker aborted first never reports (also unconfirmed).
    exit: watch::Receiver<Option<bool>>,
    runtime: tokio::runtime::Handle,
    task: JoinHandle<()>,
}

/// How long a closing session may take to confirm its remote exit before the
/// transport is dropped anyway.
pub(crate) const END_GRACE: Duration = Duration::from_secs(2);
impl ShellWorker {
    /// Starts only this explicitly accepted Pod/container/command. No config is
    /// loaded, no command fallback is attempted, and no input is replayed.
    pub(crate) fn start(
        runtime: tokio::runtime::Handle,
        connection: Connection,
        target: PodSessionTarget,
        session: Session,
    ) -> Self {
        let attach = session == Session::Attach;
        let shared = Arc::new(Shared::new());
        let (input, incoming) = mpsc::channel(INPUT_ACTIONS);
        let (size, requested_size) = watch::channel(TerminalSize::default());
        let (ending, end_requested) = watch::channel(false);
        let (exit_report, exit) = watch::channel(None::<bool>);
        let owned = shared.clone();
        let spawner = runtime.clone();
        let task = runtime.spawn(async move {
            let checked = async {
                let detail = connection.detail(&target.target).await.map_err(failure)?;
                let Object::Pod(pod) = detail.object else {
                    return Err(Status::Failed(
                        "Choose a Pod container for this shell.".to_owned(),
                    ));
                };
                require_running(&pod, &target.container)
                    .map_err(|message| Status::Failed(bounded_error(&message)))?;
                // Attach takes the container's own stdin and TTY; exec always
                // allocates a TTY for its command.
                match &session {
                    Session::Exec(_) => Ok(true),
                    Session::Attach => require_stdin(&pod, &target.container)
                        .map_err(|message| Status::Failed(bounded_error(&message))),
                }
            }
            .await;
            let tty = match checked {
                Ok(tty) => tty,
                Err(status) => {
                    owned.close(status);
                    return;
                }
            };
            if owned.closed() {
                return;
            }
            let terminal = connection.terminal(TerminalRequest {
                target,
                mode: match session {
                    Session::Exec(command) => TerminalMode::Exec(command),
                    Session::Attach => TerminalMode::Attach,
                },
                tty,
                stdin: true,
            });
            run(
                terminal,
                incoming,
                requested_size,
                end_requested,
                owned,
                &exit_report,
                Stream { attach, tty },
            )
            .await;
            // Ended by itself, with nothing left to confirm.
            exit_report.send_if_modified(|outcome| {
                // Only when nothing was reported: an unconfirmed ending stays so.
                let unreported = outcome.is_none();
                if unreported {
                    *outcome = Some(true);
                }
                unreported
            });
        });
        Self {
            shared,
            attach,
            input,
            size,
            ending,
            exit,
            runtime: spawner,
            task,
        }
    }
    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.snapshot()
    }
    /// The view's wake-up for this session, holding only its published state
    /// (never the worker, so closing still drops the worker).
    pub(crate) fn wake(&self) -> ShellWake {
        ShellWake(self.shared.clone())
    }
    /// Admits one whole action before sending any of it. Later actions cannot
    /// interleave with its chunks. A failed partial delivery is never retried.
    pub(crate) fn send(&self, data: &str) -> Result<(), String> {
        if data.len() > MAX_INPUT {
            return Err("Paste exceeds 64 KiB; none of this input was sent.".into());
        }
        if data.is_empty() {
            return Ok(());
        }
        let published = self.shared.0.lock().unwrap();
        if published.closed || !published.accepting_input {
            return Err("The shell is not running; this input was not sent.".into());
        }
        let result = self.input.try_send(data.as_bytes().to_vec());
        drop(published);
        match result {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                let message = "Input queue is full; this action was not sent. The shell stopped; earlier input may have reached the container.";
                self.shared.close(Status::Failed(message.into()));
                self.task.abort();
                Err(message.into())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err("The shell ended; this input was not sent.".into())
            }
        }
    }
    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        request_size(&self.shared, &self.size, TerminalSize::new(cols, rows));
    }
    /// Closes the session. A running shell first ends itself as a person would
    /// (interrupt, end of input, closed input) so the remote process exits rather
    /// than lingering after a dropped connection; the transport is dropped once it
    /// confirms, or after `END_GRACE` regardless.
    /// Returns how a graceful ending turns out, when one starts.
    pub(crate) fn stop(&self) -> Option<watch::Receiver<Option<bool>>> {
        // A graceful ending already under way (dropping the worker calls `stop`
        // again) keeps its grace period; its own timer drops the transport.
        if *self.ending.borrow() {
            return None;
        }
        // Detaching sends nothing: no interrupt, no end of input, no closed
        // stdin. Dropping the stream leaves the container's process running.
        if self.attach {
            self.shared.close(Status::Detached);
            self.task.abort();
            return None;
        }
        let running = {
            let published = self.shared.0.lock().unwrap();
            !published.closed && published.accepting_input
        };
        self.shared.close(Status::Stopped);
        if running && !self.task.is_finished() {
            // Recorded even with no receiver left, so a second stop sees it.
            self.ending.send_replace(true);
            let abort = self.task.abort_handle();
            self.runtime.spawn(async move {
                tokio::time::sleep(END_GRACE + Duration::from_millis(500)).await;
                abort.abort();
            });
            Some(self.exit.clone())
        } else {
            self.task.abort();
            None
        }
    }
    pub(crate) fn factory(&self) -> TerminalEmulatorFactory {
        let shared = self.shared.clone();
        let size = self.size.clone();
        TerminalEmulatorFactory::new(move |requested, _| {
            request_size(&shared, &size, requested);
            Box::new(SnapshotEmulator {
                latched: shared.snapshot(),
                shared: shared.clone(),
                size: size.clone(),
                requested,
            })
        })
    }
}
impl Drop for ShellWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn bounded_size(size: TerminalSize) -> TerminalSize {
    TerminalSize::new(size.cols.clamp(1, MAX_COLS), size.rows.clamp(1, MAX_ROWS))
}
fn request_size(shared: &Shared, sender: &watch::Sender<TerminalSize>, size: TerminalSize) {
    if shared.closed() {
        return;
    }
    let size = bounded_size(size);
    sender.send_if_modified(|current| {
        if *current == size {
            false
        } else {
            *current = size;
            true
        }
    });
}
fn bounded_error(message: &str) -> String {
    message.chars().take(2048).collect()
}
fn failure(error: kithscope_kube::Error) -> Status {
    if error.kind == ErrorKind::Replaced {
        Status::Replaced
    } else {
        Status::Failed(bounded_error(&error.message))
    }
}

/// Attach reaches only a container whose spec keeps stdin open; returns whether
/// the spec also allocates a TTY.
pub(crate) fn require_stdin(pod: &Pod, name: &str) -> Result<bool, String> {
    let spec = pod
        .spec
        .as_ref()
        .ok_or_else(|| "The original Pod has no spec.".to_owned())?;
    let flags = spec
        .containers
        .iter()
        .chain(spec.init_containers.iter().flatten())
        .find(|c| c.name == name)
        .map(|c| (c.stdin, c.tty))
        .or_else(|| {
            spec.ephemeral_containers
                .iter()
                .flatten()
                .find(|c| c.name == name)
                .map(|c| (c.stdin, c.tty))
        });
    match flags {
        Some((Some(true), tty)) => Ok(tty == Some(true)),
        Some(_) => Err("This container does not keep stdin open.".into()),
        None => Err("The selected container no longer belongs to the original Pod.".into()),
    }
}

/// How one session's bytes travel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stream {
    pub(crate) attach: bool,
    /// Without a TTY nothing echoes or translates newlines remotely: input is
    /// edited locally a line at a time and output newlines start a new row.
    pub(crate) tty: bool,
}
impl Default for Stream {
    fn default() -> Self {
        Self {
            attach: false,
            tty: true,
        }
    }
}

/// The local line editing a TTY would do, for a container without one.
#[derive(Default)]
pub(crate) struct LineInput {
    line: Vec<u8>,
}
impl LineInput {
    /// One input action: the bytes to send and the bytes to echo locally.
    pub(crate) fn input(&mut self, bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut send, mut echo) = (Vec::new(), Vec::new());
        // A key that sends an escape sequence (arrows, function keys) has no
        // meaning in a plain line.
        if bytes.first() == Some(&0x1b) {
            return (send, echo);
        }
        for &byte in bytes {
            match byte {
                b'\r' | b'\n' => {
                    self.line.push(b'\n');
                    send.append(&mut self.line);
                    echo.extend_from_slice(b"\r\n");
                }
                0x7f | 0x08 => {
                    if !self.line.is_empty() {
                        // One whole character, continuation bytes included.
                        while let Some(last) = self.line.pop() {
                            if last & 0xc0 != 0x80 {
                                break;
                            }
                        }
                        echo.extend_from_slice(b"\x08 \x08");
                    }
                }
                // Ctrl-C reaches the process; the unsent line is dropped.
                0x03 => {
                    self.line.clear();
                    send.push(0x03);
                    echo.extend_from_slice(b"^C\r\n");
                }
                // Ctrl-D sends the pending line without a newline. It never
                // closes stdin, which could end the container's process.
                0x04 => send.append(&mut self.line),
                b'\t' => {
                    self.line.push(byte);
                    echo.push(byte);
                }
                _ if byte < 0x20 => {}
                _ => {
                    self.line.push(byte);
                    echo.push(byte);
                }
            }
        }
        (send, echo)
    }
}

/// Container names in the three inventories have separate status collections.
/// Absent status does not establish that a container is running.
fn require_running(pod: &Pod, name: &str) -> Result<(), String> {
    let unavailable =
        || "The selected container's running state is unavailable. Refresh the Pod.".to_owned();
    let spec = pod.spec.as_ref().ok_or_else(unavailable)?;
    let status = pod.status.as_ref().ok_or_else(unavailable)?;
    let statuses = if spec.containers.iter().any(|c| c.name == name) {
        &status.container_statuses
    } else if spec
        .init_containers
        .iter()
        .flatten()
        .any(|c| c.name == name)
    {
        &status.init_container_statuses
    } else if spec
        .ephemeral_containers
        .iter()
        .flatten()
        .any(|c| c.name == name)
    {
        &status.ephemeral_container_statuses
    } else {
        return Err("The selected container no longer belongs to the original Pod.".into());
    };
    let state = statuses
        .iter()
        .flatten()
        .find(|c| c.name == name)
        .and_then(|c| c.state.as_ref())
        .ok_or_else(unavailable)?;
    if state.running.is_none() {
        return Err(
            "The selected container is not running. Refresh the Pod or open its logs.".into(),
        );
    }
    Ok(())
}

struct Model {
    emulator: VtEmulator,
    size: TerminalSize,
    status: Status,
    stream: Stream,
    /// The last output byte was a carriage return (line streams only).
    after_cr: bool,
    /// A UTF-8 character cut at the end of the last output, at most 3 bytes.
    pending: Vec<u8>,
}
impl Model {
    fn new(size: TerminalSize) -> Self {
        let size = bounded_size(size);
        Self {
            emulator: VtEmulator::new(size, HISTORY_ROWS),
            size,
            status: Status::Connecting,
            stream: Stream::default(),
            after_cr: false,
            pending: Vec::new(),
        }
    }
    fn with_stream(mut self, stream: Stream) -> Self {
        self.stream = stream;
        self
    }
    /// Output as the terminal shows it: a line stream's bare newlines also
    /// return the cursor, as a TTY's output processing would.
    fn output(&mut self, bytes: &[u8]) {
        if self.stream.tty {
            self.feed(bytes);
            return;
        }
        let mut translated = Vec::with_capacity(bytes.len() + 8);
        for &byte in bytes {
            if byte == b'\n' && !self.after_cr {
                translated.push(b'\r');
            }
            translated.push(byte);
            self.after_cr = byte == b'\r';
        }
        self.feed(&translated);
    }
    /// Feeds whole UTF-8 characters only. vte 0.15 drops the character after
    /// one it completes across two feeds when the next one is still cut ("é"
    /// then a space then an emoji lost the space), so a character cut at the
    /// end of a read waits for the next. Invalid bytes pass on for vte to
    /// replace.
    fn feed(&mut self, bytes: &[u8]) {
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);
        let whole = data.len() - cut_character(&data);
        self.pending = data.split_off(whole);
        if !data.is_empty() {
            self.emulator.feed(&data);
        }
    }
    /// The output ended mid-character: it shows as "\u{fffd}", as invalid
    /// bytes do, instead of vanishing.
    fn finish_output(&mut self) {
        if !std::mem::take(&mut self.pending).is_empty() {
            self.emulator.feed("\u{fffd}".as_bytes());
        }
    }
    fn resize(&mut self, size: TerminalSize) -> bool {
        let size = bounded_size(size);
        if size == self.size {
            return false;
        }
        self.size = size;
        self.emulator.resize(size);
        true
    }
    fn event(&mut self, event: TerminalEvent) -> Vec<Vec<u8>> {
        if !matches!(event, TerminalEvent::Stdout(_) | TerminalEvent::Stderr(_)) {
            self.finish_output();
        }
        match event {
            TerminalEvent::Connected => self.status = Status::Running,
            TerminalEvent::Stdout(bytes) | TerminalEvent::Stderr(bytes) => self.output(&bytes),
            // The attached process ending (or its stream closing) detaches.
            TerminalEvent::Exit { .. } | TerminalEvent::End
                if self.stream.attach && self.status.is_active() =>
            {
                self.status = Status::Detached
            }
            TerminalEvent::Exit { success, code } => self.status = Status::Exited { success, code },
            TerminalEvent::Error(error) => self.status = failure(error),
            TerminalEvent::End if self.status.is_active() => {
                self.status = Status::Failed(
                    "The transport ended without a remote exit status; completion is unknown."
                        .into(),
                );
            }
            TerminalEvent::End => {}
        }
        self.emulator
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                TerminalEmulatorEvent::Reply(bytes) => Some(bytes),
                // Remote titles, bells and unsupported OSC/DCS have no local effect.
                _ => None,
            })
            .collect()
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            revision: 0,
            size: self.size,
            status: self.status.clone(),
            lines: (0..self.emulator.line_count())
                .map(|i| self.emulator.line(i))
                .collect(),
            cursor: self
                .status
                .is_running()
                .then(|| self.emulator.cursor())
                .flatten(),
            modes: self.emulator.modes(),
        }
    }
}

/// Ends a running session gracefully: Ctrl-C, then end of input twice (leaving a
/// REPL such as `rails console`, then the shell), then closed input. True when
/// the remote side confirmed its exit within `END_GRACE`.
async fn finish(terminal: &mut kithscope_kube::sessions::TerminalSession) -> bool {
    async fn exited(
        terminal: &mut kithscope_kube::sessions::TerminalSession,
        wait: Duration,
    ) -> bool {
        tokio::time::timeout(wait, async {
            loop {
                match terminal.events.recv().await {
                    None | Some(TerminalEvent::Exit { .. }) | Some(TerminalEvent::End) => {
                        return true;
                    }
                    Some(_) => {}
                }
            }
        })
        .await
        .unwrap_or(false)
    }
    for byte in [0x03_u8, 0x04, 0x04] {
        if terminal.try_send(TerminalInput::Bytes(vec![byte])).is_err() {
            return true;
        }
        if exited(terminal, Duration::from_millis(150)).await {
            return true;
        }
    }
    let _ = terminal.try_send(TerminalInput::CloseStdin);
    exited(terminal, END_GRACE).await
}

async fn end_gracefully(
    terminal: &mut kithscope_kube::sessions::TerminalSession,
    exit: &watch::Sender<Option<bool>>,
) {
    let confirmed = finish(terminal).await;
    if !confirmed {
        log::warn!("A closed shell session did not confirm its remote exit within {END_GRACE:?}");
    }
    let _ = exit.send(Some(confirmed));
}

async fn run(
    mut terminal: kithscope_kube::sessions::TerminalSession,
    mut incoming: mpsc::Receiver<Vec<u8>>,
    mut requested_size: watch::Receiver<TerminalSize>,
    mut end_requested: watch::Receiver<bool>,
    shared: Arc<Shared>,
    exit: &watch::Sender<Option<bool>>,
    stream: Stream,
) {
    let mut model = Model::new(*requested_size.borrow_and_update()).with_stream(stream);
    let mut line = LineInput::default();
    let mut dirty = true;
    let mut ended = false;
    let mut cadence = tokio::time::interval(SNAPSHOT_PERIOD);
    // Output is published at once when nothing was published within the last
    // frame (an echo shows immediately); a burst is coalesced to one per frame.
    let mut last_publish = tokio::time::Instant::now() - SNAPSHOT_PERIOD;
    cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // A container without a TTY has no window size to send.
    if stream.tty
        && terminal
            .try_send(TerminalInput::Resize {
                width: model.size.cols,
                height: model.size.rows,
            })
            .is_err()
    {
        model.status = Status::Failed("The initial terminal size could not be sent.".into());
        ended = true;
    }
    loop {
        // Biased: closing sends the end request and then drops the input; the
        // end request must win, or the session would stop without ending itself.
        tokio::select! {
            biased;
            changed = end_requested.changed(), if !ended => {
                if changed.is_ok() && *end_requested.borrow() && model.status.is_running() {
                    end_gracefully(&mut terminal, exit).await;
                }
                return;
            }
            _ = cadence.tick() => {
                if dirty {
                    shared.publish(model.snapshot());
                    last_publish = tokio::time::Instant::now();
                    dirty = false;
                }
                if ended { return; }
            }
            changed = requested_size.changed(), if !ended => {
                if changed.is_err() { return; }
                let size = *requested_size.borrow_and_update();
                if model.resize(size) {
                    dirty = true;
                    if stream.tty && terminal.try_send(TerminalInput::Resize { width: model.size.cols, height: model.size.rows }).is_err() {
                        model.status = Status::Failed("Terminal resize could not be sent; the shell stopped.".into());
                        ended = true;
                    }
                }
            }
            action = incoming.recv(), if !ended && model.status.is_running() => {
                let Some(bytes) = action else {
                    // Input gone because the session is closing: still end it gracefully.
                    if *end_requested.borrow() {
                        end_gracefully(&mut terminal, exit).await;
                    }
                    return;
                };
                let bytes = if stream.tty {
                    bytes
                } else {
                    let (send, echo) = line.input(&bytes);
                    model.emulator.feed(&echo);
                    dirty = dirty || !echo.is_empty();
                    send
                };
                for chunk in bytes.chunks(kithscope_kube::sessions::SESSION_CHUNK) {
                    if terminal.try_send(TerminalInput::Bytes(chunk.to_vec())).is_err() {
                        model.status = Status::Failed("Input could not be fully sent. Some bytes may have reached the container; the shell stopped and input was not retried.".into());
                        dirty = true;
                        ended = true;
                        break;
                    }
                }
            }
            event = terminal.events.recv(), if !ended => {
                let replies = model.event(event.unwrap_or(TerminalEvent::End));
                dirty = true;
                for bytes in replies {
                    if terminal.try_send(TerminalInput::Bytes(bytes)).is_err() {
                        model.status = Status::Failed("A terminal response could not be sent; the shell stopped without retrying input.".into());
                        break;
                    }
                }
                ended = !model.status.is_active();
            }
        }
        if dirty && last_publish.elapsed() >= SNAPSHOT_PERIOD {
            shared.publish(model.snapshot());
            last_publish = tokio::time::Instant::now();
            dirty = false;
        }
        // Input acceptance follows transport state immediately, independently of
        // the slower display cadence. A stopped owner cannot become active again.
        let mut published = shared.0.lock().unwrap();
        // A closing session keeps its transport until `finish` has run.
        if published.closed && !*end_requested.borrow() {
            return;
        }
        published.accepting_input = !ended && model.status.is_running();
    }
}

/// How many trailing bytes of `bytes` are an incomplete UTF-8 character: the
/// start of one (and its continuation bytes so far) that needs more.
fn cut_character(bytes: &[u8]) -> usize {
    let tail = &bytes[bytes.len().saturating_sub(3)..];
    let Some(lead) = tail.iter().rposition(|b| b & 0xc0 != 0x80) else {
        return 0;
    };
    let needed = match tail[lead] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return 0,
    };
    let have = tail.len() - lead;
    if have < needed { have } else { 0 }
}

/// The renderer sees one coherent snapshot until its next empty refresh write.
/// Resize records the requested geometry, but never reads a newer grid midway
/// through line_count/line/cursor/modes calls.
struct SnapshotEmulator {
    shared: Arc<Shared>,
    latched: Arc<Snapshot>,
    size: watch::Sender<TerminalSize>,
    requested: TerminalSize,
}
impl TerminalEmulator for SnapshotEmulator {
    fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            self.latched = self.shared.snapshot();
        }
    }
    fn resize(&mut self, size: TerminalSize) {
        self.requested = size;
        request_size(&self.shared, &self.size, size);
    }
    fn line_count(&self) -> usize {
        self.latched.lines.len().max(self.requested.rows as usize)
    }
    fn line(&self, index: usize) -> TerminalLine {
        self.latched.lines.get(index).cloned().unwrap_or_default()
    }
    fn cursor(&self) -> Option<TerminalCursor> {
        (self.requested == self.latched.size)
            .then_some(self.latched.cursor)
            .flatten()
    }
    fn modes(&self) -> TerminalModes {
        self.latched.modes
    }
    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        Vec::new()
    }
}

#[cfg(test)]
#[path = "pod_shell_worker_tests.rs"]
mod tests;
