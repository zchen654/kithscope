//! The Connections page and the sidebar's context list: every context of the
//! remembered kubeconfig files, grouped by file, with its flavour badge. The
//! TSX page sends commands; files are read and written off the UI thread.
use crate::cluster_flavour::{self, Flavour};
use crate::connections::{self as conn, Entry, KubeFile, MAX_FILES};
use crate::workspace::State;
use kithscope_kube::ContextChoice;
use nsh_core::prelude::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One kubeconfig file as last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileContexts {
    pub contexts: Vec<ContextChoice>,
    pub error: String,
    pub reading: bool,
    /// A removed and re-added path must not receive an earlier read.
    pub(crate) generation: u64,
    /// Read at least once.
    pub read: bool,
}

/// Stable ids for (file, context) pairs, shared by the page and the sidebar.
static IDS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
pub(crate) fn id_for(path: &str, context: &str) -> u32 {
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = ids.iter().position(|(p, c)| p == path && c == context) {
        return i as u32 + 1;
    }
    ids.push((path.to_owned(), context.to_owned()));
    ids.len() as u32
}
pub(crate) fn key_for(id: u32) -> Option<(String, String)> {
    let ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    ids.get((id as usize).checked_sub(1)?).cloned()
}

/// A listed context: its preferences (saved or default) and how it shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub id: u32,
    pub entry: Entry,
    pub file: String,
    pub meta: String,
    /// The picker's account and region, or the endpoint.
    pub short: String,
    pub account: Option<String>,
    /// "Certificate expires in 5 h": a certificate user's expiry within a week.
    pub warning: String,
    pub flavour: Option<Flavour>,
    pub hidden: bool,
    /// Saved preferences exist (named, scoped or connected before).
    pub saved: bool,
}

/// `/Users/me/.kube/config` → `~/.kube/config`.
pub(crate) fn file_label(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&format!("{home}/")) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

/// Where a context is, briefly: an EKS ARN's region and account, a managed
/// cluster host's region (EKS, AKS), else the API server's host and port.
fn location(entry: &Entry, choice: Option<&ContextChoice>) -> Option<String> {
    if let Some((_, region, account)) = cluster_flavour::eks_arn(&entry.context) {
        return Some(format!("{region} · {account}"));
    }
    let server = choice?.server.as_deref()?;
    let host = server.rsplit_once(':').map_or(server, |(h, _)| h);
    let labels: Vec<&str> = host.split('.').collect();
    // <id>.<gr7>.<region>.eks.amazonaws.com, <name>.hcp.<region>.azmk8s.io
    let managed = |suffix: &[&str]| {
        labels.len() > suffix.len() && labels[labels.len() - suffix.len()..] == *suffix
    };
    if managed(&["eks", "amazonaws", "com"]) || managed(&["azmk8s", "io"]) {
        let at = labels.len() - if managed(&["azmk8s", "io"]) { 3 } else { 4 };
        return Some(labels[at].to_owned());
    }
    Some(server.to_owned())
}

/// The picker's location line and the account used on the trigger.
fn picker_location(entry: &Entry, choice: Option<&ContextChoice>) -> (String, Option<String>) {
    let arn = cluster_flavour::eks_arn(&entry.context)
        .or_else(|| choice.and_then(|c| cluster_flavour::eks_arn(&c.cluster)));
    if let Some((_, region, account)) = arn {
        (
            format!("Account {account} · {region}"),
            Some(account.to_owned()),
        )
    } else {
        (location(entry, choice).unwrap_or_default(), None)
    }
}

pub(crate) fn scope_label(entry: &Entry) -> String {
    match entry.namespaces.as_slice() {
        [] => entry.namespace.clone(),
        [one] => one.clone(),
        many => format!("{} namespaces", many.len()),
    }
}

fn meta(entry: &Entry, choice: Option<&ContextChoice>) -> String {
    let mut parts = Vec::<String>::new();
    let derived = cluster_flavour::default_name(&entry.context);
    // An EKS ARN says no more than its region and account, shown below.
    if entry.name != entry.context
        && entry.name != derived
        && cluster_flavour::eks_arn(&entry.context).is_none()
    {
        parts.push(entry.context.clone());
    }
    let scope = scope_label(entry);
    if !scope.is_empty() {
        parts.push(scope);
    }
    parts.extend(location(entry, choice));
    if let Some(exec) = choice.and_then(|c| c.exec.as_deref()) {
        parts.push(exec.to_owned());
    }
    parts.join(" · ")
}

/// A client certificate that expired, or expires within a week.
fn certificate_warning(expires: Option<i64>, now: i64) -> String {
    let Some(expires) = expires else {
        return String::new();
    };
    let left = expires.saturating_sub(now);
    if left <= 0 {
        let date = jiff::Timestamp::from_second(expires)
            .map(|at| at.strftime("%Y-%m-%d").to_string())
            .unwrap_or_default();
        return format!("Certificate expired {date}");
    }
    if left > 7 * 24 * 3600 {
        return String::new();
    }
    let hours = left / 3600;
    if hours < 1 {
        format!("Certificate expires in {} min", (left / 60).max(1))
    } else if hours < 48 {
        format!("Certificate expires in {hours} h")
    } else {
        format!("Certificate expires in {} days", hours / 24)
    }
}

