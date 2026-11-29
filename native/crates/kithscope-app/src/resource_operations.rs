//! Reviewed resource actions. A modal retains its original connection and UID.
use crate::resource_drain::{Drain, SessionGuard};
use crate::workspace;
use kithscope_kube::operations::DrainEvent;
use kithscope_kube::{
    Connection,
    dynamic::{ResourceTarget, ResourceType},
    ecosystem::EcosystemPreview,
    operations::{Mutation, MutationOutcome, OperationPreview},
};
use nsh_core::prelude::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Scale,
    Restart,
    Rollback,
    RunJob,
    Cordon,
    Drain,
    Delete,
    Suspend,
    ArgoSync,
    ArgoRefresh,
    FluxReconcile,
    /// Suspends or resumes a Flux object, following its `spec.suspend`.
    FluxSuspend,
}
impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Self::Scale => "Scale",
            Self::Restart => "Restart",
            Self::Rollback => "Roll back",
            Self::RunJob => "Run now",
            Self::Cordon => "Cordon",
            Self::Drain => "Drain",
            Self::Delete => "Delete",
            Self::Suspend => "Suspend",
            Self::ArgoSync => "Sync",
            Self::ArgoRefresh => "Refresh",
            Self::FluxReconcile => "Reconcile",
            Self::FluxSuspend => "Suspend",
        }
    }
    fn editable(self) -> bool {
        matches!(
            self,
            Self::Scale
                | Self::Rollback
                | Self::RunJob
                | Self::Drain
                | Self::ArgoSync
                | Self::ArgoRefresh
        )
    }
    fn gitops(self) -> bool {
        matches!(
            self,
            Self::ArgoSync | Self::ArgoRefresh | Self::FluxReconcile | Self::FluxSuspend
        )
    }
    /// The menu item for a resource whose Flux `spec.suspend` is `suspended`.
    pub fn label(self, suspended: bool) -> &'static str {
        if self == Self::Cordon && suspended {
            "Uncordon"
        } else if matches!(self, Self::FluxSuspend | Self::Suspend) && suspended {
            "Resume"
        } else {
            self.menu_label()
        }
    }
    /// Whether a menu item names this action, in either suspend state.
    pub fn named(self, label: &str) -> bool {
        self.label(false) == label || self.label(true) == label
    }
    /// The row menu item: each opens the reviewed dialog.
    pub fn menu_label(self) -> &'static str {
        self.title()
    }
}
pub(crate) fn actions(r: &ResourceType) -> Vec<Action> {
    let mut out = vec![];
    if r.supports_subresource("scale", "update") {
        out.push(Action::Scale);
    }
    if r.supports("patch")
        && r.group == "apps"
        && matches!(r.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet")
    {
        out.push(Action::Restart);
    }
    if r.supports("patch") && r.group == "apps" && r.kind == "Deployment" {
        out.push(Action::Rollback);
    }
    if r.group == "batch" && r.kind == "CronJob" {
        out.push(Action::RunJob);
    }
    if r.supports("patch") && r.group.is_empty() && r.kind == "Node" {
        out.push(Action::Cordon);
        out.push(Action::Drain);
    }
    if r.supports("patch") && r.group == "batch" && matches!(r.kind.as_str(), "Job" | "CronJob") {
        out.push(Action::Suspend);
    }
    match kithscope_kube::backend::gitops(&r.group, &r.kind) {
        _ if !r.supports("patch") => {}
        Some(kithscope_kube::backend::GitOps::Argo) => {
            out.extend([Action::ArgoSync, Action::ArgoRefresh]);
        }
        Some(kithscope_kube::backend::GitOps::Flux) => {
            out.extend([Action::FluxReconcile, Action::FluxSuspend]);
        }
        None => {}
    }
    if r.supports("delete") {
        out.push(Action::Delete);
    }
    out
}
#[derive(Clone)]
struct Target {
    connection: Connection,
    target: ResourceTarget,
    action: Action,
}
#[derive(Clone, Default)]
struct State {
    visible: bool,
    busy: bool,
    generation: u64,
    input: String,
    initial_replicas: Option<u32>,
    stage: String,
    message: String,
    summary: String,
    target: Option<Arc<Target>>,
    preview: Option<Arc<OperationPreview>>,
    suspended: bool,
    /// Node: spec.unschedulable when the dialog opened.
    cordoned: bool,
    /// Deployment: revisions to roll back to, newest first, current excluded.
    revision_page: usize,
    revisions: Arc<Vec<kithscope_kube::operations::RolloutRevision>>,
    /// Node drain: options, the reviewed plan and the running session.
    drain: Drain,
    /// Argo CD: Prune on Sync, Hard on Refresh.
    flag: bool,
    /// A reviewed GitOps controller patch, submitted at most once.
    ecosystem: Option<Arc<EcosystemPreview>>,
}
impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.revision_page == other.revision_page
            && self.initial_replicas == other.initial_replicas
            && (
                self.visible,
                self.busy,
                self.generation,
                &self.input,
                &self.stage,
                &self.message,
                &self.summary,
                self.suspended,
                self.cordoned,
                &self.revisions,
                &self.drain,
                self.flag,
            ) == (
                other.visible,
                other.busy,
                other.generation,
                &other.input,
                &other.stage,
                &other.message,
                &other.summary,
                other.suspended,
                other.cordoned,
                &other.revisions,
                &other.drain,
                other.flag,
            )
    }
}
/// Only non-sensitive identity fields disclose values. All other changes name the field.
fn template_changes(preview: &OperationPreview) -> String {
    use serde_json::Value;
    fn walk(path: &str, old: Option<&Value>, new: Option<&Value>, rows: &mut Vec<String>) {
        if old == new || rows.len() > 128 {
            return;
        }
        if let (Some(a), Some(b)) = (
            old.and_then(Value::as_object),
            new.and_then(Value::as_object),
        ) {
            for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
                if rows.len() > 128 {
                    break;
                }
                walk(&format!("{path}/{key}"), a.get(key), b.get(key), rows);
            }
        } else if let (Some(a), Some(b)) =
            (old.and_then(Value::as_array), new.and_then(Value::as_array))
        {
            for i in 0..a.len().max(b.len()) {
                if rows.len() > 128 {
                    break;
                }
                walk(&format!("{path}/{i}"), a.get(i), b.get(i), rows);
            }
        } else if path == "/spec/serviceAccountName"
            || path
                .strip_prefix("/spec/containers/")
                .and_then(|p| p.split_once('/'))
                .is_some_and(|(i, k)| i.parse::<usize>().is_ok() && k == "image")
        {
            let label = |v: Option<&Value>| {
                v.and_then(Value::as_str)
                    .unwrap_or("—")
                    .chars()
                    .take(256)
                    .collect::<String>()
            };
            rows.push(format!("{path}: {} → {}", label(old), label(new)));
        } else {
            rows.push(format!(
                "{}: {}",
                path.chars().take(256).collect::<String>(),
                if old.is_none() {
                    "added"
                } else if new.is_none() {
                    "removed"
                } else {
                    "changed"
                }
            ));
        }
    }
    fn template(v: &Value) -> Option<&Value> {
        v.pointer("/spec/template")
    }
    let (Some(old), Some(new)) = (
        preview.before.as_ref().and_then(template),
        preview.dry_run.as_ref().and_then(template),
    ) else {
        return "Admitted Pod template unavailable.".into();
    };
    let mut rows = Vec::new();
    walk("", Some(old), Some(new), &mut rows);
    if rows.len() > 128 {
        rows.truncate(128);
        rows.push("Additional changes omitted.".into());
    }
    if rows.is_empty() {
        "No Pod template changes.".into()
    } else {
        rows.join("\n")
    }
}
/// Kubernetes Scale.spec.replicas is a non-negative int32.
fn replica_count(input: &str) -> Option<u32> {
    input.parse::<u32>().ok().filter(|n| *n <= i32::MAX as u32)
}

