//! Workload logs in the actual TSX app against the owned loopback API (GET
//! only): the legacy Deployment owned-legacy-resource owns its Pods through
//! ReplicaSet owned-legacy-resource-6f9c7b; a stray Pod with the same labels
//! and no owner is never streamed.
use super::*;

const STEM: &str = "owned-legacy-resource-6f9c7b-";

fn pods(suffixes: &[&str]) -> Value {
    json!({"pods": suffixes
        .iter()
        .map(|s| json!({"name": format!("{STEM}{s}"), "uid": format!("owned-pod-{s}")}))
        .collect::<Vec<_>>()})
}

/// Log requests per workload Pod short name.
fn log_requests(fixture: &Fixture) -> std::collections::BTreeMap<String, usize> {
    let mut seen = std::collections::BTreeMap::new();
    for request in fixture.requests() {
        let path = request["path"].as_str().unwrap_or_default();
        if let Some(rest) = path.strip_prefix(&format!("/api/v1/namespaces/test/pods/{STEM}"))
            && let Some((short, _)) = rest.split_once("/log?")
        {
            *seen.entry(short.to_owned()).or_default() += 1;
        }
        assert!(
            !path.contains("owned-legacy-resource-stray/log"),
            "a Pod matched by labels alone is never streamed"
        );
    }
    seen
}

