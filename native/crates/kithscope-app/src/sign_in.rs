//! Interactive sign-in for credential plugins (`exec` users) that need a
//! person: a device code to enter in a browser, or a line typed at a prompt.
//! Only an approved plugin runs. Its stdout (the ExecCredential) stays in
//! `kithscope_kube`; the sheet sees its stderr prompts, bounded. What the user
//! types goes from the native field to the helper's stdin and nowhere else.
//!
//! When an approved cloud or SSO plugin (AWS, Azure, Google Cloud, OCI,
//! Teleport, …) fails, its provider failure picks the recovery: the provider
//! CLI's own sign-in (`aws sso login`, `az login`, `gcloud auth login`, …) or
//! the AWS credential check, each a different command approved on its own;
//! an interactive run of the plugin itself (a device code, a browser, an MFA
//! code); or a terminal for keys and config only the user can fix. After a
//! sign-in, the plugin runs again.
use crate::workspace::State;
use kithscope_kube::auth::{
    ExecTrust, FailureKind, InteractionIo, Provider, ProviderAction, ProviderCommand,
    ProviderFailure,
};
use kithscope_kube::{Error, ErrorKind};
use nsh_core::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;

/// Prompt bytes kept for the sheet: the newest 16 KiB…
const OUTPUT_BYTES: usize = 16 * 1024;
/// …and, of those, the newest 200 lines.
const OUTPUT_LINES: usize = 200;
/// One typed line, with its newline.
const INPUT_BYTES: usize = 4096;
/// A helper or provider sign-in that runs this long is stopped.
const TIME_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Shorter limits for test-owned executables (each test has its own path,
/// so tests running in parallel keep theirs).
#[cfg(test)]
pub(crate) static TEST_TIME_LIMITS: std::sync::Mutex<Vec<(PathBuf, Duration)>> =
    std::sync::Mutex::new(Vec::new());

fn time_limit(executable: &Path) -> Duration {
    #[cfg(test)]
    if let Some((_, limit)) = TEST_TIME_LIMITS
        .lock()
        .unwrap()
        .iter()
        .find(|(path, _)| path == executable)
    {
        return *limit;
    }
    let _ = executable;
    TIME_LIMIT
}

/// What the sheet signs in.
#[derive(Clone)]
enum Origin {
    /// A saved connection being connected: it connects only after signing in.
    New(Box<NewConnection>),
    /// The current connection, whose requests need the user to sign in again.
    Existing,
}

#[derive(Clone)]
struct NewConnection {
    entry: crate::connections::Entry,
    trust: ExecTrust,
    executable: PathBuf,
    arguments: Vec<String>,
}

/// Which command the sheet runs.
#[derive(Clone, Copy, Default, PartialEq)]
enum Phase {
    /// The approved credential plugin.
    #[default]
    Helper,
    /// The provider's own sign-in (`aws sso login`) or check.
    Provider,
}

/// A provider command waiting for the user's approval.
#[derive(Clone, PartialEq)]
struct Offer {
    /// "Sign in with Azure", "Check AWS credentials".
    action: String,
    /// The exact command line.
    command: String,
    /// The configured environment names it runs with.
    environment: Vec<String>,
    /// Its approval is already remembered.
    remembered: bool,
}

#[derive(Clone, Default, PartialEq)]
struct Sheet {
    open: bool,
    /// The connection epoch the helper belongs to; a switch cancels it.
    epoch: u64,
    name: String,
    executable: String,
    subtitle: String,
    /// The helper's prompt output (stderr), bounded to `OUTPUT_BYTES`.
    output: Vec<u8>,
    /// Where the output after the last answered question starts: an earlier
    /// step's page and code are no longer the ones to use.
    answered: usize,
    running: bool,
    phase: Phase,
    /// The line shown under the output after a failure or a timeout.
    error: String,
    /// A neutral result line: a credential check AWS accepted.
    status: String,
    /// The failure is fixed in a terminal on the helper's AWS profile.
    terminal: bool,
    /// The running provider command reads typed lines (`aliyun configure`).
    command_input: bool,
    /// The provider sign-in that would fix the failure is being prepared.
    preparing: bool,
    offer: Option<Offer>,
    /// Remember the offered command's approval.
    remember: bool,
}

struct Running {
    /// The helper's stdin; none for a provider sign-in.
    input: Option<mpsc::Sender<Vec<u8>>>,
    task: tokio::task::AbortHandle,
}
impl Drop for Running {
    fn drop(&mut self) {
        // Dropping the renewal drops the helper's process group.
        self.task.abort();
    }
}

/// How a run ended.
enum Outcome<T> {
    Done(Result<T, Error>),
    TimedOut,
}

/// The one sign-in sheet.
#[derive(Clone, Copy)]
pub struct Controller {
    sheet: Signal<Sheet>,
    /// The masked field's text. Never logged or shown; cleared on Send.
    secret: Signal<String>,
    running: Stored<Option<Running>>,
    origin: Stored<Option<Origin>>,
    /// The provider sign-in offered or last run.
    provider: Stored<Option<ProviderCommand>>,
    /// A provider sign-in already ran for this sheet: a remembered approval
    /// does not start it again on its own.
    recovered: Stored<bool>,
    /// A credential check failed on this sheet: once one passes, the user
    /// renewed the keys and the plugin runs again.
    check_failed: Stored<bool>,
    serial: Stored<u64>,
    /// The epoch of a connection whose plugin was just approved and has not
    /// answered yet: if its first answer needs a sign-in, the sheet opens.
    first_answer: Stored<Option<u64>>,
}

impl Controller {
    pub fn new() -> Self {
        Self {
            sheet: signal(Sheet::default()),
            secret: signal(String::new()),
            running: stored(None),
            origin: stored(None),
            provider: stored(None),
            recovered: stored(false),
            check_failed: stored(false),
            serial: stored(0),
            first_answer: stored(None),
        }
    }

    /// Signs in to `entry` with its approved plugin, then connects it.
    pub(crate) fn connect(
        self,
        c: State,
        entry: crate::connections::Entry,
        trust: ExecTrust,
        executable: PathBuf,
        arguments: Vec<String>,
    ) {
        self.recovered.replace(false);
        self.run(
            c,
            Origin::New(Box::new(NewConnection {
                entry,
                trust,
                executable,
                arguments,
            })),
        );
    }

    /// Signs the current connection in again, then lists it again.
    pub(crate) fn renew(self, c: State) {
        self.recovered.replace(false);
        self.run(c, Origin::Existing);
    }

    /// The current connection's plugin can sign in interactively.
    pub(crate) fn offered(c: State) -> bool {
        c.kube_view.with(|v| {
            use kithscope_kube::State as ListState;
            v.interactive_auth
                && matches!(
                    &v.resource_state,
                    Some(ListState::Stale(e) | ListState::Degraded(e) | ListState::Capacity(e))
                        if matches!(e.kind, ErrorKind::Authentication | ErrorKind::UnsupportedAuth)
                )
        })
    }

    /// The list notice's actions for the current connection's failure.
    pub(crate) fn notice_actions(c: State) -> Vec<(String, NoticeAction)> {
        use NoticeAction::{Recover, Renew, Terminal};
        let action = |label: &str, action| (label.to_owned(), action);
        let Some(failure) = current_failure(c) else {
            return if Self::offered(c) {
                vec![action("Sign in", Renew)]
            } else {
                vec![]
            };
        };
        let has_command = c
            .kube_service
            .with(|s| s.auth_session(s.epoch()))
            .is_some_and(|session| session.has_command(failure));
        let aws = failure.provider == Provider::Aws;
        match failure.kind {
            FailureKind::Rejected if aws => vec![
                action("Check AWS credentials", Recover),
                action("Open Terminal", Terminal),
            ],
            // Try again after signing in elsewhere (`aws sso login` in a shell).
            _ if has_command => vec![
                (format!("Sign in with {}", failure.provider.name()), Recover),
                action("Try again", Renew),
            ],
            // The plugin signs in itself on the sheet: a device code, a
            // browser, a typed line.
            FailureKind::SignInRequired => vec![action("Sign in", Renew)],
            FailureKind::MfaRequired if aws && Self::offered(c) => {
                vec![action("Enter MFA code", Renew)]
            }
            _ if !failure.fixed_in_terminal(false) => vec![action("Try again", Renew)],
            _ => vec![
                action("Open Terminal", Terminal),
                action("Try again", Renew),
            ],
        }
        .into_iter()
        .filter(|(_, action)| cfg!(target_os = "macos") || !matches!(action, Terminal))
        .collect()
    }

    /// Runs a list notice action.
    pub(crate) fn act(self, c: State, action: NoticeAction) {
        match action {
            NoticeAction::Recover => self.recover(c),
            NoticeAction::Renew => self.renew(c),
            NoticeAction::Terminal => crate::terminal::open(c, c.terminal_notice, false, None),
        }
    }

    /// "Sign in with ‹provider›" or "Check AWS credentials" on the list notice:
    /// offers that command on the sheet, or runs it at once when its approval
    /// is remembered; after a sign-in the connection's plugin runs again.
    pub(crate) fn recover(self, c: State) {
        let Some(provider) = current_failure(c) else {
            return;
        };
        self.close();
        let epoch = c.kube_service.with(|s| s.epoch());
        let session = c.kube_service.with(|s| s.auth_session(epoch));
        let subtitle = session
            .as_ref()
            .map(|session| subtitle(&file_name(session.executable()), session.arguments()))
            .unwrap_or_default();
        let subject = session
            .and_then(|session| session.provider())
            .and_then(|(_, subject)| subject);
        self.origin.replace(Some(Origin::Existing));
        self.sheet.set(Sheet {
            open: true,
            epoch,
            name: crate::connections::active_name(c),
            subtitle,
            error: format!("Sign-in failed: {}", provider.message(subject.as_deref())),
            preparing: true,
            ..Sheet::default()
        });
        self.prepare_offer(c, provider);
    }

    fn run(self, c: State, origin: Origin) {
        self.stop();
        let serial = self.serial.get() + 1;
        self.serial.replace(serial);
        let epoch = c.kube_service.with(|s| s.epoch());
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let (input, stdin) = mpsc::channel(8);
        let (prompts, mut output) = mpsc::channel(16);
        let io = InteractionIo { stdin, prompts };
        let (name, executable, arguments) = match &origin {
            Origin::New(new) => (
                new.entry.name.clone(),
                new.executable.clone(),
                new.arguments.clone(),
            ),
            Origin::Existing => {
                let Some(session) = c.kube_service.with(|s| s.auth_session(epoch)) else {
                    self.fail_with("The connection changed.".into());
                    return;
                };
                (
                    crate::connections::active_name(c),
                    session.executable().to_owned(),
                    session.arguments().to_vec(),
                )
            }
        };
        let limit = time_limit(&executable);
        let task = match origin.clone() {
            Origin::New(new) => runtime.spawn(bounded_run(limit, async move {
                let NewConnection { entry, trust, .. } = *new;
                let path = PathBuf::from(&entry.path);
                let signed_in = kithscope_kube::Connection::load_selected(
                    std::slice::from_ref(&path),
                    &entry.context,
                    0,
                    Some(trust),
                )
                .await?;
                let session = signed_in.authentication.clone().ok_or_else(|| {
                    failure("This context no longer signs in through a credential plugin.")
                })?;
                session.renew_interactive(io).await?;
                Ok(Some(signed_in))
            })),
            Origin::Existing => {
                let session = c.kube_service.with(|s| s.auth_session(epoch));
                runtime.spawn(bounded_run(limit, async move {
                    let session = session.ok_or_else(|| failure("The connection changed."))?;
                    session.renew_interactive(io).await?;
                    Ok(None)
                }))
            }
        };
        let executable_name = file_name(&executable);
        self.running.replace(Some(Running {
            input: Some(input),
            task: task.abort_handle(),
        }));
        self.origin.replace(Some(origin.clone()));
        self.secret.set(String::new());
        self.sheet.set(Sheet {
            open: true,
            epoch,
            name,
            subtitle: subtitle(&executable_name, &arguments),
            executable: executable_name,
            running: true,
            ..Sheet::default()
        });
        c.owner.run(|| {
            spawn(async move {
                while let Some(chunk) = output.recv().await {
                    if self.serial.get() != serial {
                        return;
                    }
                    self.sheet.update(|s| s.append(&chunk));
                }
                let result = task.await;
                if self.serial.get() != serial {
                    return;
                }
                self.running.replace(None);
                self.secret.set(String::new());
                match result {
                    Ok(Outcome::Done(Ok(signed_in))) => {
                        self.close();
                        if c.kube_service.with(|s| s.epoch()) != epoch {
                            return;
                        }
                        match (origin, signed_in) {
                            (Origin::New(new), Some(signed_in)) => {
                                let NewConnection { entry, trust, .. } = *new;
                                crate::connections::connect_signed_in(c, entry, trust, signed_in)
                            }
                            _ => {
                                c.kube_service.with(|s| s.resubscribe(epoch));
                            }
                        }
                    }
                    Ok(Outcome::Done(Err(error))) => {
                        let failure = ProviderFailure::for_failure(&error);
                        self.fail(&error.message);
                        if let Some(failure) = failure {
                            self.prepare_offer(c, failure);
                        }
                    }
                    Ok(Outcome::TimedOut) => self.timed_out(limit),
                    Err(_) => self.fail_with("Sign-in was interrupted.".into()),
                }
            })
        });
    }

    /// Builds the provider's sign-in for the sheet's connection off the UI
    /// thread, then offers it, or runs it when its approval is remembered and
    /// no provider sign-in ran for this sheet yet.
    fn prepare_offer(self, c: State, provider: ProviderFailure) {
        let serial = self.serial.get();
        // A connected session's own reviewed plugin, never what its
        // kubeconfig says now (another profile after `update-kubeconfig`).
        let epoch = self.sheet.with_untracked(|s| s.epoch);
        let source = match self.origin.get() {
            Some(Origin::New(new)) => Some(Plugin::Config(
                PathBuf::from(&new.entry.path),
                new.entry.context,
            )),
            Some(Origin::Existing) => c
                .kube_service
                .with(|s| s.auth_session(epoch))
                .map(Plugin::Session),
            None => None,
        };
        let Some(source) = source else {
            self.sheet.update(|s| s.preparing = false);
            return;
        };
        self.sheet.update(|s| s.preparing = true);
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        // Reads the kubeconfig and the executable; runs nothing.
        let task = runtime.spawn(async move {
            let request = match &source {
                Plugin::Config(path, context) => Some(
                    kithscope_kube::auth::inspect_auth(std::slice::from_ref(path), context)
                        .await?
                        .ok_or_else(|| {
                            failure("This context no longer uses a credential plugin.")
                        })?,
                ),
                Plugin::Session(_) => None,
            };
            tokio::task::spawn_blocking(move || {
                let command = match (request, source) {
                    (Some(request), _) => provider.command(&request)?,
                    (None, Plugin::Session(session)) => session.provider_command(provider)?,
                    (None, Plugin::Config(..)) => None,
                };
                let Some(command) = command else {
                    return Ok(None);
                };
                let remembered = crate::exec_approvals::remembered_command(&command);
                Ok::<_, Error>(Some((command, remembered)))
            })
            .await
            .map_err(|_| failure("Sign-in was interrupted."))?
        });
        c.owner.run(|| {
            spawn(async move {
                let result = task.await;
                if self.serial.get() != serial || !self.sheet.with_untracked(|s| s.open) {
                    return;
                }
                self.sheet.update(|s| s.preparing = false);
                let (command, remembered) = match result {
                    Ok(Ok(Some(found))) => found,
                    // No provider command: keys or config the user fixes in
                    // a terminal, or a plugin that signs in by itself.
                    Ok(Ok(None)) => {
                        self.sheet
                            .update(|s| s.terminal = provider.fixed_in_terminal(false));
                        return;
                    }
                    // Its CLI is missing or unreadable: say so after the
                    // failure ("az was not found. Install it, …").
                    Ok(Err(error)) => {
                        let reason = bounded(error.message.lines().next().unwrap_or_default(), 240);
                        self.sheet.update(|s| {
                            s.error = format!("{} {reason}", s.error).trim().to_owned();
                            s.terminal = provider.fixed_in_terminal(false);
                        });
                        return;
                    }
                    Err(_) => return,
                };
                if remembered && !self.recovered.get() {
                    self.run_provider(c, command);
                    return;
                }
                let offer = Offer {
                    action: match command.action {
                        ProviderAction::SignIn => {
                            format!("Sign in with {}", command.provider.name())
                        }
                        ProviderAction::Check => "Check AWS credentials".into(),
                    },
                    command: command.command_line(),
                    environment: command.environment_names(),
                    remembered,
                };
                self.provider.replace(Some(command));
                self.sheet.update(|s| {
                    s.offer = Some(offer);
                    s.remember = false;
                });
            })
        });
    }

    /// "Sign in with ‹provider›": the user approved the offered command.
    pub(crate) fn approve(self, c: State) {
        let remember = self
            .sheet
            .with_untracked(|s| (s.open && !s.running && s.offer.is_some()).then_some(s.remember));
        let (Some(remember), Some(command)) = (remember, self.provider.get()) else {
            return;
        };
        if remember {
            let remembered = command.clone();
            // A failure to remember costs only a later question; the run goes on.
            c.kube_service
                .with(|s| s.edit_runtime())
                .spawn_blocking(move || {
                    let _ = crate::exec_approvals::remember_command(&remembered);
                });
        }
        self.run_provider(c, command);
    }

    /// Runs the approved provider sign-in, then the connection's plugin again.
    fn run_provider(self, c: State, command: ProviderCommand) {
        let Some(origin) = self.origin.get() else {
            return;
        };
        self.stop();
        let serial = self.serial.get() + 1;
        self.serial.replace(serial);
        self.recovered.replace(true);
        self.provider.replace(Some(command.clone()));
        let action = command.action;
        let subject = command.subject.clone();
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let (sender, mut output) = mpsc::channel(16);
        let limit = time_limit(&command.executable);
        let executable = file_name(&command.executable);
        let subtitle = subtitle(&executable, &command.arguments);
        let reads_input = command.reads_input;
        let (typed, input) = if reads_input {
            let (typed, input) = mpsc::channel(8);
            (Some(typed), Some(input))
        } else {
            (None, None)
        };
        let task = runtime.spawn(bounded_run(limit, async move {
            command.run(sender, input).await
        }));
        self.running.replace(Some(Running {
            input: typed,
            task: task.abort_handle(),
        }));
        self.secret.set(String::new());
        self.sheet.update(|s| {
            *s = Sheet {
                open: true,
                epoch: s.epoch,
                name: std::mem::take(&mut s.name),
                subtitle,
                executable,
                running: true,
                phase: Phase::Provider,
                command_input: reads_input,
                ..Sheet::default()
            }
        });
        c.owner.run(|| {
            spawn(async move {
                while let Some(chunk) = output.recv().await {
                    if self.serial.get() != serial {
                        return;
                    }
                    self.sheet.update(|s| s.append(&chunk));
                }
                let result = task.await;
                if self.serial.get() != serial {
                    return;
                }
                self.running.replace(None);
                // A switch while it ran: nothing follows for another connection.
                if c.kube_service.with(|s| s.epoch()) != self.sheet.with_untracked(|s| s.epoch) {
                    self.close();
                    return;
                }
                match result {
                    // Signed in with the provider: the plugin runs again.
                    Ok(Outcome::Done(Ok(()))) if action == ProviderAction::SignIn => {
                        self.run(c, origin)
                    }
                    // Renewed keys that failed a check before.
                    Ok(Outcome::Done(Ok(()))) if self.check_failed.get() => self.run(c, origin),
                    // AWS accepts the keys: what EKS rejects is the
                    // identity's cluster access. Try again runs the plugin.
                    Ok(Outcome::Done(Ok(()))) => self.sheet.update(|s| {
                        s.running = false;
                        s.phase = Phase::Helper;
                        s.status = match &subject {
                            Some(subject) => format!("AWS accepts {subject}."),
                            None => "AWS accepts these credentials.".into(),
                        };
                    }),
                    Ok(Outcome::Done(Err(error))) => {
                        let failure = ProviderFailure::for_failure(&error);
                        self.fail(&error.message);
                        if action == ProviderAction::Check {
                            self.check_failed.replace(true);
                        }
                        if let Some(failure) = failure {
                            // A check can find an expired session to sign in to.
                            if action == ProviderAction::Check
                                && matches!(
                                    failure.kind,
                                    FailureKind::SsoExpired | FailureKind::LoginExpired
                                )
                            {
                                self.prepare_offer(c, failure);
                            } else {
                                self.sheet
                                    .update(|s| s.terminal = failure.fixed_in_terminal(false));
                            }
                        }
                    }
                    Ok(Outcome::TimedOut) => self.timed_out(limit),
                    Err(_) => self.fail_with("Sign-in was interrupted.".into()),
                }
            })
        });
    }

    fn fail(self, message: &str) {
        self.fail_with(format!(
            "Sign-in failed: {}",
            bounded(message.lines().next().unwrap_or_default(), 240)
        ));
    }

    fn timed_out(self, limit: Duration) {
        let executable = self.sheet.with_untracked(|s| s.executable.clone());
        self.fail_with(format!(
            "Stopped {executable} after {} without finishing.",
            duration_text(limit)
        ));
    }

    fn fail_with(self, error: String) {
        self.sheet.update(|s| {
            s.running = false;
            s.preparing = false;
            s.status.clear();
            s.error = error;
        });
    }

    fn stop(self) {
        self.serial.replace(self.serial.get() + 1);
        self.running.replace(None);
        self.secret.set(String::new());
    }

    fn close(self) {
        self.stop();
        self.origin.replace(None);
        self.provider.replace(None);
        self.recovered.replace(false);
        self.check_failed.replace(false);
        self.sheet.set(Sheet::default());
    }

    /// Cancel: the helper is killed and the sheet closes; nothing connects.
    pub(crate) fn cancel(self) {
        self.first_answer.replace(None);
        self.close();
    }

    /// Try again after a failure, with the same plugin and connection, or
    /// the same provider sign-in when that is what failed.
    pub(crate) fn retry(self, c: State) {
        let Some(phase) = self
            .sheet
            .with_untracked(|s| (!s.running && s.open).then_some(s.phase))
        else {
            return;
        };
        match (phase, self.provider.get(), self.origin.get()) {
            (Phase::Provider, Some(command), _) => self.run_provider(c, command),
            (_, _, Some(origin)) => self.run(c, origin),
            _ => {}
        }
    }

    /// Opens a terminal on the connection's context and AWS profile; the
    /// sheet stays for Try again.
    pub(crate) fn open_terminal(self, c: State) {
        crate::terminal::open(c, c.terminal_notice, false, None);
    }

    /// Remember the offered command's approval when it runs.
    pub(crate) fn set_remember(self, remember: bool) {
        self.sheet.update(|s| {
            if s.offer.is_some() {
                s.remember = remember;
            }
        });
    }

    /// Writes the typed line and a newline to the helper's stdin, once.
    pub(crate) fn send(self) {
        let mut line = self.secret.get_untracked().into_bytes();
        self.secret.set(String::new());
        line.push(b'\n');
        if line.len() > INPUT_BYTES {
            return;
        }
        let sent = self.running.with(|running| {
            running
                .as_ref()
                .and_then(|r| r.input.as_ref())
                .is_some_and(|input| input.try_send(line).is_ok())
        });
        // The Return a terminal would echo (never the typed line): the
        // answered question ends its line, and the next one names the field.
        if sent {
            self.sheet.update(|s| {
                s.append(b"\n");
                s.answered = s.output.len();
            });
        }
    }

    /// Opens the device-code page shown on the sheet in the browser.
    pub(crate) fn open_page(self) {
        // The page the sheet shows, never a question's default.
        let url = Some(self.view().url).filter(|url| !url.is_empty());
        if let Some(url) =
            url.filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        {
            // The answer arrives later; nothing waits on it.
            let opening = nsh_core::element::open_url(url);
            spawn(async move {
                let _ = opening.await;
            });
        }
    }

    /// A connection switch cancels a helper started for another one.
    pub(crate) fn follow_epoch(self, epoch: u64) {
        if self.sheet.with_untracked(|s| s.open && s.epoch != epoch) {
            self.close();
        }
    }

    /// The connection at `epoch` runs a plugin the user has just approved.
    pub(crate) fn await_first_answer(self, epoch: u64) {
        self.first_answer.replace(Some(epoch));
    }

    /// A just-approved plugin's first answer: when it needs a sign-in (an
    /// expired SSO session), the sheet offers it at once instead of leaving
    /// it to the list notice. Later failures stay on the notice.
    fn follow_first_answer(self, c: State, epoch: u64) {
        let Some(awaited) = self.first_answer.get() else {
            return;
        };
        if awaited != epoch {
            self.first_answer.replace(None);
            return;
        }
        let answered = c.kube_view.with(|v| {
            !matches!(
                v.resource_state,
                None | Some(kithscope_kube::State::Loading | kithscope_kube::State::Listing { .. })
            )
        });
        if !answered {
            return;
        }
        self.first_answer.replace(None);
        if self.sheet.with_untracked(|s| s.open) {
            return;
        }
        match Self::notice_actions(c).first() {
            Some((label, NoticeAction::Recover)) if label.starts_with("Sign in with") => {
                self.recover(c)
            }
            Some((label, NoticeAction::Renew)) if label == "Sign in" => self.renew(c),
            _ => {}
        }
    }

    fn view(self) -> SignInView {
        self.sheet.with(|s| {
            if !s.open {
                return SignInView::default();
            }
            let output = display(&s.output);
            let input = s.running && (s.phase == Phase::Helper || s.command_input);
            // The page and code come from after the last answer, and a
            // question still waiting for its answer ("Sign In Url
            // [https://…]: ") is not a page to open: it stays in the output.
            let latest = display(&s.output[s.answered.min(s.output.len())..]);
            let answered = match latest.rsplit_once('\n') {
                Some((done, _)) if input && asking(&s.output) => done,
                None if input && asking(&s.output) => "",
                _ => &latest,
            };
            // The page and code only help while their command still waits.
            let url = if s.running {
                find_url(answered).unwrap_or_default()
            } else {
                String::new()
            };
            let code = if url.is_empty() {
                String::new()
            } else {
                find_code(answered).unwrap_or_default()
            };
            // A question after a device code is the next step: that code is
            // entered in the browser, never typed here, so its page is done.
            // (A page with no code, as gcloud's, stays while it asks for the
            // code the browser gives.)
            let (url, code) = if !code.is_empty() && input && asking(&s.output) {
                (String::new(), String::new())
            } else {
                (url, code)
            };
            let offer = s.offer.as_ref();
            SignInView {
                open: true,
                title: format!("Sign in to {}", bounded(&s.name, 120)),
                subtitle: s.subtitle.clone(),
                waiting: if !s.running {
                    String::new()
                } else if url.is_empty() {
                    format!("Waiting for {}…", s.executable)
                } else {
                    "Waiting for the browser…".into()
                },
                url,
                code,
                output,
                running: s.running,
                input,
                error: s.error.clone(),
                status: s.status.clone(),
                // Open Terminal opens the connected context's terminal: a
                // sheet for a connection not yet connected has none.
                terminal: cfg!(target_os = "macos")
                    && !s.running
                    && s.terminal
                    && matches!(self.origin.get(), Some(Origin::Existing)),
                retry: !s.running
                    && !(s.error.is_empty() && s.status.is_empty())
                    && !s.preparing
                    && offer.is_none(),
                recovery: offer.map(|o| o.command.clone()).unwrap_or_default(),
                recovery_action: offer.map(|o| o.action.to_owned()).unwrap_or_default(),
                recovery_environment: offer.map(|o| o.environment.join(", ")).unwrap_or_default(),
                remembered: offer.is_some_and(|o| o.remembered),
                remember: s.remember,
            }
        })
    }

    /// The input's accessible name: the question waiting for its answer,
    /// bounded; never other output, such as a code or a result line.
    fn prompt(self) -> String {
        self.sheet.with(|s| {
            Some(question(&s.output))
                .map(|line| line.trim().to_owned())
                .filter(|line| !line.is_empty() && asking(&s.output))
                .map_or_else(|| "Sign-in input".into(), |line| bounded(&line, 120))
        })
    }
}

/// Where a provider command's plugin comes from: the connected session's
/// reviewed plugin, or a not yet connected context in its kubeconfig.
enum Plugin {
    Session(kithscope_kube::auth::AuthSession),
    Config(PathBuf, String),
}

/// What a list notice action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeAction {
    /// The AWS command for the failure, on the sheet.
    Recover,
    /// The plugin again, on the sheet (an MFA code, or a retry).
    Renew,
    /// A terminal on the context and its AWS profile.
    Terminal,
}

