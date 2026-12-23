//! Explicit multi-source configuration and trusted, bounded exec credentials.
//! No default locations, shell, helper output logging or request replay.
pub mod cloud;

use super::*;
use chrono::{DateTime, Utc};
use kube::config::{ExecAuthCluster, ExecConfig, ExecInteractiveMode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, process::Stdio, time::Instant};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt};

const MAX_FILES: usize = 32;
const MAX_HELPER_OUTPUT: usize = 256 * 1024;
const MAX_PROMPT_BYTES: usize = 64 * 1024;
/// The newest error output kept to classify a failure.
const MAX_ERROR_TAIL: usize = 8 * 1024;
const HELPER_TIMEOUT: Duration = Duration::from_secs(30);
/// A person signs in through the helper (a device code in a browser, a
/// password): an intentional session the user can cancel at any time.
const INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const FAILURE_COOLDOWN: Duration = Duration::from_secs(5);
static HELPER_RUNS: Semaphore = Semaphore::const_new(4);

/// Deliberate review boundary. Display executable, arguments and environment before approval.
/// The digest additionally binds the complete exec config, context, source order and binary bytes.
#[derive(Clone)]
pub struct ExecTrustRequest {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
    pub protocol: String,
    /// Reviewed API authority, safe to show on the approval sheet.
    pub server_authority: String,
    /// Frozen even when kube would otherwise derive a proxy from the environment.
    proxy: Option<http::Uri>,
    pub interaction_required: bool,
    /// The selected kubeconfig sources and context, as the fingerprint binds them.
    source: Arc<str>,
    digest: [u8; 32],
    binary_digest: [u8; 32],
}
impl ExecTrustRequest {
    /// What a remembered approval of this request is bound to.
    pub fn binding(&self) -> ApprovalBinding {
        ApprovalBinding {
            executable: self.executable.clone(),
            executable_sha256: hex(&self.binary_digest),
            arguments_sha256: value_digest(&self.arguments),
            environment_names: self.environment.iter().map(|(n, _)| n.clone()).collect(),
            environment_sha256: value_digest(&self.environment),
            protocol: self.protocol.clone(),
            source: self.source.to_string(),
            fingerprint: self.review_fingerprint(),
        }
    }

    /// Reads the executable again now: false when its bytes differ from the
    /// reviewed ones or it can no longer be read. Blocking file IO.
    pub fn executable_unchanged(&self) -> bool {
        executable_digest(&self.executable).is_ok_and(|digest| digest == self.binary_digest)
    }