fn open_deployment_logs(
    fixture: &Fixture,
) -> (
    nsh_testing::Headless,
    crate::owned_cluster_tests::NativeReaderObservation,
) {
    let mut app = crate::tsx::tests::start();
    let reader = crate::owned_cluster_tests::observe_native_reader(&mut app);
    connect(&mut app, fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("label:Logs for owned-legacy-resource")
        .unwrap();
    app.press("label:Logs for owned-legacy-resource").unwrap();
    app.wait_state("text:Logs · test / Deployment owned-legacy-resource")
        .unwrap();
    (app, reader)
}

/// Each marker the reader draws: its words and the line it sits before
/// (empty after the last line).
fn markers(reader: &crate::owned_cluster_tests::NativeReaderObservation) -> Vec<(String, String)> {
    let state = reader.state();
    let text = state["text"].as_str().unwrap_or_default();
    state["markers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|marker| {
            let offset = marker[0].as_u64().unwrap() as usize;
            assert!(
                offset == text.len() || offset == 0 || text.as_bytes()[offset - 1] == b'\n',
                "a marker sits between lines"
            );
            (
                format!(
                    "{} {}",
                    marker[1].as_str().unwrap(),
                    marker[2].as_str().unwrap()
                ),
                text[offset..].lines().next().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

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

#[test]
fn deployment_logs_interleave_pods_by_time_and_unchecking_hides_without_reconnecting() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("workload-logs.json", &pods(&["x2h8n", "z7m2q"]));
    let (mut app, reader) = open_deployment_logs(&fixture);
    wait_text(&mut app, &reader, "both Pods' lines", |text| {
        text.contains("request 2 from x2h8n") && text.contains("request 2 from z7m2q")
    });
    let text = reader.text().unwrap();
    let order: Vec<usize> = [
        "request 0 from x2h8n",
        "request 0 from z7m2q",
        "request 1 from x2h8n",
        "request 1 from z7m2q",
        "request 2 from x2h8n",
        "request 2 from z7m2q",
    ]
    .iter()
    .map(|line| text.find(line).unwrap())
    .collect();
    assert!(order.windows(2).all(|p| p[0] < p[1]), "time order: {text}");
    // Each line carries its Pod's short name in the lane before its level.
    for line in text.lines().filter(|line| !line.is_empty()) {
        let short = if line.contains("from x2h8n") {
            "x2h8n"
        } else {
            "z7m2q"
        };
        assert!(line.contains(&format!("{short}  INFO")), "lane: {line}");
    }
    app.wait_until("footer counts Pods", Duration::from_secs(10), |screen| {
        screen
            .matches("text:/Streaming · 2 Pods · Lines/")
            .unwrap_or(false)
    })
    .unwrap();
    assert_eq!(
        log_requests(&fixture),
        [("x2h8n".to_owned(), 1), ("z7m2q".to_owned(), 1)].into()
    );

    // Uncheck one Pod: its lines leave the reader; the other stream keeps
    // its one connection and the buffer is not reloaded.
    app.press("label:Log sources").unwrap();
    app.wait_state(&format!("label:Pod {STEM}z7m2q")).unwrap();
    app.press(&format!("label:Pod {STEM}z7m2q")).unwrap();
    wait_text(&mut app, &reader, "unchecked Pod hidden", |text| {
        !text.contains("from z7m2q") && text.contains("request 2 from x2h8n")
    });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        log_requests(&fixture),
        [("x2h8n".to_owned(), 1), ("z7m2q".to_owned(), 1)].into(),
        "no reconnect"
    );
    // Checking it again shows its retained lines once, not twice.
    app.press(&format!("label:Pod {STEM}z7m2q")).unwrap();
    wait_text(&mut app, &reader, "rechecked Pod shown", |text| {
        text.contains("request 2 from z7m2q")
    });
    std::thread::sleep(Duration::from_millis(800));
    let text = reader.text().unwrap();
    assert_eq!(text.matches("request 0 from z7m2q").count(), 1, "{text}");
    assert_eq!(text.matches("request 0 from x2h8n").count(), 1, "{text}");
}

#[test]
fn followed_workload_pods_join_and_leave_with_markers_and_keep_their_lines() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("workload-logs.json", &pods(&["x2h8n", "z7m2q"]));
    let (mut app, reader) = open_deployment_logs(&fixture);
    wait_text(&mut app, &reader, "first Pods", |text| {
        text.contains("request 2 from z7m2q") && text.contains("request 2 from x2h8n")
    });
    // The workload starts r5t8k and deletes z7m2q.
    fixture.control("workload-logs.json", &pods(&["x2h8n", "r5t8k"]));
    wait_text(&mut app, &reader, "joined Pod streams", |text| {
        text.contains("request 2 from r5t8k")
    });
    // The markers sit in the reader at their time, outside its text.
    app.wait_until("join and leave markers", Duration::from_secs(10), |_| {
        let shown = markers(&reader);
        [
            format!("{STEM}r5t8k started"),
            format!("{STEM}z7m2q deleted"),
        ]
        .iter()
        .all(|words| shown.iter().any(|(marker, _)| marker == words))
    })
    .unwrap_or_else(|error| panic!("{error}: {:?}", markers(&reader)));
    let text = reader.text().unwrap();
    assert!(!text.contains("started") && !text.contains("deleted"));
    // NSH exposes painted annotations to the headless tree as they enter
    // the viewport. Each visible annotation must belong to the reader.
    let screen = app.screen();
    assert!(!screen.shows("Pod changes"));
    for verb in ["started", "deleted"] {
        assert_eq!(
            screen.count(&format!("text:{verb}")).unwrap(),
            screen
                .count(&format!("label:Retained log reader >> text:{verb}"))
                .unwrap(),
            "no {verb} caption outside the reader"
        );
    }
    assert!(
        text.contains("request 2 from z7m2q"),
        "a deleted Pod's lines stay"
    );
    assert!(
        text.lines()
            .filter(|line| line.contains("from r5t8k"))
            .all(|line| line.contains("r5t8k  INFO"))
    );
    let requests = log_requests(&fixture);
    assert_eq!(requests.get("r5t8k"), Some(&1));
    assert_eq!(requests.get("x2h8n"), Some(&1), "existing streams stay");
}

#[test]
fn a_ten_pod_workload_streams_eight_and_says_so() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let suffixes = ["a1", "b2", "c3", "d4", "e5", "f6", "g7", "h8", "i9", "j0"];
    fixture.control("workload-logs.json", &pods(&suffixes));
    let (mut app, reader) = open_deployment_logs(&fixture);
    app.wait_state("text:8 of 10 Pods").unwrap();
    wait_text(&mut app, &reader, "eight Pods' lines", |text| {
        suffixes[..8]
            .iter()
            .all(|s| text.contains(&format!("from {s}")))
    });
    std::thread::sleep(Duration::from_millis(500));
    let requests = log_requests(&fixture);
    assert_eq!(requests.len(), 8, "{requests:?}");
    assert!(requests.values().all(|count| *count == 1));
    app.press("label:Log sources").unwrap();
    app.wait_state("text:8 of 10 streamed").unwrap();
    // A ninth needs one unchecked first.
    assert!(
        !app.screen()
            .enabled(&format!("label:Pod {STEM}j0"))
            .unwrap()
    );
    app.press(&format!("label:Pod {STEM}a1")).unwrap();
    app.wait_until("a stream frees", Duration::from_secs(10), |screen| {
        screen
            .enabled(&format!("label:Pod {STEM}j0"))
            .unwrap_or(false)
    })
    .unwrap();
    app.press(&format!("label:Pod {STEM}j0")).unwrap();
    wait_text(&mut app, &reader, "the chosen ninth streams", |text| {
        text.contains("from j0") && !text.contains("from a1")
    });
}

