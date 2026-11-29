//! Supporting-surface motion and one scope-change acknowledgement.
use crate::appearance;
use nsh_core::prelude::*;
use std::time::Duration;

#[derive(Clone, Copy)]
pub(crate) struct SurfaceMotion {
    pub present: Signal<bool>,
    pub open: Memo<bool>,
    pub opacity: AnimatedValue,
    pub offset: AnimatedValue,
}
impl SurfaceMotion {
    pub fn new(
        open: impl Fn() -> bool + Copy + 'static,
        settings: Signal<appearance::Settings>,
        enter_ms: f32,
        distance: f32,
    ) -> Self {
        let open = computed(open);
        let reduced = computed(move || reduce_motion() || settings.get().reduce_motion);
        let present = signal(false);
        let opacity = animated_value(0.);
        let offset = animated_value(distance);
        let generation = stored(0u64);
        let closing = stored(None::<Spawned<()>>);
        effect(move || {
            let visible = open.get();
            let reduced = reduced.get();
            let serial = generation.with(|g| {
                *g += 1;
                *g
            });
            if let Some(task) = closing.replace(None) {
                task.cancel();
            }
            if reduced {
                opacity.set(if visible { 1. } else { 0. });
                offset.set(if visible { 0. } else { distance });
                present.set(visible);
            } else if visible {
                if !present.get_untracked() {
                    opacity.set(0.);
                    offset.set(distance);
                }
                present.set(true);
                opacity.timing(1., enter_ms, Easing::EaseOut);
                // The surface settles on a lightly underdamped
                // spring (a few points of overshoot), not a fixed curve.
                offset.spring(0., crate::presentation::motion::surface_spring());
            } else if present.get_untracked() {
                let exit = crate::presentation::motion::EXIT_MS;
                opacity.timing(0., exit, Easing::EaseIn);
                offset.timing(distance, exit, Easing::EaseIn);
                let task = set_timeout(Duration::from_millis(exit as u64), move || {
                    if generation.get() == serial {
                        closing.replace(None);
                        present.set(false);
                    }
                });
                closing.replace(Some(task));
            }
        });
        Self {
            present,
            open,
            opacity,
            offset,
        }
    }
}

/// Which rows just changed status. Only a status transition of a
/// UID already observed counts; first sight, re-sorting, paging and unchanged
/// watch ticks never do. Bounded: the memory forgets everything past `LIMIT`.
#[derive(Default)]
pub(crate) struct StatusTransitions {
    last: std::collections::HashMap<String, String>,
}
impl StatusTransitions {
    const LIMIT: usize = 4096;
    pub fn observe<'a>(
        &mut self,
        rows: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<String> {
        let mut changed = Vec::new();
        for (uid, status) in rows {
            match self.last.get(uid) {
                Some(previous) if previous != status => {
                    changed.push(uid.to_owned());
                    self.last.insert(uid.to_owned(), status.to_owned());
                }
                Some(_) => {}
                None => {
                    if self.last.len() >= Self::LIMIT {
                        self.last.clear();
                    }
                    self.last.insert(uid.to_owned(), status.to_owned());
                }
            }
        }
        changed
    }
    /// A new scope or connection epoch starts from nothing observed.
    pub fn reset(&mut self) {
        self.last.clear();
    }
}

#[cfg(test)]
mod transition_tests {
    use super::StatusTransitions;

    #[test]
    fn only_a_real_status_transition_of_a_known_uid_highlights() {
        let mut t = StatusTransitions::default();
        // First sight never highlights.
        assert!(t.observe([("a", "Running"), ("b", "Pending")]).is_empty());
        // An unchanged watch tick, re-sorting and paging never highlight.
        assert!(t.observe([("b", "Pending"), ("a", "Running")]).is_empty());
        assert!(t.observe([("a", "Running")]).is_empty());
        // A row that only enters the page for the first time does not either.
        assert!(t.observe([("c", "CrashLoopBackOff")]).is_empty());
        // A real transition of a known UID highlights once.
        assert_eq!(
            t.observe([("a", "CrashLoopBackOff"), ("b", "Pending")]),
            ["a"]
        );
        assert!(t.observe([("a", "CrashLoopBackOff")]).is_empty());
        // A reset scope starts again from nothing observed.
        t.reset();
        assert!(t.observe([("a", "Running")]).is_empty());
    }
}
