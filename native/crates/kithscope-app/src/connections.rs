//! Kubeconfig files the user added (or `~/.kube/config` when they chose it),
//! every context in them, and per-context preferences. Files are read again on
//! request; nothing connects on its own and no credential is copied.
use crate::{appearance as theme, workspace::State};
use kithscope_kube::auth::cloud::Saved;
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub context: String,
    pub namespace: String,
    pub namespaces: Vec<String>,
    /// Usage history is off for this connection (it is Auto by default).
    pub history_off: bool,
    /// The badge a connection named (as "ACK"), when the kubeconfig cannot.
    pub flavour: String,
    pub favorite: bool,
    pub last_used: Option<u64>,
    /// An in-memory cloud session saves only a non-secret recipe. Its path
    /// is an opaque identifier and can never be a kubeconfig file.
    pub cloud: Option<Saved>,
}
impl Entry {
    fn valid(&self) -> bool {
        !self.name.is_empty()
            && self.name.len() <= 480
            && !self.path.is_empty()
            && self.path.len() <= 4096
            && match &self.cloud {
                None => !self.path.starts_with("cloud:"),
                Some(saved) => {
                    saved.validate().is_ok()
                        && saved.key() == self.path
                        && saved.target.name == self.context
                }
            }
            && !self.context.is_empty()
            && self.context.len() <= 1024
            && (self.namespace.is_empty() || crate::namespace::valid_namespace(&self.namespace))
            && self.namespaces.len() <= 128
            && self
                .namespaces
                .iter()
                .all(|n| crate::namespace::valid_namespace(n))
    }
}
/// A kubeconfig file whose contexts are listed, and the contexts hidden from it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeFile {
    pub path: String,
    pub hidden: Vec<String>,
}
/// At most this many kubeconfig files, and recent connections kept.
pub const MAX_FILES: usize = 32;
/// At most this many contexts keep preferences.
pub const MAX_ENTRIES: usize = 256;
const MAX_RECENT: usize = 5;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecentConnection {
    pub path: String,
    pub context: String,
    pub used_at: Option<u64>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    /// Per-context preferences (name, namespaces, usage history, flavour).
    pub entries: Vec<Entry>,
    pub files: Vec<KubeFile>,
    /// Recently connected (path, context), newest first.
    pub(crate) recent: Vec<RecentConnection>,
    pub selected: usize,
    pub warning: String,
}
static SAVE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One saved connection, or `None` when any of its references is malformed.
fn read_entry(item: &Value) -> Option<Entry> {
    if item.get("namespaces").is_some_and(|v| {
        v.as_array().is_none_or(|a| {
            a.len() > 128
                || a.iter()
                    .any(|v| v.as_str().is_none_or(|s| s.is_empty() || s.len() > 253))
        })
    }) {
        return None;
    }
    let field = |key| {
        item.get(key)
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 4096)
            .map(str::to_owned)
    };
    let cloud = match item.get("cloud") {
        None => None,
        Some(value) => Some(serde_json::from_value(value.clone()).ok()?),
    };
    let entry = Entry {
        cloud,
        favorite: item
            .get("favorite")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        last_used: item.get("lastUsed").and_then(Value::as_u64),
        name: field("name")?,
        path: field("path")?,
        context: field("context")?,
        namespace: field("namespace")?,
        namespaces: item
            .get("namespaces")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        history_off: item.get("usageHistory").and_then(Value::as_str) == Some("off"),
        flavour: item
            .get("flavour")
            .and_then(Value::as_str)
            .and_then(crate::cluster_flavour::by_badge)
            .map(|f| f.badge.to_owned())
            .unwrap_or_default(),
    };
    entry.valid().then_some(entry)
}

