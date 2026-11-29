//! Reviewed rollback, run-now and cordon operations against the owned
//! loopback API: a server dry-run review, then exactly one submit.
use super::{Fixture, connect, operation_fixture, wait_fragment};
use crate::test_wait::StateWait;
use serde_json::{Value, json};

/// Opens a generic list row's menu: select the row, then Shift+F10.
fn row_menu(app: &mut nsh_testing::Headless, name: &str) {
    app.press(&format!("text:{name}")).unwrap();
    app.press_key("shift+f10").unwrap();
}

fn writes(fixture: &Fixture, method: &str) -> Vec<Value> {
    fixture
        .requests()
        .into_iter()
        .filter(|r| r["method"] == method && !r["path"].as_str().unwrap().contains("dryRun=All"))
        .collect()
}

fn revision(name: &str, number: u32, image: &str) -> Value {
    json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{
        "name":name,"namespace":"test","uid":format!("{name}-uid"),"resourceVersion":format!("{name}-rv"),
        "creationTimestamp":"2026-11-14T00:00:00Z",
        "annotations":{"deployment.kubernetes.io/revision":number.to_string()},
        "ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"owned-operation","uid":"operation-uid","controller":true}]},
        "spec":{"template":{"metadata":{"labels":{"app":"owned","pod-template-hash":name}},"spec":{"containers":[{"name":"app","image":image}]}}}})
}

#[test]
fn a_deployment_rolls_back_to_a_chosen_earlier_revision_after_review() {
    let fixture = Fixture::new();
    let mut deploy = operation_fixture(&fixture);

    let mut history: Vec<_> = (1..=41)
        .map(|i| revision(&format!("owned-operation-v{i}"), i, "fixture:1"))
        .collect();
    history[0]["spec"]["template"]["spec"]["serviceAccountName"] = json!("batch-runner");
    deploy["metadata"]["annotations"] = json!({"deployment.kubernetes.io/revision":"41"});
    deploy["spec"]["template"]["spec"]["containers"][0]["image"] = json!("fixture:1");
    fixture.control("operations-deployment.json", &deploy);
    fixture.control("related-rs.json", &json!(history));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-operation").unwrap();
    app.press("label:Actions for owned-operation").unwrap();
    app.press("text:Roll back").unwrap();
    // Earlier revisions only, newest first; the current one is not offered.
    app.wait_state("label:Roll back to Revision 40").unwrap();
    assert!(
        !app.screen()
            .matches("label:Roll back to Revision 41")
            .unwrap()
    );
    app.press("label:Older revisions").unwrap();
    app.wait_state("label:Roll back to Revision 1").unwrap();
    app.press("label:Roll back to Revision 1").unwrap();
    app.press("text:Review roll back").unwrap();
    wait_fragment(&mut app, "Pod template from revision 1: fixture:1");
    assert!(
        writes(&fixture, "PATCH").is_empty(),
        "review sends only a dry run"
    );
    wait_fragment(&mut app, "serviceAccountName: — → batch-runner");
    app.press("label:Roll back").unwrap();
    wait_fragment(&mut app, "requested for");
    assert_eq!(writes(&fixture, "PATCH").len(), 1);
    let applied: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.state.join("operations-deployment.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        applied["spec"]["template"]["spec"]["containers"][0]["image"],
        "fixture:1"
    );
    assert!(
        applied["spec"]["template"]["metadata"]["labels"]
            .get("pod-template-hash")
            .is_none(),
        "the controller's hash label is not copied back"
    );
}

