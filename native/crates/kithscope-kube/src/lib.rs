//! Explicit Kubernetes inspection and opt-in validated updates. No implicit connection.
//! Call async methods on a service runtime; all results carry immutable connection identity.
//! A subscription has one coalescing snapshot slot; dropping it aborts all its network work.
#[cfg(test)]
mod acceptance_live_tests;
#[cfg(test)]
mod acceptance_transport_tests;
pub mod auth;
pub mod backend;
#[cfg(test)]
mod backend_tests;
#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod capability_tests;
mod client_certificate;
pub mod columns;
mod compression;
pub mod dynamic;
#[cfg(test)]
mod dynamic_tests;
pub mod ecosystem;
pub mod editing;
pub mod history;
pub mod metrics;
#[cfg(test)]
mod non_ui_live_tests;
pub mod operations;
#[cfg(test)]
mod operations_tests;
#[cfg(test)]
mod proxy_tests;
mod references;
pub mod relationships;
mod retry;
pub mod sessions;
mod verified_executable;

use futures::{
    AsyncReadExt, StreamExt,
    stream::{self, BoxStream},
};
use k8s_openapi::{
    api::{
        apps::v1::{Deployment, ReplicaSet},
        core::v1::{Event, Namespace, Pod},
    },
    apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference},
};
use kube::{
    Api, Client, Config, Resource, ResourceExt,
    api::{ListParams, LogParams, WatchEvent, WatchParams},
    config::{KubeConfigOptions, Kubeconfig},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, mpsc, watch},
    task::JoinHandle,
};

pub(crate) const MAX_HISTORY_BYTES: usize = 8 * 1024 * 1024;

/// A fresh request still uses the session's immutable Pod target. History is
/// finite and bounded; Live retains the existing initial tail/follow behavior.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LogWindow {
    #[default]
    Live,
    Recent(u32),
    Since(String),
    /// Follow from an exact time: a live stream restarted after lines
    /// already kept (its container restarted; the gap is short).
    LiveFrom(String),
    /// Follow from an exact time after an explicit Resume, bounded like
    /// Live's tail: a long gap on a busy Pod keeps only its newest lines.
    ResumeFrom(String),
}
/// The lines a Live stream starts with, and at most what a Resume catches up.
pub const LIVE_TAIL_LINES: i64 = 1000;
impl LogWindow {
    pub fn validate(&self) -> Result<(), Error> {
        self.params("", false).map(|_| ())
    }
    fn params(&self, container: &str, previous: bool) -> Result<LogParams, Error> {
        let mut params = LogParams {
            container: Some(container.into()),
            previous,
            timestamps: true,
            ..Default::default()
        };
        match self {
            Self::Live => {
                params.follow = !previous;
                params.tail_lines = Some(LIVE_TAIL_LINES);
                params.limit_bytes = previous.then_some(MAX_HISTORY_BYTES as i64);
            }
            Self::Recent(seconds) if (1..=86400).contains(seconds) => {
                params.since_seconds = Some(i64::from(*seconds));
                params.limit_bytes = Some(MAX_HISTORY_BYTES as i64);
            }
            Self::Since(value) | Self::LiveFrom(value) | Self::ResumeFrom(value)
                if value.len() <= 35 =>
            {
                let stamp = chrono::DateTime::parse_from_rfc3339(value)
                    .map_err(|_| err(ErrorKind::Validation, "Enter a valid RFC3339 start time."))?;
                // kube 4.2 rounds sinceTime to seconds. Explicitly floor the
                // request, then apply the exact fractional boundary below.
                let floor =
                    chrono::DateTime::<chrono::Utc>::from_timestamp(stamp.timestamp(), 0)
                        .ok_or_else(|| err(ErrorKind::Validation, "Start time is out of range."))?;
                params.since_time = Some(
                    floor
                        .to_rfc3339()
                        .parse()
                        .map_err(|_| err(ErrorKind::Validation, "Start time is out of range."))?,
                );
                if matches!(self, Self::LiveFrom(_) | Self::ResumeFrom(_)) {
                    params.follow = !previous;
                    // A tail, not a byte limit: that would end the follow.
                    if matches!(self, Self::ResumeFrom(_)) {
                        params.tail_lines = Some(LIVE_TAIL_LINES);
                    }
                } else {
                    params.limit_bytes = Some(MAX_HISTORY_BYTES as i64);
                }
            }
            _ => {
                return Err(err(
                    ErrorKind::Validation,
                    "Choose a recent interval up to 24 hours, or an exact start time.",
                ));
            }
        }
        Ok(params)
    }
}

/// Limits include encoded HTTP data *before* decoding, retained objects and pending publications.
pub(crate) const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_OBJECTS: usize = 10_000;
pub(crate) const MAX_LOG_LINE: usize = 16 * 1024;
pub(crate) const LOG_QUEUE: usize = 128;
const PAGE_SIZE: u32 = 250;
const MAX_PAGES: usize = 128;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);
/// Interactive requests in flight per connection.
pub(crate) const MAX_REQUESTS: usize = 4;
/// Background requests (prefetch, counts) in flight per connection, on their
/// own lane so they never take an interactive permit.
pub(crate) const MAX_BACKGROUND_REQUESTS: usize = 1;
/// Live watches per connection. An idle watch is one stream served from the
/// API server's watch cache; its list and retained objects are what cost.
pub(crate) const MAX_SUBSCRIPTIONS: usize = 16;
/// Subscriptions per connection in a list phase at once; the rest wait queued,
/// keeping their current state, until one finishes listing or ends.
pub(crate) const MAX_CONCURRENT_LISTS: usize = 3;
pub(crate) const MAX_LOG_STREAMS: usize = 8;
/// Objects the app keeps live per connection across its subscriptions. The
/// core only counts them (`Connection::retained_objects`); the app evicts.
pub const RETAINED_OBJECT_BUDGET: usize = 50_000;
/// A `limit=1` count response carries at most one object.
const MAX_COUNT_BYTES: usize = 4 * 1024 * 1024;
const WATCH_TIMEOUT: Duration = Duration::from_secs(35);
// A cancelled async loader cannot abort an in-flight filesystem call. Keep its
// slot on the actual blocking task until it returns, across all connections.
static FILE_LOADS: Semaphore = Semaphore::const_new(4);

async fn file_work<T: Send + 'static>(
    slots: &'static Semaphore,
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let permit = tokio::time::timeout(REQUEST_TIMEOUT, slots.acquire()).await
        .map_err(|_| err(ErrorKind::Capacity, "Configuration or credential file operations are still waiting on the system. Retry after they finish."))?
        .map_err(|_| err(ErrorKind::Cancelled, "Configuration loading was cancelled."))?;
    tokio::time::timeout(REQUEST_TIMEOUT, tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    }))
    .await
    .map_err(|_| err(ErrorKind::Timeout, "Loading the selected kubeconfig or referenced credentials timed out. Check filesystem availability before reconnecting; in-flight system file operations may still be finishing."))?
    .map_err(|_| err(ErrorKind::Cancelled, "Configuration loading was cancelled."))?
}

async fn bounded_request<T>(
    future: impl std::future::Future<Output = Result<T, kube::Error>>,
) -> Result<T, kube::Error> {
    tokio::time::timeout(REQUEST_TIMEOUT, future)
        .await
        .unwrap_or_else(|_| {
            Err(kube::Error::Service(Box::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Kubernetes request deadline exceeded",
            ))))
        })
}

