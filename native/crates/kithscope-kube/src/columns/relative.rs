//! Relative times as every list reads them (`45s`, `5m`, `3h`, `12d`), and
//! when a shown one next reads differently.
//!
//! A list formats its page against one instant ([`at`]) and learns when to
//! format it again ([`due`]); it re-formats from the objects it already holds,
//! so ticking never asks the API server again.
use std::cell::Cell;

/// Running durations can display seconds for an hour.
const DURATION_STEP: i64 = 5;
/// Minute-level and longer values re-read at most this often.
pub(crate) const MINUTES_STEP: i64 = 30;

/// `45s`, `5m`, `3h`, `12d`: the one rule for Age and every "ago". Negative
/// spans (clock skew) read as `0s`.
pub fn age(seconds: i64) -> String {
    let s = seconds.max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86400)
    }
}

/// During the first minute each second has its own label. For older ages,
/// coalesce nearby unit changes so long-lived lists keep their quiet cadence.
pub fn due(then: i64, now: i64) -> i64 {
    let s = now.saturating_sub(then);
    if s < 60 {
        return now.max(then).saturating_add(1);
    }
    let unit = if s < 3600 {
        60
    } else if s < 86400 {
        3600
    } else {
        86400
    };
    changes(s, unit, now)
}

/// When a running duration's text (`2m 3s`, `1h 5m`, `2d 3h`) should be read
/// again, as [`due`] does for an age.
pub(crate) fn duration_due(seconds: i64, now: i64) -> i64 {
    let s = seconds.max(0);
    let unit = if s < 3600 {
        1
    } else if s < 86400 {
        60
    } else {
        3600
    };
    changes(s, unit, now)
}

fn changes(seconds: i64, unit: i64, now: i64) -> i64 {
    let next = now.saturating_add(unit - seconds % unit);
    let step = if unit == 1 {
        DURATION_STEP
    } else {
        MINUTES_STEP
    };
    next.max(now.saturating_add(step))
}

thread_local! {
    /// The instant cells are formatted at inside [`at`], and the earliest due.
    static SCOPE: Cell<Option<(i64, Option<i64>)>> = const { Cell::new(None) };
}

/// Runs `f` with every relative cell formatted at `now`, and returns beside
/// its result when the first of those texts should be read again.
pub fn at<T>(now: i64, f: impl FnOnce() -> T) -> (T, Option<i64>) {
    struct Restore(Option<(i64, Option<i64>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPE.with(|s| s.set(self.0));
        }
    }
    let outer = Restore(SCOPE.with(|s| s.replace(Some((now, None)))));
    let value = f();
    let due = SCOPE.with(|s| s.get()).and_then(|(_, due)| due);
    drop(outer);
    (value, due)
}

/// The instant relative cells read against: [`at`]'s inside it, else now.
pub(crate) fn now() -> i64 {
    SCOPE
        .with(|s| s.get())
        .map_or_else(|| chrono::Utc::now().timestamp(), |(now, _)| now)
}

/// Notes that a text just formatted should be read again at `due`.
pub(crate) fn note(due: i64) {
    SCOPE.with(|s| {
        if let Some((now, earliest)) = s.get() {
            s.set(Some((now, Some(earliest.map_or(due, |e| e.min(due))))));
        }
    });
}

/// `age` since `then`, noting when it changes.
pub(crate) fn since(then: i64) -> String {
    since_at(then, now())
}
/// `age` from `then` to `now`, noting when it changes.
pub(crate) fn since_at(then: i64, now: i64) -> String {
    note(due(then, now));
    age(now.saturating_sub(then))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_rule_reads_seconds_minutes_hours_and_days() {
        assert_eq!(age(-5), "0s", "clock skew never reads negative");
        assert_eq!(age(59), "59s");
        assert_eq!(age(60), "1m");
        assert_eq!(age(3599), "59m");
        assert_eq!(age(3600), "1h");
        assert_eq!(age(3 * 86400 + 5), "3d");
    }

    #[test]
    fn due_waits_for_the_text_to_change_but_not_less_than_a_step() {
        for elapsed in 0..60 {
            let now = 1_000 + elapsed;
            assert_eq!(due(1_000, now), now + 1);
            assert_ne!(since_at(1_000, now), since_at(1_000, now + 1));
        }
        // 4m 50s: "5m" in 10 s, but minutes re-read at most every 30 s.
        assert_eq!(due(1_000 - 290, 1_000), 1_030);
        // 4m 10s: "5m" in 50 s.
        assert_eq!(due(1_000 - 250, 1_000), 1_050);
        // 2h 0m 10s: "3h" in 59m 50s.
        assert_eq!(due(10_000 - 7_210, 10_000), 10_000 + 3_590);
        // A future time (skew) reads 0s until one second after creation.
        assert_eq!(due(1_100, 1_000), 1_101);
        assert_eq!(duration_due(125, 1_000), 1_005);
        assert_eq!(duration_due(3_600 + 30, 1_000), 1_030);
    }

    #[test]
    fn at_formats_against_its_instant_and_reports_the_earliest_due() {
        let ((a, b), due) = at(1_000, || (since(1_000 - 59), since(1_000 - 250)));
        assert_eq!((a.as_str(), b.as_str()), ("59s", "4m"));
        assert_eq!(due, Some(1_001));
        // Nested scopes restore the outer one.
        let (outer, due) = at(2_000, || {
            let (_, inner) = at(5_000, || since(5_000 - 7_200));
            assert_eq!(inner, Some(5_000 + 3_600));
            since(2_000 - 250)
        });
        assert_eq!((outer.as_str(), due), ("4m", Some(2_050)));
        let (_, none) = at(3_000, || ());
        assert_eq!(none, None, "nothing relative, nothing due");
    }
}