    /// Credential-free fingerprint binding the exact private executable/configuration.
    pub fn review_fingerprint(&self) -> String {
        self.digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Caller invokes only after the user explicitly approves this exact request.
    pub fn approve(self) -> ExecTrust {
        ExecTrust {
            digest: self.digest,
        }
    }
}
/// In-memory approval; never serialize it as a credential or automatically approve a changed helper.
#[derive(Clone, PartialEq, Eq)]
pub struct ExecTrust {
    digest: [u8; 32],
}
impl std::fmt::Debug for ExecTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExecTrust(..)")
    }
}
pub struct AuthenticatedConnection {
    pub connection: Connection,
    pub authentication: Option<AuthSession>,
}
/// Explicit terminal/auth integration without any desktop dependency.
/// Both directions are bounded in bytes as well as channel capacity by the executor.
/// stdout is exclusively the secret ExecCredential protocol and is never emitted here.
pub struct InteractionIo {
    pub stdin: mpsc::Receiver<Vec<u8>>,
    pub prompts: mpsc::Sender<Vec<u8>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenewalState {
    Ready,
    Expired,
    InteractionRequired,
    Failed(Error),
}
#[derive(Clone)]
pub struct AuthSession(Arc<ExecProvider>);
impl AuthSession {
    /// Explicit renewal, coordinated with ordinary requests. Cancelling drops/kills the owned helper.
    pub async fn renew(&self) -> Result<(), Error> {
        self.0.refresh(true, None).await.map(|_| ())
    }
    /// The caller owns an intentional authentication surface and bounded stdin/prompt channels.
    pub async fn renew_interactive(&self, io: InteractionIo) -> Result<(), Error> {
        self.0.refresh(true, Some(io)).await.map(|_| ())
    }
    /// Whether the helper can take input from an interactive session
    /// (`interactiveMode` is `IfAvailable` or `Always`).
    pub fn accepts_input(&self) -> bool {
        self.0.exec.interactive_mode != Some(ExecInteractiveMode::Never)
    }
    /// The reviewed helper's resolved executable.
    pub fn executable(&self) -> &Path {
        &self.0.request.executable
    }
    /// The reviewed helper's arguments.
    pub fn arguments(&self) -> &[String] {
        &self.0.request.arguments
    }
    /// What a terminal on this plugin's account sets (`AWS_PROFILE`,
    /// `AWS_CONFIG_FILE`, `DIGITALOCEAN_CONTEXT`, …), as
    /// `Provider::terminal_environment`; empty for an unknown plugin.
    pub fn terminal_environment(&self) -> Vec<(String, String)> {
        let request = &self.0.request;
        Provider::of(&request.executable, &request.arguments)
            .map(|provider| provider.terminal_environment(&request.arguments, &request.environment))
            .unwrap_or_default()
    }
    /// The provider of a known plugin and what names its account ("profile
    /// dev").
    pub fn provider(&self) -> Option<(Provider, Option<String>)> {
        let request = &self.0.request;
        Provider::of(&request.executable, &request.arguments).map(|provider| {
            (
                provider,
                provider.subject(&request.arguments, &request.environment),
            )
        })
    }
    /// Whether the provider's own command recovers `failure` for this plugin.
    pub fn has_command(&self, failure: ProviderFailure) -> bool {
        failure.has_command(&self.0.request)
    }
    /// The provider command that recovers `failure` for this reviewed plugin,
    /// whatever its kubeconfig says now (see `ProviderFailure::command`;
    /// blocking file IO).
    pub fn provider_command(
        &self,
        failure: ProviderFailure,
    ) -> Result<Option<ProviderCommand>, Error> {
        failure.command(&self.0.request)
    }
    pub async fn state(&self) -> RenewalState {
        let state = self.0.state.lock().await;
        if let Some(error) = &state.error {
            if error.kind == ErrorKind::UnsupportedAuth {
                return RenewalState::InteractionRequired;
            }
            return RenewalState::Failed(error.clone());
        }
        if state.clients.is_none() || Instant::now() >= state.refresh_at {
            RenewalState::Expired
        } else {
            RenewalState::Ready
        }
    }
}
/// What a remembered approval is bound to. Digests only: no argument or
/// environment value is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalBinding {
    /// The canonical executable path.
    pub executable: PathBuf,
    /// SHA-256 of the executable's bytes.
    pub executable_sha256: String,
    /// SHA-256 of the ordered arguments.
    pub arguments_sha256: String,
    pub environment_names: Vec<String>,
    /// SHA-256 of the ordered environment names and values.
    pub environment_sha256: String,
    /// The ExecCredential protocol; empty for a provider command.
    pub protocol: String,
    /// The selected kubeconfig sources and context; empty for a provider command.
    pub source: String,
    /// The review fingerprint, which also binds the complete exec configuration.
    pub fingerprint: String,
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn value_digest(value: &impl Serialize) -> String {
    hex(&Sha256::digest(
        serde_json::to_vec(value).unwrap_or_default(),
    ))
}
/// Executables (a Go cloud CLI is ~90 MB) are hashed as they stream, never
/// held whole; this caps the read.
const MAX_EXECUTABLE_BYTES: u64 = 1024 * 1024 * 1024;
fn executable_digest(executable: &Path) -> Result<[u8; 32], Error> {
    let mut digest = Sha256::new();
    stream_executable(executable, |chunk| digest.update(chunk))?;
    Ok(digest.finalize().into())
}
/// Streams an executable's bytes to `each`, guarded like credential files.
fn stream_executable(executable: &Path, mut each: impl FnMut(&[u8])) -> Result<(), Error> {
    use std::io::Read as _;
    let unreadable = || {
        err(
            ErrorKind::UnsupportedAuth,
            "Cannot read the credential helper's executable. Check its path and permissions.",
        )
    };
    let source = std::fs::canonicalize(executable).map_err(|_| unreadable())?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // As for credential files: never a FIFO or a symlink swapped in.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(&source).map_err(|_| unreadable())?;
    let metadata = file.metadata().map_err(|_| unreadable())?;
    if !metadata.is_file() {
        return Err(unreadable());
    }
    if metadata.len() > MAX_EXECUTABLE_BYTES {
        return Err(err(
            ErrorKind::Capacity,
            "The credential helper's executable exceeds the 1 GiB safety limit.",
        ));
    }
    let mut reader = file.take(MAX_EXECUTABLE_BYTES + 1);
    let mut chunk = vec![0_u8; 1024 * 1024];
    let mut total = 0_u64;
    loop {
        let read = reader.read(&mut chunk).map_err(|_| unreadable())?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_EXECUTABLE_BYTES {
            return Err(err(
                ErrorKind::Capacity,
                "The credential helper's executable exceeds the 1 GiB safety limit.",
            ));
        }
        each(&chunk[..read]);
    }
    Ok(())
}

#[path = "auth_providers.rs"]
mod providers;
#[cfg(test)]
use providers::aws_profile;
pub use providers::{FailureKind, Provider, ProviderAction, ProviderFailure};

/// A provider's sign-in command, reviewed and approved on its own: it is a
/// different command from the credential helper it recovers.
#[derive(Clone)]
pub struct ProviderCommand {
    pub provider: Provider,
    pub action: ProviderAction,
    /// What the command names: "profile dev".
    pub subject: Option<String>,
    /// The command asks for values (`aliyun configure`): the sheet's field
    /// writes to its stdin.
    pub reads_input: bool,
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    environment: Vec<(String, String)>,
    binary_digest: [u8; 32],
}
impl std::fmt::Debug for ProviderCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderCommand")
            .field("executable", &self.executable)
            .field("arguments", &self.arguments)
            .finish_non_exhaustive()
    }
}
impl ProviderCommand {
    /// The exact command line: the resolved executable and its arguments.
    pub fn command_line(&self) -> String {
        std::iter::once(self.executable.display().to_string())
            .chain(self.arguments.iter().cloned())
            .map(|part| {
                // Quoted unless every character reads the same to a shell.
                let plain = !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "._-@:/+=,%~".contains(c));
                if !plain {
                    format!("'{}'", part.replace('\'', "'\\''"))
                } else {
                    part
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
    /// The configured environment it runs with (the helper's), names only.
    pub fn environment_names(&self) -> Vec<String> {
        self.environment.iter().map(|(n, _)| n.clone()).collect()
    }
    /// What a remembered approval of this command is bound to.
    pub fn binding(&self) -> ApprovalBinding {
        let mut digest = Sha256::new();
        digest.update(b"provider-sign-in\0");
        digest.update(self.executable.as_os_str().as_encoded_bytes());
        digest.update(value_digest(&self.arguments));
        digest.update(value_digest(&self.environment));
        digest.update(self.binary_digest);
        ApprovalBinding {
            executable: self.executable.clone(),
            executable_sha256: hex(&self.binary_digest),
            arguments_sha256: value_digest(&self.arguments),
            environment_names: self.environment_names(),
            environment_sha256: value_digest(&self.environment),
            protocol: String::new(),
            source: String::new(),
            fingerprint: hex(&digest.finalize()),
        }
    }
    /// Reads the executable again now: false when it changed. Blocking file IO.
    pub fn executable_unchanged(&self) -> bool {
        executable_digest(&self.executable).is_ok_and(|digest| digest == self.binary_digest)
    }
    /// Runs the command once, after the user approved it. Its stdout and
    /// stderr (no credential: the provider CLI keeps its own token cache) go to
    /// `output`, at most 64 KiB; stdin is closed. Dropping the future kills
    /// its process group; the caller bounds how long it may run.
    pub async fn run(
        &self,
        output: mpsc::Sender<Vec<u8>>,
        input: Option<mpsc::Receiver<Vec<u8>>>,
    ) -> Result<(), Error> {
        let executable = self.executable.clone();
        let expected = hex(&self.binary_digest);
        let image = file_work(&FILE_LOADS, move || {
            crate::verified_executable::VerifiedExecutable::stage(
                &executable,
                &expected,
                MAX_EXECUTABLE_BYTES,
                ErrorKind::UnsupportedAuth,
            )
        })
        .await?;
        let mut command = tokio::process::Command::new(&image.path);
        if let Some(path) = std::env::var_os("PATH") {
            let joined =
                std::env::join_paths(std::env::split_paths(&path).chain(helper_directories()));
            if let Ok(joined) = joined {
                command.env("PATH", joined);
            }
        }
        // The AWS CLI is Python: piped, its URL and code would wait in a
        // buffer until it exits. Configured environment still wins.
        command
            .env("PYTHONUNBUFFERED", "1")
            .args(&self.arguments)
            .envs(self.environment.iter().cloned())
            .stdin(if self.reads_input && input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let name = self
            .executable
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut child = command.spawn().map_err(|_| {
            err(
                ErrorKind::Authentication,
                &format!("Cannot start {name}. Check its executable and permissions."),
            )
        })?;
        let _group = ProcessGroup(child.id());
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        // Typed lines, bounded like a plugin's, until the command exits.
        let stdin = child.stdin.take();
        let typed = async move {
            if let (Some(mut stdin), Some(mut input)) = (stdin, input) {
                let mut total = 0;
                while let Some(bytes) = input.recv().await {
                    total += bytes.len();
                    if bytes.len() > 8192 || total > MAX_PROMPT_BYTES {
                        return;
                    }
                    if stdin.write_all(&bytes).await.is_err() {
                        return;
                    }
                }
            }
        };
        let total = std::sync::atomic::AtomicUsize::new(0);
        // The newest output, to classify a failure; it is the user's own.
        let tail = std::sync::Mutex::new(Vec::new());
        let streams = async {
            tokio::try_join!(
                forward_output(stdout, &output, &total, &tail),
                forward_output(stderr, &output, &total, &tail),
                async {
                    child.wait().await.map_err(|_| {
                        err(
                            ErrorKind::Authentication,
                            "Cannot wait for the sign-in command.",
                        )
                    })
                }
            )
        };
        // The command's exit ends the wait for input.
        let (_, _, status) = {
            tokio::pin!(typed);
            tokio::pin!(streams);
            tokio::select! {
                result = &mut streams => result?,
                () = &mut typed => streams.await?,
            }
        };
        if !status.success() {
            let tail = tail.into_inner().unwrap_or_else(|e| e.into_inner());
            if let Some(kind) = providers::classify(self.provider, &String::from_utf8_lossy(&tail))
            {
                return Err(err(
                    ErrorKind::Authentication,
                    &ProviderFailure::new(self.provider, kind).message(self.subject.as_deref()),
                ));
            }
            return Err(err(
                ErrorKind::Authentication,
                &match status.code() {
                    Some(code) => format!("{name} exited with status {code}."),
                    None => format!("{name} was stopped."),
                },
            ));
        }
        Ok(())
    }
}
async fn forward_output(
    mut reader: impl AsyncRead + Unpin,
    output: &mpsc::Sender<Vec<u8>>,
    total: &std::sync::atomic::AtomicUsize,
    tail: &std::sync::Mutex<Vec<u8>>,
) -> Result<(), Error> {
    let mut chunk = [0_u8; 4096];
    loop {
        let read = reader
            .read(&mut chunk)
            .await
            .map_err(|_| err(ErrorKind::Authentication, "Cannot read the sign-in output."))?;
        if read == 0 {
            return Ok(());
        }
        let sum = total.fetch_add(read, std::sync::atomic::Ordering::Relaxed) + read;
        if sum > MAX_PROMPT_BYTES {
            return Err(err(
                ErrorKind::Capacity,
                "Sign-in output exceeded its 64 KiB safety limit.",
            ));
        }
        {
            let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
            tail.extend_from_slice(&chunk[..read]);
            let excess = tail.len().saturating_sub(MAX_ERROR_TAIL);
            tail.drain(..excess);
        }
        output
            .send(chunk[..read].to_vec())
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Sign-in was closed."))?;
    }
}
struct Selected {
    id: Arc<str>,
    kubeconfig: Kubeconfig,
}
fn selected(paths: &[PathBuf], context: &str) -> Result<Selected, Error> {
    if paths.is_empty() || paths.len() > MAX_FILES || context.is_empty() || context.len() > 1024 {
        return Err(err(
            ErrorKind::Configuration,
            "Choose an explicit context and between one and 32 kubeconfig files.",
        ));
    }
    let mut merged: Option<Kubeconfig> = None;
    let mut sources = Vec::new();
    for path in paths {
        let (source, config) = read_selected_config(path)?;
        // Each file resolves its references before the library's first-wins merge.
        sources.push(source);
        merged = Some(match merged {
            Some(previous) => previous.merge(config).map_err(|_| config_parse_error())?,
            None => config,
        });
    }
    let kubeconfig = merged.unwrap();
    // Encode source order and context together; names and paths may contain delimiters.
    let id = format!(
        "selected:{}",
        serde_json::to_string(&(sources, context)).map_err(|_| config_parse_error())?
    )
    .into();
    Ok(Selected { id, kubeconfig })
}
fn user_index(config: &Kubeconfig, context: &str) -> Result<Option<usize>, Error> {
    let entries: Vec<_> = config
        .contexts
        .iter()
        .filter(|c| c.name == context)
        .collect();
    if entries.len() != 1 {
        return Err(err(
            ErrorKind::Configuration,
            "Choose one unambiguous context in the selected files.",
        ));
    }
    let selected = entries[0].context.as_ref().ok_or_else(config_parse_error)?;
    let Some(user) = &selected.user else {
        return Ok(None);
    };
    let entries: Vec<_> = config
        .auth_infos
        .iter()
        .enumerate()
        .filter(|(_, u)| &u.name == user)
        .collect();
    if entries.len() != 1 {
        return Err(err(
            ErrorKind::Configuration,
            "The selected context must reference one unambiguous user.",
        ));
    }
    Ok(Some(entries[0].0))
}
fn exec_config(config: &Kubeconfig, context: &str) -> Result<Option<ExecConfig>, Error> {
    let Some(index) = user_index(config, context)? else {
        return Ok(None);
    };
    let auth = config.auth_infos[index]
        .auth_info
        .as_ref()
        .ok_or_else(config_parse_error)?;
    if auth.auth_provider.is_some() {
        return Err(err(
            ErrorKind::UnsupportedAuth,
            "Legacy auth-provider plugins are unsupported. Configure the provider's current exec-credential plugin, review its executable and arguments, then explicitly reconnect.",
        ));
    }
    Ok(auth.exec.clone())
}
/// Standard install locations for credential helpers, after `PATH`.
fn helper_directories() -> Vec<PathBuf> {
    let mut directories: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for relative in [
            ".local/bin",
            "bin",
            "google-cloud-sdk/bin",
            ".krew/bin",
            ".azure-kubelogin",
        ] {
            directories.push(home.join(relative));
        }
    }
    directories
}
fn resolve_executable(command: &str) -> Result<PathBuf, Error> {
    let path = Path::new(command);
    let resolved = if path.is_absolute() || path.components().count() > 1 {
        std::fs::canonicalize(path).ok()
    } else {
        std::env::var_os("PATH").and_then(|value| std::env::split_paths(&value)
            .map(|directory| directory.join(path)).find_map(|path| std::fs::canonicalize(path).ok()))
            // An app opened from Finder gets a minimal PATH and never sources
            // shell startup files: also look where package managers install
            // credential helpers. The review shows the resolved path.
            .or_else(|| helper_directories().into_iter()
                .map(|directory| directory.join(path)).find_map(|path| std::fs::canonicalize(path).ok()))
    }.ok_or_else(|| err(ErrorKind::Authentication, "The selected credential helper is missing. Install it or select its explicit executable path; shell startup files are never sourced."))?;
    let metadata = std::fs::metadata(&resolved).map_err(|_| config_parse_error())?;
    if !metadata.is_file() {
        return Err(err(
            ErrorKind::Authentication,
            "The selected credential helper must be a regular executable file.",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(err(
                ErrorKind::Authentication,
                "The selected credential helper is not executable. Check the explicitly selected path and file permissions.",
            ));
        }
    }
    Ok(resolved)
}
// ExecConfig.env entries are HashMaps. A trust fingerprint must be independent
// of randomized map iteration, including any unknown nested extension fields.
fn canonical_json(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(fields) => {
            let sorted: std::collections::BTreeMap<_, _> = fields.into_iter().collect();
            serde_json::Value::Object(
                sorted
                    .into_iter()
                    .map(|(key, value)| (key, canonical_json(value)))
                    .collect(),
            )
        }
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(canonical_json).collect())
        }
        scalar => scalar,
    }
}
fn trust_request(
    selected: &mut Selected,
    context: &str,
    exec: &ExecConfig,
) -> Result<ExecTrustRequest, Error> {
    let protocol = exec.api_version.as_deref().unwrap_or("");
    if !matches!(
        protocol,
        "client.authentication.k8s.io/v1" | "client.authentication.k8s.io/v1beta1"
    ) {
        return Err(err(
            ErrorKind::UnsupportedAuth,
            "Exec credentials require client.authentication.k8s.io/v1 or v1beta1.",
        ));
    }
    if protocol.ends_with("/v1") && exec.interactive_mode.is_none() {
        return Err(err(
            ErrorKind::Configuration,
            "ExecCredential v1 requires an explicit interactiveMode.",
        ));
    }
    let command = exec.command.as_deref().ok_or_else(config_parse_error)?;
    let executable = resolve_executable(command)?;
    let arguments = exec.args.clone().unwrap_or_default();
    let mut environment = Vec::new();
    for entry in exec.env.iter().flatten() {
        let name = entry.get("name").ok_or_else(config_parse_error)?;
        let value = entry.get("value").ok_or_else(config_parse_error)?;
        if name.is_empty()
            || name.contains(['=', '\0'])
            || value.contains('\0')
            || name == "KUBERNETES_EXEC_INFO"
        {
            return Err(err(
                ErrorKind::Configuration,
                "Exec credential environment contains an invalid or reserved variable.",
            ));
        }
        environment.push((name.clone(), value.clone()));
    }
    if arguments.len() > 128
        || environment.len() > 128
        || arguments
            .iter()
            .any(|v| v.len() > 16 * 1024 || v.contains('\0'))
    {
        return Err(err(
            ErrorKind::Capacity,
            "Exec credential arguments/environment exceed their bounded review limits.",
        ));
    }
    let encoded = serde_json::to_vec(&canonical_json(
        serde_json::to_value(exec).map_err(|_| config_parse_error())?,
    ))
    .map_err(|_| config_parse_error())?;
    if encoded.len() > MAX_PROMPT_BYTES {
        return Err(err(
            ErrorKind::Capacity,
            "Exec credential configuration exceeds the 64 KiB review limit.",
        ));
    }
    let entry = selected
        .kubeconfig
        .contexts
        .iter()
        .find(|c| c.name == context)
        .and_then(|c| c.context.as_ref())
        .ok_or_else(config_parse_error)?;
    let mut matches = selected
        .kubeconfig
        .clusters
        .iter_mut()
        .filter(|c| c.name == entry.cluster);
    let cluster = matches
        .next()
        .and_then(|c| c.cluster.as_mut())
        .ok_or_else(config_parse_error)?;
    if matches.next().is_some() {
        return Err(config_parse_error());
    }
    // Hydrate once in this snapshot. Config and the exec cluster info consume
    // these exact bytes, even if the referenced CA file changes again.
    references::hydrate(
        &mut cluster.certificate_authority_data,
        &mut cluster.certificate_authority,
    )?;
    let server = cluster
        .server
        .as_deref()
        .ok_or_else(config_parse_error)?
        .parse::<http::Uri>()
        .map_err(|_| config_parse_error())?;
    let server_authority = server
        .authority()
        .filter(|a| !a.as_str().contains('@'))
        .ok_or_else(config_parse_error)?
        .to_string();
    let proxy = cluster
        .proxy_url
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| std::env::var("HTTPS_PROXY").ok().filter(|s| !s.is_empty()))
        .or_else(|| std::env::var("https_proxy").ok().filter(|s| !s.is_empty()));
    let proxy = proxy
        .map(|p| p.parse::<http::Uri>().map_err(|_| config_parse_error()))
        .transpose()?;
    let transport =
        serde_json::to_vec(&(entry, &cluster, proxy.as_ref().map(http::Uri::to_string)))
            .map_err(|_| config_parse_error())?;
    let mut digest = Sha256::new();
    digest.update(Sha256::digest(transport));
    digest.update(selected.id.as_bytes());
    digest.update(context.as_bytes());
    digest.update(executable.as_os_str().as_encoded_bytes());
    digest.update(encoded);
    // The review digest ends with the executable's bytes, streamed.
    let mut binary = Sha256::new();
    stream_executable(&executable, |chunk| {
        binary.update(chunk);
        digest.update(chunk);
    })?;
    let binary_digest = binary.finalize().into();
    Ok(ExecTrustRequest {
        executable,
        arguments,
        environment,
        protocol: protocol.into(),
        server_authority,
        proxy,
        interaction_required: exec.interactive_mode == Some(ExecInteractiveMode::Always),
        source: selected.id.clone(),
        digest: digest.finalize().into(),
        binary_digest,
    })
}
/// Reads only selected files and selected helper bytes. Never executes anything or opens a network connection.
pub async fn inspect_auth(
    paths: &[PathBuf],
    context: &str,
) -> Result<Option<ExecTrustRequest>, Error> {
    let paths = paths.to_vec();
    let context = context.to_owned();
    file_work(&FILE_LOADS, move || {
        let mut selected = selected(&paths, &context)?;
        exec_config(&selected.kubeconfig, &context)?
            .map(|exec| trust_request(&mut selected, &context, &exec))
            .transpose()
    })
    .await
}
struct Prepared {
    config: Config,
    /// A certificate user's expiry: a 401 after it says so.
    certificate_expires: Option<DateTime<Utc>>,
    id: Arc<str>,
    endpoint: String,
    shell: Option<Arc<ShellContext>>,
    token: Option<Arc<references::RotatingToken>>,
    exec: Option<(ExecConfig, ExecTrustRequest)>,
}
pub(super) async fn load(
    paths: &[PathBuf],
    context: &str,
    epoch: u64,
    trust: Option<ExecTrust>,
) -> Result<AuthenticatedConnection, Error> {
    let paths = paths.to_vec();
    let owned_context = context.to_owned();
    let prepared = file_work(&FILE_LOADS, move || prepare(&paths, &owned_context, trust)).await?;
    let (client, log_client, authentication) = if let Some((exec, request)) = prepared.exec {
        let provider = Arc::new(ExecProvider {
            config: prepared.config,
            exec,
            request,
            state: tokio::sync::Mutex::new(ExecState::empty()),
        });
        // Construction is local and does not run a helper. First explicit request/renewal does.
        let ordinary = provider.client(false);
        let logs = provider.client(true);
        (ordinary, logs, Some(AuthSession(provider)))
    } else {
        let mut log_config = prepared.config.clone();
        log_config.read_timeout = None;
        let namespace = prepared.config.default_namespace.clone();
        let ordinary = configured_client(prepared.config, false, prepared.token.clone())?;
        let logs = configured_client(log_config, true, prepared.token)?;
        match prepared.certificate_expires {
            Some(at) => (
                certificate_client(ordinary, at, namespace.clone()),
                certificate_client(logs, at, namespace),
                None,
            ),
            None => (ordinary, logs, None),
        }
    };
    Ok(connected(
        prepared.id,
        context,
        prepared.endpoint,
        prepared.shell,
        epoch,
        (client, log_client),
        authentication,
    ))
}

