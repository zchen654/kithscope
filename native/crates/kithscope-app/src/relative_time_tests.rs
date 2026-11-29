//! Relative times (Age, "ago") advance on their own while a list is shown,
//! re-formatted from what the list already holds: no request, and the
//! selected row stays selected. The app's test clock moves a minute per key.
use super::{Fixture, connect};
use crate::test_wait::StateWait;
use crate::tsx::tests::ADVANCE_CLOCK;
use serde_json::json;

/// An RFC 3339 time `seconds` ago, to the second.
fn before(seconds: i64) -> String {
    jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() - seconds)
        .unwrap()
        .to_string()
}

fn cron_job_lists(fixture: &Fixture) -> usize {
    fixture
        .requests()
        .iter()
        .filter(|r| {
            r["method"] == "GET"
                && r["path"]
                    .as_str()
                    .is_some_and(|p| p.split('?').next().unwrap_or(p).ends_with("/cronjobs"))
        })
        .count()
}

#[test]
fn actual_tsx_generic_list_times_advance_in_place_without_a_request() {
    let fixture = Fixture::new();
    // 4m 5s ago: "4m" for another 55 s of real time.
    let at = before(245);
    fixture.control(
        "workloads-audit.json",
        &json!({"cronjobs":[{"apiVersion":"batch/v1","kind":"CronJob",
            "metadata":{"name":"nightly","namespace":"test","uid":"owned-nightly-uid","resourceVersion":"wl-1","creationTimestamp":at,"generation":1},
            "spec":{"schedule":"*/5 * * * *","jobTemplate":{"spec":{"template":{"spec":{"containers":[{"name":"batch","image":"fixture:batch"}]}}}}},
            "status":{"lastScheduleTime":at}}]}),
    );
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:CronJobs").unwrap();
    app.wait_state("text:nightly").unwrap();
    // Age and Last schedule.
    app.wait_state("text:4m ago").unwrap();
    assert!(app.shows("4m"), "{:?}", app.screen().texts());
    app.press("text:nightly").unwrap();
    app.wait_state("label:Close resource inspector").unwrap();
    let lists = cron_job_lists(&fixture);
    assert!(lists > 0);
    app.press_key(ADVANCE_CLOCK).unwrap();
    app.wait_state("text:5m ago").unwrap();
    assert!(app.shows("5m"), "{:?}", app.screen().texts());
    assert!(!app.shows("4m"), "Age advanced too");
    assert_eq!(cron_job_lists(&fixture), lists, "ticking asks for no list");
    assert!(
        app.screen()
            .matches("label:Close resource inspector")
            .unwrap(),
        "the selected row stays selected"
    );
}

#[test]
fn actual_tsx_native_pod_list_age_and_restart_times_advance_while_shown() {
    let mut app = crate::tsx::tests::start_demo();
    // checkout-api-7d8f5c-9fpx3: 14 minutes old, last restarted 2 minutes ago.
    // Its row: Restarts, CPU, Memory, Node, Age.
    let row = |app: &nsh_testing::Headless| {
        let texts = app.screen().texts();
        let at = texts.iter().position(|t| *t == "checkout-api-7d8f5c-9fpx3");
        at.map(|i| texts[i + 3..i + 8].join(" | "))
            .unwrap_or_default()
    };
    app.wait_state("text:12 (2m ago)").unwrap();
    assert_eq!(row(&app), "12 (2m ago) | 0m | 8 MiB | worker-03 | 14m");
    app.press("text:checkout-api-7d8f5c-9fpx3").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press_key(ADVANCE_CLOCK).unwrap();
    app.wait_state("text:12 (3m ago)").unwrap();
    assert_eq!(row(&app), "12 (3m ago) | 0m | 8 MiB | worker-03 | 15m");
    assert!(
        app.screen().matches("label:Pod details").unwrap(),
        "the selected Pod stays selected"
    );
}

#[test]
fn retained_resource_age_advances_without_refetching_the_object() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({
            "apiVersion":"v1","kind":"Pod",
            "metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod",
                "resourceVersion":"1","creationTimestamp":before(125)},
            "spec":{"containers":[{"name":"app","image":"fixture:owned"}]},
            "status":{"phase":"Running"}
        }),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Age 2m").unwrap();
    let object_reads = || {
        fixture
            .requests()
            .iter()
            .filter(|r| {
                r["path"].as_str().and_then(|p| p.split('?').next())
                    == Some("/api/v1/namespaces/test/pods/owned-legacy-resource")
            })
            .count()
    };
    let before = object_reads();
    assert!(before > 0);
    app.press_key(ADVANCE_CLOCK).unwrap();
    app.wait_state("label:Age 3m").unwrap();
    assert_eq!(object_reads(), before);
}