#[test]
fn a_late_pod_resolution_for_a_replaced_session_is_rejected() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},
            "spec":{"containers":[{"name":"app","image":"f"}]},
            "status":{"phase":"Running","containerStatuses":[{"name":"app","ready":true,"restartCount":0,"state":{"running":{}}}]}}),
    );
    let mut slow = pods(&["x2h8n", "z7m2q"]);
    slow["delay"] = json!(4);
    fixture.control("workload-logs.json", &slow);
    let (mut app, reader) = open_deployment_logs(&fixture);
    // Before the Deployment's Pods resolve, close its session and open one
    // Pod's logs instead.
    app.press("label:Close logs").unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Logs for owned-legacy-resource")
        .unwrap();
    app.press("label:Logs for owned-legacy-resource").unwrap();
    app.wait_state("text:Logs · test / owned-legacy-resource")
        .unwrap();
    wait_text(&mut app, &reader, "the Pod's own lines", |text| {
        text.contains("owned current log fixture")
    });
    // Outlast the slow read: its Pods never stream into the new session.
    std::thread::sleep(Duration::from_secs(5));
    assert!(log_requests(&fixture).is_empty());
    assert!(!reader.text().unwrap().contains("from x2h8n"));
    assert!(
        fixture.requests().iter().any(|r| r["path"]
            .as_str()
            .is_some_and(|p| p.contains("labelSelector"))),
        "the slow read was started"
    );
}

/// The lines each of two Pods shows, once each, in the reader.
fn once_each(text: &str, shorts: &[&str], requests: std::ops::Range<usize>) {
    for short in shorts {
        for k in requests.clone() {
            assert_eq!(
                text.matches(&format!("request {k} from {short}\n")).count(),
                1,
                "request {k} from {short}: {text}"
            );
        }
    }
}

