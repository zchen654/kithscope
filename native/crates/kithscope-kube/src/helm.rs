//! Explicit Helm 3 service using a frozen connection via an authenticated loopback proxy.
//! Helm never receives source kubeconfig, exec credentials, or ambient environment.
use super::*;
use base64::Engine as _;
use http_body_util::BodyExt;
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const MAX_HELM_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_CHART: usize = 64 * 1024 * 1024;
/// A Helm executable (60 MiB for Helm 4.3); hashed in pieces, never held whole.
const MAX_EXECUTABLE: usize = 512 * 1024 * 1024;
/// Values a chart offers or an install/upgrade submits.
pub const MAX_VALUES: usize = 1024 * 1024;
const MAX_WORKSPACE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WORKSPACE_ENTRIES: usize = 4096;
const WORKSPACE_POLL: Duration = Duration::from_millis(100);

fn workspace_capacity() -> Error {
    err(
        ErrorKind::Capacity,
        "Helm private files exceed the 64 MiB file,128 MiB process workspace or4096 entry budget. The process was stopped; close the Helm service to release its cache before retrying. Accepted cluster writes still require observation.",
    )
}
/// A sampled disk guard, not an OS pre-write quota. A child can overshoot between
/// samples. Reject observed symlinks/special files; this does not sandbox a
/// concurrently changing trusted executable's filesystem access.
fn workspace_usage(roots: &[PathBuf]) -> Result<u64, Error> {
    let mut pending = roots.to_vec();
    let mut bytes = 0_u64;
    let mut entries = 0_usize;
    while let Some(directory) = pending.pop() {
        let directory = std::fs::read_dir(directory).map_err(|_| workspace_capacity())?;
        for entry in directory {
            let entry = entry.map_err(|_| workspace_capacity())?;
            entries = entries.saturating_add(1);
            if entries > MAX_WORKSPACE_ENTRIES {
                return Err(workspace_capacity());
            }
            // Concurrent Helm atomic renames may remove an entry during a sample.
            let metadata = match std::fs::symlink_metadata(entry.path()) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(workspace_capacity()),
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
                if metadata.len() > MAX_CHART as u64 || bytes > MAX_WORKSPACE_BYTES {
                    return Err(workspace_capacity());
                }
            } else {
                return Err(workspace_capacity());
            }
        }
    }
    Ok(bytes)
}
async fn check_workspaces(roots: Vec<PathBuf>) -> Result<(), Error> {
    file_work(&FILE_LOADS, move || workspace_usage(&roots).map(|_| ())).await
}
async fn monitor_workspaces(roots: Vec<PathBuf>) -> Error {
    loop {
        tokio::time::sleep(WORKSPACE_POLL).await;
        if let Err(error) = check_workspaces(roots.clone()).await {
            return error;
        }
    }
}
struct HelmProcessGroup(Option<u32>);
impl Drop for HelmProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}
#[derive(Clone, Debug)]
pub struct HelmExecutable {
    path: PathBuf,
    sha256: String,
}
impl HelmExecutable {
    /// The UI reviews this exact absolute executable and digest before constructing trust.
    pub async fn trust(path: PathBuf, reviewed_sha256: String) -> Result<Self, Error> {
        if !path.is_absolute() || reviewed_sha256.len() != 64 {
            return Err(err(
                ErrorKind::Configuration,
                "Choose and review an absolute Helm executable and SHA256 digest.",
            ));
        }
        let read = path.clone();
        let digest = file_work(&FILE_LOADS, move || hash_file(&read, MAX_EXECUTABLE)).await?;
        if digest != reviewed_sha256 {
            return Err(err(
                ErrorKind::Conflict,
                "Helm executable changed since review.",
            ));
        }
        Ok(Self {
            path,
            sha256: reviewed_sha256,
        })
    }
    /// The SHA-256 the UI shows for review. Reads the file; never runs it.
    pub async fn digest(path: PathBuf) -> Result<String, Error> {
        if !path.is_absolute() {
            return Err(err(
                ErrorKind::Configuration,
                "Choose an absolute Helm executable.",
            ));
        }
        file_work(&FILE_LOADS, move || hash_file(&path, MAX_EXECUTABLE)).await
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}
/// The SHA-256 of a regular file of at most `max` bytes, read in 64 KiB
/// pieces: a Helm executable is tens of MiB and is checked before every run,
/// so it is never held in memory whole.
fn hash_file(path: &Path, max: usize) -> Result<String, Error> {
    let unavailable = |kind| {
        err(
            kind,
            "Selected Helm/chart file is unavailable, not regular or exceeds its safety limit.",
        )
    };
    let (_, file, metadata) = open_regular_file(path, true).map_err(|e| unavailable(e.kind))?;
    if metadata.len() > max as u64 {
        return Err(unavailable(ErrorKind::Capacity));
    }
    let mut reader = std::io::Read::take(file, max as u64 + 1);
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0usize;
    loop {
        let read = match std::io::Read::read(&mut reader, &mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(unavailable(ErrorKind::Configuration)),
        };
        total += read;
        if total > max {
            return Err(unavailable(ErrorKind::Capacity));
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
/// A registry host as Helm takes it: `host` or `host:port`.
pub fn valid_registry(registry: &str) -> bool {
    !registry.is_empty()
        && registry.len() <= 253
        && !registry.starts_with('-')
        && registry
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
}
/// Helm's reason says the registry wants credentials or refused them: one of
/// Helm's status phrases as a word of its own, outside the quoted references
/// and URLs Helm echoes (a chart or host named `…-401-…` or a local
/// `permission denied` is no refusal).
pub fn registry_denied(message: &str) -> bool {
    const PHRASES: [&str; 6] = [
        "401",
        "403",
        "unauthorized",
        "basic credential not found",
        "requested access to the resource is denied",
        "authentication required",
    ];
    let mut unquoted = String::with_capacity(message.len());
    for part in message.split('"').step_by(2) {
        unquoted.push_str(part);
        unquoted.push(' ');
    }
    let message = unquoted.to_ascii_lowercase();
    let in_name = |c: char| c.is_ascii_alphanumeric() || "-_/@".contains(c);
    PHRASES.iter().any(|phrase| {
        message.match_indices(phrase).any(|(at, _)| {
            let before = message[..at].chars().next_back();
            let mut after = message[at + phrase.len()..].chars();
            let next = after.next();
            !before.is_some_and(|c| in_name(c) || c == '.' || c == ':')
                && !next
                    .is_some_and(|c| in_name(c) || (c == '.' && after.next().is_some_and(in_name)))
        })
    })
}
/// Helm (oras-go) keeps Docker Hub's credentials under this key.
const DOCKER_HUB_KEY: &str = "https://index.docker.io/v1/";
/// The registry a key of Helm's `registry.json` is for, as the app shows it.
fn registry_host(key: &str) -> Option<String> {
    if key == DOCKER_HUB_KEY {
        return Some("docker.io".into());
    }
    let host = key
        .strip_prefix("https://")
        .or_else(|| key.strip_prefix("http://"))
        .unwrap_or(key);
    let host = host.split('/').next()?;
    valid_registry(host).then(|| host.to_ascii_lowercase())
}
/// The name `helm registry logout` deletes `key` by: Helm 3.22.1 deletes
/// the key it is given exactly (case-sensitively), but maps `docker.io` to
/// Docker Hub's key.
fn logout_name(key: &str) -> &str {
    if key == DOCKER_HUB_KEY {
        "docker.io"
    } else {
        key
    }
}
/// The keys of Helm's registry configuration (never their credentials); the
/// bytes read are overwritten.
fn registry_keys(config: &Path) -> Result<Vec<String>, Error> {
    #[derive(serde::Deserialize)]
    struct Config {
        #[serde(default)]
        auths: BTreeMap<String, serde::de::IgnoredAny>,
    }
    if !config.exists() {
        return Ok(Vec::new());
    }
    let (_, mut bytes) = read_regular_bytes(config, 1024 * 1024, true)?;
    let parsed = serde_json::from_slice::<Config>(&bytes);
    bytes.fill(0);
    std::hint::black_box(&bytes);
    let parsed = parsed.map_err(|_| {
        err(
            ErrorKind::Configuration,
            "Private registry configuration is invalid.",
        )
    })?;
    Ok(parsed
        .auths
        .into_keys()
        .filter(|key| {
            key.len() <= 2048 && !key.starts_with('-') && !key.chars().any(char::is_control)
        })
        .take(256)
        .collect())
}
/// `oci://HOST/path` with its host in lower case, as signing in keys it;
/// the path is kept as written.
fn lowercase_oci_host(reference: &str) -> String {
    match reference.strip_prefix("oci://") {
        Some(oci) => {
            let end = oci.find('/').unwrap_or(oci.len());
            format!("oci://{}{}", oci[..end].to_ascii_lowercase(), &oci[end..])
        }
        None => reference.to_owned(),
    }
}
#[cfg(unix)]
fn workspace_root() -> PathBuf {
    std::env::temp_dir().join(format!("kithscope-helm-v1-{}", unsafe { libc::geteuid() }))
}

#[cfg(unix)]
fn private_directory(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    let meta = dir.metadata()?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}

#[cfg(unix)]
fn locked_root(root: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(root) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let dir = private_directory(root)?;
    dir.lock()?;
    Ok(dir)
}

/// A process crash releases its directory lock even when destructors never run.
#[cfg(unix)]
pub fn reclaim_abandoned_workspaces() -> std::io::Result<()> {
    reclaim_in(&workspace_root())
}
#[cfg(unix)]
fn reclaim_in(root: &Path) -> std::io::Result<()> {
    if !root.try_exists()? {
        return Ok(());
    }
    let _root_lock = locked_root(root)?;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|n| n.strip_prefix("session-")) else {
            continue;
        };
        if suffix.len() != 64 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if let Ok(dir) = private_directory(&entry.path())
            && dir.try_lock().is_ok()
        {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

struct Workspace {
    path: PathBuf,
    #[cfg(unix)]
    _lease: std::fs::File,
}
impl Workspace {
    fn new() -> Result<Self, Error> {
        #[cfg(unix)]
        {
            Self::new_in(&workspace_root())
        }
        #[cfg(not(unix))]
        {
            // Other backends keep the per-user temporary-directory lifecycle.
            let path = std::env::temp_dir().join(Self::session_name()?);
            std::fs::create_dir(&path).map_err(|_| {
                err(
                    ErrorKind::Configuration,
                    "Cannot create private Helm workspace.",
                )
            })?;
            Ok(Self { path })
        }
    }
    #[cfg(unix)]
    fn new_in(root: &Path) -> Result<Self, Error> {
        use std::os::unix::fs::DirBuilderExt;
        let failure = |_| {
            err(
                ErrorKind::Configuration,
                "Cannot secure private Helm workspace.",
            )
        };
        let _root_lock = locked_root(root).map_err(failure)?;
        let path = root.join(Self::session_name()?);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(failure)?;
        let lease = private_directory(&path).map_err(failure)?;
        lease.lock().map_err(failure)?;
        Ok(Self {
            path,
            _lease: lease,
        })
    }
    fn session_name() -> Result<String, Error> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Secure randomness is unavailable.",
            )
        })?;
        Ok(format!("session-{:x}", Sha256::digest(bytes)))
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<PathBuf, Error> {
        use std::io::Write;
        let used = workspace_usage(std::slice::from_ref(&self.path))?;
        if data.len() > MAX_CHART || used.saturating_add(data.len() as u64) > MAX_WORKSPACE_BYTES {
            return Err(workspace_capacity());
        }
        let path = self.path.join(name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Cannot create private Helm input file.",
            )
        })?;
        file.write_all(data).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Cannot write private Helm input file.",
            )
        })?;
        Ok(path)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
#[derive(Clone)]
enum Access {
    Inspect,
    Apply(Arc<ReviewedRelease>),
    #[cfg(test)]
    UnreviewedFixture,
}
#[derive(Default)]
struct ProxyRequests {
    storage: BTreeMap<String, review::StorageIdentity>,
    render_verified: bool,
    refused: Option<Error>,
    error: Option<Error>,
    mutation_failed: bool,
    forwarding_closed: bool,
    mutations: std::collections::BTreeSet<[u8; 32]>,
}
impl ProxyRequests {
    fn record(&mut self, error: Error, mutation: bool) {
        // Failed reads may recover inside Helm. Once a real write fails, retain
        // that first cause through child retries and release-status cleanup.
        if !self.mutation_failed {
            self.mutation_failed = mutation;
            self.error = Some(error);
        }
    }
}
struct Proxy {
    requests: Arc<std::sync::Mutex<ProxyRequests>>,
    write_started: Arc<AtomicBool>,
    task: JoinHandle<()>,
    config: PathBuf,
    _workspace: Arc<Workspace>,
}
impl Proxy {
    fn close_forwarding(&self) -> bool {
        let Ok(mut requests) = self.requests.lock() else {
            // A poisoned gate refuses further forwarding; retain uncertainty.
            return true;
        };
        requests.forwarding_closed = true;
        self.write_started.load(Ordering::SeqCst)
    }
}
impl Drop for Proxy {
    fn drop(&mut self) {
        self.close_forwarding();
        self.task.abort();
    }
}
#[path = "helm_review.rs"]
mod review;
use review::{ReviewedRelease, admission_request, inspect_request};

