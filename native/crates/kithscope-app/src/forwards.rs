//! Port forwards the workspace owns. Each starts from a resource the user is
//! looking at (a Pod, or a Service or workload resolved to one running Pod),
//! binds loopback only, and keeps its original target: a replaced or vanished
//! Pod stops the forward, and a new one is always an explicit start.
use crate::workspace;
use kithscope_kube::{
    Connection, ErrorKind,
    sessions::{ForwardEvent, ForwardSession, PortChoice, SessionResource},
};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::path::PathBuf;

/// The backend shares one connection's session budget; keep forwards inside it.
pub(crate) const MAX_FORWARDS: usize = 8;
const MAX_RECENT: usize = 8;

/// Where Recent is kept between launches: beside the settings.
fn store_path() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_STORE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    #[cfg(not(test))]
    crate::appearance::settings_path().map(|p| p.with_file_name("forwards.json"))
}
/// The next app start's Recent store; set while `TEST_START` is held.
#[cfg(test)]
pub(crate) static TEST_STORE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
static STORE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STORE_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The API version of a kind a forward can start from.
fn api_version(kind: &str) -> Option<&'static str> {
    match kind {
        "Pod" | "Service" => Some("v1"),
        "Deployment" | "StatefulSet" | "DaemonSet" => Some("apps/v1"),
        _ => None,
    }
}
fn dns_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
}

/// Saved Recent entries and the connection identity each belongs to. A
/// malformed or unreadable store starts empty and is left as it is.
fn load_saved(path: &std::path::Path) -> Vec<(RecentForwardView, String)> {
    let Ok(document) = crate::appearance::read_document(path) else {
        return Vec::new();
    };
    let Some(items) = document.get("recent").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_RECENT)
        .filter_map(|item| {
            let text = |key: &str, limit: usize| {
                item.get(key)
                    .and_then(Value::as_str)
                    .filter(|s| s.len() <= limit)
                    .map(str::to_owned)
            };
            let port = |key: &str| {
                item.get(key)
                    .and_then(Value::as_u64)
                    .filter(|p| (1..=65535).contains(p))
                    .map(|p| p as u32)
            };
            let kind = text("kind", 32).filter(|k| api_version(k).is_some())?;
            let namespace = text("namespace", 253).filter(|n| dns_name(n))?;
            let name = text("name", 253).filter(|n| dns_name(n))?;
            let connection = text("connection", 16 * 1024).filter(|c| !c.is_empty())?;
            Some((
                RecentForwardView {
                    kind,
                    name,
                    namespace,
                    cluster: text("cluster", 4096)?,
                    remote: port("remote")?,
                    local: port("local")?,
                    ..RecentForwardView::default()
                },
                connection,
            ))
        })
        .collect()
}

/// Which local port a forward binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Local {
    /// The remote port, or a free one when it is taken.
    Same,
    /// This port, or a free one when it is taken (a recent forward's port).
    Prefer(u16),
    /// Exactly this port, which the user chose: never silently replaced.
    Exact(u16),
}

/// One forward as the Forwards page and the ports rows show it.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ForwardView {
    pub id: u32,
    /// `Pod`, `Service`, `Deployment`, `StatefulSet`.
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub cluster: String,
    pub uid: String,
    pub remote: u32,
    /// The bound local port, once known.
    pub local: Option<u32>,
    /// `starting`, `live`, `failed` or `replaced`.
    pub state: String,
    /// Why it failed, or the last connection error while it runs.
    pub message: String,
    pub connections: u32,
    /// The Pod a Service or workload forwards to.
    pub via: String,
}
/// A stopped forward, kept for the session to start again in one click.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct RecentForwardView {
    pub id: u32,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub cluster: String,
    pub remote: u32,
    pub local: u32,
    /// False while it belongs to another connection than the one now live.
    pub startable: bool,
    /// Why it could not start again.
    pub message: String,
}

#[derive(Clone)]
struct Origin {
    connection: Connection,
    resource: SessionResource,
    remote: u16,
}

#[derive(Clone, Copy)]
pub(crate) struct Controller {
    pub views: Signal<Vec<ForwardView>>,
    pub recent: Signal<Vec<RecentForwardView>>,
    origins: Stored<Vec<(u32, Origin)>>,
    /// The connection identity (kubeconfig sources and context) of each Recent
    /// entry; a saved one starts again only on that connection.
    sources: Stored<Vec<(u32, String)>>,
    /// Saved entries being found again by name.
    resolving: Stored<Vec<u32>>,
    store: Stored<Option<PathBuf>>,
    sessions: Stored<Vec<(u32, ForwardSession)>>,
    next: Stored<u32>,
    owner: Owner,
    /// Bumped by "Forward port" in a row menu: the inspector's Ports take the
    /// keyboard as ⌥⌘F would.
    keyboard_request: Signal<Option<(String, std::time::Instant)>>,
    /// The Ports under the keyboard: the resource's uid and highlighted row.
    /// Held here so an inspector that re-renders as it loads keeps it.
    keyboard: Signal<Option<(String, usize)>>,
    /// Ports sections now shown; the keyboard is released when none remain.
    mounted: Stored<u32>,
}
/// One completion can add one retryable row. Evict its oldest predecessor
/// when the history fills and release that row's connection in the caller.
fn evict_excess_failure(views: &mut Vec<ForwardView>) -> Option<u32> {
    let mut failed = views
        .iter()
        .filter(|r| matches!(r.state.as_str(), "failed" | "replaced"));
    let oldest = failed.next()?.id;
    if failed.count() < MAX_FORWARDS {
        return None;
    }
    views.retain(|r| r.id != oldest);
    Some(oldest)
}

