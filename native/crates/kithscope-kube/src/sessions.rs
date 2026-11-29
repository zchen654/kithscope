//! Original-target terminal and forwarding sessions, and workload Pod resolution.
//! No session reconnects or replays input implicitly. Name-addressed Kubernetes
//! streaming endpoints have a residual UID-check/open race; checks before/after
//! opening and while active detect observed replacement rather than claiming atomicity.
use super::*;
use futures::SinkExt;
use kube::api::{AttachParams, AttachedProcess, TerminalSize};
use serde_json::Value;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt};

pub(crate) const SESSION_QUEUE: usize = 64;
pub const SESSION_CHUNK: usize = 4096;

#[derive(Clone, Debug)]
pub struct PodSessionTarget {
    pub target: Target,
    pub container: String,
}
#[derive(Clone, Debug)]
pub enum TerminalMode {
    Exec(Vec<String>),
    Attach,
}
#[derive(Clone, Debug)]
pub struct TerminalRequest {
    pub target: PodSessionTarget,
    pub mode: TerminalMode,
    pub tty: bool,
    pub stdin: bool,
}
#[derive(Debug)]
pub enum TerminalInput {
    Bytes(Vec<u8>),
    Resize { width: u16, height: u16 },
    CloseStdin,
}
#[derive(Clone, Debug)]
pub enum TerminalEvent {
    Connected,
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exit { success: bool, code: Option<i32> },
    End,
    Error(Error),
}
pub struct TerminalSession {
    pub original: PodSessionTarget,
    input: mpsc::Sender<TerminalInput>,
    pub events: mpsc::Receiver<TerminalEvent>,
    task: JoinHandle<()>,
}
impl TerminalSession {
    /// Enqueue once without waiting; used by bounded frontend service commands.
    pub fn try_send(&self, input: TerminalInput) -> Result<(), Error> {
        if matches!(&input,TerminalInput::Bytes(bytes) if bytes.len()>SESSION_CHUNK) {
            return Err(err(ErrorKind::Capacity, "Terminal input exceeds4096bytes."));
        }
        self.input.try_send(input).map_err(|_| {
            err(
                ErrorKind::Capacity,
                "Terminal input queue is full or closed; input was not replayed.",
            )
        })
    }

