//! Two Pods' logs in two work tabs in the actual TSX app against the owned
//! loopback API (GET only): each tab keeps its own session, and switching
//! between them keeps each buffer, follow state and search.
use super::*;

const SECOND: &str = "second-pod";

fn wait_text(
    app: &mut nsh_testing::Headless,
    reader: &crate::owned_cluster_tests::NativeReaderObservation,
    what: &str,
    found: impl Fn(&str) -> bool,
) {
    app.wait_until(what, Duration::from_secs(20), |_| {
        reader.text().is_some_and(|text| found(&text))
    })
    .unwrap_or_else(|error| panic!("{what}: {error}; reader: {:?}", reader.text()));
}

/// Log requests per Pod name.
fn log_requests(fixture: &Fixture, pod: &str) -> usize {
    let prefix = format!("/api/v1/namespaces/test/pods/{pod}/log");
    fixture
        .requests()
        .iter()
        .filter(|r| r["path"].as_str().is_some_and(|p| p.starts_with(&prefix)))
        .count()
}

fn follow(app: &nsh_testing::Headless) -> bool {
    app.screen().selected("label:Pause or follow logs").unwrap()
}

#[test]
fn two_pods_logs_open_in_two_tabs_and_switching_keeps_each_reader() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},
            "spec":{"containers":[{"name":"app","image":"f"}]},
            "status":{"phase":"Running"}}),
    );
    fixture.control("legacy-extra-pods.json", &json!([SECOND]));
    let mut app = crate::tsx::tests::start();
    let reader = crate::owned_cluster_tests::observe_native_reader(&mut app);
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state(&format!("label:Logs for {SECOND}")).unwrap();

    // The first Pod's logs: search and pause them.
    app.press("label:Logs for owned-legacy-resource").unwrap();
    app.wait_state("text:Logs · test / owned-legacy-resource")
        .unwrap();
    wait_text(&mut app, &reader, "the first Pod's lines", |text| {
        text.contains("owned current log fixture")
    });
    app.type_text("label:Find in logs", "owned").unwrap();
    app.press("label:Pause or follow logs").unwrap();
    assert!(!follow(&app));

    // The second Pod's logs open in a tab of their own, with fresh controls.
    app.press("label:Work tab Pods").unwrap();
    app.press(&format!("label:Logs for {SECOND}")).unwrap();
    app.wait_state(&format!("text:Logs · test / {SECOND}"))
        .unwrap();
    wait_text(&mut app, &reader, "the second Pod's lines", |text| {
        text.contains("second-pod current log fixture") && !text.contains("owned current")
    });
    assert!(
        app.screen()
            .matches("label:Work tab Logs · owned-legacy-resource")
            .unwrap()
    );
    assert!(
        app.screen()
            .matches(&format!("label:Work tab Logs · {SECOND}"))
            .unwrap()
    );
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("")
    );
    assert!(follow(&app));

    // Switching back shows the first session as it was left, without
    // reconnecting either one.
    let requests = (
        log_requests(&fixture, "owned-legacy-resource"),
        log_requests(&fixture, SECOND),
    );
    app.press("label:Work tab Logs · owned-legacy-resource")
        .unwrap();
    app.wait_state("text:Logs · test / owned-legacy-resource")
        .unwrap();
    wait_text(
        &mut app,
        &reader,
        "the first Pod's retained lines",
        |text| text.contains("owned current log fixture") && !text.contains("second-pod"),
    );
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("owned")
    );
    assert!(!follow(&app));
    app.press(&format!("label:Work tab Logs · {SECOND}"))
        .unwrap();
    wait_text(
        &mut app,
        &reader,
        "the second Pod's retained lines",
        |text| text.contains("second-pod current log fixture"),
    );
    assert_eq!(
        app.screen().input_text("label:Find in logs").unwrap(),
        Some("")
    );
    assert!(follow(&app));
    assert_eq!(
        (
            log_requests(&fixture, "owned-legacy-resource"),
            log_requests(&fixture, SECOND),
        ),
        requests
    );

    // Closing the shown tab ends its session and shows its neighbour's.
    app.press(&format!("label:Close Logs · {SECOND}")).unwrap();
    app.wait_until("the second tab closes", Duration::from_secs(10), |screen| {
        !screen
            .matches(&format!("label:Work tab Logs · {SECOND}"))
            .unwrap_or(true)
    })
    .unwrap();
    assert!(
        app.screen()
            .matches("label:Work tab Logs · owned-legacy-resource")
            .unwrap()
    );
}
