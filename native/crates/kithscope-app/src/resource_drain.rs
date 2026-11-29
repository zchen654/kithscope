//! Reviewed Node drain inside the shared operation dialog: the chosen options,
//! the reviewed plan, and one running session's per-Pod progress.
use kithscope_kube::{
    dynamic::ResourceTarget,
    operations::{DrainEvent, DrainOptions, DrainPlan},
};
use nsh_core::prelude::*;
use std::sync::Arc;

/// Rows each dialog list shows; the rest are counted.
const SHOWN: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub skip_daemonsets: bool,
    pub evict_unmanaged: bool,
    pub delete_empty_dir: bool,
}
impl Default for Options {
    /// Like `kubectl drain --ignore-daemonsets`.
    fn default() -> Self {
        Self {
            skip_daemonsets: true,
            evict_unmanaged: false,
            delete_empty_dir: false,
        }
    }
}
impl Options {
    pub fn toggle(&mut self, name: &str) {
        match name {
            "daemonsets" => self.skip_daemonsets = !self.skip_daemonsets,
            "unmanaged" => self.evict_unmanaged = !self.evict_unmanaged,
            "emptydir" => self.delete_empty_dir = !self.delete_empty_dir,
            _ => {}
        }
    }
    pub fn kube(self) -> DrainOptions {
        DrainOptions {
            ignore_daemonsets: self.skip_daemonsets,
            allow_unmanaged: self.evict_unmanaged,
            allow_empty_dir: self.delete_empty_dir,
            grace_seconds: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PodState {
    Waiting,
    Evicting,
    Evicted,
    Terminated,
    Blocked,
    Unknown,
    NotEvicted,
}
impl PodState {
    fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting",
            Self::Evicting => "Evicting",
            Self::Evicted => "Evicted",
            Self::Terminated => "Terminated",
            Self::Blocked => "Blocked by a disruption budget",
            Self::Unknown => "Unknown",
            Self::NotEvicted => "Not evicted",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PodLine {
    uid: String,
    name: String,
    state: PodState,
}

/// Aborts the session's task, and with it the drain, when the dialog lets go.
pub(crate) struct SessionGuard(pub tokio::task::AbortHandle);
impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Default)]
pub(crate) struct Drain {
    pub options: Options,
    /// The reviewed plan; only it is ever started.
    pub plan: Option<Arc<DrainPlan>>,
    already_cordoned: bool,
    cordon_accepted: bool,
    evictions: Arc<Vec<PodLine>>,
    skips: Arc<Vec<(String, String)>>,
    pub blockers: Arc<Vec<String>>,
    needs_review: Arc<Vec<String>>,
    /// Empty while not finished; "Drained" or "Stopped".
    pub outcome: &'static str,
    /// The running session; events from any other id are ignored.
    pub session: u64,
    /// The app's connection epoch when the session started.
    pub epoch: u64,
    running: Option<Arc<SessionGuard>>,
}
impl PartialEq for Drain {
    fn eq(&self, other: &Self) -> bool {
        (
            self.options,
            self.plan.is_some(),
            self.already_cordoned,
            self.cordon_accepted,
            &self.evictions,
            &self.skips,
            &self.blockers,
            &self.needs_review,
            self.outcome,
            self.session,
            self.epoch,
            self.running.is_some(),
        ) == (
            other.options,
            other.plan.is_some(),
            other.already_cordoned,
            other.cordon_accepted,
            &other.evictions,
            &other.skips,
            &other.blockers,
            &other.needs_review,
            other.outcome,
            other.session,
            other.epoch,
            other.running.is_some(),
        )
    }
}

fn label(target: &ResourceTarget) -> String {
    format!(
        "{}/{}",
        target.namespace.as_deref().unwrap_or_default(),
        target.name
    )
}

impl Drain {
    pub fn reviewed(&mut self, plan: DrainPlan, cordoned: bool) {
        self.already_cordoned = cordoned;
        self.evictions = Arc::new(
            plan.pods
                .iter()
                .filter(|pod| !pod.skip)
                .map(|pod| PodLine {
                    uid: pod.target.uid.clone(),
                    name: label(&pod.target),
                    state: PodState::Waiting,
                })
                .collect(),
        );
        self.skips = Arc::new(
            plan.pods
                .iter()
                .filter(|pod| pod.skip)
                .map(|pod| {
                    let reason = match pod.reason.as_deref() {
                        Some("DaemonSet Pod is skipped") => "DaemonSet",
                        Some("Static mirror Pod is skipped") => "Static Pod",
                        Some(other) => other,
                        None => "",
                    };
                    (label(&pod.target), reason.to_owned())
                })
                .collect(),
        );
        self.blockers = Arc::new(plan.blockers.clone());
        self.plan = Some(Arc::new(plan));
    }
    pub fn clear_review(&mut self) {
        *self = Self {
            options: self.options,
            session: self.session,
            ..Default::default()
        };
    }
    pub fn start(&mut self, session: u64, epoch: u64, guard: Arc<SessionGuard>) {
        self.session = session;
        self.epoch = epoch;
        self.running = Some(guard);
        self.plan = None;
    }
    fn set(&mut self, uid: &str, state: PodState) {
        if let Some(line) = Arc::make_mut(&mut self.evictions)
            .iter_mut()
            .find(|line| line.uid == uid)
        {
            line.state = state;
        }
    }
    /// The drain evicts in plan order: the next waiting Pod is in flight.
    fn advance(&mut self) {
        if let Some(line) = Arc::make_mut(&mut self.evictions)
            .iter_mut()
            .find(|line| line.state == PodState::Waiting)
        {
            line.state = PodState::Evicting;
        }
    }
    /// Applies one session event; an error's reason is returned to show.
    pub fn apply(&mut self, event: DrainEvent) -> Option<String> {
        match event {
            DrainEvent::CordonAccepted => {
                self.cordon_accepted = true;
                self.advance();
            }
            DrainEvent::EvictionAccepted(target) => self.set(&target.uid, PodState::Evicted),
            DrainEvent::Skipped(_) => {}
            DrainEvent::PolicyBlocked(target) => self.set(&target.uid, PodState::Blocked),
            DrainEvent::Unknown(target) => self.set(&target.uid, PodState::Unknown),
            DrainEvent::PodTerminated(target) => {
                self.set(&target.uid, PodState::Terminated);
                self.advance();
            }
            DrainEvent::NeedsReview(targets) => {
                self.needs_review = Arc::new(targets.iter().take(1000).map(label).collect());
            }
            DrainEvent::Finished => {
                self.outcome = "Drained";
                self.running = None;
            }
            DrainEvent::Error(error) => {
                // The core reports a definite failure; an ambiguous eviction
                // arrived as Unknown before it.
                self.finish(false);
                return Some(error.to_string());
            }
        }
        None
    }
    /// Ends the session. A stopped request in flight may have reached the server.
    pub fn finish(&mut self, in_flight_unknown: bool) {
        for line in Arc::make_mut(&mut self.evictions).iter_mut() {
            line.state = match line.state {
                PodState::Evicting if in_flight_unknown => PodState::Unknown,
                PodState::Evicting | PodState::Waiting => PodState::NotEvicted,
                state => state,
            };
        }
        self.outcome = "Stopped";
        self.running = None;
    }
    pub fn view(&self, stage: &str) -> DrainView {
        let progress = !matches!(stage, "input" | "review");
        let total = self.evictions.len();
        // Keep the Pods in flight visible in a long drain.
        let focus = self
            .evictions
            .iter()
            .position(|l| matches!(l.state, PodState::Evicting | PodState::Waiting))
            .unwrap_or(0);
        let start = focus.saturating_sub(5).min(total.saturating_sub(SHOWN));
        let evicted = self
            .evictions
            .iter()
            .filter(|l| matches!(l.state, PodState::Evicted | PodState::Terminated))
            .count();
        let terminated = self
            .evictions
            .iter()
            .filter(|l| l.state == PodState::Terminated)
            .count();
        let more = |n: usize| n.saturating_sub(SHOWN) as u32;
        DrainView {
            skip_daemonsets: self.options.skip_daemonsets,
            evict_unmanaged: self.options.evict_unmanaged,
            delete_empty_dir: self.options.delete_empty_dir,
            cordon: if self.cordon_accepted {
                "Cordoned"
            } else if self.already_cordoned {
                "Already cordoned"
            } else {
                "Cordons the Node"
            }
            .into(),
            evict_count: total as u32,
            evictions: self
                .evictions
                .iter()
                .skip(if progress { start } else { 0 })
                .take(SHOWN)
                .map(|l| DrainRow {
                    key: l.uid.clone(),
                    name: l.name.clone(),
                    detail: if progress {
                        l.state.label().into()
                    } else {
                        String::new()
                    },
                })
                .collect(),
            more_evictions: more(total),
            skip_count: self.skips.len() as u32,
            skips: self
                .skips
                .iter()
                .take(SHOWN)
                .map(|(name, reason)| DrainRow {
                    key: name.clone(),
                    name: name.clone(),
                    detail: reason.clone(),
                })
                .collect(),
            more_skips: more(self.skips.len()),
            blockers: self.blockers.iter().take(SHOWN).cloned().collect(),
            more_blockers: more(self.blockers.len()),
            progress: if progress {
                format!("Evicted {evicted} of {total} · {terminated} terminated")
            } else {
                String::new()
            },
            outcome: self.outcome.into(),
            needs_review: self.needs_review.iter().take(SHOWN).cloned().collect(),
            more_needs_review: more(self.needs_review.len()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct DrainView {
    pub skip_daemonsets: bool,
    pub evict_unmanaged: bool,
    pub delete_empty_dir: bool,
    /// "Cordons the Node", "Already cordoned", then "Cordoned" once accepted.
    pub cordon: String,
    pub evict_count: u32,
    /// At most 50: the reviewed evictions, then their progress.
    pub evictions: Vec<DrainRow>,
    pub more_evictions: u32,
    pub skip_count: u32,
    pub skips: Vec<DrainRow>,
    pub more_skips: u32,
    pub blockers: Vec<String>,
    pub more_blockers: u32,
    /// "Evicted 3 of 7 · 2 terminated" once running.
    pub progress: String,
    /// "Drained" or "Stopped" once finished.
    pub outcome: String,
    /// Pods found after review; a new review is needed for them.
    pub needs_review: Vec<String>,
    pub more_needs_review: u32,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct DrainRow {
    pub key: String,
    /// namespace/name
    pub name: String,
    /// The Pod's progress, or why it is skipped.
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use kithscope_kube::dynamic::ResourceType;

    fn pod(name: &str) -> ResourceTarget {
        ResourceTarget {
            stamp: kithscope_kube::Stamp {
                connection: "test".into(),
                epoch: 1,
                generation: 1,
            },
            resource: ResourceType {
                version: "v1".into(),
                plural: "pods".into(),
                kind: "Pod".into(),
                namespaced: true,
                ..Default::default()
            },
            namespace: Some("test".into()),
            name: name.into(),
            uid: format!("{name}-uid"),
        }
    }
    fn running(names: &[&str]) -> Drain {
        let mut drain = Drain {
            evictions: Arc::new(
                names
                    .iter()
                    .map(|n| PodLine {
                        uid: format!("{n}-uid"),
                        name: format!("test/{n}"),
                        state: PodState::Waiting,
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        drain.session = 1;
        drain
    }
    fn details(drain: &Drain) -> Vec<String> {
        drain
            .view("draining")
            .evictions
            .into_iter()
            .map(|r| r.detail)
            .collect()
    }

    #[test]
    fn progress_follows_the_sequential_drain_and_counts_in_place() {
        let mut drain = running(&["a", "b", "c"]);
        assert_eq!(
            drain.view("draining").progress,
            "Evicted 0 of 3 · 0 terminated"
        );
        drain.apply(DrainEvent::CordonAccepted);
        assert_eq!(details(&drain), ["Evicting", "Waiting", "Waiting"]);
        drain.apply(DrainEvent::EvictionAccepted(pod("a")));
        drain.apply(DrainEvent::PodTerminated(pod("a")));
        drain.apply(DrainEvent::EvictionAccepted(pod("b")));
        assert_eq!(details(&drain), ["Terminated", "Evicted", "Waiting"]);
        assert_eq!(
            drain.view("draining").progress,
            "Evicted 2 of 3 · 1 terminated"
        );
        assert_eq!(drain.view("draining").cordon, "Cordoned");
        // A Stop with nothing in flight leaves the evicted Pod as it is.
        drain.finish(true);
        assert_eq!(details(&drain), ["Terminated", "Evicted", "Not evicted"]);
        assert_eq!(drain.outcome, "Stopped");
    }

    #[test]
    fn a_stop_mid_request_is_unknown_and_an_error_is_not_evicted() {
        let mut stopped = running(&["a", "b"]);
        stopped.apply(DrainEvent::CordonAccepted);
        stopped.finish(true);
        assert_eq!(details(&stopped), ["Unknown", "Not evicted"]);
        let mut failed = running(&["a", "b"]);
        failed.apply(DrainEvent::CordonAccepted);
        failed.apply(DrainEvent::PolicyBlocked(pod("a")));
        let reason = failed.apply(DrainEvent::Error(kithscope_kube::Error {
            kind: kithscope_kube::ErrorKind::RateLimited,
            message: "blocked".into(),
            retry_after: None,
        }));
        assert!(reason.is_some_and(|r| r.contains("blocked")));
        assert_eq!(
            details(&failed),
            ["Blocked by a disruption budget", "Not evicted"]
        );
        assert_eq!(failed.outcome, "Stopped");
    }

    #[test]
    fn long_drains_show_fifty_rows_around_the_pod_in_flight() {
        let names: Vec<String> = (0..120).map(|i| format!("p{i:03}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut drain = running(&refs);
        let review = drain.view("review");
        assert_eq!(review.evictions.len(), 50);
        assert_eq!(review.more_evictions, 70);
        assert_eq!(review.evictions[0].detail, "");
        drain.apply(DrainEvent::CordonAccepted);
        for name in &refs[..60] {
            drain.apply(DrainEvent::EvictionAccepted(pod(name)));
            drain.apply(DrainEvent::PodTerminated(pod(name)));
        }
        let view = drain.view("draining");
        assert_eq!(view.evictions.len(), 50);
        assert_eq!(view.evictions[0].name, "test/p055");
        assert_eq!(view.evictions[5].detail, "Evicting");
        let mut options = Options::default();
        options.toggle("unmanaged");
        assert!(options.kube().ignore_daemonsets && options.kube().allow_unmanaged);
        assert!(!options.kube().allow_empty_dir);
    }
}