fn connected(
    id: Arc<str>,
    context: &str,
    endpoint: String,
    shell: Option<Arc<ShellContext>>,
    epoch: u64,
    (client, log_client): (Client, Client),
    authentication: Option<AuthSession>,
) -> AuthenticatedConnection {
    AuthenticatedConnection {
        connection: Connection {
            client,
            log_client,
            id,
            context: context.into(),
            endpoint: endpoint.into(),
            shell,
            epoch,
            requests: Arc::new(Semaphore::new(crate::MAX_REQUESTS)),
            subscriptions: Arc::new(Semaphore::new(crate::MAX_SUBSCRIPTIONS)),
            log_streams: Arc::new(Semaphore::new(crate::MAX_LOG_STREAMS)),
            budget: Default::default(),
        },
        authentication,
    }
}
/// A certificate user's client: a 401 once the certificate expired names
/// its expiry. The request is not replayed.
fn certificate_client(inner: Client, expires: DateTime<Utc>, namespace: String) -> Client {
    Client::new(
        tower::service_fn(move |request| {
            let inner = inner.clone();
            async move {
                let response = inner.send(request).await.map_err(api_error)?;
                if response.status() == http::StatusCode::UNAUTHORIZED && Utc::now() >= expires {
                    return Err(err(
                        ErrorKind::Authentication,
                        &crate::client_certificate::expired_message(expires),
                    ));
                }
                Ok::<_, Error>(response)
            }
        }),
        namespace,
    )
}
fn prepare(paths: &[PathBuf], context: &str, trust: Option<ExecTrust>) -> Result<Prepared, Error> {
    prepare_selected(selected(paths, context)?, context, trust)
}