#[derive(Clone, Copy)]
pub(crate) struct Controller {
    state: Signal<State>,
}
impl Controller {
    pub fn new() -> Self {
        Self {
            state: signal(State::default()),
        }
    }
    pub fn begin(
        self,
        c: workspace::State,
        connection: Connection,
        target: ResourceTarget,
        action: Action,
    ) {
        if !actions(&target.resource).contains(&action) || self.state.with(|s| s.visible) {
            return;
        }
        let generation = self.state.with(|s| s.generation.wrapping_add(1));
        let captured = Arc::new(Target {
            connection,
            target,
            action,
        });
        self.state.set(State {
            visible: true,
            busy: true,
            generation,
            stage: "input".into(),
            target: Some(captured.clone()),
            ..Default::default()
        });
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            let object = captured
                .connection
                .resource_values(
                    &captured.target,
                    kithscope_kube::dynamic::ValueAccess::MetadataOnly,
                )
                .await?;
            let (current, revisions) = if captured.action == Action::Rollback {
                (
                    captured
                        .connection
                        .rollout_current_revision(&captured.target)
                        .await?,
                    captured
                        .connection
                        .rollout_revisions(&captured.target)
                        .await?,
                )
            } else {
                (None, Vec::new())
            };
            Ok::<_, kithscope_kube::Error>((object, current, revisions))
        });
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.state.update(|s| {
                    if s.generation != generation || !s.visible {
                        return;
                    }
                    s.busy = false;
                    match result {
                        Ok(Ok((o, current, mut revisions))) => {
                            s.input = o
                                .pointer("/spec/replicas")
                                .and_then(serde_json::Value::as_u64)
                                .map_or(String::new(), |n| n.to_string());
                            s.initial_replicas = replica_count(&s.input);
                            s.suspended = o
                                .pointer("/spec/suspend")
                                .and_then(serde_json::Value::as_bool)
                                .unwrap_or(false);
                            s.cordoned = o
                                .pointer("/spec/unschedulable")
                                .and_then(serde_json::Value::as_bool)
                                .unwrap_or(false);
                            match s.target.as_ref().map(|t| t.action) {
                                Some(Action::Rollback) => {
                                    // The current revision is not a rollback target.
                                    revisions.retain(|r| {
                                        r.revision
                                            .zip(current)
                                            .is_some_and(|(revision, current)| revision < current)
                                    });

                                    s.input = if revisions.is_empty() {
                                        String::new()
                                    } else {
                                        "0".into()
                                    };
                                    if revisions.is_empty() {
                                        s.message = if current.is_none() {
                                            "Current revision unavailable."
                                        } else {
                                            "No earlier revision to roll back to."
                                        }
                                        .into();
                                    }
                                    s.revisions = Arc::new(revisions);
                                }
                                Some(Action::RunJob) => {
                                    let name = o["metadata"]["name"].as_str().unwrap_or("job");
                                    s.input = job_name(name, &jiff::Timestamp::now());
                                }
                                _ => {}
                            }
                        }
                        Ok(Err(e)) => {
                            s.stage = "failed".into();
                            s.message = e.to_string();
                        }
                        Err(_) => {
                            s.stage = "failed".into();
                            s.message = "Resource read was cancelled.".into();
                        }
                    }
                });
                let ready = self.state.with(|s| {
                    s.visible
                        && s.generation == generation
                        && s.stage == "input"
                        && !action.editable()
                });
                if ready {
                    if action.gitops() {
                        self.review_gitops(c);
                    } else {
                        self.review(c);
                    }
                }
            })
        });
    }
    fn command(self, c: workspace::State, command: OperationCommand) {
        match command.action.as_str() {
            "cancel" => self.state.update(|s| {
                if s.stage != "applying" {
                    let generation = s.generation.wrapping_add(1);
                    *s = State {
                        generation,
                        ..Default::default()
                    };
                }
            }),
            "nextRevisions" | "previousRevisions" => self.state.update(|s| {
                if s.stage != "input" || s.busy {
                    return;
                }
                let last = s.revisions.len().saturating_sub(1) / 32;
                s.revision_page = if command.action == "nextRevisions" {
                    (s.revision_page + 1).min(last)
                } else {
                    s.revision_page.saturating_sub(1)
                };
            }),
            "input" => self.state.update(|s| {
                if !s.busy && s.stage == "input" {
                    let value = command.value.unwrap_or_default();
                    s.input = value.chars().take(1024).collect();
                    s.preview = None;
                }
            }),
            "increaseReplicas" | "decreaseReplicas" => self.state.update(|s| {
                if s.busy
                    || s.stage != "input"
                    || !s.target.as_ref().is_some_and(|t| t.action == Action::Scale)
                {
                    return;
                }
                if let Some(count) = replica_count(&s.input) {
                    let next = if command.action == "increaseReplicas" {
                        (count + 1).min(i32::MAX as u32)
                    } else {
                        count.saturating_sub(1)
                    };
                    s.input = next.to_string();
                }
            }),
            "option" if self.is_gitops() => self.state.update(|s| {
                if !s.busy && s.stage == "input" {
                    s.flag = !s.flag;
                }
            }),
            "option" => self.state.update(|s| {
                if !s.busy && s.stage == "input" {
                    s.drain
                        .options
                        .toggle(command.value.as_deref().unwrap_or_default());
                }
            }),
            "back" => self.state.update(|s| {
                if s.busy || s.stage != "review" {
                    return;
                }
                if s.target
                    .as_ref()
                    .is_some_and(|t| t.action.editable() && t.action != Action::Drain)
                {
                    s.ecosystem = None;
                    s.preview = None;
                    s.summary.clear();
                    s.message.clear();
                    s.stage = "input".into();
                } else if s.drain.plan.is_some() {
                    s.stage = "input".into();
                    s.message.clear();
                    s.drain.clear_review();
                }
            }),
            "stop" => self.stop(),
            "review" if self.is_drain() => self.review_drain(c),
            "apply" if self.is_drain() => self.apply_drain(c),
            "review" if self.is_gitops() => self.review_gitops(c),
            "apply" if self.is_gitops() => self.apply_gitops(c),
            "review" => self.review(c),
            "apply" => self.apply(c),
            _ => (),
        }
    }
    fn review(self, c: workspace::State) {
        let next = self.state.with(|s| {
            if !s.visible || s.busy || s.stage != "input" {
                return None;
            }
            let target = s.target.clone()?;
            if target.action == Action::Scale
                && s.initial_replicas.is_some()
                && replica_count(&s.input) == s.initial_replicas
            {
                return None;
            }
            Some((target, s.generation, s.input.clone(), s.suspended))
        });
        let Some((captured, generation, input, suspended)) = next else {
            return;
        };
        let mutation = match captured.action {
            Action::Scale => {
                let Some(replicas) = replica_count(&input) else {
                    self.state.update(|s| {
                        s.message = "Enter a whole replica count from 0 to 2147483647.".into()
                    });
                    return;
                };
                Mutation::Scale {
                    target: captured.target.clone(),
                    replicas,
                }
            }
            Action::Restart => Mutation::Restart {
                target: captured.target.clone(),
                timestamp: jiff::Timestamp::now().to_string(),
            },
            Action::Delete => Mutation::Delete {
                target: captured.target.clone(),
                grace_seconds: None,
                foreground: false,
            },
            Action::Suspend => Mutation::Suspend {
                target: captured.target.clone(),
                suspended: !suspended,
            },
            Action::Cordon => Mutation::Cordon {
                target: captured.target.clone(),
                unschedulable: !self.state.with(|s| s.cordoned),
            },
            Action::Drain
            | Action::ArgoSync
            | Action::ArgoRefresh
            | Action::FluxReconcile
            | Action::FluxSuspend => return,
            Action::RunJob => {
                let name = input.trim().to_owned();
                if !valid_name(&name) {
                    self.state.update(|s| {
                        s.message = "Use a lowercase DNS name of up to 63 characters.".into()
                    });
                    return;
                }
                Mutation::RunCronJob {
                    target: captured.target.clone(),
                    job_name: name,
                }
            }
            Action::Rollback => {
                let chosen = self.state.with(|s| {
                    input
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| s.revisions.get(i).cloned())
                });
                let Some(chosen) = chosen else {
                    self.state
                        .update(|s| s.message = "Choose a revision.".into());
                    return;
                };
                Mutation::Rollback {
                    target: captured.target.clone(),
                    revision: Box::new(chosen.target),
                }
            }
        };
        self.state.update(|s| {
            s.busy = true;
            s.message = "Checking the original resource and server validation…".into();
        });
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            captured
                .connection
                .preview_mutation(mutation, generation)
                .await
                .map(|preview| {
                    let diff = if captured.action == Action::Rollback {
                        template_changes(&preview)
                    } else {
                        String::new()
                    };
                    (preview, diff)
                })
        });
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.state.update(|s| {
                    if s.generation != generation || !s.visible { return; }
                    s.busy = false;
                    match result {
                        Ok(Ok((preview, diff))) => {
                            s.summary = match s.target.as_ref().map(|t| t.action) {
                                Some(Action::Scale) => {
                                    let replicas = |o: Option<&serde_json::Value>| o.and_then(|v| v.pointer("/spec/replicas")?.as_u64()).map(|v|v.to_string());
                                    let before = replicas(preview.before.as_ref()).unwrap_or_else(|| "Not reported".into());
                                    let admitted = replicas(preview.dry_run.as_ref());
                                    match admitted {
                                        Some(n) if n == input => format!("Replicas: {before} → {n}"),
                                        Some(n) => format!("Replicas: {before} → {n} (requested {input})"),
                                        None => format!("Requested {input} replicas. The server did not report the resulting count."),
                                    }
                                }
                                Some(Action::Restart) if preview.before.as_ref().is_some_and(|v| v.pointer("/spec/paused").and_then(|x|x.as_bool())==Some(true)) => "Rollout paused. Pods will restart after the Deployment resumes.".into(),
                                Some(Action::Restart) => "Replaces Pods through the workload's configured rollout strategy.".into(),
                                Some(Action::Delete) => "Deletes this original resource UID. Kubernetes controllers may recreate managed resources; deleting a resource can interrupt service.".into(),
                                Some(Action::Suspend) => if suspended { "Resumes scheduling/execution." } else { "Suspends new scheduling/execution; already running work can be affected by its controller." }.into(),
                                Some(Action::Cordon) => if s.cordoned { "New Pods can schedule on this Node again." } else { "No new Pods schedule on this Node; running Pods stay." }.into(),
                                Some(Action::Drain) => String::new(),
                                Some(Action::RunJob) => format!("Creates Job {input} from this CronJob's template."),
                                Some(Action::Rollback) => input.parse::<usize>().ok().and_then(|i| s.revisions.get(i)).map_or_else(String::new, |r| format!("Pod template from revision {}: {}\n{}", r.revision.unwrap_or_default(), r.images.join(", "), diff)),
                                Some(_) | None => String::new(),
                            };
                            s.preview = Some(Arc::new(preview));
                            s.stage = "review".into();
                            s.message = if s.target.as_ref().is_some_and(|t| t.action == Action::Scale) {
                                "Server dry-run passed."
                            } else {
                                "Server validation passed. Confirm to submit this reviewed operation once."
                            }.into();
                        }
                        Ok(Err(e)) => s.message = e.to_string(),
                        Err(_) => s.message = "Validation was cancelled.".into(),
                    }
                });
            });
        });
    }

    fn apply(self, c: workspace::State) {
        let next = self.state.with(|s| {
            if !s.visible || s.busy || s.stage != "review" {
                return None;
            }
            Some((s.target.clone()?, s.preview.clone()?, s.generation))
        });
        let Some((captured, preview, generation)) = next else {
            return;
        };
        self.state.update(|s| {
            s.busy = true;
            s.stage = "applying".into();
            s.message = "Submitting the reviewed operation…".into();
        });
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let accepted_message = format!(
            "{} requested for {}.",
            captured
                .action
                .label(self.state.with(|s| s.suspended || s.cordoned)),
            captured.target.name
        );
        let workflow = use_context::<crate::resource_workflow::Controller>();
        let toggle_target =
            matches!(captured.action, Action::Cordon | Action::Suspend).then(|| {
                (
                    captured.target.clone(),
                    preview
                        .before
                        .as_ref()
                        .and_then(|v| v["metadata"]["resourceVersion"].as_str())
                        .map(str::to_owned),
                )
            });
        let job = runtime.spawn(async move { captured.connection.apply_mutation(&preview).await });
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.state.update(|s| {
                    if s.generation != generation { return; }
                    s.busy = false;
                    s.preview = None;
                    match result {
                        Ok(Ok(MutationOutcome::Accepted { object, .. })) => {
                            if let (Some(workflow), Some((target, version))) = (workflow, toggle_target) {
                                workflow.accept_toggle(&target, version.as_deref(), &object);
                            }
                            crate::tsx::TerminalNotice::show(c.terminal_notice, accepted_message, false);
                            *s = State { generation, stage: "accepted".into(), ..Default::default() };
                        }
                        Ok(Ok(MutationOutcome::Unknown { error, .. })) => {
                            s.stage = "unknown".into();
                            s.message = format!("Outcome unknown. Do not repeat automatically. Inspect the original resource before preparing another action. {error}");
                        }
                        Ok(Err(e)) => { s.stage = "failed".into(); s.message = e.to_string(); }
                        Err(_) => {
                            s.stage = "unknown".into();
                            s.message = "Operation response was cancelled. Inspect the original resource before another action.".into();
                        }
                    }
                });
            });
        });
    }

    fn is_gitops(self) -> bool {
        self.state
            .with(|s| s.target.as_ref().is_some_and(|t| t.action.gitops()))
    }
    /// The backend prepares the exact UID/resourceVersion-tested patch and the
    /// server dry-runs it; nothing is written yet.
    fn review_gitops(self, c: workspace::State) {
        use kithscope_kube::ecosystem::EcosystemAction as E;
        let next = self.state.with(|s| {
            if !s.visible || s.busy || s.stage != "input" {
                return None;
            }
            let captured = s.target.clone()?;
            let action = match captured.action {
                Action::ArgoSync => E::ArgoSync {
                    revision: None,
                    prune: s.flag,
                },
                Action::ArgoRefresh => E::ArgoRefresh { hard: s.flag },
                Action::FluxReconcile => E::FluxReconcile,
                Action::FluxSuspend => E::FluxSuspend(!s.suspended),
                _ => return None,
            };
            Some((captured, action, s.generation, s.flag))
        });
        let Some((captured, action, generation, flag)) = next else {
            return;
        };
        self.state.update(|s| {
            s.busy = true;
            s.message = "Checking the original resource and server validation…".into();
        });
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            captured
                .connection
                .prepare_ecosystem_action(&captured.target, action)
                .await
        });
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.state.update(|s| {
                    if s.generation != generation || !s.visible || s.stage != "input" {
                        return;
                    }
                    s.busy = false;
                    match result {
                        Ok(Ok(preview)) => {
                            let option = match s.target.as_ref().map(|t| t.action) {
                                Some(Action::ArgoSync) if flag => " · Prune",
                                Some(Action::ArgoRefresh) if flag => " · Hard refresh",
                                _ => "",
                            };
                            s.summary = format!("{}{option}", preview.summary);
                            s.ecosystem = Some(Arc::new(preview));
                            s.stage = "review".into();
                            s.message = "Server validation passed. Confirm to submit this reviewed operation once.".into();
                        }
                        Ok(Err(e)) => s.message = e.to_string(),
                        Err(_) => s.message = "Validation was cancelled.".into(),
                    }
                });
            });
        });
    }
    /// Submits the reviewed patch once. A failure keeps the dialog and its
    /// message; the spent review cannot be submitted again.
    fn apply_gitops(self, c: workspace::State) {
        let next = self.state.with(|s| {
            if !s.visible || s.busy || s.stage != "review" {
                return None;
            }
            Some((s.ecosystem.clone()?, s.generation))
        });
        let Some((preview, generation)) = next else {
            return;
        };
        self.state.update(|s| {
            s.ecosystem = None;
            s.busy = true;
            s.stage = "applying".into();
            s.message = "Submitting the reviewed operation…".into();
        });
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move { preview.apply().await });
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.state.update(|s| {
                    if s.generation != generation {
                        return;
                    }
                    s.busy = false;
                    match result {
                        Ok(Ok(_)) => {
                            let message = s.target.as_ref().map_or_else(|| "Request accepted.".into(), |t| format!("{} requested for {}.", t.action.label(s.suspended || s.cordoned), t.target.name));
                            crate::tsx::TerminalNotice::show(c.terminal_notice, message, false);
                            *s = State { generation, stage: "accepted".into(), ..Default::default() };
                        }
                        Ok(Err(e))
                            if matches!(
                                e.kind,
                                kithscope_kube::ErrorKind::Offline
                                    | kithscope_kube::ErrorKind::Timeout
                                    | kithscope_kube::ErrorKind::Tls
                            ) =>
                        {
                            s.stage = "unknown".into();
                            s.message = e.to_string();
                        }
                        Ok(Err(e)) => {
                            s.stage = "failed".into();
                            s.message = e.to_string();
                        }
                        Err(_) => {
                            s.stage = "unknown".into();
                            s.message = "Operation response was cancelled. Inspect the original resource before another action.".into();
                        }
                    }
                });
            });
        });
    }
    fn is_drain(self) -> bool {
        self.state
            .with(|s| s.target.as_ref().is_some_and(|t| t.action == Action::Drain))
    }
    /// Reads the Node's cordon state and previews the drain with the chosen
    /// options. The server sees only reads and a dry-run cordon.
    fn review_drain(self, c: workspace::State) {
        let next = self.state.with(|s| {
            if !s.visible || s.busy || s.stage != "input" {
                return None;
            }
            Some((s.target.clone()?, s.generation, s.drain.options))
        });
        let Some((captured, generation, options)) = next else {
            return;
        };
        self.state.update(|s| {
            s.busy = true;
            s.message.clear();
        });
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            let node = captured
                .connection
                .resource_values(
                    &captured.target,
                    kithscope_kube::dynamic::ValueAccess::MetadataOnly,
                )
                .await?;
            let cordoned = node
                .pointer("/spec/unschedulable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let plan = captured
                .connection
                .preview_drain(&captured.target, options.kube())
                .await?;
            Ok::<_, kithscope_kube::Error>((cordoned, plan))
        });
        c.owner.run(|| {
            spawn(async move {
                let result = job.await;
                self.state.update(|s| {
                    if s.generation != generation || !s.visible || s.stage != "input" {
                        return;
                    }
                    s.busy = false;
                    match result {
                        Ok(Ok((cordoned, plan))) => {
                            s.cordoned = cordoned;
                            s.drain.reviewed(plan, cordoned);
                            s.stage = "review".into();
                        }
                        Ok(Err(e)) => s.message = e.to_string(),
                        Err(_) => s.message = "Review was cancelled.".into(),
                    }
                });
            });
        });
    }
    /// Starts the reviewed plan once. Its events update the dialog until it
    /// finishes, is stopped, or the dialog or the app's connection goes.
    fn apply_drain(self, c: workspace::State) {
        let next = self.state.with(|s| {
            if !s.visible || s.busy || s.stage != "review" || !s.drain.blockers.is_empty() {
                return None;
            }
            Some((
                s.target.clone()?,
                s.drain.plan.clone()?,
                s.generation,
                s.drain.session.wrapping_add(1),
            ))
        });
        let Some((captured, plan, generation, session)) = next else {
            return;
        };
        let epoch = c.kube_view.with_untracked(|v| v.epoch);
        let (tx, mut rx) = tokio::sync::mpsc::channel::<DrainEvent>(64);
        let plan = (*plan).clone();
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let task = runtime.spawn(async move {
            let mut drain = match captured.connection.drain(plan) {
                Ok(drain) => drain,
                Err(error) => {
                    let _ = tx.send(DrainEvent::Error(error)).await;
                    return;
                }
            };
            // Dropping the session (Stop, a closed dialog) aborts the drain.
            while let Some(event) = drain.events.recv().await {
                if tx.send(event).await.is_err() {
                    return;
                }
            }
        });
        let guard = Arc::new(SessionGuard(task.abort_handle()));
        self.state.update(|s| {
            s.stage = "draining".into();
            s.message.clear();
            s.drain.start(session, epoch, guard);
        });
        let current = move |s: &State| {
            s.generation == generation && s.drain.session == session && s.stage == "draining"
        };
        c.owner.run(|| {
            spawn(async move {
                while let Some(event) = rx.recv().await {
                    let mut done = false;
                    self.state.update(|s| {
                        if !current(s) {
                            done = true;
                            return;
                        }
                        if let Some(reason) = s.drain.apply(event) {
                            s.message = reason;
                        }
                        if !s.drain.outcome.is_empty() {
                            s.stage = "finished".into();
                            done = true;
                        }
                    });
                    if done {
                        return;
                    }
                }
                // The session ended without reporting an outcome.
                self.state.update(|s| {
                    if current(s) {
                        s.drain.finish(true);
                        s.stage = "finished".into();
                        s.message = "Drain session ended without a result.".into();
                    }
                });
            });
        });
    }
    /// Stop aborts the running session; it never forces or deletes.
    fn stop(self) {
        self.state.update(|s| {
            if s.stage == "draining" {
                s.drain.session = s.drain.session.wrapping_add(1);
                s.drain.finish(true);
                s.stage = "finished".into();
            }
        });
    }
    /// A changed app connection stops a drain started on the earlier one.
    fn connection_changed(self, epoch: u64) {
        if self
            .state
            .with_untracked(|s| s.stage == "draining" && s.drain.epoch != epoch)
        {
            self.stop();
        }
    }
    fn view(self) -> OperationView {
        self.state.with(|s| {
            let target = s.target.as_ref();
            let count = replica_count(&s.input);
            OperationView {
                open: s.visible,
                busy: s.busy,
                stage: s.stage.clone(),
                action: target.map_or(String::new(), |t| {
                    if matches!(t.action, Action::Suspend | Action::FluxSuspend) {
                        if s.suspended { "Resume" } else { "Suspend" }.into()
                    } else if t.action == Action::Cordon {
                        if s.cordoned { "Uncordon" } else { "Cordon" }.into()
                    } else {
                        t.action.title().into()
                    }
                }),
                name: target.map_or(String::new(), |t| t.target.name.clone()),
                kind: target.map_or(String::new(), |t| t.target.resource.kind.clone()),
                namespace: target.map_or(String::new(), |t| {
                    t.target
                        .namespace
                        .clone()
                        .unwrap_or("Cluster-scoped".into())
                }),
                origin: target.map_or(String::new(), |t| t.connection.context.to_string()),
                uid: target.map_or(String::new(), |t| t.target.uid.clone()),
                drain: s.drain.view(&s.stage),
                options: match target.map(|t| t.action) {
                    Some(Action::ArgoSync) => vec![OperationChoice {
                        value: "prune".into(),
                        label: "Prune".into(),
                        detail: s.flag.to_string(),
                    }],
                    Some(Action::ArgoRefresh) => vec![OperationChoice {
                        value: "hard".into(),
                        label: "Hard refresh".into(),
                        detail: s.flag.to_string(),
                    }],
                    _ => vec![],
                },
                valid_job_name: valid_name(&s.input),
                editable: target.is_some_and(|t| t.action.editable()),
                revision_page: s.revision_page as u32,
                revision_pages: s.revisions.len().div_ceil(32) as u32,
                admitted_replicas: s.preview.as_ref().and_then(|p| {
                    p.dry_run
                        .as_ref()?
                        .pointer("/spec/replicas")?
                        .as_u64()?
                        .try_into()
                        .ok()
                }),
                input: s.input.clone(),
                current_replicas: s.initial_replicas,
                can_increase: count.is_some_and(|n| n < i32::MAX as u32),
                can_decrease: count.is_some_and(|n| n > 0),
                can_review_scale: count.is_some() && count != s.initial_replicas,
                message: s.message.clone(),
                summary: s.summary.clone(),
                choices: s
                    .revisions
                    .iter()
                    .enumerate()
                    .skip(s.revision_page * 32)
                    .take(32)
                    .map(|(index, r)| OperationChoice {
                        value: index.to_string(),
                        label: format!("Revision {}", r.revision.unwrap_or_default()),
                        detail: r.images.join(", "),
                    })
                    .collect(),
            }
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct OperationView {
    pub editable: bool,
    pub valid_job_name: bool,
    pub admitted_replicas: Option<u32>,
    pub revision_page: u32,
    pub revision_pages: u32,
    pub open: bool,
    pub busy: bool,
    pub stage: String,
    pub action: String,
    pub name: String,
    pub kind: String,
    pub namespace: String,
    pub origin: String,
    pub uid: String,
    pub input: String,
    pub current_replicas: Option<u32>,
    pub can_increase: bool,
    pub can_decrease: bool,
    pub can_review_scale: bool,
    pub message: String,
    pub summary: String,
    /// Node drain: options, review and progress.
    pub drain: crate::resource_drain::DrainView,
    /// Choices for the input (Roll back: earlier revisions, newest first).
    pub choices: Vec<OperationChoice>,
    /// Checkbox options (Argo CD Prune, Hard refresh); `detail` is "true"
    /// when checked.
    pub options: Vec<OperationChoice>,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct OperationChoice {
    pub value: String,
    pub label: String,
    pub detail: String,
}
/// `{cronjob}-manual-{yyyymmddhhmm}`, bounded to a DNS name.
fn job_name(cronjob: &str, now: &jiff::Timestamp) -> String {
    let stamp = now.strftime("%Y%m%d%H%M").to_string();
    let suffix = format!("-manual-{stamp}");
    let room = 63usize.saturating_sub(suffix.len());
    let base: String = cronjob.chars().take(room).collect();
    format!("{}{suffix}", base.trim_end_matches('-'))
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct OperationCommand {
    pub sequence: u32,
    pub action: String,
    pub value: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Props)]
pub struct ResourceOperationHostProps {
    /// Ordered bounded dialog input; no resource body enters the bridge.
    pub command: Prop<Option<OperationCommand>>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum ResourceOperationHostEvent {
    /// Original target and operation status for the shared dialog.
    Change(OperationView),
}
/// Shared original-target action state for native and generic resource menus.
#[component]
pub fn ResourceOperationHost(
    props: ResourceOperationHostProps,
    cx: Scope<ResourceOperationHostEvent>,
) -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("workspace");
    let controller = use_context::<Controller>().expect("operation owner");
    let last = stored(None::<u32>);
    effect(move || {
        if let Some(command) = props.command.get() {
            if last.get().is_some_and(|s| s >= command.sequence) {
                return;
            }
            last.replace(Some(command.sequence));
            controller.command(c, command);
        }
    });
    let epoch = computed(move || c.kube_view.with(|v| v.epoch));
    effect(move || controller.connection_changed(epoch.get()));
    let workflow = use_context::<crate::resource_workflow::Controller>();
    let prior = stored(None::<OperationView>);
    // Once Kubernetes accepts a change, the shown inspector or resource tab
    // reads the resource again instead of keeping its pre-change document.
    let last_stage = stored(String::new());
    effect(move || {
        let stage = controller.state.with(|s| s.stage.clone());
        if stage == "accepted"
            && last_stage.get() != "accepted"
            && let Some(workflow) = workflow
        {
            workflow.native_command(crate::resource_workflow::ResourceWorkflowCommand {
                action: crate::resource_workflow::ResourceWorkflowAction::RefreshPage,
                ..Default::default()
            });
        }
        last_stage.replace(stage);
    });
    effect(move || {
        let view = controller.view();
        if prior.get().as_ref() != Some(&view) {
            prior.replace(Some(view.clone()));
            cx.emit(ResourceOperationHostEvent::Change(view));
        }
    });
    view()
        .w(px(0.))
        .h(px(0.))
        .accessibility_elements_hidden(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actions_require_the_discovered_kind_and_api_capability() {
        let mut resource = ResourceType {
            group: "apps".into(),
            kind: "Deployment".into(),
            ..Default::default()
        };
        assert!(actions(&resource).is_empty());
        resource.verbs.extend(["patch".into(), "delete".into()]);
        assert_eq!(
            actions(&resource),
            [Action::Restart, Action::Rollback, Action::Delete]
        );
        resource.group = "example.io".into();
        assert_eq!(actions(&resource), [Action::Delete]);
        resource
            .subresources
            .insert("scale".into(), ["update".into()].into());
        assert_eq!(actions(&resource), [Action::Scale, Action::Delete]);
        resource.group = "batch".into();
        resource.kind = "CronJob".into();
        resource.subresources.clear();
        assert_eq!(
            actions(&resource),
            [Action::RunJob, Action::Suspend, Action::Delete]
        );
        // Cordon needs the core Node kind with patch.
        resource.group = String::new();
        resource.kind = "Node".into();
        assert_eq!(
            actions(&resource),
            [Action::Cordon, Action::Drain, Action::Delete]
        );
        resource.verbs.remove("patch");
        assert_eq!(actions(&resource), [Action::Delete]);
    }
}
