//! Argo CD Applications and Flux Kustomizations in the generic list and
//! inspector, and their reviewed controller patches, against the owned
//! loopback API: a server dry run on review, then exactly one submit.
use super::{Fixture, connect, scope, wait_fragment};
use crate::test_wait::StateWait;
use serde_json::{Value, json};
use std::time::Duration;

const SHA: &str = "4f0c2a91d3b6e7f8a9b0c1d2e3f4a5b6c7d8e9f0";

fn gitops_fixture(fixture: &Fixture) {
    fixture.control(
        "argo-app.json",
        &json!({"apiVersion":"argoproj.io/v1alpha1","kind":"Application",
            "metadata":{"name":"owned-app","namespace":"test","uid":"owned-app-uid","resourceVersion":"app-rv","generation":2},
            "spec":{"project":"default","source":{"repoURL":"https://git.invalid/owned.git","path":"app","targetRevision":"main"},"destination":{"namespace":"test"}},
            "status":{"sync":{"status":"Synced","revision":SHA},"health":{"status":"Healthy"},
                "operationState":{"phase":"Succeeded","message":"successfully synced (all tasks run)","finishedAt":"2026-11-17T00:00:00Z"},
                "conditions":[{"type":"SyncError","message":"Owned sync condition"}],
                "resources":[
                    {"group":"sample.io","version":"v1","kind":"Widget","namespace":"test","name":"one","status":"Synced","health":{"status":"Healthy"}},
                    {"group":"apps","version":"v1","kind":"Deployment","namespace":"test","name":"web","status":"OutOfSync","health":{"status":"Missing"}}]}}),
    );
    fixture.control(
        "flux-ks.json",
        &json!({"apiVersion":"kustomize.toolkit.fluxcd.io/v1","kind":"Kustomization",
            "metadata":{"name":"owned-sync","namespace":"test","uid":"owned-sync-uid","resourceVersion":"ks-rv","generation":1,"annotations":{"keep":"untouched"}},
            "spec":{"interval":"10m","path":"./app","prune":true,"sourceRef":{"kind":"GitRepository","name":"owned"},"suspend":false},
            "status":{"lastAppliedRevision":format!("main@sha1:{SHA}"),"lastHandledReconcileAt":"2026-11-17T00:00:00Z",
                "conditions":[{"type":"Ready","status":"True","reason":"ReconciliationSucceeded","message":"Applied revision: main@sha1:4f0c2a9. Next run in 10m."}],
                "inventory":{"entries":[{"id":"test_one_sample.io_Widget","v":"v1"}]}}}),
    );
}

/// Lists a custom kind from the sidebar in the fixture's namespace.
fn list(app: &mut nsh_testing::Headless, label: &str, row: &str) {
    if !app.screen().matches(&format!("label:{label}")).unwrap() {
        app.press("label:Custom resources").unwrap();
    }
    app.wait_state(&format!("label:{label}")).unwrap();
    app.press(&format!("label:{label}")).unwrap();
    scope(app, "test");
    app.wait_state(&format!("text:{row}")).unwrap();
}

/// Opens a generic list row's menu: select the row, then Shift+F10.
fn row_menu(app: &mut nsh_testing::Headless, name: &str) {
    app.press(&format!("text:{name}")).unwrap();
    app.press_key("shift+f10").unwrap();
}

fn patches(fixture: &Fixture, dry: bool) -> Vec<Value> {
    fixture
        .requests()
        .into_iter()
        .filter(|r| {
            r["method"] == "PATCH" && r["path"].as_str().unwrap().contains("dryRun=All") == dry
        })
        .collect()
}

fn stored(fixture: &Fixture, name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(fixture.state.join(name)).unwrap()).unwrap()
}

