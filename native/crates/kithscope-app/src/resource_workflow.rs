//! Generic resource workflows. Accepted transports and complete documents stay in Rust.
use kithscope_kube::columns::custom::Printer;
use kithscope_kube::{Connection, backend as service, dynamic as api, operations as op};
use nsh_core::prelude::*;
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, sync::Arc};

const PAGE_ROWS: usize = 128;
const MAX_PAGES: usize = 12;
const MAX_DOCUMENT: usize = 4 * 1024 * 1024;
const MAX_EDIT: usize = 1024 * 1024;
const DOCUMENT_PAGE: usize = 32 * 1024;
const OVERVIEW_METRICS_OWNER: u32 = u32::MAX - 10;
const DISCOVERY_OWNER: u32 = u32::MAX - 1;
/// Opening an object Needs attention names.
const ATTENTION_OWNER: u32 = u32::MAX - 5;
/// Opening a resource a native inspector names.
const REFERENCE_OWNER: u32 = u32::MAX - 8;
/// An inspector's delayed follow read (`FOLLOW_SPACING`).
const FOLLOW_OWNER: u32 = u32::MAX - 9;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
pub enum ResourceWorkflowAction {
    #[default]
    RefreshCatalogue,
    ShowCatalogue,
    CataloguePage,
    SearchCatalogue,
    SelectType,
    SetNamespaces,
    SetSearch,
    SetSort,
    SortNodes,
    RowPage,
    SelectRow,
    OpenSelected,
    ShowList,
    CloseInspector,
    SelectPage,
    ClosePage,
    RefreshPage,
    SelectSection,
    OpenRelated,
    /// Opens a resource an Overview field names (`id`: its `DetailField::link`).
    OpenLink,
    /// Opens the object an Events card names (`id`: its `EventCardView::id`).
    OpenEvent,
    RevealValues,
    RevealDataKey,
    HideDataKey,
    SelectSchemaVersion,
    BrowseInstances,
    SetFormat,
    DocumentPage,
    BeginEdit,
    ReviewEdit,
    ApplyEdit,
    ObserveEdit,
    ReloadEdit,
    DiscardEdit,
    HideEdit,
    CloseEdit,
    BackToDraft,
    /// Re-reads this connection's Recent (Go to opening).
    ListRecent,
    /// Opens a Recent resource (`value`: its UID) in a tab.
    OpenRecent,
    /// A create draft for a type (`id`, else blank) in `namespaces[0]`.
    NewResource,
    /// Starts a reviewed operation (`value`: its menu label) on the shown resource.
    Operate,
    /// Overview is shown (`enabled`): watch Nodes and Deployments for its
    /// cards, and stop when it is not.
    WatchOverview,
    /// Opens an object Needs attention names (`value`: its UID) in a tab.
    OpenAttention,
    PageAttention,
}
/// A list kept live after it was left: its subscription, generation and rows.
struct Parked {
    key: String,
    resource: api::ResourceType,
    generation: u64,
    subscription: api::ResourceSubscription,
    rows: Arc<RowPage>,
    row_offset: usize,
}
/// Lists larger than this are not kept live once left.
const PARK_LIMIT: usize = 20_000;
/// Overview's Nodes and Deployments counts in all permitted namespaces.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ClusterSummaryView {
    /// Loading, Ready, Stale, Failed or the connection's own state.
    pub state: String,
    pub deployments: Option<u32>,
    pub deployments_available: Option<u32>,
    pub nodes: Option<u32>,
    pub nodes_ready: Option<u32>,
    pub nodes_cordoned: Option<u32>,
    pub node_usage: Vec<crate::node_usage::NodePreview>,
    pub node_message: String,
    pub node_sort: String,
    pub node_descending: bool,
}
/// A sidebar kind's size, counted in the background (`limit=1` plus the
/// server's remaining-item count).
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct TypeCountView {
    pub id: u32,
    pub total: u32,
    /// Unix milliseconds of the count.
    pub seen_at: f64,
}
/// The built-in kinds the sidebar lists (Pods and Deployments are counted by
/// their own live lists).
const SIDEBAR_KINDS: &[(&str, &str)] = &[
    ("", "Node"),
    ("", "Namespace"),
    ("", "Event"),
    ("scheduling.k8s.io", "PriorityClass"),
    ("node.k8s.io", "RuntimeClass"),
    ("apiregistration.k8s.io", "APIService"),
    ("certificates.k8s.io", "CertificateSigningRequest"),
    (
        "admissionregistration.k8s.io",
        "MutatingWebhookConfiguration",
    ),
    (
        "admissionregistration.k8s.io",
        "ValidatingWebhookConfiguration",
    ),
    ("admissionregistration.k8s.io", "ValidatingAdmissionPolicy"),
    (
        "admissionregistration.k8s.io",
        "ValidatingAdmissionPolicyBinding",
    ),
    ("apps", "ReplicaSet"),
    ("apps", "StatefulSet"),
    ("apps", "DaemonSet"),
    ("batch", "Job"),
    ("batch", "CronJob"),
    ("", "Service"),
    ("networking.k8s.io", "Ingress"),
    ("discovery.k8s.io", "EndpointSlice"),
    ("networking.k8s.io", "NetworkPolicy"),
    ("networking.k8s.io", "IngressClass"),
    ("", "ConfigMap"),
    ("", "Secret"),
    ("autoscaling", "HorizontalPodAutoscaler"),
    ("policy", "PodDisruptionBudget"),
    ("", "ResourceQuota"),
    ("", "LimitRange"),
    ("", "PersistentVolumeClaim"),
    ("", "PersistentVolume"),
    ("storage.k8s.io", "StorageClass"),
    ("", "ServiceAccount"),
    ("rbac.authorization.k8s.io", "Role"),
    ("rbac.authorization.k8s.io", "RoleBinding"),
    ("rbac.authorization.k8s.io", "ClusterRole"),
    ("rbac.authorization.k8s.io", "ClusterRoleBinding"),
    ("apiextensions.k8s.io", "CustomResourceDefinition"),
];
/// Groups the sidebar lists under its built-in sections; any other group is a
/// custom resource.
fn built_in_group(group: &str) -> bool {
    matches!(
        group,
        "" | "apps"
            | "batch"
            | "networking.k8s.io"
            | "discovery.k8s.io"
            | "rbac.authorization.k8s.io"
            | "storage.k8s.io"
            | "autoscaling"
            | "policy"
            | "events.k8s.io"
            | "scheduling.k8s.io"
            | "node.k8s.io"
            | "apiextensions.k8s.io"
            | "apiregistration.k8s.io"
            | "certificates.k8s.io"
            | "admissionregistration.k8s.io"
    )
}
/// At most this many custom kinds are counted in the background.
const COUNTED_CUSTOM_KINDS: usize = 64;
/// A recent Warning event, grouped by reason and object.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct WarningView {
    pub uid: String,
    pub reason: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub message: String,
    pub count: u32,
    /// Unix seconds of the latest occurrence.
    pub seen: f64,
    /// How long ago that was (`45s`, `5m`), as lists read it.
    pub ago: String,
}
impl WarningView {
    fn ago_at(&self, now: u64) -> String {
        crate::presentation::age_at(self.seen.max(0.) as u64, now)
    }
}
/// The last hour's Warning events on the browsing cluster, for Overview.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct WarningsView {
    /// Loading, Ready, Stale or Failed; empty when not watched.
    pub state: String,
    pub message: String,
    /// Distinct warnings (reason and object) in the last hour, apart from
    /// those whose object Needs attention names.
    pub total: u32,
    /// Distinct warnings left out because Needs attention names their object.
    pub named: u32,
    pub items: Vec<WarningView>,
}
/// An object besides a Pod that Overview names under Needs attention.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct AttentionView {
    pub uid: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    /// "Not ready", "Not available", "Not progressing", "Replica failure" or
    /// "Cannot scale".
    pub status: String,
    /// The failing condition's message, else the newest matching Warning's
    /// `reason · message`.
    pub detail: String,
}
/// The browsing cluster's Nodes, Deployments and HorizontalPodAutoscalers
/// that need attention in the Overview's scope.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct AttentionListView {
    pub page: u32,
    /// Every such object found, named or not.
    pub total: u32,
    /// The named ones: Nodes, then Deployments, then HorizontalPodAutoscalers.
    pub items: Vec<AttentionView>,
}
/// Objects of one kind needing attention, from Overview's last good read.
#[derive(Clone, Debug)]
struct Named {
    resource: api::ResourceType,
    total: usize,
    /// Sorted by namespace and name within the bounded resource snapshot.
    rows: Vec<AttentionView>,
}

/// Needs attention names at most this many objects besides Pods.
const NAMED_SHOWN: usize = 8;
/// At most this many distinct warnings are kept from one read.
const WARNING_GROUPS: usize = 512;
/// The kinds besides Pods that Needs attention names, in its order.
const ATTENTION_KINDS: [&str; 3] = ["Node", "Deployment", "HorizontalPodAutoscaler"];
/// A recently inspected resource on the current connection.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct RecentResourceView {
    pub uid: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub api_version: String,
    /// Unix seconds when it was last inspected.
    pub seen: f64,
}
/// Ordered presentation intent. Text is a bounded query, never a document body.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ResourceWorkflowCommand {
    pub sequence: u32,
    pub action: ResourceWorkflowAction,
    pub id: Option<u32>,
    pub value: Option<String>,
    pub text: Option<String>,
    pub namespaces: Option<Vec<String>>,
    pub offset: Option<u32>,
    pub enabled: Option<bool>,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ResourceTypeView {
    pub id: u32,
    pub group: String,
    pub version: String,
    pub plural: String,
    pub kind: String,
    pub namespaced: bool,
    pub preferred: bool,
    /// The cluster allows `create` on it.
    pub creatable: bool,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct WorkflowPageView {
    pub id: u32,
    pub title: String,
    pub kind: String,
    pub namespace: String,
    pub uid: String,
    pub origin: String,
    /// The list row's one-line health summary, empty when the resource is not
    /// in the current page of rows.
    pub health_detail: String,
    /// Reviewed operations this resource offers, as menu labels.
    pub actions: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct WorkflowFactView {
    pub name: String,
    pub value: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct WorkflowDataKeyView {
    pub id: u32,
    pub name: String,
    pub source: String,
    pub size: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct WorkflowReferenceView {
    pub summary: String,
    pub id: u32,
    pub role: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub available: bool,
    pub error: String,
}
/// One Events card, as the native inspector draws it: the Event's type in its
/// tone, the object it is about when that is not the inspected one, reason,
/// message and when it was last seen.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct EventCardView {
    /// 1-based position, newest first.
    pub id: u32,
    /// Normal, Warning or Unknown.
    pub kind: String,
    pub warning: bool,
    /// `Pod web-7d9c-x2h8n` for an owned object's Event; empty for the
    /// inspected object's own.
    pub object: String,
    /// The named object can be opened on the inspected resource's connection.
    pub openable: bool,
    /// Why the last open failed (not found, replaced, denied).
    pub error: String,
    pub reason: String,
    pub message: String,
    /// `5m ago · 3 occurrences`, or "Time not reported".
    pub when: String,
}
/// An Events card with what re-formats its time and opens its object.
#[derive(Clone, Debug)]
struct EventCard {
    view: EventCardView,
    seen: Option<u64>,
    count: Option<i32>,
    link: Option<crate::detail_model::DetailLink>,
}
/// What names a resource the shown page opens: an Overview field's 1-based
/// link, or an Events card's id.
#[derive(Clone, Copy)]
enum NamedBy {
    Field(u32),
    Event(u32),
}
/// Cards for `origin`'s merged Events (owned objects' too), in the order read
/// (newest first), formatted at `now`. Messages are bounded as natively.
fn event_cards(objects: &[Value], origin: &str, now: u64) -> Vec<EventCard> {
    objects
        .iter()
        .take(api::MAX_MERGED_EVENTS)
        .enumerate()
        .map(|(index, value)| {
            let text = |key: &str| value[key].as_str().map(str::to_owned);
            let event = serde_json::from_value::<k8s_openapi::api::core::v1::Event>(value.clone())
                .unwrap_or_else(|_| k8s_openapi::api::core::v1::Event {
                    type_: text("type"),
                    reason: text("reason"),
                    message: text("message"),
                    ..Default::default()
                });
            let fact = crate::live::event_fact_about(&event, origin);
            let about = &event.involved_object;
            let link = (!fact.object.is_empty())
                .then(|| crate::detail_model::DetailLink {
                    api_version: about.api_version.clone().unwrap_or_default(),
                    kind: about.kind.clone().unwrap_or_default(),
                    namespace: about.namespace.clone().unwrap_or_default(),
                    name: about.name.clone().unwrap_or_default(),
                    uid: about.uid.clone().unwrap_or_default(),
                    error: String::new(),
                })
                .filter(|l| !l.kind.is_empty() && !l.name.is_empty());
            EventCard {
                view: EventCardView {
                    id: index as u32 + 1,
                    kind: fact.kind,
                    warning: fact.warning,
                    object: fact.object,
                    openable: link.is_some(),
                    error: String::new(),
                    reason: fact.reason,
                    message: fact.message,
                    when: crate::resource_overview::event_when(fact.last_seen, fact.count, now),
                },
                seen: fact.last_seen,
                count: fact.count,
                link,
            }
        })
        .collect()
}
/// The last hour's Warning events, grouped by reason and object, newest first.
fn recent_warnings(snapshot: &api::ResourceSnapshot, now: f64) -> WarningsView {
    let (state, message) = match &snapshot.state {
        api::ResourceState::Loading => ("Loading", String::new()),
        api::ResourceState::Ready | api::ResourceState::Degraded(_) => ("Ready", String::new()),
        api::ResourceState::Stale(e) => ("Stale", e.to_string()),
        api::ResourceState::Failed(e) => ("Failed", e.to_string()),
    };
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    let seen = |o: &Value| {
        [
            &o["lastTimestamp"],
            &o["series"]["lastObservedTime"],
            &o["eventTime"],
            &o["metadata"]["creationTimestamp"],
        ]
        .into_iter()
        .find_map(|v| v.as_str()?.parse::<jiff::Timestamp>().ok())
        .map(|t| t.as_second() as f64)
    };
    let mut groups: BTreeMap<(String, String, String, String, String), WarningView> =
        BTreeMap::new();
    for object in snapshot.objects.iter() {
        if object["type"].as_str() != Some("Warning") {
            continue;
        }
        let Some(at) = seen(object).filter(|at| now - at <= 3600.) else {
            continue;
        };
        let count = object["series"]["count"]
            .as_u64()
            .or_else(|| object["count"].as_u64())
            .unwrap_or(1)
            .min(u32::MAX as u64) as u32;
        let involved = &object["involvedObject"];
        let key = (
            text(&object["reason"]),
            text(&involved["kind"]),
            text(&involved["namespace"]),
            text(&involved["name"]),
            text(&involved["uid"]),
        );
        let entry = groups.entry(key.clone()).or_insert_with(|| WarningView {
            uid: key.4.clone(),
            reason: key.0.chars().take(128).collect(),
            kind: key.1.chars().take(64).collect(),
            namespace: key.2.chars().take(64).collect(),
            name: key.3.chars().take(253).collect(),
            ..Default::default()
        });
        entry.count = entry.count.saturating_add(count);
        if at >= entry.seen {
            entry.seen = at;
            entry.message = text(&object["message"]).chars().take(300).collect();
        }
    }
    let mut items = groups.into_values().collect::<Vec<_>>();
    let total = items.len().min(u32::MAX as usize) as u32;
    items.sort_by(|a, b| b.seen.total_cmp(&a.seen));
    items.truncate(WARNING_GROUPS);
    for item in &mut items {
        item.ago = item.ago_at(now.max(0.) as u64);
    }
    WarningsView {
        state: state.into(),
        message,
        total,
        named: 0,
        items,
    }
}
/// A status condition (`status.conditions`, or autoscaling/v1's annotation).
fn condition(object: &Value, kind: &str) -> Option<Value> {
    let found = |list: &Value| {
        list.as_array()?
            .iter()
            .find(|c| c["type"].as_str() == Some(kind))
            .cloned()
    };
    found(&object["status"]["conditions"]).or_else(|| {
        let text = object["metadata"]["annotations"]["autoscaling.alpha.kubernetes.io/conditions"]
            .as_str()?;
        found(&serde_json::from_str(text).ok()?)
    })
}
/// A condition's message, else its reason, bounded.
fn condition_text(condition: &Value) -> String {
    let text = |v: &Value| v.as_str().unwrap_or("").trim().to_owned();
    let message = text(&condition["message"]);
    let text = if message.is_empty() {
        text(&condition["reason"])
    } else {
        message
    };
    text.chars().take(300).collect()
}
/// Why an object of a kind Needs attention names is failing now, if it is:
/// a short status and the failing condition's message.
fn attention_of(kind: &str, object: &Value) -> Option<(&'static str, String)> {
    let with = |status: &str, value: &str| {
        condition(object, status).filter(|c| c["status"].as_str() == Some(value))
    };
    match kind {
        "Node" => {
            let ready = condition(object, "Ready");
            (ready.as_ref().and_then(|c| c["status"].as_str()) != Some("True")).then(|| {
                (
                    "Not ready",
                    ready.as_ref().map_or_else(String::new, condition_text),
                )
            })
        }
        "Deployment" => {
            let desired = object["spec"]["replicas"].as_u64().unwrap_or(1);
            let available = object["status"]["availableReplicas"].as_u64().unwrap_or(0);
            let failure = with("ReplicaFailure", "True");
            let stalled = with("Progressing", "False");
            let status = if available < desired {
                "Not available"
            } else if failure.is_some() {
                "Replica failure"
            } else if stalled.is_some() {
                "Not progressing"
            } else {
                return None;
            };
            let detail = failure
                .or(stalled)
                .or_else(|| with("Available", "False"))
                .map_or_else(String::new, |c| condition_text(&c));
            Some((status, detail))
        }
        "HorizontalPodAutoscaler" => with("AbleToScale", "False")
            .or_else(|| with("ScalingActive", "False"))
            .map(|c| ("Cannot scale", condition_text(&c))),
        _ => None,
    }
}
/// The objects of one list that need attention in the Overview's scope;
/// `None` until the list has been read, so a failed read keeps the last answer.
fn needs_attention(
    snapshot: &api::ResourceSnapshot,
    resource: &api::ResourceType,
    namespaces: &[String],
) -> Option<Named> {
    if !matches!(
        snapshot.state,
        api::ResourceState::Ready | api::ResourceState::Degraded(_)
    ) {
        return None;
    }
    let text = |v: &Value, n: usize| v.as_str().unwrap_or("").chars().take(n).collect::<String>();
    let mut rows = Vec::new();
    let mut total = 0;
    for object in snapshot.objects.iter() {
        let namespace = text(&object["metadata"]["namespace"], 253);
        if resource.namespaced && !namespaces.is_empty() && !namespaces.contains(&namespace) {
            continue;
        }
        let Some((status, detail)) = attention_of(&resource.kind, object) else {
            continue;
        };
        total += 1;
        rows.push(AttentionView {
            uid: text(&object["metadata"]["uid"], 128),
            kind: resource.kind.clone(),
            name: text(&object["metadata"]["name"], 253),
            namespace,
            status: status.into(),
            detail,
        });
    }
    rows.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));

    Some(Named {
        resource: resource.clone(),
        total,
        rows,
    })
}
/// Joins Overview's answers: Needs attention names its objects (a missing
/// message comes from the object's newest warning) and Recent warnings keeps
/// only the warnings about objects it does not name.
fn settle_overview(s: &mut State) {
    let lists = || ATTENTION_KINDS.iter().filter_map(|kind| s.named.get(*kind));
    let total: usize = lists().map(|list| list.total).sum();
    let page = (s.attention.page as usize).min(total.saturating_sub(1) / NAMED_SHOWN);
    let mut items: Vec<_> = lists()
        .flat_map(|list| &list.rows)
        .skip(page * NAMED_SHOWN)
        .take(NAMED_SHOWN)
        .cloned()
        .collect();
    for item in &mut items {
        if item.detail.is_empty()
            && let Some(w) = s
                .warning_groups
                .iter()
                .find(|w| !item.uid.is_empty() && w.uid == item.uid)
        {
            item.detail = format!("{} · {}", w.reason, w.message);
        }
    }
    let named_uids: std::collections::HashSet<&str> = lists()
        .flat_map(|list| list.rows.iter().map(|item| item.uid.as_str()))
        .chain(s.named_pods.iter().map(String::as_str))
        .filter(|uid| !uid.is_empty())
        .collect();
    let named = |w: &WarningView| named_uids.contains(w.uid.as_str());
    let left_out = s.warning_groups.iter().filter(|w| named(w)).count() as u32;
    s.warnings.total = s.warning_total.saturating_sub(left_out);
    s.warnings.named = left_out;
    s.warnings.items = s
        .warning_groups
        .iter()
        .filter(|w| !named(w))
        .take(5)
        .cloned()
        .collect();
    s.attention = AttentionListView {
        page: page as u32,
        total: total.min(u32::MAX as usize) as u32,
        items,
    };
}
/// The type an Overview card lists: the discovered `v1` one, or the
/// built-in apps/v1 Deployment or v1 Node when discovery did not report it
/// (a group whose discovery failed). The Deployments page lists them
/// without discovery too; a card must answer or fail, never wait. Pure;
/// tested below.
fn overview_type(
    catalogue: &[(u32, api::ResourceType)],
    group: &str,
    kind: &str,
) -> api::ResourceType {
    catalogue
        .iter()
        .map(|(_, r)| r)
        .find(|r| r.group == group && r.kind == kind && r.version == "v1")
        .cloned()
        .unwrap_or_else(|| api::ResourceType {
            group: group.into(),
            version: "v1".into(),
            plural: format!("{}s", kind.to_lowercase()),
            kind: kind.into(),
            namespaced: kind != "Node",
            verbs: ["get", "list", "watch"].map(String::from).into(),
            subresources: Default::default(),
        })
}
/// A Nodes or Deployments list counted for an Overview card.
struct HealthCount {
    state: &'static str,
    total: Option<u32>,
    healthy: u32,
    cordoned: u32,
}
impl HealthCount {
    fn apply(self, view: &mut ClusterSummaryView, kind: &str) {
        // A stale or failed list keeps its last counts.
        if let Some(total) = self.total {
            match kind {
                "Node" => {
                    view.nodes = Some(total);
                    view.nodes_ready = Some(self.healthy);
                    view.nodes_cordoned = Some(self.cordoned);
                }
                _ => {
                    view.deployments = Some(total);
                    view.deployments_available = Some(self.healthy);
                }
            }
        }
        if view.state == "Loading" || self.state != "Ready" {
            view.state = self.state.into();
        }
    }
}
fn count_health(snapshot: &api::ResourceSnapshot, resource: &api::ResourceType) -> HealthCount {
    let state = match &snapshot.state {
        api::ResourceState::Loading => "Loading",
        api::ResourceState::Ready | api::ResourceState::Degraded(_) => "Ready",
        api::ResourceState::Stale(_) => "Stale",
        api::ResourceState::Failed(_) => "Failed",
    };
    let mut count = HealthCount {
        state,
        total: None,
        healthy: 0,
        cordoned: 0,
    };
    if state == "Loading" || (state == "Failed" && snapshot.objects.is_empty()) {
        return count;
    }
    for object in snapshot.objects.iter() {
        if object["spec"]["unschedulable"] == serde_json::Value::Bool(true) {
            count.cordoned += 1;
        }
        if let Ok(row) = service::resource_row(&snapshot.stamp, resource, object)
            && matches!(
                row.health,
                service::Health::Healthy | service::Health::Completed
            )
        {
            count.healthy += 1;
        }
    }
    count.total = Some(snapshot.objects.len() as u32);
    count
}
/// An index belongs to one snapshot, sort choice and (for usage) metric
/// reading. A sort never starts a Kubernetes request or copies whole objects.
struct PageOrder {
    key: String,
    descending: bool,
    cached: Option<Arc<[usize]>>,
    metrics: Option<Arc<ListMetrics>>,
}
impl PageOrder {
    fn resolve(
        self,
        snapshot: &api::ResourceSnapshot,
        resource: &api::ResourceType,
    ) -> Option<Arc<[usize]>> {
        if self.key.is_empty() {
            return None;
        }
        if let Some(order) = self.cached {
            return Some(order);
        }
        let memory = self.key == "memory";
        Some(
            service::resource_order(snapshot, &self.key, self.descending, |object| {
                let used = self.metrics.as_ref()?.usage_for(resource, object)?;
                if memory { used.1 } else { used.0 }
            })
            .into(),
        )
    }
}
/// One page of a list snapshot as rows, formatted at `now`.
struct Projected {
    page: service::ResourcePage,
    order: Option<Arc<[usize]>>,
    printer: Option<Arc<Printer>>,
    now: u64,
    /// When its first relative text (Age included) next reads differently.
    due: Option<u64>,
}
fn project_page(
    snapshot: &api::ResourceSnapshot,
    resource: &api::ResourceType,
    offset: usize,
    printer: Option<Arc<Printer>>,
    now: u64,
    order: PageOrder,
) -> Result<Projected, kithscope_kube::Error> {
    let order = order.resolve(snapshot, resource);
    let offset = offset.min(snapshot.objects.len().saturating_sub(1));
    let (page, due) = kithscope_kube::columns::relative::at(now as i64, || {
        let mut page = service::resource_page_ordered(
            snapshot,
            resource,
            offset,
            PAGE_ROWS,
            order.as_deref(),
        )?;
        if let Some(printer) = &printer {
            for (i, row) in page.rows.iter_mut().enumerate() {
                let at = page.offset + i;
                let object = &snapshot.objects[order.as_ref().map_or(at, |p| p[at])];
                row.cells = printer.cells(object);
                row.tones.clear();
            }
        }
        Ok::<_, kithscope_kube::Error>(page)
    });
    let page = page?;
    let ages = page
        .rows
        .iter()
        .filter_map(|r| r.created)
        .map(|t| kithscope_kube::columns::relative::due(t, now as i64));
    let due = ages.chain(due).min().map(|t| t.max(0) as u64);
    Ok(Projected {
        page,
        order,
        printer,
        now,
        due,
    })
}
fn list_trust(state: &str, rows: usize, confirmed_at: Option<u64>) -> String {
    if !matches!(state, "Stale" | "Degraded" | "Failed") {
        return String::new();
    }
    if rows == 0 {
        return "No rows could be loaded.".into();
    }
    match confirmed_at {
        Some(at) => {
            let seconds = crate::worker::now().saturating_sub(at);
            let ago = if seconds < 60 {
                "less than a minute".to_owned()
            } else if seconds < 3600 {
                format!("{} min", seconds / 60)
            } else {
                format!("{} h", seconds / 3600)
            };
            format!("Showing the last complete list, confirmed {ago} ago. It may be out of date.")
        }
        None => "Rows may be incomplete or out of date.".into(),
    }
}

/// Search all discovered descriptors without changing the sidebar's current page.
fn catalogue_matches(resource: &api::ResourceType, query: &str) -> bool {
    query.to_lowercase().split_whitespace().all(|word| {
        [
            &resource.kind,
            &resource.plural,
            &resource.group,
            &resource.version,
        ]
        .iter()
        .any(|value| value.to_lowercase().contains(word))
    })
}

// Routine navigation uses one Event API. All resource types retains every served
// version for explicit inspection, including custom kinds named Event.
fn canonical_event_type(catalogue: &[(u32, api::ResourceType)]) -> Option<u32> {
    [
        ("events.k8s.io", "v1"),
        ("", "v1"),
        ("events.k8s.io", "v1beta1"),
    ]
    .into_iter()
    .find_map(|(group, version)| {
        catalogue
            .iter()
            .find(|(_, r)| r.kind == "Event" && r.group == group && r.version == version)
            .map(|(id, _)| *id)
    })
}

/// Small projection only. Native widgets read rows, documents and drafts in Rust.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ResourceWorkflowView {
    pub connection: String,
    pub state: String,
    pub message: String,
    /// How far to trust the rows shown beside a failed or stale list.
    pub list_trust: String,
    pub catalogue: Vec<ResourceTypeView>,
    /// Accepted built-in descriptors, independent of the paged type browser.
    pub navigation_types: Vec<ResourceTypeView>,
    pub catalogue_offset: u32,
    pub catalogue_search: String,
    /// Scope of the type browser, independent of the workspace namespace.
    pub catalogue_scope: String,
    pub results_offset: u32,
    pub catalogue_results: Vec<ResourceTypeView>,
    pub catalogue_matches: u32,
    pub catalogue_total: u32,
    /// Changes when discovery invalidates resource-type IDs.
    pub catalogue_generation: u64,
    pub canonical_event_type: Option<u32>,
    pub selected_type: Option<u32>,
    pub selected_resource: Option<ResourceTypeView>,
    pub namespaces: Vec<String>,
    pub search: String,
    pub sort: String,
    pub descending: bool,
    pub row_total: u32,
    /// The selected kind's background count while its first list loads, when
    /// counted in this scope: the header keeps a known number meanwhile.
    pub known_total: Option<u32>,
    pub row_offset: u32,
    /// A first load with no rows to show yet.
    pub loading: bool,
    /// Rows are shown (kept or cached) while a newer list is still arriving.
    pub refreshing: bool,
    pub selected_row: Option<u32>,
    pub inspector: bool,
    /// Native preview geometry used to keep notices outside its overlay.
    pub inspector_width: f32,
    pub pages: Vec<WorkflowPageView>,
    pub active_page: Option<u32>,
    pub resource: Option<WorkflowPageView>,
    pub draft_target: Option<WorkflowPageView>,
    pub section: String,
    pub facts: Vec<WorkflowFactView>,
    pub detail: crate::detail_model::DetailModel,
    pub references: Vec<WorkflowReferenceView>,
    /// An Argo CD Application's or Flux object's managed resources.
    pub managed: Vec<WorkflowReferenceView>,
    /// How many it reports, when more than are listed.
    pub managed_total: u32,
    pub section_state: String,
    pub section_message: String,
    /// The Data tab's keys come from the document: why its last read failed,
    /// when the keys shown are from before.
    pub document_failure: String,
    /// The Events section's cards while it is shown, newest first.
    pub events: Vec<EventCardView>,
    /// How many Events the shown resource has, once its Events are loaded.
    pub event_count: Option<u32>,
    pub values_hidden: bool,
    pub data_supported: bool,
    pub data_keys: Vec<WorkflowDataKeyView>,
    pub selected_data_key: Option<u32>,
    pub data_key_visible: bool,
    pub schema: crate::detail_model::schema::SchemaModel,
    pub instances_type: Option<u32>,
    pub can_edit: bool,
    pub editing: bool,
    pub review: bool,
    pub busy: bool,
    pub edit_message: String,
    pub edit_state: String,
    /// Local work exists that discarding would lose.
    pub edit_dirty: bool,
    pub observation_required: bool,
    pub review_summary: String,
    pub document_format: String,
    pub document_offset: u32,
    pub document_total: u32,
    pub document_next_offset: Option<u32>,
    /// This connection's recently inspected resources, newest first.
    pub recent: Vec<RecentResourceView>,
    /// The open draft creates a resource rather than editing one.
    pub creating: bool,
    /// For a reviewed create: fields the server's dry run filled in, one per line.
    pub server_defaults: String,
    /// Overview's Nodes and Deployments counts.
    pub summary: ClusterSummaryView,
    pub warnings: WarningsView,
    /// What Needs attention names besides Pods, on the browsing cluster.
    pub attention: AttentionListView,
    /// Counts resources a native inspector opened in a tab; a change shows it.
    pub reveal: u32,
    /// Counts workload logs this browser opened; a change shows their tab.
    pub logs: u32,
}
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub id: u32,
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub health: String,
    pub operation_toggled: bool,
    pub summary: String,
    pub target: Option<api::ResourceTarget>,
    pub allocatable_cpu_milli: Option<u64>,
    pub allocatable_memory_bytes: Option<u64>,
    pub selector: Option<std::collections::BTreeMap<String, String>>,
    /// Per-kind column texts (`kithscope_kube::columns`), empty without a spec.
    pub cells: Vec<String>,
    /// Each cell's tone, beside `cells` (empty when none warns).
    pub tones: Vec<Option<kithscope_kube::columns::CellTone>>,
    /// Unix seconds of creation, for Age.
    pub created: Option<i64>,
    /// The object's resourceVersion, which changes exactly when it does.
    pub version: Option<String>,
}
const ROW_CACHE: usize = 6;