impl Catalog {
    pub fn load() -> Self {
        let Some(path) = theme::settings_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }
    pub fn load_from(path: &std::path::Path) -> Self {
        match theme::read_document(path) {
            Ok(doc) => {
                // Each saved connection reads on its own: one that cannot be
                // read is left out (kept in the backup before the next save)
                // and the rest load, whatever the appearance settings hold.
                let mut skipped = 0usize;
                let mut entries = Vec::new();
                match doc.get("connections") {
                    None => {}
                    Some(Value::Array(items)) => {
                        skipped += items.len().saturating_sub(MAX_ENTRIES);
                        for item in items.iter().take(MAX_ENTRIES) {
                            match read_entry(item) {
                                Some(entry) => entries.push(entry),
                                None => skipped += 1,
                            }
                        }
                    }
                    Some(_) => skipped += 1,
                }
                let mut files = Vec::<KubeFile>::new();
                for item in doc
                    .get("kubeconfigs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(MAX_FILES)
                {
                    let Some(path) = item
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|p| !p.is_empty() && p.len() <= 4096 && !p.starts_with("cloud:"))
                    else {
                        continue;
                    };
                    let hidden = item
                        .get("hidden")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|c| !c.is_empty() && c.len() <= 1024)
                        .take(1024)
                        .map(str::to_owned)
                        .collect();
                    if !files.iter().any(|f| f.path == path) {
                        files.push(KubeFile {
                            path: path.to_owned(),
                            hidden,
                        });
                    }
                }
                // Saved connections from before files were remembered bring their file.
                for entry in entries.iter().filter(|e| e.cloud.is_none()) {
                    if files.len() < MAX_FILES && !files.iter().any(|f| f.path == entry.path) {
                        files.push(KubeFile {
                            path: entry.path.clone(),
                            hidden: vec![],
                        });
                    }
                }
                let recent = doc
                    .get("recentConnections")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|r| {
                        let path = r.get("path")?.as_str()?;
                        let context = r.get("context")?.as_str()?;
                        (path.len() <= 4096 && context.len() <= 1024).then(|| RecentConnection {
                            path: path.to_owned(),
                            context: context.to_owned(),
                            used_at: r.get("usedAt").and_then(Value::as_u64),
                        })
                    })
                    .take(MAX_RECENT)
                    .collect();
                let selected = doc
                    .get("selectedConnection")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                Self {
                    selected: selected.min(entries.len().saturating_sub(1)),
                    entries,
                    files,
                    recent,
                    warning: match skipped {
                        0 => String::new(),
                        1 => "One saved connection could not be read and is left out.".into(),
                        n => format!("{n} saved connections could not be read and are left out."),
                    },
                }
            }
            Err(warning) => Self {
                warning,
                ..Self::default()
            },
        }
    }
    pub fn save(&self, revision: u64) -> Result<(), String> {
        let Some(path) = theme::settings_path() else {
            return Ok(());
        };
        self.save_to(&path, revision)
    }
    fn save_to(&self, path: &std::path::Path, revision: u64) -> Result<(), String> {
        if self.entries.len() > MAX_ENTRIES || self.entries.iter().any(|e| !e.valid()) {
            return Err("Invalid connection reference. Use a valid Kubernetes namespace (lowercase letters, digits and hyphens, maximum 63 bytes).".into());
        }
        let _guard = theme::PREFERENCE_WRITE.lock().unwrap();
        if SAVE_GENERATION.load(std::sync::atomic::Ordering::Acquire) != revision {
            return Ok(());
        }
        let mut doc = theme::read_document(path)?;
        // Anything not understood is kept in the backup before it is replaced.
        if !Self::load_from(path).warning.is_empty() || !theme::parse_settings(&doc).1.is_empty() {
            theme::preserve_original(path)?;
        }
        doc.insert("version".into(), json!(1));
        doc.insert("selectedConnection".into(), json!(self.selected));
        doc.insert("connections".into(),Value::Array(self.entries.iter().map(|e|{
            let mut entry=json!({"name":e.name,"path":e.path,"context":e.context,"namespace":e.namespace,"namespaces":e.namespaces});
            if e.history_off {entry["usageHistory"]=json!("off");}
            if e.favorite {entry["favorite"]=json!(true);}
            if let Some(last)=e.last_used {entry["lastUsed"]=json!(last);}
            if let Some(cloud)=&e.cloud {entry["cloud"]=json!(cloud);}
            if !e.flavour.is_empty() {entry["flavour"]=json!(e.flavour);}
            entry
        }).collect()));
        doc.insert(
            "kubeconfigs".into(),
            Value::Array(
                self.files
                    .iter()
                    .map(|f| json!({"path":f.path,"hidden":f.hidden}))
                    .collect(),
            ),
        );
        doc.insert(
            "recentConnections".into(),
            Value::Array(
                self.recent
                    .iter()
                    .map(|r| json!({"path":r.path,"context":r.context,"usedAt":r.used_at}))
                    .collect(),
            ),
        );
        theme::write_document(path, doc)
    }
}