fn transport_error(mut error: &(dyn std::error::Error + 'static)) -> Error {
    // Inspect types, never server/helper messages. io::Error can wrap the TLS
    // error directly; source() alone does not expose that wrapper on all paths.
    for _ in 0..16 {
        if let Some(auth_error) = error.downcast_ref::<Error>() {
            return auth_error.clone();
        }
        if error.is::<rustls::Error>() || error.is::<kube::client::RustlsTlsError>() {
            return err(
                ErrorKind::Tls,
                "TLS handshake or verification failed. Check the selected CA, API hostname and certificate validity; renew expired certificates, then reconnect. TLS verification remains enabled.",
            );
        }
        if let Some(io) = error.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::TimedOut {
                return err(
                    ErrorKind::Timeout,
                    "Kubernetes request timed out. Check the selected endpoint, network and proxy settings/authentication, then retry; retained data may be stale.",
                );
            }
            if let Some(inner) = io.get_ref() {
                error = inner;
                continue;
            }
        }
        let Some(source) = error.source() else { break };
        error = source;
    }
    err(
        ErrorKind::Offline,
        "Connection failed or response exceeded the 16 MiB safety limit. Check connectivity, TLS trust, selected proxy settings/authentication and scope; retry with a smaller namespace scope.",
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub connection: Arc<str>,
    pub epoch: u64,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pods,
    Deployments,
}
#[derive(Clone, Debug)]
pub enum Object {
    Pod(Arc<Pod>),
    Deployment(Arc<Deployment>),
}
impl Object {
    pub fn metadata(&self) -> &ObjectMeta {
        match self {
            Self::Pod(p) => &p.metadata,
            Self::Deployment(d) => &d.metadata,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Configuration,
    UnsupportedAuth,
    Authentication,
    Forbidden,
    NotFound,
    Replaced,
    RateLimited,
    Capacity,
    Offline,
    Timeout,
    Tls,
    Cancelled,
    Conflict,
    Validation,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    pub retry_after: Option<Duration>,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
fn err(kind: ErrorKind, message: &str) -> Error {
    Error {
        kind,
        message: message.into(),
        retry_after: None,
    }
}
/// Server/helper error text can contain credentials or workload output; never forward it to the UI.
fn api_error(e: kube::Error) -> Error {
    match e {
        kube::Error::Api(a) => match a.code {
            401 => err(
                ErrorKind::Authentication,
                "Authentication expired or rejected. Renew credentials in the explicitly selected kubeconfig, then reconnect.",
            ),
            403 => err(
                ErrorKind::Forbidden,
                "Access denied by Kubernetes RBAC. Request permission for the attempted operation or choose a permitted namespace.",
            ),
            400 | 404 => err(
                ErrorKind::NotFound,
                "Resource or requested log history is unavailable. Refresh the resource and check the container instance.",
            ),
            429 => {
                let mut error = err(
                    ErrorKind::RateLimited,
                    "The API server is rate limiting requests. Wait before retrying this operation.",
                );
                error.retry_after = a.details.as_ref().map(|details| {
                    Duration::from_secs(u64::from(details.retry_after_seconds).min(60))
                });
                error
            }
            _ => err(
                ErrorKind::Offline,
                "Kubernetes request failed. Check the selected connection and retry.",
            ),
        },
        kube::Error::Auth(_) => err(
            ErrorKind::Authentication,
            "The selected credentials could not authenticate. Renew the selected credentials or use the explicit trusted authentication flow, then reconnect.",
        ),
        other => transport_error(&other),
    }
}

fn operation_error(error: kube::Error, action: &str, resource_url: &str) -> Error {
    let mut error = api_error(error);
    if matches!(error.kind, ErrorKind::Forbidden | ErrorKind::Authentication) {
        error.message = format!("Cannot {action} {resource_url}. {}", error.message);
    }
    error
}

const MAX_CONFIG_BYTES: usize = 1024 * 1024;
fn config_parse_error() -> Error {
    err(
        ErrorKind::Configuration,
        "Cannot parse the selected kubeconfig. Check its encoding, YAML and referenced files.",
    )
}
fn regular_config_file(metadata: &std::fs::Metadata, reference: bool) -> Result<(), Error> {
    if !metadata.is_file() {
        return Err(err(
            ErrorKind::Configuration,
            if reference {
                "Referenced trust and credential paths must be regular files; directories, devices and named pipes are not supported."
            } else {
                "Select a regular kubeconfig file; directories, devices and named pipes are not supported."
            },
        ));
    }
    Ok(())
}
fn config_bytes(reader: impl std::io::Read) -> Result<Vec<u8>, Error> {
    bounded_bytes(reader, MAX_CONFIG_BYTES, false)
}
fn reference_capacity(limit: usize) -> Error {
    err(
        ErrorKind::Capacity,
        if limit == references::MAX_TOKEN_BYTES {
            "Referenced token file exceeds the 64 KiB safety limit."
        } else {
            "Referenced trust or credential file exceeds the 1 MiB safety limit."
        },
    )
}
fn bounded_bytes(
    reader: impl std::io::Read,
    limit: usize,
    reference: bool,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let mut limited = std::io::Read::take(reader, (limit + 1) as u64);
    std::io::Read::read_to_end(&mut limited, &mut bytes).map_err(|_| {
        err(
            ErrorKind::Configuration,
            if reference {
                "Cannot read a referenced trust or credential file."
            } else {
                "Cannot read the explicitly selected kubeconfig file."
            },
        )
    })?;
    if bytes.len() > limit {
        if reference {
            return Err(reference_capacity(limit));
        }
        return Err(err(
            ErrorKind::Capacity,
            "Kubeconfig exceeds the 1 MiB safety limit.",
        ));
    }
    Ok(bytes)
}
fn config_text(bytes: &[u8]) -> Result<String, Error> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let (pairs, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(config_parse_error());
        }
        let little = bytes.starts_with(&[0xff, 0xfe]);
        let units: Vec<u16> = pairs
            .iter()
            .map(|pair| {
                if little {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        String::from_utf16(&units).map_err(|_| config_parse_error())
    } else {
        std::str::from_utf8(bytes)
            .map(|text| text.strip_prefix('\u{feff}').unwrap_or(text).to_owned())
            .map_err(|_| config_parse_error())
    }
}
/// Match kube4.2 read_from's relative-file behavior for the supported typed
/// references. YAML parsing, multi-document merging and TLS parsing remain kube-owned.
fn resolve_config_files(config: &mut Kubeconfig, base: &Path) {
    let resolve = |file: &mut Option<String>| {
        if let Some(relative) = file.as_ref().filter(|file| Path::new(file).is_relative())
            && let Some(absolute) = base.join(relative).to_str()
        {
            *file = Some(absolute.to_owned());
        }
    };
    for cluster in &mut config.clusters {
        if let Some(cluster) = &mut cluster.cluster {
            resolve(&mut cluster.certificate_authority);
        }
    }
    for auth in &mut config.auth_infos {
        if let Some(auth) = &mut auth.auth_info {
            if let Some(exec) = &mut auth.exec
                && let Some(command) = &mut exec.command
                && Path::new(command).is_relative()
                && Path::new(command).components().count() > 1
            {
                *command = base.join(&*command).to_string_lossy().into_owned();
            }
            for file in [
                &mut auth.client_certificate,
                &mut auth.client_key,
                &mut auth.token_file,
            ] {
                resolve(file);
            }
        }
    }
}
fn read_regular_bytes(
    path: &Path,
    limit: usize,
    reference: bool,
) -> Result<(std::path::PathBuf, Vec<u8>), Error> {
    let (source, file, metadata) = open_regular_file(path, reference)?;
    if metadata.len() > limit as u64 {
        if reference {
            return Err(reference_capacity(limit));
        }
        return Err(err(
            ErrorKind::Capacity,
            "Kubeconfig exceeds the 1 MiB safety limit.",
        ));
    }
    let bytes = if reference {
        bounded_bytes(file, limit, true)?
    } else {
        config_bytes(file)?
    };
    Ok((source, bytes))
}
/// Opens a regular file by its canonical path, never following a substituted
/// symlink or blocking on a FIFO, and checks the opened handle is regular.
fn open_regular_file(
    path: &Path,
    reference: bool,
) -> Result<(std::path::PathBuf, std::fs::File, std::fs::Metadata), Error> {
    let source = std::fs::canonicalize(path).map_err(|_| {
        err(
            ErrorKind::Configuration,
            if reference {"Cannot open a referenced trust or credential file. Check the selected context and file permissions."}else{"Cannot open the explicitly selected kubeconfig file."},
        )
    })?;
    let metadata = std::fs::metadata(&source).map_err(|_| {
        err(
            ErrorKind::Configuration,
            if reference {
                "Cannot inspect a referenced trust or credential file."
            } else {
                "Cannot inspect the selected kubeconfig."
            },
        )
    })?;
    regular_config_file(&metadata, reference)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replaced final path must not turn the open into a blocking FIFO or
        // follow a newly substituted symlink after canonicalization.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(&source).map_err(|_| {
        err(
            ErrorKind::Configuration,
            if reference {"Cannot open a referenced trust or credential file. Check the selected context and file permissions."}else{"Cannot open the explicitly selected kubeconfig file."},
        )
    })?;
    let metadata = file.metadata().map_err(|_| {
        err(
            ErrorKind::Configuration,
            if reference {
                "Cannot inspect a referenced trust or credential file."
            } else {
                "Cannot inspect the selected kubeconfig file."
            },
        )
    })?;
    regular_config_file(&metadata, reference)?;
    Ok((source, file, metadata))
}
fn read_selected_config(path: &Path) -> Result<(std::path::PathBuf, Kubeconfig), Error> {
    // Keep the selected pathname's origin for kube-compatible relative references.
    // The actual read still canonicalizes, opens with no-follow/non-blocking guards,
    // and checks the opened regular-file handle in read_regular_bytes.
    let source = std::path::absolute(path).map_err(|_| config_parse_error())?;
    let (_, bytes) = read_regular_bytes(path, MAX_CONFIG_BYTES, false)?;
    let text = config_text(&bytes)?;
    let mut config = Kubeconfig::from_yaml(&text).map_err(|_| config_parse_error())?;
    if let Some(base) = source.parent() {
        resolve_config_files(&mut config, base);
    }
    Ok((source, config))
}

/// A context reference only. Discovery neither resolves credentials nor connects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextChoice {
    pub name: String,
    pub namespace: Option<String>,
    /// The kubeconfig cluster entry's name.
    pub cluster: String,
    /// Host and port of the cluster's API server, without path or user info.
    pub server: Option<String>,
    /// The credential plugin’s basename and recognized public subcommand
    /// (as "aws eks get-token"); flags and their values are left out.
    pub exec: Option<String>,
    /// A certificate user's client certificate `notAfter`, as Unix seconds.
    /// Only the certificate is read, never the key.
    pub certificate_expires: Option<i64>,
    /// The context's public user reference, never the credential itself.
    pub user: Option<String>,
    pub credential: Option<&'static str>,
    pub certificate_name: Option<String>,
}
impl ContextChoice {
    /// Describes `name`'s context from a parsed kubeconfig.
    pub(crate) fn describe(
        name: String,
        context: &kube::config::Context,
        config: &Kubeconfig,
    ) -> Self {
        let server = config
            .clusters
            .iter()
            .find(|c| c.name == context.cluster)
            .and_then(|c| c.cluster.as_ref()?.server.as_deref())
            .and_then(authority);
        let exec = context.user.as_deref().and_then(|user| {
            let exec = config
                .auth_infos
                .iter()
                .find(|a| a.name == user)?
                .auth_info
                .as_ref()?
                .exec
                .as_ref()?;
            let command = exec.command.as_deref()?;
            let base = command.rsplit(['/', '\\']).next().unwrap_or(command);
            // Display only fixed, recognized subcommands. Arbitrary positional
            // arguments and option values may contain credentials.
            let args = exec.args.as_deref().unwrap_or_default();
            let known = match base {
                "aws" => Some(("eks", "get-token")),
                "oci" => Some(("ce", "cluster")),
                "ack-ram-tool" => Some(("credential-plugin", "get-token")),
                _ => None,
            };
            Some(match known {
                Some((a, b)) if args.windows(2).any(|w| w[0] == a && w[1] == b) => {
                    format!("{base} {a} {b}")
                }
                _ if base == "kubelogin" && args.iter().any(|arg| arg.starts_with("--oidc-")) => {
                    "kubelogin oidc".into()
                }
                _ => base.chars().take(64).collect(),
            })
        });
        let auth = context
            .user
            .as_deref()
            .and_then(|user| config.auth_infos.iter().find(|a| a.name == user))
            .and_then(|a| a.auth_info.as_ref());
        let certificate = auth.and_then(client_certificate::info);
        let credential = auth.map(|a| {
            if a.exec.is_some() {
                "Exec plugin"
            } else if a.auth_provider.is_some() {
                "Legacy auth provider"
            } else if a.token.is_some() || a.token_file.is_some() {
                "Bearer token"
            } else if a.client_certificate_data.is_some() || a.client_certificate.is_some() {
                "Client certificate"
            } else if a.username.is_some() || a.password.is_some() {
                "Basic authentication"
            } else {
                "Anonymous"
            }
        });
        Self {
            name,
            namespace: context.namespace.clone(),
            cluster: context.cluster.chars().take(1024).collect(),
            server,
            exec,
            user: context
                .user
                .as_ref()
                .map(|name| name.chars().filter(|c| !c.is_control()).take(256).collect()),
            credential,
            certificate_expires: certificate.as_ref().map(|(at, _)| at.timestamp()),
            certificate_name: certificate.and_then(|(_, name)| name),
        }
    }
}
/// `https://user@host:6443/path` → `host:6443`.
fn authority(server: &str) -> Option<String> {
    let rest = server.split_once("://").map_or(server, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    (!host.is_empty() && host.len() <= 300).then(|| host.to_owned())
}

/// Inspect only the explicitly selected, bounded regular kubeconfig file.
/// Run on a worker; never reads default config, executes auth helpers or writes current-context.
pub fn discover_contexts(path: impl AsRef<Path>) -> Result<Vec<ContextChoice>, Error> {
    let (_, config) = read_selected_config(path.as_ref())?;
    if config.contexts.len() > 1_024 {
        return Err(err(
            ErrorKind::Capacity,
            "The selected kubeconfig has too many contexts (limit 1024).",
        ));
    }
    let mut choices = Vec::new();
    for entry in config.contexts.clone() {
        if entry.name.is_empty() || entry.name.len() > 1_024 {
            return Err(config_parse_error());
        }
        let Some(context) = entry.context else {
            continue;
        };
        choices.push(ContextChoice::describe(entry.name, &context, &config));
    }
    choices.sort_by(|a, b| a.name.cmp(&b.name));
    if choices.windows(2).any(|pair| pair[0].name == pair[1].name) {
        return Err(err(
            ErrorKind::Configuration,
            "The selected kubeconfig has duplicate context names.",
        ));
    }
    Ok(choices)
}

/// What a local shell needs to use one context: the cluster and user entry
/// names it references, its namespace and its API authority. No credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellContext {
    /// Public, frozen kubeconfig transport fields.
    pub transport: serde_json::Value,
    pub cluster: String,
    pub user: String,
    pub namespace: Option<String>,
    /// Host and port of the context's API server, as `Connection::endpoint`.
    pub authority: String,
}

/// Reads only the explicitly selected, bounded kubeconfig file; runs nothing.
pub fn shell_context(path: impl AsRef<Path>, context: &str) -> Result<ShellContext, Error> {
    let (_, config) = read_selected_config(path.as_ref())?;
    shell_context_from_config(&config, context)
}

fn shell_context_from_config(config: &Kubeconfig, context: &str) -> Result<ShellContext, Error> {
    let entry = config
        .contexts
        .iter()
        .find(|c| c.name == context)
        .and_then(|c| c.context.as_ref())
        .ok_or_else(|| {
            err(
                ErrorKind::Configuration,
                "The selected context is no longer in its kubeconfig.",
            )
        })?;
    let cluster = config
        .clusters
        .iter()
        .find(|c| c.name == entry.cluster)
        .and_then(|c| c.cluster.as_ref())
        .ok_or_else(config_parse_error)?;
    let server = cluster.server.as_deref().ok_or_else(config_parse_error)?;
    let address = server
        .parse::<http::Uri>()
        .map_err(|_| config_parse_error())?;
    let authority = address
        .authority()
        .filter(|a| !a.as_str().contains('@'))
        .ok_or_else(config_parse_error)?
        .to_string();
    if address.scheme_str() != Some("https")
        || address.query().is_some()
        || cluster.insecure_skip_tls_verify == Some(true)
    {
        return Err(config_parse_error());
    }
    let mut transport = serde_json::json!({"server":server});
    if let Some(proxy) = &cluster.proxy_url {
        let url = reqwest::Url::parse(proxy).map_err(|_| config_parse_error())?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(err(
                ErrorKind::Configuration,
                "Cannot export a credential-bearing proxy URL to a terminal.",
            ));
        }
        transport["proxy-url"] = proxy.clone().into();
    }
    if let Some(name) = &cluster.tls_server_name {
        transport["tls-server-name"] = name.clone().into();
    }
    if let Some(disable) = cluster.disable_compression {
        transport["disable-compression"] = disable.into();
    }
    use base64::{Engine, engine::general_purpose::STANDARD};
    let ca = if let Some(data) = &cluster.certificate_authority_data {
        Some(STANDARD.decode(data).map_err(|_| config_parse_error())?)
    } else if let Some(file) = &cluster.certificate_authority {
        Some(read_regular_bytes(Path::new(file), MAX_CONFIG_BYTES, true)?.1)
    } else {
        None
    };
    if let Some(ca) = ca {
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        // Trust bundles may also contain private PEM blocks or comments. Only
        // the public certificates belong in a session file.
        let mut public = Vec::new();
        for certificate in CertificateDer::pem_slice_iter(&ca) {
            let certificate = certificate.map_err(|_| config_parse_error())?;
            public.extend_from_slice(b"-----BEGIN CERTIFICATE-----\n");
            for line in STANDARD.encode(certificate.as_ref()).as_bytes().chunks(64) {
                public.extend_from_slice(line);
                public.push(b'\n');
            }
            public.extend_from_slice(b"-----END CERTIFICATE-----\n");
        }
        if public.is_empty() {
            return Err(config_parse_error());
        }
        transport["certificate-authority-data"] = STANDARD.encode(public).into();
    }
    Ok(ShellContext {
        transport,
        cluster: entry.cluster.clone(),
        user: entry.user.clone().unwrap_or_default(),
        namespace: entry.namespace.clone(),
        authority,
    })
}

#[derive(Clone)]
pub struct Connection {
    client: Client,
    /// Long-lived log/exec sockets have no idle read deadline; setup, identities
    /// and retained data are bounded separately.
    log_client: Client,
    pub id: Arc<str>,
    pub context: Arc<str>,
    /// Host and port only; no credentials, URL path or query.
    pub endpoint: Arc<str>,
    pub shell: Option<Arc<ShellContext>>,
    pub epoch: u64,
    /// This clone's request lane: interactive, or `budget.background`.
    requests: Arc<Semaphore>,
    subscriptions: Arc<Semaphore>,
    log_streams: Arc<Semaphore>,
    budget: Arc<Budget>,
}
/// Limits shared by every clone of one connection, beside its request lanes.
#[derive(Debug)]
pub(crate) struct Budget {
    background: Arc<Semaphore>,
    lists: Semaphore,
    retained: Arc<std::sync::atomic::AtomicUsize>,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            background: Arc::new(Semaphore::new(MAX_BACKGROUND_REQUESTS)),
            lists: Semaphore::new(MAX_CONCURRENT_LISTS),
            retained: Arc::default(),
        }
    }
}
impl Budget {
    pub(crate) async fn list_slot(&self) -> Result<tokio::sync::SemaphorePermit<'_>, Error> {
        self.lists
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))
    }
}
/// One subscription's share of its connection's retained-object count. The
/// owner releases it synchronously on drop; later worker updates are ignored.
#[derive(Debug)]
pub(crate) struct Retained {
    total: Arc<std::sync::atomic::AtomicUsize>,
    own: std::sync::Mutex<Option<usize>>,
}
impl Retained {
    pub(crate) fn new(connection: &Connection) -> Arc<Self> {
        Arc::new(Self {
            total: connection.budget.retained.clone(),
            own: std::sync::Mutex::new(Some(0)),
        })
    }
    pub(crate) fn set(&self, count: usize) {
        use std::sync::atomic::Ordering;
        let mut own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = own.as_mut() {
            if count > *previous {
                self.total.fetch_add(count - *previous, Ordering::Relaxed);
            } else {
                self.total.fetch_sub(*previous - count, Ordering::Relaxed);
            }
            *previous = count;
        }
    }
    pub(crate) fn release(&self) {
        let mut own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = own.take() {
            self.total
                .fetch_sub(previous, std::sync::atomic::Ordering::Relaxed);
        }
    }
}
/// A subscription's publication counter, which also reports how many objects
/// its latest publication retains.
pub(crate) struct Revision {
    pub(crate) value: u64,
    retained: Arc<Retained>,
}
impl Revision {
    pub(crate) fn new(retained: Arc<Retained>) -> Self {
        Self { value: 0, retained }
    }
    pub(crate) fn next(&mut self, retained: usize) -> u64 {
        self.value = self.value.saturating_add(1);
        self.retained.set(retained);
        self.value
    }
}
impl Connection {
    /// A clone with the same clients, identity and stamps whose requests take
    /// the connection's background permit instead of an interactive one.
    pub fn background(&self) -> Connection {
        Connection {
            requests: self.budget.background.clone(),
            ..self.clone()
        }
    }
    /// Objects currently retained by this connection's live subscriptions.
    pub fn retained_objects(&self) -> usize {
        self.budget
            .retained
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Reads exactly this file. Never reads KUBECONFIG/current-context/default config.
    /// Public connections require HTTPS with certificate verification enabled.
    /// Relative file references retain kube's source-directory semantics.
    pub async fn load(path: impl AsRef<Path>, context: &str, epoch: u64) -> Result<Self, Error> {
        Ok(
            Self::load_selected(&[path.as_ref().to_owned()], context, epoch, None)
                .await?
                .connection,
        )
    }
    /// Load only the caller-selected files, in first-file-wins merge order.
    /// Executable authentication requires an unchanged explicitly approved trust request.
    pub async fn load_selected(
        paths: &[std::path::PathBuf],
        context: &str,
        epoch: u64,
        trust: Option<auth::ExecTrust>,
    ) -> Result<auth::AuthenticatedConnection, Error> {
        auth::load(paths, context, epoch, trust).await
    }
    pub fn stamp(&self, generation: u64) -> Stamp {
        Stamp {
            connection: self.id.clone(),
            epoch: self.epoch,
            generation,
        }
    }
    pub fn subscribe(&self, kind: Kind, namespaces: Vec<String>, generation: u64) -> Subscription {
        self.subscribe_projected(kind, namespaces, generation)
    }
    /// Retain only the representation the subscriber needs, from the first page
    /// through subsequent watch events. The wire-object budget applies before projection.
    pub fn subscribe_projected<T: ListProjection>(
        &self,
        kind: Kind,
        namespaces: Vec<String>,
        generation: u64,
    ) -> Subscription<T> {
        let stamp = self.stamp(generation);
        let initial = Snapshot {
            stamp: stamp.clone(),
            state: State::Loading,
            objects: Arc::new(Vec::new()),
            revision: 0,
        };
        let (tx, rx) = watch::channel(initial);
        let conn = self.clone();
        let permit = self.subscriptions.clone().try_acquire_owned().ok();
        let admitted = permit.is_some();
        let retained = Retained::new(self);
        let mut revision = Revision::new(retained.clone());
        let task = tokio::spawn(async move {
            if !admitted {
                publish(
                    &tx,
                    &stamp,
                    State::Capacity(err(
                        ErrorKind::Capacity,
                        "At most sixteen resource subscriptions may run per connection.",
                    )),
                    &Arc::new(Vec::new()),
                    &mut revision,
                );
                return;
            };
            match kind {
                Kind::Pods => run::<Pod, T>(conn, namespaces, stamp, tx, revision).await,
                Kind::Deployments => {
                    run::<Deployment, T>(conn, namespaces, stamp, tx, revision).await
                }
            }
        });
        Subscription {
            receiver: rx,
            task,
            retained,
            _permit: permit,
        }
    }
    pub async fn namespaces(&self, generation: u64) -> NamespaceResult {
        let stamp = self.stamp(generation);
        let result = self.list_namespaces().await;
        match result {
            Ok(names) => NamespaceResult {
                stamp,
                names,
                error: None,
            },
            Err(error) => NamespaceResult {
                stamp,
                names: Vec::new(),
                error: Some(error),
            },
        }
    }
    async fn list_namespaces(&self) -> Result<Vec<String>, Error> {
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let api: Api<Namespace> = Api::all(self.client.clone());
        let mut names = Vec::new();
        let mut token = String::new();
        let mut pagination = Pagination::default();
        loop {
            let lp = ListParams::default()
                .limit(PAGE_SIZE)
                .continue_token(&token);
            let page = bounded_request(api.list(&lp))
                .await
                .map_err(|error| operation_error(error, "list", api.resource_url()))?;
            pagination.check_version(page.metadata.resource_version.as_deref())?;
            for ns in page.items {
                if names.len() >= MAX_OBJECTS {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Namespace discovery exceeds capacity. Enter a permitted namespace manually.",
                    ));
                }
                let name = ns.name_any();
                if !valid_namespace(&name) {
                    return Err(err(
                        ErrorKind::Offline,
                        "Namespace discovery returned an invalid name. Enter a permitted namespace manually.",
                    ));
                }
                names.push(name);
            }
            token = pagination.next(page.metadata.continue_)?;
            if token.is_empty() {
                break;
            }
        }
        names.sort();
        Ok(names)
    }
    fn check_stamp(&self, stamp: &Stamp) -> Result<(), Error> {
        if stamp.connection != self.id || stamp.epoch != self.epoch {
            Err(err(
                ErrorKind::Cancelled,
                "Result belongs to an obsolete connection.",
            ))
        } else {
            Ok(())
        }
    }
    fn check_target(&self, target: &Target) -> Result<(), Error> {
        self.check_stamp(&target.stamp)?;
        if !valid_namespace(&target.namespace) || target.name.is_empty() || target.uid.is_empty() {
            return Err(err(
                ErrorKind::Configuration,
                "Choose a namespaced resource with a nonempty name and UID.",
            ));
        }
        Ok(())
    }
    fn resource_request(&self, target: &Target) -> kube::core::Request {
        let path = match target.kind {
            Kind::Pods => Api::<Pod>::namespaced(self.client.clone(), &target.namespace)
                .resource_url()
                .to_owned(),
            Kind::Deployments => {
                Api::<Deployment>::namespaced(self.client.clone(), &target.namespace)
                    .resource_url()
                    .to_owned()
            }
        };
        kube::core::Request::new(path)
    }
    pub async fn detail(&self, target: &Target) -> Result<Detail, Error> {
        self.check_target(target)?;
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let request = self
            .resource_request(target)
            .get(&target.name, &Default::default())
            .map_err(|_| err(ErrorKind::Configuration, "Invalid resource target name."))?;
        // Keep the original JSON for factual YAML: version-specific typed structs
        // intentionally serve models only and may discard newer server fields.
        let resource_url = request.uri().path().to_owned();
        let original: serde_json::Value = bounded_request(self.client.request(request))
            .await
            .map_err(|error| operation_error(error, "get", &resource_url))?;
        let decode_error = || {
            err(
                ErrorKind::Offline,
                "The API server returned an invalid resource object. Refresh the original target before retrying.",
            )
        };
        let object = match target.kind {
            Kind::Pods => Object::Pod(Arc::new(
                serde_json::from_value(original.clone()).map_err(|_| decode_error())?,
            )),
            Kind::Deployments => Object::Deployment(Arc::new(
                serde_json::from_value(original.clone()).map_err(|_| decode_error())?,
            )),
        };
        ensure_uid(object.metadata(), &target.uid)?;
        let yaml = serde_saphyr::to_string(&original).map_err(|_| {
            err(
                ErrorKind::Capacity,
                "The server object could not be serialized.",
            )
        })?;
        if yaml.len() > MAX_RESPONSE_BYTES {
            return Err(err(
                ErrorKind::Capacity,
                "YAML exceeds the detail safety limit.",
            ));
        }
        Ok(Detail {
            stamp: target.stamp.clone(),
            object,
            yaml,
        })
    }
    /// Resolve the controller chain from actual UID-checked objects. Unsupported owner
    /// kinds remain factual references, without guessing an endpoint from their names.
    pub async fn owners(&self, target: &Target) -> Result<OwnerResult, Error> {
        let detail = self.detail(target).await?;
        let mut references = Vec::new();
        let mut next = controller(detail.object.metadata());
        let mut seen = std::collections::BTreeSet::new();
        while let Some(owner) = next {
            if references.len() >= 8 || !seen.insert(owner.uid.clone()) {
                return Err(err(
                    ErrorKind::Capacity,
                    "Owner chain exceeded safety limits or contained a cycle.",
                ));
            }
            references.push(owner.clone());
            let _permit = self
                .requests
                .acquire()
                .await
                .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
            next = match (owner.api_version.as_str(), owner.kind.as_str()) {
                ("apps/v1", "ReplicaSet") => {
                    let object = bounded_request(
                        Api::<ReplicaSet>::namespaced(self.client.clone(), &target.namespace)
                            .get(&owner.name),
                    )
                    .await
                    .map_err(api_error)?;
                    ensure_uid(&object.metadata, &owner.uid)?;
                    controller(&object.metadata)
                }
                ("apps/v1", "Deployment") => {
                    let object = bounded_request(
                        Api::<Deployment>::namespaced(self.client.clone(), &target.namespace)
                            .get(&owner.name),
                    )
                    .await
                    .map_err(api_error)?;
                    ensure_uid(&object.metadata, &owner.uid)?;
                    controller(&object.metadata)
                }
                _ => None,
            };
        }
        Ok(OwnerResult {
            stamp: target.stamp.clone(),
            references,
        })
    }
    /// A bounded namespace result, filtered by controller UIDs rather than names
    /// or labels. A continuation is reported, never presented as a complete set.
    pub async fn related_pods(&self, target: &Target) -> Result<RelatedPods, Error> {
        if target.kind != Kind::Deployments {
            return Err(err(
                ErrorKind::Configuration,
                "Related Pod lookup requires a Deployment.",
            ));
        }
        self.detail(target).await?;
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let params = ListParams::default().limit(128);
        let sets = bounded_request(
            Api::<ReplicaSet>::namespaced(self.client.clone(), &target.namespace).list(&params),
        )
        .await
        .map_err(api_error)?;
        let owned: std::collections::BTreeSet<_> = sets
            .items
            .iter()
            .take(128)
            .filter(|set| {
                set.metadata.namespace.as_deref() == Some(target.namespace.as_str())
                    && controller(&set.metadata).is_some_and(|owner| {
                        owner.api_version == "apps/v1"
                            && owner.kind == "Deployment"
                            && owner.uid == target.uid
                    })
            })
            .filter_map(|set| set.metadata.uid.as_deref())
            .collect();
        let pods = bounded_request(
            Api::<Pod>::namespaced(self.client.clone(), &target.namespace).list(&params),
        )
        .await
        .map_err(api_error)?;
        let limited = sets.items.len() > 128
            || pods.items.len() > 128
            || sets
                .metadata
                .continue_
                .as_ref()
                .is_some_and(|s| !s.is_empty())
            || pods
                .metadata
                .continue_
                .as_ref()
                .is_some_and(|s| !s.is_empty());
        let items = pods
            .items
            .into_iter()
            .take(128)
            .filter(|pod| {
                pod.metadata.namespace.as_deref() == Some(target.namespace.as_str())
                    && controller(&pod.metadata).is_some_and(|owner| {
                        owner.api_version == "apps/v1"
                            && owner.kind == "ReplicaSet"
                            && owned.contains(owner.uid.as_str())
                    })
            })
            .collect();
        Ok(RelatedPods {
            stamp: target.stamp.clone(),
            items,
            limited,
        })
    }
    pub async fn events(&self, target: &Target) -> Result<EventResult, Error> {
        self.check_target(target)?;
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let api: Api<Event> = Api::namespaced(self.client.clone(), &target.namespace);
        let selector = format!("involvedObject.uid={}", target.uid);
        let mut token = String::new();
        let mut events = Vec::new();
        let mut bytes = 0;
        let mut pagination = Pagination::default();
        loop {
            let page = bounded_request(
                api.list(
                    &ListParams::default()
                        .fields(&selector)
                        .limit(PAGE_SIZE)
                        .continue_token(&token),
                ),
            )
            .await
            .map_err(|error| operation_error(error, "list", api.resource_url()))?;
            pagination.check_version(page.metadata.resource_version.as_deref())?;
            for event in page.items {
                // Field selectors are a request optimization, not the identity guard.
                if event.involved_object.uid.as_deref() != Some(target.uid.as_str()) {
                    continue;
                }
                bytes += encoded_size(&event)?;
                if bytes > MAX_CACHE_BYTES || events.len() >= MAX_OBJECTS {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Events exceed the retained safety limit. Narrow the investigation.",
                    ));
                }
                events.push(event);
            }
            token = pagination.next(page.metadata.continue_)?;
            if token.is_empty() {
                break;
            }
        }
        Ok(EventResult {
            stamp: target.stamp.clone(),
            events,
        })
    }
    #[cfg(test)]
    pub(crate) fn logs(&self, target: Target, container: String, previous: bool) -> LogStream {
        self.logs_with_window(target, container, previous, LogWindow::Live)
    }
    pub fn logs_with_window(
        &self,
        target: Target,
        container: String,
        previous: bool,
        window: LogWindow,
    ) -> LogStream {
        let (tx, receiver) = mpsc::channel(LOG_QUEUE);
        let conn = self.clone();
        let stamp = target.stamp.clone();
        let task = tokio::spawn(async move {
            let result = match conn.log_streams.clone().try_acquire_owned() {
                Ok(_permit) => {
                    conn.run_logs(&target, &container, previous, &window, &tx)
                        .await
                }
                Err(_) => Err(err(
                    ErrorKind::Capacity,
                    "At most eight log streams may run per connection. Stop another stream first.",
                )),
            };
            let end = match result {
                Ok(()) => LogMessage::End,
                Err(e) => LogMessage::Error(e),
            };
            let _ = tx.send(end).await;
        });
        LogStream {
            stamp,
            receiver,
            task,
        }
    }
    async fn run_logs(
        &self,
        target: &Target,
        container: &str,
        previous: bool,
        window: &LogWindow,
        tx: &mpsc::Sender<LogMessage>,
    ) -> Result<(), Error> {
        let lp = window.params(container, previous)?;
        self.check_target(target)?;
        if target.kind != Kind::Pods {
            return Err(err(ErrorKind::Configuration, "Logs require a Pod target."));
        }
        let api: Api<Pod> = Api::namespaced(self.client.clone(), &target.namespace);
        let pod = {
            let _permit = self
                .requests
                .acquire()
                .await
                .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
            bounded_request(api.get(&target.name))
                .await
                .map_err(|error| operation_error(error, "get", api.resource_url()))?
        };
        ensure_uid(&pod.metadata, &target.uid)?;
        let spec = pod.spec.as_ref().ok_or_else(|| {
            err(
                ErrorKind::NotFound,
                "Pod container information is unavailable.",
            )
        })?;
        if !spec
            .containers
            .iter()
            .chain(spec.init_containers.iter().flatten())
            .any(|c| c.name == container)
            && !spec
                .ephemeral_containers
                .iter()
                .flatten()
                .any(|c| c.name == container)
        {
            return Err(err(
                ErrorKind::NotFound,
                "Choose a container present in this Pod.",
            ));
        }
        let logs: Api<Pod> = Api::namespaced(self.log_client.clone(), &target.namespace);
        let mut reader = bounded_request(logs.log_stream(&target.name, &lp))
            .await
            .map_err(|error| operation_error(error, "read logs", logs.resource_url()))?;
        // The logs endpoint addresses a name, not a UID. Recheck after opening
        // and before publishing even Connected: a replacement during setup
        // must not expose its bytes under the original session identity.
        let current = {
            let _permit = self
                .requests
                .acquire()
                .await
                .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
            bounded_request(api.get(&target.name))
                .await
                .map_err(|error| operation_error(error, "get", api.resource_url()))?
        };
        ensure_uid(&current.metadata, &target.uid)?;
        let _ = tx.send(LogMessage::Connected).await;
        // A finished Pod, or a container that exited and will not run again:
        // a live stream that ends has nothing more to follow. Each told once,
        // from this read or a later check's.
        let mut told = Told::default();
        if let Some(message) = told.next(&current, container) {
            let _ = tx.send(message).await;
        }
        // Fixed-size chunks and a capped line avoid unbounded AsyncBufRead::lines allocations.
        let mut chunk = [0u8; 4096];
        let mut parser = LogParser::default();
        let mut check = tokio::time::interval(Duration::from_secs(2));
        let finite = !matches!(
            window,
            LogWindow::Live | LogWindow::LiveFrom(_) | LogWindow::ResumeFrom(_)
        ) || previous;
        let since = if let LogWindow::Since(value)
        | LogWindow::LiveFrom(value)
        | LogWindow::ResumeFrom(value) = window
        {
            chrono::DateTime::parse_from_rfc3339(value).ok()
        } else {
            None
        };
        let mut remaining = MAX_HISTORY_BYTES;
        let deadline = tokio::time::sleep(Duration::from_secs(30));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _=&mut deadline, if finite=>return Err(err(ErrorKind::Timeout,"History request timed out. Narrow the time selection and try again.")),
                _=tx.closed()=>return Ok(()),
                _=check.tick()=>{
                    let _permit=self.requests.acquire().await.map_err(|_|err(ErrorKind::Cancelled,"Connection closed."))?;
                    let current=bounded_request(api.get(&target.name)).await.map_err(api_error)?;ensure_uid(&current.metadata,&target.uid)?;
                    if let Some(message)=told.next(&current, container) {let _=tx.send(message).await;}
                },
                read=reader.read(&mut chunk)=>{
                    let count=read.map_err(|_|err(ErrorKind::Offline,"Log stream disconnected. Retained history is preserved; reconnect explicitly."))?;
                    if count==0 {if let Some(line)=parser.finish().filter(|line| after_history_start(line, since.as_ref())){let _=tx.send(line).await;}return Ok(());}
                    let accepted = if finite {count.min(remaining)} else {count};
                    for line in parser.push(&chunk[..accepted]).into_iter().filter(|line| after_history_start(line, since.as_ref())) {if tx.send(line).await.is_err(){return Ok(());}}
                    if finite {
                        remaining -= accepted;
                        if remaining == 0 {
                            if let Some(line)=parser.finish().filter(|line| after_history_start(line, since.as_ref())){let _=tx.send(line).await;}
                            let _=tx.send(LogMessage::HistoryLimit).await;
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}
/// What a stream has said about its container running no more. `Exited`
/// and `Finished` latch apart: a container that exited while its Pod ran on
/// still reports the Pod finishing later.
#[derive(Default)]
struct Told {
    exited: bool,
    finished: bool,
}
impl Told {
    /// The message this read of the Pod newly says, if any.
    fn next(&mut self, pod: &Pod, container: &str) -> Option<LogMessage> {
        let message = runs_no_more(pod, container)?;
        let latch = match &message {
            LogMessage::Finished => &mut self.finished,
            // Once finished, an exit says nothing more.
            _ if self.finished => return None,
            _ => &mut self.exited,
        };
        (!std::mem::replace(latch, true)).then_some(message)
    }
}
/// Whether a Pod's container will not run again: `Finished` when the Pod
/// has (Succeeded or Failed), `Exited` when the container terminated and
/// nothing restarts it while the Pod runs on: a completed init container,
/// an ephemeral container, or one whose restart policy is Never (OnFailure
/// after exit 0). A sidecar (an init container that always restarts), a
/// container with restart rules and one still running or waiting may run
/// again.
fn runs_no_more(pod: &Pod, container: &str) -> Option<LogMessage> {
    let status = pod.status.as_ref()?;
    if matches!(status.phase.as_deref(), Some("Succeeded" | "Failed")) {
        return Some(LogMessage::Finished);
    }
    let spec = pod.spec.as_ref()?;
    let exit_code = |statuses: &Option<Vec<k8s_openapi::api::core::v1::ContainerStatus>>| {
        statuses
            .iter()
            .flatten()
            .find(|status| status.name == container)
            .and_then(|status| status.state.as_ref()?.terminated.as_ref())
            .map(|terminated| terminated.exit_code)
    };
    let pod_policy = spec.restart_policy.as_deref().unwrap_or("Always");
    let done = if spec
        .ephemeral_containers
        .iter()
        .flatten()
        .any(|c| c.name == container)
    {
        exit_code(&status.ephemeral_container_statuses).is_some()
    } else if let Some(init) = spec
        .init_containers
        .iter()
        .flatten()
        .find(|c| c.name == container)
    {
        init.restart_policy.as_deref() != Some("Always")
            && exit_code(&status.init_container_statuses)
                .is_some_and(|code| code == 0 || pod_policy == "Never")
    } else if let Some(main) = spec.containers.iter().find(|c| c.name == container) {
        let policy = main.restart_policy.as_deref().unwrap_or(pod_policy);
        main.restart_policy_rules.as_ref().is_none_or(Vec::is_empty)
            && exit_code(&status.container_statuses).is_some_and(|code| match policy {
                "Never" => true,
                "OnFailure" => code == 0,
                _ => false,
            })
    } else {
        false
    };
    done.then_some(LogMessage::Exited)
}
fn after_history_start(
    message: &LogMessage,
    since: Option<&chrono::DateTime<chrono::FixedOffset>>,
) -> bool {
    let (Some(since), LogMessage::Line { text, .. }) = (since, message) else {
        return true;
    };
    text.split_once(' ')
        .and_then(|(stamp, _)| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        .is_none_or(|stamp| stamp >= *since)
}
/// Lists, watch events and error statuses are decoded by kube and retain a
/// finite transport budget. Successful log bodies on the streaming client bypass
/// the cumulative ceiling: their parser and queue are bounded. Exec uses that
/// client's idle-safe socket, verifies the upgrade without collecting a success
/// body, and retains bounded setup and error responses.
fn response_budget<B>(
    response: http::Response<B>,
    log_only: bool,
) -> http::Response<http_body_util::Limited<B>> {
    let limit = if log_only && response.status().is_success() {
        usize::MAX
    } else {
        MAX_RESPONSE_BYTES
    };
    response.map(|body| http_body_util::Limited::new(body, limit))
}
fn configured_client(
    config: Config,
    log_only: bool,
    token: Option<Arc<references::RotatingToken>>,
) -> Result<Client, Error> {
    let layer = tower::util::MapResponseLayer::new(move |response: http::Response<_>| {
        response_budget(response, log_only)
    });
    kube::client::ClientBuilder::try_from(config)
        .map(|builder| {
            let builder = builder
                .with_layer(&tower::util::MapFutureLayer::new(retry::normalize))
                .with_layer(&layer);
            // Long-lived log and exec sockets stream; only ordinary reads compress.
            let builder = builder.with_layer(&tower::util::MapRequestLayer::new(
                move |request: http::Request<kube::client::Body>| {
                    if log_only {
                        request
                    } else {
                        compression::request(request)
                    }
                },
            ));
            if let Some(token) = token {
                builder
                    .with_layer(&tower::buffer::BufferLayer::new(4))
                    .with_layer(&tower::filter::AsyncFilterLayer::new(
                        references::TokenAuth(Some(token)),
                    ))
                    .build()
            } else {
                builder.build()
            }
        })
        .map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Cannot construct the selected TLS/authentication transport.",
            )
        })
}

fn ensure_uid(meta: &ObjectMeta, uid: &str) -> Result<(), Error> {
    if uid.is_empty() || meta.uid.as_deref() != Some(uid) {
        Err(err(
            ErrorKind::Replaced,
            "The resource was deleted or replaced. Open the new UID explicitly; this investigation will not retarget.",
        ))
    } else {
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub stamp: Stamp,
    pub kind: Kind,
    pub namespace: String,
    pub name: String,
    pub uid: String,
}
#[derive(Debug)]
pub struct Detail {
    pub stamp: Stamp,
    pub object: Object,
    pub yaml: String,
}
#[derive(Debug)]
pub struct OwnerResult {
    pub stamp: Stamp,
    pub references: Vec<OwnerReference>,
}
fn controller(meta: &ObjectMeta) -> Option<OwnerReference> {
    meta.owner_references
        .as_ref()?
        .iter()
        .find(|owner| owner.controller == Some(true))
        .cloned()
}
#[derive(Debug)]
pub struct RelatedPods {
    pub stamp: Stamp,
    pub items: Vec<Pod>,
    pub limited: bool,
}
#[derive(Debug)]
pub struct EventResult {
    pub stamp: Stamp,
    pub events: Vec<Event>,
}
#[derive(Debug)]
pub struct NamespaceResult {
    pub stamp: Stamp,
    pub names: Vec<String>,
    pub error: Option<Error>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Loading,
    /// Validated staging progress; Snapshot::objects remains the last complete set.
    Listing {
        received: usize,
        pages: usize,
        completed_scopes: usize,
        total_scopes: usize,
    },
    Ready,
    Stale(Error),
    Degraded(Error),
    Capacity(Error),
}
#[derive(Clone, Debug)]
pub struct Snapshot<T = Object> {
    pub stamp: Stamp,
    pub state: State,
    pub objects: Arc<Vec<T>>,
    pub revision: u64,
}
pub struct Subscription<T = Object> {
    pub receiver: watch::Receiver<Snapshot<T>>,
    task: JoinHandle<()>,
    retained: Arc<Retained>,
    /// Freed when the subscription is dropped, not when its task next runs,
    /// so a caller can replace a dropped subscription at once.
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}
impl<T> Drop for Subscription<T> {
    fn drop(&mut self) {
        self.task.abort();
        self.retained.release();
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum LogMessage {
    Connected,
    Line {
        text: String,
        truncated: bool,
    },
    End,
    HistoryLimit,
    /// The Pod has finished (Succeeded or Failed): its stream will not be
    /// followed again once it ends.
    Finished,
    /// The container exited and will not run again, while its Pod runs on
    /// (see `runs_no_more`): its ended stream is not restarted.
    Exited,
    Error(Error),
}
pub struct LogStream {
    pub stamp: Stamp,
    pub receiver: mpsc::Receiver<LogMessage>,
    task: JoinHandle<()>,
}
impl Drop for LogStream {
    fn drop(&mut self) {
        self.task.abort();
    }
}
#[derive(Default)]
struct LogParser {
    line: Vec<u8>,
    truncated: bool,
}
impl LogParser {
    fn push(&mut self, bytes: &[u8]) -> Vec<LogMessage> {
        let mut output = Vec::new();
        for b in bytes {
            if *b == b'\n' {
                output.push(self.take());
            } else if self.line.len() < MAX_LOG_LINE {
                self.line.push(*b);
            } else {
                self.truncated = true;
            }
        }
        output
    }
    fn take(&mut self) -> LogMessage {
        // Replacement decoding can expand one malformed byte into three UTF-8
        // bytes. Bound the published String too, not just the raw parser input.
        let decoded = String::from_utf8_lossy(&self.line);
        let end = decoded.floor_char_boundary(MAX_LOG_LINE);
        let truncated = std::mem::take(&mut self.truncated) || end < decoded.len();
        // Copy only the bounded prefix, rather than retaining a larger lossy
        // decoding allocation inside every queued message.
        let text = decoded[..end].to_owned();
        self.line.clear();
        LogMessage::Line { text, truncated }
    }
    fn finish(&mut self) -> Option<LogMessage> {
        if self.line.is_empty() && !self.truncated {
            None
        } else {
            Some(self.take())
        }
    }
}
trait Listed:
    Resource<DynamicType = (), Scope = kube::core::NamespaceResourceScope>
    + Clone
    + DeserializeOwned
    + Serialize
    + std::fmt::Debug
    + Send
    + Sync
    + 'static
{
    fn object(self: Arc<Self>) -> Object;
}
impl Listed for Pod {
    fn object(self: Arc<Self>) -> Object {
        Object::Pod(self)
    }
}
impl Listed for Deployment {
    fn object(self: Arc<Self>) -> Object {
        Object::Deployment(self)
    }
}
fn encoded_size(value: &impl Serialize) -> Result<usize, Error> {
    serde_json::to_vec(value).map(|v| v.len()).map_err(|_| {
        err(
            ErrorKind::Capacity,
            "Object cannot be encoded within the cache.",
        )
    })
}
pub trait ListProjection: Clone + Send + Sync + 'static {
    fn from_object(object: Object) -> Self;
}
impl ListProjection for Object {
    fn from_object(object: Object) -> Self {
        object
    }
}
struct CachedObject<T> {
    uid: String,
    bytes: usize,
    value: T,
}
struct Cache<T> {
    objects: BTreeMap<(String, String), CachedObject<T>>,
    bytes: usize,
}
impl<T: ListProjection> Cache<T> {
    fn new() -> Self {
        Self {
            objects: BTreeMap::new(),
            bytes: 0,
        }
    }
    fn upsert<K: Listed>(&mut self, mut object: K) -> Result<(), Error> {
        let meta = object.meta_mut();
        meta.managed_fields = None;
        meta.annotations = None;
        let uid = meta
            .uid
            .as_ref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                err(
                    ErrorKind::Offline,
                    "Server returned a resource without a UID.",
                )
            })?
            .clone();
        let key = (object.namespace().unwrap_or_default(), object.name_any());
        let size = encoded_size(&object)?;
        let before = self.objects.get(&key).map_or(0, |old| old.bytes);
        let bytes = self.bytes - before + size;
        if bytes > MAX_CACHE_BYTES
            || (!self.objects.contains_key(&key) && self.objects.len() >= MAX_OBJECTS)
        {
            return Err(err(
                ErrorKind::Capacity,
                "Resource scope exceeds 10,000 objects or 32 MiB. Choose fewer namespaces; this collection is incomplete.",
            ));
        }
        self.objects.insert(
            key,
            CachedObject {
                uid,
                bytes: size,
                value: T::from_object(Arc::new(object).object()),
            },
        );
        self.bytes = bytes;
        Ok(())
    }
    fn delete<K: Listed>(&mut self, object: &K) {
        let key = (object.namespace().unwrap_or_default(), object.name_any());
        if let Some(entry) = self.objects.get(&key)
            && Some(&entry.uid) == object.meta().uid.as_ref()
        {
            self.bytes -= entry.bytes;
            self.objects.remove(&key);
        }
    }
    fn snapshot(&self) -> Arc<Vec<T>> {
        Arc::new(
            self.objects
                .values()
                .map(|entry| entry.value.clone())
                .collect(),
        )
    }
}
fn publish<T>(
    tx: &watch::Sender<Snapshot<T>>,
    stamp: &Stamp,
    state: State,
    cache: &Arc<Vec<T>>,
    revision: &mut Revision,
) {
    let revision = revision.next(cache.len());
    tx.send_replace(Snapshot {
        stamp: stamp.clone(),
        state,
        objects: cache.clone(),
        revision,
    });
}
async fn run<K: Listed, T: ListProjection>(
    conn: Connection,
    mut namespaces: Vec<String>,
    stamp: Stamp,
    tx: watch::Sender<Snapshot<T>>,
    mut revision: Revision,
) {
    namespaces.sort();
    namespaces.dedup();
    let mut last = tx.borrow().objects.clone();
    if namespaces.iter().any(|ns| !valid_namespace(ns)) {
        publish(
            &tx,
            &stamp,
            State::Degraded(err(
                ErrorKind::Configuration,
                "Enter a valid namespace: lowercase letters, digits and hyphens, at most 63 characters.",
            )),
            &last,
            &mut revision,
        );
        return;
    }
    if namespaces.len() > 32 {
        publish(
            &tx,
            &stamp,
            State::Capacity(err(
                ErrorKind::Capacity,
                "Select at most 32 namespaces per subscription.",
            )),
            &last,
            &mut revision,
        );
        return;
    }
    let apis: Vec<Api<K>> = if namespaces.is_empty() {
        vec![Api::all(conn.client.clone())]
    } else {
        namespaces
            .iter()
            .map(|ns| Api::namespaced(conn.client.clone(), ns))
            .collect()
    };
    let mut attempt = 0u32;
    let mut watch_denied = None;
    loop {
        if tx.is_closed() {
            return;
        }
        let cycle = cycle(
            &conn,
            &apis,
            &stamp,
            &tx,
            &mut last,
            &mut revision,
            &mut watch_denied,
        );
        let result = tokio::select! {_ = tx.closed()=>return,result=cycle=>result};
        let error = match result {
            Ok(()) => {
                // Kubernetes closes finite watches normally. Keep the complete
                // cache visible as refreshing, without fabricating connectivity
                // failure or accumulating error backoff. A bounded cancelable
                // delay also prevents an immediately empty server from spinning.
                attempt = 0;
                publish(&tx, &stamp, State::Loading, &last, &mut revision);
                tokio::select! {_=tx.closed()=>return,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
                continue;
            }
            Err(error) => error,
        };
        if error.kind == ErrorKind::Capacity {
            publish(&tx, &stamp, State::Capacity(error), &last, &mut revision);
            return;
        }
        let forbidden = error.kind == ErrorKind::Forbidden;
        let base = if forbidden {
            Duration::from_secs(15)
        } else {
            Duration::from_secs((1u64 << attempt.min(5)).min(30))
        };
        let guidance = error.retry_after.unwrap_or_default();
        let jitter = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_millis()
            % 250;
        let delay = base.max(guidance) + Duration::from_millis(u64::from(jitter));
        publish(
            &tx,
            &stamp,
            if forbidden {
                State::Degraded(error)
            } else {
                State::Stale(error)
            },
            &last,
            &mut revision,
        );
        attempt = attempt.saturating_add(1);
        tokio::select! {_=tx.closed()=>return,_=tokio::time::sleep(delay)=>{}}
    }
}
// Each stream has its own opaque resource version, even in a multi-namespace list.
type WatchItem<K> = (usize, Option<Result<WatchEvent<K>, kube::Error>>);
async fn cycle<K: Listed, T: ListProjection>(
    conn: &Connection,
    apis: &[Api<K>],
    stamp: &Stamp,
    tx: &watch::Sender<Snapshot<T>>,
    last: &mut Arc<Vec<T>>,
    revision: &mut Revision,
    watch_denied: &mut Option<Error>,
) -> Result<(), Error> {
    let mut cache = Cache::new();
    let mut versions = Vec::new();
    let mut pages = 0;
    // Every list phase, first or after a watch ends, waits for a list slot and
    // keeps its published state meanwhile. Errors and cancellation release it.
    let slot = conn.budget.list_slot().await?;
    for (scope, api) in apis.iter().enumerate() {
        let mut token = String::new();
        let mut version = String::new();
        let mut pagination = Pagination::default();
        loop {
            let page = {
                let _permit = conn
                    .requests
                    .acquire()
                    .await
                    .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
                bounded_request(
                    api.list(
                        &ListParams::default()
                            .limit(PAGE_SIZE)
                            .continue_token(&token),
                    ),
                )
                .await
                .map_err(|error| operation_error(error, "list", api.resource_url()))?
            };
            let page_version = page.metadata.resource_version.unwrap_or_default();
            if page_version.is_empty() || (!version.is_empty() && page_version != version) {
                return Err(err(
                    ErrorKind::Offline,
                    "Paginated list did not retain a consistent resource version. Retrying the complete collection.",
                ));
            }
            version = page_version;
            for object in page.items {
                cache.upsert(object)?;
            }
            token = pagination.next(page.metadata.continue_)?;
            pages += 1;
            if !token.is_empty() || scope + 1 < apis.len() {
                publish(
                    tx,
                    stamp,
                    State::Listing {
                        received: cache.objects.len(),
                        pages,
                        completed_scopes: scope + usize::from(token.is_empty()),
                        total_scopes: apis.len(),
                    },
                    last,
                    revision,
                );
            }
            if token.is_empty() {
                break;
            }
        }
        versions.push(version);
    }
    // Atomic replacement only after every page/scope succeeds. Absent old UIDs disappear.
    *last = cache.snapshot();
    drop(slot);
    if let Some(denied) = watch_denied {
        // Continue complete-list polling, but an authoritative watch denial
        // needs a new explicit scope/connection before we try that permission again.
        return Err(denied.clone());
    }
    publish(tx, stamp, State::Ready, last, revision);
    loop {
        let mut watches: Vec<BoxStream<'static, WatchItem<K>>> = Vec::new();
        let started = tokio::time::Instant::now();
        let watch_deadline = started + WATCH_TIMEOUT;
        for (scope, (api, version)) in apis.iter().zip(&versions).enumerate() {
            let params = WatchParams::default().timeout(25);
            let stream = tokio::time::timeout_at(watch_deadline, api.watch(&params, version))
                .await
                .map_err(|_| err(ErrorKind::Timeout,
                    "Kubernetes watch setup timed out. Rebuilding the complete list; retained data is stale."))?
                .map_err(|error| {
                    let error = operation_error(error, "watch", api.resource_url());
                    if error.kind == ErrorKind::Forbidden {
                        *watch_denied = Some(error.clone());
                    }
                    error
                })?;
            // Resume each scope at its own cursor when a stream expires normally.
            watches.push(
                stream
                    .map(Some)
                    .chain(stream::once(async { None }))
                    .map(move |event| (scope, event))
                    .boxed(),
            );
        }
        let mut watches = stream::select_all(watches);
        let mut dirty = false;
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        // A server/proxy may ignore timeoutSeconds or trickle an incomplete event.
        // Bound the whole watch lifetime, independently of socket read activity.
        let deadline = tokio::time::sleep_until(watch_deadline);
        tokio::pin!(deadline);
        let outcome = loop {
            tokio::select! {
                _=&mut deadline=>break Err(err(ErrorKind::Timeout, "Kubernetes watch timed out without completing its requested lifetime. Rebuilding the complete list; retained data is stale.")),
                _=tx.closed()=>break Ok(()),
                _=interval.tick(),if dirty=>{*last=cache.snapshot();publish(tx,stamp,State::Ready,last,revision);dirty=false;},
                event=watches.next()=>match event {
                    Some((scope, Some(Ok(WatchEvent::Added(object) | WatchEvent::Modified(object))))) => {
                        versions[scope] = object.resource_version().unwrap_or_default();
                        if let Err(error) = cache.upsert(object) { break Err(error); }
                        dirty = true;
                    }
                    Some((scope, Some(Ok(WatchEvent::Deleted(object))))) => {
                        versions[scope] = object.resource_version().unwrap_or_default();
                        cache.delete(&object);
                        dirty = true;
                    }
                    Some((scope, Some(Ok(WatchEvent::Bookmark(bookmark))))) => {
                        versions[scope] = bookmark.metadata.resource_version;
                    }
                    Some((_, Some(Ok(WatchEvent::Error(error))))) => break Err(api_error(kube::Error::Api(error))),
                    Some((_, Some(Err(error)))) => break Err(api_error(error)),
                    Some((_, None)) | None => break Ok(()),
                }
            }
        };
        // Every applied watch event is part of the last consistent known set, even
        // when EOF/error races the coalescing timer. Retain that set for run() to
        // publish as Loading on normal EOF or Stale/Degraded/Capacity on errors;
        // do not mark a set awaiting relist Ready.
        if dirty {
            *last = cache.snapshot();
        }
        if let Err(error) = &outcome
            && error.kind == ErrorKind::Forbidden
        {
            *watch_denied = Some(error.clone());
        }
        // A finite watch that served its requested lifetime can resume from its
        // last applied event or bookmark. Early EOF, missing cursors and errors
        // take the full recovery path, including an expired cursor on reconnect.
        if outcome.is_ok()
            && !tx.is_closed()
            && started.elapsed() >= Duration::from_secs(25)
            && versions.iter().all(|version| !version.is_empty())
        {
            publish(tx, stamp, State::Ready, last, revision);
            continue;
        }
        return outcome;
    }
}

/// Stop a malformed or ever-extending pagination sequence even when pages repeat objects.
#[derive(Default)]
struct Pagination {
    version: Option<String>,
    pages: usize,
    tokens: std::collections::BTreeSet<String>,
}
impl Pagination {
    fn check_version(&mut self, version: Option<&str>) -> Result<(), Error> {
        // A single-page response may omit metadata.resourceVersion. Any
        // continuation must carry one consistent opaque snapshot version.
        if self.pages > 0
            && (version.is_none_or(str::is_empty) || self.version.as_deref() != version)
        {
            return Err(err(
                ErrorKind::Offline,
                "Paginated list changed or omitted its resource version. Retry the complete collection; partial results were discarded.",
            ));
        }
        self.version = version.map(str::to_owned);
        Ok(())
    }
    fn next(&mut self, token: Option<String>) -> Result<String, Error> {
        self.pages += 1;
        let token = token.unwrap_or_default();
        if !token.is_empty()
            && (self.pages >= MAX_PAGES
                || token.len() > 16 * 1024
                || !self.tokens.insert(token.clone()))
        {
            return Err(err(
                ErrorKind::Capacity,
                "Pagination exceeded safety limits or repeated a continuation token. This collection is incomplete; narrow the namespace scope.",
            ));
        }
        Ok(token)
    }
}

#[cfg(test)]
mod tests;

/// At most `max_bytes` of `text`, cut on a character boundary and marked "…".
pub fn ellipsize(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.into();
    }
    let end = text.floor_char_boundary(max_bytes - '…'.len_utf8());
    format!("{}…", &text[..end])
}

fn valid_namespace(namespace: &str) -> bool {
    let bytes = namespace.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod runs_no_more_tests {
    use super::*;
    use serde_json::{Value, json};

    fn pod(spec: Value, status: Value) -> Pod {
        serde_json::from_value(json!({
            "metadata": {"name": "p", "uid": "u"}, "spec": spec, "status": status
        }))
        .unwrap()
    }
    fn exited(code: i32) -> Value {
        json!({"terminated": {"exitCode": code}})
    }
    fn statuses(name: &str, state: Value) -> Value {
        json!([{"name": name, "state": state, "ready": false,
            "restartCount": 0, "image": "i", "imageID": ""}])
    }

    #[test]
    fn finished_pods_and_containers_that_will_not_run_again() {
        let containers = json!([{"name": "app"}, {"name": "proxy"}]);
        let running = json!({"running": {}});
        let decide = |policy: Option<&str>, state: Value| {
            let mut spec = json!({"containers": containers});
            if let Some(policy) = policy {
                spec["restartPolicy"] = policy.into();
            }
            let status = json!({"phase": "Running", "containerStatuses": statuses("app", state)});
            runs_no_more(&pod(spec, status), "app")
        };
        assert_eq!(decide(None, exited(0)), None, "Always restarts it");
        assert_eq!(decide(Some("Never"), exited(1)), Some(LogMessage::Exited));
        assert_eq!(
            decide(Some("OnFailure"), exited(0)),
            Some(LogMessage::Exited)
        );
        assert_eq!(decide(Some("OnFailure"), exited(2)), None);
        assert_eq!(decide(Some("Never"), running.clone()), None);
        let waiting = json!({"waiting": {"reason": "CrashLoopBackOff"}});
        assert_eq!(decide(Some("Always"), waiting), None);
        assert_eq!(decide(Some("Never"), json!({})), None);
        for phase in ["Succeeded", "Failed"] {
            let done = pod(json!({"containers": containers}), json!({"phase": phase}));
            assert_eq!(runs_no_more(&done, "app"), Some(LogMessage::Finished));
        }
        let bare = pod(json!({"containers": containers}), Value::Null);
        assert_eq!(runs_no_more(&bare, "app"), None);

        // Init containers: a completed one is done; a sidecar runs on; a
        // failed one is retried unless the Pod never restarts.
        let init = |policy: Option<&str>, sidecar: bool, state: Value| {
            let mut container = json!({"name": "setup"});
            if sidecar {
                container["restartPolicy"] = "Always".into();
            }
            let mut spec = json!({"containers": containers, "initContainers": [container]});
            if let Some(policy) = policy {
                spec["restartPolicy"] = policy.into();
            }
            let status =
                json!({"phase": "Running", "initContainerStatuses": statuses("setup", state)});
            runs_no_more(&pod(spec, status), "setup")
        };
        assert_eq!(init(None, false, exited(0)), Some(LogMessage::Exited));
        assert_eq!(init(None, true, exited(0)), None, "a sidecar restarts");
        assert_eq!(init(None, false, exited(1)), None);
        assert_eq!(
            init(Some("Never"), false, exited(1)),
            Some(LogMessage::Exited)
        );
        assert_eq!(init(None, false, running.clone()), None);

        // An ephemeral container never restarts.
        let ephemeral = |state: Value| {
            let spec =
                json!({"containers": containers, "ephemeralContainers": [{"name": "debugger"}]});
            let status = json!({"phase": "Running",
                "ephemeralContainerStatuses": statuses("debugger", state)});
            runs_no_more(&pod(spec, status), "debugger")
        };
        assert_eq!(ephemeral(exited(0)), Some(LogMessage::Exited));
        assert_eq!(ephemeral(running), None);
    }

    #[test]
    fn exited_and_finished_are_each_told_once() {
        // A Never container exits while its sibling runs on; later the Pod
        // succeeds. Both are told, each once.
        let spec = json!({"restartPolicy": "Never",
            "containers": [{"name": "app"}, {"name": "proxy"}]});
        let running = pod(
            spec.clone(),
            json!({"phase": "Running", "containerStatuses": statuses("app", exited(0))}),
        );
        let succeeded = pod(
            spec.clone(),
            json!({"phase": "Succeeded", "containerStatuses": statuses("app", exited(0))}),
        );
        let mut told = Told::default();
        assert_eq!(told.next(&running, "app"), Some(LogMessage::Exited));
        assert_eq!(told.next(&running, "app"), None);
        assert_eq!(told.next(&succeeded, "app"), Some(LogMessage::Finished));
        assert_eq!(told.next(&succeeded, "app"), None);
        // Finished first: a later exit says nothing more.
        let mut told = Told::default();
        assert_eq!(told.next(&succeeded, "app"), Some(LogMessage::Finished));
        assert_eq!(told.next(&running, "app"), None);
        // A container still running tells nothing.
        let mut told = Told::default();
        let busy = pod(
            spec,
            json!({"phase": "Running", "containerStatuses": statuses("app", json!({"running": {}}))}),
        );
        assert_eq!(told.next(&busy, "app"), None);
        assert_eq!(told.next(&running, "app"), Some(LogMessage::Exited));
    }
}