async fn proxy(connection: Connection, access: Access) -> Result<Proxy, Error> {
    let workspace = Arc::new(file_work(&FILE_LOADS, Workspace::new).await?);
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| {
        err(
            ErrorKind::Configuration,
            "Secure randomness is unavailable.",
        )
    })?;
    let token = format!("{:x}", Sha256::digest(random));
    let failure = || {
        err(
            ErrorKind::Tls,
            "Cannot generate private ephemeral Helm proxy TLS identity.",
        )
    };
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|_| failure())?;
    params.distinguished_name.push(
        rcgen::DnType::CommonName,
        "Kithscope ephemeral Helm broker CA",
    );
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    let root_key = rcgen::KeyPair::generate().map_err(|_| failure())?;
    let issuer = rcgen::CertifiedIssuer::self_signed(params, root_key).map_err(|_| failure())?;
    let mut leaf = rcgen::CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()])
        .map_err(|_| failure())?;
    leaf.distinguished_name
        .push(rcgen::DnType::CommonName, "Kithscope ephemeral Helm broker");
    leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let signing_key = rcgen::KeyPair::generate().map_err(|_| failure())?;
    let cert = leaf
        .signed_by(&signing_key, &issuer)
        .map_err(|_| failure())?;
    let generated = rcgen::CertifiedKey { cert, signing_key };
    let ca = base64::engine::general_purpose::STANDARD.encode(issuer.pem().as_bytes());
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(generated.signing_key.serialize_der());
    let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| err(ErrorKind::Tls, "Cannot configure Helm proxy TLS."))?
    .with_no_client_auth()
    .with_single_cert(
        vec![generated.cert.der().clone(), issuer.der().clone()],
        key.into(),
    )
    .map_err(|_| {
        err(
            ErrorKind::Tls,
            "Cannot configure ephemeral Helm proxy certificate.",
        )
    })?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| err(ErrorKind::Offline, "Cannot bind Helm's loopback API proxy."))?;
    let address = listener
        .local_addr()
        .map_err(|_| err(ErrorKind::Offline, "Cannot inspect Helm proxy listener."))?;
    let config=workspace.write("kubeconfig",serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"kithscope","cluster":{"server":format!("https://{address}"),"certificate-authority-data":ca}}],"users":[{"name":"kithscope","user":{"token":token}}],"contexts":[{"name":"kithscope","context":{"cluster":"kithscope","user":"kithscope"}}],"current-context":"kithscope"})).map_err(|_|err(ErrorKind::Configuration,"Cannot encode private Helm connection."))?.as_slice())?;
    let mut state = ProxyRequests::default();
    if let Access::Apply(review) = &access {
        state.storage.clone_from(&review.storage);
    }
    let requests = Arc::new(std::sync::Mutex::new(state));
    let write_started = Arc::new(AtomicBool::new(false));
    let recorded = requests.clone();
    let submitted = write_started.clone();
    let task = tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_)=tasks.join_next(),if !tasks.is_empty()=>{},
                accepted=listener.accept(),if tasks.len()<16=>{let Ok((stream,_))=accepted else{break};let connection=connection.clone();let token=token.clone();let acceptor=acceptor.clone();let recorded=recorded.clone();let submitted=submitted.clone();let access=access.clone();tasks.spawn(async move{
                    let Ok(Ok(stream))=tokio::time::timeout(Duration::from_secs(5),acceptor.accept(stream)).await else{return};
                    let service=service_fn(move|request:http::Request<Incoming>|forward_request(connection.clone(),token.clone(),recorded.clone(),submitted.clone(),access.clone(),request));
                    let _=http1::Builder::new().max_buf_size(64*1024).serve_connection(TokioIo::new(stream),service).await;
                });}
            }
        }
    });
    Ok(Proxy {
        requests,
        write_started,
        task,
        config,
        _workspace: workspace,
    })
}
async fn forward_request(
    connection: Connection,
    token: String,
    recorded: Arc<std::sync::Mutex<ProxyRequests>>,
    submitted: Arc<AtomicBool>,
    access: Access,
    request: http::Request<Incoming>,
) -> Result<http::Response<kube::client::Body>, std::convert::Infallible> {
    let rejected = |status: u16| {
        http::Response::builder().status(status).body(kube::client::Body::from(b"{\"kind\":\"Status\",\"apiVersion\":\"v1\",\"status\":\"Failure\",\"reason\":\"KithscopeProxy\"}".to_vec())).unwrap()
    };
    if request
        .headers()
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(&format!("Bearer {token}"))
    {
        return Ok(rejected(401));
    }
    if request.uri().scheme().is_some()
        || !request.uri().path().starts_with('/')
        || request.headers().contains_key(http::header::UPGRADE)
    {
        return Ok(rejected(400));
    }
    let refuse = |error: Error| {
        if let Ok(mut state) = recorded.lock() {
            state.refused = Some(error);
            state.forwarding_closed = true;
        }
        rejected(403)
    };
    let read = matches!(*request.method(), http::Method::GET | http::Method::HEAD);
    if read || matches!(access, Access::Inspect) {
        if !inspect_request(request.method(), request.uri().path()) {
            return Ok(refuse(err(
                ErrorKind::Forbidden,
                "This Helm command has read-only Kubernetes access.",
            )));
        }
    } else if !matches!(
        *request.method(),
        http::Method::POST | http::Method::PATCH | http::Method::PUT | http::Method::DELETE
    ) {
        return Ok(refuse(err(
            ErrorKind::Forbidden,
            "This Helm command has read-only Kubernetes access.",
        )));
    }
    let (mut parts, body) = request.into_parts();
    // Upstream credentials and impersonation come exclusively from accepted Client layers.
    for header in [
        "authorization",
        "proxy-authorization",
        "host",
        "connection",
        "transfer-encoding",
        "content-length",
        "impersonate-user",
        "impersonate-group",
        "impersonate-uid",
    ] {
        parts.headers.remove(header);
    }
    let extras: Vec<_> = parts
        .headers
        .keys()
        .filter(|h| h.as_str().starts_with("impersonate-extra-"))
        .cloned()
        .collect();
    for header in extras {
        parts.headers.remove(header);
    }
    let read = tokio::time::timeout(
        REQUEST_TIMEOUT,
        http_body_util::Limited::new(body, MAX_RESPONSE_BYTES).collect(),
    )
    .await;
    let Ok(Ok(body)) = read else {
        return Ok(rejected(413));
    };
    let mutation = matches!(
        parts.method,
        http::Method::POST | http::Method::PUT | http::Method::PATCH | http::Method::DELETE
    );
    let dry_run = parts
        .uri
        .query()
        .is_some_and(|q| q.split('&').any(|part| part == "dryRun=All"));
    let mut bytes = body.to_bytes();
    let mut storage_write = None;
    let mut storage_identity = None;
    if mutation && let Access::Apply(review) = &access {
        let path = parts.uri.path();
        if review.storage_update(path) {
            let pin = recorded
                .lock()
                .ok()
                .and_then(|s| s.storage.get(path).cloned());
            let Some(pin) = pin else {
                return Ok(refuse(err(
                    ErrorKind::Conflict,
                    "Helm history changed since review.",
                )));
            };
            match parts.method {
                http::Method::DELETE => {
                    // Helm's ledger deletes use default DeleteOptions, including
                    // when client-go encodes them in protobuf.
                    bytes = serde_json::to_vec(&pin.delete_options()).unwrap().into();
                    parts.headers.insert(
                        http::header::CONTENT_TYPE,
                        http::HeaderValue::from_static("application/json"),
                    );
                }
                http::Method::PUT => {
                    storage_identity = Some(pin);
                }
                _ => {
                    return Ok(refuse(err(
                        ErrorKind::Conflict,
                        "Unexpected Helm history operation.",
                    )));
                }
            }
            storage_write = Some(path.to_owned());
        }
        match review.pin_write(&parts, &bytes) {
            Ok(Some(pinned)) => bytes = pinned.into(),
            Ok(None) => {}
            Err(error) => return Ok(refuse(error)),
        }
    }
    if mutation && !dry_run {
        let mut digest = Sha256::new();
        digest.update(parts.method.as_str().as_bytes());
        digest.update([0]);
        digest.update(parts.uri.to_string().as_bytes());
        digest.update([0]);
        digest.update(&bytes);
        let key: [u8; 32] = digest.finalize().into();
        let Ok(mut requests) = recorded.lock() else {
            return Ok(rejected(503));
        };
        if requests.forwarding_closed {
            return Ok(rejected(503));
        }
        if requests.mutations.contains(&key) {
            // Helm/client-go may retry conflicts or Retry-After responses even
            // though the outer preview is single-use. Never forward an exact
            // repeated write; preserve its first API failure for the caller.
            return Ok(rejected(400));
        }
        if requests.mutations.len() >= MAX_OBJECTS {
            requests.record(err(ErrorKind::Capacity,"Helm command exceeded10000 distinct mutation requests and was stopped. Inspect the original release before another review."),true);
            return Ok(rejected(400));
        }
        requests.mutations.insert(key);
    }
    let Ok(_permit) = connection.requests.acquire().await else {
        return Ok(rejected(503));
    };
    let mut proves_render = false;
    if mutation && let Access::Apply(review) = &access {
        if dry_run {
            return Ok(refuse(err(
                ErrorKind::Validation,
                "Unexpected Helm dry-run parameters during Apply.",
            )));
        }
        let first = review.expects_pending_release
            && !recorded.lock().is_ok_and(|state| state.render_verified);
        if first
            && !(parts.method == http::Method::POST && parts.uri.path() == review.storage_path())
        {
            return Ok(refuse(err(
                ErrorKind::Conflict,
                "Helm attempted a write before its reviewed release could be verified. No write was forwarded.",
            )));
        }
        {
            let checked = match admission_request(&parts, &bytes) {
                Ok(request) => bounded_request(connection.client.request::<Value>(request))
                    .await
                    .map_err(api_error),
                Err(error) => Err(error),
            };
            match checked {
                Err(error) => return Ok(refuse(error)),
                Ok(secret) if first => {
                    if let Err(error) = review.verify_storage(&secret) {
                        return Ok(refuse(error));
                    }
                    storage_write = Some(format!(
                        "{}/{}",
                        review.storage_path(),
                        secret["metadata"]["name"].as_str().unwrap_or_default()
                    ));
                    proves_render = true;
                }
                Ok(admitted) => {
                    if let Some(pin) = &storage_identity {
                        // Ask the API to decode Helm's typed (possibly protobuf)
                        // Secret, then admit the exact version-guarded JSON PUT.
                        let pinned = match pin.pin_update(parts.uri.path(), admitted.clone()) {
                            Ok(value) => value,
                            Err(error) => return Ok(refuse(error)),
                        };
                        bytes = serde_json::to_vec(&pinned).unwrap().into();
                        parts.headers.insert(
                            http::header::CONTENT_TYPE,
                            http::HeaderValue::from_static("application/json"),
                        );
                        let req = match admission_request(&parts, &bytes) {
                            Ok(req) => req,
                            Err(error) => return Ok(refuse(error)),
                        };
                        match bounded_request(connection.client.request::<Value>(req)).await {
                            Ok(second) if review::same_admission(&admitted, &second) => {}
                            Ok(_) => {
                                return Ok(refuse(err(
                                    ErrorKind::Conflict,
                                    "Helm history admission changed.",
                                )));
                            }
                            Err(error) => return Ok(refuse(api_error(error))),
                        }
                    }
                    if let Err(error) = review.check_write(&parts, &admitted) {
                        return Ok(refuse(error));
                    }
                }
            }
        }
    }
    let deleting = parts.method == http::Method::DELETE;
    if storage_write.is_some() {
        parts.headers.insert(
            http::header::ACCEPT,
            http::HeaderValue::from_static("application/json"),
        );
        parts.headers.remove(http::header::ACCEPT_ENCODING);
    }
    let request = http::Request::from_parts(parts, kube::client::Body::from(bytes));
    {
        let Ok(requests) = recorded.lock() else {
            return Ok(rejected(503));
        };
        if requests.forwarding_closed {
            return Ok(rejected(503));
        }
        if mutation && !dry_run {
            // Serialize this possible submission with the final observation.
            // Queued handlers cannot begin forwarding after that gate closes.
            submitted.store(true, Ordering::SeqCst);
        }
    }
    match bounded_request(connection.client.send(request)).await {
        Ok(response) => {
            let response =
                if let Some(path) = storage_write.filter(|_| response.status().is_success()) {
                    let (parts, body) = response.into_parts();
                    let read = tokio::time::timeout(
                        REQUEST_TIMEOUT,
                        http_body_util::Limited::new(body, MAX_RESPONSE_BYTES).collect(),
                    )
                    .await;
                    let Ok(Ok(body)) = read else {
                        return Ok(refuse(err(
                            ErrorKind::Offline,
                            "Helm history write outcome is unknown.",
                        )));
                    };
                    let bytes = body.to_bytes();
                    let identity = if deleting {
                        None
                    } else {
                        let value = serde_json::from_slice::<Value>(&bytes).ok();
                        let pin = value
                            .as_ref()
                            .and_then(|v| review::StorageIdentity::read(&v["metadata"]).ok());
                        let Some(pin) = pin else {
                            return Ok(refuse(err(
                                ErrorKind::Offline,
                                "Helm history write returned no identity.",
                            )));
                        };
                        Some(pin)
                    };
                    if let Ok(mut state) = recorded.lock() {
                        if let Some(pin) = identity {
                            state.storage.insert(path, pin);
                        } else {
                            state.storage.remove(&path);
                        }
                    }
                    http::Response::from_parts(parts, kube::client::Body::from(bytes))
                } else {
                    response
                };
            if proves_render
                && response.status().is_success()
                && let Ok(mut state) = recorded.lock()
            {
                state.render_verified = true;
            }
            let failure = match response.status().as_u16() {
                401 => Some(err(
                    ErrorKind::Authentication,
                    "Kubernetes rejected Helm's original accepted connection credentials. Renew explicitly, reconnect and prepare a new review.",
                )),
                403 => Some(err(
                    ErrorKind::Forbidden,
                    "Kubernetes RBAC denied a Helm request on the selected connection and namespace.",
                )),
                409 => Some(err(
                    ErrorKind::Conflict,
                    "Kubernetes reported a Helm resource or release conflict. Inspect the original release and prepare a fresh review.",
                )),
                400 | 422 => Some(err(
                    ErrorKind::Validation,
                    "Kubernetes rejected a Helm resource request during validation.",
                )),
                429 => Some(err(
                    ErrorKind::RateLimited,
                    "Kubernetes rate limited Helm. Respect retry guidance and inspect the release before another explicit attempt.",
                )),
                408 | 500..=599 if mutation && !dry_run => Some(err(
                    ErrorKind::Offline,
                    "Kubernetes returned an uncertain Helm write/transport response. Observe the original release before preparing another operation.",
                )),
                _ => None,
            };
            if let Some(error) = failure
                && let Ok(mut recorded) = recorded.lock()
            {
                recorded.record(error, mutation && !dry_run);
            }
            Ok(response)
        }
        Err(error) => {
            if let Ok(mut recorded) = recorded.lock() {
                recorded.record(api_error(error), mutation && !dry_run);
            }
            Ok(rejected(502))
        }
    }
}
#[derive(Clone)]
pub struct HelmService {
    inner: Arc<HelmInner>,
}
struct HelmInner {
    connection: Connection,
    executable: HelmExecutable,
    workspace: Arc<Workspace>,
    slots: Arc<Semaphore>,
    retained: Arc<AtomicUsize>,
    /// Helm's major version (3 or 4); 4 takes `--dry-run` with a value.
    major: std::sync::atomic::AtomicU8,
    configuration: tokio::sync::Mutex<()>,
    registry_cas: std::sync::Mutex<BTreeMap<String, PathBuf>>,
}
impl HelmService {
    pub async fn new(connection: Connection, executable: HelmExecutable) -> Result<Self, Error> {
        let workspace = Arc::new(file_work(&FILE_LOADS, Workspace::new).await?);
        let mut temporary = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            temporary.mode(0o700);
        }
        temporary.create(workspace.path.join("tmp")).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Cannot create private Helm temporary directory.",
            )
        })?;
        let service = Self {
            inner: Arc::new(HelmInner {
                connection,
                executable,
                workspace,
                slots: Arc::new(Semaphore::new(2)),
                retained: Arc::new(AtomicUsize::new(0)),
                major: std::sync::atomic::AtomicU8::new(3),
                configuration: tokio::sync::Mutex::new(()),
                registry_cas: std::sync::Mutex::new(BTreeMap::new()),
            }),
        };
        let version = service
            .run(vec!["version".into(), "--short".into()], None, None)
            .await?;
        let major = match version.trim_start() {
            v if v.starts_with("v3.") => 3,
            v if v.starts_with("v4.") => 4,
            _ => {
                return Err(err(
                    ErrorKind::Configuration,
                    "This service requires an explicitly selected Helm 3 or 4 executable.",
                ));
            }
        };
        service.inner.major.store(major, Ordering::Relaxed);
        Ok(service)
    }
    pub fn stamp(&self, generation: u64) -> Stamp {
        self.inner.connection.stamp(generation)
    }
    /// `list` in every status: Helm 3 needs `--all`; Helm 4 lists every status
    /// by default and has no `--all`.
    fn list_args(&self) -> Vec<String> {
        let mut args = vec!["list".into()];
        if self.inner.major.load(Ordering::Relaxed) < 4 {
            args.push("--all".into());
        }
        args
    }
    pub async fn list(&self, namespace: Option<&str>) -> Result<Value, Error> {
        if namespace.is_some_and(|ns| !valid_namespace(ns)) {
            return Err(err(ErrorKind::Validation, "Invalid Helm namespace."));
        }
        let mut collected = Vec::new();
        let mut retained_bytes = 0;
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..MAX_PAGES {
            let mut args = self.list_args();
            args.extend([
                "--max".into(),
                "250".into(),
                "--offset".into(),
                collected.len().to_string(),
                "--output".into(),
                "json".into(),
            ]);
            if namespace.is_none() {
                args.push("--all-namespaces".into());
            }
            let page = self.json(args, namespace).await?;
            let rows = page
                .as_array()
                .ok_or_else(|| err(ErrorKind::Offline, "Invalid Helm release collection."))?;
            for row in rows {
                let key = (
                    row["namespace"].as_str().unwrap_or_default().to_string(),
                    row["name"].as_str().unwrap_or_default().to_string(),
                );
                if !seen.insert(key) {
                    return Err(err(
                        ErrorKind::Conflict,
                        "Helm releases changed while paginating; refresh explicitly.",
                    ));
                }
                if collected.len() >= MAX_OBJECTS {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Helm release collection exceeds 10000 releases; narrow the namespace.",
                    ));
                }
                retained_bytes += encoded_size(row)?;
                if retained_bytes > MAX_CACHE_BYTES {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Helm release collection exceeds 32 MiB; narrow the namespace.",
                    ));
                }
                collected.push(row.clone());
            }
            if rows.len() < 250 {
                return Ok(Value::Array(collected));
            }
        }
        Err(err(
            ErrorKind::Capacity,
            "Helm release pagination exceeded its bound; narrow the namespace.",
        ))
    }
    pub async fn details(&self, namespace: &str, name: &str) -> Result<Value, Error> {
        self.read_release("status", namespace, name, &["--output", "json"])
            .await
    }
    pub async fn history(&self, namespace: &str, name: &str) -> Result<Value, Error> {
        let result = self
            .read_release(
                "history",
                namespace,
                name,
                &["--max", "257", "--output", "json"],
            )
            .await?;
        if result.as_array().is_some_and(|rows| rows.len() >= 257) {
            return Err(err(
                ErrorKind::Capacity,
                "Release history exceeds 256 revisions; this result is incomplete.",
            ));
        }
        Ok(result)
    }
    pub async fn values(
        &self,
        namespace: &str,
        name: &str,
        revision: Option<u32>,
    ) -> Result<String, Error> {
        self.get_release("values", namespace, name, revision).await
    }
    /// Computed values: the chart's defaults merged with the user's.
    pub async fn all_values(&self, namespace: &str, name: &str) -> Result<String, Error> {
        validate_release(namespace, name)?;
        self.run(
            vec!["get".into(), "values".into(), name.into(), "--all".into()],
            Some(namespace),
            None,
        )
        .await
    }
    pub async fn manifests(
        &self,
        namespace: &str,
        name: &str,
        revision: Option<u32>,
    ) -> Result<String, Error> {
        self.get_release("manifest", namespace, name, revision)
            .await
    }
    async fn revision_manifest(
        &self,
        namespace: &str,
        name: &str,
        revision: Option<u32>,
    ) -> Result<Value, Error> {
        let manifest = self.manifests(namespace, name, revision).await?;
        let hooks = self.get_release("hooks", namespace, name, revision).await?;
        Ok(json!({"manifest":manifest,"hooks":[{"manifest":hooks}]}))
    }

    /// Only the structurally masked document crosses into the inspector.
    pub async fn masked_manifest(&self, namespace: &str, name: &str) -> Result<String, Error> {
        let raw = self.manifests(namespace, name, None).await?;
        review::masked_manifest(&raw)
    }
    async fn get_release(
        &self,
        kind: &str,
        namespace: &str,
        name: &str,
        revision: Option<u32>,
    ) -> Result<String, Error> {
        validate_release(namespace, name)?;
        let mut args = vec!["get".into(), kind.into(), name.into()];
        if let Some(revision) = revision {
            if revision == 0 {
                return Err(err(
                    ErrorKind::Validation,
                    "Choose an explicit positive release revision.",
                ));
            }
            args.extend(["--revision".into(), revision.to_string()]);
        }
        self.run(args, Some(namespace), None).await
    }
    async fn read_release(
        &self,
        kind: &str,
        namespace: &str,
        name: &str,
        extra: &[&str],
    ) -> Result<Value, Error> {
        validate_release(namespace, name)?;
        let mut args = vec![kind.into(), name.into()];
        args.extend(extra.iter().map(|s| s.to_string()));
        self.json(args, Some(namespace)).await
    }
    async fn json(&self, args: Vec<String>, namespace: Option<&str>) -> Result<Value, Error> {
        let output = self.run(args, namespace, None).await?;
        serde_json::from_str(&output).map_err(|_| {
            err(
                ErrorKind::Offline,
                "Helm returned invalid structured output.",
            )
        })
    }
    async fn run(
        &self,
        args: Vec<String>,
        namespace: Option<&str>,
        stdin: Option<&[u8]>,
    ) -> Result<String, Error> {
        self.run_with_download(args, namespace, stdin, None, Access::Inspect)
            .await
    }
    async fn run_with_download(
        &self,
        mut args: Vec<String>,
        namespace: Option<&str>,
        stdin: Option<&[u8]>,
        download: Option<&Workspace>,
        access: Access,
    ) -> Result<String, Error> {
        let _permit = self
            .inner
            .slots
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Helm service closed."))?;
        let executable = self.inner.executable.clone();
        let image = file_work(&FILE_LOADS, move || {
            crate::verified_executable::VerifiedExecutable::stage(
                &executable.path,
                &executable.sha256,
                MAX_EXECUTABLE as u64,
                ErrorKind::Conflict,
            )
        })
        .await?;
        let proxy = proxy(self.inner.connection.clone(), access).await?;
        let mut roots = vec![
            self.inner.workspace.path.clone(),
            proxy._workspace.path.clone(),
        ];
        if let Some(download) = download {
            roots.push(download.path.clone());
        }
        check_workspaces(roots.clone()).await?;
        args.extend([
            "--kubeconfig".into(),
            proxy.config.to_string_lossy().into_owned(),
            "--kube-context".into(),
            "kithscope".into(),
            "--repository-config".into(),
            self.inner
                .workspace
                .path
                .join("repositories.yaml")
                .to_string_lossy()
                .into_owned(),
            "--repository-cache".into(),
            self.inner
                .workspace
                .path
                .join("repository")
                .to_string_lossy()
                .into_owned(),
            "--registry-config".into(),
            self.inner
                .workspace
                .path
                .join("registry.json")
                .to_string_lossy()
                .into_owned(),
        ]);
        if let Some(namespace) = namespace {
            if !valid_namespace(namespace) {
                return Err(err(ErrorKind::Validation, "Invalid Helm namespace."));
            }
            args.extend(["--namespace".into(), namespace.into()]);
        }
        let mut command = tokio::process::Command::new(&image.path);
        command
            .env_clear()
            .env("HOME", &self.inner.workspace.path)
            .env("TMPDIR", self.inner.workspace.path.join("tmp"))
            .env("TMP", self.inner.workspace.path.join("tmp"))
            .env("TEMP", self.inner.workspace.path.join("tmp"))
            .env("HELM_CONFIG_HOME", &self.inner.workspace.path)
            .env("HELM_CACHE_HOME", &self.inner.workspace.path)
            .env("HELM_DATA_HOME", &self.inner.workspace.path)
            .env(
                "HELM_PLUGINS",
                self.inner.workspace.path.join("plugins-disabled"),
            )
            .env("HELM_DRIVER", "secret")
            .args(&args)
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Cannot start the explicitly trusted Helm executable.",
            )
        })?;
        let group = HelmProcessGroup(child.id());
        let output = child.stdout.take().unwrap();
        let errors = child.stderr.take().unwrap();
        let mut input = child.stdin.take();
        let io = async {
            let read = async {
                let mut bytes = Vec::new();
                output
                    .take(MAX_HELM_OUTPUT as u64 + 1)
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|_| err(ErrorKind::Offline, "Helm output disconnected."))?;
                if bytes.len() > MAX_HELM_OUTPUT {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Helm output exceeds 8 MiB; narrow the request.",
                    ));
                }
                Ok::<_, Error>(bytes)
            };
            let error_read = async {
                let mut bytes = Vec::new();
                errors
                    .take(64 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|_| err(ErrorKind::Offline, "Helm diagnostics disconnected."))?;
                if bytes.len() > 64 * 1024 {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Helm diagnostics exceed their bound.",
                    ));
                }
                Ok::<_, Error>(bytes)
            };
            let write = async {
                if let (Some(mut writer), Some(bytes)) = (input.take(), stdin) {
                    writer.write_all(bytes).await.map_err(|_| {
                        err(ErrorKind::Offline, "Helm credential input disconnected.")
                    })?;
                    writer
                        .shutdown()
                        .await
                        .map_err(|_| err(ErrorKind::Offline, "Helm input shutdown failed."))?;
                }
                Ok::<_, Error>(())
            };
            let (bytes, diagnostics, ()) = tokio::try_join!(read, error_read, write)?;
            let status = child
                .wait()
                .await
                .map_err(|_| err(ErrorKind::Offline, "Helm process could not be reaped."))?;
            if !status.success() {
                #[cfg(test)]
                eprintln!(
                    "Task-owned Helm fixture failure: {}",
                    String::from_utf8_lossy(&diagnostics)
                );
                // Helm's own first error line says what failed (a list, a
                // chart, a flag); plain and bounded.
                let reason: String = String::from_utf8_lossy(&diagnostics)
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(300)
                    .collect();
                let error=proxy.requests.lock().ok().and_then(|mut requests|requests.error.take()).unwrap_or_else(||err(ErrorKind::Offline,&if reason.is_empty(){"Helm failed. Check chart validation, repository/registry access and the explicitly selected executable.".to_owned()}else{format!("Helm failed: {reason}")}));
                return Err(error);
            }
            String::from_utf8(bytes)
                .map_err(|_| err(ErrorKind::Offline, "Helm returned non-UTF8 output."))
        };
        let result = {
            tokio::pin!(io);
            tokio::select! {
                result = tokio::time::timeout(Duration::from_secs(180), &mut io) => result.map_err(|_|err(ErrorKind::Timeout,"Helm timed out and was stopped.")).and_then(|result|result),
                error = monitor_workspaces(roots.clone()) => Err(error),
            }
        };
        if result.is_err() {
            drop(group);
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        }
        // Short-lived commands can finish between samples; reject oversized cache
        // or downloaded packages before publishing success or importing artifacts.
        let result = match result {
            Ok(text) => check_workspaces(roots).await.map(|()| text),
            Err(error) => Err(error),
        };
        let possible_write = proxy.close_forwarding();
        let refusal = proxy
            .requests
            .lock()
            .ok()
            .and_then(|state| state.refused.clone());
        refusal.map_or(result, Err).map_err(|mut error| {
            if possible_write {
                error.message.push_str(" The operation may already have changed the cluster. Inspect the original release history before another explicit attempt.");
            }
            error
        })
    }
    /// Import/freeze a local packaged chart. Directory charts must be packaged explicitly first.
    pub async fn import_chart(&self, path: PathBuf) -> Result<ChartArtifact, Error> {
        let retained = self.inner.retained.clone();
        file_work(&FILE_LOADS, move || {
            let (_, data) = read_regular_bytes(&path, MAX_CHART, true)?;
            let retention = Arc::new(Retention::reserve(retained, data.len())?);
            let workspace = Arc::new(Workspace::new()?);
            let sha256 = format!("{:x}", Sha256::digest(&data));
            let path = workspace.write("chart.tgz", &data)?;
            Ok(ChartArtifact {
                path,
                sha256,
                _workspace: workspace,
                _retention: retention,
            })
        })
        .await
    }
    pub async fn search_charts(&self, query: &str) -> Result<Value, Error> {
        if query.len() > 1024 {
            return Err(err(ErrorKind::Validation, "Chart query exceeds its bound."));
        }
        self.json(
            vec![
                "search".into(),
                "repo".into(),
                query.into(),
                "--versions".into(),
                "--output".into(),
                "json".into(),
            ],
            None,
        )
        .await
    }
    pub async fn repositories(&self) -> Result<Value, Error> {
        self.json(
            vec![
                "repo".into(),
                "list".into(),
                "--output".into(),
                "json".into(),
            ],
            None,
        )
        .await
    }
    pub async fn add_repository(&self, name: &str, url: &str) -> Result<(), Error> {
        self.add_repository_with_credentials(name, url, None, None, None)
            .await
    }
    pub async fn add_repository_with_credentials(
        &self,
        name: &str,
        url: &str,
        username: Option<String>,
        password: Option<String>,
        ca_pem: Option<Vec<u8>>,
    ) -> Result<(), Error> {
        if !valid_namespace(name)
            || username
                .as_ref()
                .is_some_and(|s| s.len() > 1024 || s.contains('\0'))
            || password
                .as_ref()
                .is_some_and(|s| s.len() > 64 * 1024 || s.contains('\0'))
            || username.is_some() != password.is_some()
        {
            return Err(err(
                ErrorKind::Validation,
                "Invalid repository name or explicit repository credentials.",
            ));
        }
        let url = reqwest::Url::parse(url)
            .map_err(|_| err(ErrorKind::Validation, "Invalid chart repository URL."))?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(err(
                ErrorKind::Validation,
                "Chart repository requires verified HTTPS without URL credentials, query or fragment.",
            ));
        }
        if let Some(ca) = &ca_pem
            && (ca.len() > 1024 * 1024 || reqwest::Certificate::from_pem(ca).is_err())
        {
            return Err(err(
                ErrorKind::Validation,
                "Invalid bounded chart repository CA certificate.",
            ));
        }
        let _lock = self.inner.configuration.lock().await;
        let workspace = self.inner.workspace.clone();
        let name_owned = name.to_string();
        file_work(&FILE_LOADS,move||{
            let config_path=workspace.path.join("repositories.yaml");let mut config=if config_path.exists(){let (_,bytes)=read_regular_bytes(&config_path,1024*1024,true)?;serde_saphyr::from_slice::<Value>(&bytes).map_err(|_|err(ErrorKind::Configuration,"Private repository configuration is invalid."))?}else{json!({"apiVersion":"v1","generated":chrono::Utc::now().to_rfc3339(),"repositories":[]})};
            let entries=config["repositories"].as_array_mut().ok_or_else(||err(ErrorKind::Configuration,"Private repository configuration has no repository list."))?;
            entries.retain(|entry|entry["name"].as_str()!=Some(&name_owned));if entries.len()>=256{return Err(err(ErrorKind::Capacity,"At most256 chart repositories may be retained."));}
            let mut entry=json!({"name":name_owned,"url":url.to_string(),"insecure_skip_tls_verify":false,"pass_credentials_all":false});
            if let (Some(username),Some(password))=(username,password){entry["username"]=username.into();entry["password"]=password.into();}
            if let Some(ca)=ca_pem{let file=format!("repository-ca-{:x}.pem",Sha256::digest(&ca));let path=workspace.path.join(&file);if !path.exists(){workspace.write(&file,&ca)?;}entry["caFile"]=path.to_string_lossy().into_owned().into();}
            entries.push(entry);let bytes=serde_saphyr::to_string(&config).map_err(|_|err(ErrorKind::Configuration,"Cannot encode private repository configuration."))?;if bytes.len()>1024*1024{return Err(err(ErrorKind::Capacity,"Repository configuration exceeds1 MiB."));}
            let mut random=[0;16];getrandom::fill(&mut random).map_err(|_|err(ErrorKind::Configuration,"Secure randomness is unavailable."))?;let temporary=workspace.write(&format!("repositories-{:x}.tmp",Sha256::digest(random)),bytes.as_bytes())?;std::fs::rename(temporary,config_path).map_err(|_|err(ErrorKind::Configuration,"Cannot atomically replace private repository configuration."))?;Ok(())
        }).await?;
        self.run(
            vec![
                "repo".into(),
                "update".into(),
                name.into(),
                "--fail-on-repo-update-fail".into(),
            ],
            None,
            None,
        )
        .await
        .map(|_| ())
    }
    pub async fn update_repositories(&self) -> Result<(), Error> {
        let _lock = self.inner.configuration.lock().await;
        self.run(
            vec![
                "repo".into(),
                "update".into(),
                "--fail-on-repo-update-fail".into(),
            ],
            None,
            None,
        )
        .await
        .map(|_| ())
    }
    pub async fn remove_repository(&self, name: &str) -> Result<(), Error> {
        let _lock = self.inner.configuration.lock().await;
        if !valid_namespace(name) {
            return Err(err(ErrorKind::Validation, "Invalid Helm repository name."));
        }
        self.run(
            vec!["repo".into(), "remove".into(), name.into()],
            None,
            None,
        )
        .await
        .map(|_| ())
    }
    #[cfg(test)]
    pub(crate) async fn registry_login(
        &self,
        registry: &str,
        username: &str,
        password: &str,
    ) -> Result<(), Error> {
        self.registry_login_with_ca(registry, username, password, None)
            .await
    }
    pub async fn registry_login_with_ca(
        &self,
        registry: &str,
        username: &str,
        password: &str,
        ca_pem: Option<Vec<u8>>,
    ) -> Result<(), Error> {
        // Pulls name the host in lower case; sign in under the same key.
        let registry = &registry.to_ascii_lowercase();
        if !valid_registry(registry)
            || username.len() > 1024
            || password.len() > 64 * 1024
            || username.contains('\0')
            || password.contains('\0')
        {
            return Err(err(
                ErrorKind::Validation,
                "Invalid explicit registry credentials.",
            ));
        }
        let _lock = self.inner.configuration.lock().await;
        let mut ca_file = None;
        if let Some(ca) = ca_pem {
            if ca.len() > 1024 * 1024 || reqwest::Certificate::from_pem(&ca).is_err() {
                return Err(err(
                    ErrorKind::Validation,
                    "Invalid registry CA certificate.",
                ));
            }
            let workspace = self.inner.workspace.clone();
            ca_file = Some(
                file_work(&FILE_LOADS, move || {
                    let filename = format!("registry-ca-{:x}.pem", Sha256::digest(&ca));
                    let path = workspace.path.join(&filename);
                    if !path.exists() {
                        workspace.write(&filename, &ca)?;
                    }
                    Ok(path)
                })
                .await?,
            );
        }
        if self
            .inner
            .registry_cas
            .lock()
            .map_err(|_| {
                err(
                    ErrorKind::Cancelled,
                    "Registry configuration is unavailable.",
                )
            })?
            .len()
            >= 256
        {
            return Err(err(
                ErrorKind::Capacity,
                "At most256 explicit registry CA configurations may be retained.",
            ));
        }
        let mut args = vec![
            "registry".into(),
            "login".into(),
            registry.into(),
            "--username".into(),
            username.into(),
            "--password-stdin".into(),
        ];
        if let Some(path) = &ca_file {
            args.extend(["--ca-file".into(), path.to_string_lossy().into_owned()]);
        }
        self.run(args, None, Some(password.as_bytes())).await?;
        // Helm writes the credential file itself; keep it owner-only.
        let config = self.registry_config();
        file_work(&FILE_LOADS, move || {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(metadata) = std::fs::symlink_metadata(&config)
                    && metadata.is_file()
                    && metadata.permissions().mode() & 0o077 != 0
                {
                    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600))
                        .map_err(|_| {
                            err(
                                ErrorKind::Configuration,
                                "Cannot restrict the private registry configuration.",
                            )
                        })?;
                }
            }
            Ok(())
        })
        .await?;
        if let Some(path) = ca_file {
            self.inner
                .registry_cas
                .lock()
                .map_err(|_| {
                    err(
                        ErrorKind::Cancelled,
                        "Registry configuration is unavailable.",
                    )
                })?
                .insert(registry.to_ascii_lowercase(), path);
        }
        Ok(())
    }
    /// Signs out of `registry` as `registries()` names it: every key of
    /// Helm's configuration for that host, by the name Helm deletes it by.
    pub async fn registry_logout(&self, registry: &str) -> Result<(), Error> {
        if !valid_registry(registry) {
            return Err(err(
                ErrorKind::Validation,
                "Invalid explicit registry host.",
            ));
        }
        let host = registry.to_ascii_lowercase();
        let _lock = self.inner.configuration.lock().await;
        let config = self.registry_config();
        let keys = file_work(&FILE_LOADS, move || registry_keys(&config)).await?;
        let mut names: Vec<String> = keys
            .iter()
            .filter(|key| registry_host(key).as_deref() == Some(host.as_str()))
            .map(|key| logout_name(key).to_owned())
            .collect();
        names.sort();
        names.dedup();
        if names.is_empty() {
            names.push(registry.to_owned());
        }
        for name in names {
            self.run(vec!["registry".into(), "logout".into(), name], None, None)
                .await?;
        }
        self.inner
            .registry_cas
            .lock()
            .map_err(|_| {
                err(
                    ErrorKind::Cancelled,
                    "Registry configuration is unavailable.",
                )
            })?
            .remove(&registry.to_ascii_lowercase());
        Ok(())
    }
    /// Helm's registry credentials for this workspace.
    fn registry_config(&self) -> PathBuf {
        self.inner.workspace.path.join("registry.json")
    }
    /// Registries this workspace is signed in to: host names from Helm's
    /// registry configuration (Docker Hub's key as `docker.io`), never their
    /// credentials.
    pub async fn registries(&self) -> Result<Vec<String>, Error> {
        let _lock = self.inner.configuration.lock().await;
        let config = self.registry_config();
        file_work(&FILE_LOADS, move || {
            let mut hosts: Vec<String> = registry_keys(&config)?
                .iter()
                .filter_map(|key| registry_host(key))
                .collect();
            hosts.sort();
            hosts.dedup();
            Ok(hosts)
        })
        .await
    }
    pub async fn pull_chart(&self, reference: &str, version: &str) -> Result<ChartArtifact, Error> {
        if reference.is_empty()
            || reference.len() > 2048
            || reference.starts_with('-')
            || version.is_empty()
            || version.len() > 256
            || reference.contains('\0')
            || version.contains('\0')
            || reference.contains('@')
        {
            return Err(err(
                ErrorKind::Validation,
                "Choose an explicit chart repository/OCI reference and version.",
            ));
        }
        if reference.contains("://") && !reference.starts_with("oci://") {
            return Err(err(
                ErrorKind::Validation,
                "Chart pulls use configured HTTPS repositories or explicit OCI references.",
            ));
        }
        // Helm looks credentials up by the host exactly as the reference
        // names it, and sign-in keys them in lower case.
        let reference = &lowercase_oci_host(reference);
        let download = Arc::new(file_work(&FILE_LOADS, Workspace::new).await?);
        let mut args = vec![
            "pull".into(),
            reference.into(),
            "--version".into(),
            version.into(),
            "--destination".into(),
            download.path.to_string_lossy().into_owned(),
        ];
        if let Some(oci) = reference.strip_prefix("oci://") {
            let registry = oci
                .split('/')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let ca = self
                .inner
                .registry_cas
                .lock()
                .map_err(|_| {
                    err(
                        ErrorKind::Cancelled,
                        "Registry configuration is unavailable.",
                    )
                })?
                .get(&registry)
                .cloned();
            if let Some(path) = ca {
                args.extend(["--ca-file".into(), path.to_string_lossy().into_owned()]);
            }
        }
        self.run_with_download(args, None, None, Some(&download), Access::Inspect)
            .await
            .map_err(|mut error| {
                if reference.starts_with("oci://") && registry_denied(&error.message) {
                    error.kind = ErrorKind::Authentication;
                }
                error
            })?;
        let paths = std::fs::read_dir(&download.path)
            .map_err(|_| err(ErrorKind::Offline, "Cannot inspect chart download."))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "tgz"))
            .collect::<Vec<_>>();
        if paths.len() != 1 {
            return Err(err(
                ErrorKind::Validation,
                "Chart pull did not produce exactly one package.",
            ));
        }
        self.import_chart(paths[0].clone()).await
    }
    /// The chart's default values (`helm show values`), at most 1 MiB.
    pub async fn chart_values(&self, chart: &ChartArtifact) -> Result<String, Error> {
        let values = self.show(chart, "values").await?;
        if values.len() > MAX_VALUES {
            return Err(err(ErrorKind::Capacity, "Chart values exceed 1 MiB."));
        }
        Ok(values)
    }
    /// The chart's `Chart.yaml` (`helm show chart`): name, version, appVersion.
    pub async fn chart_metadata(&self, chart: &ChartArtifact) -> Result<Value, Error> {
        let text = self.show(chart, "chart").await?;
        let metadata: Value = serde_saphyr::from_str(&text)
            .map_err(|_| err(ErrorKind::Validation, "Chart metadata is not valid YAML."))?;
        if !metadata.is_object() {
            return Err(err(
                ErrorKind::Validation,
                "Chart metadata is not a mapping.",
            ));
        }
        Ok(metadata)
    }
    async fn show(&self, chart: &ChartArtifact, what: &str) -> Result<String, Error> {
        chart.verify().await?;
        self.run(
            vec![
                "show".into(),
                what.into(),
                chart.path.to_string_lossy().into_owned(),
            ],
            None,
            None,
        )
        .await
    }
    async fn revision(&self, namespace: &str, name: &str) -> Result<Value, Error> {
        let list = self
            .json(
                {
                    let mut args = self.list_args();
                    args.extend([
                        "--filter".into(),
                        format!("^{name}$"),
                        "--output".into(),
                        "json".into(),
                    ]);
                    args
                },
                Some(namespace),
            )
            .await?;
        let values = list
            .as_array()
            .ok_or_else(|| err(ErrorKind::Offline, "Invalid Helm release list."))?;
        if values.len() > 1 {
            return Err(err(
                ErrorKind::Conflict,
                "Helm returned ambiguous release identity.",
            ));
        }
        let Some(mut value) = values.first().cloned() else {
            return Ok(Value::Null);
        };
        if value["name"].as_str() != Some(name) || value["namespace"].as_str() != Some(namespace) {
            return Err(err(
                ErrorKind::Conflict,
                "Helm returned a different release identity.",
            ));
        }
        let revision = value["revision"]
            .as_str()
            .and_then(|v| v.parse::<u32>().ok())
            .or_else(|| {
                value["revision"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
            })
            .filter(|v| *v > 0)
            .ok_or_else(|| {
                err(
                    ErrorKind::Validation,
                    "Helm release has no valid storage revision.",
                )
            })?;
        let storage_name = format!("sh.helm.release.v1.{name}.v{revision}");
        let storage = self
            .inner
            .connection
            .json_get(&format!(
                "/api/v1/namespaces/{namespace}/secrets/{storage_name}"
            ))
            .await?;
        let uid = storage
            .pointer("/metadata/uid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| err(ErrorKind::Validation, "Helm release storage has no UID."))?;
        let version = storage
            .pointer("/metadata/resourceVersion")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                err(
                    ErrorKind::Validation,
                    "Helm release storage has no resourceVersion.",
                )
            })?;
        value["kithscopeStorageIdentity"] =
            json!({"name":storage_name,"uid":uid,"resourceVersion":version});
        Ok(value)
    }
    pub async fn prepare(
        &self,
        namespace: &str,
        name: &str,
        operation: HelmOperation,
    ) -> Result<HelmPreview, Error> {
        validate_release(namespace, name)?;
        let before = self.revision(namespace, name).await?;
        if matches!(operation, HelmOperation::Install { .. }) && !before.is_null() {
            return Err(err(
                ErrorKind::Conflict,
                "Release already exists; choose an explicit upgrade.",
            ));
        }
        if !matches!(operation, HelmOperation::Install { .. }) && before.is_null() {
            return Err(err(
                ErrorKind::NotFound,
                "Original Helm release does not exist.",
            ));
        }
        let rollback_revision = match &operation {
            HelmOperation::Rollback { revision } => Some(*revision),
            _ => None,
        };
        let mut artifact = None;
        let mut input = None;
        let mut args = match operation {
            HelmOperation::Install { chart, values } | HelmOperation::Upgrade { chart, values } => {
                chart.verify().await?;
                if values.len() > MAX_VALUES {
                    return Err(err(ErrorKind::Capacity, "Helm values exceed 1 MiB."));
                }
                // Empty or comment-only values are an empty mapping to Helm.
                let blank = values.lines().all(|line| {
                    let line = line.trim();
                    line.is_empty() || line.starts_with('#') || line == "---"
                });
                let parsed: Value = if blank {
                    Value::Null
                } else {
                    serde_saphyr::from_str(&values).map_err(|_| {
                        err(
                            ErrorKind::Validation,
                            "Helm values must be one valid YAML mapping.",
                        )
                    })?
                };
                if !parsed.is_object() && !blank {
                    return Err(err(ErrorKind::Validation, "Helm values must be a mapping."));
                }
                let retained = self.inner.retained.clone();
                let input_values = values.clone();
                let frozen = file_work(&FILE_LOADS, move || {
                    FrozenValues::new(retained, input_values.as_bytes())
                })
                .await?;
                let values_path = frozen.path.clone();
                input = Some(Arc::new(frozen));
                artifact = Some(chart.clone());
                vec![
                    if before.is_null() {
                        "install".into()
                    } else {
                        "upgrade".into()
                    },
                    name.into(),
                    chart.path.to_string_lossy().into_owned(),
                    "--values".into(),
                    values_path.to_string_lossy().into_owned(),
                    "--timeout".into(),
                    "120s".into(),
                ]
            }
            HelmOperation::Rollback { revision } => {
                if revision == 0 {
                    return Err(err(
                        ErrorKind::Validation,
                        "Choose an exact positive rollback revision.",
                    ));
                }
                vec![
                    "rollback".into(),
                    name.into(),
                    revision.to_string(),
                    "--timeout".into(),
                    "120s".into(),
                ]
            }
            HelmOperation::Uninstall { keep_history } => {
                let mut args = vec![
                    "uninstall".into(),
                    name.into(),
                    "--timeout".into(),
                    "120s".into(),
                ];
                if keep_history {
                    args.push("--keep-history".into());
                }
                args
            }
        };
        // Admission reviewed a POST for each absent object. Helm 4's default apply
        // patch can update an object that appeared after review. Use explicit
        // creates and identity-bound updates during both preview and submission.
        if artifact.is_some() && self.inner.major.load(Ordering::Relaxed) >= 4 {
            args.push("--server-side=false".into());
        }
        let exact = args.clone();
        let mut notes = String::new();
        let revision = before["revision"]
            .as_u64()
            .or_else(|| before["revision"].as_str()?.parse().ok())
            .unwrap_or(0);
        let previous = if before.is_null() {
            json!({"manifest":""})
        } else {
            self.revision_manifest(
                namespace,
                name,
                Some(
                    u32::try_from(revision)
                        .map_err(|_| err(ErrorKind::Capacity, "Helm revision overflow."))?,
                ),
            )
            .await?
        };
        let uninstall = args[0] == "uninstall";
        let lifecycle = rollback_revision.is_some() || uninstall;
        let rendered = if lifecycle {
            args.push(
                if rollback_revision.is_some() && self.inner.major.load(Ordering::Relaxed) >= 4 {
                    "--dry-run=server"
                } else {
                    "--dry-run"
                }
                .into(),
            );
            self.run(args, Some(namespace), None).await?;
            if let Some(target) = rollback_revision {
                self.revision_manifest(namespace, name, Some(target))
                    .await?
            } else {
                json!({"manifest":""})
            }
        } else {
            args.extend(["--dry-run=server".into(), "--output".into(), "json".into()]);
            let rendered = self.json(args, Some(namespace)).await?;
            notes = rendered["info"]["notes"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            rendered
        };
        let next_revision = if uninstall {
            revision
        } else {
            revision
                .checked_add(1)
                .ok_or_else(|| err(ErrorKind::Capacity, "Helm revision overflow."))?
        };
        let mut reviewed = ReviewedRelease::new(namespace, name, next_revision, &rendered)?;
        reviewed.expects_pending_release = !uninstall;
        reviewed
            .capture_storage(&self.inner.connection, &before)
            .await?;
        let mut next = rendered;
        let mut previous = previous;
        if lifecycle {
            // Unrelated install/test hooks are not chart members removed by these
            // commands. A lifecycle hook can delete and recreate the same name
            // inside one invocation; a single frozen UID cannot authorize both.
            let hooks = if uninstall {
                &previous["hooks"]
            } else {
                &next["hooks"]
            };
            review::check_lifecycle_hooks(hooks, if uninstall { "delete" } else { "rollback" })?;
            previous["hooks"] = json!([]);
            next["hooks"] = json!([]);
        }
        let (prior_review, review) = tokio::time::timeout(
            Duration::from_secs(180),
            reviewed.preview_resources(&self.inner.connection, &previous, &next),
        )
        .await
        .map_err(|_| {
            err(
                ErrorKind::Timeout,
                "Helm resource admission preview timed out.",
            )
        })??;
        let rendered_release = Arc::new(reviewed);
        Ok(HelmPreview {
            service: self.clone(),
            namespace: namespace.into(),
            name: name.into(),
            before,
            args: exact,
            rendered_release,
            prior_review,
            artifact,
            input,
            review,
            notes,
            applied: Arc::new(AtomicBool::new(false)),
        })
    }
}
/// A namespace and Helm release name Helm accepts (DNS label, at most 53).
pub fn validate_release(namespace: &str, name: &str) -> Result<(), Error> {
    if !valid_namespace(namespace)
        || name.is_empty()
        || name.len() > 53
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return Err(err(
            ErrorKind::Validation,
            "Choose an explicit namespace and valid Helm release name.",
        ));
    }
    Ok(())
}
#[derive(Clone)]
pub struct ChartArtifact {
    path: PathBuf,
    pub sha256: String,
    _workspace: Arc<Workspace>,
    _retention: Arc<Retention>,
}
impl ChartArtifact {
    async fn verify(&self) -> Result<(), Error> {
        let path = self.path.clone();
        let expected = self.sha256.clone();
        file_work(&FILE_LOADS, move || {
            if hash_file(&path, MAX_CHART)? != expected {
                return Err(err(
                    ErrorKind::Conflict,
                    "Frozen chart changed since review.",
                ));
            }
            Ok(())
        })
        .await
    }
}
#[derive(Clone)]
pub enum HelmOperation {
    Install {
        chart: ChartArtifact,
        values: String,
    },
    Upgrade {
        chart: ChartArtifact,
        values: String,
    },
    Rollback {
        revision: u32,
    },
    Uninstall {
        keep_history: bool,
    },
}
#[derive(Clone)]
pub struct HelmPreview {
    service: HelmService,
    namespace: String,
    name: String,
    before: Value,
    args: Vec<String>,
    artifact: Option<ChartArtifact>,
    input: Option<Arc<FrozenValues>>,
    pub review: String,
    pub prior_review: String,
    rendered_release: Arc<ReviewedRelease>,
    /// The chart's rendered notes from an install or upgrade dry run.
    pub notes: String,
    applied: Arc<AtomicBool>,
}
impl HelmPreview {
    pub fn stamp(&self) -> Stamp {
        self.service.stamp(0)
    }
    pub async fn apply(&self) -> Result<String, Error> {
        if self.applied.swap(true, Ordering::SeqCst) {
            return Err(err(
                ErrorKind::Conflict,
                "This reviewed Helm operation was already submitted. Inspect history before creating a new review.",
            ));
        }
        if self.service.revision(&self.namespace, &self.name).await? != self.before {
            return Err(err(
                ErrorKind::Conflict,
                "Helm release changed since review; prepare a fresh operation.",
            ));
        }
        if self.artifact.is_none() {
            tokio::time::timeout(
                Duration::from_secs(180),
                self.rendered_release
                    .recheck_resources(&self.service.inner.connection),
            )
            .await
            .map_err(|_| err(ErrorKind::Timeout, "Helm target verification timed out."))??;
        }
        if let Some(chart) = &self.artifact {
            chart.verify().await?;
        }
        if let Some(input) = &self.input {
            let input = input.clone();
            file_work(&FILE_LOADS, move || input.verify()).await?;
        }
        self.service
            .run_with_download(
                self.args.clone(),
                Some(&self.namespace),
                None,
                None,
                Access::Apply(self.rendered_release.clone()),
            )
            .await
    }
}

