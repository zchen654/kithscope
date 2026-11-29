//! Helm releases on the workspace's accepted connection, through the user's own
//! Helm 3 or 4, approved once by path and SHA-256 and asked again when either
//! changes. Nothing runs Helm before that approval. Values and manifests stay in
//! Rust and draw in a native document; the bridge carries rows, facts and status.
#[path = "helm_upgrade_values.rs"]
mod upgrade_values;
use crate::workspace;
use kithscope_kube::{
    Connection, ErrorKind,
    ecosystem::helm::{
        ChartArtifact, HelmExecutable, HelmOperation, HelmPreview, HelmService, MAX_VALUES,
        valid_registry, validate_release,
    },
};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use upgrade_values::MaskedUpgrade;

/// Where a Helm binary usually is; a GUI app has no shell PATH.
#[cfg_attr(test, allow(dead_code))]
const CANDIDATES: [&str; 3] = [
    "/opt/homebrew/bin/helm",
    "/usr/local/bin/helm",
    "/usr/bin/helm",
];
/// Tests point discovery at a fake Helm here.
#[cfg(test)]
pub(crate) static TEST_HELM: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
fn candidates() -> Vec<PathBuf> {
    #[cfg(test)]
    return TEST_HELM
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect();
    #[cfg(not(test))]
    CANDIDATES.iter().map(PathBuf::from).collect()
}
/// Release notes and descriptions shown in the overview.
const MAX_NOTES: usize = 4096;
/// Charts a search shows, and versions kept per chart.
const MAX_CHARTS: usize = 200;
const MAX_VERSIONS: usize = 200;
const MAX_REPOSITORIES: usize = 256;
/// Typing settles this long before Helm searches.
const SEARCH_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
pub enum HelmAction {
    NotesPage,
    /// Lists releases again (and starts Helm when it is approved).
    #[default]
    Refresh,
    /// Trusts the reviewed Helm binary.
    Approve,
    /// Opens a release (`namespace`, `name`).
    Select,
    CloseRelease,
    /// overview, values, history or manifest (`value`).
    Section,
    /// Computed values instead of user-supplied (`enabled`).
    AllValues,
    /// Shows values that look secret (`enabled`).
    RevealValues,
    /// Switch the upgrade editor between masked and explicit values.
    ToggleUpgradeValues,
    /// Reviews a rollback of the open release to `revision`.
    PrepareRollback,
    /// Reviews uninstalling the open release (`enabled`: keep history).
    PrepareUninstall,
    /// Submits the reviewed change once.
    Apply,
    CancelChange,
    /// Opens the install sheet.
    OpenInstall,
    /// Opens the sheet to upgrade the open release.
    OpenUpgrade,
    CloseInstall,
    /// repo, oci or local (`value`).
    ChartSource,
    /// Searches the repositories for `text`.
    SearchCharts,
    /// Chooses a search result (`text`: repo/chart).
    ChooseChart,
    /// The chart version (`value`): of the chosen chart, or of the OCI reference.
    ChartVersion,
    /// An `oci://` reference (`text`).
    ChartReference,
    /// Picks a local `.tgz` package.
    PickPackage,
    /// Pulls or imports the chart and loads its values.
    ContinueInstall,
    /// Returns to the previous step.
    BackInstall,
    /// Release name (`text`).
    ReleaseName,
    /// Release namespace (`text`).
    ReleaseNamespace,
    /// Server dry run of the install or upgrade.
    ReviewInstall,
    /// Submits the reviewed install or upgrade once.
    SubmitInstall,
    /// Adds repository `value` at URL `text`.
    AddRepository,
    /// Removes repository `value`.
    RemoveRepository,
    UpdateRepositories,
    /// Opens the registry sign-in form: for the registry the failed pull
    /// named (`enabled`, and the pull runs again after signing in), else for
    /// the OCI reference's host.
    OpenRegistrySignIn,
    /// The sign-in form's registry (`text`).
    RegistryHost,
    /// The sign-in form's username (`text`).
    RegistryUsername,
    /// Signs in with the masked field's password, which stays in Rust.
    SignInRegistry,
    CancelRegistrySignIn,
    /// Signs out of registry `text`.
    SignOutRegistry,
}

/// Ordered presentation intent; text is a bounded name, never a document.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmCommand {
    pub sequence: u32,
    pub action: HelmAction,
    pub namespace: Option<String>,
    pub name: Option<String>,
    pub value: Option<String>,
    pub revision: Option<u32>,
    pub enabled: Option<bool>,
    /// A query, URL or reference, at most 2048 characters.
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmReleaseView {
    pub namespace: String,
    pub name: String,
    pub chart: String,
    pub app_version: String,
    pub revision: u32,
    pub status: String,
    pub updated: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmHistoryView {
    pub revision: u32,
    pub updated: String,
    pub status: String,
    pub chart: String,
    pub app_version: String,
    pub description: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmFactView {
    pub name: String,
    pub value: String,
}
/// A reviewed rollback or uninstall.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmChangeView {
    /// rollback or uninstall.
    pub action: String,
    pub revision: Option<u32>,
    pub keep_history: bool,
    /// preparing, review, applying or failed.
    pub state: String,
    pub summary: String,
    pub message: String,
}
/// One chart of a repository search, at its newest version.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmChartView {
    /// repo/chart.
    pub name: String,
    pub description: String,
    pub version: String,
    pub app_version: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmRepositoryView {
    pub name: String,
    pub url: String,
}
/// Signing in to an OCI registry; the password stays in the native field.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmRegistrySignInView {
    pub registry: String,
    pub username: String,
    /// The masked field holds a password (never its text).
    pub typed: bool,
    pub busy: bool,
    /// Helm's reason the sign-in failed, without the password.
    pub message: String,
}
/// The install or upgrade sheet; chart values stay native.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmInstallView {
    /// Sensitive values are visible in the upgrade editor.
    pub values_revealed: bool,
    pub upgrade: bool,
    /// chart, values or review.
    pub step: String,
    /// repo, oci or local.
    pub source: String,
    pub query: String,
    pub searching: bool,
    pub results: Vec<HelmChartView>,
    /// The search matched more charts than are shown.
    pub truncated: bool,
    /// The chosen repo/chart, its versions (newest first) and the chosen one.
    pub chosen: String,
    pub versions: Vec<String>,
    pub version: String,
    pub reference: String,
    pub reference_version: String,
    /// The picked local package.
    pub package: String,
    pub repositories: Vec<HelmRepositoryView>,
    pub repository_busy: bool,
    pub repository_message: String,
    /// OCI registries this connection's Helm is signed in to.
    pub registries: Vec<String>,
    pub registry_busy: bool,
    pub registry_message: String,
    /// The registry a refused pull asks to sign in to.
    pub sign_in_offer: String,
    pub sign_in: Option<HelmRegistrySignInView>,
    pub release: String,
    pub namespace: String,
    pub release_error: String,
    pub namespace_error: String,
    pub values_error: String,
    /// Empty, or pulling, preparing or applying.
    pub busy: String,
    pub message: String,
    /// The pulled chart: name, version, app version and short SHA-256.
    pub chart_name: String,
    pub chart_version: String,
    pub app_version: String,
    pub digest: String,
    /// An upgrade's current chart and app version.
    pub from_chart: String,
    pub from_app_version: String,
    /// Kinds the dry run renders, and the chart notes.
    pub kinds: String,
    pub admitted_resources: bool,
    pub notes: String,
    pub notes_page: u32,
    pub notes_pages: u32,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct HelmView {
    /// inactive, finding, noHelm, approve, starting, loading, ready or failed.
    pub state: String,
    pub message: String,
    /// The Helm binary awaiting approval, and its SHA-256.
    pub candidate: String,
    pub candidate_digest: String,
    /// The approved binary.
    pub executable: String,
    /// The namespace listed, empty for all namespaces.
    pub scope: String,
    pub releases: Vec<HelmReleaseView>,
    pub failed: u32,
    /// A list refresh is running while rows are shown.
    pub refreshing: bool,
    pub selected: Option<HelmReleaseView>,
    pub section: String,
    pub section_state: String,
    pub section_message: String,
    pub facts: Vec<HelmFactView>,
    pub notes: String,
    pub notes_page: u32,
    pub notes_pages: u32,
    pub history: Vec<HelmHistoryView>,
    pub all_values: bool,
    pub values_revealed: bool,
    pub change: Option<HelmChangeView>,
    /// Helm is running on this connection: a chart can be installed even when
    /// the release list itself could not be read.
    pub can_install: bool,
    /// The connection's name.
    pub connection: String,
    pub install: Option<HelmInstallView>,
}

struct Change {
    id: u64,
    view: HelmChangeView,
    preview: Option<HelmPreview>,
}

/// The open install or upgrade sheet. Each request carries a ticket; a result
/// whose ticket was superseded (or whose sheet closed) is dropped.
#[derive(Default)]
struct Install {
    view: HelmInstallView,
    versions: BTreeMap<String, Vec<String>>,
    package: Option<PathBuf>,
    chart: Option<ChartArtifact>,
    values: String,
    /// Bumped when the editor is filled with new values.
    values_generation: u64,
    upgrade_mask: Option<Arc<MaskedUpgrade>>,
    preview: Option<HelmPreview>,
    /// The chart an upgrade looks for in its first search.
    wanted: Option<String>,
    search: u64,
    step: u64,
    repository: u64,
    registry: u64,
    sign_in: u64,
    /// The (reference, version) of the last pull the registry refused.
    refused: Option<(String, String)>,
    /// The refused pull that runs again after signing in, if the form still
    /// names it then.
    retry_pull: Option<(String, String)>,
}