fn row_cache_key(
    resource: &api::ResourceType,
    namespaces: &[String],
    query: &api::ResourceQuery,
) -> String {
    format!("{resource:?}|{namespaces:?}|{query:?}")
}

#[derive(Clone, Debug, Default)]
pub struct RowPage {
    pub revision: u64,
    pub generation: u64,
    /// The immutable subscribed snapshot version, unchanged by page-only projection.
    pub source_revision: u64,
    pub offset: usize,
    pub total: usize,
    pub rows: Vec<Row>,
    /// A custom kind's printer columns, which `rows`' cells fill.
    pub printer: Option<Arc<Printer>>,
    /// Unix seconds Age and the relative cells were formatted at.
    pub now: u64,
    /// When the first of those next reads differently, if any shows.
    pub due: Option<u64>,
}
#[derive(Clone, Debug, Default)]
pub struct DocumentPage {
    pub generation: u64,
    pub text: String,
    pub format: String,
    pub offset: usize,
    pub total: usize,
    pub next_offset: Option<usize>,
}
#[derive(Clone, Debug, Default)]
pub struct ReviewDocument {
    pub before: String,
    pub after: String,
    pub request: String,
    pub summary: String,
}

#[derive(Clone, Default)]
struct Section {
    state: String,
    message: String,
    value: Option<Arc<Value>>,
    yaml: Arc<str>,
    json: Arc<str>,
    request: u32,
    /// Worker-prepared observations for a read-only relationship list.
    facts: Vec<WorkflowFactView>,
    keys: Vec<api::DataKey>,
    selected_key: Option<u32>,
    revealed: bool,
    schema: crate::detail_model::schema::SchemaModel,
    /// A GitOps object's managed resources as its controller reports them,
    /// beyond the listed bound.
    managed_total: usize,
    /// Flux `spec.suspend` from this document; None for other kinds.
    suspended: Option<bool>,
    /// The Events section's cards, newest first.
    events: Vec<EventCard>,
    /// Unix seconds the cards' times were formatted at.
    events_at: u64,
    /// Read before a manual Refresh: still shown, and read again (in place)
    /// the next time it is shown.
    stale: bool,
    /// Its last re-read failed: the values shown are from before, under
    /// `message`; nothing edits from them.
    failed: bool,
}
/// The shortest time between two follow reads of one inspector.
const FOLLOW_SPACING: std::time::Duration = std::time::Duration::from_secs(5);
/// When the open inspector reads its row's newer version.
enum Follow {
    Now(u32),
    Later(u32, std::time::Duration),
}
/// Marks every loaded section of a refreshed page stale and drops the rest, so
/// each is read again when shown while its last values stay on screen.
fn keep_for_refresh(sections: &mut BTreeMap<String, Section>) {
    sections.retain(|_, d| d.state == "Ready" && !d.revealed);
    for d in sections.values_mut() {
        d.stale = true;
    }
}
/// A read failed: a section still showing earlier values keeps them under the
/// reason; one with nothing to show fails.
fn fail_section(sections: &mut BTreeMap<String, Section>, section: String, error: String) {
    match sections.get_mut(&section) {
        Some(d) if d.state == "Ready" => {
            d.message = error;
            d.stale = true;
            d.failed = true;
        }
        _ => {
            sections.insert(
                section,
                Section {
                    state: "Failed".into(),
                    message: error,
                    ..Default::default()
                },
            );
        }
    }
}
/// Whether to read `section`: absent, failed or stale. A stale one keeps its
/// content and takes `request`, so only that read can replace it.
fn claim_read(sections: &mut BTreeMap<String, Section>, section: &str, request: u32) -> bool {
    match sections.get_mut(section) {
        Some(d) if d.state == "Loading" || (d.state == "Ready" && !d.stale) => false,
        Some(d) if d.state == "Ready" => {
            d.stale = false;
            d.request = request;
            true
        }
        _ => {
            sections.insert(
                section.into(),
                Section {
                    state: "Loading".into(),
                    request,
                    ..Default::default()
                },
            );
            true
        }
    }
}
#[derive(Clone)]
struct Reference {
    view: WorkflowReferenceView,
    target: Option<api::ResourceTarget>,
    /// A managed resource: its served type and reported UID, resolved when opened.
    pending: Option<(api::ResourceType, Option<String>)>,
}
#[derive(Clone)]
struct VolatilePage {
    summary: WorkflowPageView,
    connection: Connection,
    resource: api::ResourceType,
    namespace: Option<String>,
    generation: u64,
    sections: BTreeMap<String, Section>,
    facts: Vec<WorkflowFactView>,
    detail: crate::detail_model::DetailModel,
}
#[derive(Clone)]
struct Page {
    id: u32,
    connection: Connection,
    target: api::ResourceTarget,
    discovery: Option<api::DiscoverySnapshot>,
    generation: u64,
    sections: BTreeMap<String, Section>,
    references: Vec<Reference>,
    /// A GitOps object's managed resources, from its Overview document.
    managed: Vec<Reference>,
    facts: Vec<WorkflowFactView>,
    detail: crate::detail_model::DetailModel,
    revealed: bool,
}
impl Page {
    fn mask(&mut self) -> bool {
        let data = self.sections.remove("data").is_some();
        let document = self.revealed || self.sections.get("document").is_some_and(|s| s.revealed);
        if document {
            self.sections.remove("document");
        }
        self.revealed = false;
        data || document
    }
    fn summary(&self) -> WorkflowPageView {
        WorkflowPageView {
            id: self.id,
            title: self.target.name.clone(),
            kind: self.target.resource.kind.clone(),
            namespace: self.target.namespace.clone().unwrap_or_default(),
            uid: self.target.uid.clone(),
            origin: self.connection.context.to_string(),
            ..Default::default()
        }
    }
    fn protected(&self) -> bool {
        self.target.resource.group.is_empty()
            && matches!(self.target.resource.kind.as_str(), "Secret" | "ConfigMap")
    }
}
#[derive(Clone)]
struct Edit {
    connection: Connection,
    target: api::ResourceTarget,
    generation: u64,
    revision: u64,
    text: String,
    base: String,
    retained: String,
    format: String,
    preview: Option<op::OperationPreview>,
    review: Option<ReviewDocument>,
    visible: bool,
    busy: bool,
    message: String,
    state: String,
    observation_required: bool,
    /// A create draft: `target` names what Review resolved (no UID yet).
    create: bool,
    server_defaults: String,
}
impl Edit {
    fn should_keep(&self) -> bool {
        self.text != self.base
            || !self.retained.is_empty()
            || self.state == "unknown"
            || self.observation_required
    }
}
/// A Node's latest metrics-server sample: cores and bytes.
#[derive(Clone, Debug, PartialEq)]
struct NodeUsage {
    uid: String,
    cpu_cores: Option<f64>,
    memory_bytes: Option<f64>,
    /// metrics-server reported it stale, or the last refresh failed.
    stale: bool,
}

type Usage = (Option<f64>, Option<f64>);
pub(crate) type NodeSamples = BTreeMap<String, (kithscope_kube::metrics::SampleIdentity, Usage)>;
/// Index once on the metrics worker. Narrow a selector by its rarest
/// label, then intersect the remaining posting lists. Indices are local to
/// this namespace and are appended in increasing order.
#[derive(Debug, Default, PartialEq)]
struct NamespaceSamples {
    usage: Vec<Usage>,
    labels: BTreeMap<String, BTreeMap<String, Vec<usize>>>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct PodSamples {
    namespaces: BTreeMap<String, NamespaceSamples>,
    by_name: BTreeMap<(String, String, String), Usage>,
}
impl PodSamples {
    pub(crate) fn index(samples: Arc<crate::overview_metrics::UsageMap>) -> Self {
        let mut result = Self::default();
        let mut samples: Vec<_> = Arc::unwrap_or_clone(samples).into_iter().collect();
        // Stable indices make equal refreshes compare equal, regardless of
        // the metrics response and hash order.
        samples.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for ((namespace, name), sample) in samples {
            let group = result.namespaces.entry(namespace.clone()).or_default();
            let usage = (sample.cpu_cores, sample.memory_bytes);
            let id = group.usage.len();
            group.usage.push(usage);
            for (key, value) in sample.labels {
                group
                    .labels
                    .entry(key)
                    .or_default()
                    .entry(value)
                    .or_default()
                    .push(id);
            }
            if let Some(uid) = sample.identity.uid {
                result.by_name.insert((namespace, name, uid), usage);
            }
        }
        result
    }