fn default_entry(path: &str, choice: &ContextChoice) -> Entry {
    let namespace = choice.namespace.clone().unwrap_or_default();
    Entry {
        name: cluster_flavour::default_name(&choice.name)
            .chars()
            .take(120)
            .collect(),
        path: path.to_owned(),
        context: choice.name.clone(),
        namespaces: if namespace.is_empty() {
            vec![]
        } else {
            vec![namespace.clone()]
        },
        namespace,
        ..Entry::default()
    }
}

/// Every context of every remembered file, in file order. A file not read yet
/// (or unreadable) lists its saved connections so they stay usable.
pub(crate) fn listed(
    catalog: &conn::Catalog,
    read: &BTreeMap<String, FileContexts>,
) -> Vec<Listed> {
    let mut out = Vec::new();
    for file in &catalog.files {
        let saved = |context: &str| {
            catalog
                .entries
                .iter()
                .find(|e| e.path == file.path && e.context == context)
        };
        let state = read.get(&file.path);
        match state {
            Some(state) if state.read && state.error.is_empty() => {
                for choice in &state.contexts {
                    let prefs = saved(&choice.name);
                    let mut entry = prefs
                        .cloned()
                        .unwrap_or_else(|| default_entry(&file.path, choice));
                    // A name that is only the context (saved before names were
                    // derived) shows the derived name, as an ARN's cluster.
                    if entry.name == entry.context {
                        entry.name = cluster_flavour::default_name(&entry.context);
                    }
                    let flavour = cluster_flavour::detect(choice)
                        .or_else(|| cluster_flavour::by_badge(&entry.flavour));
                    let (short, account) = picker_location(&entry, Some(choice));
                    out.push(Listed {
                        id: id_for(&file.path, &choice.name),
                        meta: meta(&entry, Some(choice)),
                        short,
                        account,
                        warning: certificate_warning(
                            choice.certificate_expires,
                            crate::worker::now() as i64,
                        ),
                        hidden: file.hidden.contains(&choice.name),
                        saved: prefs.is_some(),
                        file: file.path.clone(),
                        flavour,
                        entry,
                    });
                }
            }
            _ => {
                for entry in catalog.entries.iter().filter(|e| e.path == file.path) {
                    let (short, account) = picker_location(entry, None);
                    out.push(Listed {
                        id: id_for(&file.path, &entry.context),
                        meta: meta(entry, None),
                        short,
                        account,
                        warning: String::new(),
                        hidden: file.hidden.contains(&entry.context),
                        saved: true,
                        file: file.path.clone(),
                        flavour: cluster_flavour::by_badge(&entry.flavour),
                        entry: entry.clone(),
                    });
                }
            }
        }
    }
    for entry in &catalog.entries {
        let Some(cloud) = &entry.cloud else { continue };
        let scope = if cloud.target.region.is_empty() {
            &cloud.profile.scope
        } else {
            &cloud.target.region
        };
        let account = (!cloud.account.is_empty()).then(|| cloud.account.clone());
        out.push(Listed {
            id: id_for(&entry.path, &entry.context),
            file: entry.path.clone(),
            entry: entry.clone(),
            flavour: cluster_flavour::by_badge(cloud.profile.provider.code()),
            meta: [cloud.profile.provider.code(), &cloud.account, scope]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            short: scope.clone(),
            account,
            warning: certificate_warning(cloud.certificate_expires, crate::worker::now() as i64),
            hidden: false,
            saved: true,
        });
    }
    out
}

/// The workspace's connection state word ("Live", "Connecting", …), or "".
pub(crate) fn connection_state(c: State) -> &'static str {
    if !c.live_mode.get() {
        return "";
    }
    match c.kube_view.with(|v| v.connection_label()) {
        "LIVE" => "Live",
        "CONNECTING" => "Connecting",
        "REFRESHING" => "Refreshing",
        "AUTH" => "Authentication failed",
        "SETUP" => "Setup needed",
        "LIMITED" => "Limited access",
        "RETRYING" => "Retrying",
        "OFFLINE" => "Offline",
        "TLS" => "TLS error",
        _ => "Unavailable",
    }
}

/// The connected (file, context), if any.
pub(crate) fn live_key(c: State) -> Option<(String, String)> {
    if !c.live_mode.get() {
        return None;
    }
    c.kube_service
        .with(|s| s.connection_config())
        .map(|config| (config.path.to_string_lossy().into_owned(), config.context))
}

/// Reads `only` (or every remembered file) again, off the UI thread.
pub(crate) fn reload(c: State, only: Option<String>) {
    let paths: Vec<String> = c.connections.with_untracked(|catalog| {
        catalog
            .files
            .iter()
            .map(|f| f.path.clone())
            .filter(|p| only.as_ref().is_none_or(|o| o == p))
            .collect()
    });
    for path in paths {
        if c.kubeconfigs
            .with_untracked(|all| all.get(&path).is_some_and(|f| f.reading))
        {
            continue;
        }
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_READ: AtomicU64 = AtomicU64::new(1);
        let generation = NEXT_READ.fetch_add(1, Ordering::Relaxed);
        c.kubeconfigs.update(|all| {
            let file = all.entry(path.clone()).or_default();
            file.reading = true;
            file.generation = generation;
        });
        c.owner.run(|| {
            spawn(async move {
                let target = path.clone();
                let result = conn::background(move || {
                    kithscope_kube::discover_contexts(PathBuf::from(target))
                })
                .await;
                c.kubeconfigs.update(|all| {
                    let Some(state) = all
                        .get_mut(&path)
                        .filter(|f| f.reading && f.generation == generation)
                    else {
                        return;
                    };
                    state.reading = false;
                    state.read = true;
                    match result {
                        Ok(Ok(contexts)) => {
                            state.contexts = contexts;
                            state.error.clear();
                        }
                        Ok(Err(e)) => state.error = e.message,
                        Err(e) => state.error = e,
                    }
                });
            })
        });
    }
}