#[test]
fn a_pod_stream_that_ends_starts_again_with_a_restarted_marker_and_no_repeated_lines() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    // Each Pod's first stream ends after its three lines; the next serves
    // them again with three more (a container restart), and stays open.
    let mut workload = pods(&["x2h8n", "z7m2q"]);
    workload["restarts"] = json!(1);
    fixture.control("workload-logs.json", &workload);
    let (mut app, reader) = open_deployment_logs(&fixture);
    wait_text(&mut app, &reader, "lines after the restarts", |text| {
        text.contains("request 5 from x2h8n") && text.contains("request 5 from z7m2q")
    });
    once_each(&reader.text().unwrap(), &["x2h8n", "z7m2q"], 0..6);
    // "restarted" sits just before each Pod's first new line.
    app.wait_until("restarted markers", Duration::from_secs(5), |_| {
        let shown = markers(&reader);
        ["x2h8n", "z7m2q"].iter().all(|short| {
            shown.iter().any(|(words, line)| {
                *words == format!("{STEM}{short} restarted")
                    && line.contains(&format!("request 3 from {short}"))
            })
        })
    })
    .unwrap_or_else(|error| panic!("{error}: {:?}", markers(&reader)));
    assert!(!reader.text().unwrap().contains("restarted"));
    assert_eq!(
        log_requests(&fixture),
        [("x2h8n".to_owned(), 2), ("z7m2q".to_owned(), 2)].into()
    );
    // The restarted streams stay open: nothing more is requested.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        log_requests(&fixture),
        [("x2h8n".to_owned(), 2), ("z7m2q".to_owned(), 2)].into()
    );
    once_each(&reader.text().unwrap(), &["x2h8n", "z7m2q"], 0..6);
}

#[test]
fn ended_streams_retry_with_backoff_and_stop_for_unchecked_or_deleted_pods() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    // Every stream ends shortly with the same lines (a Pod in back-off).
    let mut workload = pods(&["x2h8n", "z7m2q"]);
    workload["endless"] = json!(true);
    fixture.control("workload-logs.json", &workload);
    let (mut app, reader) = open_deployment_logs(&fixture);
    let opened = std::time::Instant::now();
    wait_text(&mut app, &reader, "first lines", |text| {
        text.contains("request 2 from x2h8n") && text.contains("request 2 from z7m2q")
    });
    // Replayed lines are deduplicated, so a restart need not produce a UI
    // batch. Observe the two requests on the fixture's own clock.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let requests = log_requests(&fixture);
        if ["x2h8n", "z7m2q"]
            .iter()
            .all(|pod| requests.get(*pod).is_some_and(|n| *n >= 2))
        {
            break;
        }
        assert!(Instant::now() < deadline, "first restarts: {requests:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    // The workload deletes z7m2q; following notices within its cadence.
    let mut remaining = pods(&["x2h8n"]);
    remaining["endless"] = json!(true);
    fixture.control("workload-logs.json", &remaining);
    app.wait_until("deleted marker", Duration::from_secs(10), |_| {
        markers(&reader)
            .iter()
            .any(|(words, _)| *words == format!("{STEM}z7m2q deleted"))
    })
    .unwrap();
    // Uncheck x2h8n: its stream stops restarting too.
    app.press("label:Log sources").unwrap();
    app.wait_state(&format!("label:Pod {STEM}x2h8n")).unwrap();
    app.press(&format!("label:Pod {STEM}x2h8n")).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    // Every start reads its Pod first (the deleted one's then fails).
    let attempts = || {
        let mut seen = std::collections::BTreeMap::<String, usize>::new();
        for request in fixture.requests() {
            let path = request["path"].as_str().unwrap_or_default();
            if let Some(rest) = path.strip_prefix(&format!("/api/v1/namespaces/test/pods/{STEM}"))
                && !rest.contains("/log")
            {
                *seen
                    .entry(rest.split('?').next().unwrap().to_owned())
                    .or_default() += 1;
            }
        }
        seen
    };
    let stopped = (log_requests(&fixture), attempts());
    let elapsed = opened.elapsed();
    // Starts wait 1 s, 2 s, then 5 s: a few at most so far.
    let x = stopped.0.get("x2h8n").copied().unwrap_or_default();
    assert!((2..=4).contains(&x), "x2h8n: {x} streams in {elapsed:?}");
    // Well past the next waits (5 s, then 10 s), nothing starts again.
    std::thread::sleep(Duration::from_secs(10));
    assert_eq!((log_requests(&fixture), attempts()), stopped);
    // Repeated lines were never kept twice, and nothing claims a restart.
    let text = reader.text().unwrap();
    once_each(&text, &["z7m2q"], 0..3);
    assert!(
        markers(&reader)
            .iter()
            .all(|(words, _)| !words.ends_with("restarted"))
    );
}