    fn selected(&self, namespace: &str, selector: &BTreeMap<String, String>) -> Option<Usage> {
        let group = self.namespaces.get(namespace)?;
        let mut matches = selector
            .iter()
            .map(|(key, value)| group.labels.get(key)?.get(value))
            .collect::<Option<Vec<_>>>()?;
        matches.sort_unstable_by_key(|ids| ids.len());
        let (candidates, rest) = matches.split_first()?;
        let sum = crate::overview_metrics::sum_usage(
            candidates
                .iter()
                .filter(|id| rest.iter().all(|ids| ids.binary_search(id).is_ok()))
                .map(|&id| group.usage[id]),
        );
        (sum.0.is_some() || sum.1.is_some()).then_some(sum)
    }
}

/// Pod samples for a workload list to sum by selector, from one connection and
/// namespace scope.
#[derive(Clone, Debug, PartialEq)]
struct WorkloadMetrics {
    connection: String,
    namespaces: Vec<String>,
    pods: Arc<PodSamples>,
}
/// One connection's latest list samples: Nodes by name, or Pods (by labels for
/// workload sums and by name for Pod rows).
#[derive(Clone, Debug, Default, PartialEq)]
struct ListMetrics {
    nodes: Option<NodeSamples>,
    pods: Option<Arc<PodSamples>>,
}
/// Workloads whose lists sum their Pods' usage by `matchLabels`.
fn sums_pod_usage(resource: &api::ResourceType) -> bool {
    matches!(
        (resource.group.as_str(), resource.kind.as_str()),
        ("apps", "StatefulSet" | "DaemonSet" | "ReplicaSet") | ("batch", "Job")
    )
}
/// A workload row's summed usage, once one of its Pods reported.
fn workload_usage(metrics: &WorkloadMetrics, row: &Row) -> Option<(Option<f64>, Option<f64>)> {
    pods_usage(&metrics.pods, row)
}
/// A workload row's Pods summed by its `matchLabels` selector.
fn pods_usage(pods: &PodSamples, row: &Row) -> Option<Usage> {
    pods.selected(&row.namespace, row.selector.as_ref()?)
}

impl ListMetrics {
    fn node_usage(&self, name: &str, uid: &str, created: Option<i64>) -> Option<Usage> {
        let (identity, usage) = self.nodes.as_ref()?.get(name)?;
        // Creation in the table is whole seconds. Only a complete window
        // after that second can stand in for an absent sample UID.
        identity
            .matches(
                Some(uid),
                created.map(|s| (i128::from(s) + 1) * 1_000_000_000),
            )
            .then_some(*usage)
    }
    fn usage_for(&self, resource: &api::ResourceType, object: &serde_json::Value) -> Option<Usage> {
        let meta = &object["metadata"];
        let name = meta["name"].as_str()?;
        let uid = meta["uid"].as_str()?;
        if resource.group.is_empty() && resource.kind == "Node" {
            let created = meta["creationTimestamp"]
                .as_str()
                .and_then(|v| v.parse::<jiff::Timestamp>().ok())
                .map(|t| t.as_second());
            return self.node_usage(name, uid, created);
        }
        let namespace = meta["namespace"].as_str()?;
        if resource.group.is_empty() && resource.kind == "Pod" {
            return self
                .pods
                .as_ref()?
                .by_name
                .get(&(namespace.into(), name.into(), uid.into()))
                .copied();
        }
        self.pods
            .as_ref()?
            .selected(namespace, &service::workload_selector(resource, object)?)
    }
}

struct State {
    connection: Option<Connection>,
    /// Generations are never reused, even when a parked list returns with its own.
    generation_counter: u64,
    /// Background counts for the sidebar, for `counts_scope`.
    type_counts: BTreeMap<u32, TypeCountView>,
    counts_scope: String,
    counts_token: u64,
    /// The current list's key and type, so it can be parked when another opens.
    listed: Option<(String, api::ResourceType)>,
    /// The previously shown list, still subscribed: returning to it is instant
    /// and current.
    parked: Option<Parked>,
    /// Overview's cards and the watches behind them, while Overview is shown.
    summary: ClusterSummaryView,
    summary_token: u64,
    overview_on: bool,
    overview_namespaces: Vec<String>,
    warnings: WarningsView,
    /// Every distinct warning of the last good read, newest first (bounded),
    /// and how many there were in all.
    warning_groups: Vec<WarningView>,
    warning_total: u32,
    /// Needs attention's objects besides Pods, by kind, and the Pods it names
    /// (namespace, name) from the Pods list.
    named: BTreeMap<String, Named>,
    named_pods: Vec<String>,
    attention: AttentionListView,
    /// The connection and namespaces Overview's answers are for.
    overview_scope: Option<(kithscope_kube::Stamp, Vec<String>)>,
    node_ranks: Arc<crate::node_usage::NodeRanks>,
    node_usage: Option<NodeUsage>,
    workload_metrics: Option<WorkloadMetrics>,
    /// Every listed connection's samples for list cells, by connection id.
    list_metrics: BTreeMap<String, Arc<ListMetrics>>,
    /// Indices only. Reuse across virtual pages and age ticks.
    order: Option<Arc<[usize]>>,
    engine: Option<api::ResourceEngine>,
    discovery: Option<api::DiscoverySnapshot>,
    catalogue: Vec<(u32, api::ResourceType)>,
    catalogue_offset: usize,
    catalogue_search: String,
    catalogue_scope: Option<bool>,
    results_offset: usize,
    /// Discovery indices, computed once per search rather than every frame.
    matches: Vec<usize>,
    selected_type: Option<u32>,
    /// The browsing connection's namespace selection.
    namespaces: Vec<String>,
    query: api::ResourceQuery,
    generation: u64,
    discovery_generation: u64,
    projection: u64,
    revision: u64,
    next: u32,
    last_command: u32,
    rows: Arc<RowPage>,
    snapshot: Option<api::ResourceSnapshot>,
    selected_row: Option<u32>,
    /// The selected original's UID and the generation it was chosen in, so a
    /// later projection that publishes it again restores the selection even
    /// when an intermediate page (a viewport or offset change) did not hold it.
    selected_uid: Option<(String, u64)>,
    /// The last complete rows of a few type/scope/query triples on this
    /// connection, shown at once on return and replaced in place by the live
    /// list. Their targets keep their old generation, so guarded commands
    /// reject them until the list is current.
    row_cache: Vec<(String, Arc<RowPage>)>,
    /// Custom kinds' printer columns, read once per type and discovery
    /// (`printer_key`); None when a kind has none.
    printers: Vec<(String, Option<Arc<Printer>>)>,
    /// The rows on screen came from `row_cache` and wait for a complete list.
    restored: bool,
    row_offset: usize,
    browser_job: Option<u64>,
    subscription: Option<api::ResourceSubscription>,
    state: String,
    message: String,
    /// (generation, unix seconds) of the last complete live list.
    confirmed: Option<(u64, u64)>,
    pages: Vec<Page>,
    inspector: Option<Page>,
    volatile: Option<VolatilePage>,
    inspector_open: bool,
    active_page: Option<u32>,
    section: String,
    format: String,
    document_offset: usize,
    edit: Option<Edit>,
    /// The inspector page last read again for its row, and when; a newer
    /// version within `FOLLOW_SPACING` waits (`follow_waiting`).
    followed: Option<(u32, std::time::Instant)>,
    follow_waiting: Option<u32>,
    type_views: BTreeMap<u32, (Vec<String>, api::ResourceQuery, usize)>,
    /// Pages a native inspector's link opened (`ResourceWorkflowView::reveal`).
    revealed: u32,
    /// Workload logs this browser opened (`ResourceWorkflowView::logs`).
    logs_opened: u32,
}
impl Default for State {
    fn default() -> Self {
        Self {
            connection: None,
            generation_counter: 0,
            type_counts: BTreeMap::new(),
            counts_scope: String::new(),
            counts_token: 0,
            listed: None,
            parked: None,
            summary: ClusterSummaryView::default(),
            summary_token: 0,
            overview_on: false,
            overview_namespaces: Vec::new(),
            warnings: WarningsView::default(),
            warning_groups: Vec::new(),
            warning_total: 0,
            named: BTreeMap::new(),
            named_pods: Vec::new(),
            attention: AttentionListView::default(),
            overview_scope: None,
            node_ranks: Arc::default(),
            node_usage: None,
            workload_metrics: None,
            list_metrics: BTreeMap::new(),
            order: None,
            engine: None,
            discovery: None,
            catalogue: vec![],
            catalogue_offset: 0,
            catalogue_search: String::new(),
            catalogue_scope: None,
            results_offset: 0,
            matches: Vec::new(),
            selected_type: None,
            namespaces: vec![],
            query: api::ResourceQuery::default(),
            generation: 0,
            discovery_generation: 0,
            projection: 0,
            revision: 0,
            next: 1,
            last_command: 0,
            rows: Arc::new(RowPage::default()),
            snapshot: None,
            selected_row: None,
            selected_uid: None,
            row_cache: Vec::new(),
            printers: Vec::new(),
            restored: false,
            row_offset: 0,
            browser_job: None,
            subscription: None,
            state: "Disconnected".into(),
            message: String::new(),
            confirmed: None,
            pages: vec![],
            inspector: None,
            volatile: None,
            inspector_open: false,
            active_page: None,
            section: "overview".into(),
            format: "yaml".into(),
            document_offset: 0,
            edit: None,
            followed: None,
            follow_waiting: None,
            type_views: BTreeMap::new(),
            revealed: 0,
            logs_opened: 0,
        }
    }
}
impl State {
    /// A new generation, never one used before.
    fn next_generation(&mut self) -> u64 {
        self.generation_counter = self.generation_counter.max(self.generation) + 1;
        self.generation_counter
    }
    fn list_namespaces(&self, namespaced: bool) -> &[String] {
        if namespaced { &self.namespaces } else { &[] }
    }
    fn page_order(&self) -> PageOrder {
        PageOrder {
            key: self.query.sort.clone(),
            descending: self.query.descending,
            cached: self.order.clone(),
            metrics: self
                .connection
                .as_ref()
                .and_then(|c| self.list_metrics.get(&*c.id))
                .cloned(),
        }
    }
    /// A list's cache key: its type, scope and query.
    fn list_key(&self, resource: &api::ResourceType) -> String {
        row_cache_key(
            resource,
            self.list_namespaces(resource.namespaced),
            &self.query,
        )
    }
    /// Printer columns belong to one discovery of one type.
    fn printer_key(&self, resource: &api::ResourceType) -> String {
        format!(
            "{}|{}/{}/{}",
            self.discovery_generation, resource.group, resource.version, resource.plural
        )
    }
    /// The type's printer columns: None until read, then Some(None) for none.
    fn printer(&self, resource: &api::ResourceType) -> Option<Option<Arc<Printer>>> {
        let key = self.printer_key(resource);
        self.printers
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, p)| p.clone())
    }
    fn remember_printer(&mut self, resource: &api::ResourceType, printer: Option<Arc<Printer>>) {
        let key = self.printer_key(resource);
        self.printers.retain(|(k, _)| *k != key);
        self.printers.insert(0, (key, printer));
        self.printers.truncate(64);
    }
    /// The accepted connection a row or page target was read through.
    fn connection_for(&self, stamp: &kithscope_kube::Stamp) -> Option<Connection> {
        self.connection
            .as_ref()
            .filter(|c| c.stamp(stamp.generation) == *stamp)
            .cloned()
    }
    fn instances_type(&self) -> Option<u32> {
        let page = self.page()?;
        if page.target.resource.group != "apiextensions.k8s.io"
            || page.target.resource.kind != "CustomResourceDefinition"
            || self.connection.as_ref()?.stamp(0) != page.connection.stamp(0)
        {
            return None;
        }
        let section = page.sections.get("schema")?;
        let document = section.value.as_ref()?;
        let group = document.pointer("/spec/group")?.as_str()?;
        let plural = document.pointer("/spec/names/plural")?.as_str()?;
        let kind = document.pointer("/spec/names/kind")?.as_str()?;
        let namespaced = match document.pointer("/spec/scope")?.as_str()? {
            "Namespaced" => true,
            "Cluster" => false,
            _ => return None,
        };
        if !section
            .schema
            .versions
            .iter()
            .any(|v| v.name == section.schema.version && v.served == Some(true))
        {
            return None;
        }
        self.catalogue.iter().find_map(|(id, r)| {
            (r.group == group
                && r.plural == plural
                && r.kind == kind
                && r.version == section.schema.version
                && r.namespaced == namespaced
                && r.supports("list"))
            .then_some(*id)
        })
    }
    fn selected_resource(&self) -> Option<api::ResourceType> {
        self.catalogue
            .iter()
            .find(|(id, _)| Some(*id) == self.selected_type)
            .map(|(_, resource)| resource.clone())
    }
    /// The selected kind's background count, if it was counted in the current
    /// scope (a cluster-scoped kind's count does not depend on namespaces).
    fn known_total(&self) -> Option<u32> {
        let id = self.selected_type?;
        let resource = self.selected_resource()?;
        let connection = self.connection.as_ref()?;
        let scope = format!("{}|{}", connection.context, self.namespaces.join(","));
        (!resource.namespaced || self.counts_scope == scope)
            .then(|| self.type_counts.get(&id).map(|c| c.total))
            .flatten()
    }
    /// Filter all discovered types before cutting pages, including CRDs.
    fn filter_catalogue(&mut self, scope: Option<&str>, text: Option<String>) {
        if let Some(value) = scope {
            self.catalogue_scope = match value {
                "namespaced" => Some(true),
                "cluster" => Some(false),
                _ => None,
            };
        }
        if let Some(text) = text {
            self.catalogue_search = text.chars().take(1024).collect();
        }
        self.results_offset = 0;
        self.matches = self
            .catalogue
            .iter()
            .enumerate()
            .filter(|(_, (_, resource))| {
                self.catalogue_scope
                    .is_none_or(|ns| ns == resource.namespaced)
                    && (self.catalogue_search.is_empty()
                        || catalogue_matches(resource, &self.catalogue_search))
            })
            .map(|(index, _)| index)
            .collect();
    }

    fn clear_catalogue(&mut self) {
        self.results_offset = 0;
        self.matches.clear();
        self.catalogue.clear();
        self.type_views.clear();
        self.counts_token += 1;
        self.type_counts.clear();
    }
    fn apply_count(
        &mut self,
        token: u64,
        scope: &str,
        id: u32,
        counted: Option<u64>,
    ) -> Option<(bool, bool)> {
        if self.counts_token != token || self.counts_scope != scope {
            return None;
        }
        let total = counted.map(|n| n.min(u32::MAX as u64) as u32);
        let previous = self.type_counts.get(&id).map(|count| count.total);
        if let Some(total) = total {
            self.type_counts.insert(
                id,
                TypeCountView {
                    id,
                    total,
                    seen_at: crate::worker::now() as f64 * 1000.,
                },
            );
        } else {
            self.type_counts.remove(&id);
        }
        // The list uses a sidebar count only while waiting for its
        // first rows. A timestamp alone changes no list content.
        let refresh_list = self.selected_type == Some(id)
            && self.state == "Loading"
            && self.rows.rows.is_empty()
            && previous != total;
        Some((total.is_some() || previous.is_some(), refresh_list))
    }
    fn id(&mut self) -> Option<u32> {
        if self.next >= DISCOVERY_OWNER {
            return None;
        }
        let id = self.next;
        self.next = self.next.checked_add(1)?;
        Some(id)
    }
    fn page(&self) -> Option<&Page> {
        self.active_page
            .and_then(|id| self.pages.iter().find(|p| p.id == id))
            .or_else(|| {
                self.inspector_open
                    .then_some(self.inspector.as_ref())
                    .flatten()
            })
    }
    fn page_mut(&mut self, id: u32) -> Option<&mut Page> {
        if self.inspector.as_ref().is_some_and(|p| p.id == id) {
            self.inspector.as_mut()
        } else {
            self.pages.iter_mut().find(|p| p.id == id)
        }
    }
    /// The open inspector follows its row: when the object's resourceVersion
    /// changes in `rows` (not formatted text, which ages with the clock), its
    /// revealed values are hidden, its sections turn stale (values stay) and
    /// its id is returned so the shown one is read again. Not while an edit is
    /// open or another page is shown.
    fn inspector_follows(&mut self, rows: &[Row]) -> Option<Follow> {
        if self.edit.is_some() {
            return None;
        }
        let page = self.inspector.as_ref()?;
        if page.target.uid.is_empty() {
            return None;
        }
        let look = |rows: &[Row]| {
            rows.iter()
                .find(|r| r.uid == page.target.uid)
                .and_then(|r| r.version.clone())
        };
        let (before, after) = (look(&self.rows.rows)?, look(rows)?);
        if before == after {
            return None;
        }
        let id = page.id;
        if self.active_page.is_some() || !self.inspector_open {
            // Not on screen: read again when it is shown.
            self.follow_stale(id);
            return None;
        }
        // An object updated every second or two (a leader lease) is read
        // again at most every FOLLOW_SPACING; revealed values hide at once.
        let revealed = page.revealed || page.sections.values().any(|d| d.revealed);
        let since = self
            .followed
            .filter(|(page, _)| *page == id)
            .map(|(_, at)| at.elapsed());
        if !revealed && since.is_some_and(|since| since < FOLLOW_SPACING) {
            if self.follow_waiting.replace(id) == Some(id) {
                return None;
            }
            return Some(Follow::Later(
                id,
                FOLLOW_SPACING - since.unwrap_or_default(),
            ));
        }
        self.follow_now(id).map(Follow::Now)
    }
    /// Reads the inspector `id` again for a newer version of its row: hides
    /// revealed values and keeps the rest on screen until the read lands.
    fn follow_now(&mut self, id: u32) -> Option<u32> {
        self.follow_waiting = None;
        if self.edit.is_some() || !self.follow_stale(id) {
            return None;
        }
        if self.active_page.is_some() || !self.inspector_open {
            return None;
        }
        self.followed = Some((id, std::time::Instant::now()));
        Some(id)
    }
    /// Marks the inspector `id` stale for a newer version: revealed values
    /// hide, the rest stays on screen and is read again when shown.
    fn follow_stale(&mut self, id: u32) -> bool {
        let Some(page) = self.inspector.as_mut().filter(|p| p.id == id) else {
            return false;
        };
        page.generation += 1;
        // Revealed values belong to the version they were read from.
        page.mask();
        keep_for_refresh(&mut page.sections);
        true
    }
    fn document_section(&self) -> Option<&Section> {
        let section = if self.section == "overview" {
            "document"
        } else {
            &self.section
        };
        self.page()
            .and_then(|p| p.sections.get(section))
            .or_else(|| {
                self.inspector_open
                    .then_some(self.volatile.as_ref())
                    .flatten()
                    .and_then(|p| p.sections.get(section))
            })
    }
}
/// One workspace lifetime; accepted client clones outlive browser navigation.
#[derive(Clone, Copy)]
pub struct Controller {
    data: Stored<State>,
    revision: Signal<u64>,
    count_revision: Signal<(u64, Option<u32>)>,
    /// Epoch for which discovery advertised a non-persistent SelfSubjectReview.
    pub(crate) identity_review: Signal<Option<u64>>,
    runtime: Stored<tokio::runtime::Handle>,
    owner: Owner,
    jobs: Stored<Jobs>,
    next_job: Stored<u64>,
    clock: crate::clock::Clock,
}
struct Jobs(BTreeMap<u64, (u32, tokio::task::AbortHandle)>);
impl std::ops::Deref for Jobs {
    type Target = BTreeMap<u64, (u32, tokio::task::AbortHandle)>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for Jobs {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for Jobs {
    fn drop(&mut self) {
        for (_, job) in self.0.values() {
            job.abort();
        }
    }
}
impl Controller {
    /// Presentation becoming inactive drops explicit read values, including any
    /// pending reveal result. Retained resource/connection identities stay intact.
    pub fn visibility(self, visible: bool) {
        if visible {
            self.load_section(false);
        } else {
            self.mask_values();
        }
    }
    fn mask_values(self) {
        let changed = self.data.with(|s| {
            let mut changed = false;
            for page in s.pages.iter_mut().chain(s.inspector.iter_mut()) {
                changed |= page.mask();
            }
            changed
        });
        if changed {
            self.changed();
        }
    }
    pub fn new(runtime: tokio::runtime::Handle, clock: crate::clock::Clock) -> Self {
        Self {
            data: stored(State::default()),
            revision: signal(0),
            count_revision: signal((0, None)),
            identity_review: signal(None),
            runtime: stored(runtime),
            owner: Owner::current(),
            jobs: stored(Jobs(BTreeMap::new())),
            next_job: stored(1),
            clock,
        }
    }
    pub(crate) fn count_revision(self) -> (u64, Option<u32>) {
        self.count_revision.get()
    }
    pub(crate) fn sidebar_count(self, id: u32) -> Option<TypeCountView> {
        self.data.with(|s| s.type_counts.get(&id).cloned())
    }
    pub(crate) fn sidebar_counts(self) -> Vec<TypeCountView> {
        self.data
            .with(|s| s.type_counts.values().cloned().collect())
    }
    fn counts_changed(self, kind: Option<u32>) {
        self.count_revision.update(|(revision, latest)| {
            *revision = revision.wrapping_add(1);
            *latest = kind;
        });
    }
    fn changed(self) {
        self.revision.update(|r| *r = r.wrapping_add(1));
    }
    /// Workload logs opened from this browser: the shell leaves the browser
    /// for their tab.
    pub(crate) fn logs_opened(self) {
        self.data
            .with(|s| s.logs_opened = s.logs_opened.wrapping_add(1));
        self.changed();
    }
    /// The inspector's original while its Overview shows, when its usage has
    /// a history: a Pod, a workload summing its Pods, or a Node.
    pub(crate) fn history_request(self) -> Option<crate::usage_history::Request> {
        self.revision.get();
        self.data.with(|s| {
            if !s.inspector_open || s.active_page.is_some() || s.section != "overview" {
                return None;
            }
            let page = s.inspector.as_ref()?;
            let resource = &page.target.resource;
            let eligible = matches!(
                (resource.group.as_str(), resource.kind.as_str()),
                ("", "Pod" | "Node") | ("apps", "Deployment")
            ) || sums_pod_usage(resource);
            eligible.then(|| crate::usage_history::Request {
                connection: page.connection.clone(),
                target: kithscope_kube::history::HistoryTarget {
                    api: if resource.group.is_empty() {
                        format!("/api/{}", resource.version)
                    } else {
                        format!("/apis/{}/{}", resource.group, resource.version)
                    },
                    plural: resource.plural.clone(),
                    namespace: page.target.namespace.clone(),
                    name: page.target.name.clone(),
                    uid: page.target.uid.clone(),
                },
            })
        })
    }
    /// The inspected original's current metrics-server usage (cores, bytes):
    /// a Node's sample, or a workload's Pods summed.
    pub(crate) fn history_now(self) -> (Option<f64>, Option<f64>) {
        self.revision.get();
        self.data.with(|s| {
            let Some(page) = s.inspector.as_ref() else {
                return (None, None);
            };
            if let Some(usage) = s.node_usage.as_ref().filter(|u| u.uid == page.target.uid) {
                return (usage.cpu_cores, usage.memory_bytes);
            }
            s.workload_metrics
                .as_ref()
                .filter(|m| {
                    sums_pod_usage(&page.target.resource)
                        && s.connection
                            .as_ref()
                            .is_some_and(|k| *k.id == *m.connection)
                })
                .and_then(|m| {
                    let row = s.rows.rows.iter().find(|r| r.uid == page.target.uid)?;
                    workload_usage(m, row)
                })
                .unwrap_or((None, None))
        })
    }
    /// The inspected Node, for its live usage: connection, uid and name.
    pub(crate) fn node_usage_target(self) -> Option<(Connection, String, String)> {
        self.revision.get();
        self.data.with(|s| {
            let page = s.page()?;
            (page.target.resource.group.is_empty() && page.target.resource.kind == "Node").then(
                || {
                    (
                        page.connection.clone(),
                        page.target.uid.clone(),
                        page.target.name.clone(),
                    )
                },
            )
        })
    }
    /// The list shown, when its rows show live usage: its connection, and the
    /// scope: `None` for Nodes, else the namespaces for Pod samples.
    pub(crate) fn usage_lists(self) -> Vec<(Connection, Option<Vec<String>>)> {
        self.revision.get();
        self.data.with(|s| {
            let Some(resource) = s.selected_resource() else {
                return vec![];
            };
            let scope = if resource.group.is_empty() && resource.kind == "Node" {
                None
            } else if sums_pod_usage(&resource)
                || (resource.group.is_empty() && resource.kind == "Pod")
            {
                Some(s.namespaces.clone())
            } else {
                return vec![];
            };
            s.connection
                .clone()
                .map(|c| (c, scope))
                .into_iter()
                .collect()
        })
    }
    /// New Pod samples for workload sums; `None` keeps the shown ones (a failed
    /// refresh never blanks them). Denied or missing metrics clear them.
    pub(crate) fn set_workload_metrics(
        self,
        connection: String,
        namespaces: Vec<String>,
        pods: Option<PodSamples>,
        cleared: bool,
    ) {
        let active = self
            .usage_lists()
            .iter()
            .any(|(c, scope)| *c.id == *connection && scope.as_ref() == Some(&namespaces));
        if !active {
            return;
        }
        let next = match pods {
            Some(pods) => ListMetrics {
                pods: Some(Arc::new(pods)),
                ..Default::default()
            },
            None if cleared => ListMetrics::default(),
            None => return,
        };
        self.data.with(|s| {
            s.workload_metrics = next.pods.clone().map(|pods| WorkloadMetrics {
                connection: connection.clone(),
                namespaces,
                pods,
            })
        });
        self.publish_metrics(connection, next);
    }
    pub(crate) fn set_node_metrics(
        self,
        connection: String,
        samples: Option<NodeSamples>,
        cleared: bool,
    ) {
        if !self
            .usage_lists()
            .iter()
            .any(|(c, scope)| *c.id == *connection && scope.is_none())
        {
            return;
        }
        if samples.is_some() || cleared {
            self.publish_metrics(
                connection,
                ListMetrics {
                    nodes: samples,
                    ..Default::default()
                },
            );
        }
    }
    fn publish_metrics(self, connection: String, next: ListMetrics) {
        let changed = self.data.with(|s| {
            if s.list_metrics.get(&connection).map(AsRef::as_ref) == Some(&next) {
                return None;
            }
            s.list_metrics.insert(connection, Arc::new(next));
            let sorted = matches!(s.query.sort.as_str(), "cpu" | "memory");
            if sorted {
                s.order = None;
            }
            Some(sorted && s.snapshot.is_some())
        });
        match changed {
            // Publish the refreshed order and cells together.
            Some(true) => self.project(),
            Some(false) => self.changed(),
            None => {}
        }
    }
    /// The list's CPU and Memory cells, once metrics-server answered for this
    /// connection and scope: a Node's usage and its share of allocatable, or a
    /// workload's Pods summed by selector.
    pub(crate) fn usage_cells(self, rows: &[Row]) -> Option<(Vec<String>, Vec<String>)> {
        self.revision.get();
        self.data.with(|s| {
            let primary = s.connection.as_ref()?;
            let resource = s.selected_resource()?;
            let node = resource.group.is_empty() && resource.kind == "Node";
            let pod = resource.group.is_empty() && resource.kind == "Pod";
            if !(node || pod || sums_pod_usage(&resource)) {
                return None;
            }
            let answered = |m: &ListMetrics| {
                if node {
                    m.nodes.is_some()
                } else {
                    m.pods.is_some()
                }
            };
            // The columns show once the connection answered; rows another
            // scope's samples do not cover read "—".
            if !s
                .list_metrics
                .get(&*primary.id)
                .map(Arc::as_ref)
                .is_some_and(answered)
            {
                return None;
            }
            let dash = || ("—".to_owned(), "—".to_owned());
            Some(
                rows.iter()
                    .map(|row| {
                        let id = row.target.as_ref().map_or_else(
                            || primary.id.to_string(),
                            |t| t.stamp.connection.to_string(),
                        );
                        let Some(metrics) = s.list_metrics.get(&id) else {
                            return dash();
                        };
                        if node {
                            let (cpu, memory) = metrics
                                .node_usage(&row.name, &row.uid, row.created)
                                .unwrap_or_default();
                            return (
                                cpu.map_or_else(
                                    || "—".into(),
                                    |cores| {
                                        usage_text(cores * 1000., row.allocatable_cpu_milli, |m| {
                                            crate::workspace::cpu_text(clamp(m))
                                        })
                                    },
                                ),
                                memory.map_or_else(
                                    || "—".into(),
                                    |bytes| {
                                        usage_text(bytes, row.allocatable_memory_bytes, |b| {
                                            crate::workspace::memory_text(clamp(b / 1_048_576.))
                                        })
                                    },
                                ),
                            );
                        }
                        let used = if pod {
                            metrics
                                .pods
                                .as_ref()
                                .and_then(|pods| {
                                    pods.by_name.get(&(
                                        row.namespace.clone(),
                                        row.name.clone(),
                                        row.uid.clone(),
                                    ))
                                })
                                .copied()
                                .filter(|(c, m)| c.is_some() || m.is_some())
                        } else {
                            metrics.pods.as_ref().and_then(|p| pods_usage(p, row))
                        };
                        match used {
                            Some((cpu, memory)) => (
                                cpu.map_or_else(
                                    || "—".into(),
                                    |c| crate::workspace::cpu_text(clamp(c * 1000.)),
                                ),
                                memory.map_or_else(
                                    || "—".into(),
                                    |m| crate::workspace::memory_text(clamp(m / 1_048_576.)),
                                ),
                            ),
                            None => dash(),
                        }
                    })
                    .unzip(),
            )
        })
    }
    pub(crate) fn runtime(self) -> tokio::runtime::Handle {
        self.runtime.with(|r| r.clone())
    }
    /// A new sample for Node `uid`; `None` marks the shown one stale (a failed
    /// refresh never blanks it).
    pub(crate) fn set_node_usage(
        self,
        uid: String,
        sample: Option<(Option<f64>, Option<f64>, bool)>,
    ) {
        let next = match sample {
            Some((cpu_cores, memory_bytes, stale)) => Some(NodeUsage {
                uid,
                cpu_cores,
                memory_bytes,
                stale,
            }),
            None => self.data.with(|s| {
                s.node_usage
                    .clone()
                    .filter(|u| u.uid == uid)
                    .map(|u| NodeUsage { stale: true, ..u })
            }),
        };
        if self.data.with(|s| s.node_usage != next) {
            self.data.with(|s| s.node_usage = next);
            self.changed();
        }
    }
    fn run<T: Send + 'static>(
        self,
        tag: u32,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        done: impl FnOnce(Self, Result<T, String>) + 'static,
    ) -> Option<u64> {
        if self.jobs.with(|j| j.len() >= 32) {
            done(
                self,
                Err("Too many pending resource requests; wait for current work.".into()),
            );
            self.changed();
            return None;
        }
        let id = self.next_job.get();
        self.next_job.replace(id.checked_add(1)?);
        let task = self.runtime.with(|r| r.spawn(work));
        self.jobs.with(|j| j.insert(id, (tag, task.abort_handle())));
        self.owner.run(|| {
            spawn(async move {
                let result = task
                    .await
                    .map_err(|_| "Resource request cancelled.".to_owned())
                    .and_then(|r| r);
                if self.jobs.with(|j| j.remove(&id).is_some()) {
                    done(self, result);
                    self.changed();
                }
            })
        });
        Some(id)
    }
    fn cancel_owner(self, tag: u32) {
        let ids = self.jobs.with(|j| {
            j.iter()
                .filter(|(_, (owner, _))| *owner == tag)
                .map(|(id, _)| *id)
                .collect::<Vec<_>>()
        });
        for id in ids {
            if let Some((_, job)) = self.jobs.with(|j| j.remove(&id)) {
                job.abort();
            }
        }
    }
    fn stop_browser(self) {
        if let Some(id) = self.data.with(|s| s.browser_job.take())
            && let Some((_, task)) = self.jobs.with(|j| j.remove(&id))
        {
            task.abort();
        }
        self.data.with(|s| {
            s.subscription = None;
            s.snapshot = None;
            s.order = None;
        });
    }
    fn close_ephemeral(self) {
        let ids = self.data.with(|s| {
            s.inspector_open = false;
            [
                s.inspector.take().map(|p| p.id),
                s.volatile.take().map(|p| p.summary.id),
            ]
        });
        for id in ids.into_iter().flatten() {
            self.cancel_owner(id);
        }
    }
    /// Watches Nodes and Deployments for Overview's cards; `false` drops the
    /// watches. Counts are made off the UI thread.
    fn watch_overview(self, on: bool) {
        self.cancel_owner(OVERVIEW_METRICS_OWNER);
        let plan = self.data.with(|s| {
            s.overview_on = on;
            s.summary_token += 1;
            if !on {
                return None;
            }
            // Answers for another connection or scope are not shown in this one.
            let scope = s
                .connection
                .as_ref()
                .map(|c| (c.stamp(0), s.overview_namespaces.clone()));
            if s.overview_scope != scope {
                s.overview_scope = scope;
                s.summary = Default::default();
                s.node_ranks = Arc::default();
                s.named.clear();
                s.warning_groups.clear();
                s.warning_total = 0;
                s.warnings = WarningsView::default();
                s.attention = AttentionListView::default();
            }
            let find = |group: &str, kind: &str| overview_type(&s.catalogue, group, kind);
            // HorizontalPodAutoscalers report why they cannot scale in
            // autoscaling/v2's conditions; otherwise the preferred version.
            let preferred = |r: &api::ResourceType| {
                s.discovery
                    .as_ref()
                    .and_then(|d| d.preferred_versions.get(&r.group))
                    == Some(&r.version)
            };
            let autoscalers = s
                .catalogue
                .iter()
                .map(|(_, r)| r)
                .filter(|r| {
                    r.group == "autoscaling"
                        && r.kind == "HorizontalPodAutoscaler"
                        && r.supports("list")
                })
                .min_by_key(|r| (r.version != "v2", !preferred(r)))
                .cloned();
            // Cards wait for discovery; Pods come from the Overview's own list.
            if s.catalogue.is_empty() {
                return None;
            }
            let types = vec![find("apps", "Deployment"), find("", "Node")];
            s.summary.state = if s.connection.is_some() {
                "Loading".into()
            } else {
                s.state.clone()
            };
            Some((
                s.summary_token,
                types,
                autoscalers,
                s.connection.clone(),
                s.overview_namespaces.clone(),
            ))
        });
        if on {
            self.watch_warnings();
        } else {
            self.data.with(|s| s.warnings = WarningsView::default());
        }
        self.changed();
        let Some((token, types, autoscalers, Some(connection), namespaces)) = plan else {
            return;
        };
        if let Some(resource) = autoscalers {
            let (work, scope) = (resource.clone(), namespaces.clone());
            self.poll_overview(
                token,
                connection.clone(),
                resource,
                namespaces.clone(),
                api::ResourceQuery::default(),
                move |snapshot| needs_attention(snapshot, &work, &scope),
                |s, named| {
                    if let Some(named) = named {
                        s.named.insert(named.resource.kind.clone(), named);
                        settle_overview(s);
                    }
                },
            );
        }
        for resource in types {
            let kind = resource.kind.clone();
            let attend = ATTENTION_KINDS.contains(&kind.as_str());
            let (work, scope) = (resource.clone(), namespaces.clone());
            self.poll_overview(
                token,
                connection.clone(),
                resource,
                vec![],
                api::ResourceQuery::default(),
                move |snapshot| {
                    (
                        count_health(snapshot, &work),
                        attend
                            .then(|| needs_attention(snapshot, &work, &scope))
                            .flatten(),
                    )
                },
                move |s, (counted, named)| {
                    counted.apply(&mut s.summary, &kind);
                    if let Some(named) = named {
                        s.named.insert(kind.clone(), named);
                        settle_overview(s);
                    }
                },
            );
        }
    }
    /// The Pods Overview names under Needs attention (namespace, name), so
    /// Recent warnings leaves their warnings out.
    pub fn name_pods(self, pods: Vec<String>) {
        if self.data.with(|s| {
            if s.named_pods == pods {
                return false;
            }
            s.named_pods = pods;
            settle_overview(s);
            true
        }) {
            self.changed();
        }
    }
    /// Opens a Needs attention object (`uid`) in a tab on the browsing
    /// connection, after reading it to confirm it is still that UID.
    fn open_attention(self, uid: String) {
        let Some((connection, resource, namespace, name, generation, discovery)) =
            self.data.with(|s| {
                let connection = s.connection.clone()?;
                let (row, resource) = s.named.values().find_map(|n| {
                    n.rows
                        .iter()
                        .find(|r| r.uid == uid)
                        .map(|r| (r.clone(), n.resource.clone()))
                })?;
                Some((
                    connection,
                    resource,
                    (!row.namespace.is_empty()).then_some(row.namespace),
                    row.name,
                    s.generation,
                    s.discovery.clone(),
                ))
            })
        else {
            return;
        };
        self.cancel_owner(ATTENTION_OWNER);
        self.run(
            ATTENTION_OWNER,
            async move {
                connection
                    .resolve_reference(
                        &resource,
                        namespace.as_deref(),
                        &name,
                        Some(&uid),
                        generation,
                    )
                    .await
                    .map(|target| (connection, target))
                    .map_err(|e| e.to_string())
            },
            move |c, result| match result {
                Ok((connection, target)) => {
                    // Only on the connection it was named on.
                    if c.data.with(|s| {
                        s.connection
                            .as_ref()
                            .is_some_and(|now| now.stamp(0) == connection.stamp(0))
                    }) {
                        c.open_page(connection, target, discovery);
                    }
                }
                Err(message) => c.data.with(|s| s.message = message),
            },
        );
    }
    /// Opens a resource a native inspector names, as `openLink` does: found by
    /// kind on `connection` (which must still be the browsing one), resolved
    /// by name and checked against `link.uid` when known, then shown in its own
    /// tab. A later link press, or a new connection, supersedes it. `done`
    /// hears the failure; it is not called for a superseded press.
    pub(crate) fn open_reference(
        self,
        connection: Connection,
        link: crate::detail_model::DetailLink,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let next = self.data.with(|s| {
            let current = s.connection.as_ref()?;
            if current.stamp(0) != connection.stamp(0) {
                return None;
            }
            let (group, _) = link
                .api_version
                .split_once('/')
                .unwrap_or(("", &link.api_version));
            let resource = match &s.discovery {
                Some(discovery) => discovery
                    .resources
                    .iter()
                    .filter(|r| r.group == group && r.kind == link.kind && r.supports("get"))
                    .max_by_key(|r| discovery.preferred_versions.get(&r.group) == Some(&r.version))
                    .cloned(),
                None => None,
            };
            Some((resource, s.generation, s.discovery.clone()))
        });
        let Some((resource, generation, discovery)) = next else {
            done(Err(
                "The connection changed; select the resource again.".into()
            ));
            return;
        };
        let Some(resource) = resource else {
            done(Err(if discovery.is_none() {
                "Resource types are still loading.".into()
            } else {
                format!("{} is not served on this connection.", link.kind)
            }));
            return;
        };
        self.cancel_owner(REFERENCE_OWNER);
        self.run(
            REFERENCE_OWNER,
            async move {
                let namespace = (resource.namespaced && !link.namespace.is_empty())
                    .then_some(link.namespace.as_str());
                connection
                    .resolve_reference(
                        &resource,
                        namespace,
                        &link.name,
                        (!link.uid.is_empty()).then_some(link.uid.as_str()),
                        generation,
                    )
                    .await
                    .map(|target| (connection, target))
                    .map_err(|e| e.to_string())
            },
            move |c, result| {
                match result {
                    // Only on the connection and generation it was named in.
                    Ok((connection, target)) => {
                        if c.data.with(|s| {
                            s.generation == generation
                                && s.connection
                                    .as_ref()
                                    .is_some_and(|now| now.stamp(0) == connection.stamp(0))
                        }) {
                            c.open_page(connection, target, discovery);
                            c.data.with(|s| s.revealed = s.revealed.wrapping_add(1));
                            done(Ok(()));
                        }
                    }
                    Err(message) => done(Err(crate::detail_model::text(&message))),
                }
            },
        );
    }
    /// Reads one list for Overview every 15 s while it is shown, holding no
    /// subscription (lists keep their per-connection subscriptions), off the UI
    /// thread, until the Overview token changes.
    #[allow(clippy::too_many_arguments)]
    fn poll_overview<T: Send + 'static>(
        self,
        token: u64,
        connection: Connection,
        resource: api::ResourceType,
        namespaces: Vec<String>,
        query: api::ResourceQuery,
        compute: impl Fn(&api::ResourceSnapshot) -> T + Send + Sync + Clone + 'static,
        apply: impl Fn(&mut State, T) + 'static,
    ) {
        let c = self;
        c.owner.run(|| {
            spawn(async move {
                loop {
                    if !c.data.with(|s| s.summary_token == token) {
                        break;
                    }
                    let (connection, resource, namespaces, query, compute) = (
                        connection.clone(),
                        resource.clone(),
                        namespaces.clone(),
                        query.clone(),
                        compute.clone(),
                    );
                    let task = c.runtime.with(|r| {
                        r.spawn(async move {
                            let scopes: Vec<Option<String>> = if namespaces.is_empty() {
                                vec![None]
                            } else {
                                namespaces.into_iter().take(32).map(Some).collect()
                            };
                            let mut objects = Vec::new();
                            let mut state = api::ResourceState::Ready;
                            for scope in scopes {
                                match connection
                                    .resource_list(&resource, scope.as_deref(), &query, token)
                                    .await
                                {
                                    Ok(list) => objects.extend(list.objects),
                                    Err(error) => {
                                        state = api::ResourceState::Failed(error);
                                        break;
                                    }
                                }
                                if objects.len() > 20_000 {
                                    break;
                                }
                            }
                            let snapshot = api::ResourceSnapshot {
                                stamp: connection.stamp(token),
                                state,
                                revision: 0,
                                objects: Arc::new(objects),
                            };
                            let nodes = (resource.group.is_empty()
                                && resource.kind == "Node"
                                && matches!(snapshot.state, api::ResourceState::Ready))
                            .then(|| crate::node_usage::overview_nodes(&snapshot.objects));
                            (compute(&snapshot), nodes)
                        })
                    });
                    let Ok((answer, nodes)) = task.await else {
                        break;
                    };
                    if !c.data.with(|s| {
                        if s.summary_token != token {
                            return false;
                        }
                        apply(s, answer);
                        true
                    }) {
                        break;
                    }
                    if let Some(nodes) = nodes {
                        c.refresh_node_usage(token, nodes);
                    }
                    c.changed();
                    timer(std::time::Duration::from_secs(15)).await;
                }
            })
        });
    }
    /// Keep the last good sample across refreshes, but never across UIDs.
    fn refresh_node_usage(self, token: u64, nodes: Vec<crate::node_usage::Allocation>) {
        let (connection, previous) = self.data.with(|s| {
            if nodes.is_empty() {
                s.summary.node_usage.clear();
                s.summary.node_message.clear();
                s.node_ranks = Arc::default();
            } else if s.summary.node_usage.is_empty() {
                s.summary.node_usage = nodes.iter().take(5).map(|n| n.row.clone()).collect();
            }
            (s.connection.clone(), s.node_ranks.clone())
        });
        self.cancel_owner(OVERVIEW_METRICS_OWNER);
        let Some(connection) = connection.filter(|_| !nodes.is_empty()) else {
            return;
        };
        self.run(
            OVERVIEW_METRICS_OWNER,
            crate::node_usage::overview_metrics(connection, token, nodes, previous),
            move |c, answer| {
                c.data.with(|s| {
                    if s.summary_token != token {
                        return;
                    }
                    match answer {
                        Ok((rows, message)) => {
                            s.node_ranks = Arc::new(rows);
                            s.summary.node_usage = s
                                .node_ranks
                                .visible(&s.summary.node_sort, s.summary.node_descending);
                            s.summary.node_message = message;
                        }
                        Err(message) => {
                            for n in &mut s.summary.node_usage {
                                n.stale = n.cpu.is_some() || n.memory.is_some();
                            }
                            s.summary.node_message = message;
                        }
                    }
                })
            },
        );
    }
    /// Watches the browsing cluster's Warning events in the Overview's scope and
    /// keeps the last hour's, grouped, for the Recent warnings card.
    fn watch_warnings(self) {
        let Some((connection, resource, namespaces, token)) = self.data.with(|s| {
            let resource = s
                .catalogue
                .iter()
                .map(|(_, r)| r)
                .find(|r| r.group.is_empty() && r.kind == "Event" && r.version == "v1")
                .cloned();
            let found = s.connection.clone().zip(resource);
            if found.is_none() {
                s.warnings = WarningsView::default();
            } else if s.warnings.state.is_empty() {
                // The last read's warnings show again at once.
                s.warnings.state = "Loading".into();
                settle_overview(s);
            }
            found.map(|(c, r)| (c, r, s.overview_namespaces.clone(), s.summary_token))
        }) else {
            return;
        };
        let query = api::ResourceQuery {
            fields: "type=Warning".into(),
            ..Default::default()
        };
        self.poll_overview(
            token,
            connection,
            resource,
            namespaces,
            query,
            |snapshot| recent_warnings(snapshot, crate::worker::now() as f64),
            |s, view: WarningsView| {
                // A failed read keeps the last answer.
                if view.state == "Ready" || s.warning_groups.is_empty() {
                    s.warning_groups = view.items;
                    s.warning_total = view.total;
                }
                s.warnings.state = view.state;
                s.warnings.message = view.message;
                settle_overview(s);
            },
        );
    }
    /// Accept only a service-validated immutable transport, never a configuration path.
    pub fn accept_connection(self, connection: Option<Connection>) {
        let same = self.data.with(|s| match (&s.connection, &connection) {
            (Some(a), Some(b)) => a.stamp(0) == b.stamp(0),
            (None, None) => true,
            _ => false,
        });
        if same {
            return;
        }
        self.identity_review.set(None);
        self.close_ephemeral();
        self.stop_browser();
        self.cancel_owner(0);
        self.cancel_owner(DISCOVERY_OWNER);
        self.data.with(|s| {
            s.generation = s.next_generation();
            s.discovery_generation += 1;
            s.engine = connection.clone().map(api::ResourceEngine::new);
            s.connection = connection;
            s.order = None;
            s.list_metrics.clear();
            s.workload_metrics = None;
            s.overview_scope = None;
            s.summary_token += 1;
            s.summary = Default::default();
            s.node_ranks = Arc::default();
            s.attention = Default::default();
            s.warnings = Default::default();
            s.named.clear();
            s.named_pods.clear();
            s.warning_groups.clear();
            s.warning_total = 0;
            s.row_cache.clear();
            s.counts_scope.clear();
            s.parked = None;
            s.listed = None;
            s.clear_catalogue();
            s.discovery = None;
            s.catalogue_scope = None;
            s.catalogue_search.clear();
            s.selected_type = None;
            s.snapshot = None;
            s.rows = Arc::default();
            s.selected_row = None;
            s.state = if s.connection.is_some() {
                "Ready"
            } else {
                "Disconnected"
            }
            .into();
            s.message = String::new();
        });
        if self.data.with(|s| s.connection.is_some()) {
            self.discover();
        } else {
            self.counts_changed(None);
        }
        self.changed();
    }
    /// Whether the list's inspector is open (its rows show a selection fill only then).
    /// The shown resource (inspector or page), its connection and the ports it
    /// can forward.
    pub(crate) fn forward_target(
        self,
    ) -> Option<(
        Connection,
        api::ResourceTarget,
        Vec<crate::detail_model::PortView>,
    )> {
        self.revision.get();
        self.data.with(|s| {
            let page = s.page()?;
            Some((
                page.connection.clone(),
                page.target.clone(),
                page.detail.ports.clone(),
            ))
        })
    }
    pub fn inspector_open(self) -> bool {
        self.revision.get();
        self.data.with(|s| s.inspector_open)
    }
    /// When Overview's first shown warning time next reads differently.
    pub(crate) fn warnings_due(self, now: u64) -> Option<u64> {
        self.revision.get();
        self.data.with(|s| {
            crate::clock::earliest(
                s.warnings
                    .items
                    .iter()
                    .map(|w| Some(crate::clock::due(w.seen.max(0.) as u64, now))),
            )
        })
    }
    /// Overview's warning times at `now`, from the warnings already held.
    pub(crate) fn reformat_warnings(self, now: u64) {
        let changed = self.data.with(|s| {
            let mut changed = false;
            for w in s
                .warning_groups
                .iter_mut()
                .chain(s.warnings.items.iter_mut())
            {
                let ago = w.ago_at(now);
                if w.ago != ago {
                    w.ago = ago;
                    changed = true;
                }
            }
            changed
        });
        if changed {
            self.changed();
        }
    }
    pub fn rows(self) -> Arc<RowPage> {
        self.revision.get();
        self.data.with(|s| s.rows.clone())
    }
    pub fn edit_text(self) -> String {
        self.revision.get();
        self.data
            .with(|s| s.edit.as_ref().map_or(String::new(), |e| e.text.clone()))
    }
    pub fn retained_text(self) -> String {
        self.revision.get();
        self.data.with(|s| {
            s.edit
                .as_ref()
                .map_or(String::new(), |e| e.retained.clone())
        })
    }
    pub fn edit_generation(self) -> u64 {
        self.revision.get();
        self.data
            .with(|s| s.edit.as_ref().map_or(0, |e| e.generation))
    }
    pub fn review_text(self) -> Option<ReviewDocument> {
        self.revision.get();
        self.data
            .with(|s| s.edit.as_ref().and_then(|e| e.review.clone()))
    }
    pub fn document_text(self) -> String {
        self.revision.get();
        self.data.with(|s| {
            s.document_section().map_or(String::new(), |d| {
                if s.format == "json" {
                    d.json.to_string()
                } else {
                    d.yaml.to_string()
                }
            })
        })
    }
    pub fn document(self) -> DocumentPage {
        self.revision.get();
        self.data.with(|s| {
            let generation = s
                .page()
                .map(|p| p.generation)
                .or_else(|| s.volatile.as_ref().map(|p| p.generation))
                .unwrap_or(0);
            let Some(doc) = s.document_section() else {
                return DocumentPage::default();
            };
            let text = if s.format == "json" {
                doc.json.as_ref()
            } else {
                doc.yaml.as_ref()
            };
            let mut offset = s.document_offset.min(text.len());
            while !text.is_char_boundary(offset) {
                offset -= 1;
            }
            let mut end = (offset + DOCUMENT_PAGE).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            DocumentPage {
                generation: (generation << 32) | u64::from(doc.request),
                text: text[offset..end].into(),
                format: if s.section == "data" {
                    "text".into()
                } else {
                    s.format.clone()
                },
                offset,
                total: text.len(),
                next_offset: (end < text.len()).then_some(end),
            }
        })
    }
    pub(crate) fn operation_row(
        self,
        id: u32,
        revision: u64,
    ) -> Option<(Connection, api::ResourceTarget)> {
        self.revision.get();
        self.data.with(|s| {
            if s.rows.revision != revision {
                return None;
            }
            let target = s.rows.rows.iter().find(|r| r.id == id)?.target.clone()?;
            let connection = s.connection_for(&target.stamp)?;
            Some((connection, target))
        })
    }
    /// Update the direction immediately on acceptance, even if RBAC denied the watch.
    /// A newer observed version or a different connection keeps its own facts.
    pub(crate) fn accept_toggle(
        self,
        target: &api::ResourceTarget,
        reviewed_version: Option<&str>,
        object: &Value,
    ) {
        if reviewed_version.is_none() || object["metadata"]["uid"].as_str() != Some(&target.uid) {
            return;
        }
        self.data.with(|s| {
            let Some(index) = s.rows.rows.iter().position(|r| {
                r.target.as_ref() == Some(target) && r.version.as_deref() == reviewed_version
            }) else {
                return;
            };
            let field = if target.resource.kind == "Node" {
                "unschedulable"
            } else {
                "suspend"
            };
            Arc::make_mut(&mut s.rows).rows[index].operation_toggled =
                object["spec"][field].as_bool().unwrap_or(false);
            if let Some(subscription) = &s.subscription {
                subscription.refresh();
            }
        });
        self.changed();
    }
    /// The Node or workload's last observed operation state.
    pub(crate) fn operation_row_suspended(self, id: u32, revision: u64) -> bool {
        self.data.with(|s| {
            s.rows.revision == revision
                && s.rows
                    .rows
                    .iter()
                    .any(|r| r.id == id && r.operation_toggled)
        })
    }
    pub(crate) fn operation_current(self) -> Option<(Connection, api::ResourceTarget)> {
        self.revision.get();
        self.data.with(|s| {
            let page = s.page()?;
            Some((page.connection.clone(), page.target.clone()))
        })
    }
    pub(crate) fn operation_legacy(
        self,
        target: &kithscope_kube::Target,
    ) -> Option<(Connection, api::ResourceTarget)> {
        self.revision.get();
        self.data.with(|s| {
            let connection = s.connection.clone()?;
            if connection.stamp(target.stamp.generation) != target.stamp {
                return None;
            }
            let kind = if target.kind == kithscope_kube::Kind::Deployments {
                "Deployment"
            } else {
                "Pod"
            };
            let group = if target.kind == kithscope_kube::Kind::Deployments {
                "apps"
            } else {
                ""
            };
            let resource = s
                .catalogue
                .iter()
                .map(|(_, r)| r)
                .find(|r| r.kind == kind && r.group == group && r.version == "v1")?
                .clone();
            Some((
                connection,
                api::ResourceTarget {
                    stamp: target.stamp.clone(),
                    resource,
                    namespace: Some(target.namespace.clone()),
                    name: target.name.clone(),
                    uid: target.uid.clone(),
                },
            ))
        })
    }
    pub fn view(self) -> ResourceWorkflowView {
        self.revision.get();
        let document = self.document();
        self.data.with(|s| {
            let page = s.page();
            let volatile = s.inspector_open.then_some(s.volatile.as_ref()).flatten();
            let section = s.document_section().or_else(|| {
                (s.section == "data")
                    .then(|| page.and_then(|p| p.sections.get("document")))
                    .flatten()
            });
            let edit = s.edit.as_ref();
            let selected_type = s
                .catalogue
                .iter()
                .find(|(id, _)| Some(*id) == s.selected_type);
            let type_view = |(id, r): &(u32, api::ResourceType)| ResourceTypeView {
                id: *id,
                group: r.group.clone(),
                version: r.version.clone(),
                plural: r.plural.clone(),
                kind: r.kind.clone(),
                namespaced: r.namespaced,
                creatable: r.supports("create"),
                preferred: s
                    .discovery
                    .as_ref()
                    .and_then(|d| d.preferred_versions.get(&r.group))
                    == Some(&r.version),
            };
            ResourceWorkflowView {
                connection: s
                    .connection
                    .as_ref()
                    .map_or("Disconnected".into(), |c| c.context.to_string()),
                state: s.state.clone(),
                message: s.message.clone(),
                list_trust: list_trust(
                    &s.state,
                    s.rows.total,
                    s.confirmed
                        .filter(|(generation, _)| *generation == s.generation)
                        .map(|(_, at)| at),
                ),
                catalogue: s
                    .catalogue
                    .iter()
                    .skip(s.catalogue_offset)
                    .take(PAGE_ROWS)
                    .map(type_view)
                    .collect(),
                navigation_types: s
                    .catalogue
                    .iter()
                    .filter(|(_, r)| built_in_group(&r.group))
                    .take(256)
                    .map(type_view)
                    .collect(),
                catalogue_search: s.catalogue_search.clone(),
                catalogue_scope: match s.catalogue_scope {
                    Some(true) => "namespaced",
                    Some(false) => "cluster",
                    None => "all",
                }
                .into(),
                results_offset: s.results_offset as u32,
                catalogue_results: s
                    .matches
                    .iter()
                    .skip(s.results_offset)
                    .take(PAGE_ROWS)
                    .filter_map(|i| s.catalogue.get(*i))
                    .map(type_view)
                    .collect(),
                catalogue_matches: s.matches.len() as u32,
                catalogue_offset: s.catalogue_offset as u32,
                catalogue_total: s.catalogue.len() as u32,
                catalogue_generation: s.discovery_generation,
                canonical_event_type: canonical_event_type(&s.catalogue),
                selected_type: s.selected_type,
                selected_resource: selected_type.map(type_view),
                namespaces: s
                    .list_namespaces(selected_type.is_some_and(|(_, resource)| resource.namespaced))
                    .to_vec(),
                search: s.query.search.clone(),
                sort: s.query.sort.clone(),
                descending: s.query.descending,
                row_total: s.rows.total as u32,
                known_total: (s.state == "Loading" && s.rows.rows.is_empty())
                    .then(|| s.known_total())
                    .flatten(),
                row_offset: s.rows.offset as u32,
                loading: s.state == "Loading" && s.rows.rows.is_empty(),
                refreshing: s.state == "Loading" && !s.rows.rows.is_empty(),
                selected_row: s.selected_row,
                inspector: s.inspector_open,
                inspector_width: 0.,
                pages: s.pages.iter().map(Page::summary).collect(),
                active_page: s.active_page,
                resource: page
                    .map(|p| {
                        // A Flux object offers Suspend or Resume as it is now:
                        // its live list row, else its fetched document.
                        let suspended = s
                            .rows
                            .rows
                            .iter()
                            .find(|r| r.uid == p.target.uid)
                            .map(|r| r.operation_toggled)
                            .or_else(|| p.sections.get("document").and_then(|d| d.suspended))
                            .unwrap_or(false);
                        WorkflowPageView {
                            actions: crate::resource_operations::actions(&p.target.resource)
                                .into_iter()
                                .filter(|_| !p.target.uid.is_empty())
                                .map(|a| a.label(suspended).to_owned())
                                .collect(),
                            ..p.summary()
                        }
                    })
                    .or_else(|| volatile.map(|p| p.summary.clone()))
                    .map(|mut summary| {
                        // The inspector repeats the list row's health summary.
                        if let Some(row) = s.rows.rows.iter().find(|r| {
                            (!summary.uid.is_empty() && r.uid == summary.uid)
                                || (summary.uid.is_empty()
                                    && r.name == summary.title
                                    && r.namespace == summary.namespace)
                        }) {
                            summary.health_detail = row.summary.clone();
                        }
                        summary
                    }),
                draft_target: edit.map(|e| WorkflowPageView {
                    id: 0,
                    title: e.target.name.clone(),
                    kind: e.target.resource.kind.clone(),
                    namespace: e.target.namespace.clone().unwrap_or_default(),
                    uid: e.target.uid.clone(),
                    origin: e.connection.context.to_string(),
                    ..Default::default()
                }),
                section: s.section.clone(),
                facts: if s.section == "relationships" {
                    section.map_or_else(Vec::new, |d| d.facts.clone())
                } else {
                    page.map_or_else(
                        || volatile.map_or_else(Vec::new, |p| p.facts.clone()),
                        |p| p.facts.clone(),
                    )
                },
                detail: page.map_or_else(
                    || volatile.map_or_else(Default::default, |p| p.detail.clone()),
                    |p| {
                        let detail =
                            with_node_usage(p.detail.clone(), &p.target.uid, s.node_usage.as_ref());
                        // A workload in the current rows leads with its Pods' sum.
                        let sum = s
                            .workload_metrics
                            .as_ref()
                            .filter(|m| {
                                sums_pod_usage(&p.target.resource)
                                    && s.connection
                                        .as_ref()
                                        .is_some_and(|k| *k.id == *m.connection)
                            })
                            .and_then(|m| {
                                let row = s.rows.rows.iter().find(|r| r.uid == p.target.uid)?;
                                workload_usage(m, row)
                            });
                        with_workload_usage(detail, sum)
                    },
                ),
                references: page.map_or_else(Vec::new, |p| {
                    p.references
                        .iter()
                        .take(PAGE_ROWS)
                        .map(|r| r.view.clone())
                        .collect()
                }),
                managed: page.map_or_else(Vec::new, |p| {
                    p.managed
                        .iter()
                        .take(crate::gitops_overview::MAX_MANAGED)
                        .map(|r| r.view.clone())
                        .collect()
                }),
                managed_total: page
                    .and_then(|p| p.sections.get("document"))
                    .map_or(0, |d| d.managed_total as u32),
                section_state: section.map_or("Unavailable".into(), |d| d.state.clone()),
                section_message: section.map_or(String::new(), |d| d.message.clone()),
                document_failure: page
                    .and_then(|p| p.sections.get("document"))
                    .filter(|d| d.failed)
                    .map_or_else(String::new, |d| d.message.clone()),
                events: if s.section == "events" {
                    section.map_or_else(Vec::new, |d| {
                        d.events.iter().map(|e| e.view.clone()).collect()
                    })
                } else {
                    Vec::new()
                },
                event_count: page
                    .and_then(|p| p.sections.get("events"))
                    .filter(|d| d.state == "Ready")
                    .map(|d| d.events.len() as u32),
                values_hidden: page.is_some_and(|p| p.protected() && !p.revealed),
                data_supported: page.is_some_and(Page::protected),
                data_keys: page.and_then(|p| p.sections.get("document")).map_or_else(
                    Vec::new,
                    |d| {
                        d.keys
                            .iter()
                            .enumerate()
                            .map(|(i, k)| WorkflowDataKeyView {
                                id: i as u32 + 1,
                                name: k.name.clone(),
                                source: k.source.clone(),
                                size: if k.source == "data" {
                                    k.bytes.map_or_else(
                                        || "Size unavailable".into(),
                                        |n| format!("{n} bytes"),
                                    )
                                } else {
                                    k.summary()
                                },
                            })
                            .collect()
                    },
                ),
                selected_data_key: page
                    .and_then(|p| p.sections.get("data"))
                    .and_then(|d| d.selected_key),
                data_key_visible: page
                    .and_then(|p| p.sections.get("data"))
                    .is_some_and(|d| d.revealed && d.state == "Ready"),
                schema: page
                    .and_then(|p| p.sections.get("schema"))
                    .map_or_else(Default::default, |d| d.schema.clone()),
                instances_type: s.instances_type(),
                can_edit: page.is_some_and(|p| {
                    (!p.protected() || p.revealed)
                        && p.target.resource.supports("update")
                        && p.sections.get("document").is_some_and(|d| {
                            d.state == "Ready"
                                && !d.failed
                                && if s.format == "json" {
                                    d.json.len() <= MAX_EDIT
                                } else {
                                    d.yaml.len() <= MAX_EDIT
                                }
                        })
                }),
                editing: edit.is_some_and(|e| e.visible),
                review: edit.is_some_and(|e| e.review.is_some()),
                busy: edit.is_some_and(|e| e.busy),
                edit_state: edit.map_or("draft".into(), |e| e.state.clone()),
                edit_dirty: edit.is_some_and(Edit::should_keep),
                observation_required: edit.is_some_and(|e| e.observation_required),
                edit_message: edit.map_or(String::new(), |e| e.message.clone()),
                review_summary: edit
                    .filter(|e| e.preview.is_some())
                    .map_or(String::new(), |e| {
                        if e.create {
                            return e
                                .review
                                .as_ref()
                                .map_or(String::new(), |r| r.summary.clone());
                        }
                        format!(
                            "Replace {} {} / {} · original UID {}\n{}",
                            e.target.resource.kind,
                            e.target.namespace.as_deref().unwrap_or("<cluster>"),
                            e.target.name,
                            e.target.uid,
                            e.review.as_ref().map_or("", |r| r.summary.as_str())
                        )
                    }),
                document_format: edit
                    .filter(|e| e.visible)
                    .map_or(document.format, |e| e.format.clone()),
                document_offset: document.offset as u32,
                document_total: document.total as u32,
                document_next_offset: document.next_offset.map(|v| v as u32),
                recent: s.connection.as_ref().map_or(vec![], |c| {
                    crate::recent::list(&c.context)
                        .into_iter()
                        .map(|e| RecentResourceView {
                            api_version: if e.group.is_empty() {
                                e.version
                            } else {
                                format!("{}/{}", e.group, e.version)
                            },
                            uid: e.uid,
                            kind: e.kind,
                            name: e.name,
                            namespace: e.namespace.unwrap_or_default(),
                            seen: e.seen as f64,
                        })
                        .collect()
                }),
                creating: edit.is_some_and(|e| e.create),
                server_defaults: edit
                    .filter(|e| e.create && e.review.is_some())
                    .map_or(String::new(), |e| e.server_defaults.clone()),
                summary: s.summary.clone(),
                warnings: s.warnings.clone(),
                attention: s.attention.clone(),
                reveal: s.revealed,
                logs: s.logs_opened,
            }
        })
    }
    pub fn dispatch(self, command: ResourceWorkflowCommand) {
        if !self.data.with(|s| {
            if command.sequence <= s.last_command {
                return false;
            }
            s.last_command = command.sequence;
            true
        }) {
            return;
        }
        self.native_command(command);
    }
    /// Native widget intent does not consume the independently ordered TSX sequence.
    pub fn native_command(self, command: ResourceWorkflowCommand) {
        if command.text.as_ref().is_some_and(|v| v.len() > 4096)
            || command.value.as_ref().is_some_and(|v| v.len() > 4096)
            || command
                .namespaces
                .as_ref()
                .is_some_and(|v| v.len() > 32 || v.iter().any(|n| !valid_namespace(n)))
        {
            self.data.with(|s| {
                s.message =
                    "Resource command exceeds its input bounds or has an invalid namespace.".into()
            });
            self.changed();
            return;
        }
        use ResourceWorkflowAction::*;
        if matches!(
            command.action,
            ShowCatalogue
                | SelectType
                | SelectRow
                | ShowList
                | CloseInspector
                | SelectPage
                | ClosePage
                | RefreshPage
                | OpenRelated
                | OpenLink
                | OpenEvent
        ) || (command.action == SelectSection
            && self
                .data
                .with(|s| command.value.as_deref() != Some(s.section.as_str())))
        {
            self.mask_values();
        }
        match command.action {
            RefreshCatalogue => self.discover(),
            ShowCatalogue => {
                if let Some(scope) = command.value.as_deref() {
                    self.data
                        .with(|s| s.filter_catalogue(Some(scope), Some(String::new())));
                }
                self.close_ephemeral();
                self.stop_browser();
                self.cancel_owner(0);
                self.data.with(|s| {
                    if let Some(id) = s.selected_type {
                        s.type_views
                            .insert(id, (s.namespaces.clone(), s.query.clone(), s.row_offset));
                    }
                    s.selected_type = None;
                    if let Some(edit) = &mut s.edit {
                        edit.visible = false;
                    }
                    s.active_page = None;
                    s.generation = s.next_generation();
                    s.snapshot = None;
                    s.rows = Arc::default();
                    s.selected_row = None;
                    if let Some(discovery) = &s.discovery {
                        s.state = if discovery.failures.is_empty() {
                            "Ready"
                        } else {
                            "Degraded"
                        }
                        .into();
                        s.message = discovery
                            .failures
                            .iter()
                            .take(8)
                            .map(|failure| format!("{}: {}", failure.route, failure.error.message))
                            .collect::<Vec<_>>()
                            .join("\n");
                    }
                });
            }
            SearchCatalogue => self.data.with(|s| {
                if let Some(offset) = command.offset {
                    s.results_offset = (offset as usize).min(s.matches.len().saturating_sub(1))
                        / PAGE_ROWS
                        * PAGE_ROWS;
                } else {
                    s.filter_catalogue(command.value.as_deref(), command.text);
                }
            }),
            CataloguePage => self.data.with(|s| {
                s.catalogue_offset =
                    (command.offset.unwrap_or(0) as usize).min(s.catalogue.len().saturating_sub(1))
            }),
            SelectType => {
                let accepted = self.data.with(|s| {
                    let Some((id, r)) = s
                        .catalogue
                        .iter()
                        .find(|(id, _)| Some(*id) == command.id)
                        .cloned()
                    else {
                        return false;
                    };
                    if let Some(old) = s.selected_type {
                        s.type_views
                            .insert(old, (s.namespaces.clone(), s.query.clone(), s.row_offset));
                    }
                    if s.type_views.len() > 128
                        && let Some(old) = s.type_views.keys().next().copied()
                    {
                        s.type_views.remove(&old);
                    }
                    s.selected_type = Some(id);
                    let (ns, mut query, offset) =
                        s.type_views.get(&id).cloned().unwrap_or_default();
                    // A kind's first visit starts with its own order (Events newest first).
                    if !s.type_views.contains_key(&id)
                        && let Some(sort) =
                            kithscope_kube::columns::cluster::default_sort(&r.group, &r.kind)
                    {
                        query.sort = sort.into();
                    }
                    s.query = query;
                    s.row_offset = if !r.namespaced || ns == s.namespaces {
                        offset
                    } else {
                        0
                    };
                    if let Some(edit) = &mut s.edit {
                        edit.visible = false;
                    }
                    s.active_page = None;
                    true
                });
                if accepted {
                    self.subscribe();
                }
            }
            SetNamespaces => self.set_namespaces(command.namespaces.unwrap_or_default()),
            SetSearch => {
                self.data.with(|s| {
                    s.query.search = command.text.or(command.value).unwrap_or_default();
                    s.row_offset = 0;
                });
                self.subscribe();
            }
            SortNodes => self.data.with(|s| {
                let key = command.value.unwrap_or_default();
                if !matches!(key.as_str(), "" | "name" | "cpu" | "memory") {
                    return;
                }
                s.summary.node_sort = key;
                s.summary.node_descending = command.enabled.unwrap_or(false);
                let nodes = s
                    .node_ranks
                    .visible(&s.summary.node_sort, s.summary.node_descending);
                if !nodes.is_empty() {
                    s.summary.node_usage = nodes;
                }
            }),
            SetSort => {
                let key = command.value.unwrap_or_default();
                let changed = self.data.with(|s| {
                    let Some(r) = s.selected_resource() else {
                        return false;
                    };
                    let valid = match key.as_str() {
                        ""
                        | "/metadata/name"
                        | "/metadata/namespace"
                        | "/metadata/creationTimestamp"
                        | "summary" => true,
                        "health" => service::reports_health(&r.group, &r.kind),
                        "cpu" | "memory" => {
                            sums_pod_usage(&r)
                                || r.group.is_empty() && matches!(r.kind.as_str(), "Pod" | "Node")
                        }
                        _ => {
                            kithscope_kube::columns::sortable(&r.group, &r.kind, &key)
                                || s.printer(&r).flatten().is_some_and(|p| p.sortable(&key))
                        }
                    };
                    if !valid {
                        return false;
                    }
                    s.query.descending = !key.is_empty() && command.enabled.unwrap_or(false);
                    s.query.sort = if key.is_empty() {
                        kithscope_kube::columns::cluster::default_sort(&r.group, &r.kind)
                            .unwrap_or_default()
                            .into()
                    } else {
                        key
                    };
                    s.row_offset = 0;
                    s.order = None;
                    s.listed = Some((s.list_key(&r), r));
                    true
                });
                if changed {
                    self.project();
                }
            }
            RowPage => {
                let changed = self.data.with(|s| {
                    let offset = command.offset.unwrap_or(0) as usize;
                    if offset == s.row_offset {
                        return false;
                    }
                    s.row_offset = offset;
                    true
                });
                if changed {
                    self.project();
                }
            }
            SelectRow => {
                if let Some(id) = command.id {
                    let revision = self.rows().revision;
                    self.select_row(id, revision);
                }
            }
            OpenSelected => self.retain_selected(),
            ShowList => {
                self.data.with(|s| {
                    s.active_page = None;
                    if let Some(edit) = &mut s.edit {
                        edit.visible = false;
                    }
                });
                // An inspector that went stale behind a resource tab reads again.
                if self.data.with(|s| s.inspector_open) {
                    self.load_section(false);
                }
            }
            CloseInspector => {
                let ids = self.data.with(|s| {
                    s.inspector_open = false;
                    [
                        s.inspector.take().map(|p| p.id),
                        s.volatile.take().map(|p| p.summary.id),
                    ]
                });
                for id in ids.into_iter().flatten() {
                    self.cancel_owner(id);
                }
            }
            SelectPage => {
                let accepted = self.data.with(|s| {
                    if s.pages.iter().any(|p| Some(p.id) == command.id) {
                        // The tab selection and hiding the retained draft must
                        // land together, even when TSX batches two actions.
                        s.active_page = command.id;
                        if let Some(edit) = &mut s.edit {
                            edit.visible = false;
                        }
                        s.document_offset = 0;
                        true
                    } else {
                        false
                    }
                });
                if accepted {
                    self.load_section(false);
                }
            }
            ClosePage => {
                if let Some(id) = command.id {
                    self.cancel_owner(id);
                    self.data.with(|s| {
                        s.pages.retain(|p| p.id != id);
                        if s.active_page == Some(id) {
                            s.active_page = None;
                        }
                    });
                }
            }
            RefreshPage => self.refresh_page(),
            SelectSection => {
                let section = command.value.unwrap_or_default();
                if [
                    "overview",
                    "events",
                    "relationships",
                    "schema",
                    "document",
                    "data",
                ]
                .contains(&section.as_str())
                {
                    self.data.with(|s| {
                        s.section = section;
                        s.document_offset = 0;
                    });
                    self.load_section(false);
                }
            }
            OpenRelated => {
                if let Some(id) = command.id {
                    self.open_related(id);
                }
            }
            OpenLink => {
                if let Some(id) = command.id {
                    self.open_link(NamedBy::Field(id));
                }
            }
            OpenEvent => {
                if let Some(id) = command.id {
                    self.open_link(NamedBy::Event(id));
                }
            }
            RevealValues => self.load_section(true),
            RevealDataKey => {
                if command.id.is_some() {
                    self.select_data_key(command.id);
                }
                self.reveal_data_key();
            }
            HideDataKey => self.select_data_key(self.data.with(|s| {
                s.page()
                    .and_then(|p| p.sections.get("data"))
                    .and_then(|d| d.selected_key)
            })),
            SelectSchemaVersion => self.select_schema_version(command.value.unwrap_or_default()),
            BrowseInstances => {
                if let Some(id) = self.data.with(|s| s.instances_type()) {
                    self.native_command(ResourceWorkflowCommand {
                        action: SelectType,
                        id: Some(id),
                        ..Default::default()
                    });
                }
            }
            SetFormat => {
                let format = command.value.unwrap_or_default();
                if ["yaml", "json"].contains(&format.as_str()) {
                    self.set_format(format);
                }
            }
            DocumentPage => self
                .data
                .with(|s| s.document_offset = command.offset.unwrap_or(0) as usize),
            BeginEdit => self.begin_edit(),
            ReviewEdit => self.review_edit(),
            ApplyEdit => self.apply_edit(),
            ObserveEdit => self.observe_edit(),
            ReloadEdit => self.reload_edit(),
            DiscardEdit => {
                if !self.data.with(|s| s.edit.as_ref().is_some_and(|e| e.busy)) {
                    self.cancel_owner(u32::MAX);
                    self.data.with(|s| s.edit = None);
                }
            }
            HideEdit => self.data.with(|s| {
                if let Some(edit) = &mut s.edit {
                    edit.visible = false;
                }
            }),
            CloseEdit => self.data.with(|s| {
                if s.edit.as_ref().is_some_and(|e| !e.busy && !e.should_keep()) {
                    s.edit = None;
                    return;
                }
                if let Some(e) = &mut s.edit {
                    e.visible = false;
                }
            }),
            ListRecent => {}
            OpenRecent => self.open_recent(command.value.unwrap_or_default()),
            // The host starts it in the shared reviewed-operation dialog.
            Operate => {}
            WatchOverview => {
                if let Some(namespaces) = command.namespaces {
                    self.data.with(|s| s.overview_namespaces = namespaces);
                }
                self.watch_overview(command.enabled.unwrap_or(false))
            }
            PageAttention => self.data.with(|s| {
                s.attention.page = if command.value.as_deref() == Some("1") {
                    s.attention.page.saturating_add(1)
                } else {
                    s.attention.page.saturating_sub(1)
                };
                settle_overview(s);
            }),
            OpenAttention => self.open_attention(command.value.unwrap_or_default()),
            NewResource => self.new_resource(
                command.id,
                command.namespaces.and_then(|n| n.into_iter().next()),
            ),
            BackToDraft => self.data.with(|s| {
                if let Some(e) = &mut s.edit
                    && !e.busy
                {
                    e.review = None;
                    if e.state == "review" && !e.observation_required {
                        e.preview = None;
                        e.state = "draft".into();
                    }
                }
            }),
        }
        self.changed();
    }
    /// Applies the shared browsing scope to the generic list and its counts.
    pub(crate) fn set_namespaces(self, namespaces: Vec<String>) {
        let resubscribe = self.data.with(|s| {
            if s.namespaces == namespaces {
                return None;
            }
            s.namespaces = namespaces;
            let namespaced = s.selected_resource().is_some_and(|r| r.namespaced);
            if namespaced {
                s.row_offset = 0;
            }
            Some(namespaced)
        });
        let Some(resubscribe) = resubscribe else {
            return;
        };
        if resubscribe {
            self.mask_values();
            self.subscribe();
        }
        self.prefetch_counts();
        self.changed();
    }
    fn discover(self) {
        self.close_ephemeral();
        self.stop_browser();
        self.cancel_owner(0);
        self.cancel_owner(DISCOVERY_OWNER);
        self.data.with(|s| {
            s.generation = s.next_generation();
            s.parked = None;
            s.listed = None;
            s.snapshot = None;
            s.rows = Arc::default();
            s.selected_row = None;
            s.selected_type = None;
            s.clear_catalogue();
            s.catalogue_offset = 0;
        });
        self.counts_changed(None);
        let Some((connection, generation)) = self.data.with(|s| {
            let c = s.connection.clone()?;
            s.discovery_generation += 1;
            s.state = "Loading".into();
            Some((c, s.discovery_generation))
        }) else {
            return;
        };
        self.run(
            DISCOVERY_OWNER,
            async move { Ok(connection.discover_resources(generation).await) },
            move |c, result| {
                c.data.with(|s| {
                    if s.discovery_generation != generation {
                        return;
                    }
                    match result {
                        Ok(discovery) => {
                            s.catalogue.clear();
                            s.type_views.clear();
                            s.selected_type = None;
                            for resource in &discovery.resources {
                                if let Some(id) = s.id() {
                                    s.catalogue.push((id, resource.clone()));
                                }
                            }
                            s.filter_catalogue(None, None);
                            s.state = if discovery.failures.is_empty() {
                                "Ready"
                            } else {
                                "Degraded"
                            }
                            .into();
                            s.message = discovery
                                .failures
                                .iter()
                                .take(8)
                                .map(|f| format!("{}: {}", f.route, f.error.message))
                                .collect::<Vec<_>>()
                                .join("\n");
                            if discovery.resources.iter().any(|resource| {
                                resource.group == "authentication.k8s.io"
                                    && resource.version == "v1"
                                    && resource.plural == "selfsubjectreviews"
                                    && resource.kind == "SelfSubjectReview"
                                    && !resource.namespaced
                                    && resource.verbs.contains("create")
                            }) {
                                c.identity_review.set(Some(discovery.stamp.epoch));
                            }
                            s.discovery = Some(discovery);
                        }
                        Err(error) => {
                            s.state = "Failed".into();
                            s.message = error;
                        }
                    }
                });
                c.refresh_overview();
                c.prefetch_counts();
            },
        );
    }
    /// Counts the sidebar's kinds in the background after discovery and on a
    /// scope change, one request at a time on the connection's background lane
    /// (interactive requests never wait behind it), then again every minute.
    /// A kind that is denied or uncountable simply shows no count.
    fn prefetch_counts(self) {
        let Some((connection, types, namespaces, token, scope, reset)) = self.data.with(|s| {
            let connection = s.connection.clone()?;
            let scope = format!("{}|{}", connection.context, s.namespaces.join(","));
            let reset = s.counts_scope != scope;
            if reset {
                s.type_counts.clear();
                s.counts_scope = scope.clone();
            }
            s.counts_token += 1;
            let preferred = |r: &api::ResourceType| {
                s.discovery
                    .as_ref()
                    .and_then(|d| d.preferred_versions.get(&r.group))
                    == Some(&r.version)
            };
            let mut types = SIDEBAR_KINDS
                .iter()
                .filter_map(|(group, kind)| {
                    s.catalogue
                        .iter()
                        .filter(|(_, r)| r.group == *group && r.kind == *kind && r.supports("list"))
                        .min_by_key(|(_, r)| u8::from(!preferred(r)))
                        .map(|(id, r)| (*id, r.clone()))
                })
                .collect::<Vec<_>>();
            types.extend(
                s.catalogue
                    .iter()
                    .filter(|(_, r)| {
                        !built_in_group(&r.group) && r.supports("list") && preferred(r)
                    })
                    .take(COUNTED_CUSTOM_KINDS)
                    .map(|(id, r)| (*id, r.clone())),
            );
            Some((
                connection.background(),
                types,
                s.namespaces.clone(),
                s.counts_token,
                scope,
                reset,
            ))
        }) else {
            return;
        };
        if reset {
            self.counts_changed(None);
        }
        let c = self;
        c.owner.run(|| {
            spawn(async move {
                loop {
                    for (id, resource) in types.iter().cloned() {
                        if !c.data.with(|s| s.counts_token == token) {
                            return;
                        }
                        let (connection, namespaces) = (connection.clone(), namespaces.clone());
                        let task = c.runtime.with(|r| {
                            r.spawn(async move {
                                let scopes: Vec<Option<String>> =
                                    if namespaces.is_empty() || !resource.namespaced {
                                        vec![None]
                                    } else {
                                        namespaces.into_iter().take(8).map(Some).collect()
                                    };
                                let mut total = 0u64;
                                for scope in scopes {
                                    match connection
                                        .resource_count(&resource, scope.as_deref())
                                        .await
                                    {
                                        Ok(Some(n)) => total = total.saturating_add(n),
                                        _ => return None,
                                    }
                                }
                                Some(total)
                            })
                        });
                        let Ok(counted) = task.await else { return };
                        let Some((updated, refresh_list)) =
                            c.data.with(|s| s.apply_count(token, &scope, id, counted))
                        else {
                            return;
                        };
                        if updated {
                            c.counts_changed(Some(id));
                        }
                        if refresh_list {
                            c.changed();
                        }
                    }
                    timer(std::time::Duration::from_secs(60)).await;
                }
            })
        });
    }
    /// Overview's watches follow newly discovered types.
    fn refresh_overview(self) {
        if self.data.with(|s| s.overview_on) {
            self.watch_overview(true);
        }
    }
    fn subscribe(self) {
        self.close_ephemeral();
        // Returning to the parked list takes it out before the list being left
        // is parked in its place.
        let resume = self.data.with(|s| {
            let resource = s.selected_resource()?;
            let key = s.list_key(&resource);
            if s.parked
                .as_ref()
                .is_some_and(|p| p.key == key && p.resource == resource)
            {
                s.parked.take()
            } else {
                None
            }
        });
        // Park the list being left (still subscribed) before the browser stops,
        // unless it is very large.
        self.data.with(|s| {
            let leaving = s.subscription.take();
            let listed = s.listed.take();
            if let (Some(subscription), Some((key, resource))) = (leaving, listed)
                && s.snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.objects.len() <= PARK_LIMIT)
            {
                s.parked = Some(Parked {
                    key,
                    resource,
                    generation: s.generation,
                    subscription,
                    rows: s.rows.clone(),
                    row_offset: s.row_offset,
                });
            }
        });
        self.stop_browser();
        if let Some(parked) = resume {
            // Its live subscription, rows and generation (row targets keep
            // matching): no reload and no Loading state.
            self.cancel_owner(0);
            self.data.with(|s| {
                s.generation = parked.generation;
                s.rows = parked.rows.clone();
                s.row_offset = parked.row_offset;
                s.restored = false;
                s.selected_row = None;
                s.state = "Ready".into();
                s.message.clear();
                s.listed = Some((parked.key.clone(), parked.resource.clone()));
            });
            self.attach_subscription(parked.generation, parked.subscription, parked.resource);
            self.changed();
            return;
        }
        // Drop the old subscription immediately, but create only the latest query.
        // Aborting its lease releases the core permit asynchronously on the worker.
        self.cancel_owner(0);
        let Some(subscription) = self.data.with(|s| {
            let engine = s.engine.clone()?;
            let resource = s
                .catalogue
                .iter()
                .find(|(id, _)| Some(*id) == s.selected_type)?
                .1
                .clone();
            let key = s.list_key(&resource);
            s.listed = Some((key.clone(), resource.clone()));
            s.generation = s.next_generation();
            s.snapshot = None;
            s.order = None;
            s.selected_row = None;
            let generation = s.generation;
            s.rows = s
                .row_cache
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, rows)| {
                    Arc::new(RowPage {
                        generation,
                        ..(**rows).clone()
                    })
                })
                .unwrap_or_default();
            s.restored = !s.rows.rows.is_empty();
            s.state = "Loading".into();
            s.message.clear();
            let printer_known = s.printer(&resource).is_some();
            let namespaces = s.list_namespaces(resource.namespaced).to_vec();
            Some((
                engine,
                resource,
                namespaces,
                s.query.clone(),
                s.generation,
                printer_known,
            ))
        }) else {
            return;
        };
        let (engine, resource, ns, mut query, generation, printer_known) = subscription;
        // The subscription provides a stable base order. Presentation order
        // belongs to this browser, so clicks need no list/watch restart.
        query.sort.clear();
        query.descending = false;
        self.run(
            0,
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let subscription = engine
                    .subscribe(resource.clone(), ns, query, generation)
                    .map_err(|e| e.to_string())?;
                // A custom kind's printer columns, read once while its list
                // loads; a failed or slow read leaves Details and retries on the
                // next visit.
                let printer = if printer_known {
                    None
                } else {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        engine.connection().custom_columns(&resource),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(|p| p.map(Arc::new))
                };
                Ok((subscription, resource, printer))
            },
            move |c, result| {
                if !c.data.with(|s| s.generation == generation) {
                    return;
                }
                match result {
                    Err(error) => c.data.with(|s| {
                        s.state = "Failed".into();
                        s.message = error;
                    }),
                    Ok((subscription, resource, printer)) => {
                        if let Some(printer) = printer {
                            c.data.with(|s| s.remember_printer(&resource, printer));
                        }
                        c.attach_subscription(generation, subscription, resource)
                    }
                }
            },
        );
    }
    /// Projects a list subscription's snapshots into rows while it is the
    /// current one (fresh, or a recently used list kept live).
    fn attach_subscription(
        self,
        generation: u64,
        subscription: api::ResourceSubscription,
        resource: api::ResourceType,
    ) {
        let c = self;
        let mut receiver = subscription.receiver.clone();
        c.data.with(|s| s.subscription = Some(subscription));
        c.owner.run(|| {
            spawn(async move {
                loop {
                    if !c
                        .data
                        .with(|s| s.generation == generation && s.subscription.is_some())
                    {
                        break;
                    }
                    let snapshot = receiver.borrow_and_update().clone();
                    let (offset, projection, order) = c.data.with(|s| {
                        s.projection += 1;
                        // Only a new subscription answer confirms freshness.
                        // Paging and sorting project this same snapshot.
                        if matches!(snapshot.state, api::ResourceState::Ready) {
                            s.confirmed = Some((generation, crate::worker::now()));
                        }
                        s.snapshot = Some(snapshot.clone());
                        s.order = None;
                        (s.row_offset, s.projection, s.page_order())
                    });
                    let work_snapshot = snapshot.clone();
                    let work_resource = resource.clone();
                    let printer = c.data.with(|s| s.printer(&resource).flatten());
                    let now = c.clock.current();
                    let task = c.runtime.with(|r| {
                        r.spawn(async move {
                            project_page(
                                &work_snapshot,
                                &work_resource,
                                offset,
                                printer,
                                now,
                                order,
                            )
                        })
                    });
                    let id = c.next_job.get();
                    c.next_job.replace(id + 1);
                    c.jobs.with(|j| j.insert(id, (0, task.abort_handle())));
                    c.data.with(|s| s.browser_job = Some(id));
                    let result = task.await;
                    c.jobs.with(|j| j.remove(&id));
                    if !c
                        .data
                        .with(|s| s.generation == generation && s.subscription.is_some())
                    {
                        break;
                    }
                    if !c.data.with(|s| s.projection == projection) {
                        if receiver.changed().await.is_err() {
                            break;
                        }
                        continue;
                    }
                    match result {
                        Ok(Ok(page)) => {
                            c.install_rows(page);
                        }
                        Ok(Err(error)) => c.data.with(|s| {
                            s.state = "Failed".into();
                            s.message = error.to_string();
                        }),
                        Err(_) => break,
                    }
                    c.changed();
                    if receiver.changed().await.is_err() {
                        break;
                    }
                }
            })
        });
    }
    fn install_rows(
        self,
        Projected {
            page,
            order,
            printer,
            now,
            due,
        }: Projected,
    ) {
        let follow = self.data.with(|s| {
            if s.generation != page.stamp.generation {
                return None;
            }
            // Restored rows stay until this subscription's first complete list.
            if s.restored
                && page.rows.is_empty()
                && matches!(page.state, api::ResourceState::Loading)
            {
                return None;
            }
            s.restored = false;
            s.order = order;
            s.revision += 1;
            let old_uid = s
                .rows
                .rows
                .iter()
                .find(|r| Some(r.id) == s.selected_row)
                .map(|r| r.uid.clone());
            let rows = page
                .rows
                .into_iter()
                .filter_map(|r| {
                    Some(Row {
                        id: s.id()?,
                        name: r.name,
                        namespace: r.namespace.unwrap_or_default(),
                        uid: r.uid.unwrap_or_default(),
                        health: r.health.label().into(),
                        operation_toggled: r.operation_toggled,
                        summary: r.summary,
                        target: r.target,
                        allocatable_cpu_milli: r.allocatable_cpu_milli,
                        allocatable_memory_bytes: r.allocatable_memory_bytes,
                        selector: r.selector,
                        cells: r.cells,
                        tones: r.tones,
                        created: r.created,
                        version: r.version,
                    })
                })
                .collect::<Vec<_>>();
            let wanted = old_uid.or_else(|| {
                s.selected_uid
                    .as_ref()
                    .filter(|(_, generation)| *generation == s.generation)
                    .map(|(uid, _)| uid.clone())
            });
            s.selected_row =
                wanted.and_then(|uid| rows.iter().find(|r| r.uid == uid).map(|r| r.id));
            let (state, message) = match page.state {
                api::ResourceState::Loading => ("Loading", String::new()),
                api::ResourceState::Ready => ("Ready", String::new()),
                api::ResourceState::Stale(e) => ("Stale", e.to_string()),
                api::ResourceState::Degraded(e) => ("Degraded", e.to_string()),
                api::ResourceState::Failed(e) => ("Failed", e.to_string()),
            };
            let follow = s.inspector_follows(&rows);
            s.state = state.into();
            s.message = message;
            s.row_offset = page.offset;
            s.rows = Arc::new(RowPage {
                revision: s.revision,
                generation: s.generation,
                source_revision: page.revision,
                offset: page.offset,
                total: page.total,
                rows,
                printer,
                now,
                due,
            });
            if matches!(state, "Ready" | "Degraded" | "Stale")
                && let Some(resource) = s.selected_resource()
            {
                let key = s.list_key(&resource);
                let rows = s.rows.clone();
                s.row_cache.retain(|(k, _)| *k != key);
                s.row_cache.insert(0, (key, rows));
                s.row_cache.truncate(ROW_CACHE);
            }
            follow
        });
        match follow {
            Some(Follow::Now(id)) => {
                self.cancel_owner(id);
                self.load_section(false);
            }
            // Its own tag: neither the page's reads nor discovery cancel it.
            Some(Follow::Later(id, wait)) => {
                self.run(
                    FOLLOW_OWNER,
                    async move {
                        tokio::time::sleep(wait).await;
                        Ok(())
                    },
                    move |c, _| {
                        let due = c.data.with(|s| {
                            (s.follow_waiting == Some(id))
                                .then(|| s.follow_now(id))
                                .flatten()
                        });
                        if let Some(id) = due {
                            c.cancel_owner(id);
                            c.load_section(false);
                        }
                    },
                );
            }
            None => {}
        }
    }
    fn project(self) {
        let Some((snapshot, resource, offset, generation, projection, printer, order)) =
            self.data.with(|s| {
                s.projection += 1;
                let snapshot = s.snapshot.clone()?;
                let resource = s
                    .catalogue
                    .iter()
                    .find(|(id, _)| Some(*id) == s.selected_type)?
                    .1
                    .clone();
                let printer = s.printer(&resource).flatten();
                Some((
                    snapshot,
                    resource,
                    s.row_offset,
                    s.generation,
                    s.projection,
                    printer,
                    s.page_order(),
                ))
            })
        else {
            return;
        };
        let now = self.clock.current();
        self.run(
            0,
            async move {
                project_page(&snapshot, &resource, offset, printer, now, order)
                    .map_err(|e| e.to_string())
            },
            move |c, result| {
                if c.data
                    .with(|s| s.generation == generation && s.projection == projection)
                    && let Ok(page) = result
                {
                    c.install_rows(page);
                }
            },
        );
    }
    /// Advances the list's Age and relative cells while `shown`: the clock
    /// ticks when the first of them next reads differently, and the page
    /// re-formats; a hidden list neither ticks nor re-formats.
    pub(crate) fn follow_clock(self, shown: impl Fn() -> bool + Copy + 'static) {
        let clock = self.clock;
        clock.follow(move || shown().then(|| self.rows().due).flatten());
        effect(move || {
            let now = clock.now();
            if shown() {
                self.reformat(now);
            }
        });
    }
    /// Advances the shown Events cards' times while `shown` (the generic
    /// route is on screen), from the cards already held: no request.
    pub(crate) fn follow_events_clock(self, shown: impl Fn() -> bool + Copy + 'static) {
        let clock = self.clock;
        clock.follow(move || shown().then(|| self.events_due(clock.now())).flatten());
        effect(move || {
            let now = clock.now();
            if shown() {
                self.reformat_events(now);
            }
        });
    }
    /// When the shown Events section's first card time next reads differently.
    fn events_due(self, now: u64) -> Option<u64> {
        self.revision.get();
        self.data.with(|s| {
            let events = s.page()?.sections.get("events")?;
            if s.section != "events" || s.edit.as_ref().is_some_and(|e| e.visible) {
                return None;
            }
            crate::clock::earliest(
                events
                    .events
                    .iter()
                    .map(|e| e.seen.map(|seen| crate::clock::due(seen, now))),
            )
        })
    }
    /// The shown Events cards' times at `now`; an earlier `now` never moves
    /// them back.
    fn reformat_events(self, now: u64) {
        let changed = self.data.with(|s| {
            if s.section != "events" {
                return false;
            }
            let Some(id) = s.page().map(|p| p.id) else {
                return false;
            };
            let Some(events) = s.page_mut(id).and_then(|p| p.sections.get_mut("events")) else {
                return false;
            };
            if events.events_at >= now {
                return false;
            }
            events.events_at = now;
            let mut changed = false;
            for card in &mut events.events {
                let when = crate::resource_overview::event_when(card.seen, card.count, now);
                if card.view.when != when {
                    card.view.when = when;
                    changed = true;
                }
            }
            changed
        });
        if changed {
            self.changed();
        }
    }
    /// The shown page's relative times at `now`, re-formatted off the UI
    /// thread from the snapshot already held (no request). Any newer list,
    /// page or projection wins; rows keep their ids and the page its
    /// revision, so selection, an open row menu and scrolling stay.
    fn reformat(self, now: u64) {
        let Some((snapshot, resource, offset, generation, projection, printer, order)) =
            self.data.with(|s| {
                let rows = &s.rows;
                if rows.now >= now
                    || rows.rows.is_empty()
                    || rows.generation != s.generation
                    || s.restored
                {
                    return None;
                }
                let snapshot = s.snapshot.clone()?;
                if snapshot.revision != rows.source_revision || rows.offset != s.row_offset {
                    return None;
                }
                let resource = s.selected_resource()?;
                let printer = s.printer(&resource).flatten();
                Some((
                    snapshot,
                    resource,
                    rows.offset,
                    s.generation,
                    s.projection,
                    printer,
                    s.page_order(),
                ))
            })
        else {
            return;
        };
        self.run(
            0,
            async move {
                project_page(&snapshot, &resource, offset, printer, now, order)
                    .map_err(|e| e.to_string())
            },
            move |c, result| {
                let Ok(Projected { page, now, due, .. }) = result else {
                    return;
                };
                c.data.with(|s| {
                    let current = &s.rows;
                    if s.generation != generation
                        || s.projection != projection
                        || current.generation != generation
                        || current.source_revision != page.revision
                        || current.offset != page.offset
                        || current.now >= now
                        || current.rows.len() != page.rows.len()
                        || current.rows.iter().zip(&page.rows).any(|(a, b)| {
                            a.uid != b.uid.as_deref().unwrap_or_default() || a.name != b.name
                        })
                    {
                        return;
                    }
                    let mut next = (**current).clone();
                    for (row, fresh) in next.rows.iter_mut().zip(page.rows) {
                        row.cells = fresh.cells;
                        row.tones = fresh.tones;
                    }
                    next.now = now;
                    next.due = due;
                    s.rows = Arc::new(next);
                });
            },
        );
    }
    pub(crate) fn clear_selection(self) {
        self.data.with(|s| {
            s.selected_row = None;
            s.selected_uid = None;
        });
        self.close_ephemeral();
        self.changed();
    }
    /// A native recycled row must carry its displayed projection revision.
    pub fn select_row(self, id: u32, page_revision: u64) {
        let volatile = self.data.with(|s| {
            if s.rows.revision != page_revision || s.rows.generation != s.generation {
                return None;
            }
            let row = s.rows.rows.iter().find(|r| r.id == id)?;
            if row.target.is_some() {
                return None;
            }
            let resource = s
                .catalogue
                .iter()
                .find(|(key, _)| Some(*key) == s.selected_type)?
                .1
                .clone();
            if !resource.volatile() {
                return None;
            }
            Some((s.connection.clone()?, resource, row.clone()))
        });
        if let Some((connection, resource, row)) = volatile {
            self.open_volatile(connection, resource, row);
            self.changed();
            return;
        }
        let next = self.data.with(|s| {
            if s.rows.revision != page_revision || s.rows.generation != s.generation {
                return None;
            }
            let row = s.rows.rows.iter().find(|r| r.id == id)?;
            let Some(target) = row.target.clone() else {
                s.message = "This API object has no persistent UID and is read-only.".into();
                return None;
            };
            let uid = row.uid.clone();
            let connection = s.connection_for(&target.stamp)?;
            s.selected_row = Some(id);
            s.selected_uid = Some((uid, s.generation));
            Some((connection, target, s.discovery.clone()))
        });
        if let Some((connection, target, discovery)) = next {
            self.open_inspector(connection, target, discovery);
        }
        self.changed();
    }
    fn open_inspector(
        self,
        connection: Connection,
        target: api::ResourceTarget,
        discovery: Option<api::DiscoverySnapshot>,
    ) {
        if self.data.with(|s| {
            s.inspector_open
                && s.inspector.as_ref().is_some_and(|p| {
                    same_target(&p.target, &target) && p.connection.stamp(0) == connection.stamp(0)
                })
        }) {
            return;
        }
        let old_volatile = self.data.with(|s| s.volatile.take().map(|p| p.summary.id));
        if let Some(id) = old_volatile {
            self.cancel_owner(id);
        }
        let old = self.data.with(|s| s.inspector.take().map(|p| p.id));
        if let Some(id) = old {
            self.cancel_owner(id);
        }
        crate::recent::record(
            &connection.context,
            &target.resource,
            target.namespace.as_deref(),
            &target.name,
            &target.uid,
        );
        self.data.with(|s| {
            if let Some(id) = s.id() {
                let was_open = s.inspector_open;
                s.inspector = Some(Page {
                    id,
                    connection,
                    target,
                    discovery,
                    generation: 1,
                    sections: BTreeMap::new(),
                    references: vec![],
                    managed: vec![],
                    facts: vec![],
                    detail: Default::default(),
                    revealed: false,
                });
                s.inspector_open = true;
                s.active_page = None;
                if !was_open {
                    s.section = "overview".into();
                }
                s.document_offset = 0;
            }
        });
        self.load_section(false);
    }
    fn retain_selected(self) {
        let cancelled = self.data.with(|s| {
            let page = s.inspector.clone()?;
            if let Some(existing) = s
                .pages
                .iter()
                .find(|p| same_target(&p.target, &page.target))
            {
                s.active_page = Some(existing.id);
                s.inspector_open = false;
                s.inspector = None;
                return Some(page.id);
            }
            if s.pages.len() >= MAX_PAGES {
                s.message = "Close a resource tab before opening another (12 open).".into();
                return None;
            }
            s.active_page = Some(page.id);
            s.pages.push(page);
            s.inspector = None;
            s.inspector_open = false;
            None
        });
        if let Some(id) = cancelled {
            self.cancel_owner(id);
        }
        if self.data.with(|s| s.active_page.is_some()) {
            self.load_section(false);
        }
    }
    /// Resolves a resource an Overview field or Events card names on the
    /// shown resource's connection (UID-checked when it knows the UID), then
    /// inspects it.
    fn open_link(self, named: NamedBy) {
        let next = self.data.with(|s| {
            let page = s.page()?;
            let link = match named {
                NamedBy::Field(id) => page
                    .detail
                    .links
                    .get(usize::try_from(id).ok()?.checked_sub(1)?)?
                    .clone(),
                NamedBy::Event(id) => page
                    .sections
                    .get("events")
                    .filter(|d| d.state == "Ready")?
                    .events
                    .get(usize::try_from(id).ok()?.checked_sub(1)?)?
                    .link
                    .clone()?,
            };
            let events = page.sections.get("events").map(|d| d.request);
            let (group, _) = link
                .api_version
                .split_once('/')
                .unwrap_or(("", &link.api_version));
            let discovery = page.discovery.clone()?;
            let resource = discovery
                .resources
                .iter()
                .filter(|r| r.group == group && r.kind == link.kind && r.supports("get"))
                .max_by_key(|r| discovery.preferred_versions.get(&r.group) == Some(&r.version))
                .cloned()?;
            Some((
                page.id,
                page.generation,
                page.connection.clone(),
                Some(discovery),
                resource,
                link,
                (page.target.stamp.generation, events),
            ))
        });
        let Some((
            page_id,
            page_generation,
            connection,
            discovery,
            resource,
            link,
            (generation, events),
        )) = next
        else {
            return;
        };
        self.run(
            page_id,
            async move {
                let namespace = (resource.namespaced && !link.namespace.is_empty())
                    .then_some(link.namespace.as_str());
                connection
                    .resolve_reference(
                        &resource,
                        namespace,
                        &link.name,
                        (!link.uid.is_empty()).then_some(link.uid.as_str()),
                        generation,
                    )
                    .await
                    .map(|target| (connection, target))
                    .map_err(|e| e.to_string())
            },
            move |c, result| {
                // A failure stays beside the field or card that named it.
                let open = c.data.with(|s| {
                    let page = s
                        .page_mut(page_id)
                        .filter(|p| p.generation == page_generation)?;
                    let error = match named {
                        NamedBy::Field(id) => {
                            &mut page.detail.links.get_mut(id as usize - 1)?.error
                        }
                        // Only the cards that were clicked: a reload replaces them.
                        NamedBy::Event(id) => {
                            &mut page
                                .sections
                                .get_mut("events")
                                .filter(|d| Some(d.request) == events)?
                                .events
                                .get_mut(id as usize - 1)?
                                .view
                                .error
                        }
                    };
                    match result {
                        Ok(found) => {
                            error.clear();
                            Some(found)
                        }
                        Err(message) => {
                            *error = crate::detail_model::text(&message);
                            None
                        }
                    }
                });
                if let Some((connection, target)) = open {
                    c.open_inspector(connection, target, discovery);
                }
            },
        );
    }
    fn open_related(self, id: u32) {
        enum Next {
            Open(
                Connection,
                api::ResourceTarget,
                Option<api::DiscoverySnapshot>,
            ),
            /// A managed resource resolves to its current UID on this connection first.
            Resolve {
                page: (u32, u64),
                connection: Connection,
                discovery: Option<api::DiscoverySnapshot>,
                resource: api::ResourceType,
                namespace: Option<String>,
                name: String,
                uid: Option<String>,
                generation: u64,
            },
        }
        let next = self.data.with(|s| {
            let page = s.page()?;
            let reference = page
                .references
                .iter()
                .chain(page.managed.iter())
                .find(|r| r.view.id == id)?;
            if let Some(target) = &reference.target {
                return Some(Next::Open(
                    page.connection.clone(),
                    target.clone(),
                    page.discovery.clone(),
                ));
            }
            let (resource, uid) = reference.pending.clone()?;
            Some(Next::Resolve {
                page: (page.id, page.generation),
                connection: page.connection.clone(),
                discovery: page.discovery.clone(),
                resource,
                namespace: (!reference.view.namespace.is_empty())
                    .then(|| reference.view.namespace.clone()),
                name: reference.view.name.clone(),
                uid,
                generation: page.target.stamp.generation,
            })
        });
        match next {
            Some(Next::Open(connection, target, discovery)) => {
                self.open_inspector(connection, target, discovery);
            }
            Some(Next::Resolve {
                page: (page_id, page_generation),
                connection,
                discovery,
                resource,
                namespace,
                name,
                uid,
                generation,
            }) => {
                self.run(
                    page_id,
                    async move {
                        connection
                            .resolve_reference(
                                &resource,
                                namespace.as_deref(),
                                &name,
                                uid.as_deref(),
                                generation,
                            )
                            .await
                            .map(|target| (connection, target))
                            .map_err(|e| e.to_string())
                    },
                    move |c, result| {
                        let open = c.data.with(|s| {
                            let page = s
                                .page_mut(page_id)
                                .filter(|p| p.generation == page_generation)?;
                            let reference = page.managed.iter_mut().find(|r| r.view.id == id)?;
                            match result {
                                Ok((connection, target)) => {
                                    reference.target = Some(target.clone());
                                    reference.view.error.clear();
                                    Some((connection, target))
                                }
                                Err(error) => {
                                    reference.view.error = error;
                                    None
                                }
                            }
                        });
                        if let Some((connection, target)) = open {
                            c.open_inspector(connection, target, discovery);
                        }
                    },
                );
            }
            None => {}
        }
    }
    /// Opens a Recent resource in a tab, on the type the cluster serves now.
    fn open_recent(self, uid: String) {
        let next = self.data.with(|s| {
            let connection = s.connection.clone()?;
            let entry = crate::recent::list(&connection.context)
                .into_iter()
                .find(|e| e.uid == uid)?;
            let Some(resource) = s
                .catalogue
                .iter()
                .map(|(_, r)| r)
                .filter(|r| r.group == entry.group && r.kind == entry.kind && r.supports("get"))
                .min_by_key(|r| u8::from(r.version != entry.version))
                .cloned()
            else {
                s.message = format!("{} is not served by {}.", entry.kind, connection.context);
                return None;
            };
            Some((
                api::ResourceTarget {
                    stamp: connection.stamp(s.generation),
                    resource,
                    namespace: entry.namespace,
                    name: entry.name,
                    uid: entry.uid,
                },
                connection,
                s.discovery.clone(),
            ))
        });
        if let Some((target, connection, discovery)) = next {
            self.open_page(connection, target, discovery);
        }
    }
    /// Opens a resource straight into a tab.
    fn open_page(
        self,
        connection: Connection,
        target: api::ResourceTarget,
        discovery: Option<api::DiscoverySnapshot>,
    ) {
        self.data.with(|s| s.inspector_open = false);
        self.open_inspector(connection, target, discovery);
        self.retain_selected();
    }
    /// A create draft from a template for the type, in its namespace. An open
    /// draft is shown instead; only one is kept.
    fn new_resource(self, id: Option<u32>, namespace: Option<String>) {
        if self.data.with(|s| {
            let Some(e) = &mut s.edit else {
                return false;
            };
            e.visible = true;
            if !e.create {
                e.message = "Apply or discard this draft before creating a resource.".into();
            }
            true
        }) {
            return;
        }
        self.data.with(|s| {
            let Some(connection) = s.connection.clone() else {
                s.message = "Connect a cluster to create a resource.".into();
                return;
            };
            let Some(generation) = s.id().map(u64::from) else {
                return;
            };
            let resource = id
                .and_then(|id| s.catalogue.iter().find(|(key, _)| *key == id))
                .map(|(_, r)| r.clone());
            let namespace = namespace
                .filter(|n| valid_namespace(n))
                .unwrap_or_else(|| "default".into());
            let text = crate::templates::template(resource.as_ref(), &namespace);
            let resource = resource.unwrap_or_default();
            s.edit = Some(Edit {
                target: api::ResourceTarget {
                    stamp: connection.stamp(0),
                    namespace: Some(namespace),
                    resource,
                    name: String::new(),
                    uid: String::new(),
                },
                connection,
                generation,
                revision: 0,
                base: text.clone(),
                text,
                retained: String::new(),
                format: "yaml".into(),
                preview: None,
                review: None,
                visible: true,
                busy: false,
                message: String::new(),
                state: "draft".into(),
                observation_required: false,
                create: true,
                server_defaults: String::new(),
            });
        });
    }
    fn refresh_page(self) {
        if self
            .data
            .with(|s| s.page().is_none() && s.volatile.is_some())
        {
            self.data.with(|s| {
                if let Some(p) = &mut s.volatile {
                    p.generation += 1;
                    keep_for_refresh(&mut p.sections);
                }
            });
            self.load_volatile();
            return;
        }
        let id = self.data.with(|s| s.page().map(|p| p.id));
        if let Some(id) = id {
            self.cancel_owner(id);
            self.data.with(|s| {
                if let Some(p) = s.page_mut(id) {
                    p.generation += 1;
                    // Revealed values are hidden again; everything else stays
                    // on screen until its new read lands.
                    p.mask();
                    keep_for_refresh(&mut p.sections);
                }
            });
            self.load_section(false);
        }
    }
    fn select_schema_version(self, version: String) {
        let next = self.data.with(|s| {
            if s.section != "schema" {
                return None;
            }
            let page = s.page()?;
            let schema = page.sections.get("schema")?;
            if !schema.schema.versions.iter().any(|v| v.name == version) {
                return None;
            }
            let value = schema.value.clone()?;
            let id = page.id;
            let generation = page.generation;
            let request = s.id()?;
            let section = s.page_mut(id)?.sections.get_mut("schema")?;
            section.request = request;
            section.state = "Loading".into();
            Some((id, generation, request, value))
        });
        let Some((id, generation, request, value)) = next else {
            return;
        };
        self.run(
            id,
            async move { Ok(crate::detail_model::schema::project(&value, Some(&version))) },
            move |c, result| {
                c.data.with(|s| {
                    let Some(page) = s.page_mut(id).filter(|p| p.generation == generation) else {
                        return;
                    };
                    let Some(section) = page
                        .sections
                        .get_mut("schema")
                        .filter(|d| d.request == request)
                    else {
                        return;
                    };
                    match result {
                        Ok(model) => {
                            section.schema = model;
                            section.state = "Ready".into();
                        }
                        Err(error) => {
                            section.state = "Failed".into();
                            section.message = error;
                        }
                    }
                });
            },
        );
    }
    fn select_data_key(self, id: Option<u32>) {
        self.data.with(|s| {
            if s.section != "data" {
                return;
            }
            let Some(page_id) = s.page().filter(|p| p.protected()).map(|p| p.id) else {
                return;
            };
            let Some(page) = s.page_mut(page_id) else {
                return;
            };
            let selected = id.filter(|id| {
                *id > 0
                    && page
                        .sections
                        .get("document")
                        .is_some_and(|d| (*id as usize) <= d.keys.len())
            });
            page.sections.insert(
                "data".into(),
                Section {
                    state: "Ready".into(),
                    selected_key: selected,
                    message: if selected.is_some() {
                        "Value hidden. Reveal this key to inspect its content."
                    } else {
                        "Choose a key to inspect."
                    }
                    .into(),
                    ..Default::default()
                },
            );
            s.document_offset = 0;
        });
    }
    fn reveal_data_key(self) {
        let next = self.data.with(|s| {
            if s.section != "data" {
                return None;
            }
            let page = s.page().filter(|p| p.protected())?;
            let selected = page.sections.get("data")?.selected_key?;
            let key = page
                .sections
                .get("document")?
                .keys
                .get(selected.checked_sub(1)? as usize)?
                .clone();
            let page = page.clone();
            let request = s.id()?;
            s.page_mut(page.id)?.sections.insert(
                "data".into(),
                Section {
                    state: "Loading".into(),
                    request,
                    selected_key: Some(selected),
                    ..Default::default()
                },
            );
            s.document_offset = 0;
            Some((page, key, selected, request))
        });
        let Some((page, key, selected, request)) = next else {
            return;
        };
        let id = page.id;
        let generation = page.generation;
        self.run(id, async move { page.connection.resource_data_key(&page.target, &key).await.map_err(|e|e.to_string()) }, move |c,result| {
            c.data.with(|s| {
                let retained = s.pages.iter().chain(s.inspector.iter()).flat_map(|p| p.sections.values()).map(|d|d.yaml.len()+d.json.len()).sum::<usize>();
                let Some(page) = s.page_mut(id).filter(|p|p.generation == generation) else { return; };
                if !page.sections.get("data").is_some_and(|d|d.request == request && d.selected_key == Some(selected)) { return; }
                let result = result.and_then(|value| if retained + value.text.len()*2 > 64*1024*1024 { Err("Retained documents exceed 64 MiB; close resource tabs before retrying.".into()) } else { Ok(value) });
                let mut section = Section {state:"Ready".into(),request,selected_key:Some(selected),..Default::default()};
                match result {
                    Ok(value) => {let body:Arc<str>=value.text.into();section.yaml=body.clone();section.json=body;section.revealed=true;section.message=if value.encoding.to_ascii_lowercase().contains("base64"){value.encoding.to_string()}else{String::new()};},
                    Err(error) => {section.state="Failed".into();section.message=error;},
                }
                page.sections.insert("data".into(),section);
            });
        });
    }
    fn load_section(self, reveal: bool) {
        if self
            .data
            .with(|s| s.page().is_none() && s.volatile.is_some())
        {
            self.load_volatile();
            return;
        }
        self.load_read(None, reveal);
        // An expanded page's Overview shows its related objects (child Pods,
        // bindings, endpoints) without a trip to Related; the inspector does not
        // pay for these reads.
        if !reveal
            && self
                .data
                .with(|s| s.active_page.is_some() && s.section == "overview")
        {
            self.load_read(Some("relationships"), false);
        }
    }
    /// Reads `only`, else the shown section, for the shown page.
    fn load_read(self, only: Option<&str>, reveal: bool) {
        let next = self.data.with(|s| {
            let section = if let Some(only) = only {
                only.to_owned()
            } else if reveal || s.section == "overview" || s.section == "data" {
                "document".into()
            } else {
                s.section.clone()
            };
            let page_id = s.page()?.id;
            let request = s.id()?;
            let page = s.page_mut(page_id)?;
            if !reveal {
                return claim_read(&mut page.sections, &section, request)
                    .then(|| (page.clone(), section, request));
            }
            if !page.protected() {
                return None;
            }
            page.sections.insert(
                section.clone(),
                Section {
                    state: "Loading".into(),
                    request,
                    revealed: reveal,
                    ..Default::default()
                },
            );
            Some((page.clone(), section, request))
        });
        let Some((page, section, request)) = next else {
            return;
        };
        let id = page.id;
        let generation = page.generation;
        let section_done = section.clone();
        let now = self.clock.current();
        self.run(id,async move {
            let mut refs=vec![];
            let mut keys=vec![];
            let mut observations=vec![];
            let mut printer=vec![];
            let mut printer_note=String::new();
            let value=match section.as_str(){
                "document"=>if !reveal&&crate::detail_model::uses_server_printer(&page.target.resource){match page.connection.resource_printer_inspection(&page.target).await {Ok(read)=>{printer=read.fields;Ok(read.object)},Err(error)if error.kind==kithscope_kube::ErrorKind::Replaced=>Err(error),Err(error)=>{printer_note=format!("Printer fields unavailable: {error}");page.connection.resource_get(&page.target).await}}}else if reveal{page.connection.resource_values(&page.target,api::ValueAccess::ExplicitValues).await.inspect(|value|{keys=api::data_key_inventory(value);})}else{page.connection.resource_inspection(&page.target).await.map(|(value,inventory)|{keys=inventory;value})}.inspect_err(|e|{if matches!(e.kind,kithscope_kube::ErrorKind::NotFound|kithscope_kube::ErrorKind::Replaced){crate::recent::forget(&page.connection.context,&page.target.uid);}}).map_err(|e|e.to_string())?,
                // A workload's Events include its owned objects' (UID chain, bounded).
                // Cards, not a document; the notice warns about denied or bounded owned reads.
                "events"=>{let read=page.connection.object_events(&page.target).await.map_err(|e|e.to_string())?;
                    let events=event_cards(&read.objects,&page.target.uid,now);
                    return Ok((Section{state:"Ready".into(),message:read.notice(),events,events_at:now,..Default::default()},refs,vec![],Default::default()));},
                "schema"=>if page.target.resource.group=="apiextensions.k8s.io"&&page.target.resource.kind=="CustomResourceDefinition"{page.connection.resource_get(&page.target).await}else{page.connection.resource_kind_schema(&page.target.resource).await}.map_err(|e|e.to_string())?,
                "relationships"=>{let discovery=page.discovery.as_ref().ok_or("API discovery is unavailable for this original connection.")?;let related=page.connection.resource_relationships(&page.target,discovery).await.map_err(|e|e.to_string())?;let incomplete=related.incomplete||related.references.len()>PAGE_ROWS;
                    observations=related.observations.into_iter().take(16).map(|(name,value)|WorkflowFactView{name:crate::detail_model::text(&name),value:crate::detail_model::text(&value)}).collect::<Vec<_>>();
                    for (index,r) in related.references.into_iter().take(PAGE_ROWS).enumerate(){refs.push(Reference{view:WorkflowReferenceView{summary:r.summary,id:index as u32+1,role:r.role,kind:r.kind,name:r.name,namespace:r.namespace.unwrap_or_default(),available:r.target.is_some(),error:r.error.map_or(String::new(),|e|e.to_string())},target:r.target,pending:None});}
                    serde_json::json!({"incomplete":incomplete,"observations":observations.iter().map(|f|serde_json::json!({"name":f.name,"value":f.value})).collect::<Vec<_>>(),"references":refs.iter().map(|r|serde_json::json!({"summary":r.view.summary,"role":r.view.role,"kind":r.view.kind,"name":r.view.name,"namespace":r.view.namespace,"available":r.view.available,"error":r.view.error})).collect::<Vec<_>>()})},
                _=>return Err("Unsupported resource section.".into())};
            let facts=if section=="document"{facts(&value)}else{vec![]};let mut detail=if section=="document"{crate::detail_model::project_printer(&value,&printer,&printer_note)}else{Default::default()};crate::detail_model::inventory(&mut detail, &keys);
            let gitops=if section=="document"{crate::gitops_overview::overview(&page.target,&value,page.discovery.as_ref(),&mut detail)}else{None};
            if section=="document"&&!reveal{crate::detail_model::service_endpoints(&page.connection,&page.target,page.discovery.as_ref(),&value,&mut detail).await;}
            if let Some(gitops)=&gitops{refs=managed_references(&gitops.managed);}let schema=if section=="schema"{crate::detail_model::schema::project(&value,None)}else{Default::default()};let toggled=value["spec"][if page.target.resource.kind=="Node" {"unschedulable"}else{"suspend"}].as_bool();let mut document=prepare_document(value)?;document.suspended=toggled;document.facts=observations;document.keys=keys;document.revealed=reveal;document.schema=schema;
            if let Some(gitops)=gitops{document.managed_total=gitops.total;document.suspended=gitops.suspended;}
            Ok((document,refs,facts,detail))
        },move|c,result|c.finish_section(id,generation,section_done,request,reveal,result));
    }
    fn finish_section(
        self,
        id: u32,
        generation: u64,
        section: String,
        request: u32,
        reveal: bool,
        result: Result<
            (
                Section,
                Vec<Reference>,
                Vec<WorkflowFactView>,
                crate::detail_model::DetailModel,
            ),
            String,
        >,
    ) {
        self.data.with(|s| {
            if s.page_mut(id).is_none_or(|p|p.generation!=generation||p.sections.get(&section).is_none_or(|d|d.request!=request)){return;}
            let retained_bytes=s.pages.iter().chain(s.inspector.iter()).flat_map(|p|p.sections.values()).map(|d|d.yaml.len()+d.json.len()).sum::<usize>();
            let result=result.map(|(document,mut refs,facts,detail)|{for reference in &mut refs {reference.view.id=s.id().unwrap_or(0);}refs.retain(|r|r.view.id!=0);(document,refs,facts,detail)});
            let Some(p)=s.page_mut(id)else{return;};
            match result {
                Ok((mut document,refs,facts,detail))=>{document.request=request;if retained_bytes+document.yaml.len()+document.json.len()>64*1024*1024{p.sections.insert(section,Section{state:"Failed".into(),message:"Retained documents exceed 64 MiB; close resource tabs before retrying.".into(),..Default::default()});return;}
                    if section=="document"{p.facts=facts;p.detail=detail;p.revealed=reveal;p.managed=refs.clone();}
                    if section=="relationships"{p.references=refs;}
                    p.sections.insert(section,document);},
                Err(error)=>fail_section(&mut p.sections,section,error),
            }
        });
    }
    fn open_volatile(self, connection: Connection, resource: api::ResourceType, row: Row) {
        if self.data.with(|s| {
            s.inspector_open
                && s.volatile.as_ref().is_some_and(|p| {
                    p.resource == resource
                        && p.summary.title == row.name
                        && p.summary.namespace == row.namespace
                        && p.connection.stamp(0) == connection.stamp(0)
                })
        }) {
            return;
        }
        let old = self.data.with(|s| {
            [
                s.inspector.take().map(|p| p.id),
                s.volatile.take().map(|p| p.summary.id),
            ]
        });
        for id in old.into_iter().flatten() {
            self.cancel_owner(id);
        }
        self.data.with(|s|{if let Some(id)=s.id(){s.selected_row=Some(row.id);s.active_page=None;s.inspector_open=true;s.section="overview".into();s.document_offset=0;
            s.message="Read-only API object: the server supplies no persistent UID. Editing and persistent target actions are unavailable.".into();
            s.volatile=Some(VolatilePage{summary:WorkflowPageView{id,title:row.name,kind:resource.kind.clone(),namespace:row.namespace.clone(),uid:String::new(),origin:connection.context.to_string(),..Default::default()},connection,resource,namespace:(!row.namespace.is_empty()).then_some(row.namespace),generation:s.generation,sections:BTreeMap::new(),facts:vec![],detail:Default::default()});}});
        self.load_volatile();
    }
    fn load_volatile(self) {
        let next = self.data.with(|s| {
            let section = if s.section == "overview" {
                "document".into()
            } else {
                s.section.clone()
            };
            let request = s.id()?;
            let page = s.volatile.as_mut()?;
            if !matches!(section.as_str(), "document" | "schema") {
                page.sections.entry(section).or_insert_with(|| Section {
                    state: "Unavailable".into(),
                    message: "This section requires a persistent server UID.".into(),
                    ..Default::default()
                });
                return None;
            }
            claim_read(&mut page.sections, &section, request)
                .then(|| (page.clone(), section, request))
        });
        let Some((page, section, request)) = next else {
            return;
        };
        let id = page.summary.id;
        let generation = page.generation;
        let done_section = section.clone();
        self.run(
            id,
            async move {
                let value = if section == "schema" {
                    page.connection.resource_kind_schema(&page.resource).await
                } else {
                    page.connection
                        .inspect_volatile(
                            &page.resource,
                            page.namespace.as_deref(),
                            &page.summary.title,
                            generation,
                        )
                        .await
                        .map(|(_, v)| v)
                }
                .map_err(|e| e.to_string())?;
                let facts = facts(&value);
                let detail = crate::detail_model::project(&value);
                Ok((prepare_document(value)?, facts, detail))
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(page) = s.volatile.as_mut() else {
                        return;
                    };
                    if page.summary.id != id
                        || page.generation != generation
                        || page
                            .sections
                            .get(&done_section)
                            .is_none_or(|d| d.request != request)
                    {
                        return;
                    }
                    match result {
                        Ok((mut document, facts, detail)) => {
                            document.request = request;
                            if done_section == "document" {
                                page.facts = facts;
                                page.detail = detail;
                            }
                            page.sections.insert(done_section, document);
                        }
                        Err(error) => fail_section(&mut page.sections, done_section, error),
                    }
                });
            },
        );
    }
    pub fn edit_changed(self, generation: u64, text: String) {
        self.data.with(|s| {
            let Some(e) = &mut s.edit else {
                return;
            };
            if e.generation != generation
                || matches!(
                    e.state.as_str(),
                    "loading" | "converting" | "reloading" | "applying"
                )
            {
                return;
            }
            if text.len() > MAX_EDIT {
                e.message = "Draft exceeds 1 MiB; edit rejected.".into();
                return;
            }
            if e.text != text {
                e.text = text;
                e.revision += 1;
                if !e.observation_required {
                    e.preview = None;
                }
                e.review = None;
                e.state = "draft".into();
                e.message = if e.observation_required {
                    "Draft retained. Check the original target before preparing another review."
                } else {
                    "Draft changed. Validate again before Apply."
                }
                .into();
            }
        });
        self.changed();
    }
    fn begin_edit(self) {
        if self.data.with(|s| {
            if let Some(e) = &mut s.edit {
                e.visible = true;
                true
            } else {
                false
            }
        }) {
            return;
        }
        let Some((page, value, format, generation)) = self.data.with(|s| {
            let page = s.page()?.clone();
            if page.protected() && !page.revealed {
                return None;
            }
            if !page.target.resource.supports("update") {
                return None;
            }
            let value = page.sections.get("document")?.value.clone()?;
            let generation = u64::from(s.id()?);
            Some((page, value, s.format.clone(), generation))
        }) else {
            return;
        };
        self.data.with(|s| {
            s.edit = Some(Edit {
                connection: page.connection,
                target: page.target,
                generation,
                revision: 0,
                base: String::new(),
                text: String::new(),
                retained: String::new(),
                format: format.clone(),
                preview: None,
                review: None,
                visible: true,
                busy: true,
                message: "Preparing the original resource edit base…".into(),
                state: "loading".into(),
                observation_required: false,
                create: false,
                server_defaults: String::new(),
            })
        });
        self.run(u32::MAX,async move{format_value(&value,&format,MAX_EDIT)},move|c,result|{c.data.with(|s|{if let Some(e)=&mut s.edit&&e.generation==generation{e.busy=false;match result{Ok(text)=>{e.base=text.clone();e.text=text;e.state="draft".into();e.message="Edit the original resource, then validate and review before Apply.".into();},Err(error)=>{e.state="failed".into();e.message=error;}}}});});
    }
    fn set_format(self, format: String) {
        let pending = self.data.with(|s| {
            if let Some(e) = &mut s.edit
                && e.visible
            {
                if e.busy {
                    return None;
                }
                if e.observation_required {
                    e.message =
                        "Check the original target before converting the retained draft.".into();
                    return None;
                }
                e.busy = true;
                e.state = "converting".into();
                Some((e.text.clone(), e.base.clone(), e.generation, e.revision))
            } else {
                s.format = format.clone();
                s.document_offset = 0;
                None
            }
        });
        let Some((text, base, generation, revision)) = pending else {
            return;
        };
        let result_format = format.clone();
        self.run(
            u32::MAX,
            async move {
                let object = op::parse_resource_yaml(&text).map_err(|e| e.to_string())?;
                let base = op::parse_resource_yaml(&base).map_err(|e| e.to_string())?;
                Ok((
                    format_value(&object, &format, MAX_EDIT)?,
                    format_value(&base, &format, MAX_EDIT)?,
                ))
            },
            move |c, result| {
                c.data.with(|s| {
                    let next_generation = s.id().map(u64::from);
                    let Some(e) = &mut s.edit else {
                        return;
                    };
                    if e.generation != generation {
                        return;
                    }
                    e.busy = false;
                    match result {
                        Ok((text, base)) if e.revision == revision => {
                            e.text = text;
                            e.base = base;
                            e.format = result_format;
                            e.generation = next_generation.unwrap_or(generation);
                            e.revision += 1;
                            e.preview = None;
                            e.review = None;
                            e.state = "draft".into();
                            e.message =
                                "Document format converted. Validate again before Apply.".into();
                        }
                        Err(error) => {
                            e.message = error;
                            e.state = "failed".into();
                        }
                        _ => {}
                    }
                });
            },
        );
    }
    fn review_edit(self) {
        let Some((edit, format)) = self.data.with(|s| {
            let e = s.edit.as_mut()?;
            if e.busy {
                return None;
            }
            if e.observation_required {
                e.message = "Check the original target before preparing another review; no write was repeated.".into();
                return None;
            }
            e.busy = true;
            e.state = "validating".into();
            e.preview = None;
            e.review = None;
            e.message = if e.create {
                "Checking with a server dry run…"
            } else {
                "Checking original UID/version and server dry-run…"
            }
            .into();
            Some((e.clone(), e.format.clone()))
        }) else {
            return;
        };
        let generation = edit.generation;
        let revision = edit.revision;
        if edit.create {
            let catalogue: Vec<api::ResourceType> = self
                .data
                .with(|s| s.catalogue.iter().map(|(_, r)| r.clone()).collect());
            self.run(
                u32::MAX,
                async move {
                    let object = op::parse_resource_yaml(&edit.text).map_err(|e| e.to_string())?;
                    let default = edit
                        .target
                        .namespace
                        .clone()
                        .unwrap_or_else(|| "default".into());
                    let (resource, namespace, object) =
                        resolve_create(&catalogue, object, &default)?;
                    let preview = edit
                        .connection
                        .preview_mutation(
                            op::Mutation::Create {
                                resource: resource.clone(),
                                namespace: namespace.clone(),
                                object: object.clone(),
                            },
                            generation,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    let stored =
                        without_server_metadata(preview.dry_run.clone().unwrap_or(Value::Null));
                    let submitted =
                        without_server_metadata(preview.after.clone().unwrap_or(Value::Null));
                    let defaults = server_defaults(&submitted, &stored);
                    let review = ReviewDocument {
                        before: format_value(&submitted, &format, MAX_EDIT)?,
                        after: format_value(&stored, &format, MAX_EDIT)?,
                        request: serde_json::to_string_pretty(
                            &preview.review_request(api::ValueAccess::ExplicitValues),
                        )
                        .map_err(|_| "Cannot format exact operation review.")?,
                        summary: defaults.clone(),
                    };
                    let name = preview.name.clone();
                    Ok((preview, review, resource, namespace, name, defaults))
                },
                move |c, result| {
                    c.data.with(|s| {
                        let Some(e) = &mut s.edit else {
                            return;
                        };
                        if e.generation != generation {
                            return;
                        }
                        e.busy = false;
                        if e.revision != revision {
                            e.message = "Draft changed during validation; validate again.".into();
                            return;
                        }
                        match result {
                            Ok((preview, review, resource, namespace, name, defaults)) => {
                                e.target.resource = resource;
                                e.target.namespace = namespace;
                                e.target.name = name;
                                e.preview = Some(preview);
                                e.review = Some(review);
                                e.server_defaults = defaults;
                                e.state = "review".into();
                                e.message = String::new();
                            }
                            Err(error) => {
                                e.state = "failed".into();
                                e.message = error;
                            }
                        }
                    });
                },
            );
            return;
        }
        self.run(
            u32::MAX,
            async move {
                let object = op::parse_resource_yaml(&edit.text).map_err(|e| e.to_string())?;
                let (preview, admitted) = edit
                    .connection
                    .preview_replacement_for_editor(edit.target, object, generation)
                    .await
                    .map_err(|e| e.to_string())?;
                let request = preview.review_request(api::ValueAccess::ExplicitValues);
                let summary = summarize_review(&edit.base, &admitted);
                let after = format_value(&admitted, &format, MAX_EDIT)?;
                let request = serde_json::to_string_pretty(&request)
                    .map_err(|_| "Cannot format exact operation review.")?;
                Ok((
                    preview,
                    ReviewDocument {
                        before: edit.base,
                        after,
                        request,
                        summary,
                    },
                ))
            },
            move |c, result| {
                c.data.with(|s| {
                    let Some(e) = &mut s.edit else {
                        return;
                    };
                    if e.generation != generation {
                        return;
                    }
                    e.busy = false;
                    if e.revision != revision {
                        e.message = "Draft changed during validation; validate again.".into();
                        return;
                    }
                    match result {
                        Ok((preview, review)) => {
                            e.preview = Some(preview);
                            e.review = Some(review);
                            e.state = "review".into();
                            e.message =
                                "Server dry-run passed. Review the changes before applying.".into();
                        }
                        Err(error) => {
                            e.state = "failed".into();
                            e.message = error;
                        }
                    }
                });
            },
        );
    }
    fn apply_edit(self) {
        let Some((connection, preview, generation)) = self.data.with(|s| {
            let e = s.edit.as_mut()?;
            if e.busy || e.state != "review" || e.review.is_none() || e.observation_required {
                return None;
            }
            let p = e.preview.clone()?;
            e.busy = true;
            e.observation_required = true;
            e.state = "applying".into();
            e.message = if e.create {
                "Creating…"
            } else {
                "Submitting this reviewed replacement once…"
            }
            .into();
            Some((e.connection.clone(), p, e.generation))
        }) else {
            return;
        };
        if self
            .data
            .with(|s| s.edit.as_ref().is_some_and(|e| e.create))
        {
            self.run(u32::MAX, async move { Ok(connection.apply_mutation(&preview).await) }, move |c, result| {
                let created = c.data.with(|s| {
                    let e = s.edit.as_mut()?;
                    if e.generation != generation {
                        return None;
                    }
                    e.busy = false;
                    match result {
                        Ok(Ok(op::MutationOutcome::Accepted { object, .. })) => {
                            let mut target = e.target.clone();
                            target.uid = object["metadata"]["uid"].as_str().unwrap_or_default().to_owned();
                            target.stamp = e.connection.stamp(s.generation);
                            let connection = e.connection.clone();
                            s.edit = None;
                            if target.uid.is_empty() {
                                s.message = format!("Created {} {}.", target.resource.kind, target.name);
                                return None;
                            }
                            Some((connection, target, s.discovery.clone()))
                        }
                        Ok(Ok(op::MutationOutcome::Unknown { error, .. })) => {
                            e.state = "unknown".into();
                            e.message = format!("{} Check whether it was created; this request will not be repeated.", error.message);
                            None
                        }
                        Ok(Err(error)) => {
                            e.state = "failed".into();
                            e.observation_required = false;
                            e.preview = None;
                            e.review = None;
                            e.message = error.to_string();
                            None
                        }
                        Err(error) => {
                            e.state = "unknown".into();
                            e.message = format!("{error} Check whether it was created before trying again.");
                            None
                        }
                    }
                });
                if let Some((connection, target, discovery)) = created {
                    c.open_page(connection, target, discovery);
                }
            });
            return;
        }
        self.run(u32::MAX,async move {Ok(connection.apply_mutation(&preview).await)},move|c,result|{
            c.data.with(|s|{let Some(e)=&mut s.edit else{return;};if e.generation!=generation{return;}e.busy=false;
                match result {
                    Ok(Ok(op::MutationOutcome::Accepted{..}))=>{e.state="accepted".into();e.message="API accepted the replacement. Check the original target to observe its current state.".into();},
                    Ok(Ok(op::MutationOutcome::Unknown{error,..}))=>{e.state="unknown".into();e.message=format!("{} Check the original target; this request will not be repeated.",error.message);},
                    Ok(Err(error))=>{e.state=if error.kind==kithscope_kube::ErrorKind::Conflict{"conflict"}else{"failed"}.into();if matches!(error.kind,kithscope_kube::ErrorKind::Conflict|kithscope_kube::ErrorKind::Replaced){e.observation_required=false;}e.message=error.to_string();},
                    Err(error)=>{e.state="unknown".into();e.message=format!("{error} Check the original target before preparing another review.");}
                }
            });
        });
    }
    fn observe_edit(self) {
        let Some((connection, preview, generation)) = self.data.with(|s| {
            let e = s.edit.as_mut()?;
            if e.busy {
                return None;
            }
            let preview = e.preview.clone()?;
            e.busy = true;
            Some((e.connection.clone(), preview, e.generation))
        }) else {
            return;
        };
        self.run(u32::MAX,async move {let observed=connection.observe_mutation(&preview).await.map_err(|e|e.to_string())?;
            Ok(match observed{Some(value)=>format!("Original UID observed at resource version {}. No write was repeated.",value["metadata"]["resourceVersion"].as_str().unwrap_or("unavailable")),None=>"Original resource is absent. No replacement target was selected and no write was repeated.".into()})},move|c,result|{
            c.data.with(|s|{if let Some(e)=&mut s.edit&&e.generation==generation{e.busy=false;if result.is_ok(){e.observation_required=false;}e.message=result.unwrap_or_else(|e|e);}});
        });
    }
    fn reload_edit(self) {
        let Some((edit, format)) = self.data.with(|s| {
            let e = s.edit.as_mut()?;
            if e.busy {
                return None;
            }
            if e.observation_required {
                e.message = "Check the original target before reloading this draft.".into();
                return None;
            }
            if !e.retained.is_empty() {
                e.message = "A prior local draft is retained. Copy it and explicitly discard the edit before another reload.".into();
                return None;
            }
            e.busy = true;
            e.state = "reloading".into();
            e.preview = None;
            e.review = None;
            Some((e.clone(), e.format.clone()))
        }) else {
            return;
        };
        let generation = edit.generation;
        self.run(u32::MAX,async move {let value=edit.connection.resource_values(&edit.target,api::ValueAccess::ExplicitValues).await.map_err(|e|e.to_string())?;format_value(&value,&format,MAX_EDIT)},move|c,result|{
            c.data.with(|s|{let next_generation=s.id().map(u64::from);if let Some(e)=&mut s.edit&&e.generation==generation{e.busy=false;match result{
                Ok(text)=>{if e.text!=e.base { e.retained=e.text.clone(); } e.base=text.clone();e.text=text;e.generation=next_generation.unwrap_or(generation);e.revision+=1;e.state="draft".into();e.message=if e.retained.is_empty() {"Reloaded from cluster."} else {"Fresh base loaded from the original UID. Prior local draft is retained below for copying desired changes. Validate again before Apply."}.into();},
                Err(error)=>{e.state="failed".into();e.message=error;}
            }}});
        });
    }
}
fn summarize_review(original: &str, submitted: &Value) -> String {
    let Ok(before) = op::parse_resource_yaml(original) else {
        return "Field summary unavailable; review the full comparison.".into();
    };
    fn display(value: Option<&Value>) -> String {
        let text = match value {
            None => "not present".into(),
            Some(Value::Object(value)) => format!("object ({} fields)", value.len()),
            Some(Value::Array(value)) => format!("array ({} items)", value.len()),
            Some(value) => value.to_string(),
        };
        if text.chars().count() > 80 {
            format!("{}…", text.chars().take(80).collect::<String>())
        } else {
            text
        }
    }
    fn walk(
        before: Option<&Value>,
        after: Option<&Value>,
        path: &str,
        depth: usize,
        visited: &mut usize,
        lines: &mut Vec<String>,
        incomplete: &mut bool,
    ) {
        if *visited >= 2048 || lines.len() >= 8 || depth >= 32 || path.len() > 512 {
            *incomplete = true;
            return;
        }
        *visited += 1;
        if before == after || path == "/status" && after.is_none() {
            return;
        }
        if let (Some(Value::Object(a)), Some(Value::Object(b))) = (before, after) {
            let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for key in keys {
                if *incomplete {
                    break;
                }
                let next = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
                walk(
                    a.get(key),
                    b.get(key),
                    &next,
                    depth + 1,
                    visited,
                    lines,
                    incomplete,
                );
            }
        } else if let (Some(Value::Array(a)), Some(Value::Array(b))) = (before, after) {
            for index in 0..a.len().max(b.len()) {
                if *incomplete {
                    break;
                }
                walk(
                    a.get(index),
                    b.get(index),
                    &format!("{path}/{index}"),
                    depth + 1,
                    visited,
                    lines,
                    incomplete,
                );
            }
        } else {
            lines.push(format!(
                "{}: {} → {}",
                if path.is_empty() { "/" } else { path },
                display(before),
                display(after)
            ));
        }
    }
    let mut lines = Vec::new();
    let mut incomplete = false;
    let mut visited = 0;
    walk(
        Some(&before),
        Some(submitted),
        "",
        0,
        &mut visited,
        &mut lines,
        &mut incomplete,
    );
    if lines.is_empty() && !incomplete {
        lines.push("No configuration field changes.".into());
    }
    if incomplete {
        lines.push("Summary limited; inspect the full comparison for additional changes.".into());
    }
    if before.get("status").is_some() && submitted.get("status").is_none() {
        lines.push("Status is server-owned and is omitted from this request.".into());
    }
    format!("Fields · before → submitted\n{}", lines.join("\n"))
}

