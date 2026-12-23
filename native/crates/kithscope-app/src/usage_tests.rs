//! Live usage from the owned loopback metrics API reaching Pod rows and the
//! inspector. Nothing here connects to a cluster.
use super::{Fixture, connect};
use crate::test_wait::StateWait;
use serde_json::json;
use std::time::Duration;

fn pod(memory_limit: &str) -> serde_json::Value {
    json!({
        "apiVersion":"v1","kind":"Pod",
        "metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"usage-rv","creationTimestamp":"2020-01-01T00:00:00Z"},
        "spec":{"containers":[{"name":"app","image":"fixture:owned","resources":{
            "requests":{"cpu":"100m","memory":"128Mi"},"limits":{"cpu":"500m","memory":memory_limit}}}]},
        "status":{"phase":"Running","containerStatuses":[{"name":"app","image":"fixture:owned","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{"startedAt":"2026-11-14T00:00:00Z"}}}]}
    })
}

fn sample(uid: Option<&str>, cpu: &str, memory: &str) -> serde_json::Value {
    let mut metadata = json!({"name":"owned-legacy-resource","namespace":"test"});
    if let Some(uid) = uid {
        metadata["uid"] = json!(uid);
    }
    json!([{"metadata":metadata,"window":"30s","containers":[{"name":"app","usage":{"cpu":cpu,"memory":memory}}]}])
}

fn fixture(memory_limit: &str) -> Fixture {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &pod(memory_limit));
    fixture
}

fn pods(app: &mut nsh_testing::Headless) {
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
}

#[test]
fn reopening_overview_uses_the_metrics_received_on_the_pods_list() {
    let fixture = fixture("320Mi");
    fixture.control("metrics.json", &sample(None, "125m", "64Mi"));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Overview").unwrap();
    app.wait_state("text:CPU · 125m").unwrap();
    pods(&mut app);
    app.wait_state("label:Pods >> text:1").unwrap();
    fixture.control("metrics.json", &sample(None, "250m", "128Mi"));
    app.wait_state("text:250m").unwrap();
    app.press("label:Overview").unwrap();
    app.wait_state("text:CPU · 250m").unwrap();
    app.wait_state("text:Memory · 128.0 MiB").unwrap();
}

#[test]
fn live_pod_rows_show_reported_usage_and_the_inspector_compares_it_to_limits() {
    let fixture = fixture("320Mi");
    fixture.control("metrics.json", &sample(None, "250m", "300Mi"));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    pods(&mut app);
    app.wait_state("text:250m").unwrap();
    app.wait_state("text:300 MiB").unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Inspect resource").unwrap();
    // Usage sits beside Request and Limit, per container.
    app.wait_state("text:Usage").unwrap();
    app.wait_until("usage beside limits", Duration::from_secs(10), |s| {
        let texts = s.texts();
        texts.contains(&"Usage") && texts.contains(&"320 MiB") && texts.contains(&"300 MiB")
    })
    .unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn uidless_cpu_only_sample_requires_a_full_window_after_creation() {
    let fixture = fixture("1Gi");
    let mut item = pod("1Gi");
    item["metadata"]["creationTimestamp"] = json!(jiff::Timestamp::now().to_string());
    fixture.control("legacy-object.json", &item);
    let mut current = sample(None, "123m", "128Mi");
    current[0]["containers"][0]["usage"]
        .as_object_mut()
        .unwrap()
        .remove("memory");
    current[0]["window"] = json!("3600s");
    fixture.control("metrics.json", &current);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    pods(&mut app);
    app.press("label:Overview").unwrap();
    app.wait_state("text:CPU · 123m").unwrap();
    pods(&mut app);
    assert!(!app.shows("123m"));
    current[0]["window"] = json!("1s");
    fixture.control("metrics.json", &current);
    app.wait_state("text:123m").unwrap();
    assert!(!app.shows("0 MiB"));
}

#[test]
fn a_sample_for_a_replaced_pod_is_never_applied() {
    let fixture = fixture("1Gi");
    // metrics-server names another UID: the Pod was replaced under the same name.
    fixture.control(
        "metrics.json",
        &sample(Some("an-earlier-pod"), "777m", "555Mi"),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    pods(&mut app);
    app.wait_state("text:CPU").unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(!app.shows("777m"));
    assert!(!app.shows("555 MiB"));
}

#[test]
fn denied_metrics_hide_the_usage_columns() {
    let fixture = fixture("1Gi");
    fixture.control("metrics.json", &sample(None, "250m", "300Mi"));
    fixture.control("metrics-denied.json", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    // The Overview says the read was refused, so the list has its answer.
    app.press("label:Overview").unwrap();
    app.wait_state(&format!(
        "text:{}",
        crate::overview_metrics::Status::Denied.label()
    ))
    .unwrap();
    pods(&mut app);
    assert!(!app.shows("250m"));
    assert!(!app.screen().texts().contains(&"CPU"));
}

#[test]
fn usage_tones_follow_the_limits() {
    use crate::resource_pages::AllocationView;
    let base = |memory_limit: &str| {
        vec![
            AllocationView {
                name: "cpu".into(),
                request: "100m".into(),
                limit: "500m".into(),
                ..Default::default()
            },
            AllocationView {
                name: "memory".into(),
                request: "128Mi".into(),
                limit: memory_limit.into(),
                ..Default::default()
            },
        ]
    };
    let mib = 1_048_576.;
    let rows =
        crate::resource_overview::with_usage(&base("320Mi"), Some((Some(0.25), Some(300. * mib))));
    assert_eq!(
        (rows[0].usage.as_str(), rows[0].tone.as_str()),
        ("250m", "")
    );
    assert_eq!(
        (rows[1].usage.as_str(), rows[1].tone.as_str()),
        ("300 MiB", "warning")
    );
    let rows =
        crate::resource_overview::with_usage(&base("256Mi"), Some((Some(0.5), Some(300. * mib))));
    assert_eq!(rows[0].tone, "warning", "CPU at its limit is throttled");
    assert_eq!(rows[1].tone, "danger", "memory over its limit");
    // No limits: usage alone, no tone; no samples: rows unchanged.
    let rows = crate::resource_overview::with_usage(&[], Some((Some(1.5), Some(2048. * mib))));
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].usage.as_str(), rows[0].limit.as_str()),
        ("1.5 cores", "—")
    );
    assert_eq!(rows[1].usage, "2.0 GiB");
    assert!(rows.iter().all(|r| r.tone.is_empty()));
    assert_eq!(
        crate::resource_overview::with_usage(&base("1Gi"), None),
        base("1Gi")
    );
}

#[test]
fn a_deployment_sums_the_usage_of_the_pods_its_selector_matches() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Deployment","resourceVersion":"1","generation":1},
            "spec":{"replicas":2,"selector":{"matchLabels":{"app":"owned"}},"template":{"metadata":{"labels":{"app":"owned"}},"spec":{"containers":[{"name":"app","image":"fixture:v1"}]}}},
            "status":{"replicas":2,"readyReplicas":2,"updatedReplicas":2,"availableReplicas":2,"observedGeneration":1}}),
    );
    fixture.metric_pods(&[
        ("owned-a", "owned"),
        ("owned-b", "owned"),
        ("other", "other"),
    ]);
    let pod = |name: &str, app: &str, cpu: &str, memory: &str| {
        json!({"metadata":{"name":name,"namespace":"test","labels":{"app":app,"pod-template-hash":"x"}},"window":"30s",
            "containers":[{"name":"app","usage":{"cpu":cpu,"memory":memory}}]})
    };
    fixture.control(
        "metrics.json",
        &json!([
            pod("owned-a", "owned", "100m", "200Mi"),
            pod("owned-b", "owned", "150m", "300Mi"),
            // Same namespace, another app: never counted.
            pod("other", "other", "900m", "900Mi"),
        ]),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.wait_state("text:250m").unwrap();
    app.wait_state("text:500 MiB").unwrap();
    assert!(!app.shows("1150m"), "unselected Pods are not summed");
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_until("inspector usage", Duration::from_secs(10), |s| {
        let texts = s.texts();
        texts.contains(&"Usage") && texts.iter().filter(|t| **t == "250m").count() >= 2
    })
    .unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn a_statefulset_list_and_inspector_sum_the_pods_its_selector_matches() {
    let fixture = Fixture::new();
    fixture.control(
        "workload-set.json",
        &json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"name":"db","namespace":"test","uid":"db-uid","resourceVersion":"1","generation":1},
            "spec":{"replicas":2,"selector":{"matchLabels":{"app":"db"}},"template":{"metadata":{"labels":{"app":"db"}},"spec":{"containers":[{"name":"db","image":"fixture:db"}]}}},
            "status":{"replicas":2,"readyReplicas":2,"currentReplicas":2,"updatedReplicas":2,"observedGeneration":1}}),
    );
    fixture.metric_pods(&[("db-0", "db"), ("db-1", "db"), ("other", "other")]);
    let pod = |name: &str, app: &str, cpu: &str, memory: &str| {
        json!({"metadata":{"name":name,"namespace":"test","labels":{"app":app}},"window":"30s",
            "containers":[{"name":"db","usage":{"cpu":cpu,"memory":memory}}]})
    };
    fixture.control(
        "metrics.json",
        &json!([
            pod("db-0", "db", "300m", "512Mi"),
            pod("db-1", "db", "200m", "512Mi"),
            pod("other", "other", "900m", "900Mi"),
        ]),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:StatefulSets").unwrap();
    app.wait_state("text:db").unwrap();
    app.wait_state("text:500m").unwrap();
    app.wait_state("text:1.0 GiB").unwrap();
    assert!(!app.shows("1400m"), "unselected Pods are not summed");
    app.press("text:db").unwrap();
    app.wait_until("inspector usage", Duration::from_secs(10), |s| {
        let texts = s.texts();
        texts.contains(&"Usage") && texts.iter().filter(|t| **t == "500m").count() >= 2
    })
    .unwrap();
    // New samples replace the sums in place.
    fixture.control(
        "metrics.json",
        &json!([
            pod("db-0", "db", "1", "1Gi"),
            pod("db-1", "db", "500m", "1Gi")
        ]),
    );
    app.wait_state("text:1.5 cores").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

/// A new sample changes the selected row, never which resource is inspected:
/// the open inspector keeps its detail (no new read, no "Loading details…").
#[test]
fn a_new_sample_updates_the_row_without_reloading_the_open_inspector() {
    let fixture = fixture("320Mi");
    fixture.control("metrics.json", &sample(None, "250m", "300Mi"));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    pods(&mut app);
    app.wait_state("text:250m").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("text:Usage").unwrap();
    let object = "/api/v1/namespaces/test/pods/owned-legacy-resource";
    let reads = |fixture: &Fixture| {
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p == object))
            .count()
    };
    let before = reads(&fixture);
    assert!(before > 0, "the inspector read its Pod");
    fixture.control("metrics.json", &sample(None, "400m", "310Mi"));
    app.wait_state("text:400m").unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(!app.shows("Loading details…"), "the detail stays on screen");
    assert!(app.shows("Usage"), "the overview stays on screen");
    assert_eq!(reads(&fixture), before, "a sample never re-reads the Pod");
}