/// Remembers kubeconfig files and reads them.
pub(crate) fn add_files(c: State, paths: Vec<String>) {
    let mut added = Vec::new();
    let mut full = false;
    c.connections.update(|catalog| {
        for path in paths {
            if path.is_empty()
                || path.len() > 4096
                || path.starts_with("cloud:")
                || catalog.files.iter().any(|f| f.path == path)
            {
                continue;
            }
            if catalog.files.len() >= MAX_FILES {
                full = true;
                break;
            }
            catalog.files.push(KubeFile {
                path: path.clone(),
                hidden: vec![],
            });
            added.push(path);
        }
    });
    if full {
        c.connection_message
            .set(format!("At most {MAX_FILES} kubeconfig files."));
    } else {
        c.connection_message.set(String::new());
    }
    if !added.is_empty() {
        conn::persist(c);
        for path in added {
            reload(c, Some(path));
        }
    }
}

/// `~/.kube/config`, only when the user chose it.
pub(crate) fn use_default(c: State) {
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
        c.connection_message.set("No home folder.".into());
        return;
    };
    let path = PathBuf::from(home).join(".kube").join("config");
    c.owner.run(|| {
        spawn(async move {
            let probe = path.clone();
            match conn::background(move || probe.is_file()).await {
                Ok(true) => add_files(c, vec![path.to_string_lossy().into_owned()]),
                _ => c
                    .connection_message
                    .set("~/.kube/config was not found.".into()),
            }
        })
    });
}

pub(crate) fn remove_file(c: State, path: &str) {
    c.connections.update(|catalog| {
        catalog.files.retain(|f| f.path != path);
        catalog.entries.retain(|e| e.path != path);
        catalog.recent.retain(|r| r.path != path);
        catalog.selected = catalog
            .selected
            .min(catalog.entries.len().saturating_sub(1));
    });
    c.kubeconfigs.update(|all| {
        all.remove(path);
    });
    conn::persist(c);
}

pub(crate) fn set_hidden(c: State, path: &str, context: &str, hidden: bool) {
    c.connections.update(|catalog| {
        if let Some(file) = catalog.files.iter_mut().find(|f| f.path == path) {
            file.hidden.retain(|h| h != context);
            if hidden {
                file.hidden.push(context.to_owned());
            }
        }
    });
    conn::persist(c);
}

/// Saves a context's preferences, keeping any it had.
pub(crate) fn save_preferences(
    c: State,
    listed: &Listed,
    name: &str,
    namespace: &str,
    history_off: bool,
) -> bool {
    let name = name.trim();
    let namespace = namespace.trim();
    if !namespace.is_empty() && !crate::namespace::valid_namespace(namespace) {
        c.connection_message.set(
            "Use a valid namespace: lowercase letters, digits and hyphens, maximum 63 bytes."
                .into(),
        );
        return false;
    }
    let mut entry = listed.entry.clone();
    entry.name = if name.is_empty() {
        cluster_flavour::default_name(&entry.context)
    } else {
        name.to_owned()
    }
    .chars()
    .take(120)
    .collect();
    entry.namespace = namespace.to_owned();
    entry.namespaces = if namespace.is_empty() {
        vec![]
    } else {
        vec![namespace.to_owned()]
    };
    entry.history_off = history_off;
    store(c, entry);
    c.connection_message.set(String::new());
    true
}

/// Writes `entry` as the context's saved preferences.
pub(crate) fn store(c: State, entry: Entry) {
    let mut full = false;
    c.connections.update(|catalog| {
        if let Some(saved) = catalog
            .entries
            .iter_mut()
            .find(|e| e.path == entry.path && e.context == entry.context)
        {
            *saved = entry;
        } else if catalog.entries.len() < conn::MAX_ENTRIES {
            catalog.entries.push(entry);
        } else {
            full = true;
        }
    });
    if full {
        c.connection_message.set(format!(
            "At most {} contexts keep preferences. Remove a kubeconfig file first.",
            conn::MAX_ENTRIES
        ));
    }
    conn::persist(c);
}

/// Connects a listed context, saving its initial preferences.
pub(crate) fn connect(c: State, listed: &Listed) {
    if !listed.saved {
        store(c, listed.entry.clone());
    }
    conn::connect(c, listed.entry.clone());
}

#[derive(Clone, Default, Debug, PartialEq, JsObject)]
pub struct Identity {
    pub version: String,
    pub user: String,
}