/// The served type, namespace and body a create draft names. A namespaced kind
/// without `metadata.namespace` gets the draft's namespace.
fn resolve_create(
    catalogue: &[api::ResourceType],
    mut object: Value,
    default_namespace: &str,
) -> Result<(api::ResourceType, Option<String>, Value), String> {
    let api_version = object["apiVersion"].as_str().unwrap_or_default().to_owned();
    let kind = object["kind"].as_str().unwrap_or_default().to_owned();
    if api_version.is_empty() || kind.is_empty() {
        return Err("Set apiVersion and kind.".into());
    }
    let Some(resource) = catalogue
        .iter()
        .find(|r| r.kind == kind && r.api_version() == api_version)
    else {
        return Err(format!(
            "{kind} in {api_version} is not served by this cluster."
        ));
    };
    if !resource.supports("create") {
        return Err(format!("This cluster does not allow creating {kind}."));
    }
    let namespace = if resource.namespaced {
        let namespace = object["metadata"]["namespace"]
            .as_str()
            .unwrap_or(default_namespace)
            .to_owned();
        if !valid_namespace(&namespace) {
            return Err(format!("{namespace} is not a valid namespace."));
        }
        if let Some(metadata) = object.get_mut("metadata").and_then(Value::as_object_mut) {
            metadata.insert("namespace".into(), Value::String(namespace.clone()));
        }
        Some(namespace)
    } else {
        if object["metadata"].get("namespace").is_some() {
            return Err(format!(
                "{kind} is cluster-scoped; remove metadata.namespace."
            ));
        }
        None
    };
    Ok((resource.clone(), namespace, object))
}

