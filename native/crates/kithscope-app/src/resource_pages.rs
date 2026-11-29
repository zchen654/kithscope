//! Retained resource investigations own their accepted transport and UID. Browser
//! scope changes cannot redirect refresh, draft loading or document reads.
use crate::presentation::{TextStyle, Typeset};
use crate::{live, workspace};
use kithscope_core::PodRow;
use kithscope_kube::{Connection, Target};
use nsh_core::{element::create_root, prelude::*};
use std::sync::Arc;

const MAX_PAGES: usize = 12;
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    kind: kithscope_kube::Kind,
    name: String,
    namespace: String,
    uid: String,
}
impl From<&Target> for Identity {
    fn from(target: &Target) -> Self {
        Self {
            kind: target.kind,
            name: target.name.clone(),
            namespace: target.namespace.clone(),
            uid: target.uid.clone(),
        }
    }
}
#[derive(Clone)]
pub(crate) struct Page {
    pub id: u32,
    owner: Owner,
    identity: Identity,
    pub target: Option<Target>,
    pub connection: Option<Connection>,
    pub origin: String,
    content: Signal<Option<Result<Arc<live::Inspection>, kithscope_kube::Error>>>,
    /// Literal environment values shown on this page by explicit request.
    values_shown: Signal<bool>,
    /// The last failure to open each link the page's fields name.
    link_errors: Signal<Vec<(crate::detail_model::DetailLink, String)>>,
    generation: Signal<u64>,
    task: Stored<Option<tokio::task::AbortHandle>>,
}
#[derive(Clone, Copy)]
pub(crate) struct Controller {
    pages: Stored<Vec<Page>>,
    next: Stored<u32>,
    pub message: Signal<String>,
}
impl Page {
    /// A container's declared ports, once the page's inspection has loaded.
    pub(crate) fn container_ports(&self, container: &str) -> Vec<(String, u16, String)> {
        self.content.with(|content| {
            content
                .as_ref()
                .and_then(|c| c.as_ref().ok())
                .and_then(|c| {
                    c.overview
                        .containers
                        .iter()
                        .find(|c| c.name == container)
                        .map(|c| c.port_list.clone())
                })
                .unwrap_or_default()
        })
    }
}
impl Controller {
    pub fn new() -> Self {
        let pages = stored(Vec::<Page>::new());
        cleanup(move || {
            for page in pages.replace(Vec::new()) {
                if let Some(task) = page.task.replace(None) {
                    task.abort();
                }
                page.owner.dispose();
            }
        });
        Self {
            pages,
            next: stored(1),
            message: signal(String::new()),
        }
    }
    pub fn get(self, id: u32) -> Option<Page> {
        self.pages
            .with(|pages| pages.iter().find(|p| p.id == id).cloned())
    }
    pub fn title(self, id: u32) -> String {
        self.get(id).map_or_else(
            || "Closed resource".into(),
            |p| {
                format!(
                    "{} · {}",
                    if p.identity.kind == kithscope_kube::Kind::Pods {
                        "Pod"
                    } else {
                        "Deployment"
                    },
                    p.identity.name
                )
            },
        )
    }
    pub fn context(self, id: u32) -> String {
        self.get(id).map_or_else(String::new, |p| {
            format!(
                "{} / {} / {} · UID {}",
                p.origin, p.identity.namespace, p.identity.name, p.identity.uid
            )
            .chars()
            .take(1024)
            .collect()
        })
    }
    pub fn close(self, id: u32) {
        self.pages.with(|pages| {
            if let Some(index) = pages.iter().position(|p| p.id == id) {
                let page = pages.remove(index);
                page.generation.update(|g| *g += 1);
                if let Some(task) = page.task.replace(None) {
                    task.abort();
                }
                page.owner.dispose();
            }
        });
    }
    pub fn open_selected(self, c: workspace::State) -> Option<u32> {
        let shown = c.snapshot.get_untracked();
        let row = shown.selected.clone()?;
        self.open_row(c, row)
    }
    pub fn open_row(self, c: workspace::State, row: PodRow) -> Option<u32> {
        let shown = c.snapshot.get_untracked();
        if !c.service.with(|s| s.allows_target(&shown, &row.uid)) {
            return None;
        }
        let (target, connection, origin) = if c.live_mode.get_untracked() {
            let target = c.kube_view.with_untracked(|v| {
                v.targets
                    .iter()
                    .find(|t| t.uid == row.uid && t.kind == c.resource_kind.get_untracked())
                    .cloned()
            })?;
            let connection = c.kube_service.with(|s| s.edit_connection(&target))?;
            let origin = connection.context.to_string();
            (Some(target), Some(connection), origin)
        } else if c.developer_fixtures {
            (None, None, "Developer fixtures".into())
        } else {
            return None;
        };
        let identity = target.as_ref().map_or_else(
            || Identity {
                kind: c.resource_kind.get_untracked(),
                name: row.name,
                namespace: row.namespace,
                uid: row.uid,
            },
            Identity::from,
        );
        self.insert(c, identity, target, connection, origin)
    }
    fn insert(
        self,
        c: workspace::State,
        identity: Identity,
        target: Option<Target>,
        connection: Option<Connection>,
        origin: String,
    ) -> Option<u32> {
        let existing = self.pages.with(|pages| {
            pages
                .iter()
                .find(|p| {
                    p.identity == identity
                        && match (&p.target, &target) {
                            (Some(a), Some(b)) => {
                                a.stamp.connection == b.stamp.connection
                                    && a.stamp.epoch == b.stamp.epoch
                                    && a.kind == b.kind
                                    && a.namespace == b.namespace
                                    && a.name == b.name
                            }
                            (None, None) => true,
                            _ => false,
                        }
                })
                .map(|p| p.id)
        });
        if existing.is_some() {
            return existing;
        }
        if self.pages.with(|p| p.len() >= MAX_PAGES) {
            self.message
                .set("Close a resource tab before opening another (12 open).".into());
            return None;
        }
        let id = self.next.get();
        self.next.replace(id.checked_add(1)?);
        let (owner, (content, values_shown, link_errors, generation, task)) = create_root(|| {
            (
                signal(None),
                signal(false),
                signal(Vec::new()),
                signal(0),
                stored(None),
            )
        });
        let page = Page {
            id,
            owner,
            identity,
            target,
            connection,
            origin,
            content,
            values_shown,
            link_errors,
            generation,
            task,
        };
        self.pages.with(|pages| pages.push(page.clone()));
        self.message.set(String::new());
        self.refresh(c, id);
        Some(id)
    }
    /// A related original from the live inspector, on the inspected Pod's
    /// captured connection. The related target is never re-resolved by name.
    pub fn open_related_from(
        self,
        c: workspace::State,
        parent_uid: &str,
        related: Target,
    ) -> Option<u32> {
        let parent = c.kube_view.with_untracked(|v| {
            (v.detail_uid.as_deref() == Some(parent_uid)
                && v.related.iter().any(|t| t.uid == related.uid))
            .then(|| v.targets.iter().find(|t| t.uid == parent_uid).cloned())
            .flatten()
        })?;
        if parent.stamp != related.stamp {
            return None;
        }
        let connection = c.kube_service.with(|s| s.edit_connection(&parent))?;
        let origin = connection.context.to_string();
        let identity = Identity::from(&related);
        self.insert(c, identity, Some(related), Some(connection), origin)
    }
    pub fn related(self, c: workspace::State, id: u32, uid: &str) -> Option<u32> {
        let parent = self.get(id)?;
        let Some(Ok(content)) = parent.content.get_untracked() else {
            return None;
        };
        let target = content
            .related
            .iter()
            .find(|target| target.uid == uid)?
            .clone();
        let connection = parent.connection?;
        let identity = Identity::from(&target);
        self.insert(c, identity, Some(target), Some(connection), parent.origin)
    }
    pub fn refresh_applied(self, c: workspace::State, target: &Target) {
        let ids = self.pages.with(|pages| {
            pages
                .iter()
                .filter(|page| {
                    page.target.as_ref().is_some_and(|original| {
                        original.stamp.connection == target.stamp.connection
                            && original.stamp.epoch == target.stamp.epoch
                            && original.kind == target.kind
                            && original.namespace == target.namespace
                            && original.name == target.name
                            && original.uid == target.uid
                    })
                })
                .map(|page| page.id)
                .collect::<Vec<_>>()
        });
        for id in ids {
            self.refresh(c, id);
        }
    }
    pub fn logs(self, c: workspace::State, id: u32, name: &str, previous: bool) {
        let Some(page) = self.get(id) else {
            return;
        };
        let Some(Ok(content)) = page.content.get_untracked() else {
            return;
        };
        let Some(container) = content.overview.containers.iter().find(|p| p.name == name) else {
            return;
        };
        if previous && container.previous.is_none() {
            return;
        }
        let (Some(connection), Some(target)) = (page.connection, page.target) else {
            return;
        };
        let before = c.kube_service.with(|s| s.log_session_generations());
        if !c
            .kube_service
            .with(|s| s.open_captured_logs(connection, target, name.into(), previous))
        {
            return;
        }
        if c.reopened_log_session(&before) {
            c.logs_expanded.set(true);
            return;
        }
        c.activate_live_reader(
            content.row.clone(),
            page.origin,
            content.containers.clone(),
            name.into(),
            previous,
        );
        c.logs_expanded.set(true);
    }
    /// A Deployment page's Logs: every Pod it owns, on the page's own
    /// connection and UID, as the row action opens them.
    pub fn workload_logs(self, c: workspace::State, id: u32) {
        let Some(page) = self.get(id) else {
            return;
        };
        let (Some(connection), Some(target)) = (page.connection, page.target) else {
            return;
        };
        if target.kind != kithscope_kube::Kind::Deployments
            || !matches!(page.content.get_untracked(), Some(Ok(_)))
        {
            return;
        }
        let origin = kithscope_kube::sessions::SessionResource {
            stamp: target.stamp,
            api_version: "apps/v1".into(),
            kind: "Deployment".into(),
            namespace: target.namespace,
            name: target.name,
            uid: target.uid,
        };
        if c.open_captured_workload_logs(connection, origin) {
            c.logs_expanded.set(true);
        }
    }
    /// Show or hide this page's literal environment values. Nothing is fetched:
    /// the values come from the page's own UID-checked object.
    pub fn show_values(self, id: u32, shown: bool) {
        if let Some(page) = self.get(id) {
            page.values_shown.set(shown);
        }
    }
    /// Opens a resource this page's fields name, as the native inspector
    /// does (`resource_workflow::Controller::open_reference`): on the page's
    /// captured connection, by name and UID when known, into its own tab. A
    /// failure stays beside the link until the page is refreshed or closed.
    pub fn open_link(self, workflow: crate::resource_workflow::Controller, id: u32, link: u32) {
        let Some(page) = self.get(id) else {
            return;
        };
        let Some(Ok(content)) = page.content.get_untracked() else {
            return;
        };
        let Some(target) = (link as usize)
            .checked_sub(1)
            .and_then(|i| content.overview.detail.links.get(i))
            .cloned()
        else {
            return;
        };
        let Some(connection) = page.connection.clone() else {
            return;
        };
        let generation = page.generation.get_untracked();
        page.link_errors.update(|e| e.retain(|(l, _)| *l != target));
        let key = target.clone();
        workflow.open_reference(connection, target, move |result| {
            // Only for the same page and load it was pressed on.
            let Err(message) = result else {
                return;
            };
            let Some(page) = self
                .get(id)
                .filter(|p| p.generation.get_untracked() == generation)
            else {
                return;
            };
            page.link_errors.update(|e| {
                e.retain(|(l, _)| *l != key);
                e.push((key, message));
            });
        });
    }
    pub fn refresh(self, c: workspace::State, id: u32) {
        let Some(page) = self.get(id) else {
            return;
        };
        let (Some(connection), Some(target)) = (page.connection.clone(), page.target.clone())
        else {
            return;
        };
        if let Some(task) = page.task.replace(None) {
            task.abort();
        }
        page.generation.update(|g| *g += 1);
        let generation = page.generation.get_untracked();
        page.content.set(None);
        page.link_errors.set(Vec::new());
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime
            .spawn(async move { live::inspect_page(connection, target).await.map(Arc::new) });
        page.task.replace(Some(job.abort_handle()));
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                if self.get(id).is_none() || page.generation.get_untracked() != generation {
                    return;
                }
                page.task.replace(None);
                if let Ok(result) = result {
                    page.content.set(Some(result));
                }
            })
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ConditionView {
    pub tone: String,
    pub name: String,
    pub status: String,
    pub reason: String,
    pub message: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct AllocationView {
    pub name: String,
    pub request: String,
    pub limit: String,
    /// Live usage from metrics-server, empty when none was reported.
    pub usage: String,
    /// `warning` near the limit, `danger` at or over it, else empty.
    pub tone: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ContainerView {
    pub resources: String,
    pub allocations: Vec<AllocationView>,
    pub ports: String,
    pub probes: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub previous: Option<String>,
    pub ready: Option<bool>,
    pub restarts: Option<i32>,
    pub init: bool,
    pub ephemeral: bool,
    /// Attach is offered only for a container whose spec keeps stdin open.
    pub stdin: bool,
    pub tty: bool,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct RelatedView {
    pub uid: String,
    pub name: String,
    pub kind: String,
    pub summary: String,
}
/// One key figure in a page's summary strip.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct SummaryView {
    pub label: String,
    pub value: String,
    /// Quieter text after the value (`of 3`).
    pub unit: String,
    pub detail: String,
    /// `success`, `warning`, `danger` or empty.
    pub tone: String,
    /// The 1-based `detail.links` entry the value opens; 0 when none.
    pub link: u32,
    /// One tone per segment (a container, a replica) for a row of dots.
    pub dots: Vec<String>,
}
/// A Deployment's replica counts for the rollout bar.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct RolloutView {
    pub shown: bool,
    pub desired: u32,
    pub ready: u32,
    pub updated: u32,
    pub unavailable: u32,
}
/// A recent Event in the page's rail.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct EventPreview {
    pub age: String,
    pub reason: String,
    pub message: String,
    pub warning: bool,
}
/// One box in the relationship map: the owner chain down to this object,
/// then what it runs on or runs (`branch`).
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct MapNodeView {
    pub kind: String,
    pub name: String,
    /// The 1-based `detail.links` entry it opens; 0 when none.
    pub link: u32,
    /// A related object's UID it opens; empty when none.
    pub related: String,
    pub current: bool,
    pub branch: bool,
    pub tone: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ResourceView {
    pub event_count: Option<u32>,
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub origin: String,
    pub kind: String,
    pub loading: bool,
    pub status: String,
    pub live: bool,
    pub error: String,
    pub unavailable: bool,
    pub issue: String,
    pub issue_message: String,
    pub detail: crate::detail_model::DetailModel,
    pub conditions: Vec<ConditionView>,
    pub containers: Vec<ContainerView>,
    pub related: Vec<RelatedView>,
    pub related_message: String,
    pub summary: Vec<SummaryView>,
    pub rollout: RolloutView,
    pub events: Vec<EventPreview>,
    pub labels: Vec<String>,
    pub map: Vec<MapNodeView>,
    /// When the object was created, as `2026-11-13 13:43` (UTC).
    pub created: String,
}
/// A fact the overview recorded, if it was reported.
fn fact<'a>(facts: &'a [(String, String)], name: &str) -> Option<&'a str> {
    facts
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty() && *v != "Unavailable")
}
fn number(facts: &[(String, String)], name: &str) -> Option<u32> {
    fact(facts, name).and_then(|v| v.parse().ok())
}
/// `2026-11-13T13:43:58Z` as `2026-11-13 13:43`.
fn short_time(rfc3339: &str) -> String {
    rfc3339
        .get(..16)
        .map_or_else(|| rfc3339.to_string(), |t| t.replacen('T', " ", 1))
}
fn tone_of(status: &str) -> &'static str {
    match crate::presentation::classify_status(status) {
        crate::presentation::Tone::Success => "success",
        crate::presentation::Tone::Warning => "warning",
        crate::presentation::Tone::Danger => "danger",
        crate::presentation::Tone::Muted => "",
    }
}
/// The page's summary strip and, for a Deployment, its rollout counts.
fn summarize(
    kind: &str,
    row: &kithscope_core::PodRow,
    overview: &crate::inspection::Overview,
    containers: &[ContainerView],
    detail: &crate::detail_model::DetailModel,
    now: u64,
) -> (Vec<SummaryView>, RolloutView) {
    let facts = &overview.facts;
    let age = SummaryView {
        label: "Age".into(),
        value: row
            .creation_second()
            .map_or_else(|| "—".into(), |at| crate::presentation::age_at(at, now)),
        detail: fact(facts, "Created").map(short_time).unwrap_or_default(),
        ..Default::default()
    };
    let link_to = |kind: &str, name: &str| {
        detail
            .links
            .iter()
            .position(|l| l.kind == kind && l.name == name)
            .map_or(0, |at| at as u32 + 1)
    };
    if kind == "Pod" {
        let running: Vec<&ContainerView> = containers
            .iter()
            .filter(|c| !c.init && !c.ephemeral)
            .collect();
        let ready = running.iter().filter(|c| c.ready == Some(true)).count();
        let dots = running
            .iter()
            .map(|c| match c.ready {
                Some(true) => "success".to_string(),
                _ if c.state.contains("CrashLoopBackOff") || c.state.contains("Error") => {
                    "danger".into()
                }
                _ => "warning".into(),
            })
            .collect();
        let node = fact(facts, "Node").unwrap_or_default();
        let place = [fact(facts, "Pod IP"), fact(facts, "QoS class")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let mut summary = vec![
            SummaryView {
                label: "Ready".into(),
                value: ready.to_string(),
                unit: format!("of {}", running.len()),
                tone: if ready == running.len() {
                    ""
                } else {
                    "warning"
                }
                .into(),
                dots,
                ..Default::default()
            },
            SummaryView {
                label: "Restarts".into(),
                value: row.restarts.to_string(),
                detail: row
                    .last_restart
                    .map(|at| format!("Last {} ago", crate::presentation::age_at(at, now)))
                    .unwrap_or_default(),
                tone: if row.restarts > 0 { "warning" } else { "" }.into(),
                ..Default::default()
            },
            age,
            SummaryView {
                label: "Node".into(),
                value: if node.is_empty() {
                    "—".into()
                } else {
                    node.into()
                },
                detail: place,
                link: link_to("Node", node),
                ..Default::default()
            },
        ];
        if row.cpu_reported || row.memory_reported {
            summary.push(SummaryView {
                label: "CPU · Memory".into(),
                value: if row.cpu_reported {
                    format!("{}m", row.cpu_milli)
                } else {
                    "—".into()
                },
                unit: if row.memory_reported {
                    format!("· {} MiB", row.memory_mib)
                } else {
                    "· —".into()
                },
                ..Default::default()
            });
        }
        return (summary, RolloutView::default());
    }
    let desired = number(facts, "Desired replicas").unwrap_or(0);
    let ready = number(facts, "Ready replicas").unwrap_or(0);
    let updated = number(facts, "Updated replicas").unwrap_or(0);
    let unavailable = number(facts, "Unavailable replicas").unwrap_or(0);
    let images: Vec<&str> = containers.iter().map(|c| c.image.as_str()).collect();
    let image = images
        .first()
        .map(|i| i.rsplit('/').next().unwrap_or(i).to_string())
        .unwrap_or_else(|| "—".into());
    let strategy = fact(facts, "Strategy").unwrap_or("—");
    let rolling = strategy == "RollingUpdate";
    let mut summary = vec![
        SummaryView {
            label: "Ready".into(),
            value: ready.to_string(),
            unit: format!("of {desired}"),
            tone: if ready < desired { "warning" } else { "" }.into(),
            dots: (0..desired.min(12))
                .map(|i| if i < ready { "success" } else { "warning" }.to_string())
                .collect(),
            ..Default::default()
        },
        SummaryView {
            label: "Up to date".into(),
            value: updated.to_string(),
            unit: format!("of {desired}"),
            detail: fact(facts, "Revision")
                .map(|r| format!("Revision {r}"))
                .unwrap_or_default(),
            ..Default::default()
        },
        SummaryView {
            label: "Strategy".into(),
            value: if rolling {
                "Rolling".into()
            } else {
                strategy.into()
            },
            detail: if rolling {
                format!(
                    "{} surge · {} unavailable",
                    fact(facts, "Max surge").unwrap_or("—"),
                    fact(facts, "Max unavailable").unwrap_or("—")
                )
            } else {
                String::new()
            },
            ..Default::default()
        },
        SummaryView {
            label: "Image".into(),
            value: image,
            detail: match images.len() {
                1 => "1 container".into(),
                n => format!("{n} containers"),
            },
            ..Default::default()
        },
        age,
    ];
    // A figure the object does not report is left out rather than shown as a dash.
    summary.retain(|tile| tile.value != "—");
    let rollout = RolloutView {
        shown: true,
        desired,
        ready,
        updated,
        unavailable,
    };
    (summary, rollout)
}
/// The three newest Events; an owned object's Event names it.
fn recent_events(events: &[crate::live::EventFact], now: u64) -> Vec<EventPreview> {
    events
        .iter()
        .take(3)
        .map(|e| EventPreview {
            age: e
                .last_seen
                .map(|at| crate::presentation::age_at(at, now))
                .unwrap_or_default(),
            reason: e.reason.clone(),
            message: if e.object.is_empty() {
                e.message.clone()
            } else {
                format!("{} · {}", e.object, e.message)
            },
            warning: e.warning,
        })
        .collect()
}
/// The owner chain down to this object, then (as a branch) its Node or its Pods.
fn relationship_map(
    kind: &str,
    name: &str,
    detail: &crate::detail_model::DetailModel,
    related: &[RelatedView],
    node_tone: &str,
) -> Vec<MapNodeView> {
    let mut map: Vec<MapNodeView> = detail
        .owners
        .iter()
        .rev()
        .filter_map(|&at| {
            let link = detail.links.get((at as usize).checked_sub(1)?)?;
            // An owner the page also lists as related (a Pod's Deployment)
            // opens as that related page, by UID.
            let related = related
                .iter()
                .find(|t| t.kind == link.kind && t.name == link.name)
                .map(|t| t.uid.clone())
                .unwrap_or_default();
            Some(MapNodeView {
                kind: link.kind.clone(),
                name: link.name.clone(),
                link: at,
                related,
                ..Default::default()
            })
        })
        .collect();
    map.push(MapNodeView {
        kind: kind.into(),
        name: name.into(),
        current: true,
        ..Default::default()
    });
    for (at, link) in detail.links.iter().enumerate() {
        if link.kind == "Node" {
            map.push(MapNodeView {
                kind: "Node".into(),
                name: link.name.clone(),
                link: at as u32 + 1,
                branch: true,
                tone: node_tone.into(),
                ..Default::default()
            });
        }
    }
    for target in related.iter().filter(|t| t.kind == "Pod").take(8) {
        map.push(MapNodeView {
            kind: "Pod".into(),
            name: target.name.clone(),
            related: target.uid.clone(),
            branch: true,
            tone: tone_of(target.summary.split(" · ").next().unwrap_or_default()).into(),
            ..Default::default()
        });
    }
    map
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ResourcePageAgeProps {
    /// Hidden tabs stop following the clock.
    pub shown: Prop<bool>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum ResourcePageAgeEvent {
    /// Age formatted at the current display time, empty when unavailable.
    Change(String),
}
/// Advances one Age tile without serializing the rest of the inspection.
#[component]
pub fn ResourcePageAge(
    props: ResourcePageAgeProps,
    cx: Scope<ResourcePageAgeEvent>,
) -> impl IntoElement {
    let clock = use_context::<crate::workspace::State>()
        .expect("workspace")
        .clock;
    let content = use_context::<Page>()
        .expect("retained resource page")
        .content;
    let created = computed(move || {
        if !props.shown.get() {
            return None;
        }
        content.with(|result| result.as_ref()?.as_ref().ok()?.row.creation_second())
    });
    clock.follow(move || created.get().map(|at| crate::clock::due(at, clock.now())));
    let age = computed(move || {
        created
            .get()
            .map(|at| crate::presentation::age_at(at, clock.now()))
    });
    effect(move || cx.emit(ResourcePageAgeEvent::Change(age.get().unwrap_or_default())));
    view().hidden()
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct ResourcePageHostProps {
    /// Retained page key allocated by the Rust workspace owner.
    pub page_id: Prop<u32>,
    /// TSX page presentation; native document widgets inherit the captured page.
    pub children: Prop<Children>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum ResourcePageHostEvent {
    /// Bounded facts for this page only. Resource objects/YAML never enter the VM.
    Change(ResourceView),
}
/// A retained resource's read model and native document owner.
#[component]
pub fn ResourcePageHost(
    props: ResourcePageHostProps,
    cx: Scope<ResourcePageHostEvent>,
) -> impl IntoElement {
    let controller = use_context::<Controller>().expect("resource pages belong in Workspace");
    let page = controller
        .get(props.page_id.get_untracked())
        .expect("accepted resource page key");
    provide_context(page.clone());
    effect(move || {
        let content = page.content.get();
        let mut model = ResourceView {
            name: page.identity.name.clone(),
            namespace: page.identity.namespace.clone(),
            uid: page.identity.uid.clone(),
            origin: page.origin.clone(),
            kind: if page.identity.kind == kithscope_kube::Kind::Pods {
                "Pod"
            } else {
                "Deployment"
            }
            .into(),
            live: page.connection.is_some(),
            loading: page.connection.is_some() && content.is_none(),
            ..Default::default()
        };
        match content {
            Some(Ok(content)) => {
                model.status = crate::presentation::resource_status(&content.row);
                model.event_count = Some(content.event_items.len() as u32);
                model.related = content
                    .related
                    .iter()
                    .map(|target| RelatedView {
                        uid: target.uid.clone(),
                        name: target.name.clone(),
                        kind: if target.kind == kithscope_kube::Kind::Pods {
                            "Pod"
                        } else {
                            "Deployment"
                        }
                        .into(),
                        summary: content
                            .related_summaries
                            .get(&target.uid)
                            .cloned()
                            .unwrap_or_default(),
                    })
                    .collect();
                model.related_message = content.related_message.clone();
                let overview = &content.overview;
                model.detail = overview.detail.clone();
                if page.values_shown.get() {
                    overview.protected.reveal(&mut model.detail);
                }
                page.link_errors.with(|errors| {
                    for (target, message) in errors {
                        if let Some(link) = model.detail.links.iter_mut().find(|l| *l == target) {
                            link.error = message.clone();
                        }
                    }
                });
                model.conditions = overview
                    .conditions
                    .iter()
                    .map(|p| ConditionView {
                        tone: match kithscope_core::condition::attention(&p.name, &p.status) {
                            kithscope_core::condition::ConditionAttention::Failure => "danger",
                            kithscope_core::condition::ConditionAttention::Warning => "warning",
                            _ => "muted",
                        }
                        .into(),
                        name: p.name.clone(),
                        status: p.status.clone(),
                        reason: p.reason.clone(),
                        message: p.message.clone(),
                    })
                    .collect();
                model.containers = overview
                    .containers
                    .iter()
                    .map(|p| ContainerView {
                        resources: p.resources.clone(),
                        allocations: p
                            .allocations
                            .iter()
                            .map(|(name, request, limit)| AllocationView {
                                name: name.clone(),
                                request: crate::workspace::quantity_text(name, request),
                                limit: crate::workspace::quantity_text(name, limit),
                                ..Default::default()
                            })
                            .collect(),
                        ports: p.ports.clone(),
                        probes: p.probes.clone(),
                        name: p.name.clone(),
                        image: p.image.clone(),
                        state: p.state.clone(),
                        previous: p.previous.clone(),
                        ready: p.ready,
                        restarts: p.restarts,
                        init: p.init,
                        ephemeral: p.ephemeral,
                        stdin: p.stdin,
                        tty: p.tty,
                    })
                    .collect();
                if let Some(issue) = &overview.issue {
                    model.issue = issue.title.clone();
                    model.issue_message = issue.message.clone();
                }
                let now = crate::worker::now();
                (model.summary, model.rollout) = summarize(
                    &model.kind,
                    &content.row,
                    overview,
                    &model.containers,
                    &model.detail,
                    now,
                );
                model.events = recent_events(&content.event_items, now);
                model.labels = overview.labels.clone();
                model.created = fact(&overview.facts, "Created")
                    .map(short_time)
                    .unwrap_or_default();
                model.map =
                    relationship_map(&model.kind, &model.name, &model.detail, &model.related, "");
            }
            Some(Err(error)) => {
                model.unavailable = matches!(
                    error.kind,
                    kithscope_kube::ErrorKind::NotFound | kithscope_kube::ErrorKind::Replaced
                );
                model.error = error.message;
            }
            None if page.connection.is_none() => {
                model.error =
                    "Explicit developer fixture · API details unavailable for this generated row."
                        .into()
            }
            None => {}
        }
        cx.emit(ResourcePageHostEvent::Change(model));
    });
    view().flex_1().min_w(px(0.)).child(props.children)
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ResourceDocumentProps {
    /// Show YAML when true, otherwise retained Events for this UID.
    pub yaml: Prop<bool>,
    /// Focus the YAML find field with Cmd/Ctrl+F while the page is on screen.
    pub find_shortcut: Prop<Option<bool>>,
    /// Document-local actions; large document text stays in the Rust owner.
    pub children: Prop<Children>,
}
/// Native selectable documents keep large text outside the presentation bridge.
#[component]
pub fn ResourceDocument(props: ResourceDocumentProps) -> impl IntoElement {
    let page = use_context::<Page>().expect("document belongs to a retained page");
    let document = page.content;
    let content = move || match document.get() {
        Some(Ok(content)) => {
            if props.yaml.get() {
                content.yaml.clone()
            } else {
                content.events.clone()
            }
        }
        Some(Err(error)) => error.message,
        None => "Resource document unavailable.".into(),
    };
    dynamic(move || {
        if props.yaml.get() {
            view()
                .flex_1()
                .min_h(px(0.))
                .child(crate::editing::document_toolbar(
                    content,
                    move || matches!(document.get(), Some(Ok(_))),
                    props.children,
                ))
                .child(crate::editing::yaml_view(
                    content,
                    "Retained resource YAML",
                    || 480.,
                    move || props.find_shortcut.get().unwrap_or(false),
                ))
                .into_element()
        } else {
            // The same Event cards as the inspector, for this page's original UID.
            let events = match document.get() {
                Some(Ok(content)) => crate::resource_overview::events_section(
                    &content.event_items,
                    content.events.clone(),
                    content.event_notice.clone(),
                )
                .into_element(),
                _ => text(content())
                    .typeset(TextStyle::Caption)
                    .selectable(true)
                    .into_element(),
            };
            nsh_core::element::scroll()
                .flex_1()
                .min_h(px(0.))
                .label("Retained resource events")
                .child(view().max_w(px(960.)).flex_shrink_0().child(events))
                .into_element()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detail_model::{DetailLink, DetailModel};

    fn overview(kind: &str, facts: &[(&str, &str)]) -> crate::inspection::Overview {
        crate::inspection::Overview {
            detail: DetailModel::default(),
            protected: Default::default(),
            kind: kind.into(),
            facts: facts
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
            conditions: Vec::new(),
            containers: Vec::new(),
            issue: None,
            labels: Vec::new(),
        }
    }
    fn container(name: &str, ready: Option<bool>, init: bool) -> ContainerView {
        ContainerView {
            name: name.into(),
            image: "registry.example/team/app:1.2".into(),
            ready,
            init,
            state: "Running".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_deployment_summary_counts_replicas_and_names_its_rollout() {
        let row = kithscope_core::fixtures(1, 1, 1_750_000_000)[0].clone();
        let facts = overview(
            "Deployment",
            &[
                ("Desired replicas", "3"),
                ("Ready replicas", "2"),
                ("Updated replicas", "3"),
                ("Unavailable replicas", "1"),
                ("Strategy", "RollingUpdate"),
                ("Max surge", "25%"),
                ("Max unavailable", "25%"),
                ("Revision", "4"),
            ],
        );
        let containers = [container("app", None, false)];
        let (summary, rollout) = summarize(
            "Deployment",
            &row,
            &facts,
            &containers,
            &DetailModel::default(),
            row.created_at + 7_200,
        );
        let tile = |label: &str| summary.iter().find(|s| s.label == label).unwrap();
        assert_eq!(
            (tile("Ready").value.as_str(), tile("Ready").unit.as_str()),
            ("2", "of 3")
        );
        assert_eq!(tile("Ready").dots, ["success", "success", "warning"]);
        assert_eq!(tile("Up to date").detail, "Revision 4");
        assert_eq!(tile("Strategy").value, "Rolling");
        assert_eq!(tile("Strategy").detail, "25% surge · 25% unavailable");
        assert_eq!(tile("Image").value, "app:1.2");
        assert_eq!(tile("Age").value, "2h");
        assert_eq!(
            (
                rollout.shown,
                rollout.desired,
                rollout.ready,
                rollout.unavailable
            ),
            (true, 3, 2, 1)
        );
    }

    #[test]
    fn a_pod_summary_counts_only_regular_containers_and_links_its_node() {
        let mut row = kithscope_core::fixtures(1, 1, 1_000)[0].clone();
        row.restarts = 2;
        row.cpu_reported = false;
        row.memory_reported = false;
        let facts = overview(
            "Pod",
            &[
                ("Node", "worker-01"),
                ("Pod IP", "10.0.0.7"),
                ("QoS class", "Burstable"),
            ],
        );
        let containers = [
            container("setup", Some(true), true),
            container("app", Some(true), false),
            container("sidecar", Some(false), false),
        ];
        let mut detail = DetailModel::default();
        detail.links.push(DetailLink {
            kind: "Node".into(),
            name: "worker-01".into(),
            ..Default::default()
        });
        let (summary, rollout) =
            summarize("Pod", &row, &facts, &containers, &detail, row.created_at);
        let tile = |label: &str| summary.iter().find(|s| s.label == label).unwrap();
        assert_eq!(
            (tile("Ready").value.as_str(), tile("Ready").unit.as_str()),
            ("1", "of 2")
        );
        assert_eq!(tile("Ready").dots, ["success", "warning"]);
        assert_eq!(tile("Restarts").tone, "warning");
        assert_eq!(
            (tile("Node").link, tile("Node").detail.as_str()),
            (1, "10.0.0.7 · Burstable")
        );
        assert!(
            summary.iter().all(|s| s.label != "CPU · Memory"),
            "no usage, no tile"
        );
        assert!(!rollout.shown);
    }

    #[test]
    fn the_map_runs_from_the_top_owner_to_this_object_then_its_node_and_pods() {
        let mut detail = DetailModel::default();
        for (kind, name) in [
            ("ReplicaSet", "web-6f9c"),
            ("Deployment", "web"),
            ("Node", "worker-01"),
        ] {
            detail.links.push(DetailLink {
                kind: kind.into(),
                name: name.into(),
                ..Default::default()
            });
        }
        // Owners nearest first: the ReplicaSet, then the Deployment.
        detail.owners = vec![1, 2];
        let related = [RelatedView {
            uid: "deploy-uid".into(),
            name: "web".into(),
            kind: "Deployment".into(),
            summary: String::new(),
        }];
        let map = relationship_map("Pod", "web-6f9c-x2h8n", &detail, &related, "");
        let names: Vec<(&str, bool, bool)> = map
            .iter()
            .map(|n| (n.name.as_str(), n.current, n.branch))
            .collect();
        assert_eq!(
            names,
            [
                ("web", false, false),
                ("web-6f9c", false, false),
                ("web-6f9c-x2h8n", true, false),
                ("worker-01", false, true),
            ]
        );
        // The owning Deployment opens as the related page, by UID.
        assert_eq!(map[0].related, "deploy-uid");
        assert_eq!((map[1].link, map[3].link), (1, 3));
    }
}
