//! The Workloads audit through the actual TSX workflow on the owned loopback
//! API: per-kind list columns, a computed sort, and detail pages that lead with
//! their facts and open the resources they name. Every request is a GET.
use super::{Fixture, connect, position, shows_all, wait_fragment};
use crate::test_wait::StateWait;
use serde_json::{Value, json};
use std::time::Duration;

fn meta(name: &str, created: &str) -> Value {
    json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"wl-1","creationTimestamp":created,"generation":1})
}
fn template(image: &str) -> Value {
    json!({"metadata":{"labels":{"app":"web"}},"spec":{"containers":[{"name":"app","image":image,
        "ports":[{"name":"http","containerPort":8080}],"resources":{"requests":{"cpu":"250m"}}}]}})
}
/// Owned workload objects for the per-kind columns and detail pages.
fn workloads_fixture(fixture: &Fixture) {
    let owned = |mut m: Value, kind: &str, name: &str| {
        m["ownerReferences"] = json!([{"apiVersion":if kind=="CronJob"{"batch/v1"}else{"apps/v1"},"kind":kind,"name":name,"uid":format!("owned-{name}-uid"),"controller":true}]);
        m
    };
    fixture.control(
        "workloads-audit.json",
        &json!({
            "replicasets":[
                {"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":owned(meta("web-7d9f","2026-11-10T00:00:00Z"),"Deployment","web"),
                    "spec":{"replicas":3,"selector":{"matchLabels":{"app":"web"}},"template":template("fixture:web-2")},
                    "status":{"replicas":3,"fullyLabeledReplicas":3,"readyReplicas":2,"availableReplicas":2,"observedGeneration":1}},
                {"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":owned(meta("web-old","2026-11-01T00:00:00Z"),"Deployment","web"),
                    "spec":{"replicas":0,"selector":{"matchLabels":{"app":"web"}},"template":template("fixture:web-1")},
                    "status":{"replicas":0,"observedGeneration":1}}
            ],
            "statefulsets":[{"apiVersion":"apps/v1","kind":"StatefulSet","metadata":meta("db","2026-11-09T00:00:00Z"),
                "spec":{"replicas":3,"serviceName":"db-headless","updateStrategy":{"type":"RollingUpdate","rollingUpdate":{"partition":1}},
                    "selector":{"matchLabels":{"app":"db"}},"template":template("fixture:db"),
                    "volumeClaimTemplates":[{"metadata":{"name":"data"},"spec":{"storageClassName":"fast","accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"10Gi"}}}}]},
                "status":{"replicas":3,"readyReplicas":3,"currentReplicas":3,"updatedReplicas":3,"availableReplicas":3,"currentRevision":"db-1","updateRevision":"db-1","observedGeneration":1}}],
            "daemonsets":[{"apiVersion":"apps/v1","kind":"DaemonSet","metadata":meta("agent","2026-11-08T00:00:00Z"),
                "spec":{"selector":{"matchLabels":{"app":"agent"}},"template":{"metadata":{"labels":{"app":"agent"}},"spec":{"nodeSelector":{"kubernetes.io/os":"linux"},"tolerations":[{"operator":"Exists"}],"containers":[{"name":"agent","image":"fixture:agent"}]}}},
                "status":{"desiredNumberScheduled":4,"currentNumberScheduled":4,"numberReady":3,"updatedNumberScheduled":4,"numberAvailable":3,"observedGeneration":1}}],
            "jobs":[{"apiVersion":"batch/v1","kind":"Job","metadata":owned(meta("nightly-29","2026-11-13T00:00:00Z"),"CronJob","nightly"),
                "spec":{"completions":5,"parallelism":2,"template":template("fixture:batch")},
                "status":{"succeeded":5,"startTime":"2026-11-13T01:00:00Z","completionTime":"2026-11-13T01:02:03Z",
                    "conditions":[{"type":"Complete","status":"True"}]}}],
            "cronjobs":[{"apiVersion":"batch/v1","kind":"CronJob","metadata":meta("nightly","2026-11-01T00:00:00Z"),
                "spec":{"schedule":"*/5 * * * *","jobTemplate":{"spec":{"template":template("fixture:batch")}}},
                "status":{"lastScheduleTime":"2026-11-13T01:00:00Z","lastSuccessfulTime":"2026-11-13T01:02:03Z"}}]
        }),
    );
}

/// Each generic Workloads list shows its kind's columns and Age instead of
/// one Details summary; Ready sorts by value; detail pages lead with their
/// facts and tables and open the owner they name.
#[test]
fn actual_tsx_workload_lists_show_per_kind_columns_sort_and_open_owners() {
    let fixture = Fixture::new();
    workloads_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:ReplicaSets").unwrap();
    app.wait_state("text:web-7d9f").unwrap();
    app.wait_state("text:2/3").unwrap();
    shows_all(
        &app,
        &[
            "Ready",
            "Owner",
            "Images",
            "Age",
            "0/0",
            "web",
            "fixture:web-2",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );
    assert!(position(&app, "web-7d9f") < position(&app, "web-old"));
    // Ready sorts by value: 0/0 before 2/3, then the other way round.
    app.press("id:sort:ready").unwrap();
    app.wait_until("sorted by ready", Duration::from_secs(10), |screen| {
        let texts = screen.texts();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        matches!((at("web-old"), at("web-7d9f")), (Some(o), Some(n)) if o < n)
    })
    .unwrap();
    app.press("id:sort:ready").unwrap();
    app.wait_until(
        "sorted by ready, descending",
        Duration::from_secs(10),
        |screen| {
            let texts = screen.texts();
            let at = |t: &str| texts.iter().position(|x| *x == t);
            matches!((at("web-old"), at("web-7d9f")), (Some(o), Some(n)) if n < o)
        },
    )
    .unwrap();
    // The ReplicaSet leads with its replicas and owner, then its containers.
    app.press("text:web-7d9f").unwrap();
    app.wait_state("text:Replicas").unwrap();
    wait_fragment(&mut app, "2 of 3");
    shows_all(
        &app,
        &[
            "Controlled by",
            "Selector",
            "app=web",
            "Containers",
            "http 8080/TCP",
        ],
    );
    app.wait_state("label:Open Controlled by Deployment web")
        .unwrap();
    app.press("label:Close resource inspector").unwrap();

    app.press("label:StatefulSets").unwrap();
    app.wait_state("text:db-headless").unwrap();
    shows_all(
        &app,
        &[
            "Service",
            "Update strategy",
            "3/3",
            "RollingUpdate · partition 1",
        ],
    );
    app.press("text:db").unwrap();
    app.wait_state("text:Volume claim templates").unwrap();
    shows_all(&app, &["Rollout", "Pod management", "OrderedReady", "10Gi"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:DaemonSets").unwrap();
    app.wait_state("text:agent").unwrap();
    shows_all(
        &app,
        &[
            "Ready",
            "Up-to-date",
            "Available",
            "Node selector",
            "3/4",
            "kubernetes.io/os=linux",
        ],
    );

    app.press("label:Jobs").unwrap();
    app.wait_state("text:nightly-29").unwrap();
    shows_all(
        &app,
        &[
            "Completions",
            "Duration",
            "Owner",
            "5/5",
            "2m 3s",
            "nightly",
        ],
    );
    // A Job opens the CronJob that owns it.
    app.press("text:nightly-29").unwrap();
    app.wait_state("text:Execution").unwrap();
    shows_all(&app, &["5 of 5", "Controlled by"]);
    app.press("label:Open Controlled by CronJob nightly")
        .unwrap();
    app.wait_state("label:Resource details CronJob nightly")
        .unwrap();
    wait_fragment(&mut app, "Every 5 min");
    shows_all(&app, &["Schedule", "*/5 * * * *", "Concurrency", "Allow"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:CronJobs").unwrap();
    app.wait_state("text:Every 5 min").unwrap();
    shows_all(
        &app,
        &[
            "Suspend",
            "Active",
            "Last schedule",
            "Last successful",
            "No",
        ],
    );
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "Workload lists and details only read"
    );
}