/// What the server stores, without the identity and bookkeeping it assigns.
fn without_server_metadata(mut value: Value) -> Value {
    if let Some(metadata) = value.get_mut("metadata").and_then(Value::as_object_mut) {
        for key in [
            "uid",
            "resourceVersion",
            "creationTimestamp",
            "generation",
            "managedFields",
        ] {
            metadata.remove(key);
        }
    }
    if let Some(object) = value.as_object_mut() {
        object.remove("status");
    }
    value
}

/// Fields the dry run added to the submitted object, as `path: value` lines.
fn server_defaults(submitted: &Value, stored: &Value) -> String {
    fn walk(
        before: Option<&Value>,
        after: &Value,
        path: &str,
        lines: &mut Vec<String>,
        more: &mut usize,
    ) {
        if path.len() > 256 {
            return;
        }
        match (before, after) {
            (Some(Value::Object(a)), Value::Object(b)) => {
                for (key, value) in b {
                    walk(
                        a.get(key),
                        value,
                        &if path.is_empty() {
                            key.clone()
                        } else {
                            format!("{path}.{key}")
                        },
                        lines,
                        more,
                    );
                }
            }
            (None, Value::Object(b)) if !b.is_empty() => {
                for (key, value) in b {
                    walk(
                        None,
                        value,
                        &if path.is_empty() {
                            key.clone()
                        } else {
                            format!("{path}.{key}")
                        },
                        lines,
                        more,
                    );
                }
            }
            (Some(Value::Array(a)), Value::Array(b)) if a.len() == b.len() => {
                for (index, value) in b.iter().enumerate() {
                    walk(
                        a.get(index),
                        value,
                        &format!("{path}[{index}]"),
                        lines,
                        more,
                    );
                }
            }
            (Some(a), b) if a == b => {}
            (_, value) => {
                if lines.len() >= 12 {
                    *more += 1;
                    return;
                }
                let text = match value {
                    Value::Object(map) if map.is_empty() => "{}".to_owned(),
                    Value::Object(map) => format!("{} fields", map.len()),
                    Value::Array(items) => format!("{} items", items.len()),
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                let text = if text.chars().count() > 64 {
                    format!("{}…", text.chars().take(64).collect::<String>())
                } else {
                    text
                };
                lines.push(format!("{path}: {text}"));
            }
        }
    }
    let mut lines = Vec::new();
    let mut more = 0;
    walk(Some(submitted), stored, "", &mut lines, &mut more);
    if more > 0 {
        lines.push(format!("{more} more"));
    }
    lines.join("\n")
}

fn format_value(value: &Value, format: &str, limit: usize) -> Result<String, String> {
    let text = if format == "json" {
        serde_json::to_string_pretty(value).map_err(|_| "Cannot format JSON.")?
    } else {
        serde_saphyr::to_string(value).map_err(|_| "Cannot format YAML.")?
    };
    if text.len() > limit {
        Err(
            "Resource exceeds the 1 MiB editable-document bound; no partial edit base was created."
                .into(),
        )
    } else {
        Ok(text)
    }
}
fn prepare_document(value: Value) -> Result<Section, String> {
    let json = serde_json::to_string_pretty(&value).map_err(|_| "Cannot format resource JSON.")?;
    let yaml = serde_saphyr::to_string(&value).map_err(|_| "Cannot format resource YAML.")?;
    if json.len() > MAX_DOCUMENT || yaml.len() > MAX_DOCUMENT {
        return Err(
            "Resource exceeds the 4 MiB document bound; it is unavailable for editing.".into(),
        );
    }
    Ok(Section {
        state: "Ready".into(),
        message: if value["incomplete"] == true {
            "Some relationships are unavailable or exceed the 128-reference page bound.".into()
        } else {
            String::new()
        },
        value: Some(Arc::new(value)),
        yaml: yaml.into(),
        json: json.into(),
        request: 0,
        facts: Vec::new(),
        ..Default::default()
    })
}
fn valid_namespace(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
}
/// Managed resources as rows that open like Related; ids are assigned on install.
fn managed_references(managed: &[crate::gitops_overview::Managed]) -> Vec<Reference> {
    managed
        .iter()
        .enumerate()
        .map(|(index, m)| Reference {
            view: WorkflowReferenceView {
                summary: m.summary.clone(),
                id: index as u32 + 1,
                role: "Managed".into(),
                kind: m.kind.clone(),
                name: m.name.clone(),
                namespace: m.namespace.clone().unwrap_or_default(),
                available: m.resource.is_some(),
                error: m.error.clone(),
            },
            target: None,
            pending: m.resource.clone().map(|r| (r, m.uid.clone())),
        })
        .collect()
}
fn same_target(a: &api::ResourceTarget, b: &api::ResourceTarget) -> bool {
    a.stamp.connection == b.stamp.connection
        && a.stamp.epoch == b.stamp.epoch
        && a.resource == b.resource
        && a.namespace == b.namespace
        && a.name == b.name
        && a.uid == b.uid
}
fn facts(value: &Value) -> Vec<WorkflowFactView> {
    [
        ("Name", "/metadata/name"),
        ("Namespace", "/metadata/namespace"),
        ("UID", "/metadata/uid"),
        ("Resource version", "/metadata/resourceVersion"),
        ("Created", "/metadata/creationTimestamp"),
        ("Kind", "/kind"),
        ("API version", "/apiVersion"),
    ]
    .into_iter()
    .map(|(name, pointer)| WorkflowFactView {
        name: name.into(),
        value: value
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or("Unavailable")
            .chars()
            .take(2048)
            .collect(),
    })
    .collect()
}

/// A Node's Overview leads with its live usage against allocatable.
fn with_node_usage(
    mut detail: crate::detail_model::DetailModel,
    uid: &str,
    usage: Option<&NodeUsage>,
) -> crate::detail_model::DetailModel {
    let Some(usage) = usage.filter(|u| u.uid == uid) else {
        return detail;
    };
    let mut fields = Vec::new();
    if let Some(cpu) = usage.cpu_cores {
        let milli = |cores: f64| (cores * 1000.).round().min(u32::MAX as f64) as u32;
        let mut value = crate::workspace::cpu_text(milli(cpu));
        if let Some(of) = detail.allocatable_cpu_milli {
            value += &format!(
                " of {}{}",
                crate::workspace::cpu_text(of.min(u32::MAX as u64) as u32),
                share(cpu * 1000., of as f64)
            );
        }
        fields.push(("CPU", value));
    }
    if let Some(memory) = usage.memory_bytes {
        let mib = |bytes: f64| (bytes / 1_048_576.).round().min(u32::MAX as f64) as u32;
        let mut value = crate::workspace::memory_text(mib(memory));
        if let Some(of) = detail.allocatable_memory_bytes {
            value += &format!(
                " of {}{}",
                crate::workspace::memory_text(mib(of as f64)),
                share(memory, of as f64)
            );
        }
        fields.push(("Memory", value));
    }
    if fields.is_empty() {
        return detail;
    }
    detail.sections.insert(
        0,
        crate::detail_model::DetailSection {
            title: "Usage".into(),
            note: if usage.stale {
                "Stale sample".into()
            } else {
                String::new()
            },
            fields: fields
                .into_iter()
                .enumerate()
                .map(|(i, (name, value))| crate::detail_model::DetailField {
                    id: u32::MAX - i as u32,
                    name: name.into(),
                    value,
                    path: "metrics.k8s.io/v1beta1".into(),
                    tone: if usage.stale {
                        "warning".into()
                    } else {
                        String::new()
                    },
                    group: Vec::new(),
                    link: 0,
                })
                .collect(),
            ..Default::default()
        },
    );
    detail
}

/// A workload's Overview leads with its Pods' summed usage.
fn with_workload_usage(
    mut detail: crate::detail_model::DetailModel,
    sum: Option<(Option<f64>, Option<f64>)>,
) -> crate::detail_model::DetailModel {
    let Some((cpu, memory)) = sum else {
        return detail;
    };
    detail.sections.insert(
        0,
        crate::detail_model::DetailSection {
            title: "Usage".into(),
            fields: [
                (
                    "CPU",
                    cpu.map_or_else(
                        || "—".into(),
                        |v| crate::workspace::cpu_text(clamp(v * 1000.)),
                    ),
                ),
                (
                    "Memory",
                    memory.map_or_else(
                        || "—".into(),
                        |v| crate::workspace::memory_text(clamp(v / 1_048_576.)),
                    ),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, value))| crate::detail_model::DetailField {
                id: u32::MAX - i as u32,
                name: name.into(),
                value,
                path: "metrics.k8s.io/v1beta1".into(),
                ..Default::default()
            })
            .collect(),
            ..Default::default()
        },
    );
    detail
}
fn clamp(value: f64) -> u32 {
    value.round().clamp(0., u32::MAX as f64) as u32
}
/// `1.25 · 31%`: usage, then its share of allocatable when that is known.
fn usage_text(used: f64, allocatable: Option<u64>, amount: impl Fn(f64) -> String) -> String {
    match allocatable.filter(|a| *a > 0) {
        Some(of) => format!("{}{}", amount(used), share(used, of as f64)),
        None => amount(used),
    }
}
/// ` · 31%`: a share of allocatable, never rounded down to a bare zero.
/// A share worth reading: none below 1%, where it says nothing (virtual
/// nodes advertise far more than any workload uses).
fn share(used: f64, of: f64) -> String {
    let percent = used / of * 100.;
    if percent < 1. {
        String::new()
    } else {
        format!(" · {percent:.0}%")
    }
}