impl Controller {
    pub fn new() -> Self {
        let store = store_path();
        let saved = store.as_deref().map(load_saved).unwrap_or_default();
        let mut recent = Vec::new();
        let mut sources = Vec::new();
        for (id, (mut entry, source)) in (1u32..).zip(saved) {
            entry.id = id;
            recent.push(entry);
            sources.push((id, source));
        }
        let controller = Self {
            views: signal(Vec::new()),
            next: stored(recent.len() as u32 + 1),
            recent: signal(recent),
            origins: stored(Vec::new()),
            sources: stored(sources),
            resolving: stored(Vec::new()),
            store: stored(store),
            sessions: stored(Vec::new()),
            owner: Owner::current(),
            keyboard_request: signal(None),
            keyboard: signal(None),
            mounted: stored(0),
        };
        // Closing the workspace drops every listener.
        cleanup(move || drop(controller.sessions.replace(Vec::new())));
        controller
    }

    /// The running forward for this resource and port, if any.
    pub fn find(self, resource: &SessionResource, remote: u16) -> Option<ForwardView> {
        self.views.with(|views| {
            views
                .iter()
                .rev()
                .find(|v| v.remote == u32::from(remote) && self.same_origin(v.id, resource))
                .cloned()
        })
    }

    fn full(self, c: workspace::State) -> bool {
        let full = self.views.with(|rows| {
            rows.iter()
                .filter(|r| matches!(r.state.as_str(), "starting" | "live"))
                .count()
                >= MAX_FORWARDS
        });
        if full {
            crate::tsx::TerminalNotice::show(
                c.terminal_notice,
                format!("Stop a forward first ({MAX_FORWARDS} running)."),
                true,
            );
        }
        full
    }

