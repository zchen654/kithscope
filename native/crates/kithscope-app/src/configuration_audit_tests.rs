//! The Configuration section's per-kind columns and detail pages in the
//! actual TSX app against the owned loopback API.
use super::*;

/// Owned ConfigMaps, autoscalers, budgets, quotas and limit ranges; the
/// fixture's Secret `private-values` is served as before.
fn configuration_fixture(fixture: &Fixture) {
    let meta = |name: &str, created: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"conf-1","creationTimestamp":created});
    fixture.control(
        "configuration-audit.json",
        &json!({
            "configmaps":[
                {"apiVersion":"v1","kind":"ConfigMap","metadata":meta("app-settings","2026-11-10T00:00:00Z"),"data":{"app.conf":"x".repeat(1536),"mode":"blue-green-value"}},
                {"apiVersion":"v1","kind":"ConfigMap","metadata":meta("feature-flags","2026-11-11T00:00:00Z"),"data":{"flags":"on"},"immutable":true},
                {"apiVersion":"v1","kind":"ConfigMap","metadata":meta("empty-settings","2026-11-12T00:00:00Z")}
            ],
            "horizontalpodautoscalers":[
                {"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","metadata":meta("web-hpa","2026-11-10T00:00:00Z"),
                 "spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"web"},"minReplicas":2,"maxReplicas":10,
                    "metrics":[{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":70}}}]},
                 "status":{"currentReplicas":3,"desiredReplicas":5,"currentMetrics":[{"type":"Resource","resource":{"name":"cpu","current":{"averageUtilization":91}}}],
                    "conditions":[{"type":"AbleToScale","status":"True"},{"type":"ScalingActive","status":"True"}]}}
            ],
            "poddisruptionbudgets":[
                {"apiVersion":"policy/v1","kind":"PodDisruptionBudget","metadata":meta("web-pdb","2026-11-10T00:00:00Z"),
                 "spec":{"minAvailable":2,"selector":{"matchLabels":{"app":"web"}}},
                 "status":{"disruptionsAllowed":0,"currentHealthy":1,"desiredHealthy":2,"expectedPods":2,
                    "conditions":[{"type":"DisruptionAllowed","status":"False","reason":"InsufficientPods"}]}}
            ],
            "resourcequotas":[
                {"apiVersion":"v1","kind":"ResourceQuota","metadata":meta("compute","2026-11-10T00:00:00Z"),
                 "spec":{"hard":{"requests.cpu":"4","pods":"10"}},
                 "status":{"hard":{"requests.cpu":"4","pods":"10"},"used":{"requests.cpu":"3800m","pods":"3"}}}
            ],
            "limitranges":[
                {"apiVersion":"v1","kind":"LimitRange","metadata":meta("defaults","2026-11-10T00:00:00Z"),
                 "spec":{"limits":[{"type":"Container","default":{"cpu":"500m"},"defaultRequest":{"cpu":"100m"},"max":{"cpu":"2"}},
                                   {"type":"PersistentVolumeClaim","max":{"storage":"10Gi"}}]}}
            ]
        }),
    );
}
fn order(app: &nsh_testing::Headless, names: &[&str]) -> bool {
    let texts = app.screen().texts();
    let at: Vec<Option<usize>> = names
        .iter()
        .map(|n| texts.iter().position(|t| t == n))
        .collect();
    at.iter().all(Option::is_some) && at.windows(2).all(|w| w[0] < w[1])
}

/// Each Configuration list shows its kind's columns; Size sorts by bytes;
/// detail pages lead with their facts and tables, Secret and ConfigMap values
/// never appear, and every request is a GET.
#[test]
fn actual_tsx_configuration_lists_show_per_kind_columns_sort_and_detail_pages() {
    let fixture = Fixture::new();
    configuration_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Configuration").unwrap();
    app.wait_state("label:ConfigMaps").unwrap();
    app.press("label:ConfigMaps").unwrap();
    app.wait_state("text:1.5 KiB").unwrap();
    shows_all(
        &app,
        &[
            "Keys",
            "Size",
            "Immutable",
            "Age",
            "app-settings",
            "2",
            "2 B",
            "0 B",
            "Yes",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );
    // Size sorts by bytes: 0 B, 2 B, 1.5 KiB; then the other way round.
    app.press("id:sort:size").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !order(&app, &["empty-settings", "feature-flags", "app-settings"]) {
        assert!(Instant::now() < deadline, "ascending by size");
        app.wait(Duration::from_millis(50)).unwrap();
    }
    app.press("id:sort:size").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !order(&app, &["app-settings", "feature-flags", "empty-settings"]) {
        assert!(Instant::now() < deadline, "descending by size");
        app.wait(Duration::from_millis(50)).unwrap();
    }
    // The ConfigMap leads with its key count and size, then its keys.
    app.press("text:app-settings").unwrap();
    wait_fragment(&mut app, "app.conf");
    shows_all(&app, &["Configuration", "Keys", "1.5 KiB", "mode", "16 B"]);
    assert!(!app.screen().texts().join("\n").contains("blue-green-value"));
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Secrets").unwrap();
    app.wait_state("text:private-values").unwrap();
    shows_all(&app, &["Type", "Keys", "Opaque", "3"]);
    app.press("text:private-values").unwrap();
    wait_fragment(&mut app, "password");
    shows_all(&app, &["Configuration", "21 B", "binary", "other"]);
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("secret-resource-value")
    );
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Horizontal Pod autoscalers").unwrap();
    app.wait_state("text:Deployment/web").unwrap();
    shows_all(
        &app,
        &[
            "Target",
            "Metrics",
            "Replicas",
            "Healthy",
            "cpu 91%/70%",
            "3→5 · 2–10",
        ],
    );
    app.press("text:web-hpa").unwrap();
    app.wait_state("text:Scaling").unwrap();
    wait_fragment(&mut app, "91%");
    shows_all(&app, &["Min replicas", "3 → 5", "70%", "AbleToScale"]);
    app.wait_state("label:Open Target Deployment/web").unwrap();
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Pod disruption budgets").unwrap();
    app.wait_state("text:web-pdb").unwrap();
    shows_all(
        &app,
        &[
            "Min available",
            "Allowed disruptions",
            "Healthy",
            "Selector",
            "1/2",
            "app=web",
        ],
    );
    app.press("text:web-pdb").unwrap();
    app.wait_state("text:Budget").unwrap();
    shows_all(&app, &["1 of 2", "Expected Pods", "DisruptionAllowed"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Resource quotas").unwrap();
    app.wait_state("text:requests.cpu 3800m/4 · 95%").unwrap();
    shows_all(&app, &["Usage", "Resources", "Scope"]);
    app.press("text:compute").unwrap();
    app.wait_state("text:Near or at limit").unwrap();
    shows_all(&app, &["% used", "3800m / 4", "95%", "30%", "pods"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Limit ranges").unwrap();
    app.wait_state("text:Container, PVC").unwrap();
    shows_all(
        &app,
        &["Types", "Default limits", "cpu 500m", "cpu 2, storage 10Gi"],
    );
    app.press("text:defaults").unwrap();
    app.wait_state("text:Container limits").unwrap();
    shows_all(
        &app,
        &[
            "Default request",
            "100m",
            "Default limit",
            "500m",
            "PVC limits",
            "10Gi",
        ],
    );
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "Configuration lists and details only read"
    );
}