fn prepare_selected(
    mut selected: Selected,
    context: &str,
    trust: Option<ExecTrust>,
) -> Result<Prepared, Error> {
    let configured_exec = exec_config(&selected.kubeconfig, context)?;
    if trust.is_some() && configured_exec.is_none() {
        return Err(err(
            ErrorKind::UnsupportedAuth,
            "The reviewed credential helper was removed. Review the connection again.",
        ));
    }
    let exec = configured_exec.map(|exec| {
        if trust.is_none() {
            return Err(err(ErrorKind::UnsupportedAuth, "This kubeconfig executes a credential helper. Inspect and explicitly approve its exact executable, arguments and environment before connecting; no helper was executed."));
        }
        let request = trust_request(&mut selected, context, &exec)?;
        if trust.as_ref().map(|trust| &trust.digest) != Some(&request.digest) {
            return Err(err(ErrorKind::UnsupportedAuth, "This kubeconfig executes a credential helper. The credential helper or cluster transport changed. Review this connection again; no helper was executed."));
        }
        Ok((exec, request))
    }).transpose()?;
    if exec.is_some() {
        let index = user_index(&selected.kubeconfig, context)?.unwrap();
        selected.kubeconfig.auth_infos[index]
            .auth_info
            .as_mut()
            .unwrap()
            .exec = None;
    }
    let token = references::prepare(&mut selected.kubeconfig, context)?;
    let shell = shell_context_from_config(&selected.kubeconfig, context)
        .ok()
        .map(Arc::new);
    let exec_cluster = if exec
        .as_ref()
        .is_some_and(|(exec, _)| exec.provide_cluster_info)
    {
        let context_data = selected
            .kubeconfig
            .contexts
            .iter()
            .find(|c| c.name == context)
            .unwrap()
            .context
            .as_ref()
            .unwrap();
        let cluster = selected
            .kubeconfig
            .clusters
            .iter()
            .find(|c| c.name == context_data.cluster)
            .and_then(|c| c.cluster.as_ref())
            .ok_or_else(config_parse_error)?;
        Some(ExecAuthCluster::try_from(cluster).map_err(|_| config_parse_error())?)
    } else {
        None
    };
    let options = KubeConfigOptions {
        context: Some(context.to_owned()),
        ..Default::default()
    };
    let mut config = tokio::runtime::Handle::current().block_on(Config::from_custom_kubeconfig(selected.kubeconfig, &options)).map_err(|_| err(ErrorKind::Configuration, "Cannot resolve TLS or credentials for the selected context. Check referenced CA, certificate and token files."))?;
    if let Some((_, request)) = &exec {
        config.proxy_url.clone_from(&request.proxy);
    }
    if config.cluster_url.scheme() != Some(&http::uri::Scheme::HTTPS) {
        return Err(err(
            ErrorKind::Configuration,
            "Connections require an explicit HTTPS API endpoint and a trusted CA; HTTP is unsupported.",
        ));
    }
    if config.accept_invalid_certs {
        return Err(err(
            ErrorKind::Configuration,
            "Connections require verified TLS. Set a trusted CA and disable insecure-skip-tls-verify.",
        ));
    }
    let endpoint = config
        .cluster_url
        .authority()
        .map(|a| a.as_str())
        .filter(|a| !a.contains('@'))
        .ok_or_else(|| {
            err(
                ErrorKind::Configuration,
                "The selected API endpoint has invalid or credential-bearing authority.",
            )
        })?
        .to_owned();
    // An expired client certificate is answered with 401, which then names
    // its expiry (`certificate_client`); the server's clock decides, not
    // this Mac's. A token file (moved out of the kubeconfig above) also
    // authenticates.
    let certificate_expires = (exec.is_none() && token.is_none())
        .then(|| crate::client_certificate::expiry(&config.auth_info))
        .flatten();
    config.connect_timeout = Some(Duration::from_secs(5));
    config.read_timeout = Some(REQUEST_TIMEOUT);
    config.default_retry = false;
    let exec = exec.map(|(mut exec, request)| {
        exec.cluster = exec_cluster;
        (exec, request)
    });
    Ok(Prepared {
        config,
        certificate_expires,
        id: selected.id,
        shell,
        endpoint,
        token,
        exec,
    })
}
#[derive(Clone)]
struct Clients {
    ordinary: Client,
    logs: Client,
    generation: u64,
}
struct ExecState {
    clients: Option<Clients>,
    refresh_at: Instant,
    failed_until: Instant,
    generation: u64,
    error: Option<Error>,
}
struct ExecProvider {
    config: Config,
    exec: ExecConfig,
    request: ExecTrustRequest,
    state: tokio::sync::Mutex<ExecState>,
}
impl ExecState {
    fn empty() -> Self {
        Self {
            clients: None,
            refresh_at: Instant::now(),
            failed_until: Instant::now(),
            generation: 0,
            error: None,
        }
    }
}

