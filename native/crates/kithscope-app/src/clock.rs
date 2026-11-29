//! The instant shown relative times ("5m", "3h ago") read against.
//!
//! Lists format Age and every "ago" once per snapshot; [`Clock::follow`] lets a
//! shown list re-format them from the objects it already holds when the first
//! of them next reads differently (`kithscope_kube::columns::relative::due`), so
//! they advance without another API request. Only shown lists follow it.
use nsh_core::prelude::*;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Never wait longer than this before checking again: monotonic timers can
/// stall across system sleep.
const LONGEST_WAIT: u64 = 60;

#[derive(Clone, Copy)]
pub struct Clock {
    now: Signal<u64>,
    /// Seconds tests move the clock ahead by; zero otherwise.
    offset: Stored<u64>,
}

impl Clock {
    pub fn new() -> Self {
        Self {
            now: signal(crate::worker::now()),
            offset: stored(0),
        }
    }
    /// The instant shown relative times read against (tracked: a reader
    /// re-formats when the clock ticks).
    pub fn now(self) -> u64 {
        self.now.get()
    }
    /// The current instant, untracked.
    pub fn current(self) -> u64 {
        self.wall_time().as_secs()
    }
    fn wall_time(self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .saturating_add(Duration::from_secs(
                self.offset.try_with(|o| *o).unwrap_or(0),
            ))
    }
    /// Moves the shown instant to the current one.
    pub fn tick(self) {
        let now = self.current();
        if self.now.try_get().is_some_and(|shown| shown != now) {
            self.now.set(now);
        }
    }
    /// Ticks when the instant `due` returns arrives (Unix seconds), for as
    /// long as the caller's owner lives; `None` (nothing relative shown, or
    /// the list is hidden) waits for the next answer.
    pub fn follow(self, due: impl Fn() -> Option<u64> + 'static) {
        let due = computed(due);
        // One waiting task: a new due replaces it.
        let waiting = stored(None::<Spawned<()>>);
        effect(move || {
            let next = due.get();
            if let Some(task) = waiting.with(Option::take) {
                task.cancel();
            }
            let Some(next) = next else { return };
            let task = spawn(async move {
                loop {
                    let remaining = Duration::from_secs(next).saturating_sub(self.wall_time());
                    let wait = if remaining.is_zero() {
                        self.tick();
                        // The re-formatted values bring the next due; if
                        // they do not (a newer list won), try again soon.
                        Duration::from_secs(1)
                    } else {
                        remaining.min(Duration::from_secs(LONGEST_WAIT))
                    };
                    timer(wait).await;
                }
            });
            waiting.replace(Some(task));
        });
    }
    /// Moves the clock `seconds` ahead and ticks, as time passing would.
    #[cfg(test)]
    pub fn advance(self, seconds: u64) {
        self.offset.with(|o| *o += seconds);
        self.now.set(self.current());
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// The earliest of several dues.
pub fn earliest(dues: impl IntoIterator<Item = Option<u64>>) -> Option<u64> {
    dues.into_iter().flatten().min()
}

/// When `age(now - then)` next reads differently, as list cells do.
pub fn due(then: u64, now: u64) -> u64 {
    kithscope_kube::columns::relative::due(then as i64, now as i64).max(0) as u64
}