#[test]
fn gitops_rows_and_inspectors_show_sync_reconciliation_and_open_managed_resources() {
    let fixture = Fixture::new();
    gitops_fixture(&fixture);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    list(&mut app, "Applications", "owned-app");
    wait_fragment(&mut app, "Synced · 4f0c2a9");
    app.wait_state("text:Healthy").unwrap();
    app.press("text:owned-app").unwrap();
    app.wait_state("text:Managed resources").unwrap();
    // Sync leads: status, health, the full revision and the last operation.
    wait_fragment(&mut app, SHA);
    wait_fragment(&mut app, "Succeeded · successfully synced (all tasks run)");
    app.wait_state("text:Target revision").unwrap();
    // Then the conditions, then the managed resources with Argo CD's state.
    wait_fragment(&mut app, "Owned sync condition");
    wait_fragment(&mut app, "test · OutOfSync · Missing");
    wait_fragment(&mut app, "Not served by this cluster");
    assert!(
        !app.screen()
            .enabled("label:Managed Deployment / test / web")
            .unwrap(),
        "an unserved kind does not open"
    );
    app.press("label:Managed Widget / test / one").unwrap();
    wait_fragment(&mut app, "owned-widget-uid");
    app.wait_state("label:Resource details Widget one").unwrap();

    list(&mut app, "Kustomizations", "owned-sync");
    wait_fragment(
        &mut app,
        "main@sha1:4f0c2a9 · Applied revision: main@sha1:4f0c2a9",
    );
    app.press("text:owned-sync").unwrap();
    app.wait_state("text:Reconciliation").unwrap();
    wait_fragment(&mut app, "True · ReconciliationSucceeded");
    wait_fragment(&mut app, &format!("main@sha1:{SHA}"));
    app.wait_state("label:Managed Widget / test / one").unwrap();
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "lists, inspectors and managed resources only read"
    );
}

#[test]
fn argo_sync_with_prune_and_hard_refresh_review_then_submit_once() {
    let fixture = Fixture::new();
    gitops_fixture(&fixture);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    list(&mut app, "Applications", "owned-app");
    row_menu(&mut app, "owned-app");
    app.wait_state("text:Sync").unwrap();
    app.press("text:Sync").unwrap();
    app.wait_state("label:Prune").unwrap();
    let checked = |app: &nsh_testing::Headless| {
        app.screen()
            .accessibility_state("label:Prune")
            .unwrap()
            .checked
    };
    assert_eq!(
        checked(&app),
        Some(nsh_core::Checked::False),
        "Prune is off by default"
    );
    app.press("label:Prune").unwrap();
    app.wait_until("Prune checked", Duration::from_secs(5), |screen| {
        screen
            .accessibility_state("label:Prune")
            .is_ok_and(|s| s.checked == Some(nsh_core::Checked::True))
    })
    .unwrap();
    app.press("text:Review sync").unwrap();
    wait_fragment(&mut app, "Request Argo CD sync · Prune");
    assert!(
        patches(&fixture, false).is_empty(),
        "review sends only a dry run"
    );
    assert_eq!(patches(&fixture, true).len(), 1);
    app.press("label:Sync").unwrap();
    wait_fragment(&mut app, "Sync requested for");
    let sent = patches(&fixture, false);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], patches(&fixture, true)[0]["body"]);
    assert!(
        sent[0]["path"]
            .as_str()
            .unwrap()
            .starts_with("/apis/argoproj.io/v1alpha1/namespaces/test/applications/owned-app?")
    );
    assert_eq!(
        sent[0]["body"][0],
        json!({"op":"test","path":"/metadata/uid","value":"owned-app-uid"})
    );
    let app_object = stored(&fixture, "argo-app.json");
    assert_eq!(app_object["operation"]["sync"]["prune"], true);
    assert!(app_object["operation"]["sync"].get("revision").is_none());
    assert!(!app.screen().matches("text:Done").unwrap());

    row_menu(&mut app, "owned-app");
    app.press("role:menuitem[Refresh]").unwrap();
    app.wait_state("label:Hard refresh").unwrap();
    app.press("label:Hard refresh").unwrap();
    app.press("text:Review refresh").unwrap();
    wait_fragment(&mut app, "Request Argo CD refresh · Hard refresh");
    assert_eq!(patches(&fixture, false).len(), 1);
    app.press("label:Refresh").unwrap();
    wait_fragment(&mut app, "Refresh requested for");
    assert_eq!(patches(&fixture, false).len(), 2);
    assert_eq!(
        stored(&fixture, "argo-app.json")["metadata"]["annotations"]["argocd.argoproj.io/refresh"],
        "hard"
    );
}