    /// Starts forwarding `remote` on `resource` (or returns the forward already
    /// running there). Resolution and binding run off the UI thread.
    pub fn start(
        self,
        c: workspace::State,
        connection: Connection,
        resource: SessionResource,
        remote: u16,
        local: Local,
    ) -> Option<u32> {
        if let Some(existing) = self
            .find(&resource, remote)
            .filter(|v| matches!(v.state.as_str(), "starting" | "live"))
        {
            return Some(existing.id);
        }
        if self.full(c) {
            return None;
        }
        // A new start replaces an earlier failed attempt at the same port.
        let stale: Vec<u32> = self.views.with(|views| {
            views
                .iter()
                .filter(|v| v.remote == u32::from(remote) && self.same_origin(v.id, &resource))
                .map(|v| v.id)
                .collect()
        });
        for old in stale {
            self.views.update(|v| v.retain(|v| v.id != old));
            self.forget_origin(old);
        }
        let id = self.next.get();
        self.next.replace(id.checked_add(1)?);
        let view = ForwardView {
            id,
            kind: resource.kind.clone(),
            name: resource.name.clone(),
            namespace: resource.namespace.clone(),
            cluster: connection.context.to_string(),
            uid: resource.uid.clone(),
            remote: remote.into(),
            state: "starting".into(),
            ..ForwardView::default()
        };
        self.origins.with(|o| {
            o.push((
                id,
                Origin {
                    connection: connection.clone(),
                    resource: resource.clone(),
                    remote,
                },
            ))
        });
        self.views.update(|v| v.push(view));
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            let resolved = connection
                .resolve_forward(resource, PortChoice::Number(remote))
                .await?;
            // Same: the port the user knows (the Service's or container's), not
            // the resolved target port behind it.
            let first = match local {
                Local::Same => remote,
                Local::Prefer(port) | Local::Exact(port) => port,
            };
            let session = match connection
                .forward(resolved.pod.clone(), resolved.port, first)
                .await
            {
                Err(error)
                    if error.kind == ErrorKind::Conflict && !matches!(local, Local::Exact(_)) =>
                {
                    connection
                        .forward(resolved.pod.clone(), resolved.port, 0)
                        .await?
                }
                other => other?,
            };
            Ok::<_, kithscope_kube::Error>((session, resolved.pod.target.name))
        });
        self.owner.run(|| {
            spawn(async move {
                match job.await {
                    Ok(Ok((mut session, pod))) => {
                        let local = session.local.port();
                        let mut events =
                            std::mem::replace(&mut session.events, tokio::sync::mpsc::channel(1).1);
                        let resolved_kind = self.update(id, |v| {
                            v.local = Some(local.into());
                            if v.kind != "Pod" {
                                v.via = pod.clone();
                            }
                        });
                        if !resolved_kind {
                            // Stopped while it was starting.
                            return;
                        }
                        self.sessions.with(|s| s.push((id, session)));
                        self.pump(id, &mut events).await;
                    }
                    Ok(Err(error)) => {
                        self.update(id, |v| {
                            v.state = if error.kind == ErrorKind::Replaced {
                                "replaced".into()
                            } else {
                                "failed".into()
                            };
                            v.message = if error.kind == ErrorKind::Conflict {
                                v.local = None;
                                "That local port is in use on this Mac. Choose another.".into()
                            } else {
                                error.message
                            };
                        });
                    }
                    Err(_) => {
                        self.update(id, |v| {
                            v.state = "failed".into();
                            v.message = "Forwarding could not start.".into();
                        });
                    }
                }
            })
        });
        Some(id)
    }

    /// Follows one listener until it stops. A per-connection failure leaves the
    /// forward running; the Pod being replaced or gone ends it.
    async fn pump(self, id: u32, events: &mut tokio::sync::mpsc::Receiver<ForwardEvent>) {
        let mut last: Option<kithscope_kube::Error> = None;
        while let Some(event) = events.recv().await {
            match event {
                ForwardEvent::Listening(_) => {
                    self.update(id, |v| v.state = "live".into());
                    // Saved while it runs, so quitting keeps it in Recent.
                    self.persist();
                }
                ForwardEvent::Accepted => {
                    self.update(id, |v| {
                        v.connections = v.connections.saturating_add(1);
                        v.message.clear();
                    });
                }
                ForwardEvent::ClientClosed => {
                    self.update(id, |v| v.connections = v.connections.saturating_sub(1));
                }
                ForwardEvent::Error(error) => {
                    if !matches!(error.kind, ErrorKind::Replaced | ErrorKind::NotFound) {
                        let message = error.message.clone();
                        self.update(id, |v| {
                            v.connections = v.connections.saturating_sub(1);
                            v.message = message;
                        });
                    }
                    last = Some(error);
                }
                ForwardEvent::Stopped => break,
            }
        }
        self.sessions.with(|s| s.retain(|(key, _)| *key != id));
        self.update(id, |v| {
            v.connections = 0;
            match &last {
                Some(e) if matches!(e.kind, ErrorKind::Replaced | ErrorKind::NotFound) => {
                    v.state = "replaced".into();
                    v.message = if v.kind == "Pod" {
                        "The Pod was replaced; forwarding stopped.".into()
                    } else {
                        "Its Pod was replaced; forwarding stopped.".into()
                    };
                }
                Some(e) => {
                    v.state = "failed".into();
                    v.message = e.message.clone();
                }
                None => {
                    v.state = "failed".into();
                    v.message = "Forwarding stopped.".into();
                }
            }
        });
    }

    /// Applies `change` to forward `id`; false when it is gone (stopped).
    fn update(self, id: u32, change: impl FnOnce(&mut ForwardView)) -> bool {
        let mut found = false;
        let mut evicted = None;
        self.views.update(|views| {
            if let Some(view) = views.iter_mut().find(|v| v.id == id) {
                change(view);
                found = true;
            }
            evicted = evict_excess_failure(views);
        });
        if let Some(id) = evicted {
            self.forget_origin(id);
        }
        found
    }

    /// Stops a forward; a running one is kept in Recent.
    pub fn stop(self, id: u32) {
        let removed = self.views.with(|v| v.iter().find(|v| v.id == id).cloned());
        self.views.update(|v| v.retain(|v| v.id != id));
        drop(self.sessions.with(|s| {
            s.iter()
                .position(|(key, _)| *key == id)
                .map(|at| s.remove(at))
        }));
        let Some(view) = removed else { return };
        if !matches!(view.state.as_str(), "live" | "starting") {
            self.forget_origin(id);
            return;
        }
        if let Some(origin) = self.origin(id) {
            self.sources
                .with(|s| s.push((id, origin.connection.id.to_string())));
        }
        let entry = RecentForwardView {
            id,
            kind: view.kind,
            name: view.name,
            namespace: view.namespace,
            cluster: view.cluster,
            remote: view.remote,
            local: view.local.unwrap_or(view.remote),
            ..RecentForwardView::default()
        };
        let mut dropped = Vec::new();
        self.recent.update(|recent| {
            recent.retain(|r| {
                let same = r.cluster == entry.cluster
                    && r.kind == entry.kind
                    && r.name == entry.name
                    && r.namespace == entry.namespace
                    && r.remote == entry.remote;
                if same {
                    dropped.push(r.id);
                }
                !same
            });
            recent.insert(0, entry);
            while recent.len() > MAX_RECENT {
                if let Some(old) = recent.pop() {
                    dropped.push(old.id);
                }
            }
        });
        for old in dropped {
            self.forget_origin(old);
        }
        self.persist();
    }

    /// The resource's Ports, shown within a few seconds, take the keyboard.
    pub fn request_keyboard(self, uid: String) {
        self.keyboard_request
            .set(Some((uid, std::time::Instant::now())));
    }

    pub fn stop_all(self) {
        let ids: Vec<u32> = self.views.with(|v| {
            v.iter()
                .filter(|v| matches!(v.state.as_str(), "live" | "starting"))
                .map(|v| v.id)
                .collect()
        });
        for id in ids {
            self.stop(id);
        }
    }

    /// Recent as the Forwards page shows it: an entry saved from another
    /// connection cannot start until that connection is live again.
    pub fn recent_views(self, c: workspace::State) -> Vec<RecentForwardView> {
        let live = c
            .kube_service
            .with(|s| s.accepted_connection())
            .map(|k| k.id.to_string());
        let mut recent = self.recent.get();
        for entry in &mut recent {
            entry.startable = !self.resolving.with(|r| r.contains(&entry.id))
                && (self.origin(entry.id).is_some()
                    || self
                        .source(entry.id)
                        .is_some_and(|s| live.as_ref() == Some(&s)));
        }
        recent
    }

    /// Starts a recent forward again, on its local port when that is free. One
    /// saved by an earlier launch is found again by name on its own connection.
    pub fn restart(self, c: workspace::State, id: u32) -> Option<u32> {
        if self.full(c) {
            return None;
        }
        let recent = self
            .recent
            .with(|r| r.iter().find(|r| r.id == id).cloned())?;
        let local = u16::try_from(recent.local).map_or(Local::Same, Local::Prefer);
        let Some(origin) = self.origin(id) else {
            self.resolve(c, recent, local);
            return None;
        };
        self.recent.update(|r| r.retain(|r| r.id != id));
        self.forget_origin(id);
        self.persist();
        self.start(c, origin.connection, origin.resource, origin.remote, local)
    }

    /// Finds a saved entry's resource by name, off the UI thread, and starts it.
    fn resolve(self, c: workspace::State, recent: RecentForwardView, local: Local) {
        let id = recent.id;
        let source = self.source(id);
        let Some(connection) = c
            .kube_service
            .with(|s| s.accepted_connection())
            .filter(|k| source.as_deref() == Some(&*k.id))
        else {
            return;
        };
        let (Some(api_version), Ok(remote)) =
            (api_version(&recent.kind), u16::try_from(recent.remote))
        else {
            return;
        };
        if self.resolving.with(|r| r.contains(&id)) {
            return;
        }
        self.resolving.with(|r| r.push(id));
        self.set_message(id, String::new());
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn({
            let connection = connection.clone();
            let (kind, namespace, name) = (
                recent.kind.clone(),
                recent.namespace.clone(),
                recent.name.clone(),
            );
            async move {
                connection
                    .current_session_resource(api_version, &kind, &namespace, &name)
                    .await
            }
        });
        self.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.resolving.with(|r| r.retain(|r| *r != id));
                // Removed while it was being found.
                if !self.recent.with(|r| r.iter().any(|r| r.id == id)) {
                    return;
                }
                match result {
                    Ok(Ok(resource)) => {
                        if self.full(c) {
                            return;
                        }
                        self.recent.update(|r| r.retain(|r| r.id != id));
                        self.forget_origin(id);
                        self.persist();
                        self.start(c, connection, resource, remote, local);
                    }
                    Ok(Err(error)) => self.set_message(
                        id,
                        if error.kind == ErrorKind::NotFound {
                            format!("{} {} is gone.", recent.kind, recent.name)
                        } else {
                            error.message
                        },
                    ),
                    Err(_) => self.set_message(id, "Forwarding could not start.".into()),
                }
            })
        });
    }

    fn set_message(self, id: u32, message: String) {
        self.recent.update(|r| {
            if let Some(entry) = r.iter_mut().find(|r| r.id == id) {
                entry.message = message;
            }
        });
    }

    /// Writes Recent beside the settings, off the UI thread; a later write wins.
    /// Running forwards lead, so the next launch offers them again.
    fn persist(self) {
        let Some(path) = self.store.with(|s| s.clone()) else {
            return;
        };
        let running: Vec<(RecentForwardView, String)> = self.views.with(|views| {
            views
                .iter()
                .filter(|v| v.state == "live")
                .filter_map(|v| {
                    let origin = self.origin(v.id)?;
                    Some((
                        RecentForwardView {
                            kind: v.kind.clone(),
                            name: v.name.clone(),
                            namespace: v.namespace.clone(),
                            cluster: v.cluster.clone(),
                            remote: v.remote,
                            local: v.local.unwrap_or(v.remote),
                            ..RecentForwardView::default()
                        },
                        origin.connection.id.to_string(),
                    ))
                })
                .collect()
        });
        let stopped: Vec<(RecentForwardView, String)> = self.recent.with(|recent| {
            recent
                .iter()
                .filter_map(|r| Some((r.clone(), self.source(r.id)?)))
                .collect()
        });
        let mut seen = std::collections::BTreeSet::new();
        let recent: Vec<Value> = running
            .into_iter()
            .chain(stopped)
            .filter(|(r, _)| {
                seen.insert((
                    r.cluster.clone(),
                    r.kind.clone(),
                    r.namespace.clone(),
                    r.name.clone(),
                    r.remote,
                ))
            })
            .take(MAX_RECENT)
            .map(|(r, source)| {
                json!({
                    "connection": source,
                    "cluster": r.cluster,
                    "kind": r.kind,
                    "namespace": r.namespace,
                    "name": r.name,
                    "remote": r.remote,
                    "local": r.local,
                })
            })
            .collect();
        let mut document = serde_json::Map::new();
        document.insert("version".into(), json!(1));
        document.insert("recent".into(), Value::Array(recent));
        use std::sync::atomic::Ordering;
        let generation = STORE_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = std::thread::Builder::new()
            .name("kithscope-forwards-store".into())
            .spawn(move || {
                let _write = STORE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
                if STORE_GENERATION.load(Ordering::Acquire) == generation {
                    let _ = crate::appearance::write_document(&path, document);
                }
            });
    }

    /// Starts a stopped or failed forward again on the same origin: a Service or
    /// workload resolves its current Pod; a replaced Pod reports that again.
    pub fn retry(self, c: workspace::State, id: u32) -> Option<u32> {
        if self.full(c) {
            return None;
        }
        let view = self
            .views
            .with(|v| v.iter().find(|v| v.id == id).cloned())?;
        let origin = self.origin(id)?;
        self.views.update(|v| v.retain(|v| v.id != id));
        self.forget_origin(id);
        let local = view
            .local
            .and_then(|p| u16::try_from(p).ok())
            .map_or(Local::Same, Local::Prefer);
        self.start(c, origin.connection, origin.resource, origin.remote, local)
    }

    pub fn forget(self, id: u32) {
        let saved = self.recent.with(|r| r.iter().any(|r| r.id == id));
        self.recent.update(|r| r.retain(|r| r.id != id));
        self.views.update(|v| {
            v.retain(|v| v.id != id || matches!(v.state.as_str(), "live" | "starting"))
        });
        self.forget_origin(id);
        if saved {
            self.persist();
        }
    }

    fn same_origin(self, id: u32, resource: &SessionResource) -> bool {
        self.origins.with(|origins| {
            origins
                .iter()
                .any(|(key, origin)| *key == id && origin.resource.same_session_target(resource))
        })
    }
    fn origin(self, id: u32) -> Option<Origin> {
        self.origins
            .with(|o| o.iter().find(|(key, _)| *key == id).map(|(_, o)| o.clone()))
    }
    fn source(self, id: u32) -> Option<String> {
        self.sources
            .with(|s| s.iter().find(|(key, _)| *key == id).map(|(_, s)| s.clone()))
    }
    fn forget_origin(self, id: u32) {
        self.origins.with(|o| o.retain(|(key, _)| *key != id));
        self.sources.with(|s| s.retain(|(key, _)| *key != id));
    }
}