impl Drop for Install {
    fn drop(&mut self) {
        wipe(&mut self.values);
    }
}

#[derive(Default)]
struct State {
    notes_page: usize,
    connection: Option<Connection>,
    namespace: Option<String>,
    active: bool,
    candidate: Option<(PathBuf, String)>,
    approved: Option<(PathBuf, String)>,
    service: Option<HelmService>,
    state: String,
    message: String,
    releases: Vec<HelmReleaseView>,
    refreshing: bool,
    selected: Option<(String, String)>,
    section: String,
    section_state: String,
    section_message: String,
    status: Option<Value>,
    history: Vec<HelmHistoryView>,
    values: String,
    masked_values: String,
    manifest: String,
    all_values: bool,
    revealed: bool,
    change: Option<Change>,
    /// Bumped by a new connection or scope; older results are dropped.
    generation: u64,
    /// Bumped by a new release or section; older section results are dropped.
    detail: u64,
    /// The latest change review; older review results are dropped.
    changes: u64,
    /// The latest list request; older lists are dropped.
    lists: u64,
    connection_name: String,
    install: Option<Install>,
    /// Install sheet request tickets, and the latest search for its debounce.
    tickets: u64,
    latest_search: Arc<AtomicU64>,
}

#[derive(Clone, Copy)]
pub(crate) struct Controller {
    data: Stored<State>,
    revision: Signal<u64>,
    runtime: Stored<tokio::runtime::Handle>,
    owner: Owner,
    /// The registry password in the masked field. Never logged, shown or
    /// bridged; taken (and the field cleared) when signing in.
    password: Signal<String>,
    /// The masked field is not empty.
    typed: Signal<bool>,
    /// Bumped when the password is taken: the field is made again, empty.
    cleared: Signal<u64>,
}

/// A registry password on its way to Helm; overwritten when dropped.
struct Password(String);
impl Drop for Password {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}
impl State {
    fn clear_release_documents(&mut self) {
        wipe(&mut self.values);
        self.masked_values.clear();
        self.manifest.clear();
        self.revealed = false;
    }
}

/// Overwrites a string's bytes in place, then empties it.
fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}
/// Longest password the masked field keeps (Helm takes at most 64 KiB).
const MAX_PASSWORD: usize = 4096;
/// Helm's reason, with the password masked should it ever appear.
fn without(message: &str, password: &str) -> String {
    if password.is_empty() {
        message.to_owned()
    } else {
        message.replace(password, "•••••")
    }
}
/// `oci://host[:port]/…` → `host[:port]`.
fn registry_of(reference: &str) -> Option<String> {
    let host = reference
        .strip_prefix("oci://")?
        .split('/')
        .next()?
        .to_ascii_lowercase();
    valid_registry(&host).then_some(host)
}

fn store_path() -> Option<PathBuf> {
    crate::appearance::settings_path().map(|p| p.with_file_name("helm.json"))
}
fn load_approval() -> Option<(PathBuf, String)> {
    let document = crate::appearance::read_unversioned_document(&store_path()?).ok()?;
    let path = document.get("path")?.as_str()?;
    let digest = document.get("sha256")?.as_str()?;
    (path.len() <= 4096 && digest.len() == 64).then(|| (PathBuf::from(path), digest.to_owned()))
}
fn save_approval(path: &Path, digest: &str) {
    let Some(store) = store_path() else {
        return;
    };
    let mut document = serde_json::Map::new();
    document.insert("version".into(), json!(1));
    document.insert("path".into(), json!(path.to_string_lossy()));
    document.insert("sha256".into(), json!(digest));
    let _ = std::thread::Builder::new()
        .name("kithscope-helm-store".into())
        .spawn(move || crate::appearance::write_document(&store, document));
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
/// `2026-11-16 03:04:05.123 +0000 UTC` → `2026-11-16 03:04`.
fn when(value: &Value) -> String {
    text(value).replace('T', " ").chars().take(16).collect()
}
fn notes_page(notes: &str, selected: usize) -> (String, u32, u32) {
    let pages = notes.chars().count().div_ceil(MAX_NOTES);
    let index = selected.min(pages.saturating_sub(1));
    (
        notes
            .chars()
            .skip(index * MAX_NOTES)
            .take(MAX_NOTES)
            .collect(),
        index as u32,
        pages as u32,
    )
}
fn release(row: &Value) -> Option<HelmReleaseView> {
    Some(HelmReleaseView {
        namespace: row["namespace"].as_str()?.to_owned(),
        name: row["name"].as_str()?.to_owned(),
        chart: text(&row["chart"]),
        app_version: text(&row["app_version"]),
        revision: text(&row["revision"]).parse().unwrap_or(0),
        status: text(&row["status"]),
        updated: when(&row["updated"]),
    })
}
fn history(rows: &Value) -> Vec<HelmHistoryView> {
    let mut rows: Vec<_> = rows
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| HelmHistoryView {
            revision: text(&row["revision"]).parse().unwrap_or(0),
            updated: when(&row["updated"]),
            status: text(&row["status"]),
            chart: text(&row["chart"]),
            app_version: text(&row["app_version"]),
            description: text(&row["description"]).chars().take(240).collect(),
        })
        .collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.revision));
    rows
}
fn facts(status: &Value) -> Vec<HelmFactView> {
    let info = &status["info"];
    let chart = &status["chart"]["metadata"];
    let mut facts = vec![
        ("Status", text(&info["status"])),
        ("Revision", text(&status["version"])),
        (
            "Chart",
            format!("{} {}", text(&chart["name"]), text(&chart["version"]))
                .trim()
                .to_owned(),
        ),
        ("App version", text(&chart["appVersion"])),
        ("Updated", when(&info["last_deployed"])),
        ("First deployed", when(&info["first_deployed"])),
        (
            "Description",
            text(&info["description"]).chars().take(240).collect(),
        ),
    ];
    facts.retain(|(_, v)| !v.is_empty());
    facts
        .into_iter()
        .map(|(name, value)| HelmFactView {
            name: name.into(),
            value,
        })
        .collect()
}
/// Kinds a manifest creates, as "3 Deployments, 1 Service".
fn manifest_kinds(manifest: &str) -> String {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in manifest.lines() {
        if let Some(kind) = line.strip_prefix("kind:") {
            let kind = kind.trim().trim_matches('"').to_owned();
            if !kind.is_empty() {
                *counts.entry(kind).or_default() += 1;
            }
        }
    }
    let mut parts: Vec<_> = counts.into_iter().collect();
    parts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    parts
        .into_iter()
        .map(|(kind, n)| format!("{n} {kind}{}", if n == 1 { "" } else { "s" }))
        .collect::<Vec<_>>()
        .join(", ")
}
fn sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["password", "passwd", "token", "secret", "key", "credential"]
        .iter()
        .any(|word| lower.contains(word))
}
fn parse_values(values: &str) -> Option<Value> {
    let yaml = values
        .split_once('\n')
        .filter(|(heading, _)| {
            matches!(
                heading.trim_end(),
                "USER-SUPPLIED VALUES:" | "COMPUTED VALUES:"
            )
        })
        .map_or(values, |(_, yaml)| yaml);
    let options = serde_saphyr::options! {budget:serde_saphyr::budget!{max_documents:1,max_depth:64,max_nodes:131072,max_aliases:0,max_anchors:0,max_merge_keys:0},duplicate_keys:serde_saphyr::DuplicateKeyPolicy::Error,merge_keys:serde_saphyr::MergeKeyPolicy::Error};
    serde_saphyr::from_str_with_options::<Value>(yaml, options)
        .ok()
        .filter(|v| v.is_object() || v.is_null())
}