/// A StatefulSet, a DaemonSet and a Job own their Pods directly. Each shares
/// the labels of the others' Pods and of an unowned stray, so only the UID
/// owner chain picks the right ones.
fn direct_owner_fixture(fixture: &Fixture) {
    let meta = |name: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"wl-1","creationTimestamp":"2026-11-10T00:00:00Z","generation":1});
    let template = json!({"metadata":{"labels":{"app":"owned"}},"spec":{"containers":[{"name":"app","image":"fixture:owned"},{"name":"proxy","image":"fixture:owned"}]}});
    let selector = json!({"matchLabels":{"app":"owned"}});
    fixture.control(
        "workloads-audit.json",
        &json!({
            "statefulsets":[{"apiVersion":"apps/v1","kind":"StatefulSet","metadata":meta("db"),
                "spec":{"replicas":2,"serviceName":"db-svc","selector":selector,"template":template},
                "status":{"replicas":2,"readyReplicas":2,"observedGeneration":1}}],
            "daemonsets":[{"apiVersion":"apps/v1","kind":"DaemonSet","metadata":meta("agent"),
                "spec":{"selector":selector,"template":template},
                "status":{"desiredNumberScheduled":1,"numberReady":1,"observedGeneration":1}}],
            "jobs":[{"apiVersion":"batch/v1","kind":"Job","metadata":meta("batch-7"),
                "spec":{"completions":1,"selector":selector,"template":template},
                "status":{"active":1,"startTime":"2026-11-13T01:00:00Z"}}]
        }),
    );
    let owned = |name: &str, api: &str, kind: &str, owner: &str| {
        json!({"name":name,"uid":format!("owned-pod-{name}"),
            "owner":{"apiVersion":api,"kind":kind,"name":owner,"uid":format!("owned-{owner}-uid"),"controller":true}})
    };
    fixture.control(
        "workload-logs.json",
        &json!({"pods":[
            owned("db-0", "apps/v1", "StatefulSet", "db"),
            owned("db-1", "apps/v1", "StatefulSet", "db"),
            owned("agent-k4t9p", "apps/v1", "DaemonSet", "agent"),
            owned("batch-7-q8w2z", "batch/v1", "Job", "batch-7"),
        ]}),
    );
}

/// Log requests per Pod name.
fn pod_log_requests(fixture: &Fixture) -> std::collections::BTreeMap<String, usize> {
    let mut seen = std::collections::BTreeMap::new();
    for request in fixture.requests() {
        let path = request["path"].as_str().unwrap_or_default();
        assert_eq!(request["method"], "GET");
        if let Some(rest) = path.strip_prefix("/api/v1/namespaces/test/pods/")
            && let Some((name, _)) = rest.split_once("/log?")
        {
            *seen.entry(name.to_owned()).or_default() += 1;
        }
    }
    assert!(!seen.contains_key("owned-legacy-resource-stray"));
    seen
}

/// Back to the dock, which lives under the native list.
fn collapse_logs(app: &mut nsh_testing::Headless) {
    app.press("role:button[Expand or collapse logs]").unwrap();
    app.wait_state("label:Search pods").unwrap();
}