#[test]
fn a_cronjob_runs_now_as_a_named_job_after_review() {
    let fixture = Fixture::new();
    fixture.control(
        "cronjob.json",
        &json!({"apiVersion":"batch/v1","kind":"CronJob","metadata":{"name":"nightly-report","namespace":"test","uid":"cron-uid","resourceVersion":"cron-rv"},
            "spec":{"schedule":"0 2 * * *","jobTemplate":{"spec":{"template":{"spec":{"restartPolicy":"Never","containers":[{"name":"report","image":"fixture:report"}]}}}}}}),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:CronJobs").unwrap();
    app.wait_state("text:nightly-report").unwrap();
    row_menu(&mut app, "nightly-report");
    app.press("text:Run now").unwrap();
    app.wait_state("label:Job name").unwrap();
    let name = app
        .screen()
        .input_text("label:Job name")
        .unwrap()
        .unwrap()
        .to_owned();
    assert!(name.starts_with("nightly-report-manual-"));
    app.clear("label:Job name").unwrap();
    app.type_text("label:Job name", &"a".repeat(64)).unwrap();
    assert!(!app.screen().enabled("label:Review run now").unwrap());
    assert!(writes(&fixture, "POST").is_empty());
    app.clear("label:Job name").unwrap();
    let name = "nightly-report-manual-payments-eu";
    app.type_text("label:Job name", name).unwrap();
    app.press("text:Review run now").unwrap();
    wait_fragment(
        &mut app,
        &format!("Creates Job {name} from this CronJob's template."),
    );
    assert!(
        writes(&fixture, "POST").is_empty(),
        "review sends only a dry run"
    );
    app.press("label:Back").unwrap();
    assert_eq!(
        app.screen().input_text("label:Job name").unwrap(),
        Some(name)
    );
    app.press("text:Review run now").unwrap();
    app.wait_state("label:Run now").unwrap();
    app.press("label:Run now").unwrap();
    wait_fragment(&mut app, "requested for");
    let posts = writes(&fixture, "POST");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["body"]["metadata"]["name"], name);
    assert_eq!(
        posts[0]["body"]["spec"]["template"]["spec"]["containers"][0]["image"],
        "fixture:report"
    );
}

#[test]
fn a_node_cordons_and_uncordons_after_review() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap_or(());
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    row_menu(&mut app, "owned-node");
    app.press("text:Cordon").unwrap();
    app.wait_state("label:Cordon").unwrap();
    wait_fragment(&mut app, "No new Pods schedule on this Node");
    assert!(writes(&fixture, "PATCH").is_empty());
    app.press("label:Cordon").unwrap();
    wait_fragment(&mut app, "requested for");
    assert!(!app.screen().matches("text:Done").unwrap());
    let node: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.state.join("node-object.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(node["spec"]["unschedulable"], true);
    app.wait_state("text:Ready · Cordoned").unwrap();
    // Opened again, the same action offers Uncordon.
    row_menu(&mut app, "owned-node");
    app.press("text:Uncordon").unwrap();
    app.wait_state("label:Uncordon").unwrap();
}

#[test]
fn an_inspector_offers_the_rows_reviewed_actions_in_its_header() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap_or(());
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    app.press("text:owned-node").unwrap();
    app.wait_state("label:Resource actions").unwrap();
    app.press("label:Resource actions").unwrap();
    app.wait_state("role:option[Drain]").unwrap();
    app.press("role:option[Cordon]").unwrap();
    app.wait_state("label:Cordon").unwrap();
    app.press("text:Cancel").unwrap();
    assert!(writes(&fixture, "PATCH").is_empty());
}

#[test]
fn an_accepted_change_refreshes_the_open_inspector() {
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap_or(());
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    app.press("text:owned-node").unwrap();
    wait_fragment(&mut app, "Schedulable");
    app.press("label:Resource actions").unwrap();
    app.press("role:option[Cordon]").unwrap();
    wait_fragment(&mut app, "No new Pods schedule on this Node");
    app.press("label:Cordon").unwrap();
    wait_fragment(&mut app, "requested for");
    assert!(!app.screen().matches("text:Done").unwrap());
    // The inspector reads the Node again: it is cordoned now.
    app.wait_until(
        "inspector refreshed",
        std::time::Duration::from_secs(10),
        |s| !s.texts().join("\n").contains("Schedulable"),
    )
    .unwrap();
}

fn node_pod(name: &str, owner: Option<&str>) -> Value {
    let mut pod = json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"test","uid":format!("{name}-uid"),"resourceVersion":format!("{name}-rv")},
        "spec":{"nodeName":"owned-node","containers":[{"name":"app","image":"fixture:app"}]},"status":{"phase":"Running"}});
    if let Some(kind) = owner {
        pod["metadata"]["ownerReferences"] = json!([{"apiVersion":"apps/v1","kind":kind,"name":"owner","uid":format!("{kind}-uid"),"controller":true}]);
    }
    pod
}