/// Helm prefixes human-readable values with a heading. Only parsed content is
/// shown while masked, so comments and malformed documents cannot disclose values.
fn mask_values(values: &str) -> String {
    fn hide(node: &mut Value) {
        match node {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if sensitive_key(key) {
                        *value = "•••••".into();
                    } else {
                        hide(value);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(hide),
            _ => {}
        }
    }
    let masked = parse_values(values).and_then(|mut value| {
        hide(&mut value);
        serde_saphyr::to_string(&value).ok()
    });
    masked.unwrap_or_else(|| "Cannot safely display these values while masked.".into())
}

impl Controller {
    pub(crate) fn new(runtime: tokio::runtime::Handle) -> Self {
        Self {
            data: stored(State {
                state: "inactive".into(),
                section: "overview".into(),
                ..Default::default()
            }),
            revision: signal(0),
            runtime: stored(runtime),
            owner: Owner::current(),
            password: signal(String::new()),
            typed: signal(false),
            cleared: signal(0),
        }
    }
    /// Takes the masked field's password, clearing the field.
    fn take_password(self) -> Password {
        let mut taken = String::new();
        self.password.update(|p| taken = std::mem::take(p));
        if self.typed.get_untracked() || !taken.is_empty() {
            self.typed.set(false);
            self.cleared.update(|c| *c = c.wrapping_add(1));
        }
        Password(taken)
    }
    /// The masked field changed: the old text is overwritten, the new kept.
    fn password_changed(self, value: &str) {
        self.password.update(|p| {
            wipe(p);
            p.extend(value.chars().take(MAX_PASSWORD));
        });
        let typed = !value.is_empty();
        if self.typed.get_untracked() != typed {
            self.typed.set(typed);
        }
    }
    fn changed(self) {
        self.revision.update(|r| *r = r.wrapping_add(1));
    }
    fn run<T: Send + 'static>(
        self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        done: impl FnOnce(Self, Result<T, String>) + 'static,
    ) {
        let task = self.runtime.with(|r| r.spawn(work));
        self.owner.run(|| {
            spawn(async move {
                let result = task
                    .await
                    .map_err(|_| "Helm request cancelled.".to_owned())
                    .and_then(|r| r);
                done(self, result);
                self.changed();
            })
        });
    }

    /// Follows the accepted connection and the scope while the page is shown.
    pub(crate) fn accept(
        self,
        connection: Option<Connection>,
        connection_name: String,
        namespace: Option<String>,
        active: bool,
    ) {
        let renamed = self.data.with(|s| {
            let renamed = s.connection_name != connection_name;
            s.connection_name = connection_name;
            renamed
        });
        if renamed {
            self.changed();
        }
        let (reset, shown) = self.data.with(|s| {
            let same = match (&s.connection, &connection) {
                (Some(a), Some(b)) => a.stamp(0) == b.stamp(0),
                (None, None) => true,
                _ => false,
            };
            let rescoped = s.namespace != namespace;
            let shown = active && !s.active;
            s.active = active;
            if same && !rescoped {
                return (false, shown);
            }
            if !same {
                s.service = None;
            }
            s.connection = connection;
            s.namespace = namespace;
            s.generation += 1;
            s.detail += 1;
            s.releases.clear();
            s.clear_release_documents();
            s.selected = None;
            s.change = None;
            s.install = None;
            s.refreshing = false;
            s.state = if s.service.is_some() {
                "loading"
            } else {
                "inactive"
            }
            .into();
            s.message.clear();
            (true, shown)
        });
        if reset {
            drop(self.take_password());
        }
        // Helm starts once; afterwards showing the page or a new scope lists again.
        let (start, list) = self.data.with(|s| {
            if !s.active || s.connection.is_none() {
                return (false, false);
            }
            if s.service.is_none() {
                return (s.state == "inactive", false);
            }
            (false, reset || shown)
        });
        if start {
            self.start();
        } else if list {
            self.refresh();
        }
        if reset || start || list {
            self.changed();
        }
    }

    /// Uses an approved Helm, or finds one for approval.
    fn start(self) {
        let generation = self.data.with(|s| {
            s.state = "finding".into();
            s.approved = s.approved.clone().or_else(load_approval);
            s.generation
        });
        let approved = self.data.with(|s| s.approved.clone());
        self.run(
            async move {
                if let Some((path, digest)) = approved
                    && HelmExecutable::digest(path.clone()).await.ok() == Some(digest.clone())
                {
                    return Ok((path, digest, true));
                }
                for candidate in candidates() {
                    let Ok(path) = std::fs::canonicalize(candidate) else {
                        continue;
                    };
                    if let Ok(digest) = HelmExecutable::digest(path.clone()).await {
                        return Ok((path, digest, false));
                    }
                }
                Err("noHelm".into())
            },
            move |c, result| {
                let approved = c.data.with(|s| {
                    if s.generation != generation {
                        return false;
                    }
                    match result {
                        Ok((path, digest, true)) => {
                            s.candidate = Some((path, digest));
                            true
                        }
                        Ok((path, digest, false)) => {
                            s.candidate = Some((path, digest));
                            s.state = "approve".into();
                            false
                        }
                        Err(_) => {
                            s.state = "noHelm".into();
                            false
                        }
                    }
                });
                if approved {
                    c.connect();
                }
            },
        );
    }

    fn connect(self) {
        let Some((connection, (path, digest), generation)) = self.data.with(|s| {
            let next = (s.connection.clone()?, s.candidate.clone()?, s.generation);
            s.state = "starting".into();
            s.message.clear();
            Some(next)
        }) else {
            return;
        };
        self.run(
            async move {
                let executable = HelmExecutable::trust(path, digest)
                    .await
                    .map_err(|e| e.to_string())?;
                let service = HelmService::new(connection, executable)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(service)
            },
            move |c, result| {
                let started = c.data.with(|s| {
                    if s.generation != generation {
                        return false;
                    }
                    match result {
                        Ok(service) => {
                            if let Some((path, digest)) = &s.candidate {
                                if s.approved.as_ref() != Some(&(path.clone(), digest.clone())) {
                                    save_approval(path, digest);
                                }
                                s.approved = s.candidate.clone();
                            }
                            s.service = Some(service);
                            s.state = "loading".into();
                            true
                        }
                        Err(error) => {
                            s.state = "failed".into();
                            s.message = error;
                            false
                        }
                    }
                });
                if started {
                    c.refresh();
                }
            },
        );
    }

    fn refresh(self) {
        let Some((service, namespace, generation, list)) = self.data.with(|s| {
            let service = s.service.clone()?;
            if s.refreshing {
                return None;
            }
            s.refreshing = true;
            s.lists += 1;
            Some((service, s.namespace.clone(), s.generation, s.lists))
        }) else {
            if self
                .data
                .with(|s| s.service.is_none() && s.connection.is_some())
            {
                self.data.with(|s| s.state = "inactive".into());
                self.start();
            }
            return;
        };
        self.run(
            async move {
                service
                    .list(namespace.as_deref())
                    .await
                    .map_err(|e| e.to_string())
            },
            move |c, result| {
                let reload = c.data.with(|s| {
                    if s.generation != generation || s.lists != list {
                        return false;
                    }
                    s.refreshing = false;
                    match result {
                        Ok(rows) => {
                            let mut releases: Vec<_> = rows
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(release)
                                .collect();
                            releases.sort_by(|a, b| {
                                (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name))
                            });
                            s.releases = releases;
                            s.state = "ready".into();
                            s.message.clear();
                            // A release that left the list closes; one still there
                            // reloads its open section.
                            let Some((ns, name)) = s.selected.clone() else {
                                return false;
                            };
                            if !s
                                .releases
                                .iter()
                                .any(|r| r.namespace == ns && r.name == name)
                            {
                                s.clear_release_documents();
                                s.detail += 1;
                                s.selected = None;
                                s.change = None;
                                return false;
                            }
                            true
                        }
                        Err(error) => {
                            // Known rows stay; the notice says the list is stale.
                            if s.releases.is_empty() {
                                s.state = "failed".into();
                            }
                            s.message = error;
                            false
                        }
                    }
                });
                if reload {
                    c.load_section();
                }
            },
        );
    }

    fn load_section(self) {
        let Some((service, ns, name, section, all, detail)) = self.data.with(|s| {
            s.detail += 1;
            let (ns, name) = s.selected.clone()?;
            s.section_state = "loading".into();
            s.section_message.clear();
            Some((
                s.service.clone()?,
                ns,
                name,
                s.section.clone(),
                s.all_values,
                s.detail,
            ))
        }) else {
            return;
        };
        self.run(
            async move {
                let e = |e: kithscope_kube::Error| e.to_string();
                let (status, history, text) = match section.as_str() {
                    "values" if all => {
                        (None, None, service.all_values(&ns, &name).await.map_err(e)?)
                    }
                    "values" => (
                        None,
                        None,
                        service.values(&ns, &name, None).await.map_err(e)?,
                    ),
                    "manifest" => (
                        None,
                        None,
                        service.masked_manifest(&ns, &name).await.map_err(e)?,
                    ),
                    "history" => (
                        None,
                        Some(service.history(&ns, &name).await.map_err(e)?),
                        String::new(),
                    ),
                    _ => (
                        Some(service.details(&ns, &name).await.map_err(e)?),
                        Some(service.history(&ns, &name).await.map_err(e)?),
                        String::new(),
                    ),
                };
                let masked = (section == "values").then(|| mask_values(&text));
                Ok((status, history, text, masked))
            },
            move |c, result| {
                c.data.with(|s| {
                    if s.detail != detail {
                        return;
                    }
                    match result {
                        Ok((status, rows, text, masked)) => {
                            s.section_state = "ready".into();
                            if let Some(status) = status {
                                s.status = Some(status);
                            }
                            if let Some(rows) = rows {
                                s.history = history(&rows);
                            }
                            match s.section.as_str() {
                                "values" => {
                                    wipe(&mut s.values);
                                    s.values = text;
                                    s.masked_values = masked.unwrap_or_default();
                                }
                                "manifest" => s.manifest = text,
                                _ => {}
                            }
                        }
                        Err(error) => {
                            s.section_state = "failed".into();
                            s.section_message = error;
                        }
                    }
                });
            },
        );
    }

    fn prepare(self, action: HelmAction, revision: Option<u32>, keep_history: bool) {
        let Some((service, ns, name, id, from)) = self.data.with(|s| {
            let (ns, name) = s.selected.clone()?;
            if s.change
                .as_ref()
                .is_some_and(|c| matches!(c.view.state.as_str(), "preparing" | "applying"))
            {
                return None;
            }
            let current = s
                .releases
                .iter()
                .find(|r| r.namespace == ns && r.name == name)?;
            if action == HelmAction::PrepareRollback
                && (revision.is_none() || revision == Some(current.revision))
            {
                return None;
            }
            let from = (
                current.revision,
                current.chart.clone(),
                current.app_version.clone(),
            );
            s.changes += 1;
            s.change = Some(Change {
                id: s.changes,
                view: HelmChangeView {
                    action: if action == HelmAction::PrepareRollback {
                        "rollback"
                    } else {
                        "uninstall"
                    }
                    .into(),
                    revision,
                    keep_history,
                    state: "preparing".into(),
                    ..Default::default()
                },
                preview: None,
            });
            Some((s.service.clone()?, ns, name, s.changes, from))
        }) else {
            return;
        };
        let target = revision.and_then(|r| {
            self.data
                .with(|s| s.history.iter().find(|h| h.revision == r).cloned())
        });
        self.run(
            async move {
                let e = |e: kithscope_kube::Error| e.to_string();
                let operation = match revision {
                    Some(revision) if action == HelmAction::PrepareRollback => HelmOperation::Rollback { revision },
                    _ => HelmOperation::Uninstall { keep_history },
                };
                let preview = service.prepare(&ns, &name, operation).await.map_err(e)?;
                let summary = if let Some(revision) = revision {
                    let to = target.map(|t| format!(" ({} · app {})", t.chart, t.app_version)).unwrap_or_default();
                    format!("From revision {} ({} · app {}) to revision {revision}{to}. Helm records it as revision {}.", from.0, from.1, from.2, from.0 + 1)
                } else {
                    let kinds = manifest_kinds(&preview.prior_review);
                    format!("Deletes {}.{}", if kinds.is_empty() { "no listed resources".into() } else { kinds },
                        if keep_history { " Release history is kept." } else { "" })
                };
                Ok((preview, summary))
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(change) = s.change.as_mut().filter(|c| c.id == id) else {
                        return;
                    };
                    match result {
                        Ok((preview, summary)) => {
                            change.view.state = "review".into();
                            change.view.summary = summary;
                            change.preview = Some(preview);
                        }
                        Err(error) => {
                            change.view.state = "failed".into();
                            change.view.message = error;
                        }
                    }
                });
            },
        );
    }

    fn apply(self) {
        let Some((preview, generation)) = self.data.with(|s| {
            let change = s.change.as_mut()?;
            if change.view.state != "review" {
                return None;
            }
            change.view.state = "applying".into();
            Some((change.preview.clone()?, s.generation))
        }) else {
            return;
        };
        self.run(
            async move { preview.apply().await.map_err(|e| e.to_string()) },
            move |c, result| {
                let done = c.data.with(|s| {
                    if s.generation != generation {
                        return false;
                    }
                    match result {
                        Ok(_) => {
                            let uninstall = s
                                .change
                                .as_ref()
                                .is_some_and(|c| c.view.action == "uninstall");
                            s.change = None;
                            if uninstall {
                                s.clear_release_documents();
                                s.detail += 1;
                                s.selected = None;
                            }
                            true
                        }
                        Err(error) => {
                            if let Some(change) = &mut s.change {
                                change.view.state = "failed".into();
                                change.view.message =
                                    format!("{error} It was not resubmitted; check History.");
                                change.preview = None;
                            }
                            false
                        }
                    }
                });
                if done {
                    c.refresh();
                }
            },
        );
    }

    pub(crate) fn dispatch(self, command: HelmCommand) {
        use HelmAction::*;
        match command.action {
            NotesPage => {
                let next = command.enabled.unwrap_or(false);
                self.data.with(|s| {
                    if let Some(i) = &mut s.install {
                        if let Some(preview) = &i.preview {
                            let page = i.view.notes_page as usize;
                            let selected = if next {
                                page + 1
                            } else {
                                page.saturating_sub(1)
                            };
                            (i.view.notes, i.view.notes_page, i.view.notes_pages) =
                                notes_page(&preview.notes, selected);
                        }
                    } else {
                        let page = s.notes_page;
                        let value = s
                            .status
                            .as_ref()
                            .and_then(|v| v["info"]["notes"].as_str())
                            .unwrap_or("");
                        s.notes_page = notes_page(
                            value,
                            if next {
                                page + 1
                            } else {
                                page.saturating_sub(1)
                            },
                        )
                        .1 as usize;
                    }
                });
            }
            Refresh => self.refresh(),
            Approve => {
                if self.data.with(|s| s.state == "approve") {
                    self.connect();
                }
            }
            Select => {
                let (Some(ns), Some(name)) = (command.namespace, command.name) else {
                    return;
                };
                let open = self.data.with(|s| {
                    if s.selected.as_ref() == Some(&(ns.clone(), name.clone())) {
                        return false;
                    }
                    if !s
                        .releases
                        .iter()
                        .any(|r| r.namespace == ns && r.name == name)
                    {
                        return false;
                    }
                    s.notes_page = 0;
                    s.selected = Some((ns, name));
                    s.section = "overview".into();
                    s.status = None;
                    s.history.clear();
                    s.clear_release_documents();
                    s.change = None;
                    true
                });
                if open {
                    self.load_section();
                }
            }
            CloseRelease => self.data.with(|s| {
                s.clear_release_documents();
                s.selected = None;
                s.change = None;
                s.detail += 1;
            }),
            Section => {
                let section = command.value.unwrap_or_default();
                if ["overview", "values", "history", "manifest"].contains(&section.as_str())
                    && self.data.with(|s| {
                        let changed = s.section != section;
                        s.section = section;
                        changed
                    })
                {
                    self.load_section();
                }
            }
            AllValues => {
                let all = command.enabled.unwrap_or(false);
                if self.data.with(|s| {
                    let changed = s.all_values != all;
                    s.all_values = all;
                    changed && s.section == "values"
                }) {
                    self.load_section();
                }
            }
            RevealValues => self
                .data
                .with(|s| s.revealed = command.enabled.unwrap_or(false)),
            PrepareRollback => self.prepare(PrepareRollback, command.revision, false),
            PrepareUninstall => {
                self.prepare(PrepareUninstall, None, command.enabled.unwrap_or(false))
            }
            Apply => self.apply(),
            CancelChange => self.data.with(|s| {
                if s.change.as_ref().is_none_or(|c| c.view.state != "applying") {
                    s.change = None;
                }
            }),
            OpenInstall => self.open_install(false),
            OpenUpgrade => self.open_install(true),
            CloseInstall => {
                self.data.with(|s| {
                    if s.install
                        .as_ref()
                        .is_some_and(|i| i.view.busy != "applying")
                    {
                        s.install = None;
                    }
                });
                if self.data.with(|s| s.install.is_none()) {
                    drop(self.take_password());
                }
            }
            ChartSource => {
                let source = command.value.unwrap_or_default();
                if ["repo", "oci", "local"].contains(&source.as_str()) {
                    self.edit_install(|i| {
                        if i.view.sign_in.as_ref().is_none_or(|f| !f.busy) {
                            i.view.source = source;
                            i.view.message.clear();
                            i.view.sign_in_offer.clear();
                        }
                    });
                }
            }
            SearchCharts => self.search(command.text.unwrap_or_default()),
            ChooseChart => {
                let name = command.text.unwrap_or_default();
                self.edit_install(|i| {
                    if let Some(versions) = i.versions.get(&name) {
                        i.view.version = versions.first().cloned().unwrap_or_default();
                        i.view.versions = versions.clone();
                        i.view.chosen = name;
                    }
                });
            }
            ChartVersion => {
                let version: String = command.value.unwrap_or_default();
                self.edit_install(|i| {
                    if i.view.source == "oci" {
                        i.view.reference_version = version.trim().to_owned();
                    } else if i.view.versions.contains(&version) {
                        i.view.version = version;
                    }
                });
            }
            ChartReference => {
                let reference = command.text.unwrap_or_default();
                self.edit_install(|i| {
                    let reference = reference.trim().to_owned();
                    if i.view.reference != reference {
                        i.view.reference = reference;
                        i.view.sign_in_offer.clear();
                    }
                });
            }
            PickPackage => self.pick_package(),
            ContinueInstall => self.continue_install(),
            BackInstall => self.edit_install(|i| {
                i.view.message.clear();
                match i.view.step.as_str() {
                    "review" => {
                        i.preview = None;
                        i.view.step = "values".into();
                    }
                    "values" => i.view.step = "chart".into(),
                    _ => {}
                }
            }),
            ReleaseName => {
                let name = command.text.unwrap_or_default();
                self.edit_install(|i| {
                    if !i.view.upgrade {
                        i.view.release = name.chars().take(253).collect();
                        validate_target(&mut i.view);
                    }
                });
            }
            ReleaseNamespace => {
                let namespace = command.text.unwrap_or_default();
                self.edit_install(|i| {
                    if !i.view.upgrade {
                        i.view.namespace = namespace.chars().take(253).collect();
                        validate_target(&mut i.view);
                    }
                });
            }
            ReviewInstall => self.review_install(),
            ToggleUpgradeValues => self.toggle_upgrade_values(),
            SubmitInstall => self.submit_install(),
            AddRepository => {
                let (Some(name), Some(url)) = (command.value, command.text) else {
                    return;
                };
                self.repository(Repository::Add(
                    name.trim().to_owned(),
                    url.trim().to_owned(),
                ));
            }
            RemoveRepository => {
                if let Some(name) = command.value {
                    self.repository(Repository::Remove(name));
                }
            }
            UpdateRepositories => self.repository(Repository::Update),
            OpenRegistrySignIn => {
                let retry = command.enabled.unwrap_or(false);
                drop(self.take_password());
                self.edit_install(|i| {
                    if !i.view.busy.is_empty() || i.view.sign_in.as_ref().is_some_and(|f| f.busy) {
                        return;
                    }
                    let offered = (retry && !i.view.sign_in_offer.is_empty())
                        .then(|| i.view.sign_in_offer.clone());
                    i.retry_pull = offered.as_ref().and_then(|_| i.refused.clone());
                    i.view.sign_in = Some(HelmRegistrySignInView {
                        registry: offered
                            .or_else(|| registry_of(&i.view.reference))
                            .unwrap_or_default(),
                        ..Default::default()
                    });
                });
            }
            RegistryHost | RegistryUsername => {
                let text = command.text.unwrap_or_default();
                let host = command.action == RegistryHost;
                self.edit_install(|i| {
                    let Some(form) = i.view.sign_in.as_mut().filter(|f| !f.busy) else {
                        return;
                    };
                    if host {
                        form.registry = text.trim().chars().take(253).collect();
                    } else {
                        form.username = text.chars().take(1024).collect();
                    }
                });
            }
            SignInRegistry => self.sign_in_registry(),
            CancelRegistrySignIn => {
                self.edit_install(|i| {
                    if i.view.sign_in.as_ref().is_some_and(|f| !f.busy) {
                        i.view.sign_in = None;
                        i.retry_pull = None;
                    }
                });
                drop(self.take_password());
            }
            SignOutRegistry => {
                if let Some(host) = command.text.filter(|h| valid_registry(h)) {
                    self.registry_run(Some(host));
                }
            }
        }
        self.changed();
    }

    /// The open section's document: values (masked until shown) or manifest.
    pub(crate) fn document(self) -> String {
        self.revision.get();
        self.data.with(|s| match s.section.as_str() {
            "values" if s.revealed => s.values.clone(),
            "values" => s.masked_values.clone(),
            "manifest" => s.manifest.clone(),
            _ => String::new(),
        })
    }

    pub(crate) fn view(self) -> HelmView {
        self.revision.get();
        let typed = self.typed.get();
        self.data.with(|s| {
            let notes = notes_page(
                s.status
                    .as_ref()
                    .and_then(|v| v["info"]["notes"].as_str())
                    .unwrap_or(""),
                s.notes_page,
            );
            HelmView {
                state: s.state.clone(),
                message: s.message.clone(),
                candidate: s
                    .candidate
                    .as_ref()
                    .map_or(String::new(), |(p, _)| p.display().to_string()),
                candidate_digest: s
                    .candidate
                    .as_ref()
                    .map_or(String::new(), |(_, d)| d.clone()),
                executable: s
                    .approved
                    .as_ref()
                    .map_or(String::new(), |(p, _)| p.display().to_string()),
                scope: s.namespace.clone().unwrap_or_default(),
                failed: s.releases.iter().filter(|r| r.status == "failed").count() as u32,
                can_install: s.service.is_some() && matches!(s.state.as_str(), "ready" | "failed"),
                releases: s.releases.clone(),
                refreshing: s.refreshing,
                selected: s.selected.as_ref().and_then(|(ns, name)| {
                    s.releases
                        .iter()
                        .find(|r| &r.namespace == ns && &r.name == name)
                        .cloned()
                }),
                section: s.section.clone(),
                section_state: s.section_state.clone(),
                section_message: s.section_message.clone(),
                facts: s.status.as_ref().map(facts).unwrap_or_default(),
                notes: notes.0,
                notes_page: notes.1,
                notes_pages: notes.2,
                history: s.history.clone(),
                all_values: s.all_values,
                values_revealed: s.revealed,
                change: s.change.as_ref().map(|c| c.view.clone()),
                connection: s.connection_name.clone(),
                install: s.install.as_ref().map(|i| {
                    let mut view = i.view.clone();
                    if let Some(form) = view.sign_in.as_mut() {
                        form.typed = typed;
                    }
                    view
                }),
            }
        })
    }
}