#[test]
fn statefulset_daemonset_and_job_logs_stream_only_the_pods_they_own() {
    let fixture = Fixture::new();
    direct_owner_fixture(&fixture);
    let mut app = crate::tsx::tests::start();
    let reader = crate::owned_cluster_tests::observe_native_reader(&mut app);
    connect(&mut app, &fixture);
    let owned_only = |text: &str, shorts: &[&str]| {
        ["0", "1", "k4t9p", "q8w2z"].iter().all(|short| {
            text.contains(&format!("request 2 from {short}\n")) == shorts.contains(short)
        })
    };

    // StatefulSet: the row menu's Logs.
    app.press("label:StatefulSets").unwrap();
    app.wait_state("text:db").unwrap();
    app.press("text:db").unwrap();
    app.press_key("shift+f10").unwrap();
    app.wait_state("text:View YAML").unwrap();
    app.press("role:menuitem[Logs]").unwrap();
    app.wait_state("text:Logs · test / StatefulSet db").unwrap();
    wait_text(&mut app, &reader, "the StatefulSet's Pods", |text| {
        owned_only(text, &["0", "1"])
    });
    assert_eq!(
        pod_log_requests(&fixture),
        [("db-0".to_owned(), 1), ("db-1".to_owned(), 1)].into()
    );
    collapse_logs(&mut app);

    // DaemonSet: its inspector's Logs.
    app.press("label:DaemonSets").unwrap();
    app.wait_state("text:agent").unwrap();
    app.press("text:agent").unwrap();
    app.wait_state("label:Logs for this DaemonSet").unwrap();
    app.press("label:Logs for this DaemonSet").unwrap();
    app.wait_state("text:Logs · test / DaemonSet agent")
        .unwrap();
    wait_text(&mut app, &reader, "the DaemonSet's Pod", |text| {
        owned_only(text, &["k4t9p"])
    });
    assert_eq!(pod_log_requests(&fixture).get("agent-k4t9p"), Some(&1));
    collapse_logs(&mut app);

    // Job: its full resource page's Logs.
    app.press("label:Jobs").unwrap();
    app.wait_state("text:batch-7").unwrap();
    app.press("text:batch-7").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Resource details Job batch-7")
        .unwrap();
    app.wait_until("the page's Logs", Duration::from_secs(10), |screen| {
        screen.enabled("label:Logs for this Job").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Logs for this Job").unwrap();
    app.wait_state("text:Logs · test / Job batch-7").unwrap();
    wait_text(&mut app, &reader, "the Job's Pod", |text| {
        owned_only(text, &["q8w2z"])
    });
    let requests = pod_log_requests(&fixture);
    assert_eq!(requests.get("batch-7-q8w2z"), Some(&1));
    assert_eq!(requests.len(), 4, "{requests:?}");
}

#[test]
fn a_deployments_inspector_and_page_open_its_workload_logs() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("workload-logs.json", &pods(&["x2h8n", "z7m2q"]));
    let mut app = crate::tsx::tests::start();
    let reader = crate::owned_cluster_tests::observe_native_reader(&mut app);
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("label:Logs for owned-legacy-resource")
        .unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Logs for this Deployment").unwrap();
    app.press("label:Logs for this Deployment").unwrap();
    app.wait_state("text:Logs · test / Deployment owned-legacy-resource")
        .unwrap();
    wait_text(&mut app, &reader, "the inspector's session", |text| {
        text.contains("request 2 from x2h8n") && text.contains("request 2 from z7m2q")
    });
    assert_eq!(
        log_requests(&fixture),
        [("x2h8n".to_owned(), 1), ("z7m2q".to_owned(), 1)].into()
    );
    // The full page shows the same session, still open in its tab: nothing
    // reconnects.
    app.press("label:Open resource in tab").unwrap();
    app.wait_until("the page's Logs", Duration::from_secs(10), |screen| {
        screen
            .enabled("label:Logs for this Deployment")
            .unwrap_or(false)
            && screen.shows("Refresh")
    })
    .unwrap();
    app.press("label:Logs for this Deployment").unwrap();
    app.wait_state("text:Logs · test / Deployment owned-legacy-resource")
        .unwrap();
    assert_eq!(
        log_requests(&fixture),
        [("x2h8n".to_owned(), 1), ("z7m2q".to_owned(), 1)].into()
    );
    wait_text(&mut app, &reader, "the page's session", |text| {
        text.contains("request 2 from x2h8n") && text.contains("request 2 from z7m2q")
    });
    once_each(&reader.text().unwrap(), &["x2h8n", "z7m2q"], 0..3);
}