/// Opens Drain from the fixture Node's row menu.
fn open_drain(app: &mut nsh_testing::Headless) {
    app.press("label:Cluster").unwrap_or(());
    app.press("label:Nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    row_menu(app, "owned-node");
    app.press("text:Drain").unwrap();
    app.wait_state("text:Review drain").unwrap();
}

fn evictions(fixture: &Fixture) -> Vec<Value> {
    writes(fixture, "POST")
        .into_iter()
        .filter(|r| r["path"].as_str().unwrap().ends_with("/eviction"))
        .collect()
}

#[test]
fn a_node_drain_reviews_evictions_skips_and_blockers_then_drains_once() {
    let fixture = Fixture::new();
    fixture.control(
        "node-pods.json",
        &json!([
            node_pod("web-1", Some("ReplicaSet")),
            node_pod("agent", Some("DaemonSet")),
            node_pod("loose", None),
            node_pod("web-2", Some("ReplicaSet")),
        ]),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_drain(&mut app);
    assert!(app.screen().matches("text:Drain owned-node").unwrap());
    assert!(app.screen().matches("label:Skip DaemonSet Pods").unwrap());
    app.press("text:Review drain").unwrap();
    // The Pod without a controller is listed, and blocks until allowed.
    wait_fragment(&mut app, "Evicts 3 Pods");
    let texts = app.screen().texts().join("\n");
    for fragment in [
        "Cordons the Node",
        "test/loose",
        "test/web-1",
        "test/web-2",
        "Skips 1",
        "test/agent",
        "DaemonSet",
        "test/loose: unmanaged Pod requires explicit authorization.",
    ] {
        assert!(texts.contains(fragment), "{fragment} in {texts}");
    }
    assert!(!app.screen().enabled("label:Drain").unwrap());
    // Changing an option clears the blocker.
    app.press("text:Back").unwrap();
    app.wait_state("label:Evict Pods without a controller")
        .unwrap();
    app.press("label:Evict Pods without a controller").unwrap();
    app.wait_state("text:Review drain").unwrap();
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("requires explicit authorization"),
        "going back clears the review"
    );
    app.press("text:Review drain").unwrap();
    wait_fragment(&mut app, "Evicts 3 Pods");
    assert!(
        !app.screen()
            .texts()
            .join("\n")
            .contains("requires explicit authorization")
    );
    assert!(app.screen().enabled("label:Drain").unwrap());
    assert!(
        writes(&fixture, "PATCH").is_empty() && writes(&fixture, "POST").is_empty(),
        "review sends only reads and dry runs"
    );
    app.press("label:Drain").unwrap();
    wait_fragment(&mut app, "Drained");
    wait_fragment(&mut app, "Evicted 3 of 3 · 3 terminated");
    assert_eq!(writes(&fixture, "PATCH").len(), 1, "one cordon");
    let evicted: Vec<_> = evictions(&fixture)
        .iter()
        .map(|r| r["body"]["metadata"]["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(evicted, ["loose", "web-1", "web-2"], "one eviction per Pod");
    assert!(writes(&fixture, "DELETE").is_empty());
    let node: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.state.join("node-object.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(node["spec"]["unschedulable"], true);
    app.press("text:Done").unwrap();
    app.wait_until("dialog closed", std::time::Duration::from_secs(5), |s| {
        !s.matches("text:Drain owned-node").unwrap_or(true)
    })
    .unwrap();
}

#[test]
fn a_disruption_budget_blocks_the_drain_without_forcing() {
    let fixture = Fixture::new();
    fixture.control(
        "node-pods.json",
        &json!([node_pod("web-1", Some("ReplicaSet"))]),
    );
    fixture.control("drain-pdb", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_drain(&mut app);
    app.press("text:Review drain").unwrap();
    wait_fragment(&mut app, "Evicts 1 Pod");
    app.press("label:Drain").unwrap();
    wait_fragment(&mut app, "Blocked by a disruption budget");
    wait_fragment(&mut app, "Stopped");
    assert!(app.screen().matches("text:Done").unwrap());
    assert!(evictions(&fixture).is_empty(), "no eviction was accepted");
    assert!(writes(&fixture, "DELETE").is_empty(), "never forced");
    assert_eq!(writes(&fixture, "PATCH").len(), 1);
}

#[test]
fn stop_cancels_a_running_drain_and_evicts_nothing_more() {
    let fixture = Fixture::new();
    fixture.control(
        "node-pods.json",
        &json!([
            node_pod("web-1", Some("ReplicaSet")),
            node_pod("web-2", Some("ReplicaSet"))
        ]),
    );
    fixture.control("drain-keep", &json!(true));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_drain(&mut app);
    app.press("text:Review drain").unwrap();
    wait_fragment(&mut app, "Evicts 2 Pods");
    app.press("label:Drain").unwrap();
    // web-1 is evicted but keeps running; the drain waits for it.
    wait_fragment(&mut app, "Evicted 1 of 2 · 0 terminated");
    app.press("text:Stop").unwrap();
    wait_fragment(&mut app, "Stopped");
    assert!(app.screen().texts().join("\n").contains("Not evicted"));
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert_eq!(evictions(&fixture).len(), 1, "nothing more after Stop");
    assert!(writes(&fixture, "DELETE").is_empty());
    app.press("text:Done").unwrap();
}