enum Repository {
    Add(String, String),
    Remove(String),
    Update,
}

/// The release name and namespace an install targets, checked as Helm does.
fn validate_target(view: &mut HelmInstallView) {
    view.namespace_error =
        if view.namespace.is_empty() || crate::namespace::valid_namespace(&view.namespace) {
            String::new()
        } else {
            "Invalid namespace".into()
        };
    view.release_error =
        if view.release.is_empty() || validate_release("default", &view.release).is_ok() {
            String::new()
        } else {
            "Use lowercase letters, digits and -, at most 53".into()
        };
}
/// Helm says so when nothing is configured; that is an empty list, not a failure.
fn no_repositories(error: &str) -> bool {
    error.contains("no repositories")
}
/// `helm search repo --versions` rows grouped by chart, newest version first.
fn chart_rows(rows: &Value) -> (Vec<HelmChartView>, BTreeMap<String, Vec<String>>, bool) {
    let mut charts: Vec<HelmChartView> = Vec::new();
    let mut versions: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut truncated = false;
    for row in rows.as_array().into_iter().flatten() {
        let name = text(&row["name"]);
        let version = text(&row["version"]);
        if name.is_empty() || name.len() > 256 || version.is_empty() || version.len() > 256 {
            continue;
        }
        if let Some(list) = versions.get_mut(&name) {
            if list.len() < MAX_VERSIONS && !list.contains(&version) {
                list.push(version);
            }
            continue;
        }
        if charts.len() >= MAX_CHARTS {
            truncated = true;
            continue;
        }
        charts.push(HelmChartView {
            name: name.clone(),
            description: text(&row["description"])
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
            version: version.clone(),
            app_version: text(&row["app_version"]).chars().take(64).collect(),
        });
        versions.insert(name, vec![version]);
    }
    (charts, versions, truncated)
}
/// `web-1.2.0` → `web`: the name before the first `-` that starts a version.
fn chart_name_of(chart: &str) -> String {
    chart
        .match_indices('-')
        .map(|(i, _)| i)
        .find(|&i| {
            let rest = &chart[i + 1..];
            rest.starts_with(|c: char| c.is_ascii_digit()) && rest.contains('.')
        })
        .map_or(chart, |i| &chart[..i])
        .to_owned()
}
/// `helm get values` prints a heading, and `null` when nothing was supplied.
fn user_values(text: String) -> String {
    let body = text
        .strip_prefix("USER-SUPPLIED VALUES:")
        .map_or(text.as_str(), |rest| rest.trim_start_matches(['\r', '\n']));
    if body.trim() == "null" {
        String::new()
    } else {
        body.to_owned()
    }
}