/// The session resource of a native list's Pod or Deployment.
pub(crate) fn native_resource(target: &kithscope_kube::Target) -> SessionResource {
    let (api_version, kind) = if target.kind == kithscope_kube::Kind::Deployments {
        ("apps/v1", "Deployment")
    } else {
        ("v1", "Pod")
    };
    SessionResource {
        stamp: target.stamp.clone(),
        api_version: api_version.into(),
        kind: kind.into(),
        namespace: target.namespace.clone(),
        name: target.name.clone(),
        uid: target.uid.clone(),
    }
}

/// The session resource of a generic list's namespaced resource.
pub(crate) fn dynamic_resource(
    target: &kithscope_kube::dynamic::ResourceTarget,
) -> Option<SessionResource> {
    Some(SessionResource {
        stamp: target.stamp.clone(),
        api_version: target.resource.api_version(),
        kind: target.resource.kind.clone(),
        namespace: target.namespace.clone()?,
        name: target.name.clone(),
        uid: target.uid.clone(),
    })
}

/// Where a ports section forwards to: the resource it shows, resolved when
/// pressed so a stale or replaced target is never used.
pub(crate) type OriginSource = std::rc::Rc<dyn Fn() -> Option<(Connection, SessionResource)>>;

/// The declared ports of a resource, each forwardable in place: Forward (⌄
/// for a chosen local port), then the address while it runs, with its
/// connections, copy and stop. ⌥⌘F puts the rows under the keyboard while
/// `keyboard()` is true.
pub(crate) fn ports_section(
    c: workspace::State,
    source: OriginSource,
    ports: Vec<(String, u16, String)>,
    keyboard: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    use crate::appearance as theme;
    use crate::presentation::{TextStyle, Typeset};
    let Some(controller) = use_context::<Controller>() else {
        return view().into_element();
    };
    let tcp: Vec<(String, u16)> = ports
        .into_iter()
        .filter(|(_, _, protocol)| protocol.eq_ignore_ascii_case("TCP"))
        .map(|(name, port, _)| (name, port))
        .collect();
    if tcp.is_empty() {
        return view().into_element();
    }
    let count = tcp.len();
    let uid = {
        let source = source.clone();
        computed(move || source().map(|(_, r)| r.uid).unwrap_or_default())
    };
    // ⌥⌘F: the highlighted row while the rows hold the keyboard. The
    // controller holds it by resource, so an inspector that re-renders while
    // its inspection loads keeps it.
    let quick = computed(move || {
        if !keyboard() {
            return None;
        }
        let id = uid.get();
        controller.keyboard.with(|held| {
            held.as_ref()
                .filter(|(held, _)| !id.is_empty() && *held == id)
                .map(|(_, at)| (*at).min(count - 1))
        })
    });
    let set_quick = move |at: Option<usize>| {
        let id = uid.get_untracked();
        controller
            .keyboard
            .set(at.filter(|_| !id.is_empty()).map(|at| (id, at)));
    };
    // Another resource shown here: the keyboard no longer belongs to the old one.
    effect(move || {
        let id = uid.get();
        if !id.is_empty()
            && controller
                .keyboard
                .with_untracked(|held| held.as_ref().is_some_and(|(held, _)| *held != id))
        {
            controller.keyboard.set(None);
        }
    });
    controller.mounted.replace(controller.mounted.get() + 1);
    cleanup(move || {
        controller
            .mounted
            .replace(controller.mounted.get().saturating_sub(1));
        nsh_core::element::after_answer(move || {
            if controller.mounted.get() == 0 {
                controller.keyboard.set(None);
                c.ports_keyboard.set(false);
            }
        });
    });
    let start = {
        let source = source.clone();
        move |port: u16, local: Local| {
            if let Some((connection, resource)) = source() {
                controller.start(c, connection, resource, port, local);
            }
        }
    };
    // A row menu's "Forward port" asks its resource's Ports for the
    // keyboard; they mount after the request, once the inspection loads,
    // and another resource's Ports still showing must not take it.
    effect(move || {
        let fresh = controller.keyboard_request.with(|request| {
            request.as_ref().is_some_and(|(id, at)| {
                uid.with(|uid| uid == id) && at.elapsed() < std::time::Duration::from_secs(5)
            })
        });
        if fresh && keyboard() {
            controller.keyboard_request.set(None);
            set_quick(Some(0));
        }
    });
    effect(move || {
        if !keyboard() {
            return;
        }
        on_key_with(
            "mod+alt+f",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                repeat: false,
                ..Default::default()
            },
            move |_| set_quick(Some(0)),
        );
    });
    effect(move || c.ports_keyboard.set(quick.get().is_some()));
    // A focused list takes arrow keys natively: while the Ports hold the
    // keyboard they hold the focus too, and Esc gives it back to the list.
    // Taking it also brings the rows into view (a row menu's "Forward port"
    // opens an inspector whose Ports may sit below the fold). Both wait for
    // laid-out frames: the inspector is new, and a closing row menu hands the
    // focus back to the list as it goes.
    let held = stored(false);
    let focus_ports = element_ref();
    let section = element_ref();
    effect(move || {
        let now = quick.get().is_some();
        if now && !held.get() {
            Owner::current().run(|| {
                spawn(async move {
                    for _ in 0..2 {
                        nsh_core::element::next_frame().await;
                        if quick.get_untracked().is_none() {
                            return;
                        }
                        c.blur_table();
                        focus_ports.focus();
                    }
                    let mut options = nsh_core::RevealOptions::default();
                    options.vertical = nsh_core::ScrollAlignment::Nearest;
                    options.animated = !nsh_core::element::reduce_motion();
                    section.reveal(options);
                })
            });
        }
        held.replace(now);
    });
    let quick_keys = tcp.clone();
    let quick_start = start.clone();
    effect(move || {
        let Some(at) = quick.get() else { return };
        let options = KeyOptions {
            when: nsh_core::keymap::When::Always,
            repeat: true,
            ..Default::default()
        };
        on_key_with("down", options, move |_| {
            set_quick(Some((at + 1).min(count - 1)))
        });
        on_key_with("up", options, move |_| {
            set_quick(Some(at.saturating_sub(1)))
        });
        let port = quick_keys[at].1;
        let start = quick_start.clone();
        on_key_with(
            "enter",
            KeyOptions {
                repeat: false,
                ..options
            },
            move |_| {
                set_quick(None);
                start(port, Local::Same);
            },
        );
        on_key_with(
            "escape",
            KeyOptions {
                repeat: false,
                ..options
            },
            move |_| {
                set_quick(None);
                c.focus_table();
            },
        );
    });
    view()
        .element_ref(&section)
        .gap(px(6.))
        .child(
            view()
                .element_ref(&focus_ports)
                .focusable(true)
                .label("Ports")
                .size(px(1.))
                .absolute(),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .child(
                    text("Ports")
                        .typeset(TextStyle::Label)
                        .text_color(theme::text)
                        .flex_1(),
                )
                .child(dynamic(move || {
                    text(if quick.get().is_some() {
                        "↑↓ choose · ↩ forward · esc"
                    } else {
                        "⌥⌘F"
                    })
                    .typeset(TextStyle::Meta)
                    .text_color(theme::muted)
                })),
        )
        .child(
            view()
                .rounded(px(10.))
                .border_1()
                .border_color(theme::border)
                .bg(theme::raised)
                .children(
                    tcp.into_iter()
                        .enumerate()
                        .map(move |(index, (name, port))| {
                            port_row(
                                controller,
                                source.clone(),
                                start.clone(),
                                quick,
                                index,
                                index + 1 == count,
                                name,
                                port,
                            )
                        }),
                ),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn port_row(
    controller: Controller,
    source: OriginSource,
    start: impl Fn(u16, Local) + Clone + 'static,
    quick: Memo<Option<usize>>,
    index: usize,
    last: bool,
    name: String,
    port: u16,
) -> impl IntoElement {
    use crate::presentation::{TextStyle, Typeset};
    use crate::{appearance as theme, presentation::*};
    use nsh_base::button;
    let forward =
        computed(move || source().and_then(|(_, resource)| controller.find(&resource, port)));
    // What the controls depend on: a connection coming or going updates its
    // count in place and never rebuilds the buttons under the pointer.
    let running = computed(move || {
        forward
            .get()
            .filter(|f| f.state == "live" || f.state == "starting")
            .map(|f| (f.id, f.local.unwrap_or(0), f.state == "live"))
    });
    let connections = move || forward.get().map_or(0, |f| f.connections);
    let choosing = signal(false);
    let chosen = signal(port.to_string());
    let label = if name.is_empty() {
        port.to_string()
    } else {
        name.clone()
    };
    let start_same = {
        let start = start.clone();
        move || start(port, Local::Same)
    };
    let start_chosen = {
        let start = start.clone();
        move || {
            if let Ok(local) = chosen.get_untracked().trim().parse::<u16>()
                && local > 0
            {
                choosing.set(false);
                start(port, Local::Exact(local));
            }
        }
    };
    view()
        .px(px(12.))
        .py(px(6.))
        .gap(px(6.))
        .rounded(px(8.))
        .map(|row| {
            if last {
                row
            } else {
                row.border_b_1().border_color(theme::line)
            }
        })
        .border_color(move || {
            if quick.get() == Some(index) {
                theme::accent()
            } else {
                theme::line()
            }
        })
        .style_when(move || quick.get() == Some(index), |s| s.border_2())
        .child(
            view()
                .min_h(px(28.))
                .flex_row()
                .items_center()
                .gap(px(10.))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(1.))
                        .child(
                            view()
                                .flex_row()
                                .items_baseline()
                                .gap(px(8.))
                                .child(text(label.clone()).typeset(TextStyle::BodyStrong))
                                .child(
                                    text(format!("{port}/TCP"))
                                        .typeset(TextStyle::Caption)
                                        .font_family("monospace")
                                        .text_color(theme::muted),
                                ),
                        )
                        .child(dynamic(move || {
                            forward.get().filter(|f| !f.via.is_empty()).map(|f| {
                                text(format!("via {}", f.via))
                                    .typeset(TextStyle::Meta)
                                    .text_color(theme::muted)
                                    .truncate()
                            })
                        })),
                )
                .child(dynamic(move || {
                    let start_same = start_same.clone();
                    match running.get() {
                        // One split control: Forward and its local-port chevron
                        // share one outline, a hairline between them.
                        None => view()
                            .flex_row()
                            .items_center()
                            .app_class("border border-border rounded-(--radius) overflow-hidden")
                            .child(
                                button()
                                    .app_class(control_class)
                                    .rounded(px(0.))
                                    .h(px(26.))
                                    .px(px(10.))
                                    .accessibility_label(format!("Forward port {label}"))
                                    .on_press(start_same)
                                    .child(
                                        control_content(0.)
                                            .child(text("Forward").typeset(TextStyle::Caption)),
                                    ),
                            )
                            .child(view().w(px(1.)).h(px(14.)).app_class("bg-border"))
                            .child(
                                button()
                                    .app_class(control_class)
                                    .rounded(px(0.))
                                    .h(px(26.))
                                    .w(px(24.))
                                    .accessibility_label(format!(
                                        "Forward port {label} to a chosen local port"
                                    ))
                                    .on_press(move || choosing.set(!choosing.get_untracked()))
                                    .child(
                                        control_content(0.)
                                            .justify_center()
                                            .child(icon("chevron-down")),
                                    ),
                            )
                            .into_element(),
                        Some((id, local, live)) => view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                button()
                                    .app_class(control_class)
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(7.))
                                    .bg(move || {
                                        if live {
                                            theme::success().opacity(0.12)
                                        } else {
                                            theme::surface()
                                        }
                                    })
                                    .accessibility_label(format!(
                                        "Open localhost:{local} in the browser"
                                    ))
                                    .disabled(!live)
                                    .on_press(move || {
                                        // The answer arrives later; nothing waits on it.
                                        let opening = nsh_core::element::open_url(format!(
                                            "http://localhost:{local}"
                                        ));
                                        spawn(async move {
                                            let _ = opening.await;
                                        });
                                    })
                                    .child(
                                        control_content(6.)
                                            .child(view().size(px(7.)).rounded_full().bg(
                                                move || {
                                                    if live {
                                                        theme::success()
                                                    } else {
                                                        theme::muted()
                                                    }
                                                },
                                            ))
                                            .child(
                                                text(if local == 0 {
                                                    "localhost:…".to_string()
                                                } else {
                                                    format!("localhost:{local}")
                                                })
                                                .typeset(TextStyle::Caption)
                                                .font_family("monospace")
                                                .text_color(move || {
                                                    if live {
                                                        theme::success()
                                                    } else {
                                                        theme::muted()
                                                    }
                                                }),
                                            ),
                                    ),
                            )
                            .child(
                                text(move || {
                                    if live {
                                        connections().to_string()
                                    } else {
                                        String::new()
                                    }
                                })
                                .typeset(TextStyle::Meta)
                                .text_color(theme::muted),
                            )
                            .child(quiet_button(
                                format!("Copy localhost:{local}"),
                                "copy",
                                move || {
                                    drop(nsh_core::element::set_clipboard_text(format!(
                                        "http://localhost:{local}"
                                    )));
                                },
                            ))
                            .child(quiet_button(
                                format!("Stop forwarding port {label}"),
                                "x",
                                move || controller.stop(id),
                            ))
                            .into_element(),
                    }
                })),
        )
        .child(dynamic(move || {
            forward
                .get()
                .filter(|f| matches!(f.state.as_str(), "failed" | "replaced"))
                .map(|f| {
                    text(f.message)
                        .typeset(TextStyle::Caption)
                        .text_color(theme::danger)
                })
        }))
        .child(when(
            move || choosing.get(),
            move || {
                let start_chosen = start_chosen.clone();
                let submit = start_chosen.clone();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        nsh_core::element::input()
                            .app_class(field_class)
                            .flex_1()
                            .label(format!("Local port for {port}"))
                            .placeholder("Local port")
                            .value(chosen)
                            .on_change(move |v: &str| {
                                chosen.set(v.chars().filter(char::is_ascii_digit).take(5).collect())
                            })
                            .on_submit(move |_: &str| submit()),
                    )
                    .child(
                        button()
                            .app_class(control_class)
                            .h(px(28.))
                            .px(px(10.))
                            .accessibility_label("Cancel choosing a local port")
                            .on_press(move || choosing.set(false))
                            .child(
                                control_content(0.)
                                    .child(text("Cancel").typeset(TextStyle::Caption)),
                            ),
                    )
                    .child(
                        button()
                            .app_class(primary_control_class)
                            .h(px(28.))
                            .px(px(12.))
                            .accessibility_label(format!(
                                "Forward port {port} to the chosen local port"
                            ))
                            .on_press(start_chosen)
                            .child(
                                control_content(0.).child(
                                    text("Forward")
                                        .typeset(TextStyle::Caption)
                                        .text_color(theme::primary_foreground),
                                ),
                            ),
                    )
            },
        ))
}

