//! The UI sees a command review and opaque choices, never provider output.
//! The active plan is bound to this sheet revision and only lives in Rust.
use crate::{
    connections::{self as conn, Entry},
    connections_ui::{self as ui, ConnectionsCommand},
    workspace::State,
};
use kithscope_kube::auth::{
    AuthenticatedConnection,
    cloud::{Discovery, Method, Plan, Profile, Saved, Target},
};
use nsh_core::prelude::*;
use tokio::{sync::oneshot, task::AbortHandle};

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct CloudTargetView {
    pub name: String,
    pub region: String,
    pub group: String,
    pub identifier: String,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct CloudView {
    pub revision: u32,
    pub stage: String,
    pub provider: String,
    pub account: String,
    pub scope: String,
    pub browser: bool,
    pub private: bool,
    pub cluster: String,
    pub identifier: String,
    pub executable: String,
    pub commands: Vec<String>,
    pub targets: Vec<CloudTargetView>,
    pub truncated: bool,
    pub error: String,
}
#[derive(Clone, Copy)]
pub(crate) struct Controller {
    pub view: Signal<Option<CloudView>>,
    plan: Stored<Option<Plan>>,
    targets: Stored<Vec<Target>>,
    task: Stored<Option<AbortHandle>>,
}
impl Controller {
    pub fn new() -> Self {
        Self {
            view: signal(None),
            plan: stored(None),
            targets: stored(vec![]),
            task: stored(None),
        }
    }
    pub fn cancel(self) {
        if let Some(task) = self.task.replace(None) {
            task.abort();
        }
        self.view.set(None);
        self.plan.replace(None);
        self.targets.replace(vec![]);
    }
}
fn present(plan: &Plan, stage: &str, revision: u32) -> CloudView {
    let p = plan.profile();
    let mut view = CloudView {
        revision,
        stage: stage.into(),
        provider: p.provider.code().into(),
        scope: p.scope.clone(),
        account: plan.account().into(),
        browser: p.method == Method::Browser,
        private: p.private,
        commands: plan.commands(),
        executable: plan
            .executable()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default(),
        ..Default::default()
    };
    if let Some(t) = plan.target() {
        view.cluster = t.name.clone();
        view.identifier = t.id.clone();
    }
    view
}

enum Step {
    Inspect(Profile, String),
    Reconnect(Saved),
    Discover(Plan),
    Connect(Plan, bool),
}
enum Next {
    Review(Plan),
    Choose(Discovery),
    Ready(
        Saved,
        Box<AuthenticatedConnection>,
        Option<Box<kithscope_kube::auth::ApprovalBinding>>,
    ),
}
impl Step {
    fn loading(&self) -> CloudView {
        let stage = match self {
            Self::Inspect(..) | Self::Reconnect(_) => "checking",
            Self::Discover(_) => "discovering",
            Self::Connect(..) => "connecting",
        };
        match self {
            Self::Discover(plan) | Self::Connect(plan, _) => present(plan, stage, 0),
            _ => CloudView {
                stage: stage.into(),
                ..Default::default()
            },
        }
    }
    async fn run(self, open: oneshot::Sender<String>) -> Result<Next, kithscope_kube::Error> {
        Ok(match self {
            Self::Inspect(p, exact) => {
                let plan = Plan::review(p).await?;
                Next::Review(if exact.is_empty() {
                    plan
                } else {
                    plan.exact(&exact)?
                })
            }
            Self::Reconnect(saved) => {
                let plan = Plan::reconnect(saved.clone()).await?;
                let remembered = if let Some(binding) = plan.binding(&saved) {
                    tokio::task::spawn_blocking(move || {
                        crate::exec_approvals::remembered_cloud(&binding)
                    })
                    .await
                    .unwrap_or(false)
                } else {
                    false
                };
                if remembered {
                    let (saved, auth) = plan.connect(0, open).await?;
                    Next::Ready(saved, Box::new(auth), None)
                } else {
                    Next::Review(plan)
                }
            }
            Self::Discover(plan) => Next::Choose(plan.discover(open).await?),
            Self::Connect(plan, remember) => {
                let (saved, auth) = plan.clone().connect(0, open).await?;
                let binding = if remember {
                    plan.binding(&saved).map(Box::new)
                } else {
                    None
                };
                Next::Ready(saved, Box::new(auth), binding)
            }
        })
    }
}
fn failure(c: State, message: String) {
    c.cloud.cancel();
    c.cloud.view.set(Some(CloudView {
        stage: "failed".into(),
        error: message,
        ..Default::default()
    }));
}
fn begin(c: State, step: Step) {
    let intent = conn::cancel_connect(c);
    c.connection_message.set(String::new());
    let mut state = step.loading();
    state.revision = intent as u32;
    c.cloud.view.set(Some(state));
    let runtime = c.kube_service.with(|s| s.edit_runtime());
    let (open, rx) = oneshot::channel();
    let task = runtime.spawn(step.run(open));
    c.cloud.task.replace(Some(task.abort_handle()));
    c.owner.run(|| {
        spawn(async move {
            if let Ok(url) = rx.await {
                if c.connect_intent.get() != intent {
                    return;
                }
                c.cloud.view.update(|v| {
                    if let Some(v) = v {
                        v.stage = "browser".into()
                    }
                });
                let launched = nsh_core::element::open_url(url).await;
                if c.connect_intent.get() != intent {
                    return;
                }
                if !launched {
                    failure(c, "Could not open the system browser.".into());
                    return;
                }
            }
            let result = task.await;
            if c.connect_intent.get() != intent {
                return;
            }
            c.cloud.task.replace(None);
            match result {
                Ok(Ok(Next::Review(plan))) => review(c, plan, intent),
                Ok(Ok(Next::Choose(discovery))) => {
                    let mut state = present(&discovery.plan, "choose", intent as u32);
                    state.truncated = discovery.truncated;
                    state.targets = discovery
                        .targets
                        .iter()
                        .map(|t| CloudTargetView {
                            name: t.name.clone(),
                            region: t.region.clone(),
                            group: t.group.clone(),
                            identifier: t.id.clone(),
                        })
                        .collect();
                    c.cloud.targets.replace(discovery.targets);
                    c.cloud.plan.replace(Some(discovery.plan));
                    c.cloud.view.set(Some(state));
                }
                Ok(Ok(Next::Ready(saved, auth, binding))) => {
                    accept(c, saved, *auth, binding.as_deref())
                }
                Ok(Err(error)) => failure(c, error.message),
                Err(_) => failure(c, "The connection was interrupted. Try again.".into()),
            }
        })
    });
}
fn review(c: State, plan: Plan, intent: u64) {
    let stage = if plan.target().is_some() {
        "credentials"
    } else {
        "review"
    };
    let state = present(&plan, stage, intent as u32);
    c.cloud.plan.replace(Some(plan));
    c.cloud.view.set(Some(state));
}
fn accept(
    c: State,
    saved: Saved,
    auth: AuthenticatedConnection,
    binding: Option<&kithscope_kube::auth::ApprovalBinding>,
) {
    let path = saved.key();
    let (prior, full) = c.connections.with_untracked(|s| {
        (
            s.entries.iter().find(|e| e.path == path).cloned(),
            s.entries.len() >= conn::MAX_ENTRIES,
        )
    });
    if prior.is_none() && full {
        failure(c, "Remove a saved connection before adding another.".into());
        return;
    }
    if let Some(previous) = prior.as_ref().and_then(|e| e.cloud.as_ref())
        && (previous.pin != saved.pin
            || previous.server != saved.server
            || previous.certificate_name != saved.certificate_name)
    {
        failure(c,"The endpoint or certificate identity changed. Remove the saved connection before replacing it.".into());
        return;
    }
    let mut entry = prior.unwrap_or_else(|| Entry {
        path,
        context: saved.target.name.clone(),
        name: saved.target.name.chars().take(120).collect(),
        flavour: saved.profile.provider.code().into(),
        ..Default::default()
    });
    if let Some(binding) = binding.cloned() {
        c.owner.run(|| {
            spawn(async move {
                let result =
                    conn::background(move || crate::exec_approvals::remember_cloud(&binding)).await;
                if let Err(error) = result.and_then(|r| r) {
                    c.connection_message.set(error);
                }
            })
        });
    }
    entry.cloud = Some(saved);
    ui::store(c, entry.clone());
    c.cloud.cancel();
    conn::connect_cloud(c, entry, auth);
}
pub(crate) fn reconnect(c: State, saved: Saved) {
    c.connections_open.set(true);
    c.settings_open.set(false);
    begin(c, Step::Reconnect(saved));
}

pub(crate) fn run(c: State, cmd: &ConnectionsCommand) {
    if cmd.action == "cloudReview" {
        let profile = serde_json::from_str::<Profile>(&cmd.path);
        if let Ok(p) = profile
            && cmd.path.len() <= 4096
        {
            begin(c, Step::Inspect(p, cmd.name.trim().to_owned()));
        } else {
            conn::cancel_connect(c);
            failure(c, "Check the selected cloud settings.".into());
        }
        return;
    }
    let Some(view) = c.cloud.view.get_untracked() else {
        return;
    };
    if cmd.action == "cloudCancel" {
        conn::cancel_connect(c);
        return;
    }
    if cmd.id != view.revision || cmd.id != c.connect_intent.get() as u32 {
        return;
    }
    let Some(plan) = c.cloud.plan.get() else {
        return;
    };
    match (&*cmd.action, &*view.stage) {
        ("cloudDiscover", "review") => begin(c, Step::Discover(plan)),
        ("cloudConnect", "credentials") => begin(c, Step::Connect(plan, cmd.flag)),
        ("cloudSelect", "choose") => {
            let Some(t) = cmd
                .name
                .parse::<usize>()
                .ok()
                .and_then(|i| c.cloud.targets.get().get(i).cloned())
            else {
                return;
            };
            if let Ok(plan) = plan.select(t) {
                let intent = conn::cancel_connect(c);
                review(c, plan, intent);
            }
        }
        _ => (),
    }
}