impl Controller {
    fn ticket(s: &mut State) -> u64 {
        s.tickets += 1;
        s.tickets
    }
    /// Changes the open sheet's presentation, and only that.
    fn edit_install(self, edit: impl FnOnce(&mut Install)) {
        self.data.with(|s| {
            if let Some(install) = s.install.as_mut() {
                edit(install);
            }
        });
    }

    fn open_install(self, upgrade: bool) {
        let query = self.data.with(|s| {
            if !matches!(s.state.as_str(), "ready" | "failed")
                || s.service.is_none()
                || s.install.is_some()
            {
                return None;
            }
            let mut install = Install::default();
            let view = &mut install.view;
            view.upgrade = upgrade;
            view.step = "chart".into();
            view.source = "repo".into();
            if upgrade {
                if s.change.is_some() {
                    return None;
                }
                let (ns, name) = s.selected.clone()?;
                let current = s
                    .releases
                    .iter()
                    .find(|r| r.namespace == ns && r.name == name)?;
                let chart = s
                    .status
                    .as_ref()
                    .map(|v| text(&v["chart"]["metadata"]["name"]))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| chart_name_of(&current.chart));
                view.release = name;
                view.namespace = ns;
                view.from_chart = current.chart.clone();
                view.from_app_version = current.app_version.clone();
                view.query = chart.clone();
                install.wanted = Some(chart);
            } else {
                view.namespace = s.namespace.clone().unwrap_or_else(|| "default".into());
            }
            let query = install.view.query.clone();
            s.install = Some(install);
            Some(query)
        });
        let Some(query) = query else {
            return;
        };
        self.repository_run(None);
        self.registry_run(None);
        if !query.is_empty() {
            self.search(query);
        }
    }

    /// Lists the registries signed in to, after signing out of `sign_out`.
    fn registry_run(self, sign_out: Option<String>) {
        let Some((service, ticket)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let service = s.service.clone()?;
            let install = s.install.as_mut()?;
            if sign_out.is_some() && install.view.registry_busy {
                return None;
            }
            install.registry = ticket;
            install.view.registry_busy = sign_out.is_some();
            install.view.registry_message.clear();
            Some((service, ticket))
        }) else {
            return;
        };
        self.run(
            async move {
                let e = |e: kithscope_kube::Error| e.to_string();
                if let Some(host) = sign_out {
                    service.registry_logout(&host).await.map_err(e)?;
                }
                service.registries().await.map_err(e)
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(install) = s.install.as_mut().filter(|i| i.registry == ticket) else {
                        return;
                    };
                    install.view.registry_busy = false;
                    match result {
                        Ok(hosts) => install.view.registries = hosts,
                        Err(error) => install.view.registry_message = error,
                    }
                });
            },
        );
    }

    /// Signs in with the masked field's password off the UI thread; the
    /// password is overwritten once Helm has read it. A sign-in a refused
    /// pull asked for pulls again.
    fn sign_in_registry(self) {
        let typed = self.typed.get_untracked();
        let Some((service, host, username, ticket)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let service = s.service.clone()?;
            let i = s.install.as_mut()?;
            let form = i.view.sign_in.as_mut().filter(|f| !f.busy)?;
            let host = form.registry.trim().to_ascii_lowercase();
            if !valid_registry(&host) {
                form.message = "Invalid registry".into();
                return None;
            }
            let username = form.username.trim().to_owned();
            if username.is_empty() || !typed {
                return None;
            }
            form.busy = true;
            form.message.clear();
            i.sign_in = ticket;
            Some((service, host, username, ticket))
        }) else {
            return;
        };
        let password = self.take_password();
        self.run(
            async move {
                let signed_in = service
                    .registry_login_with_ca(&host, &username, &password.0, None)
                    .await
                    .map_err(|e| without(&e.message, &password.0));
                drop(password);
                signed_in?;
                Ok(service
                    .registries()
                    .await
                    .unwrap_or_else(|_| vec![host.clone()]))
            },
            move |c, result| {
                let retry = c.data.with(|s| {
                    let i = s.install.as_mut().filter(|i| i.sign_in == ticket)?;
                    match result {
                        Ok(hosts) => {
                            i.view.registries = hosts;
                            i.view.sign_in = None;
                            i.view.sign_in_offer.clear();
                            i.view.message.clear();
                            // Only the pull that was refused runs again; an
                            // edited reference or version waits for Continue.
                            let retry = i.retry_pull.take().is_some_and(|(reference, version)| {
                                i.view.source == "oci"
                                    && reference == i.view.reference
                                    && version == i.view.reference_version
                            });
                            Some(retry)
                        }
                        Err(error) => {
                            if let Some(form) = i.view.sign_in.as_mut() {
                                form.busy = false;
                                form.message = error;
                            }
                            None
                        }
                    }
                });
                if retry == Some(true) {
                    c.continue_install();
                }
            },
        );
    }

    /// Searches after typing settles; an older search's result is dropped.
    fn search(self, query: String) {
        let query: String = query.chars().take(256).collect();
        let Some((service, ticket, latest)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let latest = s.latest_search.clone();
            let service = s.service.clone()?;
            let install = s.install.as_mut()?;
            install.view.query = query.clone();
            install.search = ticket;
            if query.trim().is_empty() {
                install.view.searching = false;
                install.view.results.clear();
                install.view.truncated = false;
                install.versions.clear();
                return None;
            }
            install.view.searching = true;
            latest.store(ticket, Ordering::SeqCst);
            Some((service, ticket, latest))
        }) else {
            return;
        };
        self.run(
            async move {
                tokio::time::sleep(SEARCH_DELAY).await;
                if latest.load(Ordering::SeqCst) != ticket {
                    return Err(String::new());
                }
                match service.search_charts(query.trim()).await {
                    Ok(rows) => Ok(rows),
                    Err(e) if no_repositories(&e.message) => Ok(Value::Array(vec![])),
                    Err(e) => Err(e.to_string()),
                }
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(install) = s.install.as_mut().filter(|i| i.search == ticket) else {
                        return;
                    };
                    install.view.searching = false;
                    match result {
                        Ok(rows) => {
                            let (charts, versions, truncated) = chart_rows(&rows);
                            install.view.results = charts;
                            install.view.truncated = truncated;
                            install.versions = versions;
                            install.view.message.clear();
                            // An upgrade preselects the release's chart, else
                            // offers a reference or package.
                            if let Some(wanted) = install.wanted.take() {
                                let found = install
                                    .view
                                    .results
                                    .iter()
                                    .find(|r| r.name.rsplit('/').next() == Some(wanted.as_str()))
                                    .map(|r| r.name.clone());
                                match found {
                                    Some(name) => install.view.chosen = name,
                                    None => install.view.source = "oci".into(),
                                }
                            }
                            match install.versions.get(&install.view.chosen) {
                                Some(versions) => {
                                    if !versions.contains(&install.view.version) {
                                        install.view.version =
                                            versions.first().cloned().unwrap_or_default();
                                    }
                                    install.view.versions = versions.clone();
                                }
                                None => {
                                    install.view.chosen.clear();
                                    install.view.versions.clear();
                                    install.view.version.clear();
                                }
                            }
                        }
                        Err(error) if error.is_empty() => {}
                        Err(error) => install.view.message = error,
                    }
                });
            },
        );
    }

    fn repository(self, change: Repository) {
        if let Repository::Add(name, url) = &change {
            let invalid = if !crate::namespace::valid_namespace(name) {
                Some("Invalid repository name")
            } else if !url.starts_with("https://") {
                Some("Use an https:// URL")
            } else {
                None
            };
            if let Some(message) = invalid {
                self.edit_install(|i| i.view.repository_message = message.into());
                return;
            }
        }
        self.repository_run(Some(change));
    }
    /// Lists repositories, after adding, removing or updating one.
    fn repository_run(self, change: Option<Repository>) {
        let Some((service, ticket)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let service = s.service.clone()?;
            let install = s.install.as_mut()?;
            if change.is_some() && install.view.repository_busy {
                return None;
            }
            install.repository = ticket;
            install.view.repository_busy = true;
            install.view.repository_message.clear();
            Some((service, ticket))
        }) else {
            return;
        };
        let changed = change.is_some();
        self.run(
            async move {
                let e = |e: kithscope_kube::Error| e.to_string();
                match change {
                    Some(Repository::Add(name, url)) => {
                        service.add_repository(&name, &url).await.map_err(e)?
                    }
                    Some(Repository::Remove(name)) => {
                        service.remove_repository(&name).await.map_err(e)?
                    }
                    Some(Repository::Update) => service.update_repositories().await.map_err(e)?,
                    // The workspace is new per connection: add back the saved ones.
                    None => {
                        let saved = crate::helm_repositories::load();
                        if !saved.is_empty() {
                            let known = service.repositories().await.unwrap_or(Value::Null);
                            for (name, url) in saved {
                                let present = known.as_array().is_some_and(|rows| {
                                    rows.iter().any(|r| r["name"].as_str() == Some(&name))
                                });
                                if !present {
                                    let _ = service.add_repository(&name, &url).await;
                                }
                            }
                        }
                    }
                }
                match service.repositories().await {
                    Ok(rows) => Ok(rows),
                    Err(e) if no_repositories(&e.message) => Ok(Value::Array(vec![])),
                    Err(e) => Err(e.to_string()),
                }
            },
            move |c, result| {
                let query = c.data.with(|s| {
                    let install = s.install.as_mut().filter(|i| i.repository == ticket)?;
                    install.view.repository_busy = false;
                    match result {
                        Ok(rows) => {
                            install.view.repositories = rows
                                .as_array()
                                .into_iter()
                                .flatten()
                                .take(MAX_REPOSITORIES)
                                .map(|row| HelmRepositoryView {
                                    name: text(&row["name"]).chars().take(64).collect(),
                                    url: text(&row["url"]).chars().take(2048).collect(),
                                })
                                .filter(|r| !r.name.is_empty())
                                .collect();
                            if changed {
                                crate::helm_repositories::save(
                                    &install
                                        .view
                                        .repositories
                                        .iter()
                                        .map(|r| (r.name.clone(), r.url.clone()))
                                        .collect::<Vec<_>>(),
                                );
                            }
                            // Changed repositories search again.
                            (changed && !install.view.query.trim().is_empty())
                                .then(|| install.view.query.clone())
                        }
                        Err(error) => {
                            install.view.repository_message = error;
                            None
                        }
                    }
                });
                if let Some(query) = query {
                    c.search(query);
                }
            },
        );
    }

    fn pick_package(self) {
        if !self
            .data
            .with(|s| s.install.as_ref().is_some_and(|i| i.view.busy.is_empty()))
        {
            return;
        }
        self.owner.run(|| {
            spawn(async move {
                let dialog = nsh_core::file_dialog::OpenDialog::files()
                    .title("Choose chart package")
                    .button_label("Choose")
                    .filter(nsh_core::file_dialog::FileFilter::new(
                        "Helm chart package",
                        ["tgz"],
                    ));
                let picked = nsh_core::element::pick_paths(dialog).await;
                self.edit_install(|i| match picked {
                    Ok(Some(paths)) => {
                        if let Some(path) = paths.into_iter().next() {
                            i.view.package =
                                path.display().to_string().chars().take(4096).collect();
                            i.package = Some(path);
                            i.view.message.clear();
                        }
                    }
                    Ok(None) => {}
                    Err(_) => i.view.message = "The file picker could not open.".into(),
                });
                self.changed();
            })
        });
    }

    /// Pulls or imports the chart off the UI thread, then loads its metadata
    /// and the values the editor starts from.
    fn continue_install(self) {
        enum Source {
            Pull(String, String),
            Import(PathBuf),
        }
        enum Pulled {
            Chart(ChartArtifact, Value, String, Option<Arc<MaskedUpgrade>>),
            /// The registry wants credentials: Helm's reason.
            Refused(String),
        }
        let Some((service, source, upgrade, target, ticket)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let service = s.service.clone()?;
            let i = s.install.as_mut()?;
            if !i.view.busy.is_empty()
                || i.view.step != "chart"
                || i.view.sign_in.as_ref().is_some_and(|f| f.busy)
            {
                return None;
            }
            i.view.sign_in_offer.clear();
            let source = match i.view.source.as_str() {
                "repo" if !i.view.chosen.is_empty() && !i.view.version.is_empty() => {
                    Source::Pull(i.view.chosen.clone(), i.view.version.clone())
                }
                "oci"
                    if i.view.reference.starts_with("oci://")
                        && !i.view.reference_version.is_empty() =>
                {
                    Source::Pull(i.view.reference.clone(), i.view.reference_version.clone())
                }
                "local" => Source::Import(i.package.clone()?),
                _ => return None,
            };
            i.step = ticket;
            i.view.busy = "pulling".into();
            i.view.message.clear();
            Some((
                service,
                source,
                i.view.upgrade,
                (i.view.namespace.clone(), i.view.release.clone()),
                ticket,
            ))
        }) else {
            return;
        };
        let (offer, pulled) = match &source {
            Source::Pull(reference, version) => (
                registry_of(reference),
                Some((reference.clone(), version.clone())),
            ),
            Source::Import(_) => (None, None),
        };
        self.run(
            async move {
                let e = |e: kithscope_kube::Error| e.to_string();
                let chart = match source {
                    Source::Pull(reference, version) => {
                        match service.pull_chart(&reference, &version).await {
                            Err(error) if error.kind == ErrorKind::Authentication => {
                                return Ok(Pulled::Refused(error.message));
                            }
                            pulled => pulled,
                        }
                    }
                    Source::Import(path) => service.import_chart(path).await,
                }
                .map_err(e)?;
                let metadata = service.chart_metadata(&chart).await.map_err(e)?;
                let values = if upgrade {
                    user_values(
                        service
                            .values(&target.0, &target.1, None)
                            .await
                            .map_err(e)?,
                    )
                } else {
                    service.chart_values(&chart).await.map_err(e)?
                };
                if values.len() > MAX_VALUES {
                    return Err("Values exceed 1 MiB.".into());
                }
                let (values, mask) = if upgrade {
                    let mask = Arc::new(MaskedUpgrade::new(values));
                    (mask.display().to_owned(), Some(mask))
                } else {
                    (values, None)
                };
                Ok(Pulled::Chart(chart, metadata, values, mask))
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(i) = s.install.as_mut().filter(|i| i.step == ticket) else {
                        return;
                    };
                    i.view.busy.clear();
                    match result {
                        Ok(Pulled::Refused(error)) => {
                            i.view.message = error;
                            i.view.sign_in_offer = offer.unwrap_or_default();
                            i.refused = pulled;
                        }
                        Ok(Pulled::Chart(chart, metadata, values, mask)) => {
                            let field = |key: &str| -> String {
                                text(&metadata[key]).chars().take(128).collect()
                            };
                            i.view.chart_name = field("name");
                            i.view.chart_version = field("version");
                            i.view.app_version = field("appVersion");
                            i.view.digest = chart.sha256.chars().take(12).collect();
                            i.chart = Some(chart);
                            wipe(&mut i.values);
                            i.values = values;
                            i.upgrade_mask = mask;
                            i.view.values_revealed = false;
                            i.values_generation += 1;
                            i.view.values_error.clear();
                            if !i.view.upgrade && i.view.release.is_empty() {
                                let name = i.view.chart_name.clone();
                                if validate_release("default", &name).is_ok() {
                                    i.view.release = name;
                                }
                            }
                            validate_target(&mut i.view);
                            i.view.step = "values".into();
                        }
                        Err(error) => i.view.message = error,
                    }
                });
            },
        );
    }

    /// The server dry run of the install or upgrade.
    fn review_install(self) {
        let Some((service, chart, values, mask, upgrade, target, ticket)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let service = s.service.clone()?;
            let i = s.install.as_mut()?;
            if !i.view.busy.is_empty()
                || i.view.step != "values"
                || !i.view.values_error.is_empty()
                || validate_release(&i.view.namespace, &i.view.release).is_err()
            {
                return None;
            }
            let chart = i.chart.clone()?;
            let values = i.values.clone();
            let mask = i.upgrade_mask.clone();
            let upgrade = i.view.upgrade;
            i.step = ticket;
            i.view.busy = "preparing".into();
            i.view.message.clear();
            Some((
                service,
                chart,
                values,
                mask,
                upgrade,
                (i.view.namespace.clone(), i.view.release.clone()),
                ticket,
            ))
        }) else {
            return;
        };
        self.run(
            async move {
                let values = match mask {
                    Some(mask) => mask.restore(values)?,
                    None => values,
                };
                let operation = if upgrade {
                    HelmOperation::Upgrade { chart, values }
                } else {
                    HelmOperation::Install { chart, values }
                };
                service
                    .prepare(&target.0, &target.1, operation)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(i) = s.install.as_mut().filter(|i| i.step == ticket) else {
                        return;
                    };
                    i.view.busy.clear();
                    match result {
                        Ok(preview) => {
                            i.view.kinds = manifest_kinds(&preview.review);
                            i.view.admitted_resources =
                                !preview.prior_review.is_empty() || !preview.review.is_empty();
                            (i.view.notes, i.view.notes_page, i.view.notes_pages) =
                                notes_page(&preview.notes, 0);
                            i.preview = Some(preview);
                            i.view.step = "review".into();
                        }
                        Err(error) => i.view.message = error,
                    }
                });
            },
        );
    }

    /// Submits the reviewed install or upgrade once; a failure is never retried.
    fn submit_install(self) {
        let Some((preview, target, ticket)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let i = s.install.as_mut()?;
            if !i.view.busy.is_empty() || i.view.step != "review" {
                return None;
            }
            // Taken: a failed submit cannot be pressed again.
            let preview = i.preview.take()?;
            i.step = ticket;
            i.view.busy = "applying".into();
            i.view.message.clear();
            Some((
                preview,
                (i.view.namespace.clone(), i.view.release.clone()),
                ticket,
            ))
        }) else {
            return;
        };
        self.run(
            async move { preview.apply().await.map_err(|e| e.to_string()) },
            move |c, result| {
                let done = c.data.with(|s| {
                    let Some(i) = s.install.as_mut().filter(|i| i.step == ticket) else {
                        return false;
                    };
                    match result {
                        Ok(_) => {
                            s.install = None;
                            s.selected = Some(target);
                            s.section = "overview".into();
                            s.status = None;
                            s.history.clear();
                            s.clear_release_documents();
                            s.change = None;
                            // A list already running predates the release.
                            s.refreshing = false;
                            true
                        }
                        Err(error) => {
                            i.view.busy.clear();
                            i.view.message = format!(
                                "{error} It was not resubmitted; check the release's History."
                            );
                            false
                        }
                    }
                });
                if done {
                    c.refresh();
                }
            },
        );
    }

    fn toggle_upgrade_values(self) {
        let Some((ticket, values, mask)) = self.data.with(|s| {
            let ticket = Self::ticket(s);
            let i = s.install.as_mut()?;
            if !i.view.upgrade || i.view.step != "values" || !i.view.busy.is_empty() {
                return None;
            }
            i.step = ticket;
            i.view.busy = "updating values".into();
            Some((ticket, i.values.clone(), i.upgrade_mask.clone()))
        }) else {
            return;
        };
        self.run(
            async move {
                if let Some(mask) = mask {
                    Ok((mask.restore(values)?, None))
                } else {
                    let mask = Arc::new(MaskedUpgrade::new(values));
                    Ok((mask.display().to_owned(), Some(mask)))
                }
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(i) = s.install.as_mut().filter(|i| i.step == ticket) else {
                        return;
                    };
                    i.view.busy.clear();
                    match result {
                        Ok((text, mask)) => {
                            wipe(&mut i.values);
                            i.values = text;
                            i.view.values_revealed = mask.is_none();
                            i.upgrade_mask = mask;
                            i.values_generation += 1;
                            i.view.values_error.clear();
                            i.view.message.clear();
                        }
                        Err(error) => i.view.message = error,
                    }
                })
            },
        );
    }
    fn values_generation(self) -> u64 {
        self.revision.get();
        self.data
            .with(|s| s.install.as_ref().map_or(0, |i| i.values_generation))
    }
    fn values_text(self) -> String {
        self.revision.get();
        self.data.with(|s| {
            s.install
                .as_ref()
                .map_or(String::new(), |i| i.values.clone())
        })
    }
    fn values_locked(self) -> bool {
        self.revision.get();
        self.data.with(|s| {
            s.install.as_ref().is_none_or(|i| {
                i.view.step != "values"
                    || !i.view.busy.is_empty()
                    || i.upgrade_mask.as_ref().is_some_and(|m| !m.editable())
            })
        })
    }
    /// Keeps the edited values natively; more than 1 MiB is refused.
    fn values_changed(self, generation: u64, text: String) {
        let changed = self.data.with(|s| {
            let Some(i) = s.install.as_mut() else {
                return false;
            };
            if i.values_generation != generation
                || i.upgrade_mask.as_ref().is_some_and(|m| !m.editable())
                || i.view.step != "values"
                || !i.view.busy.is_empty()
            {
                return false;
            }
            let error = if text.len() > MAX_VALUES {
                "Values exceed 1 MiB".to_owned()
            } else {
                wipe(&mut i.values);
                i.values = text;
                String::new()
            };
            let changed = i.view.values_error != error;
            i.view.values_error = error;
            changed
        });
        if changed {
            self.changed();
        }
    }
}