#[cfg(test)]
mod safety_tests {
    use super::*;

    #[test]
    fn workload_index_intersects_labels_within_its_namespace_and_preserves_missing_usage() {
        use crate::overview_metrics::{PodUsage, UsageMap};
        let mut samples = UsageMap::default();
        for (namespace, pod, service, tier, cpu) in [
            ("a", "one", "api", "canary", Some(0.0)),
            ("a", "two", "api", "stable", Some(2.0)),
            ("a", "three", "api", "stable", None),
            ("a", "four", "db", "stable", Some(3.0)),
            ("b", "one", "api", "canary", Some(9.0)),
        ] {
            samples.insert(
                (namespace.into(), pod.into()),
                PodUsage {
                    labels: BTreeMap::from([
                        ("service".into(), service.into()),
                        ("tier".into(), tier.into()),
                    ]),
                    cpu_cores: cpu,
                    memory_bytes: Some(100.0),
                    ..Default::default()
                },
            );
        }
        let samples = PodSamples::index(Arc::new(samples));
        let selector = |tier: &str| {
            BTreeMap::from([
                ("service".into(), "api".into()),
                ("tier".into(), tier.into()),
            ])
        };
        assert_eq!(
            samples.selected("a", &selector("canary")),
            Some((Some(0.), Some(100.)))
        );
        assert_eq!(
            samples.selected("a", &selector("stable")),
            Some((None, Some(200.)))
        );
        assert_eq!(samples.selected("b", &selector("stable")), None);
        assert_eq!(samples.selected("a", &BTreeMap::new()), None);
    }