/// Query the accepted session once. Never infer a server identity from a
/// kubeconfig alias, or reuse answers after switching back to the same name.
fn learn_flavour(c: State, epoch: u64, path: String, context: String) {
    let Some(connection) = c
        .kube_service
        .with(|s| s.accepted_connection())
        .filter(|conn| conn.epoch == epoch)
    else {
        return;
    };
    conn::record_success(c, &path, &context);
    let runtime = c.kube_service.with(|s| s.edit_runtime());
    let task = runtime.spawn(async move { connection.background().server_version().await });
    c.owner.run(|| {
        spawn(async move {
            let Ok(Ok(version)) = task.await else { return };
            if c.kube_service.with(|s| s.epoch()) != epoch
                || live_key(c).as_ref() != Some(&(path.clone(), context.clone()))
            {
                return;
            }
            let flavour = cluster_flavour::from_version(&version);
            c.identity.update(|v| v.version = version);
            if let Some(flavour) = flavour {
                let index = c.connections.with_untracked(|catalog| {
                    catalog.entries.iter().position(|e| {
                        e.path == path
                            && e.context == context
                            && e.cloud.is_none()
                            && e.flavour != flavour.badge
                    })
                });
                if let Some(i) = index {
                    c.connections
                        .update(|catalog| catalog.entries[i].flavour = flavour.badge.into());
                    conn::persist(c);
                }
            }
        })
    });
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ContextView {
    pub favorite: bool,
    pub last_used: Option<u64>,
    pub source: String,
    pub server: String,
    pub user: String,
    pub credential: String,
    pub certificate_name: String,
    pub expires: String,
    pub plugin: String,
    pub method: String,
    pub account: String,
    pub region: String,
    pub cloud_scope: String,
    pub cluster_id: String,
    pub private: bool,
    pub id: u32,
    pub name: String,
    pub context: String,
    pub meta: String,
    /// Flavour badge ("EKS") and tint key ("eks"); empty when unknown.
    pub badge: String,
    pub tint: String,
    pub namespace: String,
    pub history_off: bool,
    /// The Prometheus usage history uses, when found.
    pub history: String,
    /// "Live", "Connecting", … for the connected context; else "".
    pub state: String,
    /// A certificate user's expiry within a week, or that it expired.
    pub warning: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct KubeFileView {
    pub path: String,
    pub label: String,
    pub error: String,
    pub reading: bool,
    pub contexts: Vec<ContextView>,
    pub hidden: Vec<ContextView>,
}
/// A credential plugin awaiting review, as the sheet shows it.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct PluginReviewView {
    pub server: String,
    pub name: String,
    pub context: String,
    pub badge: String,
    pub tint: String,
    pub executable: String,
    pub arguments: String,
    pub environment: String,
    pub interactive: bool,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ApprovalView {
    pub fingerprint: String,
    pub executable: String,
    pub kind: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ConnectionsView {
    pub approvals: Vec<ApprovalView>,
    pub identity: Identity,
    pub clouds: Vec<ContextView>,
    pub cloud: Option<crate::cloud_ui::CloudView>,
    pub preview: Option<crate::import_ui::ImportView>,
    pub has_approvals: bool,
    pub files: Vec<KubeFileView>,
    /// `~/.kube/config` is among the files.
    pub default_added: bool,
    pub message: String,
    pub review: Option<PluginReviewView>,
    /// Developer fixture controls are offered (never in a normal start).
    pub developer: bool,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ConnectionsCommand {
    pub sequence: u32,
    /// "refresh", "addFiles", "addPath", "useDefault", "reload", "removeFile",
    /// "connect", "disconnect", "save", "hide", "show", "approve", "cancelReview".
    pub action: String,
    pub id: u32,
    pub path: String,
    pub name: String,
    pub namespace: String,
    pub flag: bool,
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ConnectionsHostProps {
    /// Ordered page commands; each sequence runs once.
    pub command: Prop<Option<ConnectionsCommand>>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum ConnectionsHostEvent {
    /// The page's state: files, contexts and any plugin awaiting review.
    Change(ConnectionsView),
}

fn context_view(
    c: State,
    listed: &Listed,
    live: &Option<(String, String)>,
    state: &str,
) -> ContextView {
    let e = &listed.entry;
    let choice = c
        .kubeconfigs
        .with_untracked(|files| {
            files
                .get(&listed.file)
                .filter(|f| f.error.is_empty() && f.read)
                .and_then(|f| {
                    let index = f
                        .contexts
                        .binary_search_by(|v| v.name.cmp(&e.context))
                        .ok()?;
                    f.contexts.get(index)
                })
                .cloned()
        })
        .unwrap_or_default();
    let cloud = e.cloud.as_ref();
    let expires = cloud
        .and_then(|s| s.certificate_expires)
        .or(choice.certificate_expires);
    let method = match cloud.map(|s| s.profile.method) {
        Some(kithscope_kube::auth::cloud::Method::Cli) => "cli",
        Some(kithscope_kube::auth::cloud::Method::Browser) => "browser",
        None => "file",
    };
    ContextView {
        favorite: e.favorite,
        last_used: e.last_used.or_else(|| {
            c.connections.with_untracked(|s| {
                s.recent
                    .iter()
                    .find(|r| r.path == e.path && r.context == e.context)
                    .and_then(|r| r.used_at)
            })
        }),
        source: cloud
            .map(|s| s.profile.provider.code().to_owned())
            .unwrap_or_else(|| file_label(&e.path)),
        server: cloud
            .map(|s| s.server.clone())
            .or(choice.server)
            .unwrap_or_default(),
        user: choice.user.unwrap_or_default(),
        credential: choice
            .credential
            .unwrap_or(if expires.is_some() {
                "Client certificate"
            } else if cloud.is_some() {
                "Access token"
            } else {
                ""
            })
            .into(),
        certificate_name: cloud
            .and_then(|s| s.certificate_name.clone())
            .or(choice.certificate_name)
            .unwrap_or_default(),
        expires: expires
            .and_then(|s| jiff::Timestamp::from_second(s).ok())
            .map(|d| d.strftime("%d %b %Y").to_string())
            .unwrap_or_default(),
        plugin: choice.exec.unwrap_or_default(),
        method: method.into(),
        account: cloud.map(|s| s.account.clone()).unwrap_or_default(),
        region: cloud.map(|s| s.target.region.clone()).unwrap_or_default(),
        cloud_scope: cloud.map(|s| s.profile.scope.clone()).unwrap_or_default(),
        cluster_id: cloud.map(|s| s.target.id.clone()).unwrap_or_default(),
        private: cloud.is_some_and(|s| s.profile.private),
        id: listed.id,
        name: e.name.clone(),
        context: e.context.clone(),
        meta: listed.meta.clone(),
        badge: listed
            .flavour
            .map(|f| f.badge.to_owned())
            .unwrap_or_default(),
        tint: listed.flavour.map(|f| f.key.to_owned()).unwrap_or_default(),
        namespace: e.namespace.clone(),
        history_off: e.history_off,
        history: if e.history_off {
            String::new()
        } else {
            c.history.label(&e.context).unwrap_or_default()
        },
        state: if live.as_ref() == Some(&(e.path.clone(), e.context.clone())) {
            state.into()
        } else {
            String::new()
        },
        warning: listed.warning.clone(),
    }
}

pub(crate) fn view(c: State) -> ConnectionsView {
    let catalog = c.connections.get();
    let read = c.kubeconfigs.get();
    // Read (and so follow) the connection state even while no row is live: a
    // Connect sets the live mode before the connection's file and context.
    let live_state = connection_state(c);
    let live = live_key(c);
    let all = listed(&catalog, &read);
    let default = std::env::var("HOME")
        .ok()
        .map(|h| format!("{h}/.kube/config"));
    ConnectionsView {
        identity: c.identity.get(),
        clouds: all
            .iter()
            .filter(|e| e.entry.cloud.is_some())
            .map(|l| context_view(c, l, &live, live_state))
            .collect(),
        cloud: c.cloud.view.get(),
        preview: c.import.view.get(),
        has_approvals: !c.remembered_approvals.with(Vec::is_empty),
        approvals: c.remembered_approvals.get(),
        default_added: default.is_some_and(|d| catalog.files.iter().any(|f| f.path == d)),
        files: catalog
            .files
            .iter()
            .map(|f| {
                let state = read.get(&f.path).cloned().unwrap_or_default();
                let mine = all.iter().filter(|l| l.file == f.path);
                KubeFileView {
                    path: f.path.clone(),
                    label: file_label(&f.path),
                    error: state.error,
                    reading: state.reading,
                    contexts: mine
                        .clone()
                        .filter(|l| !l.hidden)
                        .map(|l| context_view(c, l, &live, live_state))
                        .collect(),
                    hidden: mine
                        .filter(|l| l.hidden)
                        .map(|l| context_view(c, l, &live, live_state))
                        .collect(),
                }
            })
            .collect(),
        message: c.connection_message.get(),
        developer: c.developer_fixtures,
        review: c.auth_review.get().map(|review| {
            let flavour = all
                .iter()
                .find(|l| {
                    l.entry.path == review.entry.path && l.entry.context == review.entry.context
                })
                .and_then(|l| l.flavour);
            PluginReviewView {
                server: review.server_authority().to_owned(),
                name: review.entry.name.clone(),
                context: review.entry.context.clone(),
                badge: flavour.map(|f| f.badge.to_owned()).unwrap_or_default(),
                tint: flavour.map(|f| f.key.to_owned()).unwrap_or_default(),
                executable: review.executable.clone(),
                arguments: if review.arguments.is_empty() {
                    "None".into()
                } else {
                    review.arguments.join(" ")
                },
                environment: if review.environment.is_empty() {
                    "None".into()
                } else {
                    review.environment.join(", ")
                },
                interactive: review.interactive,
            }
        }),
    }
}

fn find(c: State, id: u32) -> Option<Listed> {
    let (path, context) = key_for(id)?;
    let catalog = c.connections.get_untracked();
    c.kubeconfigs
        .with_untracked(|read| listed(&catalog, read))
        .into_iter()
        .find(|l| l.entry.path == path && l.entry.context == context)
}

/// Runs one page command.
pub(crate) fn run(c: State, command: ConnectionsCommand) {
    match command.action.as_str() {
        action if action.starts_with("cloud") => crate::cloud_ui::run(c, &command),
        "import" => crate::import_ui::accept(c, command.id, &command.name),
        "cancelImport" => {
            conn::cancel_connect(c);
        }
        "dismissMessage" => c.connection_message.set(String::new()),
        "refresh" => reload(c, None),
        "reload" => reload(c, (!command.path.is_empty()).then_some(command.path)),
        "addPath" => add_files(c, vec![command.path.trim().to_owned()]),
        "useDefault" => use_default(c),
        "addFiles" => c.owner.run(move || {
            let intent = conn::cancel_connect(c);
            spawn(async move {
                let dialog = nsh_core::file_dialog::OpenDialog::files()
                    .title("Add kubeconfig")
                    .button_label("Add")
                    .multiple(true);
                match nsh_core::element::pick_paths(dialog).await {
                    Ok(Some(paths)) if intent == c.connect_intent.get() => {
                        let (good, bad): (Vec<_>, Vec<_>) =
                            paths.into_iter().partition(|p| p.to_str().is_some());
                        if !bad.is_empty() {
                            c.connection_message
                                .set("Choose kubeconfigs with Unicode file paths.".into());
                        }
                        crate::import_ui::preview(
                            c,
                            good.into_iter()
                                .filter_map(|p| p.to_str().map(str::to_owned))
                                .collect(),
                        );
                    }
                    Ok(_) => {}
                    Err(_) => c
                        .connection_message
                        .set("The file picker could not open. Paste the file's path.".into()),
                }
            });
        }),
        "removeFile" if !command.path.starts_with("cloud:") => remove_file(c, &command.path),
        "disconnect" => conn::disconnect(c),
        "approve" => conn::approve(c, command.flag),
        "forgetOne" => {
            let fingerprint = command.name;
            if !c
                .remembered_approvals
                .with_untracked(|list| list.iter().any(|item| item.fingerprint == fingerprint))
            {
                return;
            }
            c.auth_approvals
                .with(|v| v.retain(|(id, _)| id != &fingerprint));
            c.owner.run(|| {
                spawn(async move {
                    let result = conn::background(move || {
                        crate::exec_approvals::forget_one(&fingerprint)
                            .map(|()| crate::exec_approvals::summaries())
                    })
                    .await;
                    match result {
                        Ok(Ok(remaining)) => c.remembered_approvals.set(remaining),
                        Ok(Err(e)) | Err(e) => c.connection_message.set(e),
                    }
                })
            });
        }
        "forgetApprovals" => c.owner.run(|| {
            spawn(async move {
                let result = conn::background(crate::exec_approvals::forget_all).await;
                c.connection_message.set(match result {
                    Ok(Ok(())) => {
                        c.remembered_approvals.set(vec![]);
                        c.auth_approvals.replace(vec![]);
                        "Remembered approvals forgotten.".into()
                    }
                    Ok(Err(e)) | Err(e) => e,
                });
            });
        }),
        "cancelReview" => {
            conn::cancel_connect(c);
        }
        "useFixtures" if c.developer_fixtures => {
            c.live_mode.set(false);
            c.kube_service.with(|s| s.disconnect());
            c.resource_kind.set(kithscope_kube::Kind::Pods);
            c.namespace_catalog.set(kithscope_core::namespaces(2000));
            c.service.with(|s| {
                s.replace_rows(
                    u64::MAX,
                    std::sync::Arc::new(crate::demo::pods(crate::worker::now())),
                    Default::default(),
                )
            });
            c.spaces.set(vec![]);
            c.connections_open.set(false);
            c.query();
        }
        "liveUpdates" if c.developer_fixtures => {
            c.live.set(!c.live.get_untracked());
            let live = c.live.get_untracked();
            c.service.with(|s| s.change(|r| r.live = live));
        }
        action => {
            let Some(listed) = find(c, command.id) else {
                return;
            };
            match action {
                "favorite" => {
                    let mut entry = listed.entry;
                    entry.favorite = command.flag;
                    store(c, entry);
                }
                "removeCloud" if listed.entry.cloud.is_some() => {
                    if live_key(c).as_ref()
                        == Some(&(listed.file.clone(), listed.entry.context.clone()))
                    {
                        conn::disconnect(c);
                    }
                    remove_file(c, &listed.file);
                }
                "connect" => connect(c, &listed),
                "save" => {
                    save_preferences(c, &listed, &command.name, &command.namespace, command.flag);
                }
                "hide" => set_hidden(c, &listed.file, &listed.entry.context, true),
                "show" => set_hidden(c, &listed.file, &listed.entry.context, false),
                _ => {}
            }
        }
    }
}

/// The Connections page's model and commands, for the TSX page.
#[component]
pub fn ConnectionsHost(
    props: ConnectionsHostProps,
    cx: Scope<ConnectionsHostEvent>,
) -> impl IntoElement {
    let c = use_context::<State>().expect("workspace");
    let last = stored(None::<u32>);
    effect(move || {
        let Some(command) = props.command.get() else {
            return;
        };
        if last.get().is_some_and(|s| s >= command.sequence) {
            return;
        }
        last.replace(Some(command.sequence));
        untracked(|| run(c, command));
    });
    effect(move || {
        if c.settings_open.get() || c.connections_open.get() {
            c.owner.run(|| {
                spawn(async move {
                    if let Ok(present) = conn::background(crate::exec_approvals::summaries).await {
                        c.remembered_approvals.set(present);
                    }
                })
            });
        }
    });
    // The remembered files are listed from the start; nothing connects.
    reload(c, None);
    let learned = stored(None::<u64>);
    effect(move || {
        let (epoch, ready) = c.kube_view.with(|v| {
            (
                v.epoch,
                v.connected && matches!(v.connection_label(), "LIVE" | "LIMITED"),
            )
        });
        if ready
            && learned.get() != Some(epoch)
            && c.kube_service.with(|s| s.epoch()) == epoch
            && let Some((path, context)) = live_key(c)
        {
            learned.replace(Some(epoch));
            untracked(|| learn_flavour(c, epoch, path, context));
        }
    });
    // Discovery is shared with the resource catalogue. Do not send a review
    // to older clusters or proxies that do not serve this API.
    let workflow = use_context::<crate::resource_workflow::Controller>().expect("workflow");
    let reviewed = stored(None::<u64>);
    effect(move || {
        let Some(epoch) = workflow.identity_review.get() else {
            return;
        };
        if reviewed.get() == Some(epoch) {
            return;
        }
        let Some(connection) = c
            .kube_service
            .with(|s| s.accepted_connection())
            .filter(|conn| conn.epoch == epoch)
        else {
            return;
        };
        reviewed.replace(Some(epoch));
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let task = runtime.spawn(async move { connection.background().current_user().await });
        c.owner.run(|| {
            spawn(async move {
                if let Ok(Ok(user)) = task.await
                    && c.kube_service.with(|s| s.epoch()) == epoch
                    && workflow.identity_review.get_untracked() == Some(epoch)
                {
                    c.identity.update(|v| v.user = user);
                }
            })
        });
    });
    let prior = stored(None::<ConnectionsView>);
    effect(move || {
        let next = view(c);
        if prior.get().as_ref() != Some(&next) {
            prior.replace(Some(next.clone()));
            cx.emit(ConnectionsHostEvent::Change(next));
        }
    });
    nsh_core::element::view()
        .w(px(0.))
        .h(px(0.))
        .accessibility_elements_hidden(true)
}

/// Test steps on the Connections page (it must be open).
#[cfg(test)]
pub(crate) mod testing {
    use crate::test_wait::StateWait;
    use std::time::Duration;
    /// Adds `path`, waits for `context`, and names and scopes it when asked.
    /// Returns the name its Connect button uses.
    pub(crate) fn add_context(
        app: &mut nsh_testing::Headless,
        path: &std::path::Path,
        context: &str,
        name: Option<&str>,
        namespace: Option<&str>,
    ) -> String {
        app.wait_state("label:Kubeconfig path").unwrap();
        app.clear("label:Kubeconfig path").unwrap();
        app.type_text("label:Kubeconfig path", path.to_str().unwrap())
            .unwrap();
        app.press("label:Add kubeconfig path").unwrap();
        // A context added before keeps the name it was given.
        let default = crate::cluster_flavour::default_name(context);
        let named = name.map(str::to_owned).unwrap_or_else(|| default.clone());
        app.wait_until("context listed", Duration::from_secs(10), |screen| {
            [&default, &named]
                .iter()
                .any(|n| screen.matches(&format!("label:Edit {n}")).unwrap_or(false))
        })
        .unwrap();
        let listed = if app
            .screen()
            .matches(&format!("label:Edit {named}"))
            .unwrap_or(false)
        {
            named
        } else {
            default
        };
        if name.is_none() && namespace.is_none() {
            return listed;
        }
        app.press(&format!("label:Edit {listed}")).unwrap();
        app.wait_state("label:Connection name").unwrap();
        if let Some(name) = name {
            app.clear("label:Connection name").unwrap();
            app.type_text("label:Connection name", name).unwrap();
        }
        if let Some(namespace) = namespace {
            app.clear("label:Initial namespace").unwrap();
            app.type_text("label:Initial namespace", namespace).unwrap();
        }
        app.press("label:Save connection").unwrap();
        let shown = name.map_or(listed, str::to_owned);
        app.wait_state(&format!("label:Connect {shown}")).unwrap();
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn a_certificate_warns_within_a_week_of_its_expiry() {
        let now = 1_795_000_000;
        assert_eq!(certificate_warning(None, now), "");
        assert_eq!(certificate_warning(Some(now + 8 * 86_400), now), "");
        assert_eq!(
            certificate_warning(Some(now + 3 * 86_400 + 60), now),
            "Certificate expires in 3 days"
        );
        assert_eq!(
            certificate_warning(Some(now + 5 * 3600 + 60), now),
            "Certificate expires in 5 h"
        );
        assert_eq!(
            certificate_warning(Some(now + 90), now),
            "Certificate expires in 1 min"
        );
        assert_eq!(
            certificate_warning(Some(1_763_542_920), now),
            "Certificate expired 2025-11-19"
        );
    }

    fn choice(name: &str) -> ContextChoice {
        ContextChoice {
            name: name.into(),
            ..ContextChoice::default()
        }
    }
    #[test]
    fn actual_tsx_warns_of_a_client_certificate_expiring_this_week() {
        use crate::test_wait::StateWait;
        use base64::Engine as _;
        let directory = std::env::temp_dir().join(format!(
            "kithscope-certificates-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        // A temporary ACK kubeconfig: valid for three more days.
        // Midnight UTC four days on: between three and four days left.
        let day = jiff::Timestamp::now()
            .checked_add(jiff::SignedDuration::from_hours(4 * 24))
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date();
        let mut params = rcgen::CertificateParams::new(vec!["ack".to_owned()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after =
            rcgen::date_time_ymd(day.year().into(), day.month() as u8, day.day() as u8);
        let key = rcgen::KeyPair::generate().unwrap();
        let pem = params.self_signed(&key).unwrap().pem();
        let b64 = |text: &str| base64::engine::general_purpose::STANDARD.encode(text);
        let path = directory.join("ack.yaml");
        std::fs::write(
            &path,
            format!(
                "apiVersion: v1\nkind: Config\ncontexts:\n- name: 1177-c5e9\n  context: {{cluster: kubernetes, user: ack}}\nusers:\n- name: ack\n  user: {{client-certificate-data: {cert}, client-key-data: {key}}}\nclusters:\n- name: kubernetes\n  cluster: {{server: \"https://127.0.0.1:1\"}}\n",
                cert = b64(&pem),
                key = b64("synthetic key, never read"),
            ),
        )
        .unwrap();
        let mut app = crate::tsx::tests::start();
        app.press("label:Settings").unwrap();
        app.wait_state("label:Settings Connections").unwrap();
        app.press("label:Settings Connections").unwrap();
        testing::add_context(&mut app, &path, "1177-c5e9", None, None);
        app.wait_state("text:Certificate expires in 3 days")
            .unwrap();
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn actual_tsx_lists_every_context_with_its_flavour_hides_and_rereads() {
        use crate::test_wait::StateWait;
        let directory = std::env::temp_dir().join(format!(
            "kithscope-kubeconfigs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("clusters.yaml");
        let config = |extra: &str| {
            format!(
                r#"apiVersion: v1
kind: Config
contexts:
- name: arn:aws:eks:ap-southeast-1:084828572383:cluster/prod
  context: {{cluster: prod, user: aws}}
- name: kind-lab
  context: {{cluster: lab, user: plain}}
{extra}users:
- name: aws
  user:
    exec: {{apiVersion: client.authentication.k8s.io/v1beta1, command: must-not-run, args: [eks, get-token, --token, fixture-private-argument]}}
- name: plain
  user: {{token: SYNTHETIC}}
clusters:
- name: prod
  cluster: {{server: "https://ABC.gr7.ap-southeast-1.eks.amazonaws.com"}}
- name: lab
  cluster: {{server: "https://127.0.0.1:1"}}
"#
            )
        };
        std::fs::write(&path, config("")).unwrap();
        let label = file_label(path.to_str().unwrap());
        let mut app = crate::tsx::tests::start();
        app.press("label:Settings").unwrap();
        app.wait_state("label:Settings Connections").unwrap();
        app.press("label:Settings Connections").unwrap();
        testing::add_context(&mut app, &path, "kind-lab", None, None);
        app.wait_state("label:Edit prod").unwrap();
        assert!(app.shows("EKS") && app.shows("kind"));
        assert!(app.shows("ap-southeast-1 · 084828572383 · must-not-run"));
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|s| s.contains("get-token") || s.contains("fixture-private-argument"))
        );
        // Hiding keeps it under the file's hidden count, out of the picker.
        app.press("label:Edit kind-lab").unwrap();
        app.press("label:Hide kind-lab").unwrap();
        app.wait_for_gone("label:Edit kind-lab", Duration::from_secs(5))
            .unwrap();
        app.wait_state(&format!("label:1 hidden in {label}"))
            .unwrap();
        // A changed file shows its new context after Reload.
        std::fs::write(
            &path,
            config("- name: staging\n  context: {cluster: lab, user: plain}\n"),
        )
        .unwrap();
        app.press(&format!("label:Reload {label}")).unwrap();
        app.wait_state("label:Edit staging").unwrap();
        // Return to the workspace to open the connection switcher.
        app.press("label:Close settings").unwrap();
        app.press("label:Developer fixtures").unwrap();
        app.wait_state("role:option[/^prod · EKS · Account /]")
            .unwrap();
        assert!(app.screen().matches("role:option[/^staging · /]").unwrap());
        assert!(
            !app.screen()
                .matches("role:option[/^kind-lab( · |$)/]")
                .unwrap()
        );
        app.press_key("escape").unwrap();
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn every_context_of_a_read_file_is_listed_with_saved_preferences_and_hidden_marks() {
        let catalog = conn::Catalog {
            entries: vec![Entry {
                name: "Prod".into(),
                path: "/k/a".into(),
                context: "arn:aws:eks:ap-southeast-1:1:cluster/prod".into(),
                namespace: "web".into(),
                namespaces: vec!["web".into()],
                ..Entry::default()
            }],
            files: vec![
                KubeFile {
                    path: "/k/a".into(),
                    hidden: vec!["kind-x".into()],
                },
                KubeFile {
                    path: "/k/b".into(),
                    hidden: vec![],
                },
            ],
            ..Default::default()
        };
        let mut read = BTreeMap::new();
        read.insert(
            "/k/a".into(),
            FileContexts {
                contexts: vec![
                    choice("arn:aws:eks:ap-southeast-1:1:cluster/prod"),
                    choice("kind-x"),
                ],
                read: true,
                ..Default::default()
            },
        );
        let all = listed(&catalog, &read);
        assert_eq!(
            all.len(),
            2,
            "file b is not read yet and has no saved entry"
        );
        assert_eq!(all[0].entry.name, "Prod");
        assert!(all[0].saved);
        assert_eq!(all[0].flavour, Some(cluster_flavour::EKS));
        assert_eq!(all[0].meta, "web · ap-southeast-1 · 1");
        assert_eq!(all[1].entry.name, "kind-x");
        assert!(all[1].hidden);
        assert_eq!(all[1].flavour, Some(cluster_flavour::KIND));
        assert_eq!(
            all[0].id,
            id_for("/k/a", "arn:aws:eks:ap-southeast-1:1:cluster/prod")
        );
        assert_eq!(
            key_for(all[1].id),
            Some(("/k/a".to_owned(), "kind-x".to_owned()))
        );
        // An unreadable file keeps its saved connections listed.
        read.insert(
            "/k/a".into(),
            FileContexts {
                error: "gone".into(),
                read: true,
                ..Default::default()
            },
        );
        let all = listed(&catalog, &read);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].entry.name, "Prod");
    }
}