/// Helm releases for the shown connection and scope.
#[derive(Clone, Debug, PartialEq, Props)]
pub struct HelmHostProps {
    /// Whether the Helm page is shown; Helm starts only then.
    pub active: Prop<bool>,
    /// Ordered, bounded presentation intent.
    pub command: Prop<Option<HelmCommand>>,
    /// The page's presentation, which can draw `HelmDocument`.
    pub children: Prop<Children>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum HelmHostEvent {
    /// Rows, facts and status; values and manifests stay native.
    Change(HelmView),
}

/// Owns the Helm service for the accepted connection and the open release.
#[component]
pub fn HelmHost(props: HelmHostProps, cx: Scope<HelmHostEvent>) -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("Helm belongs in Workspace");
    let controller = Controller::new(c.kube_service.with(|s| s.edit_runtime()));
    provide_context(controller);
    effect(move || {
        c.kube_view.get();
        let active = props.active.get();
        let connection = if c.live_mode.get() {
            c.kube_service.with(|s| s.accepted_connection())
        } else {
            None
        };
        let namespace = c
            .spaces
            .with(|spaces| (spaces.len() == 1).then(|| spaces[0].to_string()));
        let name = if connection.is_some() {
            crate::connections::active_name(c)
        } else {
            String::new()
        };
        untracked(|| controller.accept(connection, name, namespace, active));
    });
    let last = stored(None::<u32>);
    effect(move || {
        let Some(command) = props.command.get() else {
            return;
        };
        if last.get() == Some(command.sequence)
            || command.namespace.as_ref().is_some_and(|n| n.len() > 63)
            || command.name.as_ref().is_some_and(|n| n.len() > 53)
            || command.value.as_ref().is_some_and(|v| v.len() > 64)
            || command.text.as_ref().is_some_and(|v| v.len() > 2048)
        {
            return;
        }
        last.replace(Some(command.sequence));
        untracked(|| controller.dispatch(command));
    });
    effect(move || {
        let view = controller.view();
        #[cfg(test)]
        if let Some(probe) = VIEW_PROBE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            probe(&view);
        }
        cx.emit(HelmHostEvent::Change(view))
    });
    view().flex_1().min_w(px(0.)).child(props.children.get())
}
/// Tests see every view the bridge carries to TSX.
#[cfg(test)]
pub(crate) type ViewProbe = Box<dyn Fn(&HelmView) + Send>;
#[cfg(test)]
pub(crate) static VIEW_PROBE: std::sync::Mutex<Option<ViewProbe>> = std::sync::Mutex::new(None);