#[test]
fn flux_reconcile_then_suspend_and_resume_follow_state() {
    let fixture = Fixture::new();
    gitops_fixture(&fixture);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    list(&mut app, "Kustomizations", "owned-sync");
    row_menu(&mut app, "owned-sync");
    app.wait_state("text:Reconcile").unwrap();
    assert!(!app.screen().matches("text:Resume").unwrap());
    app.press("text:Reconcile").unwrap();
    wait_fragment(&mut app, "Request Flux reconciliation");
    assert!(
        patches(&fixture, false).is_empty(),
        "review sends only a dry run"
    );
    app.press("label:Reconcile").unwrap();
    wait_fragment(&mut app, "Reconcile requested for");
    let sent = patches(&fixture, false);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], patches(&fixture, true)[0]["body"]);
    let object = stored(&fixture, "flux-ks.json");
    assert!(object["metadata"]["annotations"]["reconcile.fluxcd.io/requestedAt"].is_string());
    assert_eq!(object["metadata"]["annotations"]["keep"], "untouched");
    assert!(!app.screen().matches("text:Done").unwrap());

    row_menu(&mut app, "owned-sync");
    app.press("text:Suspend").unwrap();
    wait_fragment(&mut app, "Suspend Flux resource");
    app.press("label:Suspend").unwrap();
    wait_fragment(&mut app, "Suspend requested for");
    assert_eq!(stored(&fixture, "flux-ks.json")["spec"]["suspend"], true);
    assert!(!app.screen().matches("text:Done").unwrap());
    app.press("label:Refresh list").unwrap();
    app.wait_state("text:Suspended").unwrap();

    // The row and the inspector header now offer Resume.
    row_menu(&mut app, "owned-sync");
    app.wait_state("text:Resume").unwrap();
    app.press_key("escape").unwrap();
    app.press("text:owned-sync").unwrap();
    app.wait_state("text:Reconciliation").unwrap();
    app.wait_state("label:Resource actions").unwrap();
    app.press("label:Resource actions").unwrap();
    app.wait_state("role:option[Resume]").unwrap();
    app.press("role:option[Resume]").unwrap();
    wait_fragment(&mut app, "Resume Flux resource");
    app.press("label:Resume").unwrap();
    wait_fragment(&mut app, "Resume requested for");
    assert_eq!(stored(&fixture, "flux-ks.json")["spec"]["suspend"], false);
    assert_eq!(patches(&fixture, false).len(), 3);
}

#[test]
fn a_failed_gitops_apply_keeps_the_dialog_and_never_resubmits() {
    let fixture = Fixture::new();
    gitops_fixture(&fixture);
    fixture.control("gitops-fail", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    list(&mut app, "Kustomizations", "owned-sync");
    row_menu(&mut app, "owned-sync");
    app.press("text:Reconcile").unwrap();
    wait_fragment(&mut app, "Request Flux reconciliation");
    app.press("label:Reconcile").unwrap();
    wait_fragment(&mut app, "Access denied by Kubernetes RBAC");
    // The dialog stays with its message; its spent review offers no submit.
    app.wait_state("label:Reconcile Kustomization").unwrap();
    app.wait_state("text:Done").unwrap();
    assert!(!app.screen().matches("label:Reconcile").unwrap());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        patches(&fixture, false).len(),
        1,
        "one attempt, never retried"
    );
    assert!(
        stored(&fixture, "flux-ks.json")["metadata"]["annotations"]
            .get("reconcile.fluxcd.io/requestedAt")
            .is_none()
    );
}
