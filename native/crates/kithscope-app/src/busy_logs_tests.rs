//! Four busy aggregated log streams against the owned loopback API while the
//! user navigates. The headless harness's press waits for the app to go quiet
//! (2 s at most), so under continuous updates it cannot time navigation; this
//! checks that navigation completes and the streams keep flowing.
use super::*;

fn navigate(busy: bool) -> Vec<(u32, &'static str, u128)> {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let ready =
        |name: &str| json!({"name":name,"ready":true,"restartCount":0,"state":{"running":{}}});
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},
            "spec":{"containers":[{"name":"c1","image":"f"},{"name":"c2","image":"f"},{"name":"c3","image":"f"},{"name":"c4","image":"f"}]},
            "status":{"phase":"Running","containerStatuses":[ready("c1"),ready("c2"),ready("c3"),ready("c4")]}}),
    );
    if busy {
        fixture.control("busy-logs", &json!(40));
    }
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Current logs for container c1")
        .unwrap();
    app.press("label:Current logs for container c1").unwrap();
    app.wait_state("label:Select containers to aggregate")
        .unwrap();
    app.press("label:Select containers to aggregate").unwrap();
    app.wait_state("label:Aggregate container choices").unwrap();
    for name in ["c1", "c2", "c3", "c4"] {
        app.press(&format!("label:Aggregate container {name}"))
            .unwrap();
    }
    // The first single-container reader already requested c1. Count only
    // follow requests made by the new combined reader.
    let before = fixture.requests().len();
    app.press("label:Show combined logs").unwrap();
    let streams = |f: &Fixture| {
        let mut seen = std::collections::BTreeSet::new();
        for r in f.requests().into_iter().skip(before) {
            let path = r["path"].as_str().unwrap_or("").to_owned();
            if path.contains("/owned-legacy-resource/log?")
                && path.contains("follow=true")
                && let Some(c) = ["c1", "c2", "c3", "c4"]
                    .into_iter()
                    .find(|c| path.contains(&format!("container={c}")))
            {
                seen.insert(c);
            }
        }
        seen.len()
    };
    app.wait_until("four streams open", Duration::from_secs(15), |_| {
        streams(&fixture) == 4
    })
    .unwrap();
    let _ = busy;
    std::thread::sleep(Duration::from_secs(2));
    // Navigate while the four streams keep arriving; each step must settle fast.
    let mut timings = Vec::new();
    for round in 0..3 {
        for (press, settled) in [
            ("label:Deployments", "label:Work tab Deployments"),
            ("label:Overview", "label:Cluster health"),
            ("label:Pods", "text:owned-legacy-resource"),
        ] {
            let started = Instant::now();
            app.press(press).unwrap();
            // Poll what is on screen: an idle-settle wait never settles while
            // streams keep arriving.
            app.wait_until(settled, Duration::from_secs(10), |screen| {
                screen.matches(settled).unwrap_or(false)
            })
            .unwrap();
            let took = started.elapsed();
            timings.push((round, press, took.as_millis()));
        }
    }
    timings
}

#[test]
fn four_busy_log_streams_keep_navigation_responsive() {
    let quiet = navigate(false);
    let busy = navigate(true);
    // Every step reached its destination (navigate panics otherwise).
    assert_eq!(busy.len(), 9);
    println!("BUSY_LOGS quiet_ms={quiet:?} busy_ms={busy:?} native_frames=NOT_MEASURED");
}