// A blocked OS file open cannot be cancelled. Its permit stays on that actual
// worker until it returns, even if its form/receiver has already been closed.
static FILE_TASKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
pub async fn background<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    background_using(&FILE_TASKS, f).await
}
async fn background_using<T: Send + 'static>(
    slots: &'static tokio::sync::Semaphore,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let permit = slots.try_acquire().map_err(|_| {
        "File operations are still waiting on the system. Retry after they finish.".to_owned()
    })?;
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("kithscope-file-task".into())
        .spawn(move || {
            let result = f();
            drop(permit);
            let _ = send.send(result);
        })
        .map_err(|_| "Could not start background task".to_owned())?;
    receive
        .await
        .map_err(|_| "Background task cancelled".into())
}
pub(crate) fn persist(c: State) {
    if theme::settings_path().is_none() {
        return;
    }
    let catalog = c.connections.get();
    let revision = SAVE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
    c.owner.run(|| {
        spawn(async move {
            if let Err(error) = background(move || catalog.save(revision))
                .await
                .and_then(|r| r)
            {
                c.connection_message.set(error);
            }
        })
    });
}
pub fn remember_scope(c: State) {
    if !c.live_mode.get() || !c.kube_view.with(|v| v.connected) {
        return;
    }
    let Some(config) = c.kube_service.with(|s| s.connection_config()) else {
        return;
    };
    let spaces: Vec<String> = c.spaces.get().iter().map(ToString::to_string).collect();
    let index = c.connections.with(|s| {
        s.entries.iter().position(|e| {
            e.context == config.context
                && std::path::Path::new(&e.path) == config.path
                && e.namespaces != spaces
        })
    });
    if let Some(index) = index {
        c.connections.update(|s| {
            let e = &mut s.entries[index];
            e.namespace = if spaces.len() == 1 {
                spaces[0].clone()
            } else {
                String::new()
            };
            e.namespaces = spaces;
        });
        persist(c);
    }
}

pub fn active_name(c: State) -> String {
    let Some(config) = c.kube_service.with(|s| s.connection_config()) else {
        return "Disconnected".into();
    };
    c.connections.with(|catalog| {
        catalog
            .entries
            .iter()
            .find(|entry| {
                entry.context == config.context && std::path::Path::new(&entry.path) == config.path
            })
            .map(|entry| {
                if entry.name == entry.context {
                    crate::cluster_flavour::default_name(&entry.context)
                } else {
                    entry.name.clone()
                }
            })
            .unwrap_or_else(|| crate::cluster_flavour::default_name(&config.context))
    })
}

/// A credential plugin to review before it first runs. Argument values after
/// secret-looking flags and every environment value stay hidden.
#[derive(Clone)]
pub struct AuthReview {
    pub entry: Entry,
    pub executable: String,
    pub arguments: Vec<String>,
    pub environment: Vec<String>,
    pub interactive: bool,
    pub fingerprint: String,
    request: kithscope_kube::auth::ExecTrustRequest,
}
impl AuthReview {
    pub fn server_authority(&self) -> &str {
        &self.request.server_authority
    }
}
impl PartialEq for AuthReview {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint && self.entry == other.entry
    }
}

