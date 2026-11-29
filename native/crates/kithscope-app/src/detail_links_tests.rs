//! Detail pages open what they name, in the actual TSX app against the owned
//! loopback API: the generic Pod page's volume and environment sources, and
//! the native Pod and Deployment page's links and chips. GET only.
use super::*;

/// A Pod naming a claim, ConfigMaps and Secrets in its volumes and
/// environment, an Event about it, and the objects it names.
fn sources_fixture(fixture: &Fixture) {
    let meta = |name: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"src-1","creationTimestamp":"2026-11-10T00:00:00Z"});
    fixture.control(
        "pod-sources.json",
        &json!({
            "pods":[{"apiVersion":"v1","kind":"Pod","metadata":meta("sourced"),
                "spec":{"containers":[{"name":"app","image":"fixture:owned",
                    "env":[{"name":"TOKEN","valueFrom":{"secretKeyRef":{"name":"creds","key":"token"}}},
                           {"name":"REGION","valueFrom":{"configMapKeyRef":{"name":"settings","key":"region"}}}]}],
                  "volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data-claim"}},
                             {"name":"conf","configMap":{"name":"app-config"}}]},
                "status":{"phase":"Running"}}],
            "configmaps":[{"apiVersion":"v1","kind":"ConfigMap","metadata":meta("app-config"),"data":{"mode":"fast"}}],
            "secrets":[{"apiVersion":"v1","kind":"Secret","metadata":meta("creds"),"type":"Opaque","data":{"token":"c2VjcmV0"}}],
            "persistentvolumeclaims":[{"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":meta("data-claim"),
                "spec":{"accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}},"status":{"phase":"Bound"}}]
        }),
    );
    let mut event = meta("sourced-event");
    event["uid"] = json!("owned-sourced-event-uid");
    fixture.control(
        "cluster-audit.json",
        &json!({"events":[{"apiVersion":"v1","kind":"Event","metadata":event,"type":"Normal","reason":"Started",
            "involvedObject":{"apiVersion":"v1","kind":"Pod","name":"sourced","namespace":"test","uid":"owned-sourced-uid"},
            "message":"Started fixture","count":1,"firstTimestamp":"2026-11-10T00:00:00Z","lastTimestamp":"2026-11-10T00:00:00Z",
            "source":{"component":"kubelet"}}]}),
    );
}

/// Opens the generic Pod page from the Event about it, on the Events list.
fn open_pod_page(app: &mut nsh_testing::Headless) {
    app.wait_state("text:sourced-event").unwrap();
    app.press("text:sourced-event").unwrap();
    app.wait_state("label:Open Object Pod/sourced").unwrap();
    app.press("label:Open Object Pod/sourced").unwrap();
    app.wait_state("label:Resource details Pod sourced")
        .unwrap();
}

/// The generic Pod page's volume and environment sources open their
/// ConfigMap, Secret and claim by name; no value is read.
#[test]
fn actual_tsx_generic_pod_page_opens_its_volume_and_environment_sources() {
    let fixture = Fixture::new();
    sources_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Events").unwrap();
    // The sidebar entry (Overview names Events too).
    app.press("label:Events >> nth=0").unwrap();
    for (link, opened) in [
        (
            "Open Source app-config",
            "Resource details ConfigMap app-config",
        ),
        (
            "Open TOKEN Secret creds / token",
            "Resource details Secret creds",
        ),
        (
            "Open Source data-claim",
            "Resource details PersistentVolumeClaim data-claim",
        ),
    ] {
        open_pod_page(&mut app);
        app.wait_state(&format!("label:{link}")).unwrap();
        app.press(&format!("label:{link}")).unwrap();
        app.wait_state(&format!("label:{opened}")).unwrap();
        app.press("label:Close resource inspector").unwrap();
    }
    let requests = fixture.requests();
    for path in [
        "/api/v1/namespaces/test/configmaps/app-config",
        "/api/v1/namespaces/test/secrets/creds",
        "/api/v1/namespaces/test/persistentvolumeclaims/data-claim",
    ] {
        assert!(
            requests.iter().any(|r| r["path"] == path),
            "{path} was read to open the link"
        );
    }
    assert!(requests.iter().all(|r| r["method"] == "GET"));
}

/// The native Pod page draws the inspector's links: Node, the controller
/// chain, account, environment source and claim; each opens in its own tab
/// and a failure stays beside its link.
#[test]
fn actual_native_pod_page_opens_what_it_names_in_its_own_tab() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"owned-rs","uid":"owned-rs-uid","controller":true}]},"spec":{"nodeName":"owned-node","serviceAccountName":"reader","containers":[{"name":"app","image":"fixture:owned","env":[{"name":"PASSWORD","valueFrom":{"secretKeyRef":{"name":"private-values","key":"password"}}}]}],"volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data-claim"}}]},"status":{"phase":"Running"}}));
    fixture.control("workloads-audit.json", &json!({"replicasets":[{"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"owned-rs","namespace":"test","uid":"owned-rs-uid","resourceVersion":"rs-rv"},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"owned"}}},"status":{"replicas":1,"readyReplicas":1}}]}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Pod · owned-legacy-resource")
        .unwrap();
    for link in [
        "Open Node owned-node",
        "Open Controlled by ReplicaSet owned-rs",
        "Open Service account reader",
        "Open PASSWORD Secret private-values / password",
        "Open Source data-claim",
    ] {
        app.wait_state(&format!("label:{link}")).unwrap();
    }
    // A kind this connection does not serve says so beside its link.
    app.press("label:Open Service account reader").unwrap();
    app.wait_state("text:ServiceAccount is not served on this connection.")
        .unwrap();
    app.press("label:Open Node owned-node").unwrap();
    app.wait_state("label:Work tab Node · owned-node").unwrap();
    app.wait_for_gone("label:Open Node owned-node", Duration::from_secs(10))
        .unwrap();
    // Back on the page, each owner in the chain opens too.
    app.press("label:Work tab Pod · owned-legacy-resource")
        .unwrap();
    app.wait_state("label:Open Controlled by ReplicaSet owned-rs")
        .unwrap();
    app.press("label:Open Controlled by ReplicaSet owned-rs")
        .unwrap();
    app.wait_state("label:Work tab ReplicaSet · owned-rs")
        .unwrap();
    let requests = fixture.requests();
    for path in [
        "/api/v1/nodes/owned-node",
        "/apis/apps/v1/namespaces/test/replicasets/owned-rs",
    ] {
        assert!(
            requests.iter().any(|r| r["path"] == path),
            "{path} was read to resolve the link"
        );
    }
    assert!(requests.iter().all(|r| r["method"] == "GET"));
}

/// The native Deployment page draws its selector as chips, an expression
/// kept whole in one.
#[test]
fn actual_native_deployment_page_selector_is_chips() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("legacy-object.json", &json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Deployment","resourceVersion":"1","generation":1},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"owned"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]}]},"template":{"metadata":{"labels":{"app":"owned","tier":"a"}},"spec":{"containers":[{"name":"app","image":"fixture:v1"}]}}},"status":{"replicas":1,"readyReplicas":1,"updatedReplicas":1,"availableReplicas":1,"observedGeneration":1}}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Work tab Deployment · owned-legacy-resource")
        .unwrap();
    // The inspector is hidden behind the page, so the chips are the page's.
    app.wait_state("text:tier in (a, b)").unwrap();
    app.wait_state("text:app=owned").unwrap();
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}