    #[cfg(test)]
    pub(crate) fn cancel(&self) {
        self.task.abort();
    }
    #[cfg(test)]
    pub(crate) async fn send(&self, input: TerminalInput) -> Result<(), Error> {
        if matches!(&input, TerminalInput::Bytes(bytes) if bytes.len() > SESSION_CHUNK) {
            return Err(err(
                ErrorKind::Capacity,
                "Terminal input exceeds the 4096-byte chunk limit.",
            ));
        }
        self.input.send(input).await.map_err(|_| {
            err(
                ErrorKind::Cancelled,
                "Terminal session ended; input was not replayed.",
            )
        })
    }
}
impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Connection {
    async fn session_pod(&self, target: &PodSessionTarget) -> Result<Pod, Error> {
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        self.check_target(&target.target)?;
        if target.target.kind != Kind::Pods {
            return Err(err(
                ErrorKind::Configuration,
                "Session target must be a resolved Pod.",
            ));
        }
        let api: Api<Pod> = Api::namespaced(self.client.clone(), &target.target.namespace);
        let pod = bounded_request(api.get(&target.target.name))
            .await
            .map_err(api_error)?;
        ensure_uid(&pod.metadata, &target.target.uid)?;
        let exists = pod.spec.as_ref().is_some_and(|spec| {
            spec.containers
                .iter()
                .chain(spec.init_containers.iter().flatten())
                .any(|c| c.name == target.container)
                || spec
                    .ephemeral_containers
                    .iter()
                    .flatten()
                    .any(|c| c.name == target.container)
        });
        if !exists {
            return Err(err(
                ErrorKind::NotFound,
                "Choose a container in the original Pod.",
            ));
        }
        Ok(pod)
    }
    pub fn terminal(&self, request: TerminalRequest) -> TerminalSession {
        let original = request.target.clone();
        let (input, rx) = mpsc::channel(SESSION_QUEUE);
        let (tx, events) = mpsc::channel(SESSION_QUEUE);
        let connection = self.clone();
        let task = tokio::spawn(async move {
            let result = connection.run_terminal(request, rx, &tx).await;
            let event = result
                .err()
                .map_or(TerminalEvent::End, TerminalEvent::Error);
            let _ = tx.send(event).await;
        });
        TerminalSession {
            original,
            input,
            events,
            task,
        }
    }
    async fn run_terminal(
        &self,
        request: TerminalRequest,
        mut input: mpsc::Receiver<TerminalInput>,
        tx: &mpsc::Sender<TerminalEvent>,
    ) -> Result<(), Error> {
        let _slot = self
            .log_streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| err(ErrorKind::Capacity, "Connection session limit reached."))?;
        if let TerminalMode::Exec(command) = &request.mode
            && (command.is_empty()
                || command.len() > 128
                || command.iter().map(String::len).sum::<usize>() > 16 * 1024
                || command.iter().any(|s| s.contains('\0')))
        {
            return Err(err(
                ErrorKind::Validation,
                "Choose a bounded explicit executable and argument vector.",
            ));
        }
        self.session_pod(&request.target).await?;
        let params = AttachParams {
            container: Some(request.target.container.clone()),
            stdin: request.stdin,
            stdout: true,
            stderr: !request.tty,
            tty: request.tty,
            max_stdin_buf_size: Some(SESSION_CHUNK),
            max_stdout_buf_size: Some(SESSION_CHUNK),
            max_stderr_buf_size: Some(SESSION_CHUNK),
        };
        // The upgraded socket must survive an idle prompt. The ordinary HTTP
        // client's read deadline also applies after WebSocket upgrade. Reuse
        // the accepted streaming transport; setup and identity GETs remain
        // bounded by bounded_request/session_pod.
        let api: Api<Pod> =
            Api::namespaced(self.log_client.clone(), &request.target.target.namespace);
        let mut attached: AttachedProcess = match &request.mode {
            TerminalMode::Exec(command) => {
                bounded_request(api.exec(&request.target.target.name, command.clone(), &params))
                    .await
            }
            TerminalMode::Attach => {
                bounded_request(api.attach(&request.target.target.name, &params)).await
            }
        }
        .map_err(api_error)?;
        self.session_pod(&request.target).await?;
        let mut stdin = attached.stdin();
        let mut stdout = attached.stdout();
        let mut stderr = attached.stderr();
        let mut resize = attached.terminal_size();
        let status = attached.take_status();
        let mut status = Box::pin(async move {
            match status {
                Some(future) => future.await,
                None => std::future::pending().await,
            }
        });
        tx.send(TerminalEvent::Connected)
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Terminal reader closed."))?;
        let mut pumps = tokio::task::JoinSet::new();
        pumps.spawn(async move {
            while let Some(item) = input.recv().await {
                match item {
                    TerminalInput::Bytes(bytes) => {
                        if bytes.len() > SESSION_CHUNK {
                            return Err(err(
                                ErrorKind::Capacity,
                                "Terminal input chunk exceeds its bound.",
                            ));
                        }
                        if let Some(writer) = stdin.as_mut() {
                            writer.write_all(&bytes).await.map_err(|_| {
                                err(
                                    ErrorKind::Offline,
                                    "Terminal stdin disconnected; input was not replayed.",
                                )
                            })?;
                        } else {
                            return Err(err(ErrorKind::Validation, "Terminal stdin is closed."));
                        }
                    }
                    TerminalInput::Resize { width, height } => {
                        if width == 0 || height == 0 {
                            return Err(err(
                                ErrorKind::Validation,
                                "Terminal dimensions must be nonzero.",
                            ));
                        }
                        if let Some(writer) = resize.as_mut() {
                            writer
                                .send(TerminalSize { width, height })
                                .await
                                .map_err(|_| {
                                    err(ErrorKind::Offline, "Terminal resize channel closed.")
                                })?;
                        } else {
                            return Err(err(
                                ErrorKind::Validation,
                                "Resize requires a TTY session.",
                            ));
                        }
                    }
                    TerminalInput::CloseStdin => {
                        if let Some(mut writer) = stdin.take() {
                            let _ = writer.shutdown().await;
                        }
                    }
                }
            }
            Ok::<(), Error>(())
        });
        let mut out = [0; SESSION_CHUNK];
        let mut errors = [0; SESSION_CHUNK];
        let mut identity = tokio::time::interval(Duration::from_secs(2));
        let mut exited = false;
        let mut exit = None;
        loop {
            if exited && stdout.is_none() && stderr.is_none() {
                // The status future also resolves to None when the WebSocket
                // worker fails or closes without a remote Status. Inspect that
                // worker after draining output; EOF never proves exit success.
                let joined = attached.join().await;
                #[cfg(test)]
                eprintln!(
                    "terminal transport evidence: joined_ok={} exit_event_present={}",
                    joined.is_ok(),
                    exit.is_some()
                );
                joined.map_err(|_|err(ErrorKind::Offline,"Terminal transport ended with an error. The remote exit status is unknown; input was not replayed."))?;
                let event=exit.ok_or_else(||err(ErrorKind::Offline,"Terminal transport closed without a recognized remote exit status. Command completion is unknown; input was not replayed."))?;
                let _ = tx.send(event).await;
                return Ok(());
            }
            tokio::select! {
                _ = tx.closed() => return Ok(()),
                _ = identity.tick(), if !exited => { self.session_pod(&request.target).await?; },
                Some(pump) = pumps.join_next(), if !pumps.is_empty() => { pump.map_err(|_|err(ErrorKind::Cancelled,"Terminal input task ended."))??; },
                read = async { match stdout.as_mut() { Some(reader) => reader.read(&mut out).await, None => std::future::pending().await } } => {
                    let count = read.map_err(|_| err(ErrorKind::Offline, "Terminal stdout disconnected."))?;
                    if count == 0 { stdout = None; } else { publish_terminal(tx, TerminalEvent::Stdout(out[..count].to_vec())).await?; }
                },
                read = async { match stderr.as_mut() { Some(reader) => reader.read(&mut errors).await, None => std::future::pending().await } } => {
                    let count = read.map_err(|_| err(ErrorKind::Offline, "Terminal stderr disconnected."))?;
                    if count == 0 { stderr = None; } else { publish_terminal(tx, TerminalEvent::Stderr(errors[..count].to_vec())).await?; }
                },
                result = status.as_mut(), if !exited => {
                    exited = true;
                    if let Some(status) = result {
                        let code = status.details.and_then(|d| d.causes).and_then(|causes| causes.into_iter().find(|cause| cause.reason.as_deref() == Some("ExitCode"))).and_then(|cause| cause.message?.parse().ok());
                        #[cfg(test)]
                        eprintln!("terminal status evidence: received=true success={} failure={} unspecified={} exit_code={:?}",status.status.as_deref()==Some("Success"),status.status.as_deref()==Some("Failure"),status.status.as_deref().is_none_or(str::is_empty),code);
                        exit = match status.status.as_deref() {
                            Some("Success")=>Some(TerminalEvent::Exit { success: true, code }),
                            Some("Failure")=>Some(TerminalEvent::Exit { success: false, code }),
                            _=>None,
                        };
                    } else {
                        #[cfg(test)]
                        eprintln!("terminal status evidence: received=false");
                    }
                    // The Kubernetes transport closes its output writers after Status.
                    // Drain bounded duplex buffers before publishing Exit/End.
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum ForwardEvent {
    Listening(SocketAddr),
    Accepted,
    ClientClosed,
    Error(Error),
    Stopped,
}
pub struct ForwardSession {
    pub original: PodSessionTarget,
    pub remote_port: u16,
    pub local: SocketAddr,
    pub events: mpsc::Receiver<ForwardEvent>,
    task: JoinHandle<()>,
}
impl Drop for ForwardSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}
struct ForwardGuard(kube::api::Portforwarder);
impl Drop for ForwardGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl Connection {
    /// Bind IPv4 loopback only; zero requests an OS-selected ephemeral port.
    pub async fn forward(
        &self,
        target: PodSessionTarget,
        remote_port: u16,
        local_port: u16,
    ) -> Result<ForwardSession, Error> {
        if remote_port == 0 {
            return Err(err(ErrorKind::Validation, "Remote port must be nonzero."));
        }
        self.session_pod(&target).await?;
        let slot = self
            .log_streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| err(ErrorKind::Capacity, "Connection session limit reached."))?;
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST,local_port)).await.map_err(|_| err(ErrorKind::Conflict, "Loopback port is unavailable; choose another port or zero for an ephemeral port."))?;
        let local = listener
            .local_addr()
            .map_err(|_| err(ErrorKind::Offline, "Cannot inspect loopback listener."))?;
        let (tx, events) = mpsc::channel(SESSION_QUEUE);
        let connection = self.clone();
        let original = target.clone();
        let task = tokio::spawn(async move {
            let _slot = slot;
            let _ = tx.send(ForwardEvent::Listening(local)).await;
            let mut active = tokio::task::JoinSet::new();
            let mut identity = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    _ = identity.tick() => if let Err(error) = connection.session_pod(&target).await { let _ = tx.send(ForwardEvent::Error(error)).await; break; },
                    Some(_) = active.join_next(), if !active.is_empty() => {},
                    accepted = listener.accept(), if active.len() < 8 => {
                        let Ok((mut socket,_)) = accepted else { break };
                        let connection = connection.clone(); let target = target.clone(); let tx = tx.clone();
                        active.spawn(async move {
                            let result = async {
                                connection.session_pod(&target).await?;
                                let api: Api<Pod> = Api::namespaced(connection.log_client.clone(), &target.target.namespace);
                                let mut forward = ForwardGuard(bounded_request(api.portforward(&target.target.name, &[remote_port])).await.map_err(api_error)?);
                                connection.session_pod(&target).await?;
                                let mut stream = forward.0.take_stream(remote_port).ok_or_else(|| err(ErrorKind::Offline, "Forward transport omitted requested port."))?;
                                let failure = forward.0.take_error(remote_port);
                                let _ = tx.send(ForwardEvent::Accepted).await;
                                tokio::select! {
                                    copied = tokio::io::copy_bidirectional(&mut socket, &mut stream) => { copied.map_err(|_| err(ErrorKind::Offline, "Forward connection closed unexpectedly."))?; },
                                    _ = async { match failure { Some(future) => { future.await; }, None => std::future::pending().await } } => return Err(err(ErrorKind::Offline, "Remote forwarding endpoint rejected or closed the port.")),
                                }
                                Ok::<(),Error>(())
                            }.await;
                            let _ = tx.send(result.err().map_or(ForwardEvent::ClientClosed, ForwardEvent::Error)).await;
                        });
                    }
                }
            }
            active.abort_all();
            let _ = tx.send(ForwardEvent::Stopped).await;
        });
        Ok(ForwardSession {
            original,
            remote_port,
            local,
            events,
            task,
        })
    }
}