/// Arguments as reviewed: values of secret-looking flags are masked.
pub(crate) fn masked_arguments(arguments: &[String]) -> Vec<String> {
    let secret = |flag: &str| {
        let flag = flag.trim_start_matches('-').to_ascii_lowercase();
        ["token", "password", "secret", "key", "credential"]
            .iter()
            .any(|word| flag.contains(word))
    };
    let mut shown = Vec::with_capacity(arguments.len());
    let mut hide_next = false;
    for argument in arguments {
        if std::mem::take(&mut hide_next) {
            shown.push("•••".into());
        } else if argument.starts_with('-')
            && let Some((flag, _)) = argument.split_once('=')
            && secret(flag)
        {
            shown.push(format!("{flag}=•••"));
        } else {
            hide_next = argument.starts_with('-') && secret(argument);
            shown.push(argument.clone());
        }
    }
    shown
}

/// Invalidate outstanding inspections and interactive sign-in.
pub(crate) fn cancel_connect(c: State) -> u64 {
    let next = c
        .connect_intent
        .get()
        .checked_add(1)
        .expect("connection intent exhausted");
    c.connect_intent.replace(next);
    c.auth_review.set(None);
    c.cloud.cancel();
    c.import.cancel();
    c.sign_in.cancel();
    next
}

/// Connects a saved or new connection. A context that signs in through a
/// credential plugin runs it only after the user approved that exact plugin
/// this session; otherwise the Connections page shows it for review first.
pub fn connect(c: State, entry: Entry) {
    if let Some(saved) = entry.cloud {
        crate::cloud_ui::reconnect(c, saved);
        return;
    }
    if entry.path.starts_with("cloud:") {
        return;
    }
    let intent = cancel_connect(c);
    let runtime = c.kube_service.with(|s| s.edit_runtime());
    let files = vec![PathBuf::from(&entry.path)];
    let context = entry.context.clone();
    // Reads the selected file and helper bytes only; runs nothing.
    // A remembered approval is checked again here (the executable re-hashed).
    let check = runtime.spawn(async move {
        let request = kithscope_kube::auth::inspect_auth(&files, &context).await?;
        let remembered = match request.clone() {
            Some(request) => {
                tokio::task::spawn_blocking(move || crate::exec_approvals::remembered(&request))
                    .await
                    .ok()
                    .flatten()
            }
            None => None,
        };
        Ok::<_, kithscope_kube::Error>((request, remembered))
    });
    c.owner.run(|| {
        spawn(async move {
            let result = check
                .await
                .map_err(|_| {
                    "The connection check was interrupted. Choose Connect again.".to_owned()
                })
                .and_then(|r| r.map_err(|e| e.message));
            finish_inspection(c, intent, entry, result);
        })
    });
}

type Inspection = Result<
    (
        Option<kithscope_kube::auth::ExecTrustRequest>,
        Option<kithscope_kube::auth::ExecTrust>,
    ),
    String,
>;

pub(crate) fn finish_inspection(c: State, intent: u64, entry: Entry, result: Inspection) {
    if c.connect_intent.get() != intent {
        return;
    }
    match result {
        Ok((Some(request), remembered)) => {
            let fingerprint = request.review_fingerprint();
            let approved = c
                .auth_approvals
                .with(|approvals| {
                    approvals
                        .iter()
                        .find(|(approved, _)| *approved == fingerprint)
                        .map(|(_, trust)| trust.clone())
                })
                .or(remembered);
            if let Some(trust) = approved {
                if request.interaction_required {
                    // An approved plugin that needs a person signs in first.
                    c.sign_in.connect(
                        c,
                        entry,
                        trust,
                        request.executable.clone(),
                        request.arguments.clone(),
                    );
                } else {
                    connect_now(c, entry, Some(trust));
                }
                return;
            }
            c.auth_review.set(Some(AuthReview {
                entry,
                executable: request.executable.display().to_string(),
                arguments: masked_arguments(&request.arguments),
                environment: request
                    .environment
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect(),
                interactive: request.interaction_required,
                fingerprint,
                request,
            }));
            c.connection_message.set(String::new());
        }
        Ok((None, _)) => connect_now(c, entry, None),
        // A missing or unusable plugin: say so where the user chose it.
        Err(message) => {
            c.connection_message.set(message);
            c.connections_open.set(true);
        }
    }
}