/// Forwardable ports of the generic inspector's or page's resource.
#[derive(Clone, Debug, PartialEq, Props)]
pub struct WorkflowForwardPortsProps {
    /// Whether ⌥⌘F may put these ports under the keyboard.
    pub active: Prop<bool>,
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct PageForwardPortsProps {
    /// The container whose declared ports this section forwards.
    pub container: Prop<String>,
}
/// A resource page's Ports: the page's own connection and target, kept while
/// the user browses elsewhere.
#[component]
pub fn PageForwardPorts(props: PageForwardPortsProps) -> impl IntoElement {
    let Some(c) = use_context::<workspace::State>() else {
        return view().into_element();
    };
    let Some(page) = use_context::<crate::resource_pages::Page>() else {
        return view().into_element();
    };
    let (Some(connection), Some(target)) = (page.connection.clone(), page.target.clone()) else {
        return view().into_element();
    };
    let resource = native_resource(&target);
    let source: OriginSource =
        std::rc::Rc::new(move || Some((connection.clone(), resource.clone())));
    dynamic(move || {
        let ports = page.container_ports(&props.container.get());
        ports_section(c, source.clone(), ports, || false).into_element()
    })
    .into_element()
}

/// The generic list's Ports: a Service, workload or Pod forwards in place.
#[component]
pub fn WorkflowForwardPorts(props: WorkflowForwardPortsProps) -> impl IntoElement {
    let Some(c) = use_context::<workspace::State>() else {
        return view().into_element();
    };
    let Some(workflow) = use_context::<crate::resource_workflow::Controller>() else {
        return view().into_element();
    };
    let shown = computed(move || {
        workflow
            .forward_target()
            .filter(|(_, target, ports)| target.namespace.is_some() && !ports.is_empty())
            .map(|(_, target, ports)| (target.uid, ports))
    });
    dynamic(move || {
        let Some((uid, ports)) = shown.get() else {
            return view().into_element();
        };
        let source: OriginSource = std::rc::Rc::new(move || {
            let (connection, target, _) = untracked(|| workflow.forward_target())?;
            (target.uid == uid)
                .then(|| dynamic_resource(&target))
                .flatten()
                .map(|resource| (connection, resource))
        });
        ports_section(
            c,
            source,
            ports
                .into_iter()
                .filter_map(|p| Some((p.name, u16::try_from(p.port).ok()?, p.protocol)))
                .collect(),
            move || props.active.get() && c.generic_route.get(),
        )
        .into_element()
    })
    .into_element()
}

#[cfg(test)]
mod store_tests {
    use super::*;

