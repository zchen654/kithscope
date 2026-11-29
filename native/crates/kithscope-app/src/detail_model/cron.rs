//! Schedule estimates only. No controller timezone or execution guarantee is inferred.
//! Croner's parser is reused, but candidate instants follow Kubernetes/robfig's
//! gap-skip and repeated-hour behavior rather than Croner's Vixie DST policy.
use croner::{
    Cron, Weekday,
    parser::{CronParser, Seconds, Year},
};
use jiff::{Timestamp, Zoned, tz::TimeZone};
use serde_json::Value;

fn parsed(schedule: &str) -> Option<Cron> {
    if schedule.len() > 256 {
        return None;
    }
    let expanded = match schedule {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        "@yearly" | "@annually" => "0 0 1 1 *",
        _ => schedule,
    };
    let fields: Vec<_> = expanded.split_whitespace().collect();
    if fields.len() != 5 {
        return None;
    }
    // robfig retains its wildcard bit for * and */1, but clears it for */n
    // when n > 1. That bit chooses AND versus OR for the two day components.
    let and = [fields[2], fields[4]].iter().any(|field| {
        field.split(',').any(|part| {
            let mut pieces = part.split('/');
            matches!(pieces.next(), Some("*" | "?"))
                && pieces.next().map_or(Some(1), |n| n.parse::<u32>().ok()) == Some(1)
        })
    });
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .dom_and_dow(and)
        .sloppy_ranges(true)
        .build()
        .parse(&expanded.replace('?', "*"))
        .ok()
}

/// How a schedule runs in words: the list's short exact form ("Every 5 min",
/// "Mon–Fri 09:00"), else Croner's description; None when neither reads it.
pub(super) fn description(schedule: &str) -> Option<String> {
    kithscope_kube::columns::workloads::schedule_text(schedule)
        .or_else(|| parsed(schedule).map(|cron| cron.describe()))
        .map(|s| super::text(&s))
}

/// Five-year bound matches robfig. Filtering dates before building zoned times
/// avoids scanning millions of minutes for sparse or impossible schedules.
fn next(cron: &Cron, start: Timestamp, zone: &TimeZone) -> Option<Zoned> {
    let current = start.to_zoned(zone.clone());
    let last_year = Timestamp::from_second(start.as_second().checked_add(1)?)
        .ok()?
        .to_zoned(zone.clone())
        .year()
        .checked_add(5)?;
    let mut day = current.date();
    let hours: Vec<_> = (0..24)
        .filter(|h| cron.pattern.hour_match(*h).unwrap_or(false))
        .collect();
    let minutes: Vec<_> = (0..60)
        .filter(|m| cron.pattern.minute_match(*m).unwrap_or(false))
        .collect();
    for _ in 0..=366 * 6 {
        if day.year() > last_year {
            return None;
        }
        let weekday = Weekday::from_days_from_sunday(day.weekday().to_sunday_zero_offset() as u32);
        if cron.pattern.month_match(day.month() as u32).ok()?
            && cron
                .pattern
                .day_match(
                    day.year() as i32,
                    day.month() as u32,
                    day.day() as u32,
                    weekday,
                )
                .ok()?
        {
            let mut best: Option<Zoned> = None;
            for &hour in &hours {
                for &minute in &minutes {
                    let civil = day.at(hour as i8, minute as i8, 0, 0);
                    for candidate in [
                        zone.to_ambiguous_zoned(civil).earlier(),
                        zone.to_ambiguous_zoned(civil).later(),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        // Gap resolutions change the civil time: that occurrence does not exist.
                        // A fold has two valid instants. Compare both in real time before choosing.
                        if candidate.datetime() == civil
                            && candidate.timestamp() > start
                            && best
                                .as_ref()
                                .is_none_or(|best| candidate.timestamp() < best.timestamp())
                        {
                            best = Some(candidate);
                        }
                    }
                }
            }
            if best.is_some() {
                return best;
            }
        }
        day = day.tomorrow().ok()?;
    }
    None
}