/// Approves the reviewed plugin for this session and connects with it.
pub(crate) fn approve(c: State, remember: bool) {
    let Some(review) = c.auth_review.get_untracked() else {
        return;
    };
    if remember {
        let request = review.request.clone();
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        runtime.spawn_blocking(move || {
            let _ = crate::exec_approvals::remember(&request);
        });
    }
    let trust = review.request.clone().approve();
    let mut approvals = c.auth_approvals.with(|approvals| approvals.clone());
    approvals.retain(|(fingerprint, _)| *fingerprint != review.fingerprint);
    approvals.push((review.fingerprint.clone(), trust.clone()));
    c.auth_approvals.replace(approvals);
    c.auth_review.set(None);
    if review.interactive {
        c.sign_in.connect(
            c,
            review.entry,
            trust,
            review.request.executable.clone(),
            review.request.arguments.clone(),
        );
    } else {
        connect_now(c, review.entry, Some(trust));
    }
}

/// Connects a connection whose plugin has just signed in on the sheet.
pub(crate) fn connect_signed_in(
    c: State,
    entry: Entry,
    trust: kithscope_kube::auth::ExecTrust,
    signed_in: kithscope_kube::auth::AuthenticatedConnection,
) {
    connect_with(c, entry, Some(trust), Some(signed_in));
}

fn connect_now(c: State, entry: Entry, trust: Option<kithscope_kube::auth::ExecTrust>) {
    connect_with(c, entry, trust, None);
}

pub(crate) fn record_success(c: State, path: &str, context: &str) {
    let now = crate::worker::now();
    c.connections.update(|catalog| {
        if let Some(entry) = catalog
            .entries
            .iter_mut()
            .find(|e| e.path == path && e.context == context)
        {
            entry.last_used = Some(now);
        }
        catalog
            .recent
            .retain(|r| r.path != path || r.context != context);
        catalog.recent.insert(
            0,
            RecentConnection {
                path: path.to_owned(),
                context: context.to_owned(),
                used_at: Some(now),
            },
        );
        catalog.recent.truncate(MAX_RECENT);
    });
    persist(c);
}

pub(crate) fn connect_cloud(
    c: State,
    entry: Entry,
    signed_in: kithscope_kube::auth::AuthenticatedConnection,
) {
    connect_with(c, entry, None, Some(signed_in));
}

