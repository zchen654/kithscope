//! Usage history from the owned API's Prometheus Service, found through its
//! service proxy, reaching the actual TSX inspectors. Nothing here connects
//! to a cluster or a real Prometheus.
use super::{Fixture, connect, wait_fragment};
use crate::test_wait::StateWait;
use serde_json::json;
use std::time::Duration;

const MIB: f64 = 1_048_576.;

fn pod() -> serde_json::Value {
    json!({
        "apiVersion":"v1","kind":"Pod",
        "metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"history-rv","creationTimestamp":"2020-01-01T00:00:00Z"},
        "spec":{"containers":[{"name":"app","image":"fixture:owned","resources":{
            "requests":{"cpu":"100m","memory":"128Mi"},"limits":{"cpu":"500m","memory":"320Mi"}}}]},
        "status":{"phase":"Running","containerStatuses":[{"name":"app","image":"fixture:owned","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{"startedAt":"2026-11-14T00:00:00Z"}}}]}
    })
}

/// The owned API with a Pod reporting 250m and 300 MiB, and a Prometheus.
fn fixture(prometheus: serde_json::Value) -> Fixture {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &pod());
    fixture.control(
        "metrics.json",
        &json!([{"metadata":{"name":"owned-legacy-resource","namespace":"test"},"window":"30s",
            "containers":[{"name":"app","usage":{"cpu":"250m","memory":"300Mi"}}]}]),
    );
    fixture.control("prometheus.json", &prometheus);
    fixture
}

fn inspect_pod(app: &mut nsh_testing::Headless) {
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Inspect resource").unwrap();
}

/// The range queries the API proxied to Prometheus, with their steps.
fn queries(fixture: &Fixture) -> Vec<String> {
    fixture
        .requests()
        .iter()
        .filter_map(|r| r["path"].as_str().map(str::to_owned))
        .filter(|p| p.contains("/proxy/api/v1/query_range") && !p.contains("vector"))
        .collect()
}

#[test]
fn a_pod_inspector_charts_cpu_and_memory_against_its_limits() {
    let fixture = fixture(json!({"cpu":0.25,"memory":300. * MIB}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect_pod(&mut app);
    app.wait_state("label:Usage history").unwrap();
    // "now" is metrics-server's sample; the limit is the Pod's; the peak is
    // the highest sample of the hour.
    wait_fragment(&mut app, "250m now");
    wait_fragment(&mut app, "limit 500m · peak 410m");
    wait_fragment(&mut app, "300 MiB now");
    wait_fragment(&mut app, "limit 320 MiB · peak 492 MiB");
    assert!(app.screen().matches("label:Usage range 1h").unwrap());
    // Found through the API service proxy, after read-only Service lists.
    let requests = fixture.requests();
    assert!(requests.iter().all(|r| r["method"] == "GET"));
    assert!(requests.iter().any(|r| {
        r["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/api/v1/namespaces/monitoring/services?"))
    }));
    let queries = queries(&fixture);
    assert!(
        queries.iter().any(|q| q.starts_with(
            "/api/v1/namespaces/monitoring/services/http:prometheus-operated:web/proxy/api/v1/query_range?"
        ) && q.contains("step=30")
            && q.contains("container_cpu_usage_seconds_total")
            && q.contains("owned-legacy-resource")),
        "{queries:?}"
    );
    // A failed read keeps the chart and says it is stale.
    fixture.control(
        "prometheus.json",
        &json!({"cpu":0.25,"memory":300. * MIB,"fail":true}),
    );
    wait_fragment(&mut app, "· stale");
    assert!(
        app.screen()
            .texts()
            .join("\n")
            .contains("limit 500m · peak 410m")
    );
}

#[test]
fn switching_the_range_queries_its_step_and_drops_a_late_answer() {
    let fixture = fixture(json!({"cpu":0.25,"memory":300. * MIB}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect_pod(&mut app);
    wait_fragment(&mut app, "peak 410m");
    // 6h answers late; 24h is chosen before it lands.
    fixture.control(
        "prometheus.json",
        &json!({"cpu":0.25,"memory":300. * MIB,"delay":{"120":3}}),
    );
    app.press("label:Usage range 6h").unwrap();
    app.wait_until("6h asked", Duration::from_secs(10), |_| {
        queries(&fixture).iter().any(|q| q.contains("step=120"))
    })
    .unwrap();
    app.press("label:Usage range 24h").unwrap();
    wait_fragment(&mut app, "peak 1.23 cores");
    assert!(queries(&fixture).iter().any(|q| q.contains("step=300")));
    // The 6h answer would read "peak 820m"; it is never shown.
    app.wait(Duration::from_secs(4)).unwrap();
    let texts = app.screen().texts().join("\n");
    assert!(texts.contains("peak 1.23 cores"), "{texts}");
    assert!(!texts.contains("peak 820m"), "{texts}");
    // The range is the session's: the inspector opens on 24h again.
    app.press("label:Deployments").unwrap();
    app.wait_for_gone("label:Usage history", Duration::from_secs(5))
        .unwrap();
    app.press("label:Pods").unwrap();
    wait_fragment(&mut app, "peak 1.23 cores");
}

#[test]
fn a_statefulset_charts_the_pods_its_selector_matches() {
    let fixture = Fixture::new();
    fixture.control(
        "workload-set.json",
        &json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"name":"db","namespace":"test","uid":"db-uid","resourceVersion":"1","generation":1},
            "spec":{"replicas":2,"selector":{"matchLabels":{"app":"db"}},"template":{"metadata":{"labels":{"app":"db"}},"spec":{"containers":[{"name":"db","image":"fixture:db"}]}}},
            "status":{"replicas":2,"readyReplicas":2,"currentReplicas":2,"updatedReplicas":2,"observedGeneration":1}}),
    );
    let pod = |name: &str, app: &str| {
        json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"test","uid":format!("{name}-uid"),"creationTimestamp":"2020-01-01T00:00:00Z","labels":{"app":app}},
            "spec":{"containers":[{"name":"db","image":"fixture:db","resources":{"limits":{"cpu":"1","memory":"1Gi"}}}]},"status":{"phase":"Running"}})
    };
    fixture.control(
        "related-pods.json",
        &json!([pod("db-0", "db"), pod("db-1", "db"), pod("other", "other")]),
    );
    let sample = |name: &str, app: &str| {
        json!({"metadata":{"name":name,"namespace":"test","labels":{"app":app}},"window":"30s",
            "containers":[{"name":"db","usage":{"cpu":"300m","memory":"512Mi"}}]})
    };
    fixture.control(
        "metrics.json",
        &json!([sample("db-0", "db"), sample("db-1", "db")]),
    );
    fixture.control("prometheus.json", &json!({"cpu":0.5,"memory":1024. * MIB}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:StatefulSets").unwrap();
    app.wait_state("text:db").unwrap();
    app.press("text:db").unwrap();
    app.wait_state("label:Usage history").unwrap();
    // metrics-server's sum now; both Pods' limits summed.
    wait_fragment(&mut app, "600m now");
    wait_fragment(&mut app, "limit 2 cores · peak 820m");
    wait_fragment(&mut app, "limit 2.0 GiB · peak 1.6 GiB");
    // One expression names exactly the selected Pods.
    let queries = queries(&fixture);
    assert!(
        queries
            .iter()
            .any(|q| q.contains("db-0%7Cdb-1") && !q.contains("other")),
        "{queries:?}"
    );
}

#[test]
fn a_node_charts_its_usage() {
    let fixture = Fixture::new();
    fixture.control("node-object.json",&json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"owned-node","uid":"owned-node-uid","resourceVersion":"n1"},"status":{"allocatable":{"cpu":"4","memory":"8Gi"},"conditions":[{"type":"Ready","status":"True"}]}}));
    fixture.control("prometheus.json", &json!({"cpu":1.5,"memory":2048. * MIB}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    app.press("text:owned-node").unwrap();
    app.wait_state("label:Usage history").unwrap();
    // Without metrics-server, "now" is the last sample; a Node has no limit.
    wait_fragment(&mut app, "1.5 cores now");
    wait_fragment(&mut app, "peak 2.46 cores");
    assert!(!app.screen().texts().join("\n").contains("limit "));
    assert!(
        queries(&fixture)
            .iter()
            .any(|q| q.contains("node%3D%22owned-node%22"))
    );
}

#[test]
fn off_in_settings_removes_history() {
    let fixture = fixture(json!({"cpu":0.25,"memory":300. * MIB}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect_pod(&mut app);
    app.wait_state("label:Usage history").unwrap();
    app.press("label:Settings").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    app.press("label:Settings Connections").unwrap();
    app.press("label:Edit Owned resource workflows").unwrap();
    // Auto names the Service it found.
    wait_fragment(&mut app, "monitoring/prometheus-operated:web");
    app.press("label:Usage history Off").unwrap();
    app.press("label:Save connection").unwrap();
    app.press("label:Close settings").unwrap();
    app.wait_for_gone("label:Usage history", Duration::from_secs(5))
        .unwrap();
    // The inspector is as it was without history: usage beside the limits.
    wait_fragment(&mut app, "300 MiB");
    assert!(!app.screen().matches("label:Usage range 1h").unwrap());
    // Nothing more is asked of Prometheus.
    let asked = queries(&fixture).len();
    app.wait(Duration::from_secs(3)).unwrap();
    assert_eq!(queries(&fixture).len(), asked);
}

#[test]
fn a_failing_prometheus_leaves_usage_as_it_was() {
    let fixture = Fixture::new();
    fixture.metric_pods(&[("db-0", "db")]);
    fixture.control(
        "workload-set.json",
        &json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"name":"db","namespace":"test","uid":"db-uid","resourceVersion":"1","generation":1},
            "spec":{"replicas":1,"selector":{"matchLabels":{"app":"db"}},"template":{"metadata":{"labels":{"app":"db"}},"spec":{"containers":[{"name":"db","image":"fixture:db"}]}}},
            "status":{"replicas":1,"readyReplicas":1,"currentReplicas":1,"updatedReplicas":1,"observedGeneration":1}}),
    );
    fixture.control(
        "metrics.json",
        &json!([{"metadata":{"name":"db-0","namespace":"test","labels":{"app":"db"}},"window":"30s",
            "containers":[{"name":"db","usage":{"cpu":"300m","memory":"512Mi"}}]}]),
    );
    fixture.control("prometheus.json", &json!({"fail":true}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:StatefulSets").unwrap();
    app.wait_state("text:db").unwrap();
    app.press("text:db").unwrap();
    // The plain Usage facts, as without Prometheus.
    app.wait_until("plain usage", Duration::from_secs(10), |s| {
        let texts = s.texts();
        texts.contains(&"Usage") && texts.iter().filter(|t| **t == "300m").count() >= 2
    })
    .unwrap();
    // Detection ran and found nothing that answers.
    app.wait_until("probe", Duration::from_secs(10), |_| {
        fixture
            .requests()
            .iter()
            .any(|r| r["path"].as_str().is_some_and(|p| p.contains("vector")))
    })
    .unwrap();
    app.wait(Duration::from_secs(2)).unwrap();
    assert!(!app.screen().matches("label:Usage history").unwrap());
    assert!(!app.screen().matches("label:Usage range 1h").unwrap());
}

#[test]
fn a_deployment_charts_its_pods_beside_their_current_sum() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "legacy-object.json",
        &json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Deployment","resourceVersion":"1","generation":1},
            "spec":{"replicas":2,"selector":{"matchLabels":{"app":"owned"}},"template":{"metadata":{"labels":{"app":"owned"}},"spec":{"containers":[{"name":"app","image":"fixture:v1"}]}}},
            "status":{"replicas":2,"readyReplicas":2,"updatedReplicas":2,"availableReplicas":2,"observedGeneration":1}}),
    );
    // One Pod has no memory limit: the CPU limits are summed, memory has none.
    let pod = |name: &str, memory: Option<&str>| {
        let mut limits = json!({"cpu":"250m"});
        if let Some(memory) = memory {
            limits["memory"] = json!(memory);
        }
        json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"test","uid":format!("{name}-uid"),"creationTimestamp":"2020-01-01T00:00:00Z","labels":{"app":"owned"}},
            "spec":{"containers":[{"name":"app","image":"fixture:v1","resources":{"limits":limits}}]},"status":{"phase":"Running"}})
    };
    fixture.control(
        "related-pods.json",
        &json!([pod("owned-a", Some("256Mi")), pod("owned-b", None)]),
    );
    let sample = |name: &str| {
        json!({"metadata":{"name":name,"namespace":"test","labels":{"app":"owned","pod-template-hash":"x"}},"window":"30s",
            "containers":[{"name":"app","usage":{"cpu":"100m","memory":"200Mi"}}]})
    };
    fixture.control(
        "metrics.json",
        &json!([sample("owned-a"), sample("owned-b")]),
    );
    fixture.control("prometheus.json", &json!({"cpu":0.2,"memory":400. * MIB}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_state("label:Usage history").unwrap();
    wait_fragment(&mut app, "200m now");
    wait_fragment(&mut app, "limit 500m · peak 328m");
    wait_fragment(&mut app, "400 MiB now");
    let texts = app.screen().texts().join("\n");
    assert!(texts.contains("\npeak 656 MiB"), "{texts}");
    assert!(
        queries(&fixture)
            .iter()
            .any(|q| q.contains("owned-a%7Cowned-b"))
    );
}