/// The next run in the CronJob's own time zone, `2026-11-17 09:00 +08:00`.
/// None when it cannot be known exactly: suspended, no explicit time zone (the
/// controller's own is not reported), an `@every` interval (relative to the
/// controller's history), or no run within five years.
pub(super) fn estimate(object: &Value, now: u64) -> Option<String> {
    if object.pointer("/spec/suspend").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let zone_name = object
        .pointer("/spec/timeZone")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let zone = TimeZone::get(zone_name).ok()?;
    let schedule = object.pointer("/spec/schedule").and_then(Value::as_str)?;
    if schedule.starts_with("@every ") {
        return None;
    }
    let cron = parsed(schedule)?;
    let start = i64::try_from(now)
        .ok()
        .and_then(|n| Timestamp::from_second(n).ok())?;
    let next = next(&cron, start, &zone)?;
    Some(next.strftime("%Y-%m-%d %H:%M %:z").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn occurrence(pattern: &str, now: &str, zone: &str) -> Timestamp {
        next(
            &parsed(pattern).unwrap(),
            now.parse().unwrap(),
            &TimeZone::get(zone).unwrap(),
        )
        .unwrap()
        .timestamp()
    }
    #[test]
    fn uses_explicit_timezone_and_does_not_guess_an_inherited_zone() {
        assert_eq!(
            occurrence("0 9 * * *", "2026-11-13T00:00:00Z", "Asia/Singapore"),
            "2026-11-13T01:00:00Z".parse::<Timestamp>().unwrap()
        );
        assert_eq!(estimate(&json!({"spec":{"schedule":"0 9 * * *"}}), 0), None);
        assert_eq!(
            estimate(
                &json!({"spec":{"schedule":"0 9 * * *","suspend":true,"timeZone":"Etc/UTC"}}),
                0
            ),
            None
        );
        let now = "2026-11-13T00:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second() as u64;
        assert_eq!(
            estimate(
                &json!({"spec":{"schedule":"0 9 * * *","timeZone":"Asia/Singapore"}}),
                now
            )
            .as_deref(),
            Some("2026-11-13 09:00 +08:00")
        );
        assert_eq!(
            estimate(
                &json!({"spec":{"schedule":"@every 1h","timeZone":"Etc/UTC"}}),
                now
            ),
            None
        );
    }
    #[test]
    fn descriptions_prefer_the_short_exact_form() {
        assert_eq!(description("*/5 * * * *").as_deref(), Some("Every 5 min"));
        assert!(
            description("0 0 */2 * MON").is_some_and(|d| !d.is_empty() && d != "0 0 */2 * MON")
        );
        assert_eq!(description("not a schedule"), None);
    }
    #[test]
    fn skips_nonexistent_times_and_keeps_both_repeated_instants() {
        assert_eq!(
            occurrence("30 2 * * *", "2026-03-08T06:00:00Z", "America/New_York"),
            "2026-03-09T06:30:00Z".parse::<Timestamp>().unwrap()
        );
        assert_eq!(
            occurrence("30 1 * * *", "2026-11-01T05:30:00Z", "America/New_York"),
            "2026-11-01T06:30:00Z".parse::<Timestamp>().unwrap()
        );
        assert_eq!(
            occurrence("* * * * *", "2026-11-01T05:45:00Z", "America/New_York"),
            "2026-11-01T05:46:00Z".parse::<Timestamp>().unwrap()
        );
    }
    #[test]
    fn day_steps_follow_robfig_star_bit_semantics_and_search_is_bounded() {
        assert_eq!(
            occurrence("0 0 */2 * MON", "2026-11-01T00:00:00Z", "Etc/UTC"),
            "2026-11-02T00:00:00Z".parse::<Timestamp>().unwrap()
        );
        assert_eq!(
            occurrence("0 0 */1 * MON", "2026-11-02T00:00:00Z", "Etc/UTC"),
            "2026-11-09T00:00:00Z".parse::<Timestamp>().unwrap()
        );
        assert!(
            next(
                &parsed("0 0 31 2 *").unwrap(),
                "2026-01-01T00:00:00Z".parse().unwrap(),
                &TimeZone::UTC
            )
            .is_none()
        );
        assert!(parsed("0 0 0 * * *").is_none());
    }
}