fn connect_with(
    c: State,
    entry: Entry,
    trust: Option<kithscope_kube::auth::ExecTrust>,
    signed_in: Option<kithscope_kube::auth::AuthenticatedConnection>,
) {
    c.identity.set(Default::default());
    let namespaces = if !entry.namespaces.is_empty() {
        entry.namespaces.clone()
    } else if entry.namespace.is_empty() {
        vec![]
    } else {
        vec![entry.namespace.clone()]
    };
    c.spaces
        .set(namespaces.iter().cloned().map(SharedString::from).collect());
    c.live_mode.set(true);
    c.live.set(false);
    c.details.set(false);
    c.detail_full.set(false);
    c.connections_open.set(false);
    c.settings_open.set(false);
    c.service.with(|s| {
        s.change(|r| {
            r.live = false;
            r.selected = None;
        })
    });
    let approved_plugin = trust.is_some() && signed_in.is_none();
    c.kube_service.with(|s| match (trust, signed_in) {
        (trust, Some(signed_in)) => s.connect_signed_in(
            PathBuf::from(entry.path),
            entry.context,
            namespaces,
            trust,
            signed_in,
        ),
        (trust, _) => {
            s.connect_trusted(PathBuf::from(entry.path), entry.context, namespaces, trust)
        }
    });
    if approved_plugin {
        c.sign_in
            .await_first_answer(c.kube_service.with(|s| s.epoch()));
    }
    c.query();
}
/// Ends the browsing connection; log sessions keep their original source.
pub(crate) fn disconnect(c: State) {
    cancel_connect(c);
    c.identity.set(Default::default());
    c.connections_open.set(true);
    c.settings_open.set(false);
    c.kube_service.with(|s| s.disconnect());
    c.kube_view.set(c.kube_service.with(|s| s.view()));
    c.live_mode.set(false);
    c.service
        .with(|s| s.replace_rows(u64::MAX, std::sync::Arc::new(vec![]), Default::default()));
    c.connection_message
        .set("Disconnected. Existing log sessions retain their original source.".into());
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Save tests share the process-wide save generation.
    static SAVE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test]
    fn cancelled_file_receiver_keeps_the_blocked_worker_bounded_and_recovers() {
        use std::{
            sync::mpsc,
            time::{Duration, Instant},
        };
        // Isolated slots keep this failure test independent of other file tests.
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let task = runtime.spawn(background_using(&SLOTS, move || {
            entered.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            1
        }));
        runtime.block_on(tokio::task::yield_now());
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        task.abort();
        assert!(runtime.block_on(task).unwrap_err().is_cancelled());
        assert_eq!(SLOTS.available_permits(), 0);
        assert!(
            runtime
                .block_on(background_using(&SLOTS, || panic!(
                    "over-limit task must not start"
                )))
                .is_err()
        );
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while SLOTS.available_permits() == 0 {
            assert!(
                Instant::now() < deadline,
                "finished file worker did not release its slot"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(runtime.block_on(background_using(&SLOTS, || 7)), Ok(7));
    }

    #[test]
    fn files_hidden_contexts_recents_and_flavours_round_trip_and_old_entries_bring_their_file() {
        let _serial = SAVE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let directory = std::env::temp_dir().join(format!(
            "kithscope-catalog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        // Saved before files were remembered: only the connection.
        std::fs::write(
            &path,
            r#"{"version":1,"connections":[{"name":"Old","path":"/k/old","context":"a","namespace":""}]}"#,
        )
        .unwrap();
        let mut catalog = Catalog::load_from(&path);
        assert!(catalog.warning.is_empty(), "{}", catalog.warning);
        assert_eq!(
            catalog.files,
            vec![KubeFile {
                path: "/k/old".into(),
                hidden: vec![]
            }]
        );
        catalog.files.push(KubeFile {
            path: "/k/new".into(),
            hidden: vec!["kind-x".into()],
        });
        catalog.recent = vec![RecentConnection {
            path: "/k/old".into(),
            context: "a".into(),
            used_at: Some(1_790_000_000),
        }];
        catalog.entries[0].flavour = "ACK".into();
        let revision = SAVE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        catalog.save_to(&path, revision).unwrap();
        let loaded = Catalog::load_from(&path);
        assert_eq!(loaded.files, catalog.files);
        assert_eq!(loaded.recent, catalog.recent);
        assert_eq!(loaded.entries[0].flavour, "ACK");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_unreadable_connection_is_left_out_and_kept_in_the_backup() {
        let _serial = SAVE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let directory = std::env::temp_dir().join(format!(
            "kithscope-connections-skip-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        // An appearance value not understood and one malformed connection.
        let original = r#"{"version":1,"accent":"gone","connections":[{"name":"Kept","path":"/k/a","context":"a","namespace":""},{"name":"Bad","path":"/k/b","context":"b","namespace":"","namespaces":[""]},{"name":"Also kept","path":"/k/c","context":"c","namespace":"apps"}]}"#;
        std::fs::write(&path, original).unwrap();
        let catalog = Catalog::load_from(&path);
        assert_eq!(
            catalog.warning,
            "One saved connection could not be read and is left out."
        );
        assert_eq!(
            catalog
                .entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["Kept", "Also kept"]
        );
        let revision = SAVE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        catalog.save_to(&path, revision).unwrap();
        assert_eq!(
            std::fs::read_to_string(directory.join("settings.backup.json")).unwrap(),
            original
        );
        let saved = Catalog::load_from(&path);
        assert!(saved.warning.is_empty(), "{}", saved.warning);
        assert_eq!(saved.entries.len(), 2);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reference_persistence_roundtrip_preserves_preferences_and_rejects_outdated_save() {
        let _serial = SAVE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let directory = std::env::temp_dir().join(format!(
            "kithscope-connections-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let kubeconfig = directory.join("owned-kubeconfig.yaml");
        let config_bytes = b"apiVersion: v1\nkind: Config\nusers:\n- name: owned\n  user:\n    token: SYNTHETIC-TOKEN-MUST-NOT-COPY\n    client-key-data: SYNTHETIC-KEY-MUST-NOT-COPY\n    client-certificate-data: SYNTHETIC-CERT-MUST-NOT-COPY\n";
        std::fs::write(&kubeconfig, config_bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(&kubeconfig, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        std::fs::write(
            &path,
            r#"{"version":1,"appearance":"dark","accent":"blue","unrelated":{"value":3}}"#,
        )
        .unwrap();
        let old = Catalog {
            entries: vec![Entry {
                name: "Owned test".into(),
                path: kubeconfig.to_str().unwrap().into(),
                context: "chosen".into(),
                namespace: String::new(),
                namespaces: vec!["first".into(), "second".into()],
                history_off: false,
                flavour: String::new(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let old_revision = SAVE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        old.save_to(&path, old_revision).unwrap();
        assert_eq!(Catalog::load_from(&path).entries, old.entries);
        let saved = std::fs::read(&path).unwrap();
        let saved: Value = serde_json::from_slice(&saved).unwrap();
        let reference = saved["connections"][0].as_object().unwrap();
        let keys: std::collections::BTreeSet<_> = reference.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["name", "path", "context", "namespace", "namespaces"]
                .into_iter()
                .collect()
        );
        assert_eq!(reference["path"], kubeconfig.to_str().unwrap());
        // Usage history Off is saved with the reference and read back.
        let mut off = old.clone();
        off.entries[0].history_off = true;
        let off_revision = SAVE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        off.save_to(&path, off_revision).unwrap();
        assert!(Catalog::load_from(&path).entries[0].history_off);
        old.save_to(&path, off_revision).unwrap();
        let encoded = serde_json::to_string(&saved).unwrap();
        for credential in [
            "SYNTHETIC-TOKEN-MUST-NOT-COPY",
            "SYNTHETIC-KEY-MUST-NOT-COPY",
            "SYNTHETIC-CERT-MUST-NOT-COPY",
            "client-key-data",
            "client-certificate-data",
        ] {
            assert!(
                !encoded.contains(credential),
                "catalog stores only explicit connection references"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let new_revision = SAVE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        Catalog::default().save_to(&path, new_revision).unwrap();
        old.save_to(&path, old_revision).unwrap();
        assert!(Catalog::load_from(&path).entries.is_empty());
        let doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(doc["appearance"], "dark");
        assert_eq!(doc["unrelated"]["value"], 3);
        assert!(doc.get("token").is_none());
        assert!(doc.get("certificate").is_none());
        let original = std::fs::read(&path).unwrap();
        let mut oversized = old.clone();
        oversized.entries[0].name = "x".repeat(256 * 1024);
        assert!(oversized.save_to(&path, new_revision).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let mut invalid = old.clone();
        invalid.entries[0].namespace = "界".repeat(100);
        assert!(invalid.save_to(&path, new_revision).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read(&kubeconfig).unwrap(), config_bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&kubeconfig).unwrap().permissions().mode() & 0o777,
                0o640
            );
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut files: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        assert_eq!(
            files,
            vec![
                std::ffi::OsString::from("owned-kubeconfig.yaml"),
                std::ffi::OsString::from("settings.json")
            ],
            "catalog writes leave no temporary files or credential copies"
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