    #[test]
    fn failed_and_replaced_forwards_evict_only_the_oldest_retry_origin() {
        let mut views = vec![ForwardView {
            id: 1,
            state: "live".into(),
            ..Default::default()
        }];
        for id in 2..30 {
            views.push(ForwardView {
                id,
                state: if id % 2 == 0 { "failed" } else { "replaced" }.into(),
                ..Default::default()
            });
            assert_eq!(
                evict_excess_failure(&mut views),
                (id > 1 + MAX_FORWARDS as u32).then(|| id - MAX_FORWARDS as u32)
            );
            assert_eq!(views[0].id, 1);
            assert!(views.len() <= 1 + MAX_FORWARDS);
        }
    }

    #[test]
    fn a_saved_store_keeps_only_valid_entries_within_the_limit() {
        let dir = std::env::temp_dir().join(format!("kithscope-forwards-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("forwards.json");
        let entry = |kind: &str, name: &str, remote: u64| {
            json!({"connection":"selected:x","cluster":"c","kind":kind,"namespace":"default",
                "name":name,"portName":"http","remote":remote,"local":remote})
        };
        let mut recent = vec![
            entry("Secret", "web", 80),
            entry("Pod", "Web", 80),
            entry("Pod", "web", 0),
            entry("Pod", "web", 70000),
        ];
        recent.extend((0..12).map(|i| entry("Service", &format!("svc-{i}"), 8080)));
        std::fs::write(&path, json!({"version":1,"recent":recent}).to_string()).unwrap();
        let saved = load_saved(&path);
        // The first eight entries are read; the four malformed ones are dropped.
        assert_eq!(saved.len(), 4);
        assert!(
            saved
                .iter()
                .all(|(r, c)| r.kind == "Service" && c == "selected:x")
        );
        std::fs::write(&path, "{").unwrap();
        assert!(load_saved(&path).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