/// A watched update with a new resourceVersion reads the open inspector's Pod
/// again in place: the body's restart count follows the header's, and the
/// detail never goes back to "Loading details…".
#[test]
fn a_new_version_of_the_inspected_pod_reads_its_detail_again_in_place() {
    let restarted = |version: &str, restarts: u32| {
        let mut pod = pod("320Mi");
        pod["metadata"]["resourceVersion"] = json!(version);
        pod["status"]["containerStatuses"][0]["restartCount"] = json!(restarts);
        pod
    };
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &restarted("follow-1", 12));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    pods(&mut app);
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("text:12 restarts").unwrap();
    let object = "/api/v1/namespaces/test/pods/owned-legacy-resource";
    let reads = |fixture: &Fixture| {
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p == object))
            .count()
    };
    let before = reads(&fixture);
    // The next list (after the fixture's watch ends) carries the new version.
    fixture.control("legacy-object.json", &restarted("follow-2", 13));
    app.wait_until("the body's new count", Duration::from_secs(40), |s| {
        let texts = s.texts();
        assert!(
            !texts.contains(&"Loading details…") && !texts.contains(&"Loading selected UID…"),
            "following the row blanked the detail"
        );
        texts.contains(&"13 restarts")
    })
    .unwrap();
    assert!(reads(&fixture) > before, "the inspector read its Pod again");
    assert!(!app.shows("12 restarts"));
    // A failed re-read keeps the body under its reason.
    fixture.control("legacy-object-fail.json", &json!(true));
    let before = reads(&fixture);
    fixture.control("legacy-object.json", &restarted("follow-3", 14));
    app.wait_until(
        "the failed re-read's reason",
        Duration::from_secs(40),
        |s| {
            let texts = s.texts();
            assert!(
                !texts.contains(&"Loading details…") && !texts.contains(&"Loading selected UID…"),
                "a failed re-read blanked the detail"
            );
            reads(&fixture) > before
                && texts
                    .iter()
                    .any(|t| t.contains("Kubernetes request failed"))
        },
    )
    .unwrap();
    assert!(app.shows("Containers"), "the body kept its values");
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn pod_headers_sort_reported_quantities_and_keep_unknowns_last() {
    let fixture = fixture("2Gi");
    fixture.control(
        "legacy-extra-pods.json",
        &json!(["alpha", "big", "empty", "zero"]),
    );
    let metrics = [
        ("alpha", "1", "900Mi"),
        ("big", "100m", "1Gi"),
        ("zero", "0", "0"),
    ]
    .map(|(name, cpu, memory)| {
        let mut data = sample(Some(&format!("owned-extra-{name}")), cpu, memory)[0].take();
        data["metadata"]["name"] = json!(name);
        data
    });
    fixture.control("metrics.json", &json!(metrics));
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    pods(&mut app);
    app.wait_state("text:900 MiB").unwrap();
    let missing = "owned-legacy-resource";
    let first = ["alpha", "big", "empty", missing, "zero"];
    super::wait_order(&mut app, &first);
    app.press("text:Memory").unwrap();
    super::wait_order(&mut app, &["big", "alpha", "zero", "empty", missing]);
    app.press("id:sort:memory").unwrap();
    super::wait_order(&mut app, &["zero", "alpha", "big", "empty", missing]);
    app.press("text:Memory").unwrap();
    super::wait_order(&mut app, &first);
    app.press("id:sort:cpu").unwrap();
    super::wait_order(&mut app, &["alpha", "big", "zero", "empty", missing]);
    app.press("text:CPU").unwrap();
    super::wait_order(&mut app, &["zero", "big", "alpha", "empty", missing]);
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn workload_headers_sort_sums_and_skip_unreported_selectors() {
    let fixture = Fixture::new();
    let workload = |name: &str| {
        json!({"apiVersion":"apps/v1","kind":"StatefulSet",
        "metadata":{"name":name,"namespace":"test","uid":format!("uid-{name}"),"resourceVersion":"1"},
        "spec":{"replicas":2,"selector":{"matchLabels":{"app":name}}},
        "status":{"readyReplicas":2,"replicas":2}})
    };
    fixture.control(
        "workloads-audit.json",
        &json!({"statefulsets":[workload("cache"),workload("db"),workload("absent")]}),
    );
    fixture.metric_pods(&[("db-0", "db"), ("db-1", "db"), ("cache-0", "cache")]);
    let pod = |name: &str, cpu: &str, memory: &str| {
        json!({"metadata":{"name":name,"namespace":"test"},"window":"30s",
          "containers":[{"name":"app","usage":{"cpu":cpu,"memory":memory}}]})
    };
    fixture.control(
        "metrics.json",
        &json!([
            pod("db-0", "200m", "512Mi"),
            pod("db-1", "300m", "512Mi"),
            pod("cache-0", "900m", "900Mi")
        ]),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:StatefulSets").unwrap();
    app.wait_state("text:1.0 GiB").unwrap();
    app.press("text:Memory").unwrap();
    super::wait_order(&mut app, &["db", "cache", "absent"]);
    app.press("text:CPU").unwrap();
    super::wait_order(&mut app, &["cache", "db", "absent"]);
    app.press("text:CPU").unwrap();
    super::wait_order(&mut app, &["db", "cache", "absent"]);
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}