struct Retention {
    bytes: usize,
    budget: Arc<AtomicUsize>,
}
impl Retention {
    fn reserve(budget: Arc<AtomicUsize>, bytes: usize) -> Result<Self, Error> {
        budget.try_update(Ordering::SeqCst,Ordering::SeqCst,|current|current.checked_add(bytes).filter(|total|*total<=MAX_CHART)).map_err(|_|err(ErrorKind::Capacity,"Retained Helm chart/values inputs exceed 64 MiB; close unused artifacts or previews."))?;
        Ok(Self { bytes, budget })
    }
}
impl Drop for Retention {
    fn drop(&mut self) {
        self.budget.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}
struct FrozenValues {
    _workspace: Arc<Workspace>,
    path: PathBuf,
    sha256: String,
    _retention: Retention,
}
impl FrozenValues {
    fn new(budget: Arc<AtomicUsize>, bytes: &[u8]) -> Result<Self, Error> {
        let retention = Retention::reserve(budget, bytes.len())?;
        let workspace = Arc::new(Workspace::new()?);
        let path = workspace.write("values.yaml", bytes)?;
        Ok(Self {
            _workspace: workspace,
            path,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            _retention: retention,
        })
    }
    fn verify(&self) -> Result<(), Error> {
        if hash_file(&self.path, 1024 * 1024)? != self.sha256 {
            return Err(err(
                ErrorKind::Conflict,
                "Frozen Helm values changed after review.",
            ));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    #[test]
    fn executables_hash_in_pieces_to_the_whole_file_digest_within_their_limit() {
        let dir = std::env::temp_dir().join(format!("kithscope-hash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("helm");
        // Spans several 64 KiB pieces and ends mid-piece.
        let data: Vec<u8> = (0..300_001u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        assert_eq!(
            hash_file(&path, data.len()).unwrap(),
            format!("{:x}", Sha256::digest(&data))
        );
        assert_eq!(
            hash_file(&path, data.len() - 1).unwrap_err().kind,
            ErrorKind::Capacity
        );
        // Helm 4.3's executable (60 MiB) is over the chart limit, not the executable one.
        const { assert!(MAX_EXECUTABLE > 2 * MAX_CHART) };
        std::fs::remove_dir_all(&dir).unwrap();
    }
    fn connection(requests: Arc<AtomicUsize>) -> Connection {
        let service = tower::service_fn(move |request: http::Request<kube::client::Body>| {
            requests.fetch_add(1, Ordering::SeqCst);
            assert!(!request.headers().contains_key("authorization"));
            async move {
                Ok::<_,std::convert::Infallible>(http::Response::new(kube::client::Body::from(br#"{"apiVersion":"v1","kind":"SecretList","metadata":{"resourceVersion":"fixture"},"items":[]}"#.to_vec())))
            }
        });
        let client = kube::Client::new(service, "test");
        Connection {
            client: client.clone(),
            log_client: client,
            id: "accepted-original-fixture".into(),
            context: "fixture".into(),
            endpoint: "original.invalid".into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        }
    }
    async fn synthetic() -> (Arc<Workspace>, HelmService, Arc<AtomicUsize>) {
        let workspace = Arc::new(Workspace::new().unwrap());
        let source = r##"#!/usr/bin/python3
import sys,os,re,json,urllib.request,ssl,base64,time,subprocess,tempfile
args=sys.argv[1:]
assert 'KUBECONFIG' not in os.environ
assert tempfile.gettempdir()==os.path.join(os.environ['HOME'],'tmp')
if args[0]=='version':print('v3.fixture');sys.exit(0)
if args[0] in ['disk-grow','disk-fast']:
    target=args[args.index('--destination')+1] if '--destination' in args else tempfile.gettempdir()
    with open(os.path.join(target,'oversized-cache'),'wb') as output:output.truncate(64*1024*1024+1)
    if args[0]=='disk-grow':
        subprocess.Popen(['/usr/bin/python3','-c','import time,sys;time.sleep(1);open(sys.argv[1],"w").write("finished")',os.path.join(os.environ['HOME'],'descendant-finished')])
        time.sleep(1)
        open(os.path.join(os.environ['HOME'],'finished'),'w').write('finished')
    print('{}');sys.exit(0)
if args[:2]==['registry','login']:
    assert sys.stdin.read()=='fixture-password'
    open(os.path.join(os.environ['HOME'],'logins'),'a').write(args[2]+'\n')
    print('{}');sys.exit(0)
if args[:2]==['registry','logout']:
    open(os.path.join(os.environ['HOME'],'logouts'),'a').write(args[2]+'\n')
    print('{}');sys.exit(0)
if args[0]=='history':
    open(os.path.join(os.environ['HOME'],'started'),'w').write('started')
    time.sleep(1)
    open(os.path.join(os.environ['HOME'],'finished'),'w').write('finished')
    print('[]');sys.exit(0)
config=json.load(open(args[args.index('--kubeconfig')+1]))
server=config['clusters'][0]['cluster']['server']
ca=config['clusters'][0]['cluster']['certificate-authority-data']
token=config['users'][0]['user']['token']
req=urllib.request.Request(server+'/api/v1/namespaces/test/secrets',headers={'Authorization':'Bearer '+token})
context=ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
context.load_verify_locations(cadata=ssl.PEM_cert_to_DER_cert(base64.b64decode(ca).decode()))
assert context.cert_store_stats()['x509_ca']==1
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPSHandler(context=context))
if args[0] in ['slow-write-fail','slow-write-capacity']:
    req=urllib.request.Request(server+'/api/v1/namespaces/test/configmaps',data=b'owned slow write',headers={'Authorization':'Bearer '+token},method='POST')
    try:opener.open(req,timeout=0.2 if args[0]=='slow-write-fail' else 5)
    except OSError:sys.exit(1)
    raise AssertionError('owned upstream must remain pending')
json.load(opener.open(req,timeout=5))
if args[0]=='list':
    row=os.path.join(os.environ['HOME'],'release-row.json')
    print(open(row).read() if os.path.exists(row) else '[]')
elif args[0]=='get' and args[1] in ['manifest','hooks']:print('')
elif args[:2]==['show','chart']:print('apiVersion: v2\nname: fixture\nversion: 1.0.0')
elif args[0]=='install' and '--dry-run=server' in args:print(json.dumps({'manifest':'apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fixture\n  namespace: test\ndata:\n  value: fixed\n---\napiVersion: v1\nkind: Secret\nmetadata:\n  name: hidden\nstringData:\n  password: sensitive-fixture\n','hooks':[]}))
elif args[0]=='install':
    assert open(args[2],'rb').read()==b'synthetic-package'
    assert 'sensitive-values' in open(args[args.index('--values')+1]).read()
    print('applied original chart')
else:print('{}')
"##;
        let path = workspace
            .write("synthetic-helm", source.as_bytes())
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let digest = hash_file(&path, MAX_CHART).unwrap();
        let executable = HelmExecutable::trust(path, digest).await.unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let (mut fixture, _) = super::real_helm_tests::fixture();
        fixture.id = "accepted-original-fixture".into();
        let base = fixture.client.clone();
        let counted = requests.clone();
        fixture.client = Client::new(
            tower::service_fn(move |r| {
                counted.fetch_add(1, Ordering::SeqCst);
                let base = base.clone();
                async move { base.send(r).await }
            }),
            "test",
        );
        let service = HelmService::new(fixture, executable).await.unwrap();
        (workspace, service, requests)
    }
    #[tokio::test]
    async fn actual_process_uses_accepted_transport_freezes_sensitive_manifests_and_is_single_use()
    {
        let (workspace, service, requests) = synthetic().await;
        let chart = workspace.write("chart.tgz", b"synthetic-package").unwrap();
        let artifact = service.import_chart(chart).await.unwrap();
        let preview = service
            .prepare(
                "test",
                "release",
                HelmOperation::Install {
                    chart: artifact,
                    values: "password: sensitive-values\n".into(),
                },
            )
            .await
            .unwrap();
        let owned = service.inner.workspace.path.clone();
        let values = preview.input.as_ref().unwrap().path.clone();
        let values_directory = values.parent().unwrap().to_owned();
        let imported = preview.artifact.as_ref().unwrap().path.clone();
        let imported_directory = imported.parent().unwrap().to_owned();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [
                &owned,
                &owned.join("tmp"),
                &values_directory,
                &imported_directory,
            ] {
                let metadata = std::fs::symlink_metadata(path).unwrap();
                assert!(metadata.is_dir());
                assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
            }
            for path in [&values, &imported] {
                let metadata = std::fs::symlink_metadata(path).unwrap();
                assert!(metadata.is_file());
                assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
            }
        }
        assert!(!preview.review.contains("sensitive-fixture"));
        assert!(!preview.review.contains("sensitive-values"));
        assert!(preview.review.contains("ConfigMap"));
        assert_eq!(
            preview.stamp().connection.as_ref(),
            "accepted-original-fixture"
        );
        assert_eq!(
            preview.apply().await.unwrap().trim(),
            "applied original chart"
        );
        assert!(preview.apply().await.is_err());
        assert!(requests.load(Ordering::SeqCst) >= 4);
        drop(preview);
        assert!(
            !values_directory.exists() && !imported_directory.exists(),
            "closing the review releases frozen inputs"
        );
        drop(service);
        assert!(
            !owned.exists(),
            "closing the final service owner removes its private workspace"
        );
    }
    #[tokio::test]
    async fn chart_metadata_parses_and_blank_values_are_an_empty_mapping() {
        let (workspace, service, _) = synthetic().await;
        let chart = workspace.write("chart.tgz", b"synthetic-package").unwrap();
        let artifact = service.import_chart(chart).await.unwrap();
        let metadata = service.chart_metadata(&artifact).await.unwrap();
        assert_eq!(metadata["name"], "fixture");
        assert_eq!(metadata["version"], "1.0.0");
        for values in ["", "# nothing to set\n---\n"] {
            service
                .prepare(
                    "test",
                    "release",
                    HelmOperation::Install {
                        chart: artifact.clone(),
                        values: values.into(),
                    },
                )
                .await
                .unwrap();
        }
        let list = service
            .prepare(
                "test",
                "release",
                HelmOperation::Install {
                    chart: artifact,
                    values: "- a\n".into(),
                },
            )
            .await;
        assert!(list.is_err());
    }
    #[tokio::test]
    async fn proxy_requires_ephemeral_token_and_removes_untrusted_impersonation() {
        let requests = Arc::new(AtomicUsize::new(0));
        let accepted = connection(requests.clone());
        let proxy = proxy(accepted, Access::Inspect).await.unwrap();
        let owned = proxy._workspace.path.clone();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&owned).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&proxy.config)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let config: Value =
            serde_saphyr::from_str(&std::fs::read_to_string(&proxy.config).unwrap()).unwrap();
        let server = config["clusters"][0]["cluster"]["server"].as_str().unwrap();
        let token = config["users"][0]["user"]["token"].as_str().unwrap();
        let ca = base64::engine::general_purpose::STANDARD
            .decode(
                config["clusters"][0]["cluster"]["certificate-authority-data"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        let client = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
            .build()
            .unwrap();
        assert_eq!(
            client
                .get(format!("{server}/version"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(requests.load(Ordering::SeqCst), 0);
        assert_eq!(
            client
                .get(format!("{server}/version"))
                .bearer_auth(token)
                .header("impersonate-user", "attacker")
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        for suffix in ["", "?dryRun=All"] {
            let answer = client
                .post(format!(
                    "{server}/api/v1/namespaces/test/configmaps{suffix}"
                ))
                .bearer_auth(token)
                .body("{}")
                .send()
                .await
                .unwrap();
            assert_eq!(answer.status(), 403);
        }
        assert_eq!(
            requests.load(Ordering::SeqCst),
            1,
            "a preview never forwarded the write"
        );
        drop(proxy);
        assert!(
            !owned.exists(),
            "closing the broker removes its private token/config tree"
        );
    }
    #[tokio::test]
    async fn inflight_write_failure_and_workspace_stop_report_unknown_outcome() {
        let (_workspace, original, _) = synthetic().await;
        for workspace_limit in [false, true] {
            let calls = Arc::new(AtomicUsize::new(0));
            let observed = calls.clone();
            let limit_path = Arc::new(std::sync::Mutex::new(None::<PathBuf>));
            let path = limit_path.clone();
            let mut connection = connection(Arc::new(AtomicUsize::new(0)));
            connection.client = Client::new(
                tower::service_fn(move |request: http::Request<kube::client::Body>| {
                    assert_eq!(request.method(), http::Method::POST);
                    observed.fetch_add(1, Ordering::SeqCst);
                    if let Some(path) = path.lock().unwrap().as_ref() {
                        std::fs::File::create(path)
                            .unwrap()
                            .set_len(MAX_CHART as u64 + 1)
                            .unwrap();
                    }
                    std::future::pending::<
                        Result<http::Response<kube::client::Body>, std::convert::Infallible>,
                    >()
                }),
                "test",
            );
            let service = HelmService::new(connection, original.inner.executable.clone())
                .await
                .unwrap();
            if workspace_limit {
                *limit_path.lock().unwrap() =
                    Some(service.inner.workspace.path.join("oversized-cache"));
            }
            let error = tokio::time::timeout(
                Duration::from_secs(5),
                service.run_with_download(
                    vec![if workspace_limit {
                        "slow-write-capacity".into()
                    } else {
                        "slow-write-fail".into()
                    }],
                    Some("test"),
                    None,
                    None,
                    Access::UnreviewedFixture,
                ),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                error.kind,
                if workspace_limit {
                    ErrorKind::Capacity
                } else {
                    ErrorKind::Offline
                }
            );
            assert!(
                error.message.contains("may already have changed"),
                "a forwarded write remains uncertain when the command stops before its response"
            );
        }
    }
    #[tokio::test]
    async fn final_broker_observation_blocks_queued_write_forwarding() {
        let calls = Arc::new(AtomicUsize::new(0));
        let connection = connection(calls.clone());
        let held = connection
            .requests
            .clone()
            .acquire_many_owned(4)
            .await
            .unwrap();
        let proxy = proxy(connection, Access::UnreviewedFixture).await.unwrap();
        let config: Value =
            serde_saphyr::from_str(&std::fs::read_to_string(&proxy.config).unwrap()).unwrap();
        let server = config["clusters"][0]["cluster"]["server"].as_str().unwrap();
        let token = config["users"][0]["user"]["token"].as_str().unwrap();
        let ca = base64::engine::general_purpose::STANDARD
            .decode(
                config["clusters"][0]["cluster"]["certificate-authority-data"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        let client = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
            .build()
            .unwrap();
        let pending = client
            .post(format!("{server}/api/v1/namespaces/test/configmaps"))
            .bearer_auth(token)
            .body("queued owned write")
            .send();
        let request = tokio::spawn(pending);
        tokio::time::timeout(Duration::from_secs(5), async {
            while proxy.requests.lock().unwrap().mutations.is_empty() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // This is run's final possible-write observation, while the broker
        // still owns a handler queued behind the accepted connection permit.
        assert!(!proxy.close_forwarding());
        drop(held);
        let response = tokio::time::timeout(Duration::from_secs(5), request)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), 503);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a queued write must not start after the final observation"
        );
    }
    #[tokio::test]
    async fn broker_write_fence_is_atomic_bounded_and_preserves_distinct_writes_and_reads() {
        let calls = Arc::new(AtomicUsize::new(0));
        let proxy = proxy(connection(calls.clone()), Access::UnreviewedFixture)
            .await
            .unwrap();
        let config: Value =
            serde_saphyr::from_str(&std::fs::read_to_string(&proxy.config).unwrap()).unwrap();
        let server = config["clusters"][0]["cluster"]["server"].as_str().unwrap();
        let token = config["users"][0]["user"]["token"].as_str().unwrap();
        let ca = base64::engine::general_purpose::STANDARD
            .decode(
                config["clusters"][0]["cluster"]["certificate-authority-data"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        let client = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
            .build()
            .unwrap();
        let url = format!("{server}/api/v1/namespaces/test/configmaps");
        let body = b"synthetic exact request";
        let (a, b) = tokio::join!(
            client
                .post(&url)
                .bearer_auth(token)
                .body(body.to_vec())
                .send(),
            client
                .post(&url)
                .bearer_auth(token)
                .body(body.to_vec())
                .send()
        );
        let mut codes = [a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
        codes.sort();
        assert_eq!(codes, [200, 400]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            client
                .post(&url)
                .bearer_auth(token)
                .body("different body")
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        for _ in 0..2 {
            assert_eq!(
                client
                    .post(format!("{url}?dryRun=All"))
                    .bearer_auth(token)
                    .body(body.to_vec())
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        {
            let mut state = proxy.requests.lock().unwrap();
            let existing = state.mutations.clone();
            let mut next = 0_u64;
            while state.mutations.len() < MAX_OBJECTS {
                let mut key = [0; 32];
                key[..8].copy_from_slice(&next.to_le_bytes());
                state.mutations.insert(key);
                next += 1;
            }
            assert!(existing.is_subset(&state.mutations));
        }
        assert_eq!(
            client
                .post(&url)
                .bearer_auth(token)
                .body("over budget")
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(
            proxy.requests.lock().unwrap().error.as_ref().unwrap().kind,
            ErrorKind::Capacity
        );
        assert_eq!(proxy.requests.lock().unwrap().mutations.len(), MAX_OBJECTS);
        for _ in 0..2 {
            assert_eq!(
                client
                    .get(format!("{server}/version"))
                    .bearer_auth(token)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn changed_frozen_values_or_executable_are_rejected() {
        let (workspace, service, _) = synthetic().await;
        let path = workspace.write("chart.tgz", b"synthetic-package").unwrap();
        let artifact = service.import_chart(path).await.unwrap();
        let preview = service
            .prepare(
                "test",
                "release",
                HelmOperation::Install {
                    chart: artifact,
                    values: "password: sensitive-values\n".into(),
                },
            )
            .await
            .unwrap();
        let values = preview.input.as_ref().unwrap().path.clone();
        std::fs::write(values, b"changed: true").unwrap();
        assert_eq!(preview.apply().await.unwrap_err().kind, ErrorKind::Conflict);
        std::fs::write(&service.inner.executable.path, b"changed-binary").unwrap();
        assert_eq!(
            service.list(Some("test")).await.unwrap_err().kind,
            ErrorKind::Conflict
        );
    }
    #[tokio::test]
    async fn owned_inputs_release_disk_budget_and_nonregular_files_are_rejected() {
        let (workspace, service, _) = synthetic().await;
        let path = workspace.write("artifact.tgz", b"owned-chart").unwrap();
        let artifact = service.import_chart(path).await.unwrap();
        let frozen = artifact.path.clone();
        assert_eq!(service.inner.retained.load(Ordering::SeqCst), 11);
        assert!(frozen.exists());
        drop(artifact);
        assert_eq!(service.inner.retained.load(Ordering::SeqCst), 0);
        assert!(!frozen.exists());
        let budget = Arc::new(AtomicUsize::new(0));
        let reservation = Retention::reserve(budget.clone(), MAX_CHART).unwrap();
        assert!(Retention::reserve(budget.clone(), 1).is_err());
        drop(reservation);
        assert_eq!(budget.load(Ordering::SeqCst), 0);
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let fifo = workspace.path.join("fifo");
            let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            let result = tokio::time::timeout(Duration::from_secs(2), service.import_chart(fifo))
                .await
                .unwrap();
            assert!(result.is_err());
        }
    }
    #[tokio::test]
    async fn cancelled_process_is_killed_and_does_not_finish_its_side_effect() {
        let (_workspace, service, _) = synthetic().await;
        let owned = service.inner.workspace.path.clone();
        let worker = service.clone();
        let task = tokio::spawn(async move { worker.history("test", "fixture").await });
        let started = service.inner.workspace.path.join("started");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !started.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        let _ = task.await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(!service.inner.workspace.path.join("finished").exists());
        drop(service);
        assert!(
            !owned.exists(),
            "closing the cancelled service removes its private workspace"
        );
    }
    #[tokio::test]
    async fn oversized_helm_cache_stops_child_and_blocks_later_process_admission() {
        let (_workspace, service, _) = synthetic().await;
        let owned = service.inner.workspace.path.clone();
        assert_eq!(
            service
                .run(vec!["disk-grow".into()], None, None)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Capacity
        );
        assert!(owned.join("tmp/oversized-cache").exists());
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(
            !owned.join("finished").exists(),
            "child must stop before its delayed side effect"
        );
        assert!(
            !owned.join("descendant-finished").exists(),
            "owned process group must stop descendants too"
        );
        assert_eq!(
            service.history("test", "fixture").await.unwrap_err().kind,
            ErrorKind::Capacity
        );
        assert!(
            !owned.join("started").exists(),
            "over-budget cache must prevent another child from starting"
        );
        drop(service);
        assert!(
            !owned.exists(),
            "closing the owner releases its entire private cache"
        );
    }
    #[tokio::test]
    async fn fast_oversized_download_is_rejected_and_task_directory_is_released() {
        let (_workspace, service, _) = synthetic().await;
        let download = Workspace::new().unwrap();
        let path = download.path.clone();
        let error = service
            .run_with_download(
                vec![
                    "disk-fast".into(),
                    "--destination".into(),
                    path.to_string_lossy().into_owned(),
                ],
                None,
                None,
                Some(&download),
                Access::Inspect,
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Capacity);
        drop(download);
        assert!(!path.exists());
        assert!(
            service.list(Some("test")).await.is_ok(),
            "separate cache remains usable after a rejected download"
        );
    }
    #[tokio::test]
    async fn cache_admission_bounds_aggregate_bytes_and_file_count() {
        let (_workspace, service, _) = synthetic().await;
        let owned = &service.inner.workspace.path;
        for index in 0..3 {
            std::fs::File::create(owned.join(format!("part-{index}")))
                .unwrap()
                .set_len(48 * 1024 * 1024)
                .unwrap();
        }
        assert_eq!(
            service.history("test", "fixture").await.unwrap_err().kind,
            ErrorKind::Capacity
        );
        assert!(!owned.join("started").exists());
        for index in 0..3 {
            std::fs::remove_file(owned.join(format!("part-{index}"))).unwrap();
        }
        for index in 0..=MAX_WORKSPACE_ENTRIES {
            std::fs::File::create(owned.join(format!("entry-{index}"))).unwrap();
        }
        assert_eq!(
            service.history("test", "fixture").await.unwrap_err().kind,
            ErrorKind::Capacity
        );
        assert!(!owned.join("started").exists());
    }
    #[tokio::test]
    async fn broker_preserves_actionable_auth_permission_and_transport_errors_without_server_bodies()
     {
        let (_workspace, service, _) = synthetic().await;
        for (code, expected) in [
            (401, ErrorKind::Authentication),
            (403, ErrorKind::Forbidden),
            (429, ErrorKind::RateLimited),
        ] {
            let backend = tower::service_fn(move |_| async move {
                Ok::<_,std::convert::Infallible>(http::Response::builder().status(code).body(kube::client::Body::from(format!("{{\"kind\":\"Status\",\"apiVersion\":\"v1\",\"code\":{code},\"message\":\"sensitive-server-body\"}}").into_bytes())).unwrap())
            });
            let client = Client::new(backend, "test");
            let mut connection = connection(Arc::new(AtomicUsize::new(0)));
            connection.client = client;
            let worker = HelmService::new(connection, service.inner.executable.clone())
                .await
                .unwrap();
            let error = worker.list(Some("test")).await.unwrap_err();
            assert_eq!(error.kind, expected);
            assert!(!error.message.contains("sensitive-server-body"));
        }
        let backend = tower::service_fn(|_| async {
            Err::<http::Response<kube::client::Body>, _>(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "sensitive-socket-error",
            ))
        });
        let client = Client::new(backend, "test");
        let mut connection = connection(Arc::new(AtomicUsize::new(0)));
        connection.client = client;
        let worker = HelmService::new(connection, service.inner.executable.clone())
            .await
            .unwrap();
        let error = worker.list(Some("test")).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Timeout);
        assert!(!error.message.contains("sensitive-socket-error"));
    }
    #[tokio::test]
    async fn same_name_helm_release_storage_uid_replacement_invalidates_review() {
        let (_workspace, initial, _) = synthetic().await;
        let replaced = Arc::new(AtomicBool::new(false));
        let flag = replaced.clone();
        let backend = tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let flag = flag.clone();
            async move {
                let value = if request.uri().path().ends_with("/secrets") {
                    json!({"apiVersion":"v1","kind":"SecretList","metadata":{"resourceVersion":"opaque"},"items":[]})
                } else {
                    json!({"apiVersion":"v1","kind":"Secret","metadata":{"name":"sh.helm.release.v1.fixture.v1","namespace":"test","uid":if flag.load(Ordering::SeqCst){"replacement"}else{"original"},"resourceVersion":"opaque"}})
                };
                Ok::<_, std::convert::Infallible>(http::Response::new(kube::client::Body::from(
                    serde_json::to_vec(&value).unwrap(),
                )))
            }
        });
        let mut accepted = connection(Arc::new(AtomicUsize::new(0)));
        accepted.client = Client::new(backend, "test");
        let service = HelmService::new(accepted, initial.inner.executable.clone())
            .await
            .unwrap();
        service
            .inner
            .workspace
            .write(
                "release-row.json",
                br#"[{"name":"fixture","namespace":"test","revision":"1","status":"deployed"}]"#,
            )
            .unwrap();
        let preview = service
            .prepare(
                "test",
                "fixture",
                HelmOperation::Uninstall {
                    keep_history: false,
                },
            )
            .await
            .unwrap();
        replaced.store(true, Ordering::SeqCst);
        assert_eq!(preview.apply().await.unwrap_err().kind, ErrorKind::Conflict);
    }
    #[tokio::test]
    async fn registry_password_stdin_is_closed_after_its_bounded_payload() {
        let (_workspace, service, _) = synthetic().await;
        tokio::time::timeout(
            Duration::from_secs(5),
            service.registry_login("fixture.invalid", "fixture-user", "fixture-password"),
        )
        .await
        .unwrap()
        .unwrap();
    }
    #[tokio::test]
    async fn signed_in_registries_are_host_names_only() {
        let (_workspace, service, _) = synthetic().await;
        assert!(service.registries().await.unwrap().is_empty());
        std::fs::write(
            service.registry_config(),
            br#"{"auths":{"Registry.Test:5000":{"auth":"c2VjcmV0"},"https://index.docker.io/v1/":{"auth":"eA=="},"bad host":{}}}"#,
        )
        .unwrap();
        assert_eq!(
            service.registries().await.unwrap(),
            vec!["docker.io", "registry.test:5000"]
        );
    }
    #[tokio::test]
    async fn signing_out_deletes_helms_own_keys() {
        let (_workspace, service, _) = synthetic().await;
        std::fs::write(
            service.registry_config(),
            br#"{"auths":{"Registry.Test:5000":{"auth":"eA=="},"https://index.docker.io/v1/":{"auth":"eA=="},"ghcr.io":{"auth":"eA=="},"https://ghcr.io/v2/":{"auth":"eA=="}}}"#,
        )
        .unwrap();
        assert_eq!(
            service.registries().await.unwrap(),
            vec!["docker.io", "ghcr.io", "registry.test:5000"]
        );
        let logouts = service.inner.workspace.path.join("logouts");
        // Helm 3.22.1 maps docker.io to Docker Hub's key and deletes any
        // other key only when named exactly; a host without a key signs out
        // by its own name.
        for (host, names) in [
            ("docker.io", "docker.io\n"),
            ("registry.test:5000", "Registry.Test:5000\n"),
            ("ghcr.io", "ghcr.io\nhttps://ghcr.io/v2/\n"),
            ("quay.io", "quay.io\n"),
        ] {
            let _ = std::fs::remove_file(&logouts);
            service.registry_logout(host).await.unwrap();
            assert_eq!(std::fs::read_to_string(&logouts).unwrap(), names, "{host}");
        }
        assert_eq!(
            lowercase_oci_host("oci://GHCR.io:443/Org/Chart"),
            "oci://ghcr.io:443/Org/Chart"
        );
        assert_eq!(lowercase_oci_host("oci://GHCR.io"), "oci://ghcr.io");
        assert_eq!(lowercase_oci_host("Repo/Chart"), "Repo/Chart");
        // Every sign-in stores the lower-case host that pulls name.
        service
            .registry_login_with_ca("Registry.Test:5000", "user", "fixture-password", None)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(service.inner.workspace.path.join("logins")).unwrap(),
            "registry.test:5000\n"
        );
    }
    #[test]
    fn registry_refusals_are_recognised() {
        for message in [
            "Helm failed: Error: failed to perform \"FetchReference\" on source: GET \"https://r.test/v2/c/manifests/1.0.0\": basic credential not found",
            "Helm failed: Error: authenticating to \"r.test\": GET \"https://r.test/v2/\": response status code 401: Unauthorized",
            "Helm failed: Error: failed to authorize: failed to fetch oauth token: unexpected status: 403 Forbidden",
            "Helm failed: Error: GET \"https://ghcr.io/v2/o/c/manifests/1\": response status code 403: denied: requested access to the resource is denied",
            "Helm failed: Error: unexpected status from HEAD request to https://r.test/v2/web/manifests/1.0: 401 Unauthorized.",
            "Helm failed: Error: authentication required",
            "Helm failed: Error: UNAUTHORIZED",
        ] {
            assert!(registry_denied(message), "{message}");
        }
        for message in [
            "Helm failed: Error: chart \"web\" version \"9.9.9\" not found",
            // Local failures, not the registry's.
            "Helm failed: Error: open /var/folders/x/kithscope-helm-1/tmp/web-1.0.0.tgz: permission denied",
            "Helm failed: Error: mkdir /Users/a/unauthorized/charts: permission denied",
            // Words of the echoed reference.
            "Helm failed: Error: failed to perform \"FetchReference\" on source: GET \"https://r.test/v2/access-denied-401/manifests/1\": not found",
            "Helm failed: Error: oci://r.test/team-403/unauthorized-app: not found",
            "Helm failed: Error: pull oci://denied.test:401/chart failed: connection refused",
            "Helm failed: Error: lookup 403.test: no such host",
        ] {
            assert!(!registry_denied(message), "{message}");
        }
        assert!(valid_registry("ghcr.io") && valid_registry("127.0.0.1:5000"));
        assert!(!valid_registry("-x") && !valid_registry("a/b") && !valid_registry(""));
    }
}

#[cfg(test)]
pub(crate) mod real_helm_tests {
    use super::*;
    use std::sync::{Mutex, atomic::AtomicUsize};
    pub(crate) fn fixture() -> (Connection, Arc<AtomicUsize>) {
        fixture_with_objects(Default::default())
    }
    fn fixture_with_objects(
        objects: Arc<Mutex<BTreeMap<String, Value>>>,
    ) -> (Connection, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let service = tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let objects = objects.clone();
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                let method = request.method().clone();
                let path = request.uri().path().to_string();
                let query = request.uri().query().unwrap_or_default().to_string();
                if path == "/openapi/v2" {
                    return Ok::<_, std::convert::Infallible>(
                        http::Response::builder()
                            .header(
                                "content-type",
                                "application/com.github.proto-openapi.spec.v2.v1.0+protobuf",
                            )
                            .body(kube::client::Body::from(openapi()))
                            .unwrap(),
                    );
                }
                let data = request.into_body().collect().await.unwrap().to_bytes();
                let status = |code: u16| json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":code});
                let (code, body) = match path.as_str() {
                    "/version" => (
                        200,
                        json!({"major":"1","minor":"34","gitVersion":"v1.34.0"}),
                    ),
                    "/api" => (
                        200,
                        json!({"kind":"APIVersions","apiVersion":"v1","versions":["v1"]}),
                    ),
                    "/apis" => (
                        200,
                        json!({"kind":"APIGroupList","apiVersion":"v1","groups":[]}),
                    ),
                    "/api/v1" => (
                        200,
                        json!({"kind":"APIResourceList","apiVersion":"v1","groupVersion":"v1","resources":[{"name":"configmaps","singularName":"configmap","namespaced":true,"kind":"ConfigMap","verbs":["get","list","create","update","patch","delete"]},{"name":"secrets","singularName":"secret","namespaced":true,"kind":"Secret","verbs":["get","list","create","update","delete"]}]}),
                    ),
                    "/openapi/v2" => (
                        200,
                        json!({"swagger":"2.0","info":{"title":"Kithscope task fixture","version":"v1"},"paths":{},"definitions":{"io.k8s.api.core.v1.ConfigMap":{"type":"object","x-kubernetes-group-version-kind":[{"group":"","version":"v1","kind":"ConfigMap"}],"properties":{"apiVersion":{"type":"string"},"kind":{"type":"string"},"metadata":{"type":"object"},"data":{"type":"object","additionalProperties":{"type":"string"}}}}}}),
                    ),
                    _ if method == http::Method::GET && path.ends_with("/secrets") => {
                        let values = objects
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|(key, object)| {
                                if !key.starts_with(&format!("{path}/")) {
                                    return false;
                                }
                                let url = reqwest::Url::parse(&format!(
                                    "http://fixture.invalid/?{query}"
                                ))
                                .unwrap();
                                let selector = url
                                    .query_pairs()
                                    .find(|(key, _)| key == "labelSelector")
                                    .map(|(_, value)| value.to_string())
                                    .unwrap_or_default();
                                let labels: BTreeMap<String, String> =
                                    serde_json::from_value(object["metadata"]["labels"].clone())
                                        .unwrap_or_default();
                                selector.is_empty()
                                    || selector.split(',').all(|term| {
                                        term.split_once('=').is_some_and(|(key, value)| {
                                            labels.get(key).map(String::as_str) == Some(value)
                                        })
                                    })
                            })
                            .map(|(_, value)| value.clone())
                            .collect::<Vec<_>>();
                        (
                            200,
                            json!({"kind":"SecretList","apiVersion":"v1","metadata":{"resourceVersion":"fixture"},"items":values}),
                        )
                    }
                    _ if method == http::Method::GET => objects
                        .lock()
                        .unwrap()
                        .get(&path)
                        .cloned()
                        .map(|v| (200, v))
                        .unwrap_or_else(|| (404, status(404))),
                    _ if method == http::Method::POST || method == http::Method::PUT => {
                        let mut object: Value = if data.starts_with(b"k8s\0") {
                            decode_kubernetes_body(&data, &path)
                        } else {
                            serde_json::from_slice(&data).unwrap()
                        };
                        let name = object["metadata"]["name"]
                            .as_str()
                            .unwrap_or("fixture")
                            .to_owned();
                        if let Some(ns) = path
                            .split("/namespaces/")
                            .nth(1)
                            .and_then(|s| s.split('/').next())
                        {
                            object["metadata"]["namespace"] = ns.into();
                        }
                        object["metadata"]["uid"] = format!("fixture-{name}").into();
                        object["metadata"]["resourceVersion"] = "fixture-version".into();
                        let key = if method == http::Method::POST {
                            format!("{path}/{name}")
                        } else {
                            path.clone()
                        };
                        if !query.contains("dryRun=All") {
                            objects.lock().unwrap().insert(key, object.clone());
                        }
                        (
                            if method == http::Method::POST {
                                201
                            } else {
                                200
                            },
                            object,
                        )
                    }
                    _ if method == http::Method::PATCH => {
                        let patch: Value = serde_json::from_slice(&data).unwrap();
                        let mut map = objects.lock().unwrap();
                        if let Some(object) = map.get_mut(&path) {
                            let mut next = object.clone();
                            merge_fixture(&mut next, &patch);
                            if !query.contains("dryRun=All") {
                                *object = next.clone();
                            }
                            (200, next)
                        } else {
                            (404, status(404))
                        }
                    }
                    _ if method == http::Method::DELETE => {
                        if !query.contains("dryRun=All") {
                            objects.lock().unwrap().remove(&path);
                        }
                        (
                            200,
                            json!({"apiVersion":"v1","kind":"Status","status":"Success"}),
                        )
                    }
                    _ => (404, status(404)),
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .header("content-type", "application/json")
                        .body(kube::client::Body::from(serde_json::to_vec(&body).unwrap()))
                        .unwrap(),
                )
            }
        });
        let client = kube::Client::new(service, "test");
        (
            Connection {
                client: client.clone(),
                log_client: client,
                id: "owned-real-helm-fixture".into(),
                context: "fixture".into(),
                endpoint: "original-fixture.invalid".into(),
                shell: None,
                epoch: 1,
                requests: Arc::new(Semaphore::new(4)),
                subscriptions: Arc::new(Semaphore::new(4)),
                log_streams: Arc::new(Semaphore::new(8)),
                budget: Default::default(),
            },
            calls,
        )
    }

    fn merge_fixture(target: &mut Value, patch: &Value) {
        if let (Some(target), Some(patch)) = (target.as_object_mut(), patch.as_object()) {
            for (key, value) in patch {
                if value.is_null() {
                    target.remove(key);
                } else if let Some(existing) = target.get_mut(key) {
                    merge_fixture(existing, value);
                } else {
                    target.insert(key.clone(), value.clone());
                }
            }
        } else {
            *target = patch.clone();
        }
    }

    // Helm's typed Secret storage uses Kubernetes' protobuf envelope. Decode only
    // fixture Secret/ConfigMap fields; production proxy forwards these bytes unchanged.
    fn decode_kubernetes_body(data: &[u8], path: &str) -> Value {
        fn varint(bytes: &[u8], at: &mut usize) -> u64 {
            let mut value = 0;
            let mut shift = 0;
            loop {
                let b = bytes[*at];
                *at += 1;
                value |= u64::from(b & 127) << shift;
                if b & 128 == 0 {
                    return value;
                }
                shift += 7;
                assert!(shift < 64);
            }
        }
        fn fields(bytes: &[u8]) -> Vec<(u64, Vec<u8>)> {
            let mut at = 0;
            let mut out = Vec::new();
            while at < bytes.len() {
                let tag = varint(bytes, &mut at);
                match tag & 7 {
                    2 => {
                        let len = varint(bytes, &mut at) as usize;
                        let end = at + len;
                        out.push((tag >> 3, bytes[at..end].to_vec()));
                        at = end;
                    }
                    0 => {
                        varint(bytes, &mut at);
                    }
                    1 => at += 8,
                    5 => at += 4,
                    _ => panic!("Invalid fixture protobuf wire type"),
                }
            }
            out
        }
        fn get(fields: &[(u64, Vec<u8>)], number: u64) -> Vec<u8> {
            fields
                .iter()
                .find(|(n, _)| *n == number)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        }
        fn text(bytes: Vec<u8>) -> String {
            String::from_utf8(bytes).unwrap()
        }
        let envelope = fields(&data[4..]);
        let object = fields(&get(&envelope, 2));
        let metadata = fields(&get(&object, 1));
        let mut meta = json!({"name":text(get(&metadata,1)),"namespace":text(get(&metadata,3))});
        for (number, name) in [(11, "labels"), (12, "annotations")] {
            let mut values = serde_json::Map::new();
            for (_, raw) in metadata.iter().filter(|(n, _)| *n == number) {
                let pair = fields(raw);
                values.insert(text(get(&pair, 1)), text(get(&pair, 2)).into());
            }
            meta[name] = values.into();
        }
        let secret = path.contains("/secrets");
        let mut values = serde_json::Map::new();
        for (_, raw) in object.iter().filter(|(n, _)| *n == 2) {
            let pair = fields(raw);
            let value = get(&pair, 2);
            values.insert(
                text(get(&pair, 1)),
                if secret {
                    base64::engine::general_purpose::STANDARD.encode(value)
                } else {
                    text(value)
                }
                .into(),
            );
        }
        let mut result = json!({"apiVersion":"v1","kind":if secret{"Secret"}else{"ConfigMap"},"metadata":meta,"data":values});
        if secret {
            result["type"] = text(get(&object, 3)).into();
        }
        result
    }

    // Minimal task-owned OpenAPI protobuf using the upstream gnostic-models
    // openapiv2/OpenAPIv2.proto field numbers. Exercises Helm's real validator.
    pub(crate) fn openapi() -> Vec<u8> {
        fn varint(mut n: usize) -> Vec<u8> {
            let mut result = Vec::new();
            while n >= 128 {
                result.push((n as u8) | 128);
                n >>= 7;
            }
            result.push(n as u8);
            result
        }
        fn field(n: usize, bytes: &[u8]) -> Vec<u8> {
            [varint((n << 3) | 2), varint(bytes.len()), bytes.to_vec()].concat()
        }
        fn scalar(kind: &str) -> Vec<u8> {
            field(22, &field(1, kind.as_bytes()))
        }
        fn named(name: &str, schema: &[u8]) -> Vec<u8> {
            [field(1, name.as_bytes()), field(2, schema)].concat()
        }
        let any_object = [scalar("object"), field(21, &[16, 1])].concat();
        let data = [scalar("object"), field(21, &field(1, &scalar("string")))].concat();
        let properties = [
            field(1, &named("apiVersion", &scalar("string"))),
            field(1, &named("kind", &scalar("string"))),
            field(1, &named("metadata", &any_object)),
            field(1, &named("data", &data)),
        ]
        .concat();
        let extension = [
            field(1, b"x-kubernetes-group-version-kind"),
            field(
                2,
                &field(2, br#"[{"group":"","version":"v1","kind":"ConfigMap"}]"#),
            ),
        ]
        .concat();
        let schema = [
            scalar("object"),
            field(25, &properties),
            field(31, &extension),
        ]
        .concat();
        [
            field(1, b"2.0"),
            field(
                2,
                &[field(1, b"Kithscope task fixture"), field(2, b"v1")].concat(),
            ),
            field(8, &[]),
            field(
                9,
                &field(1, &named("io.k8s.api.core.v1.ConfigMap", &schema)),
            ),
        ]
        .concat()
    }

    #[tokio::test]
    #[ignore = "selected task-owned Helm3.22.1 only; injects write failures in owned protocol fixture, never a cluster"]
    async fn owned_helm3_write_retry_after_is_not_replayed() {
        let path = std::fs::canonicalize(PathBuf::from(
            std::env::var_os("KITHSCOPE_OWNED_HELM").expect("explicit task-owned Helm required"),
        ))
        .unwrap();
        let expected = std::fs::canonicalize(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../.tools/helm-backend-v3.22.1/helm"),
        )
        .unwrap();
        assert_eq!(path, expected);
        let digest = hash_file(&path, MAX_CHART).unwrap();
        assert_eq!(
            digest,
            "b9fa0498b0eef0a2ff912c98fd6bbaba1b9e2c7a6e42063e406f1e4676272db9"
        );
        let executable = HelmExecutable::trust(path, digest).await.unwrap();
        // The selected executable's embedded Go build info pins client-go
        // v0.37.1. rest/request.go defaults to10 retries; with_retry.go accepts
        // write429/5xx with Retry-After when the typed body is resettable.
        // https://github.com/kubernetes/client-go/blob/v0.37.1/rest/with_retry.go
        for code in [409_u16, 429, 503, 408, 0] {
            let (mut connection, _) = fixture();
            let base = connection.client.clone();
            let writes = Arc::new(AtomicUsize::new(0));
            let recorded = writes.clone();
            connection.client = Client::new(
                tower::service_fn(move |request: http::Request<kube::client::Body>| {
                    let base = base.clone();
                    let recorded = recorded.clone();
                    async move {
                        if request.method() == http::Method::POST
                            && !request
                                .uri()
                                .query()
                                .unwrap_or_default()
                                .contains("dryRun=All")
                            && request.uri().path()
                                == if code == 409 {
                                    "/api/v1/namespaces/test/configmaps"
                                } else {
                                    "/api/v1/namespaces/test/secrets"
                                }
                        {
                            recorded.fetch_add(1, Ordering::SeqCst);
                            if code == 0 {
                                return Err(kube::Error::Service(Box::new(std::io::Error::new(
                                    std::io::ErrorKind::ConnectionReset,
                                    "synthetic response loss",
                                ))));
                            }
                            return Ok(http::Response::builder().status(code).header(http::header::RETRY_AFTER,"0").header(http::header::CONTENT_TYPE,"application/json").body(kube::client::Body::from(serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":if code==429{"TooManyRequests"}else if code==409{"Conflict"}else{"SyntheticFailure"},"code":code})).unwrap())).unwrap());
                        }
                        base.send(request).await
                    }
                }),
                "test",
            );
            let service = HelmService::new(connection, executable.clone())
                .await
                .unwrap();
            let workspace = Workspace::new().unwrap();
            std::fs::create_dir(workspace.path.join("templates")).unwrap();
            workspace
                .write(
                    "Chart.yaml",
                    b"apiVersion: v2\nname: fixture\nversion: 1.0.0\n",
                )
                .unwrap();
            workspace.write("templates/configmap.yaml",b"apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fixture\n  namespace: test\ndata:\n  value: fixed\n").unwrap();
            service
                .run(
                    vec![
                        "package".into(),
                        workspace.path.to_string_lossy().into_owned(),
                        "--destination".into(),
                        workspace.path.to_string_lossy().into_owned(),
                    ],
                    None,
                    None,
                )
                .await
                .unwrap();
            let chart = service
                .import_chart(workspace.path.join("fixture-1.0.0.tgz"))
                .await
                .unwrap();
            let preview = service
                .prepare(
                    "test",
                    "fixture",
                    HelmOperation::Install {
                        chart,
                        values: "{}\n".into(),
                    },
                )
                .await
                .unwrap();
            let error = preview.apply().await.unwrap_err();
            println!(
                "selected Helm write failure: code={} forwarded_posts={} kind={:?} uncertain={}",
                code,
                writes.load(Ordering::SeqCst),
                error.kind,
                error.message.contains("may already have changed")
            );
            assert_eq!(
                writes.load(Ordering::SeqCst),
                1,
                "Helm must not replay a reviewed write within one apply, even when Retry-After is present"
            );
            assert_eq!(
                error.kind,
                match code {
                    429 => ErrorKind::RateLimited,
                    409 => ErrorKind::Conflict,
                    _ => ErrorKind::Offline,
                }
            );
            if code >= 500 || code == 408 || code == 0 {
                assert!(
                    error.message.contains("may already have changed"),
                    "ambiguous write response requires original release observation"
                );
            }
            assert!(preview.apply().await.is_err());
            assert_eq!(writes.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    #[ignore = "selected task-owned Helm3.22.1 only; owned read429 protocol fixture, never a cluster"]
    async fn owned_helm3_read_retry_after_remains_available() {
        let path = std::fs::canonicalize(PathBuf::from(
            std::env::var_os("KITHSCOPE_OWNED_HELM").expect("explicit task-owned Helm required"),
        ))
        .unwrap();
        assert_eq!(
            path,
            std::fs::canonicalize(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../.tools/helm-backend-v3.22.1/helm")
            )
            .unwrap()
        );
        let digest = hash_file(&path, MAX_CHART).unwrap();
        assert_eq!(
            digest,
            "b9fa0498b0eef0a2ff912c98fd6bbaba1b9e2c7a6e42063e406f1e4676272db9"
        );
        let executable = HelmExecutable::trust(path, digest).await.unwrap();
        let (mut connection, _) = fixture();
        let base = connection.client.clone();
        let reads = Arc::new(AtomicUsize::new(0));
        let calls = reads.clone();
        connection.client = Client::new(
            tower::service_fn(move |request: http::Request<kube::client::Body>| {
                let base = base.clone();
                let calls = calls.clone();
                async move {
                    if request.method() == http::Method::GET
                        && request.uri().path() == "/api/v1/namespaces/test/secrets"
                        && calls.fetch_add(1, Ordering::SeqCst) == 0
                    {
                        return Ok(http::Response::builder().status(429).header(http::header::RETRY_AFTER,"0").body(kube::client::Body::from(br#"{"apiVersion":"v1","kind":"Status","status":"Failure","reason":"TooManyRequests","code":429}"#.to_vec())).unwrap());
                    }
                    base.send(request).await
                }
            }),
            "test",
        );
        let service = HelmService::new(connection, executable).await.unwrap();
        assert_eq!(service.list(Some("test")).await.unwrap(), json!([]));
        assert_eq!(
            reads.load(Ordering::SeqCst),
            2,
            "read Retry-After still reaches client-go unchanged"
        );
    }

    pub(crate) async fn owned_helm_executable() -> HelmExecutable {
        let selected = std::fs::canonicalize(
            std::env::var_os("KITHSCOPE_OWNED_HELM").expect("explicit task-owned Helm required"),
        )
        .unwrap();
        let expected = std::fs::canonicalize(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../.tools/helm-backend-v3.22.1/helm"),
        )
        .unwrap();
        assert_eq!(selected, expected);
        HelmExecutable::trust(
            selected,
            "b9fa0498b0eef0a2ff912c98fd6bbaba1b9e2c7a6e42063e406f1e4676272db9".into(),
        )
        .await
        .unwrap()
    }

    pub(crate) async fn second_helm() -> Option<HelmExecutable> {
        let path = std::env::var_os("KITHSCOPE_OWNED_HELM_SECOND")?;
        let digest = std::env::var("KITHSCOPE_OWNED_HELM_SECOND_SHA256")
            .expect("explicit reviewed digest for second Helm");
        Some(
            HelmExecutable::trust(std::fs::canonicalize(path).unwrap(), digest)
                .await
                .unwrap(),
        )
    }

    #[tokio::test]
    #[ignore = "uses the pinned task-owned Helm and optional explicitly checksum-selected second Helm against in-memory Kubernetes"]
    async fn owned_helm3_real_process_discovery_preview_apply_release_history() {
        lifecycle_on_fixture(owned_helm_executable().await, true).await;
        if let Some(executable) = second_helm().await {
            lifecycle_on_fixture(executable, false).await;
        }
    }

    #[tokio::test]
    async fn release_member_review_pins_rollback_and_uninstall_requests() {
        let path = "/api/v1/namespaces/test/configmaps/member";
        let member = json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"member","namespace":"test"},"data":{"color":"blue"}});
        let mut live = member.clone();
        live["metadata"]["annotations"] =
            json!({"meta.helm.sh/release-name":"release", "meta.helm.sh/release-namespace":"test"});
        live["metadata"]["labels"] = json!({"app.kubernetes.io/managed-by":"Helm"});
        live["metadata"]["uid"] = "first".into();
        live["metadata"]["resourceVersion"] = "v1".into();
        let objects = Arc::new(Mutex::new(BTreeMap::from([(path.into(), live)])));
        let (connection, _) = fixture_with_objects(objects.clone());
        let previous = json!({"manifest":serde_saphyr::to_string(&member).unwrap()});
        for removing in [false, true] {
            let mut desired = member.clone();
            desired["data"]["color"] = "green".into();
            let next = json!({"manifest": if removing { String::new() } else { serde_saphyr::to_string(&desired).unwrap() }});
            let mut review = ReviewedRelease::new("test", "release", 2, &next).unwrap();
            objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] = "first".into();
            for owner in [json!("other-release"), Value::Null] {
                objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["annotations"]["meta.helm.sh/release-name"] =
                    owner;
                let err = review
                    .preview_resources(&connection, &previous, &next)
                    .await
                    .unwrap_err();
                assert_eq!(err.kind, ErrorKind::Conflict);
                assert!(err.message.contains("ownership"));
                assert_eq!(objects.lock().unwrap()[path]["data"]["color"], "blue");
            }
            objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["annotations"]["meta.helm.sh/release-name"] =
                "release".into();
            let (before, after) = review
                .preview_resources(&connection, &previous, &next)
                .await
                .unwrap();
            assert!(before.contains("member"));
            assert_eq!(after.is_empty(), removing);
            let method = if removing {
                http::Method::DELETE
            } else {
                http::Method::PATCH
            };
            let (parts, _) = http::Request::builder()
                .method(method)
                .uri(path)
                .body(())
                .unwrap()
                .into_parts();
            let bytes = review.pin_write(&parts, b"{}").unwrap().unwrap();
            let pinned: Value = serde_json::from_slice(&bytes).unwrap();
            let precondition = if removing {
                &pinned["preconditions"]
            } else {
                &pinned["metadata"]
            };
            assert_eq!(precondition, &json!({"uid":"first","resourceVersion":"v1"}));
            objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] =
                "replacement".into();
            assert_eq!(
                review
                    .recheck_resources(&connection)
                    .await
                    .unwrap_err()
                    .kind,
                ErrorKind::Conflict
            );
        }
    }

    async fn lifecycle_on_fixture(executable: HelmExecutable, keep_history: bool) {
        let objects = Arc::new(Mutex::new(BTreeMap::new()));
        let (connection, calls) = fixture_with_objects(objects.clone());
        let service = HelmService::new(connection, executable).await.unwrap();
        let workspace = Arc::new(Workspace::new().unwrap());
        std::fs::create_dir(workspace.path.join("templates")).unwrap();
        workspace
            .write(
                "Chart.yaml",
                b"apiVersion: v2\nname: fixture\nversion: 1.0.0\n",
            )
            .unwrap();
        workspace.write("templates/configmap.yaml",b"apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fixture\n  namespace: test\ndata:\n  value: '{{ .Values.value }}'\n").unwrap();
        service
            .run(
                vec![
                    "package".into(),
                    workspace.path.to_string_lossy().into_owned(),
                    "--destination".into(),
                    workspace.path.to_string_lossy().into_owned(),
                ],
                None,
                None,
            )
            .await
            .unwrap();
        let chart = service
            .import_chart(workspace.path.join("fixture-1.0.0.tgz"))
            .await
            .unwrap();
        assert_eq!(
            service.chart_metadata(&chart).await.unwrap()["name"],
            "fixture"
        );
        assert!(
            service
                .run(
                    vec![
                        "template".into(),
                        "fixture".into(),
                        chart.path.to_string_lossy().into_owned(),
                        "--set".into(),
                        "value=rendered".into()
                    ],
                    Some("test"),
                    None
                )
                .await
                .unwrap()
                .contains("rendered")
        );
        assert_eq!(service.list(Some("test")).await.unwrap(), json!([]));
        let preview = service
            .prepare(
                "test",
                "fixture",
                HelmOperation::Install {
                    chart: chart.clone(),
                    values: "value: reviewed\n".into(),
                },
            )
            .await
            .unwrap();
        assert!(preview.review.contains("ConfigMap"));
        preview.apply().await.unwrap();
        let details = service.details("test", "fixture").await.unwrap();
        assert_eq!(details["name"], "fixture");
        assert_eq!(
            service
                .history("test", "fixture")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(
            service
                .values("test", "fixture", None)
                .await
                .unwrap()
                .contains("reviewed")
        );
        assert!(
            service
                .manifests("test", "fixture", None)
                .await
                .unwrap()
                .contains("reviewed")
        );
        let upgrade = service
            .prepare(
                "test",
                "fixture",
                HelmOperation::Upgrade {
                    chart,
                    values: "value: upgraded\n".into(),
                },
            )
            .await
            .unwrap();
        upgrade.apply().await.unwrap();
        assert_eq!(
            service
                .history("test", "fixture")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let path = "/api/v1/namespaces/test/configmaps/fixture";
        let owner_key = "meta.helm.sh/release-name";
        objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["annotations"][owner_key] =
            "other-release".into();
        for op in [
            HelmOperation::Rollback { revision: 1 },
            HelmOperation::Uninstall { keep_history },
        ] {
            let error = service.prepare("test", "fixture", op).await.err().unwrap();
            assert_eq!(error.kind, ErrorKind::Conflict, "{error:?}");
            assert!(error.message.contains("ownership"));
            assert_eq!(objects.lock().unwrap()[path]["data"]["value"], "upgraded");
        }
        assert_eq!(
            service
                .history("test", "fixture")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["annotations"][owner_key] =
            "fixture".into();
        let rollback = service
            .prepare("test", "fixture", HelmOperation::Rollback { revision: 1 })
            .await
            .unwrap();
        assert!(
            rollback.prior_review.contains("ConfigMap") && rollback.review.contains("ConfigMap")
        );
        objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] = "replacement-1".into();
        assert_eq!(
            rollback.apply().await.unwrap_err().kind,
            ErrorKind::Conflict
        );
        assert_eq!(objects.lock().unwrap()[path]["data"]["value"], "upgraded");
        let rollback = service
            .prepare("test", "fixture", HelmOperation::Rollback { revision: 1 })
            .await
            .unwrap();
        rollback.apply().await.unwrap();
        assert!(
            service
                .values("test", "fixture", None)
                .await
                .unwrap()
                .contains("reviewed")
        );
        let uninstall = service
            .prepare("test", "fixture", HelmOperation::Uninstall { keep_history })
            .await
            .unwrap();
        assert!(uninstall.prior_review.contains("ConfigMap") && uninstall.review.is_empty());
        objects.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] = "replacement-2".into();
        assert_eq!(
            uninstall.apply().await.unwrap_err().kind,
            ErrorKind::Conflict
        );
        assert_eq!(
            objects.lock().unwrap()[path]["metadata"]["uid"],
            "replacement-2"
        );
        let uninstall = service
            .prepare("test", "fixture", HelmOperation::Uninstall { keep_history })
            .await
            .unwrap();
        uninstall.apply().await.unwrap();
        if keep_history {
            assert_eq!(
                service
                    .details("test", "fixture")
                    .await
                    .unwrap()
                    .pointer("/info/status")
                    .and_then(Value::as_str),
                Some("uninstalled")
            );
        } else {
            assert!(
                objects
                    .lock()
                    .unwrap()
                    .keys()
                    .all(|p| !p.contains("sh.helm.release.v1.fixture."))
            );
        }
        assert!(calls.load(Ordering::SeqCst) > 20);
    }
    #[tokio::test]
    #[ignore = "requires explicitly selected task-owned Helm; in-memory Kubernetes fixture only"]
    async fn owned_helm_changed_render_is_rejected_before_the_first_persisted_write() {
        reject_changed_render(owned_helm_executable().await).await;
        if let Some(executable) = second_helm().await {
            reject_changed_render(executable).await;
        }
    }

    async fn reject_changed_render(executable: HelmExecutable) {
        let (connection, _) = fixture();
        let service = HelmService::new(connection, executable).await.unwrap();
        let workspace = Workspace::new().unwrap();
        std::fs::create_dir(workspace.path.join("templates")).unwrap();
        workspace
            .write(
                "Chart.yaml",
                b"apiVersion: v2\nname: changing\nversion: 1.0.0\n",
            )
            .unwrap();
        workspace.write("templates/cm.yaml", b"apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: changing\ndata:\n  seed: '{{ randAlphaNum 32 }}'\n").unwrap();
        service
            .run(
                vec![
                    "package".into(),
                    workspace.path.display().to_string(),
                    "--destination".into(),
                    workspace.path.display().to_string(),
                ],
                None,
                None,
            )
            .await
            .unwrap();
        let chart = service
            .import_chart(workspace.path.join("changing-1.0.0.tgz"))
            .await
            .unwrap();
        let preview = service
            .prepare(
                "test",
                "changing",
                HelmOperation::Install {
                    chart,
                    values: String::new(),
                },
            )
            .await
            .unwrap();
        let error = preview.apply().await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict, "{error}");
        assert!(!error.message.contains("may already"));
        assert!(
            service
                .list(Some("test"))
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    struct RegistryFixture {
        child: std::process::Child,
    }
    impl Drop for RegistryFixture {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    #[tokio::test]
    #[ignore = "requires explicit checksum-verified task-owned KITHSCOPE_OWNED_HELM; starts owned loopback HTTPS repository/OCI fixture only"]
    async fn owned_helm3_authenticated_https_repository_and_oci_chart_workflows() {
        let path = std::fs::canonicalize(
            std::env::var("KITHSCOPE_OWNED_HELM").expect("explicit task-owned Helm path required"),
        )
        .unwrap();
        assert!(path.ends_with(".tools/helm-backend-v3.22.1/helm"));
        let digest = hash_file(&path, MAX_CHART).unwrap();
        let executable = HelmExecutable::trust(path, digest).await.unwrap();
        let (connection, _) = fixture();
        let service = HelmService::new(connection, executable).await.unwrap();
        let workspace = Arc::new(Workspace::new().unwrap());
        std::fs::create_dir(workspace.path.join("templates")).unwrap();
        workspace
            .write(
                "Chart.yaml",
                b"apiVersion: v2\nname: fixture\nversion: 1.0.0\n",
            )
            .unwrap();
        workspace
            .write(
                "templates/configmap.yaml",
                b"apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fixture\n",
            )
            .unwrap();
        service
            .run(
                vec![
                    "package".into(),
                    workspace.path.to_string_lossy().into_owned(),
                    "--destination".into(),
                    workspace.path.to_string_lossy().into_owned(),
                ],
                None,
                None,
            )
            .await
            .unwrap();
        let archive = workspace.path.join("fixture-1.0.0.tgz");
        let expected = hash_file(&archive, MAX_CHART).unwrap();
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-api/helm_registry_fixture.py");
        let child = std::process::Command::new("python3")
            .arg(script)
            .arg(&workspace.path)
            .arg(archive)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let _server = RegistryFixture { child };
        let ready = workspace.path.join("ready.json");
        tokio::time::timeout(Duration::from_secs(15), async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let info: Value = serde_json::from_slice(&std::fs::read(ready).unwrap()).unwrap();
        let endpoint = info["endpoint"].as_str().unwrap();
        let registry = info["registry"].as_str().unwrap();
        let ca = std::fs::read(workspace.path.join("ca.crt")).unwrap();
        assert!(
            service
                .add_repository_with_credentials(
                    "owned",
                    &format!("{endpoint}/repo"),
                    Some("fixture-user".into()),
                    Some("wrong-fixture-password".into()),
                    Some(ca.clone())
                )
                .await
                .is_err()
        );
        service
            .add_repository_with_credentials(
                "owned",
                &format!("{endpoint}/repo"),
                Some("fixture-user".into()),
                Some("fixture-password".into()),
                Some(ca.clone()),
            )
            .await
            .unwrap();
        let repositories = service.repositories().await.unwrap();
        assert!(!repositories.to_string().contains("fixture-password"));
        assert_eq!(
            service
                .search_charts("owned/fixture")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let chart = service.pull_chart("owned/fixture", "1.0.0").await.unwrap();
        assert_eq!(chart.sha256, expected);
        assert!(
            service
                .registry_login_with_ca(
                    registry,
                    "fixture-user",
                    "wrong-fixture-password",
                    Some(ca.clone())
                )
                .await
                .is_err()
        );
        assert!(service.registries().await.unwrap().is_empty());
        // Without credentials the pull says the registry wants them (the CA
        // the refused login wrote is trusted so TLS is not the failure).
        let ca_path = service
            .inner
            .workspace
            .path
            .join(format!("registry-ca-{:x}.pem", Sha256::digest(&ca)));
        service
            .inner
            .registry_cas
            .lock()
            .unwrap()
            .insert(registry.to_ascii_lowercase(), ca_path);
        let Err(denied) = service
            .pull_chart(&format!("oci://{registry}/fixture"), "1.0.0")
            .await
        else {
            panic!("an unauthenticated pull succeeded");
        };
        eprintln!("Unauthorized pull: {}", denied.message);
        assert_eq!(denied.kind, ErrorKind::Authentication, "{denied:?}");
        service
            .registry_login_with_ca(registry, "fixture-user", "fixture-password", Some(ca))
            .await
            .unwrap();
        assert_eq!(
            service.registries().await.unwrap(),
            vec![registry.to_owned()]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(service.registry_config())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "registry config mode {mode:o}");
            let directory = std::fs::metadata(&service.inner.workspace.path)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(directory & 0o777, 0o700);
        }
        let chart = service
            .pull_chart(&format!("oci://{registry}/fixture"), "1.0.0")
            .await
            .unwrap();
        assert_eq!(chart.sha256, expected);
        service.registry_logout(registry).await.unwrap();
        assert!(service.registries().await.unwrap().is_empty());
        // Keys Helm 3.22.1 keeps (Docker Hub's, one in mixed case, one with
        // a scheme and path) are listed by host and signed out of for real.
        std::fs::write(
            service.registry_config(),
            br#"{"auths":{"https://index.docker.io/v1/":{"auth":"eDp5"},"Registry.Test:5000":{"auth":"eDp5"},"https://legacy.test/v2/":{"auth":"eDp5"}}}"#,
        )
        .unwrap();
        assert_eq!(
            service.registries().await.unwrap(),
            vec!["docker.io", "legacy.test", "registry.test:5000"]
        );
        for host in ["docker.io", "registry.test:5000", "legacy.test"] {
            service.registry_logout(host).await.unwrap();
        }
        assert!(service.registries().await.unwrap().is_empty());
        service.remove_repository("owned").await.unwrap();
        let stats: Value =
            serde_json::from_slice(&std::fs::read(workspace.path.join("stats.json")).unwrap())
                .unwrap();
        assert!(stats["repo"].as_u64().unwrap() > 1);
        assert!(stats["oci"].as_u64().unwrap() > 1);
        assert!(stats["denied"].as_u64().unwrap() > 0);
    }
}

#[cfg(all(test, unix))]
mod workspace_recovery_tests {
    use super::*;
    #[test]
    fn recover_after_process_exit_without_removing_active_or_unrelated_files() {
        const CHILD: &str = "KITHSCOPE_TEST_ABANDON_HELM";
        if let Some(root) = std::env::var_os(CHILD) {
            let abandoned = Workspace::new_in(Path::new(&root)).unwrap();
            abandoned
                .write("registry.json", b"synthetic credential")
                .unwrap();
            std::process::exit(0);
        }
        let temp = Workspace::new().unwrap();
        let root = temp.path.join("workspaces");
        let active = Workspace::new_in(&root).unwrap();
        let live = active.write("values.yaml", b"synthetic value").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","ecosystem::helm::workspace_recovery_tests::recover_after_process_exit_without_removing_active_or_unrelated_files"])
            .env(CHILD, &root).status().unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        let link = root.join(format!("session-{}", "c".repeat(64)));
        std::os::unix::fs::symlink(&temp.path, &link).unwrap();
        reclaim_in(&root).unwrap();
        assert!(live.exists());
        assert!(link.is_symlink());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    }
}