    #[test]
    fn rediscovery_discards_obsolete_kind_counts_and_rejects_late_answers_in_the_same_scope() {
        let scope = "benchmark|test";
        let mut state = State {
            counts_scope: scope.into(),
            ..State::default()
        };
        let resource = api::ResourceType {
            kind: "Widget".into(),
            ..Default::default()
        };
        for total in 1..=4 {
            let id = state.id().unwrap();
            state.catalogue.push((id, resource.clone()));
            let token = state.counts_token;
            assert_eq!(
                state.apply_count(token, scope, id, Some(total)),
                Some((true, false))
            );
            assert_eq!(state.type_counts.len(), 1);
            assert_eq!(state.type_counts[&id].total, total as u32);

            state.clear_catalogue();
            assert_eq!(state.apply_count(token, scope, id, Some(99)), None);
            assert!(state.type_counts.is_empty());
        }
    }

    #[test]
    fn overview_cards_fall_back_to_built_in_types_discovery_did_not_report() {
        let discovered = api::ResourceType {
            group: "apps".into(),
            version: "v1".into(),
            plural: "deployments".into(),
            kind: "Deployment".into(),
            namespaced: true,
            verbs: ["list".to_string()].into(),
            subresources: Default::default(),
        };
        let catalogue = vec![(1, discovered.clone())];
        assert_eq!(overview_type(&catalogue, "apps", "Deployment"), discovered);
        let node = overview_type(&catalogue, "", "Node");
        assert_eq!(
            (node.api_version(), node.plural.as_str(), node.namespaced),
            ("v1".into(), "nodes", false)
        );
        assert!(node.supports("list"));
        let deployment = overview_type(&[], "apps", "Deployment");
        assert_eq!(
            (
                deployment.api_version(),
                deployment.plural.as_str(),
                deployment.namespaced
            ),
            ("apps/v1".into(), "deployments", true)
        );
    }
    use crate::test_wait::StateWait;
    use serde_json::json;
    static CONNECTION: std::sync::Mutex<Option<Connection>> = std::sync::Mutex::new(None);
    static HARNESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn usage_reads_in_units_with_a_share_only_when_it_says_something() {
        use crate::workspace::{cpu_text, memory_text};
        assert_eq!(cpu_text(250), "250m");
        assert_eq!(cpu_text(1000), "1 core");
        assert_eq!(cpu_text(1450), "1.45 cores");
        assert_eq!(cpu_text(2000), "2 cores");
        assert_eq!(cpu_text(1_920_000_000), "1,920,000 cores");
        assert_eq!(memory_text(64), "64 MiB");
        assert_eq!(memory_text(22_426), "21.9 GiB");
        assert_eq!(memory_text(4_294_967_295), "4.0 PiB");
        // A virtual node: usage alone. A real node: usage and its share.
        let cell = |used: f64, of: u64| usage_text(used, Some(of), |m| cpu_text(m as u32));
        assert_eq!(cell(1450., 1_920_000_000), "1.45 cores");
        assert_eq!(cell(1450., 8000), "1.45 cores · 18%");
        assert_eq!(share(5., 1000.), "");
        use crate::workspace::quantity_text;
        assert_eq!(quantity_text("cpu", "100m"), "100m");
        assert_eq!(quantity_text("cpu", "1500m"), "1.5 cores");
        assert_eq!(quantity_text("memory", "256Mi"), "256 MiB");
        assert_eq!(quantity_text("memory", "1Gi"), "1.0 GiB");
        assert_eq!(quantity_text("memory", "512Ki"), "512Ki");
        assert_eq!(quantity_text("nvidia.com/gpu", "1"), "1");
        assert_eq!(quantity_text("cpu", "—"), "—");
    }

    #[test]
    fn event_cards_keep_the_read_order_name_owned_objects_and_bound_messages() {
        let now = 1_800_000_000;
        let cards = event_cards(
            &[
                serde_json::json!({"apiVersion":"v1","kind":"Event","type":"Warning","reason":"BackOff",
                    "message":"m".repeat(5000),"count":3,"lastTimestamp":"2027-01-15T08:00:00Z",
                    "metadata":{"name":"a","namespace":"test"},
                    "involvedObject":{"apiVersion":"v1","kind":"Pod","name":"web-x2h8n","namespace":"test","uid":"pod-uid"}}),
                serde_json::json!({"apiVersion":"v1","kind":"Event","reason":"ScalingReplicaSet",
                    "metadata":{"name":"b","namespace":"test"},
                    "involvedObject":{"apiVersion":"apps/v1","kind":"Deployment","name":"web","namespace":"test","uid":"web-uid"}}),
            ],
            "web-uid",
            now,
        );
        let [pod, own] = &cards[..] else {
            panic!("{cards:?}")
        };
        assert_eq!(
            (pod.view.id, pod.view.kind.as_str(), pod.view.warning),
            (1, "Warning", true)
        );
        assert_eq!(pod.view.object, "Pod web-x2h8n");
        assert!(pod.view.openable);
        assert_eq!(pod.link.as_ref().map(|l| l.uid.as_str()), Some("pod-uid"));
        assert_eq!(pod.view.message.chars().count(), 4096);
        let seen = pod.seen.unwrap();
        assert_eq!(
            pod.view.when,
            format!(
                "{} ago · 3 occurrences",
                crate::presentation::age_at(seen, now)
            )
        );
        // The inspected object's own Event names nothing and opens nothing.
        assert_eq!(
            (own.view.id, own.view.kind.as_str(), own.view.warning),
            (2, "Unknown", false)
        );
        assert!(own.view.object.is_empty() && !own.view.openable && own.link.is_none());
        assert_eq!(own.view.when, "Time not reported");
    }