// Both reviewed kubeconfig plugins and first-party provider sessions share one
// serialized renewal lane for all requests and log streams. A 401 expires a
// generation but never replays the request.
trait Renewing: Send + Sync + 'static {
    fn config(&self) -> &Config;
    fn state(&self) -> &tokio::sync::Mutex<ExecState>;
    fn rejected(&self) -> Option<Error>;
    fn acquire(
        &self,
        interaction: Option<InteractionIo>,
    ) -> impl std::future::Future<Output = Result<(Config, Instant), Error>> + Send;
    fn client(self: &Arc<Self>, log_only: bool) -> Client {
        let provider = self.clone();
        Client::new(
            tower::service_fn(move |request| {
                let provider = provider.clone();
                async move {
                    let clients = provider.refresh(false, None).await?;
                    let client = if log_only {
                        clients.logs
                    } else {
                        clients.ordinary
                    };
                    let response = client.send(request).await.map_err(api_error)?;
                    if response.status() == http::StatusCode::UNAUTHORIZED {
                        // Never replay this request, including writes/terminal commands.
                        let rejected = provider.rejected();
                        let mut state = provider.state().lock().await;
                        if state.generation == clients.generation {
                            state.refresh_at = Instant::now();
                            state.failed_until = Instant::now() + FAILURE_COOLDOWN;
                            state.error = Some(rejected.clone().unwrap_or_else(|| err(
                                ErrorKind::Authentication,
                                "The API rejected the trusted helper credentials. Renew authentication explicitly; this request was not replayed.",
                            )));
                        }
                        // `aws eks get-token` signs locally, even with expired
                        // keys: say which profile EKS rejected.
                        if let Some(rejected) = rejected {
                            return Err(rejected);
                        }
                    }
                    Ok::<_, Error>(response)
                }
            }),
            self.config().default_namespace.clone(),
        )
    }
    fn refresh(
        &self,
        explicit: bool,
        interaction: Option<InteractionIo>,
    ) -> impl std::future::Future<Output = Result<Clients, Error>> + Send {
        async move {
            let mut state = self.state().lock().await;
            if !explicit
                && Instant::now() < state.refresh_at
                && let Some(clients) = &state.clients
            {
                return Ok(clients.clone());
            }
            if !explicit
                && Instant::now() < state.failed_until
                && let Some(error) = &state.error
            {
                return Err(error.clone());
            }
            let result = self
                .acquire(interaction)
                .await
                .and_then(|(mut config, refresh_at)| {
                    let ordinary = configured_client(config.clone(), false, None)?;
                    config.read_timeout = None;
                    let logs = configured_client(config, true, None)?;
                    Ok((ordinary, logs, refresh_at))
                });
            match result {
                Ok((ordinary, logs, refresh_at)) => {
                    state.generation = state.generation.wrapping_add(1);
                    let clients = Clients {
                        ordinary,
                        logs,
                        generation: state.generation,
                    };
                    state.clients = Some(clients.clone());
                    state.refresh_at = refresh_at;
                    state.error = None;
                    Ok(clients)
                }
                Err(error) => {
                    state.error = Some(error.clone());
                    state.failed_until = Instant::now() + FAILURE_COOLDOWN;
                    Err(error)
                }
            }
        }
    }
}