/// The provider failure of the current connection's list.
fn current_failure(c: State) -> Option<ProviderFailure> {
    c.kube_view.with(|v| match &v.resource_state {
        Some(
            kithscope_kube::State::Stale(e)
            | kithscope_kube::State::Degraded(e)
            | kithscope_kube::State::Capacity(e),
        ) => ProviderFailure::for_failure(e),
        _ => None,
    })
}

fn failure(message: &str) -> Error {
    Error {
        kind: ErrorKind::Authentication,
        message: message.into(),
        retry_after: None,
    }
}

/// Runs `work`, stopping it (and the process it owns) after `limit`.
async fn bounded_run<T>(
    limit: Duration,
    work: impl std::future::Future<Output = Result<T, Error>>,
) -> Outcome<T> {
    match tokio::time::timeout(limit, work).await {
        Ok(result) => Outcome::Done(result),
        Err(_) => Outcome::TimedOut,
    }
}

/// "10 minutes", "1 second".
fn duration_text(limit: Duration) -> String {
    let seconds = limit.as_secs().max(1);
    let (value, unit) = if seconds.is_multiple_of(60) {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    format!("{value} {unit}{}", if value == 1 { "" } else { "s" })
}

fn bounded(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

fn file_name(executable: &Path) -> String {
    executable
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| executable.display().to_string())
}

/// "kubelogin · get-token": the executable and its first subcommand, past
/// leading options and their values (`aws --region r eks …` is "aws · eks").
fn subtitle(executable: &str, arguments: &[String]) -> String {
    let arguments = crate::connections::masked_arguments(arguments);
    let mut value = false;
    let command = arguments.iter().find(|argument| {
        if argument.starts_with('-') {
            value = !argument.contains('=');
            return false;
        }
        !std::mem::take(&mut value)
    });
    match command.or(arguments.first()) {
        Some(first) => format!("{executable} · {}", bounded(first, 80)),
        None => executable.to_owned(),
    }
}

/// Appends a chunk, dropping the oldest bytes beyond `OUTPUT_BYTES`;
/// returns how many were dropped.
fn append(output: &mut Vec<u8>, chunk: &[u8]) -> usize {
    output.extend_from_slice(chunk);
    let over = output.len().saturating_sub(OUTPUT_BYTES);
    output.drain(..over);
    over
}

impl Sheet {
    fn append(&mut self, chunk: &[u8]) {
        let dropped = append(&mut self.output, chunk);
        self.answered = self.answered.saturating_sub(dropped);
    }
}

/// Prompt text as shown: terminal escapes and control characters removed,
/// the newest `OUTPUT_LINES` lines.
fn display(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI (`ESC [ … final`), OSC (`ESC ] … BEL` or `ESC ] …
                // ESC \`: a title or a hyperlink's target), or a
                // two-character escape.
                if chars.next_if_eq(&'[').is_some() {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                } else if chars.next_if_eq(&']').is_some() {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    clean.push('\n');
                }
            }
            '\n' | '\t' => clean.push(c),
            c if c.is_control() => {}
            c => clean.push(c),
        }
    }
    let lines: Vec<&str> = clean.lines().collect();
    lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n")
}

const TRAILING: &[char] = &['.', ',', ';', ':', ')', ']', '>', '"', '\'', '}'];

/// The output ends in an unanswered question: a last line with no newline
/// yet, ending in ":" or "?" ("Enter MFA code: ", "Sign In Url [x]: ").
fn asking(output: &[u8]) -> bool {
    question(output).trim_end().ends_with([':', '?'])
}

/// The output's last line while it has no newline yet, as shown (a
/// coloured prompt's escapes removed).
fn question(output: &[u8]) -> String {
    let last = output.rsplit(|b| *b == b'\n').next().unwrap_or_default();
    display(last).lines().last().unwrap_or_default().to_owned()
}

/// The first https URL in the prompt output that is not a question's
/// bracketed default ("Sign In Url [https://…]: ").
fn find_url(output: &str) -> Option<String> {
    let start = output
        .match_indices("https://")
        .map(|(index, _)| index)
        .find(|index| !output[..*index].ends_with('['))?;
    let url: String = output[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>'))
        .take(2048)
        .collect();
    let url = url.trim_end_matches(TRAILING);
    (url.len() > "https://".len()).then(|| url.to_owned())
}

/// A device code: the token after "code" (as in "enter the code ABCD1234"),
/// else a dashed upper-case token such as `K7Q4-9XWD`.
fn find_code(output: &str) -> Option<String> {
    let looks_like_code = |token: &str| {
        (4..=24).contains(&token.len())
            && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && token
                .chars()
                .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
            && !token.chars().any(|c| c.is_ascii_lowercase())
    };
    let tokens: Vec<&str> = output
        .split_whitespace()
        .map(|t| t.trim_matches(TRAILING).trim_matches('('))
        .collect();
    for (index, token) in tokens.iter().enumerate() {
        if token.eq_ignore_ascii_case("code")
            && let Some(next) = tokens.get(index + 1)
            && looks_like_code(next)
        {
            return Some((*next).to_owned());
        }
    }
    tokens
        .iter()
        .find(|t| {
            t.contains('-')
                && looks_like_code(t)
                && t.split('-').all(|part| part.len() >= 3)
                && t.chars().any(|c| c.is_ascii_uppercase())
        })
        .map(|t| (*t).to_owned())
}

/// The sign-in sheet's read model. No credential and no typed input.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SignInView {
    pub open: bool,
    /// "Sign in to ‹saved connection name›".
    pub title: String,
    /// The executable's file name and first argument.
    pub subtitle: String,
    /// The device-code page, when the output names an https URL.
    pub url: String,
    /// The code to enter there, when the output shows one.
    pub code: String,
    /// The running command's output, bounded.
    pub output: String,
    /// "Waiting for the browser…" once a page was found, else
    /// "Waiting for ‹executable›…", while it runs.
    pub waiting: String,
    pub running: bool,
    /// The running plugin reads typed input (a provider sign-in does not).
    pub input: bool,
    /// "Sign-in failed: ‹first line›", or that the run was stopped.
    pub error: String,
    /// A neutral result: "AWS accepts profile ‹p›."
    pub status: String,
    /// Open Terminal is offered: keys or config only the user can fix.
    pub terminal: bool,
    /// Try again is offered.
    pub retry: bool,
    /// The provider sign-in offered for approval: its exact command line.
    pub recovery: String,
    /// Its action, "Sign in with AWS".
    pub recovery_action: String,
    /// The configured environment names it runs with.
    pub recovery_environment: String,
    /// Its approval is already remembered.
    pub remembered: bool,
    /// Remember its approval when it runs.
    pub remember: bool,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct SignInCommand {
    pub sequence: u32,
    /// "send", "cancel", "retry", "open" (the device-code page), "recover"
    /// (run the offered provider sign-in), "remember" or "forget" (the
    /// offered command's Remember choice).
    pub action: String,
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct SignInHostProps {
    /// Ordered sheet actions; typed input never crosses this bridge.
    pub command: Prop<Option<SignInCommand>>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum SignInHostEvent {
    /// The sheet's state; never a credential or typed input.
    Change(SignInView),
}
/// The sign-in sheet's state, for the TSX sheet.
#[component]
pub fn SignInHost(props: SignInHostProps, cx: Scope<SignInHostEvent>) -> impl IntoElement {
    let c = use_context::<State>().expect("workspace");
    let controller = c.sign_in;
    let last = stored(None::<u32>);
    effect(move || {
        let Some(command) = props.command.get() else {
            return;
        };
        if last.get().is_some_and(|s| s >= command.sequence) {
            return;
        }
        last.replace(Some(command.sequence));
        match command.action.as_str() {
            "send" => controller.send(),
            "cancel" => controller.cancel(),
            "retry" => controller.retry(c),
            "open" => controller.open_page(),
            "recover" => controller.approve(c),
            "terminal" => controller.open_terminal(c),
            "remember" => controller.set_remember(true),
            "forget" => controller.set_remember(false),
            _ => {}
        }
    });
    effect(move || {
        c.kube_view.get();
        let epoch = c.kube_service.with(|s| s.epoch());
        controller.follow_epoch(epoch);
        controller.follow_first_answer(c, epoch);
    });
    let prior = stored(None::<SignInView>);
    effect(move || {
        let view = controller.view();
        if prior.get().as_ref() != Some(&view) {
            prior.replace(Some(view.clone()));
            cx.emit(SignInHostEvent::Change(view));
        }
    });
    view()
        .w(px(0.))
        .h(px(0.))
        .accessibility_elements_hidden(true)
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct SignInFieldProps {
    /// Disabled while no helper reads input.
    pub disabled: Prop<bool>,
}
/// The masked input. Its text stays in Rust and goes only to the helper.
#[component]
pub fn SignInField(props: SignInFieldProps) -> impl IntoElement {
    let c = use_context::<State>().expect("workspace");
    let controller = c.sign_in;
    let field = element_ref();
    view()
        .h(px(32.))
        .min_w(px(0.))
        .child(
            nsh_core::element::input()
                .element_ref(&field)
                .app_class(crate::presentation::field_class)
                .label(move || SharedString::from(controller.prompt()))
                .masked(true)
                .disabled(props.disabled)
                .value(move || controller.secret.get())
                .h(px(32.))
                .min_w(px(0.))
                .on_change(move |value: &str| {
                    controller
                        .secret
                        .set(value.chars().take(INPUT_BYTES - 1).collect())
                })
                .on_submit(move |_: &str| controller.send()),
        )
        .child(crate::input_focus::dismiss_outside(field))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_code_output_names_the_page_and_the_code() {
        let azure = "To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code ABCD1234 to authenticate.";
        assert_eq!(
            find_url(azure).as_deref(),
            Some("https://microsoft.com/devicelogin")
        );
        assert_eq!(find_code(azure).as_deref(), Some("ABCD1234"));
        let aws = "Attempting to open the SSO authorization page:\n\nhttps://device.sso.example.com/\n\nThen enter the code:\n\nK7Q4-9XWD\n";
        assert_eq!(
            find_url(aws).as_deref(),
            Some("https://device.sso.example.com/")
        );
        assert_eq!(find_code(aws).as_deref(), Some("K7Q4-9XWD"));
        let dashed = "Open (https://login.example.com/device) and type K7Q4-9XWD there";
        assert_eq!(
            find_url(dashed).as_deref(),
            Some("https://login.example.com/device")
        );
        assert_eq!(find_code(dashed).as_deref(), Some("K7Q4-9XWD"));
        assert_eq!(find_code("enter the code to continue"), None);
        assert_eq!(find_url("Password: "), None);
        assert_eq!(
            find_url(
                "CloudSSO Sign In Url [https://signin.example/start]: \nSignIn url: https://signin.example/device\n"
            )
            .as_deref(),
            Some("https://signin.example/device")
        );
        assert!(asking(
            b"CloudSSO Sign In Url [https://signin.example/start]: "
        ));
        assert!(asking(b"done\nContinue? "));
        assert!(!asking(b"Open https://login.example/device\n"));
        assert!(!asking(b"Signing in to https://login.example"));
        // A coloured prompt is still a question, named without its escapes.
        assert!(asking(b"\x1b[1mVerification code:\x1b[0m "));
        assert_eq!(question(b"50%\rEnter MFA code: "), "Enter MFA code: ");
        assert_eq!(question(b"Enter MFA code: \n"), "");
    }

    #[test]
    fn hyperlinks_and_titles_leave_only_their_text() {
        let link = b"\x1b]0;aws sso\x07Open \x1b]8;;https://device.example/a\x1b\\https://device.example/a\x1b]8;;\x1b\\ now";
        let shown = display(link);
        assert_eq!(shown, "Open https://device.example/a now");
        assert_eq!(
            find_url(&shown).as_deref(),
            Some("https://device.example/a")
        );
    }

    #[test]
    fn the_answered_point_follows_dropped_output() {
        let mut sheet = Sheet::default();
        sheet.append(b"Sign In Url: \n");
        sheet.answered = sheet.output.len();
        let answered = sheet.answered;
        // Three of the oldest bytes go: the point still starts the answer's output.
        sheet.append(&vec![b'x'; OUTPUT_BYTES - answered + 3]);
        assert_eq!(sheet.answered, answered - 3);
        assert_eq!(sheet.output[sheet.answered - 1], b'\n');
        assert_eq!(sheet.output[sheet.answered], b'x');
        sheet.append(&vec![b'y'; OUTPUT_BYTES]);
        assert_eq!(sheet.answered, 0);
    }

    #[test]
    fn output_is_bounded_and_cleaned() {
        let mut output = Vec::new();
        for line in 0..400 {
            append(
                &mut output,
                format!("\u{1b}[1mline {line}\u{1b}[0m\r\n").as_bytes(),
            );
        }
        assert!(output.len() <= OUTPUT_BYTES);
        let shown = display(&output);
        assert_eq!(shown.lines().count(), OUTPUT_LINES);
        assert!(shown.ends_with("line 399"));
        assert!(!shown.contains('\u{1b}'));
        append(&mut output, &vec![b'x'; OUTPUT_BYTES * 2]);
        assert_eq!(output.len(), OUTPUT_BYTES);
    }

    #[test]
    fn subtitle_names_the_executable_and_its_first_subcommand() {
        assert_eq!(
            subtitle(
                "kubelogin",
                &["get-token".into(), "--oidc-issuer-url".into()]
            ),
            "kubelogin · get-token"
        );
        assert_eq!(subtitle("helper", &[]), "helper");
        let args = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(
            subtitle("aws", &args(&["--region", "eu-west-1", "eks", "get-token"])),
            "aws · eks"
        );
        assert_eq!(
            subtitle("doctl", &args(&["--context=ops", "kubernetes", "cluster"])),
            "doctl · kubernetes"
        );
        assert_eq!(
            subtitle("helper", &args(&["--verbose"])),
            "helper · --verbose"
        );
        assert_eq!(file_name(Path::new("/opt/bin/kubelogin")), "kubelogin");
    }

    #[test]
    fn the_time_limit_reads_in_whole_units() {
        assert_eq!(duration_text(TIME_LIMIT), "10 minutes");
        assert_eq!(duration_text(Duration::from_secs(60)), "1 minute");
        assert_eq!(duration_text(Duration::from_secs(1)), "1 second");
        assert_eq!(duration_text(Duration::from_secs(90)), "90 seconds");
        assert_eq!(duration_text(Duration::from_millis(10)), "1 second");
    }
}