async fn publish_terminal(
    tx: &mpsc::Sender<TerminalEvent>,
    event: TerminalEvent,
) -> Result<(), Error> {
    tokio::time::timeout(Duration::from_secs(5), tx.send(event))
        .await
        .map_err(|_| {
            err(
                ErrorKind::Capacity,
                "Terminal consumer is too slow; session stopped with a bounded buffer.",
            )
        })?
        .map_err(|_| err(ErrorKind::Cancelled, "Terminal reader closed."))
}

/// Resolve explicit Service/workload selectors into original UID-bound Pod targets.
/// The result is fixed; callers must request a fresh resolution to change targets.
#[derive(Clone, Debug)]
pub struct SessionResource {
    pub stamp: Stamp,
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
}
impl SessionResource {
    /// Browsing generations can change while a session keeps the same origin.
    pub fn same_session_target(&self, other: &Self) -> bool {
        self.stamp.connection == other.stamp.connection
            && self.stamp.epoch == other.stamp.epoch
            && self.namespace == other.namespace
            && self.uid == other.uid
    }
}

/// One Pod a workload owns, as workload logs need it: identity, readiness,
/// a short status and its app containers in spec order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkloadPod {
    pub name: String,
    pub uid: String,
    pub ready: bool,
    pub status: String,
    pub containers: Vec<String>,
}
impl WorkloadPod {
    fn from_pod(pod: &Pod) -> Option<Self> {
        let name = pod.metadata.name.clone().filter(|n| !n.is_empty())?;
        let uid = pod.metadata.uid.clone().filter(|u| !u.is_empty())?;
        let status = pod.status.as_ref();
        let ready = status
            .and_then(|s| s.conditions.as_ref())
            .is_some_and(|conditions| {
                conditions
                    .iter()
                    .any(|c| c.type_ == "Ready" && c.status == "True")
            });
        let waiting = status
            .and_then(|s| s.container_statuses.as_ref())
            .and_then(|statuses| {
                statuses.iter().find_map(|s| {
                    s.state
                        .as_ref()?
                        .waiting
                        .as_ref()?
                        .reason
                        .clone()
                        .filter(|r| !r.is_empty())
                })
            });
        let status = if pod.metadata.deletion_timestamp.is_some() {
            "Terminating".to_owned()
        } else if let Some(reason) = waiting {
            reason
        } else {
            status
                .and_then(|s| s.phase.clone())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "Unknown".into())
        };
        let containers = pod
            .spec
            .as_ref()
            .map(|spec| {
                spec.containers
                    .iter()
                    .map(|c| c.name.clone())
                    .take(64)
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            name,
            uid,
            ready,
            status: status.chars().take(64).collect(),
            containers,
        })
    }
}
#[derive(Clone, Debug)]
pub enum PortChoice {
    Number(u16),
    Name(String),
}
#[derive(Clone, Debug)]
pub struct ResolvedForward {
    pub pod: PodSessionTarget,
    pub port: u16,
    pub origin: SessionResource,
}
async fn object_at(connection: &Connection, path: &str) -> Result<Value, Error> {
    let _permit = connection
        .requests
        .acquire()
        .await
        .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
    let req = http::Request::get(path)
        .body(Vec::new())
        .map_err(|_| err(ErrorKind::Configuration, "Invalid session resource route."))?;
    bounded_request(connection.client.request(req))
        .await
        .map_err(api_error)
}
impl Connection {
    /// The named resource as it is now on this connection, with its current
    /// UID: for a target the user chose again by name (a saved forward after a
    /// restart). Never used to follow a replacement silently.
    pub async fn current_session_resource(
        &self,
        api_version: &str,
        kind: &str,
        namespace: &str,
        name: &str,
    ) -> Result<SessionResource, Error> {
        let plural = match (api_version, kind) {
            ("v1", "Pod") => "pods",
            ("v1", "Service") => "services",
            ("apps/v1", "Deployment") => "deployments",
            ("apps/v1", "StatefulSet") => "statefulsets",
            ("apps/v1", "DaemonSet") => "daemonsets",
            _ => {
                return Err(err(
                    ErrorKind::Validation,
                    "This resource does not define a supported Pod session target.",
                ));
            }
        };
        if !valid_namespace(namespace)
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(err(
                ErrorKind::Configuration,
                "Invalid explicit session origin.",
            ));
        }
        let prefix = if api_version == "v1" {
            "/api/v1".into()
        } else {
            format!("/apis/{api_version}")
        };
        let object = object_at(
            self,
            &format!("{prefix}/namespaces/{namespace}/{plural}/{name}"),
        )
        .await?;
        let uid = object
            .pointer("/metadata/uid")
            .and_then(Value::as_str)
            .filter(|uid| !uid.is_empty())
            .ok_or_else(|| err(ErrorKind::NotFound, "The resource reports no UID."))?;
        Ok(SessionResource {
            stamp: self.stamp(0),
            api_version: api_version.into(),
            kind: kind.into(),
            namespace: namespace.into(),
            name: name.into(),
            uid: uid.into(),
        })
    }
    /// Every Pod the workload owns through its UID chain (ReplicaSets for a
    /// Deployment), summarised: the caller chooses which to stream. Bounded by
    /// the list safety limits; a selector match alone never qualifies a Pod.
    pub async fn resolve_workload_pods(
        &self,
        origin: &SessionResource,
    ) -> Result<Vec<WorkloadPod>, Error> {
        if origin.kind == "Pod" || origin.kind == "Service" {
            return Err(err(
                ErrorKind::Validation,
                "Workload logs need a Deployment, StatefulSet, DaemonSet, ReplicaSet or Job.",
            ));
        }
        let pods = self.resolve_session_pods_bounded(origin, None).await?;
        Ok(pods.iter().filter_map(WorkloadPod::from_pod).collect())
    }
    async fn resolve_session_pods_bounded(
        &self,
        origin: &SessionResource,
        limit: Option<usize>,
    ) -> Result<Vec<Pod>, Error> {
        self.check_stamp(&origin.stamp)?;
        if !valid_namespace(&origin.namespace)
            || origin.name.is_empty()
            || origin.uid.is_empty()
            || !origin
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(err(
                ErrorKind::Configuration,
                "Invalid explicit session origin.",
            ));
        }
        let plural = match (origin.api_version.as_str(), origin.kind.as_str()) {
            ("v1", "Pod") => "pods",
            ("v1", "Service") => "services",
            ("apps/v1", "Deployment") => "deployments",
            ("apps/v1", "StatefulSet") => "statefulsets",
            ("apps/v1", "DaemonSet") => "daemonsets",
            ("apps/v1", "ReplicaSet") => "replicasets",
            ("batch/v1", "Job") => "jobs",
            _ => {
                return Err(err(
                    ErrorKind::Validation,
                    "This resource does not define a supported Pod session target.",
                ));
            }
        };
        let prefix = if origin.api_version == "v1" {
            "/api/v1".into()
        } else {
            format!("/apis/{}", origin.api_version)
        };
        let object = object_at(
            self,
            &format!(
                "{prefix}/namespaces/{}/{plural}/{}",
                origin.namespace, origin.name
            ),
        )
        .await?;
        if object.pointer("/metadata/uid").and_then(Value::as_str) != Some(&origin.uid) {
            return Err(err(
                ErrorKind::Replaced,
                "Original session resource was replaced.",
            ));
        }
        if origin.kind == "Pod" {
            return serde_json::from_value(object)
                .map(|p| vec![p])
                .map_err(|_| err(ErrorKind::Offline, "Invalid Pod object."));
        }
        let selector_value = if origin.kind == "Service" {
            serde_json::json!({"matchLabels":object.pointer("/spec/selector").cloned().unwrap_or(Value::Null)})
        } else {
            object
                .pointer("/spec/selector")
                .cloned()
                .unwrap_or(Value::Null)
        };
        let selector: k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector =
            serde_json::from_value(selector_value).map_err(|_| {
                err(
                    ErrorKind::Validation,
                    "Session resource has no valid Pod selector.",
                )
            })?;
        let selector: kube::core::Selector = selector.try_into().map_err(|_| {
            err(
                ErrorKind::Validation,
                "Invalid workload matchExpressions selector.",
            )
        })?;
        if selector.selects_all() {
            return Err(err(
                ErrorKind::Validation,
                "An empty selector cannot resolve session targets.",
            ));
        }
        let labels = selector.to_string();
        if labels.len() > 4096 {
            return Err(err(
                ErrorKind::Capacity,
                "Workload selector exceeds its safety limit.",
            ));
        }
        let api: Api<Pod> = Api::namespaced(self.client.clone(), &origin.namespace);
        let mut token = String::new();
        let mut pages = Pagination::default();
        let mut found = Vec::new();
        let mut seen = 0_usize;
        let mut bytes = 0_usize;
        // Each owning ReplicaSet is read once per resolution, by name and UID.
        let mut owners = std::collections::BTreeMap::<(String, String), bool>::new();
        loop {
            let page = {
                let _permit = self
                    .requests
                    .acquire()
                    .await
                    .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
                bounded_request(
                    api.list(
                        &ListParams::default()
                            .labels(&labels)
                            .limit(PAGE_SIZE)
                            .continue_token(&token),
                    ),
                )
                .await
                .map_err(api_error)?
            };
            pages.check_version(page.metadata.resource_version.as_deref())?;
            for pod in page.items {
                seen += 1;
                bytes = bytes.saturating_add(encoded_size(&pod)?);
                if seen > MAX_OBJECTS || bytes > MAX_CACHE_BYTES {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Session Pod resolution exceeds10000 objects or32MiB; choose an explicit Pod.",
                    ));
                }
                use kube::core::SelectorExt;
                if pod.metadata.namespace.as_deref() != Some(&origin.namespace)
                    || !selector.matches(&pod.metadata.labels.clone().unwrap_or_default())
                {
                    continue;
                }
                if origin.kind != "Service" {
                    let Some(owner) = controller(&pod.metadata) else {
                        continue;
                    };
                    if origin.kind == "Deployment" {
                        if owner.kind != "ReplicaSet"
                            || owner.api_version != "apps/v1"
                            || !crate::dynamic::segment(&owner.name)
                        {
                            continue;
                        }
                        let key = (owner.name.clone(), owner.uid.clone());
                        let owned = if let Some(owned) = owners.get(&key) {
                            *owned
                        } else {
                            // A ReplicaSet deleted during rollout cleanup
                            // (its Pods still terminating) owns nothing now;
                            // it must not fail the whole read.
                            let set = match object_at(
                                self,
                                &format!(
                                    "/apis/apps/v1/namespaces/{}/replicasets/{}",
                                    origin.namespace, owner.name
                                ),
                            )
                            .await
                            {
                                Ok(set) => set,
                                Err(error) if error.kind == ErrorKind::NotFound => Value::Null,
                                Err(error) => return Err(error),
                            };
                            let owned = if set.pointer("/metadata/uid").and_then(Value::as_str)
                                != Some(&owner.uid)
                            {
                                false
                            } else {
                                let meta: ObjectMeta = serde_json::from_value(
                                    set["metadata"].clone(),
                                )
                                .map_err(|_| err(ErrorKind::Offline, "Invalid owner metadata."))?;
                                controller(&meta).is_some_and(|owner| owner.uid == origin.uid)
                            };
                            owners.insert(key, owned);
                            owned
                        };
                        if !owned {
                            continue;
                        }
                    } else if owner.uid != origin.uid {
                        continue;
                    }
                }
                if limit.is_some_and(|limit| found.len() >= limit) {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Too many owned Pods match this session; choose explicit Pod targets.",
                    ));
                }
                found.push(pod);
            }
            token = pages.next(page.metadata.continue_)?;
            if token.is_empty() {
                break;
            }
        }
        found.sort_by_key(|p| p.metadata.name.clone());
        Ok(found)
    }
    pub async fn resolve_forward(
        &self,
        origin: SessionResource,
        port: PortChoice,
    ) -> Result<ResolvedForward, Error> {
        let pods = self
            .resolve_session_pods_bounded(&origin, Some(MAX_OBJECTS))
            .await?;
        let pod=pods.into_iter().find(|p|p.status.as_ref().and_then(|s|s.phase.as_deref())==Some("Running")).ok_or_else(||err(ErrorKind::NotFound,"No running Pod is available; choose a new target explicitly after workload changes."))?;
        let spec = pod
            .spec
            .as_ref()
            .ok_or_else(|| err(ErrorKind::NotFound, "Pod specification is unavailable."))?;
        let mut choice = port;
        if origin.kind == "Service" {
            let service = object_at(
                self,
                &format!(
                    "/api/v1/namespaces/{}/services/{}",
                    origin.namespace, origin.name
                ),
            )
            .await?;
            if service.pointer("/metadata/uid").and_then(Value::as_str) != Some(&origin.uid) {
                return Err(err(ErrorKind::Replaced, "Original Service was replaced."));
            }
            let selected = service
                .pointer("/spec/ports")
                .and_then(Value::as_array)
                .and_then(|ports| {
                    ports.iter().find(|p| match &choice {
                        PortChoice::Number(n) => p["port"].as_u64() == Some(u64::from(*n)),
                        PortChoice::Name(n) => p["name"].as_str() == Some(n),
                    })
                })
                .ok_or_else(|| err(ErrorKind::NotFound, "Service port is unavailable."))?;
            if selected["protocol"].as_str().is_some_and(|p| p != "TCP") {
                return Err(err(
                    ErrorKind::Validation,
                    "Kubernetes forwarding requires a TCP port.",
                ));
            }
            choice = match &selected["targetPort"] {
                Value::String(name) => PortChoice::Name(name.clone()),
                Value::Number(n) => PortChoice::Number(
                    n.as_u64()
                        .and_then(|n| u16::try_from(n).ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| err(ErrorKind::Validation, "Invalid Service targetPort."))?,
                ),
                _ => PortChoice::Number(
                    selected["port"]
                        .as_u64()
                        .and_then(|n| u16::try_from(n).ok())
                        .ok_or_else(|| err(ErrorKind::Validation, "Invalid Service port."))?,
                ),
            };
        }
        let remote = match choice {
            PortChoice::Number(n) if n > 0 => n,
            PortChoice::Name(name) => spec
                .containers
                .iter()
                .flat_map(|c| c.ports.iter().flatten())
                .find(|p| {
                    p.name.as_deref() == Some(&name)
                        && p.protocol.as_deref().is_none_or(|p| p == "TCP")
                })
                .and_then(|p| u16::try_from(p.container_port).ok())
                .ok_or_else(|| {
                    err(
                        ErrorKind::NotFound,
                        "Named TCP container port is unavailable.",
                    )
                })?,
            _ => return Err(err(ErrorKind::Validation, "Remote port must be nonzero.")),
        };
        let container = spec
            .containers
            .first()
            .ok_or_else(|| err(ErrorKind::NotFound, "Pod has no containers."))?
            .name
            .clone();
        let target = Target {
            stamp: origin.stamp.clone(),
            kind: Kind::Pods,
            namespace: origin.namespace.clone(),
            name: pod.name_any(),
            uid: pod
                .uid()
                .ok_or_else(|| err(ErrorKind::NotFound, "Pod UID unavailable."))?,
        };
        Ok(ResolvedForward {
            pod: PodSessionTarget { target, container },
            port: remote,
            origin,
        })
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio_tungstenite::{
        accept_hdr_async,
        tungstenite::{
            Message,
            handshake::server::{Request as WsRequest, Response as WsResponse},
        },
    };
    struct Fixture {
        task: JoinHandle<()>,
        pub connection: Connection,
        pub replaced: Arc<AtomicBool>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite handshake callback requires its concrete HTTP error response"
    )]
    async fn fixture() -> Fixture {
        fixture_status(Some(
            br#"{"apiVersion":"v1","kind":"Status","status":"Success"}"#,
        ))
        .await
    }
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite handshake callback requires its concrete HTTP error response"
    )]
    async fn fixture_status(status: Option<&'static [u8]>) -> Fixture {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let replaced = Arc::new(AtomicBool::new(false));
        let flag = replaced.clone();
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let flag = flag.clone();
                clients.spawn(async move{
                let mut peek=[0;8192];loop{let n=stream.peek(&mut peek).await.unwrap();if peek[..n].windows(4).any(|w|w==b"\r\n\r\n"){break;}tokio::task::yield_now().await;}
                let head=String::from_utf8_lossy(&peek);let terminal=head.contains("/exec?")||head.contains("/attach?");let forward=head.contains("/portforward?");
                if terminal||forward {
                    let mut ws=accept_hdr_async(stream,|request:&WsRequest,mut response:WsResponse|{
                        let requested=request.headers().get("sec-websocket-protocol").unwrap().to_str().unwrap();
                        let protocol=requested.split(',').map(str::trim).find(|s|s.starts_with("v5.")).unwrap_or("v4.channel.k8s.io");
                        response.headers_mut().insert("sec-websocket-protocol",protocol.parse().unwrap());Ok(response)
                    }).await.unwrap();
                    if forward {
                        ws.send(Message::Binary(vec![0,80,0].into())).await.unwrap();ws.send(Message::Binary(vec![1,80,0].into())).await.unwrap();
                        while let Some(Ok(message))=ws.next().await{if let Message::Binary(bytes)=message{ws.send(Message::Binary(bytes)).await.unwrap();}}
                    } else {
                        while let Some(Ok(message))=ws.next().await {
                            if let Message::Binary(bytes)=message {
                                if bytes.first()==Some(&0){ws.send(Message::Binary([vec![1],bytes[1..].to_vec()].concat().into())).await.unwrap();}
                                if bytes.first()==Some(&4) {
                                    // Deliver more than one read chunk immediately before status.
                                    ws.send(Message::Binary([vec![1],vec![b'x';SESSION_CHUNK+123]].concat().into())).await.unwrap();
                                    if let Some(status)=status {ws.send(Message::Binary([vec![3],status.to_vec()].concat().into())).await.unwrap();}else{ws.close(None).await.unwrap();}break;
                                }
                            }
                        }
                    }
                } else {
                    let mut header=Vec::new();let mut one=[0];while !header.ends_with(b"\r\n\r\n"){if stream.read(&mut one).await.unwrap()==0{return;}header.push(one[0]);}
                    let uid=if flag.load(Ordering::SeqCst){"replacement"}else{"original"};
                    let body=serde_json::json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"p","namespace":"test","uid":uid},"spec":{"containers":[{"name":"main","image":"fixture"}]},"status":{"phase":"Running"}}).to_string();
                    let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());stream.write_all(response.as_bytes()).await.unwrap();
                }
            });
            }
        });
        let config = Config::new(format!("http://{address}").parse().unwrap());
        let client = Client::try_from(config).unwrap();
        let connection = Connection {
            client: client.clone(),
            log_client: client,
            id: "protocol-fixture".into(),
            context: "fixture".into(),
            endpoint: address.to_string().into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        };
        Fixture {
            task,
            connection,
            replaced,
        }
    }
    fn target(connection: &Connection) -> PodSessionTarget {
        PodSessionTarget {
            target: Target {
                stamp: connection.stamp(5),
                kind: Kind::Pods,
                namespace: "test".into(),
                name: "p".into(),
                uid: "original".into(),
            },
            container: "main".into(),
        }
    }
    async fn fixture_with_short_read_deadline() -> Fixture {
        let mut fixture = fixture().await;
        let mut config = Config::new(
            format!("http://{}", fixture.connection.endpoint)
                .parse()
                .unwrap(),
        );
        config.read_timeout = Some(Duration::from_millis(500));
        fixture.connection.client = Client::try_from(config.clone()).unwrap();
        config.read_timeout = None;
        fixture.connection.log_client = Client::try_from(config).unwrap();
        fixture
    }
    #[tokio::test]
    async fn idle_forward_keeps_the_same_socket_after_the_http_read_deadline() {
        let fixture = fixture_with_short_read_deadline().await;
        let forward = fixture
            .connection
            .forward(target(&fixture.connection), 80, 0)
            .await
            .unwrap();
        let mut socket = tokio::net::TcpStream::connect(forward.local).await.unwrap();
        for (delay, byte) in [(0, 1), (1100, 2)] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            socket.write_all(&[byte]).await.unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), socket.read_u8())
                    .await
                    .unwrap()
                    .unwrap(),
                byte
            );
        }
    }
    #[tokio::test]
    async fn idle_websocket_terminal_outlives_ordinary_http_read_deadline() {
        let fixture = fixture_with_short_read_deadline().await;
        let mut terminal = fixture.connection.terminal(TerminalRequest {
            target: target(&fixture.connection),
            mode: TerminalMode::Exec(vec!["fixture-only".into()]),
            tty: true,
            stdin: true,
        });
        assert!(matches!(
            terminal.events.recv().await,
            Some(TerminalEvent::Connected)
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(1100), terminal.events.recv())
                .await
                .is_err(),
            "An idle terminal must not inherit the finite HTTP read deadline."
        );
        terminal
            .send(TerminalInput::Bytes(b"after idle".to_vec()))
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), terminal.events.recv())
            .await
            .unwrap();
        assert!(matches!(event, Some(TerminalEvent::Stdout(ref bytes)) if bytes == b"after idle"));
        terminal.cancel();
    }
    #[tokio::test]
    async fn actual_websocket_terminal_drains_output_before_exit_and_sends_input_resize() {
        let fixture = fixture().await;
        let mut terminal = fixture.connection.terminal(TerminalRequest {
            target: target(&fixture.connection),
            mode: TerminalMode::Exec(vec!["fixture-only".into()]),
            tty: true,
            stdin: true,
        });
        assert!(matches!(
            terminal.events.recv().await,
            Some(TerminalEvent::Connected)
        ));
        terminal
            .send(TerminalInput::Bytes(b"hello".to_vec()))
            .await
            .unwrap();
        let mut output = Vec::new();
        while output.len() < 5 {
            if let Some(TerminalEvent::Stdout(bytes)) =
                tokio::time::timeout(Duration::from_secs(5), terminal.events.recv())
                    .await
                    .unwrap()
            {
                output.extend(bytes);
            }
        }
        terminal
            .send(TerminalInput::Resize {
                width: 120,
                height: 40,
            })
            .await
            .unwrap();
        let mut exited = false;
        while let Some(event) = tokio::time::timeout(Duration::from_secs(5), terminal.events.recv())
            .await
            .unwrap()
        {
            match event {
                TerminalEvent::Stdout(bytes) => {
                    assert!(!exited);
                    output.extend(bytes);
                }
                TerminalEvent::Exit { success, .. } => {
                    assert!(success);
                    exited = true;
                }
                TerminalEvent::End => break,
                TerminalEvent::Error(error) => panic!("{error:?}"),
                _ => {}
            }
        }
        assert!(exited);
        assert_eq!(output.len(), 5 + SESSION_CHUNK + 123);
        assert_eq!(&output[..5], b"hello");
        assert!(
            terminal
                .send(TerminalInput::Bytes(vec![0; SESSION_CHUNK + 1]))
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn actual_websocket_missing_or_malformed_status_drains_output_then_reports_unknown() {
        for status in [
            None,
            Some(b"not-a-status".as_slice()),
            Some(b"{}".as_slice()),
            Some(br#"{"status":""}"#.as_slice()),
            Some(br#"{"status":"Unexpected"}"#.as_slice()),
        ] {
            let fixture = fixture_status(status).await;
            let mut terminal = fixture.connection.terminal(TerminalRequest {
                target: target(&fixture.connection),
                mode: TerminalMode::Exec(vec!["fixture-only".into()]),
                tty: true,
                stdin: true,
            });
            assert!(matches!(
                terminal.events.recv().await,
                Some(TerminalEvent::Connected)
            ));
            terminal
                .send(TerminalInput::Resize {
                    width: 101,
                    height: 37,
                })
                .await
                .unwrap();
            let mut output = 0;
            let mut reported = false;
            tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(event) = terminal.events.recv().await {
                    match event {
                        TerminalEvent::Stdout(bytes) => {
                            assert!(!reported);
                            output += bytes.len();
                        }
                        TerminalEvent::Error(error) => {
                            assert_eq!(error.kind, ErrorKind::Offline);
                            assert!(error.message.contains("unknown"));
                            assert_eq!(output, SESSION_CHUNK + 123);
                            assert!(!error.message.contains("not-a-status"));
                            reported = true;
                        }
                        TerminalEvent::Exit { .. } | TerminalEvent::End => panic!(
                            "missing/error status must not become a successful terminal completion"
                        ),
                        _ => {}
                    }
                }
            })
            .await
            .unwrap();
            assert!(reported);
        }
    }

    #[tokio::test]
    async fn actual_websocket_recognized_failure_preserves_numeric_exit_without_attribution() {
        let fixture=fixture_status(Some(br#"{"apiVersion":"v1","kind":"Status","status":"Failure","details":{"causes":[{"reason":"ExitCode","message":"139"}]}}"#)).await;
        let mut terminal = fixture.connection.terminal(TerminalRequest {
            target: target(&fixture.connection),
            mode: TerminalMode::Exec(vec!["fixture-only".into()]),
            tty: true,
            stdin: true,
        });
        assert!(matches!(
            terminal.events.recv().await,
            Some(TerminalEvent::Connected)
        ));
        terminal
            .send(TerminalInput::Resize {
                width: 101,
                height: 37,
            })
            .await
            .unwrap();
        let mut bytes = 0;
        let mut exit = false;
        let mut ended = false;
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = terminal.events.recv().await {
                match event {
                    TerminalEvent::Stdout(chunk) => {
                        assert!(!exit);
                        bytes += chunk.len();
                    }
                    TerminalEvent::Exit { success, code } => {
                        assert!(!success);
                        assert_eq!(code, Some(139));
                        assert_eq!(bytes, SESSION_CHUNK + 123);
                        exit = true;
                    }
                    TerminalEvent::End => ended = true,
                    TerminalEvent::Error(error) => panic!(
                        "recognized remote failure must remain Exit: {:?}",
                        error.kind
                    ),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        assert!(exit && ended);
    }

    #[tokio::test]
    async fn actual_forward_loopback_echo_collision_drop_and_uid_replacement() {
        let fixture = fixture().await;
        let mut forward = fixture
            .connection
            .forward(target(&fixture.connection), 80, 0)
            .await
            .unwrap();
        assert!(forward.local.ip().is_loopback());
        assert!(
            fixture
                .connection
                .forward(target(&fixture.connection), 80, forward.local.port())
                .await
                .is_err()
        );
        let address = forward.local;
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        socket.write_all(b"echo").await.unwrap();
        let mut result = [0; 4];
        tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut result))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&result, b"echo");
        fixture.replaced.store(true, Ordering::SeqCst);
        let replaced = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = forward.events.recv().await {
                if matches!(
                    event,
                    ForwardEvent::Error(Error {
                        kind: ErrorKind::Replaced,
                        ..
                    })
                ) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(replaced);
        drop(forward);
        tokio::task::yield_now().await;
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }
}

#[cfg(test)]
mod resolution_tests {
    use super::*;
    use serde_json::json;
    fn connection() -> Connection {
        let service = tower::service_fn(|request: http::Request<kube::client::Body>| async move {
            let path = request.uri().path();
            let pod = |name: &str, uid: &str, matching: bool| json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"test","uid":uid,"labels":{"app":if matching{"fixture"}else{"other"}},"ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"set","uid":"set-uid","controller":true}]},"spec":{"containers":[{"name":"main","image":"fixture","ports":[{"name":"http","containerPort":8080}]}]},"status":{"phase":"Running"}});
            let body = serde_json::to_vec(&match path{
                "/api/v1/namespaces/test/pods/p"=>pod("p","p-uid",true),
                "/api/v1/namespaces/test/services/service"=>json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"service","namespace":"test","uid":"service-uid"},"spec":{"selector":{"app":"fixture"},"ports":[{"name":"web","port":80,"targetPort":"http"}]}}),
                "/apis/apps/v1/namespaces/test/deployments/deployment"=>json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"deployment","namespace":"test","uid":"deployment-uid"},"spec":{"selector":{"matchExpressions":[{"key":"app","operator":"In","values":["fixture"]}]}}}),
                "/apis/apps/v1/namespaces/test/replicasets/set"=>json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"set","namespace":"test","uid":"set-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"deployment","uid":"deployment-uid","controller":true}]}}),
                "/api/v1/namespaces/test/pods"=>json!({"kind":"PodList","apiVersion":"v1","metadata":{"resourceVersion":"opaque"},"items":[pod("p","p-uid",true),pod("unrelated","wrong-uid",false)]}),
                _=>panic!("Unexpected task fixture path: {path}")
            }).unwrap();
            Ok::<_, std::convert::Infallible>(http::Response::new(kube::client::Body::from(body)))
        });
        let client = Client::new(service, "test");
        Connection {
            client: client.clone(),
            log_client: client,
            id: "resolution-fixture".into(),
            context: "fixture".into(),
            endpoint: "fixture.invalid".into(),
            shell: None,
            epoch: 1,
            requests: Arc::new(Semaphore::new(4)),
            subscriptions: Arc::new(Semaphore::new(4)),
            log_streams: Arc::new(Semaphore::new(8)),
            budget: Default::default(),
        }
    }
    #[tokio::test]
    async fn service_named_port_and_workload_expression_resolution_check_local_labels_and_owner_uids()
     {
        let connection = connection();
        let service = SessionResource {
            stamp: connection.stamp(4),
            api_version: "v1".into(),
            kind: "Service".into(),
            namespace: "test".into(),
            name: "service".into(),
            uid: "service-uid".into(),
        };
        let resolved = connection
            .resolve_forward(service, PortChoice::Name("web".into()))
            .await
            .unwrap();
        assert_eq!(resolved.port, 8080);
        assert_eq!(resolved.pod.target.uid, "p-uid");
        let workload = SessionResource {
            stamp: connection.stamp(4),
            api_version: "apps/v1".into(),
            kind: "Deployment".into(),
            namespace: "test".into(),
            name: "deployment".into(),
            uid: "deployment-uid".into(),
        };
        let pods = connection.resolve_workload_pods(&workload).await.unwrap();
        assert_eq!(pods.len(), 1);
        assert_eq!(pods[0].uid, "p-uid");
    }
}