impl Renewing for ExecProvider {
    fn config(&self) -> &Config {
        &self.config
    }
    fn state(&self) -> &tokio::sync::Mutex<ExecState> {
        &self.state
    }
    /// An `aws eks get-token` helper's 401: the AWS profile EKS rejected.
    fn rejected(&self) -> Option<Error> {
        let request = &self.request;
        (Provider::of(&request.executable, &request.arguments) == Some(Provider::Aws)).then(|| {
            let subject = Provider::Aws.subject(&request.arguments, &request.environment);
            err(
                ErrorKind::Authentication,
                &ProviderFailure::new(Provider::Aws, FailureKind::Rejected)
                    .message(subject.as_deref()),
            )
        })
    }
    async fn acquire(
        &self,
        interaction: Option<InteractionIo>,
    ) -> Result<(Config, Instant), Error> {
        if self.exec.interactive_mode == Some(ExecInteractiveMode::Always) && interaction.is_none()
        {
            return Err(err(
                ErrorKind::UnsupportedAuth,
                "The trusted helper requires an intentional interactive authentication session. Open the auth surface and renew; background requests cannot provide stdin.",
            ));
        }
        let bytes = execute(&self.exec, &self.request, interaction).await?;
        parse_credential(&self.config, &self.request.protocol, &bytes)
    }
}
#[derive(Deserialize)]
struct Credential {
    kind: String,
    #[serde(rename = "apiVersion")]
    api_version: String,
    status: CredentialStatus,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredentialStatus {
    token: Option<String>,
    client_certificate_data: Option<String>,
    client_key_data: Option<String>,
    expiration_timestamp: Option<String>,
}
fn parse_credential(
    base: &Config,
    protocol: &str,
    bytes: &[u8],
) -> Result<(Config, Instant), Error> {
    let credential: Credential = serde_json::from_slice(bytes).map_err(|_| {
        err(
            ErrorKind::Authentication,
            "The credential helper returned malformed ExecCredential JSON; output was withheld.",
        )
    })?;
    if credential.kind != "ExecCredential" || credential.api_version != protocol {
        return Err(err(
            ErrorKind::Authentication,
            "The credential helper returned a mismatched kind or protocol version.",
        ));
    }
    let status = credential.status;
    let mut config = base.clone();
    config.auth_info.username = None;
    config.auth_info.password = None;
    config.auth_info.token = None;
    config.auth_info.token_file = None;
    config.auth_info.client_certificate_data = None;
    config.auth_info.client_key_data = None;
    config.auth_info.client_certificate = None;
    config.auth_info.client_key = None;
    let has_certificate =
        status.client_certificate_data.is_some() && status.client_key_data.is_some();
    if status.client_certificate_data.is_some() != status.client_key_data.is_some()
        || status.token.is_none() && !has_certificate
    {
        return Err(err(
            ErrorKind::Authentication,
            "The helper must return a bearer token or a complete client certificate/key pair.",
        ));
    }
    if let Some(token) = status.token {
        if token.is_empty() || http::HeaderValue::try_from(format!("Bearer {token}")).is_err() {
            return Err(err(
                ErrorKind::Authentication,
                "The helper returned an invalid bearer credential.",
            ));
        }
        config.auth_info.token = Some(token.into());
    }
    if has_certificate {
        use base64::Engine;
        config.auth_info.client_certificate_data = Some(
            base64::engine::general_purpose::STANDARD
                .encode(status.client_certificate_data.unwrap()),
        );
        config.auth_info.client_key_data = Some(
            base64::engine::general_purpose::STANDARD
                .encode(status.client_key_data.unwrap())
                .into(),
        );
        config.auth_info.client_certificate = None;
        config.auth_info.client_key = None;
    }
    let refresh_at = if let Some(expiration) = status.expiration_timestamp {
        let expiry = DateTime::parse_from_rfc3339(&expiration).map_err(|_| {
            err(
                ErrorKind::Authentication,
                "The helper returned an invalid credential expiry.",
            )
        })?;
        let remaining = expiry.signed_duration_since(Utc::now()).to_std().map_err(|_| err(ErrorKind::Authentication, "The helper returned expired credentials. Complete the provider's renewal flow."))?;
        if remaining.is_zero() {
            return Err(err(
                ErrorKind::Authentication,
                "The helper returned expired credentials.",
            ));
        }
        Instant::now()
            .checked_add(remaining.saturating_sub(Duration::from_secs(10).min(remaining / 10)))
            .ok_or_else(|| {
                err(
                    ErrorKind::Authentication,
                    "The helper credential expiry exceeds the supported clock range.",
                )
            })?
    } else {
        Instant::now() + Duration::from_secs(365 * 24 * 60 * 60)
    };
    Ok((config, refresh_at))
}
async fn bounded_read(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut output)
        .await
        .map_err(|_| {
            err(
                ErrorKind::Authentication,
                "Cannot read the selected credential helper output.",
            )
        })?;
    if output.len() > limit {
        return Err(err(
            ErrorKind::Capacity,
            "Credential helper output exceeded its safety limit; output was withheld.",
        ));
    }
    Ok(output)
}
struct ProcessGroup(Option<u32>);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}
async fn execute(
    exec: &ExecConfig,
    request: &ExecTrustRequest,
    interaction: Option<InteractionIo>,
) -> Result<Vec<u8>, Error> {
    let _permit = tokio::time::timeout(HELPER_TIMEOUT, HELPER_RUNS.acquire()).await
        .map_err(|_| err(ErrorKind::Capacity, "Four credential helpers are already active; wait or cancel an authentication session."))?
        .map_err(|_| err(ErrorKind::Cancelled, "Credential authentication was cancelled."))?;
    let interactive =
        interaction.is_some() && exec.interactive_mode != Some(ExecInteractiveMode::Never);
    let mut spec = serde_json::json!({ "interactive": interactive });
    if exec.provide_cluster_info {
        spec["cluster"] = serde_json::to_value(&exec.cluster).map_err(|_| config_parse_error())?;
    }
    let info = serde_json::to_string(
        &serde_json::json!({"apiVersion": request.protocol, "kind":"ExecCredential", "spec":spec}),
    )
    .map_err(|_| config_parse_error())?;
    if info.len() > 2 * MAX_CONFIG_BYTES {
        return Err(err(
            ErrorKind::Capacity,
            "ExecCredential cluster information exceeds its safety limit.",
        ));
    }
    let executable = request.executable.clone();
    let expected = hex(&request.binary_digest);
    let image = file_work(&FILE_LOADS, move || {
        crate::verified_executable::VerifiedExecutable::stage(
            &executable,
            &expected,
            MAX_EXECUTABLE_BYTES,
            ErrorKind::UnsupportedAuth,
        )
    })
    .await?;
    let mut command = tokio::process::Command::new(&image.path);
    // Helpers call other tools (gke-gcloud-auth-plugin runs gcloud): the same
    // install locations follow the inherited PATH. Configured env still wins.
    if let Some(path) = std::env::var_os("PATH") {
        let joined = std::env::join_paths(std::env::split_paths(&path).chain(helper_directories()));
        if let Ok(joined) = joined {
            command.env("PATH", joined);
        }
    }
    command
        .args(&request.arguments)
        .envs(request.environment.iter().cloned())
        .env("KUBERNETES_EXEC_INFO", info)
        .stdin(if interactive {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for name in exec.drop_env.iter().flatten() {
        command.env_remove(name);
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|_| err(ErrorKind::Authentication, "Cannot start the explicitly trusted helper. Check its executable, permissions and dependencies."))?;
    let _group = ProcessGroup(child.id());
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let stdin = child.stdin.take();
    // The newest error output, never shown: only a provider sign-in it asks
    // for leaves (`ProviderFailure::diagnose`).
    let mut tail: Vec<u8> = Vec::new();
    let operation = async {
        let output = bounded_read(stdout, MAX_HELPER_OUTPUT);
        let prompts = async {
            let mut total = 0;
            let mut chunk = [0_u8; 4096];
            let mut io = interaction;
            let prompt_sender = io.as_ref().map(|io| io.prompts.clone());
            let input = async {
                if let (Some(stdin), Some(io)) = (stdin, io.as_mut()) {
                    let mut stdin = stdin;
                    let mut total = 0;
                    while let Some(bytes) = io.stdin.recv().await {
                        total += bytes.len();
                        if bytes.len() > 8192 || total > MAX_PROMPT_BYTES {
                            return Err(err(
                                ErrorKind::Capacity,
                                "Interactive helper input exceeds its safety limit.",
                            ));
                        }
                        stdin.write_all(&bytes).await.map_err(|_| {
                            err(
                                ErrorKind::Authentication,
                                "The helper closed authentication input.",
                            )
                        })?;
                    }
                }
                Ok::<_, Error>(())
            };
            let errors = async {
                loop {
                    let read = stderr.read(&mut chunk).await.map_err(|_| {
                        err(
                            ErrorKind::Authentication,
                            "Cannot read helper authentication prompts.",
                        )
                    })?;
                    if read == 0 {
                        break;
                    }
                    total += read;
                    if total > MAX_PROMPT_BYTES {
                        return Err(err(
                            ErrorKind::Capacity,
                            "Credential helper prompts exceed the 64 KiB safety limit.",
                        ));
                    }
                    tail.extend_from_slice(&chunk[..read]);
                    if tail.len() > MAX_ERROR_TAIL {
                        tail.drain(..tail.len() - MAX_ERROR_TAIL);
                    }
                    if interactive && let Some(sender) = &prompt_sender {
                        sender.send(chunk[..read].to_vec()).await.map_err(|_| {
                            err(
                                ErrorKind::Cancelled,
                                "Interactive authentication was closed.",
                            )
                        })?;
                    }
                }
                Ok::<_, Error>(())
            };
            // A helper may exit while its input channel remains open. Do not wait for user EOF after exit.
            tokio::pin!(input);
            tokio::pin!(errors);
            tokio::select! { result = &mut input => { result?; errors.await }, result = &mut errors => result }
        };
        let (bytes, _, status) = tokio::try_join!(output, prompts, async {
            child.wait().await.map_err(|_| {
                err(
                    ErrorKind::Authentication,
                    "Cannot wait for the credential helper.",
                )
            })
        })?;
        if !status.success() {
            let tail = String::from_utf8_lossy(&tail);
            if let Some(failure) =
                ProviderFailure::diagnose(&request.executable, &request.arguments, &tail)
            {
                let subject = failure
                    .provider
                    .subject(&request.arguments, &request.environment);
                return Err(err(
                    ErrorKind::Authentication,
                    &failure.message(subject.as_deref()),
                ));
            }
            return Err(err(
                ErrorKind::Authentication,
                "The credential helper failed. Complete the provider's sign-in/renewal flow, then retry explicitly; helper output was withheld.",
            ));
        }
        Ok(bytes)
    };
    let limit = if interactive {
        INTERACTIVE_TIMEOUT
    } else {
        HELPER_TIMEOUT
    };
    let result = tokio::time::timeout(limit, operation).await;
    result.unwrap_or_else(|_| Err(timed_out(request, &String::from_utf8_lossy(&tail))))
}
/// A helper stopped at its time limit. One that was waiting for a sign-in (a
/// device code, a browser, a typed line) needs an interactive run.
fn timed_out(request: &ExecTrustRequest, tail: &str) -> Error {
    if let Some(failure) = ProviderFailure::waiting(&request.executable, &request.arguments, tail) {
        let subject = failure
            .provider
            .subject(&request.arguments, &request.environment);
        return err(
            ErrorKind::Authentication,
            &failure.message(subject.as_deref()),
        );
    }
    // An unknown plugin that printed a page to open.
    if Provider::of(&request.executable, &request.arguments).is_none()
        && tail.to_ascii_lowercase().contains("https://")
    {
        return err(
            ErrorKind::Authentication,
            "The credential plugin is waiting for a browser sign-in.",
        );
    }
    err(
        ErrorKind::Timeout,
        "Credential authentication timed out and its owned helper was terminated.",
    )
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