#[derive(Clone, Debug, PartialEq, Props)]
pub struct HelmRegistryPasswordProps {
    /// Disabled while signing in.
    pub disabled: Prop<bool>,
}
/// The registry password in a masked native field. Its text stays in Rust and
/// goes only to Helm's standard input.
#[component]
pub fn HelmRegistryPassword(props: HelmRegistryPasswordProps) -> impl IntoElement {
    let controller = use_context::<Controller>().expect("HelmRegistryPassword belongs in HelmHost");
    let field = element_ref();
    let disabled = props.disabled;
    // The field keeps its own text (no value bound, so no copy per render);
    // taking the password makes a new, empty field (a new key, so the old
    // native view is not reused).
    view()
        .h(px(32.))
        .min_w(px(0.))
        .child(dynamic(move || {
            let cleared = controller.cleared.get();
            nsh_core::element::input()
                .key(format!("password-{cleared}"))
                .element_ref(&field)
                .app_class(crate::presentation::field_class)
                .label(|| SharedString::from("Password"))
                .masked(true)
                .disabled(disabled)
                .h(px(32.))
                .min_w(px(0.))
                .on_change(move |value: &str| controller.password_changed(value))
                .on_submit(move |_: &str| {
                    controller.dispatch(HelmCommand {
                        action: HelmAction::SignInRegistry,
                        ..Default::default()
                    })
                })
        }))
        .child(crate::input_focus::dismiss_outside(field))
}