    #[test]
    fn routine_event_navigation_prefers_one_served_api_and_keeps_catalogue() {
        let event = |group: &str| api::ResourceType {
            group: group.into(),
            version: "v1".into(),
            kind: "Event".into(),
            ..Default::default()
        };
        let catalogue = vec![
            (1, event("")),
            (2, event("events.k8s.io")),
            (3, event("example.io")),
        ];
        assert_eq!(canonical_event_type(&catalogue), Some(2));
        assert_eq!(canonical_event_type(&catalogue[..1]), Some(1));
        assert_eq!(canonical_event_type(&catalogue[2..]), None);
        assert_eq!(catalogue.len(), 3);
    }
    #[test]
    fn catalogue_scope_precedes_paging_and_keeps_sidebar_independent() {
        let mut state = State {
            catalogue_offset: PAGE_ROWS,
            ..Default::default()
        };
        for i in 0..(PAGE_ROWS * 2 + 3) {
            state.catalogue.push((
                i as u32,
                api::ResourceType {
                    namespaced: i < PAGE_ROWS,
                    kind: format!("Widget{i}"),
                    group: "example.test".into(),
                    ..Default::default()
                },
            ));
        }
        state.filter_catalogue(Some("cluster"), None);
        assert_eq!(state.matches.len(), PAGE_ROWS + 3);
        assert_eq!(state.matches[0], PAGE_ROWS);
        assert_eq!(state.matches[PAGE_ROWS], 2 * PAGE_ROWS);
        state.filter_catalogue(
            None,
            Some(format!("example.test Widget{}", 2 * PAGE_ROWS + 2)),
        );
        assert_eq!(state.matches, vec![2 * PAGE_ROWS + 2]);
        state.filter_catalogue(Some("namespaced"), None);
        assert!(state.matches.is_empty());
        state.filter_catalogue(None, Some(String::new()));
        assert_eq!(state.matches.len(), PAGE_ROWS);
        assert_eq!(state.catalogue_offset, PAGE_ROWS);
    }

    #[test]
    fn catalogue_search_matches_all_words_across_descriptor_fields() {
        let resource = api::ResourceType {
            group: "sample.io".into(),
            version: "v1".into(),
            kind: "Widget".into(),
            plural: "widgets".into(),
            ..Default::default()
        };
        assert!(catalogue_matches(&resource, "sample.io widget"));
        assert!(catalogue_matches(&resource, "v1 widgets"));
        assert!(!catalogue_matches(&resource, "sample.io node"));
    }

    #[test]
    fn field_review_distinguishes_null_missing_and_server_owned_status() {
        let before = json!({"spec":{"replicas":2,"a/b":null},"status":{"ready":true}});
        let after = json!({"spec":{"replicas":3}});
        let summary = summarize_review(&before.to_string(), &after);
        assert!(summary.contains("/spec/replicas: 2 → 3"));
        assert!(summary.contains("/spec/a~1b: null → not present"));
        assert!(summary.contains("Status is server-owned and is omitted"));
        assert!(!summary.contains("/status:"));
        let large = json!({"spec":{"values":vec![1;100]}});
        let changed = json!({"spec":{"values":vec![2;100]}});
        let limited = summarize_review(&large.to_string(), &changed);
        assert!(limited.contains("Summary limited"));
        assert!(limited.len() < 4096);
        let mut before: serde_json::Map<String, Value> =
            (0..2050).map(|i| (format!("a{i:04}"), json!(0))).collect();
        before.insert("z".into(), json!(1));
        let mut after = before.clone();
        after.insert("z".into(), json!(2));
        let capped = summarize_review(&Value::Object(before).to_string(), &Value::Object(after));
        assert!(capped.contains("Summary limited"));
        assert!(!capped.contains("No configuration field changes"));
    }

    fn command(action: ResourceWorkflowAction) -> ResourceWorkflowCommand {
        ResourceWorkflowCommand {
            action,
            ..Default::default()
        }
    }
    #[component]
    fn SafetyProbe() -> impl IntoElement {
        let service = stored(crate::live::Service::new());
        let c = Controller::new(
            service.with(|s| s.edit_runtime()),
            crate::clock::Clock::new(),
        );
        let connection = CONNECTION
            .lock()
            .unwrap()
            .take()
            .expect("explicit owned TLS transport");
        let secret = api::ResourceType {
            version: "v1".into(),
            plural: "secrets".into(),
            kind: "Secret".into(),
            namespaced: true,
            verbs: ["get".into(), "list".into(), "update".into()]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let node = api::ResourceType {
            version: "v1".into(),
            plural: "nodes".into(),
            kind: "Node".into(),
            namespaced: false,
            ..Default::default()
        };
        let target = api::ResourceTarget {
            stamp: connection.stamp(5),
            resource: secret.clone(),
            namespace: Some("test".into()),
            name: "private-values".into(),
            uid: "owned-secret-uid".into(),
        };
        c.data.with(|s| {
            s.catalogue = vec![(1, secret.clone()), (2, node)];
            s.next = 100;
            s.connection = Some(connection.clone());
        });

        c.native_command(ResourceWorkflowCommand {
            id: Some(1),
            ..command(ResourceWorkflowAction::SelectType)
        });
        c.native_command(ResourceWorkflowCommand {
            namespaces: Some(vec!["test".into()]),
            ..command(ResourceWorkflowAction::SetNamespaces)
        });
        c.native_command(ResourceWorkflowCommand {
            text: Some("private".into()),
            sequence: 7,
            ..command(ResourceWorkflowAction::SetSearch)
        });
        c.native_command(ResourceWorkflowCommand {
            id: Some(2),
            ..command(ResourceWorkflowAction::SelectType)
        });
        assert!(c.view().namespaces.is_empty());
        c.native_command(ResourceWorkflowCommand {
            id: Some(1),
            ..command(ResourceWorkflowAction::SelectType)
        });
        assert_eq!(c.view().namespaces, vec!["test"]);
        assert_eq!(c.view().search, "private");
        let catalogue = c.view().catalogue;
        c.native_command(command(ResourceWorkflowAction::ShowCatalogue));
        assert_eq!(
            c.view().catalogue,
            catalogue,
            "opening All resource types retains catalogue identities"
        );
        assert!(c.view().selected_type.is_none());
        c.native_command(ResourceWorkflowCommand {
            id: Some(1),
            ..command(ResourceWorkflowAction::SelectType)
        });
        assert_eq!(
            c.view().search,
            "private",
            "catalogue navigation retains list filters"
        );
        c.dispatch(ResourceWorkflowCommand {
            text: Some("ordered".into()),
            sequence: 7,
            ..command(ResourceWorkflowAction::SetSearch)
        });
        c.native_command(ResourceWorkflowCommand {
            text: Some("native".into()),
            ..command(ResourceWorkflowAction::SetSearch)
        });
        c.dispatch(ResourceWorkflowCommand {
            text: Some("next".into()),
            sequence: 8,
            ..command(ResourceWorkflowAction::SetSearch)
        });
        c.dispatch(ResourceWorkflowCommand {
            text: Some("duplicate rejected".into()),
            sequence: 8,
            ..command(ResourceWorkflowAction::SetSearch)
        });
        assert_eq!(c.view().search, "next");
        for namespaces in [
            vec!["UPPER".into()],
            vec!["bad/route".into()],
            vec!["test".into(); 33],
        ] {
            c.native_command(ResourceWorkflowCommand {
                namespaces: Some(namespaces),
                ..command(ResourceWorkflowAction::SetNamespaces)
            });
            assert_eq!(c.view().namespaces, vec!["test"]);
        }
        c.native_command(ResourceWorkflowCommand {
            text: Some("x".repeat(4097)),
            ..command(ResourceWorkflowAction::SetSearch)
        });
        assert_eq!(c.view().search, "next");

        c.data.with(|s| {
            s.generation = 5;
            s.rows = Arc::new(RowPage {
                revision: 9,
                generation: 5,
                rows: vec![Row {
                    id: 77,
                    name: "private-values".into(),
                    uid: target.uid.clone(),
                    target: Some(target.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            });
        });
        c.select_row(77, 8);
        assert!(c.view().resource.is_none());
        assert!(c.view().selected_row.is_none());
        c.data.with(|s| s.generation = 6);
        c.select_row(77, 9);
        assert!(c.view().resource.is_none());
        let mut newer_generation = target.clone();
        newer_generation.stamp.generation += 1;
        assert!(same_target(&target, &newer_generation));
        newer_generation.uid = "replacement".into();
        assert!(!same_target(&target, &newer_generation));

        let masked = json!({"apiVersion":"v1","kind":"Secret","metadata":{"name":"private-values","namespace":"test","uid":"owned-secret-uid","resourceVersion":"s1"}});
        let mut revealed = masked.clone();
        revealed["data"] = json!({"password":"sensitive-original-value"});
        c.data.with(|s| {
            s.inspector_open = true;
            s.inspector = Some(Page {
                id: 55,
                connection: connection.clone(),
                target: target.clone(),
                discovery: None,
                generation: 4,
                sections: [(
                    "document".into(),
                    Section {
                        state: "Loading".into(),
                        request: 2,
                        ..Default::default()
                    },
                )]
                .into_iter()
                .collect(),
                references: vec![],
                managed: vec![],
                facts: vec![],
                detail: Default::default(),
                revealed: false,
            });
        });
        c.finish_section(
            55,
            4,
            "document".into(),
            2,
            true,
            Ok((
                prepare_document(revealed.clone()).unwrap(),
                vec![],
                vec![],
                Default::default(),
            )),
        );
        c.finish_section(
            55,
            4,
            "document".into(),
            1,
            false,
            Ok((
                prepare_document(masked.clone()).unwrap(),
                vec![],
                vec![],
                Default::default(),
            )),
        );
        c.finish_section(
            55,
            4,
            "document".into(),
            1,
            false,
            Err("late masked failure".into()),
        );
        assert!(c.document_text().contains("sensitive-original-value"));
        assert!(!c.view().values_hidden);
        assert!(c.view().can_edit);
        c.data.with(|s| {
            s.inspector
                .as_mut()
                .unwrap()
                .sections
                .get_mut("document")
                .unwrap()
                .request = 3
        });
        c.finish_section(
            55,
            4,
            "document".into(),
            3,
            false,
            Ok((
                prepare_document(masked).unwrap(),
                vec![],
                vec![],
                Default::default(),
            )),
        );
        assert!(!c.document_text().contains("sensitive-original-value"));
        assert!(c.view().values_hidden);
        assert!(!c.view().can_edit);
        c.begin_edit();
        assert!(!c.view().editing, "masked resource never becomes editable");

        c.data.with(|s| {
            let page = s.page_mut(55).unwrap();
            page.sections.insert(
                "document".into(),
                Section {
                    state: "Loading".into(),
                    request: 9,
                    revealed: true,
                    ..Default::default()
                },
            );
            page.sections.insert(
                "data".into(),
                Section {
                    state: "Loading".into(),
                    request: 10,
                    selected_key: Some(1),
                    ..Default::default()
                },
            );
        });
        c.visibility(false);
        assert!(
            c.data
                .with(|s| !s.page().unwrap().sections.contains_key("data"))
        );
        c.finish_section(
            55,
            4,
            "document".into(),
            9,
            true,
            Ok((
                prepare_document(revealed).unwrap(),
                vec![],
                vec![],
                Default::default(),
            )),
        );
        assert!(
            c.document_text().is_empty(),
            "leaving rejects an in-flight reveal result"
        );
        assert!(c.view().values_hidden);

        c.data.with(|s| {
            let original_page=s.inspector.clone();let catalogue=s.catalogue.clone();let original_connection=s.connection.clone();
            let definition=json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","spec":{"group":"sample.io","names":{"kind":"Widget","plural":"widgets"},"scope":"Namespaced","versions":[{"name":"v1","served":true,"storage":true}]}});
            let page=s.inspector.as_mut().unwrap();page.target.resource=api::ResourceType {group:"apiextensions.k8s.io".into(),kind:"CustomResourceDefinition".into(),plural:"customresourcedefinitions".into(),version:"v1".into(),..Default::default()};
            page.sections.insert("schema".into(),Section {schema:crate::detail_model::schema::project(&definition,None),value:Some(Arc::new(definition)),..Default::default()});
            s.catalogue.push((3,api::ResourceType {group:"sample.io".into(),kind:"Widget".into(),plural:"widgets".into(),version:"v1".into(),namespaced:true,verbs:["list".into()].into_iter().collect(),..Default::default()}));
            assert_eq!(s.instances_type(),Some(3));
            s.connection=None;
            assert!(s.instances_type().is_none(),"retained definition cannot browse through another/currently disconnected cluster");
            s.inspector=original_page;s.catalogue=catalogue;s.connection=original_connection;
        });

        c.data.with(|s| {
            s.edit = Some(Edit {
                connection,
                target,
                generation: 81,
                revision: 3,
                text: "original draft".into(),
                base: "base".into(),
                retained: String::new(),
                format: "yaml".into(),
                preview: None,
                review: Some(ReviewDocument::default()),
                visible: true,
                busy: false,
                message: String::new(),
                state: "unknown".into(),
                observation_required: true,
                create: false,
                server_defaults: String::new(),
            })
        });
        c.edit_changed(80, "stale callback".into());
        assert_eq!(c.edit_text(), "original draft");
        c.edit_changed(81, "local changes after unknown".into());
        assert_eq!(c.edit_text(), "local changes after unknown");
        assert!(!c.view().review);
        assert!(c.view().observation_required);
        c.review_edit();
        c.reload_edit();
        c.set_format("json".into());
        assert_eq!(
            c.jobs.with(|j| j.len()),
            0,
            "unknown outcomes require observation before new review/reload/conversion"
        );
        assert_eq!(c.view().document_format, "yaml");
        c.edit_changed(81, "x".repeat(MAX_EDIT + 1));
        assert_eq!(c.edit_text(), "local changes after unknown");
        view().child(text("Resource controller safety checks passed"))
    }
    #[test]
    fn actual_rust_component_guards_commands_rows_sensitive_races_and_unknown_drafts() {
        let _guard = HARNESS.lock().unwrap();
        let fixture = crate::resource_workflow_tests::Fixture::new();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let connection = runtime
            .block_on(Connection::load(fixture.config(), "resource-fixture", 991))
            .unwrap();
        *CONNECTION.lock().unwrap() = Some(connection);
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_core::element::Root::of::<SafetyProbe>(),
        ))
        .unwrap();
        app.first_render().unwrap();
        app.wait_state("text:Resource controller safety checks passed")
            .unwrap();
        assert!(
            fixture.requests().is_empty(),
            "guard-only controller transitions do not issue API calls"
        );
    }
    #[component]
    fn SearchBurstProbe() -> impl IntoElement {
        let service = stored(crate::live::Service::new());
        let c = Controller::new(
            service.with(|s| s.edit_runtime()),
            crate::clock::Clock::new(),
        );
        let connection = CONNECTION.lock().unwrap().take().unwrap();
        let resource = api::ResourceType {
            group: "sample.io".into(),
            version: "v1".into(),
            plural: "widgets".into(),
            kind: "Widget".into(),
            namespaced: true,
            verbs: ["get".into(), "list".into(), "watch".into()]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        c.data.with(|s| {
            s.engine = Some(api::ResourceEngine::new(connection.clone()));
            s.connection = Some(connection);
            s.catalogue = vec![(1, resource)];
            s.selected_type = Some(1);
            s.namespaces = vec!["test".into()];
            s.next = 10;
        });
        let mut prefix = String::new();
        for ch in "widget-02".chars() {
            prefix.push(ch);
            c.native_command(ResourceWorkflowCommand {
                text: Some(prefix.clone()),
                ..command(ResourceWorkflowAction::SetSearch)
            });
        }
        assert_eq!(
            c.jobs.with(|j| j.len()),
            1,
            "a typing burst owns one pending debounce job"
        );
        assert_eq!(c.view().state, "Loading");
        assert!(c.rows().rows.is_empty());
        view().child(text(move || {
            // This fixture denies watch. A successful retained empty collection
            // can already be Stale while the list-poll fallback is scheduled.
            let model = c.view();
            if matches!(model.state.as_str(), "Ready" | "Degraded" | "Stale")
                && model.search == "widget-02"
                && c.rows().generation == c.data.with(|s| s.generation)
            {
                "Debounced final query completed"
            } else {
                "Debounced final query loading"
            }
        }))
    }
    #[test]
    fn actual_rust_component_search_burst_creates_only_final_subscription() {
        let _guard = HARNESS.lock().unwrap();
        let fixture = crate::resource_workflow_tests::Fixture::new();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        *CONNECTION.lock().unwrap() = Some(
            runtime
                .block_on(Connection::load(fixture.config(), "resource-fixture", 992))
                .unwrap(),
        );
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_core::element::Root::of::<SearchBurstProbe>(),
        ))
        .unwrap();
        app.first_render().unwrap();
        app.wait_state("text:Debounced final query completed")
            .unwrap();
        let lists = fixture
            .requests()
            .into_iter()
            .filter(|r| {
                r["method"] == "GET"
                    && r["path"].as_str().is_some_and(|p| {
                        p.starts_with("/apis/sample.io/v1/namespaces/test/widgets")
                            && !p.contains("watch=true")
                    })
            })
            .collect::<Vec<_>>();
        assert_eq!(
            lists.len(),
            1,
            "intermediate keystrokes must not create resource subscriptions"
        );
    }
    /// A widgets list whose Age follows a test clock while `shown`: F7
    /// selects its row, F8 hides or shows it, and the advance key moves the
    /// clock a minute.
    #[component]
    fn RelativeTimeProbe() -> impl IntoElement {
        let service = stored(crate::live::Service::new());
        let clock = crate::clock::Clock::new();
        let c = Controller::new(service.with(|s| s.edit_runtime()), clock);
        let connection = CONNECTION.lock().unwrap().take().unwrap();
        let resource = api::ResourceType {
            group: "sample.io".into(),
            version: "v1".into(),
            plural: "widgets".into(),
            kind: "Widget".into(),
            namespaced: true,
            verbs: ["get".into(), "list".into()].into_iter().collect(),
            ..Default::default()
        };
        c.data.with(|s| {
            s.engine = Some(api::ResourceEngine::new(connection.clone()));
            s.connection = Some(connection);
            s.catalogue = vec![(1, resource)];
            s.selected_type = Some(1);
            s.namespaces = vec!["test".into()];
            s.next = 10;
        });
        let shown = signal(true);
        c.follow_clock(move || shown.get());
        c.subscribe();
        on_key("f7", move |_| {
            let page = c.rows();
            if let Some(row) = page.rows.first() {
                c.select_row(row.id, page.revision);
            }
        });
        on_key("f8", move |_| shown.set(!shown.get_untracked()));
        on_key(crate::tsx::tests::ADVANCE_CLOCK, move |_| clock.advance(60));
        view().child(text(move || {
            let page = c.rows();
            let Some(row) = page.rows.first() else {
                return "No rows".to_string();
            };
            format!(
                "Age {} · row {} of list {} · page {} · selected {:?}",
                row.created.map_or_else(
                    || "—".into(),
                    |t| crate::presentation::age_at(t as u64, page.now)
                ),
                row.id,
                page.source_revision,
                page.revision,
                c.view().selected_row,
            )
        }))
    }
    #[test]
    fn actual_rust_component_list_ages_advance_from_the_held_list_only_while_shown() {
        let _guard = HARNESS.lock().unwrap();
        let fixture = crate::resource_workflow_tests::Fixture::new();
        // 4m 5s old: "4m" for another 55 s of real time.
        let created = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() - 245)
            .unwrap()
            .to_string();
        fixture.control(
            "widget-override.json",
            &json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test",
                "uid":"owned-widget-uid","resourceVersion":"age-rv","creationTimestamp":created}}),
        );
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        *CONNECTION.lock().unwrap() = Some(
            runtime
                .block_on(Connection::load(fixture.config(), "resource-fixture", 993))
                .unwrap(),
        );
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_core::element::Root::of::<RelativeTimeProbe>(),
        ))
        .unwrap();
        app.first_render().unwrap();
        let shown = |app: &mut nsh_testing::Headless, prefix: &str| {
            app.wait_until(prefix, std::time::Duration::from_secs(10), |screen| {
                screen.texts().iter().any(|t| t.starts_with(prefix))
            })
            .unwrap();
            app.screen()
                .texts()
                .into_iter()
                .find(|t| t.starts_with(prefix))
                .unwrap()
                .to_owned()
        };
        let first = shown(&mut app, "Age 4m · row 10 ");
        app.press_key("f7").unwrap();
        let selected = shown(&mut app, "Age 4m · row 10 ");
        let selected = shown(
            &mut app,
            &selected.replace(" · selected None", " · selected Some(10)"),
        );
        let lists = fixture.widget_lists();
        // A minute later the held list re-formats in place: the same list,
        // page revision, row id and selection; no request.
        app.press_key(crate::tsx::tests::ADVANCE_CLOCK).unwrap();
        let ticked = shown(&mut app, "Age 5m · row 10 ");
        assert_eq!(ticked, selected.replacen("Age 4m", "Age 5m", 1), "{first}");
        assert_eq!(fixture.widget_lists(), lists, "ticking asks for no list");
        // Hidden, the list does not re-format; shown again, it catches up.
        app.press_key("f8").unwrap();
        app.press_key(crate::tsx::tests::ADVANCE_CLOCK).unwrap();
        app.wait(std::time::Duration::from_millis(300)).unwrap();
        assert!(app.screen().shows(&ticked), "a hidden list keeps its times");
        app.press_key("f8").unwrap();
        let caught_up = shown(&mut app, "Age 6m · row 10 ");
        assert_eq!(caught_up, ticked.replacen("Age 5m", "Age 6m", 1));
        assert_eq!(fixture.widget_lists(), lists);
    }
    #[test]
    fn actual_rust_component_seconds_ages_tick_on_their_own() {
        let _guard = HARNESS.lock().unwrap();
        let fixture = crate::resource_workflow_tests::Fixture::new();
        let created = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() - 30)
            .unwrap()
            .to_string();
        fixture.control(
            "widget-override.json",
            &json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test",
                "uid":"owned-widget-uid","resourceVersion":"age-rv","creationTimestamp":created}}),
        );
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        *CONNECTION.lock().unwrap() = Some(
            runtime
                .block_on(Connection::load(fixture.config(), "resource-fixture", 994))
                .unwrap(),
        );
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_core::element::Root::of::<RelativeTimeProbe>(),
        ))
        .unwrap();
        app.first_render().unwrap();
        let age = |app: &nsh_testing::Headless| {
            app.screen()
                .texts()
                .into_iter()
                .find_map(|t| t.strip_prefix("Age ")?.split(' ').next().map(str::to_owned))
        };
        app.wait_until("a seconds age", std::time::Duration::from_secs(10), |s| {
            s.texts()
                .iter()
                .any(|t| t.starts_with("Age ") && t.contains("s · row"))
        })
        .unwrap();
        let first = age(&app).unwrap();
        let lists = fixture.widget_lists();
        // The clock alone shows the very next second.
        app.wait_until("the age ticks", std::time::Duration::from_secs(3), |s| {
            s.texts()
                .iter()
                .any(|t| t.starts_with("Age ") && !t.starts_with(&format!("Age {first} ")))
        })
        .unwrap();
        assert_eq!(
            age(&app).unwrap(),
            format!(
                "{}s",
                first.trim_end_matches('s').parse::<u32>().unwrap() + 1
            )
        );
        assert_eq!(fixture.widget_lists(), lists, "ticking asks for no list");
    }
    #[test]
    fn read_documents_and_edit_bases_have_distinct_complete_bounds() {
        let value = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"unicode"},"spec":{"text":"界".repeat(MAX_EDIT/3+1)}});
        assert!(prepare_document(value.clone()).is_ok());
        assert!(format_value(&value, "yaml", MAX_EDIT).is_err());
        assert!(format_value(&value, "json", MAX_EDIT).is_err());
        assert!(prepare_document(json!({"text":"x".repeat(MAX_DOCUMENT+1)})).is_err());
        assert!(valid_namespace("tenant-1"));
        assert!(!valid_namespace(""));
        assert!(!valid_namespace("-tenant"));
        assert!(!valid_namespace("tenant-"));
        assert!(!valid_namespace(&"a".repeat(64)));
    }

    #[test]
    fn needs_attention_reads_failing_conditions_only() {
        let deployment = |available: u64, conditions: Value| serde_json::json!({"spec":{"replicas":2},"status":{"availableReplicas":available,"conditions":conditions}});
        assert_eq!(
            attention_of("Deployment", &deployment(2, serde_json::json!([]))),
            None
        );
        assert_eq!(
            attention_of(
                "Deployment",
                &deployment(
                    1,
                    serde_json::json!([{"type":"Available","status":"False","message":"Deployment does not have minimum availability."}])
                )
            ),
            Some((
                "Not available",
                "Deployment does not have minimum availability.".into()
            ))
        );
        // A stuck rollout while the old replicas still serve.
        assert_eq!(
            attention_of(
                "Deployment",
                &deployment(
                    2,
                    serde_json::json!([{"type":"Progressing","status":"False","reason":"ProgressDeadlineExceeded"}])
                )
            ),
            Some(("Not progressing", "ProgressDeadlineExceeded".into()))
        );
        // autoscaling/v1 carries its conditions in an annotation.
        let v1 = serde_json::json!({"metadata":{"annotations":{"autoscaling.alpha.kubernetes.io/conditions":"[{\"type\":\"AbleToScale\",\"status\":\"False\",\"message\":\"no scale\"}]"}}});
        assert_eq!(
            attention_of("HorizontalPodAutoscaler", &v1),
            Some(("Cannot scale", "no scale".into()))
        );
        let ready = serde_json::json!({"status":{"conditions":[{"type":"Ready","status":"True"}]}});
        assert_eq!(attention_of("Node", &ready), None);
        assert_eq!(
            attention_of("Node", &serde_json::json!({})),
            Some(("Not ready", String::new()))
        );
    }

    #[test]
    fn attention_can_page_to_every_uid_and_clamps_after_recovery() {
        let resource = overview_type(&[], "apps", "Deployment");
        let rows: Vec<_> = (0..19)
            .map(|index| AttentionView {
                uid: format!("uid-{index}"),
                ..Default::default()
            })
            .collect();
        let mut s = State::default();
        s.named.insert(
            "Deployment".into(),
            Named {
                resource,
                total: rows.len(),
                rows,
            },
        );
        let mut uids = Vec::new();
        for page in 0..3 {
            s.attention.page = page;
            settle_overview(&mut s);
            uids.extend(s.attention.items.iter().map(|item| item.uid.clone()));
        }
        assert_eq!(
            uids,
            (0..19).map(|i| format!("uid-{i}")).collect::<Vec<_>>()
        );
        s.named.clear();
        settle_overview(&mut s);
        assert_eq!(s.attention.page, 0);
        assert!(s.attention.items.is_empty());
    }

    #[test]
    fn recent_warnings_count_distinct_warnings_not_occurrences() {
        let at = jiff::Timestamp::from_second(10_000).unwrap().to_string();
        let event = |reason: &str, name: &str, count: u64| {
            serde_json::json!({"type":"Warning","reason":reason,"count":count,"lastTimestamp":at,"message":"m",
                "involvedObject":{"kind":"Pod","namespace":"n","name":name,"uid":name}})
        };
        let snapshot = api::ResourceSnapshot {
            stamp: kithscope_kube::Stamp {
                connection: "unit".into(),
                epoch: 0,
                generation: 0,
            },
            state: api::ResourceState::Ready,
            revision: 0,
            objects: Arc::new(vec![
                event("BackOff", "a", 400_000),
                event("BackOff", "a", 7),
                event("Unhealthy", "b", 3),
            ]),
        };
        let mut old = event("BackOff", "a", 1);
        old["involvedObject"]["uid"] = serde_json::json!("old-a");
        let mut no_uid = event("BackOff", "a", 2);
        no_uid["involvedObject"]
            .as_object_mut()
            .unwrap()
            .remove("uid");
        let mut mixed = snapshot.clone();
        Arc::make_mut(&mut mixed.objects).extend([old, no_uid]);
        let all = recent_warnings(&mixed, 10_100.);
        let mut mixed_state = State {
            warning_total: all.total,
            warning_groups: all.items,
            named_pods: vec!["a".into()],
            ..Default::default()
        };
        settle_overview(&mut mixed_state);
        assert_eq!(
            (mixed_state.warnings.total, mixed_state.warnings.named),
            (3, 1)
        );
        assert!(mixed_state.warnings.items.iter().any(|w| w.uid == "old-a"));
        assert!(mixed_state.warnings.items.iter().any(|w| w.uid.is_empty()));
        let view = recent_warnings(&snapshot, 10_100.);
        assert_eq!(view.total, 2);
        assert_eq!(view.items[0].count + view.items[1].count, 400_010);
        // Ages read as lists read them, 100 s after the warnings.
        assert!(view.items.iter().all(|w| w.ago == "1m"));
        let mut s = State {
            warning_total: view.total,
            warning_groups: view.items,
            named_pods: vec!["a".into()],
            ..Default::default()
        };
        settle_overview(&mut s);
        assert_eq!((s.warnings.total, s.warnings.named), (1, 1));
        assert_eq!(s.warnings.items[0].name, "b");
    }
}