/// The open release's values or manifest in a native read-only document.
#[component]
pub fn HelmDocument() -> impl IntoElement {
    let controller = use_context::<Controller>().expect("HelmDocument belongs in HelmHost");
    crate::editing::yaml_view(
        move || controller.document(),
        "Helm release document",
        || 320.,
        || false,
    )
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct HelmReviewDiffProps {
    /// Read the rollback or uninstall review in the inspector.
    pub lifecycle: Prop<bool>,
}
/// The previous release and the reviewed render, including hooks. Keep both
/// bounded documents in Rust, outside the reactive TSX model.
#[component]
pub fn HelmReviewDiff(props: HelmReviewDiffProps) -> impl IntoElement {
    let c = use_context::<Controller>().expect("HelmReviewDiff belongs in HelmHost");
    let lifecycle = props.lifecycle;
    let document = move |old: bool| {
        c.revision.get();
        c.data.with(|s| {
            let preview = if lifecycle.get() {
                s.change.as_ref()?.preview.as_ref()
            } else {
                s.install.as_ref()?.preview.as_ref()
            };
            preview.map(|p| {
                SharedString::from(if old {
                    p.prior_review.clone()
                } else {
                    p.review.clone()
                })
            })
        })
    };
    view().label("Helm manifest changes").child(
        nsh_base::diff_view()
            .h(px(250.))
            .old_value(move || document(true))
            .new_value(move || document(false))
            .language(|| Some(SharedString::from("yaml")))
            .indicators(nsh_base::DiffIndicators::Classic)
            .context_lines(3)
            .line_numbers(true),
    )
}

/// The install or upgrade values in the native editor; they never enter QuickJS.
#[component]
pub fn HelmValues() -> impl IntoElement {
    let controller = use_context::<Controller>().expect("HelmValues belongs in HelmHost");
    let generation = computed(move || controller.values_generation());
    view().flex_1().min_h(px(0.)).child(dynamic(move || {
        let generation = generation.get();
        nsh_base::editor()
            .flex_1()
            .min_h(px(200.))
            .value(move || Some(SharedString::from(controller.values_text())))
            .language("yaml")
            .read_only(move || controller.values_locked())
            .line_numbers(true)
            .font_size(Points(12.))
            .line_height(Points(19.))
            .accessibility_label("Helm values")
            .on_change(move |value: &SharedString| {
                controller.values_changed(generation, value.to_string())
            })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_notes_are_complete_across_unicode_page_boundaries() {
        let head = "界".repeat(MAX_NOTES);
        let notes = format!("{head}完成");
        assert_eq!(notes_page(&notes, 0), (head, 0, 2));
        assert_eq!(notes_page(&notes, 1), ("完成".into(), 1, 2));
        assert_eq!(notes_page(&notes, usize::MAX), ("完成".into(), 1, 2));
        assert_eq!(notes_page("", 0), (String::new(), 0, 0));
    }
    #[test]
    fn registry_hosts_come_from_oci_references_and_passwords_never_stay() {
        assert_eq!(
            registry_of("oci://Registry.Test:5000/charts/web").as_deref(),
            Some("registry.test:5000")
        );
        assert_eq!(registry_of("oci://ghcr.io/o/c").as_deref(), Some("ghcr.io"));
        assert_eq!(registry_of("https://charts.test/web"), None);
        assert_eq!(registry_of("oci://bad host/web"), None);
        assert_eq!(
            without("401 (tried hunter2, hunter2)", "hunter2"),
            "401 (tried •••••, •••••)"
        );
        assert_eq!(without("401", ""), "401");
        let mut text = String::from("hunter2");
        wipe(&mut text);
        assert!(text.is_empty());
    }

    #[test]
    fn secret_looking_values_are_masked_including_block_scalars() {
        let values = "image:\n  tag: 1.2.3\nauth:\n  password: hunter2\n  apiKey: \"abc\"\n  tls.key: |\n    -----BEGIN-----\n    data\n  user: admin\nkeys: []\nmonkey: banana\n";
        let masked = mask_values(values);
        assert!(masked.contains("tag: 1.2.3"));
        assert!(masked.contains("password: •••••"));
        assert!(masked.contains("apiKey: •••••"));
        assert!(masked.contains("tls.key: •••••"));
        assert!(
            !masked.contains("hunter2") && !masked.contains("BEGIN") && !masked.contains("data\n")
        );
        assert!(masked.contains("user: admin"));
        assert!(!mask_values("credentials: [invalid").contains("invalid"));
    }

    #[test]
    fn search_rows_group_by_chart_and_are_bounded() {
        let mut rows = vec![
            json!({"name":"a/web","version":"1.3.0","app_version":"1.3","description":"Web\nmore"}),
            json!({"name":"a/web","version":"1.2.0","app_version":"1.2"}),
        ];
        rows.extend((0..250).map(|i| json!({"name":format!("b/c{i}"),"version":"1.0.0"})));
        let (charts, versions, truncated) = chart_rows(&Value::Array(rows));
        assert_eq!(charts.len(), MAX_CHARTS);
        assert!(truncated);
        assert_eq!(charts[0].description, "Web");
        assert_eq!(versions["a/web"], ["1.3.0", "1.2.0"]);
    }

    #[test]
    fn release_chart_names_and_user_values() {
        assert_eq!(chart_name_of("web-1.2.0"), "web");
        assert_eq!(
            chart_name_of("kube-state-metrics-5.1.0-rc.1"),
            "kube-state-metrics"
        );
        assert_eq!(chart_name_of("plain"), "plain");
        assert_eq!(
            user_values("USER-SUPPLIED VALUES:\nreplicas: 2\n".into()),
            "replicas: 2\n"
        );
        assert_eq!(user_values("USER-SUPPLIED VALUES:\nnull\n".into()), "");
    }

    #[test]
    fn manifest_kinds_are_counted_by_kind() {
        let manifest =
            "---\nkind: Deployment\n---\nkind: Service\n---\nkind: Deployment\n  kind: nested\n";
        assert_eq!(manifest_kinds(manifest), "2 Deployments, 1 Service");
    }
}
