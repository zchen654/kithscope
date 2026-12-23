//! The Cluster section's lists and detail pages on the owned loopback fixture.
use super::*;

/// Owned cluster objects for the per-kind columns and detail pages.
fn cluster_fixture(fixture: &Fixture) {
    let meta = |name: &str| json!({"name":name,"uid":format!("owned-{name}-uid"),"resourceVersion":"cluster-1","creationTimestamp":"2026-11-01T00:00:00Z"});
    let node = |name: &str, labels: Value, spec: Value, ready: &str, extra: Value, ip: &str| {
        let mut conditions = vec![json!({"type":"Ready","status":ready})];
        if let Some(extra) = extra.as_object() {
            conditions.push(Value::Object(extra.clone()));
        }
        let mut metadata = meta(name);
        metadata["labels"] = labels;
        json!({"apiVersion":"v1","kind":"Node","metadata":metadata,"spec":spec,
            "status":{"conditions":conditions,"addresses":[{"type":"InternalIP","address":ip},{"type":"Hostname","address":name}],
                "capacity":{"cpu":"4","memory":"8Gi","pods":"110"},"allocatable":{"cpu":"3500m","memory":"7Gi","pods":"110"},
                "nodeInfo":{"kubeletVersion":"v1.31.1","osImage":"Fixture Linux 1.0","kernelVersion":"6.8.0-fixture","containerRuntimeVersion":"containerd://2.0.0","operatingSystem":"linux","architecture":"arm64"}}})
    };
    let mut events = Vec::new();
    for (name, kind, reason, last, object) in [
        (
            "event-1-old",
            "Warning",
            "BackOff",
            "2026-01-01T00:00:00Z",
            json!({"apiVersion":"v1","kind":"Pod","name":"web-1","namespace":"test"}),
        ),
        (
            "event-2-new",
            "Normal",
            "NodeNotReady",
            "2026-01-02T00:00:00Z",
            json!({"apiVersion":"v1","kind":"Node","name":"node-a","uid":"owned-node-a-uid"}),
        ),
    ] {
        let mut metadata = meta(name);
        metadata["namespace"] = json!("test");
        events.push(json!({"apiVersion":"v1","kind":"Event","metadata":metadata,"type":kind,"reason":reason,
            "involvedObject":object,"message":format!("{reason} fixture"),"count":3,"firstTimestamp":"2026-01-01T00:00:00Z","lastTimestamp":last,
            "source":{"component":"kubelet"}}));
    }
    let mut test = meta("test");
    test["labels"] = json!({"kubernetes.io/metadata.name":"test","team":"a"});
    fixture.control(
        "cluster-audit.json",
        &json!({
            "nodes":[
                node("node-a", json!({"node-role.kubernetes.io/worker":"","node.kubernetes.io/instance-type":"m7g.large","topology.kubernetes.io/zone":"zone-b"}), json!({}), "False", json!({"type":"DiskPressure","status":"True"}), "10.0.0.13"),
                node("node-b", json!({"node-role.kubernetes.io/worker":""}), json!({"unschedulable":true}), "True", json!(null), "10.0.0.12"),
                node("node-c", json!({"node-role.kubernetes.io/control-plane":""}), json!({"taints":[{"key":"node-role.kubernetes.io/control-plane","effect":"NoSchedule"}]}), "True", json!(null), "10.0.0.11"),
            ],
            "namespaces":[
                {"apiVersion":"v1","kind":"Namespace","metadata":test,"spec":{"finalizers":["kubernetes"]},"status":{"phase":"Active"}},
                {"apiVersion":"v1","kind":"Namespace","metadata":meta("kube-system"),"status":{"phase":"Active"}}
            ],
            "events":events,
            "priorityclasses":[
                {"apiVersion":"scheduling.k8s.io/v1","kind":"PriorityClass","metadata":meta("high"),"value":1000000,"globalDefault":false,"preemptionPolicy":"PreemptLowerPriority","description":"Production"},
                {"apiVersion":"scheduling.k8s.io/v1","kind":"PriorityClass","metadata":meta("low"),"value":-5,"globalDefault":true,"preemptionPolicy":"Never"}
            ],
            "runtimeclasses":[{"apiVersion":"node.k8s.io/v1","kind":"RuntimeClass","metadata":meta("gvisor"),"handler":"runsc","overhead":{"podFixed":{"cpu":"250m"}}}],
            "apiservices":[
                {"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService","metadata":meta("v1beta1.metrics.k8s.io"),"spec":{"group":"metrics.k8s.io","version":"v1beta1","service":{"namespace":"kube-system","name":"metrics-server","port":443}},
                    "status":{"conditions":[{"type":"Available","status":"False","reason":"MissingEndpoints"}]}},
                {"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService","metadata":meta("v1.apps"),"spec":{"group":"apps","version":"v1"},
                    "status":{"conditions":[{"type":"Available","status":"True","reason":"Local"}]}}
            ],
            "certificatesigningrequests":[
                {"apiVersion":"certificates.k8s.io/v1","kind":"CertificateSigningRequest","metadata":meta("csr-pending"),"spec":{"signerName":"kubernetes.io/kube-apiserver-client","username":"alice","usages":["client auth"],"request":"cmVxdWVzdA=="}},
                {"apiVersion":"certificates.k8s.io/v1","kind":"CertificateSigningRequest","metadata":meta("csr-issued"),"spec":{"signerName":"kubernetes.io/kubelet-serving","username":"system:node:node-a","usages":["server auth"],"request":"cmVxdWVzdA=="},
                    "status":{"conditions":[{"type":"Approved","status":"True"}],"certificate":"Y2VydA=="}}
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

/// Each Cluster list shows its kind's columns; Nodes sort by condition, Events
/// start newest first, PriorityClasses sort by value; detail pages lead with
/// their facts and open what they name. Every request is a GET.
#[test]
fn actual_tsx_cluster_lists_show_per_kind_columns_sort_and_open_named_resources() {
    let fixture = Fixture::new();
    cluster_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Cluster").unwrap();
    app.wait_state("label:Nodes").unwrap();
    app.press("label:Nodes").unwrap();
    app.wait_state("text:Ready · Cordoned").unwrap();
    shows_all(
        &app,
        &[
            "Conditions",
            "Roles",
            "Version",
            "Internal IP",
            "Instance type",
            "Zone",
            "m7g.large",
            "zone-b",
            "Age",
            "Not ready · DiskPressure",
            "control-plane",
            "worker",
            "v1.31.1",
            "10.0.0.11",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );
    assert!(order(&app, &["node-a", "node-b", "node-c"]), "by name");
    // Conditions sort healthy first, then the other way round.
    app.press("id:sort:node-conditions").unwrap();
    wait_order(&mut app, &["node-c", "node-b", "node-a"]);
    app.press("id:sort:node-conditions").unwrap();
    wait_order(&mut app, &["node-a", "node-b", "node-c"]);
    // The Node leads with its identity, then system, capacity and taints.
    app.press("text:node-c").unwrap();
    app.wait_state("text:Capacity").unwrap();
    wait_fragment(&mut app, "Fixture Linux 1.0");
    shows_all(
        &app,
        &[
            "Scheduling",
            "Schedulable",
            "System",
            "Kernel",
            "containerd://2.0.0",
            "Allocatable",
            "3.5 cores",
            "Taints",
            "NoSchedule",
        ],
    );
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Namespaces").unwrap();
    app.wait_state("text:team=a").unwrap();
    shows_all(&app, &["Labels", "kube-system"]);

    // Events start newest first; one opens the Node it is about.
    app.press("label:Events").unwrap();
    app.wait_state("text:Pod/web-1").unwrap();
    shows_all(
        &app,
        &[
            "Type",
            "Reason",
            "Object",
            "Message",
            "Count",
            "Last seen",
            "Warning",
            "BackOff fixture",
            "Node/node-a",
        ],
    );
    wait_order(&mut app, &["event-2-new", "event-1-old"]);
    app.press("id:sort:last-seen").unwrap();
    wait_order(&mut app, &["event-1-old", "event-2-new"]);
    app.press("id:sort:last-seen").unwrap();
    wait_order(&mut app, &["event-2-new", "event-1-old"]);
    app.press("text:event-2-new").unwrap();
    app.wait_state("text:NodeNotReady").unwrap();
    shows_all(&app, &["First seen", "Source", "kubelet"]);
    app.press("label:Open Object Node/node-a").unwrap();
    app.wait_state("label:Resource details Node node-a")
        .unwrap();
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Priority classes").unwrap();
    app.wait_state("text:1000000").unwrap();
    shows_all(
        &app,
        &[
            "Value",
            "Global default",
            "Preemption",
            "-5",
            "Never",
            "Yes",
        ],
    );
    assert!(order(&app, &["high", "low"]));
    app.press("id:sort:priority-value").unwrap();
    wait_order(&mut app, &["low", "high"]);

    app.press("label:Runtime classes").unwrap();
    app.wait_state("text:runsc").unwrap();
    shows_all(&app, &["Handler", "Overhead", "cpu 250m"]);

    app.press("label:API services").unwrap();
    app.wait_state("text:kube-system/metrics-server").unwrap();
    shows_all(
        &app,
        &["Service", "Available", "False (MissingEndpoints)", "Local"],
    );
    app.press("text:v1beta1.metrics.k8s.io").unwrap();
    wait_fragment(&mut app, "Unavailable · MissingEndpoints");
    shows_all(&app, &["API service", "Group", "metrics.k8s.io"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Certificate signing requests").unwrap();
    app.wait_state("text:Approved, Issued").unwrap();
    shows_all(
        &app,
        &["Signer", "Requestor", "Condition", "Pending", "alice"],
    );
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "Cluster lists and details only read"
    );
}

/// The summary shows percentages, while the list displays absolute usage first.
/// Missing and replaced samples cannot win either sort, even at zero usage.
#[test]
fn node_headers_sort_all_samples_across_pages_without_refetching() {
    let fixture = Fixture::new();
    let nodes: Vec<_> = (0..135).map(|i| json!({
        "apiVersion":"v1","kind":"Node",
        "metadata":{"name":format!("node-{i:03}"),"uid":format!("uid-{i}"),"resourceVersion":"1"},
        "status":{"allocatable":{"cpu":"4","memory": if i == 5 {"2Gi"} else {"8Gi"}},
            "conditions":[{"type":"Ready","status":"True"}]}
    })).collect();
    fixture.control("cluster-audit.json", &json!({"nodes":nodes}));
    let samples = |highest: &str| {
        [
            (0, "old", "4", "7Gi"),
            (1, "uid-1", "750m", "900Mi"),
            (2, "uid-2", "0", "0"),
            (3, "uid-3", "10m", "1Mi"),
            (5, "uid-5", "150m", "1Gi"),
            (134, "uid-134", "250m", highest),
        ]
        .map(|(i, uid, cpu, memory)| {
            json!({"metadata":{"name":format!("node-{i:03}"),"uid":uid},
           "window":"10s","usage":{"cpu":cpu,"memory":memory}})
        })
    };
    fixture.control("node-metrics.json", &json!(samples("2Gi")));
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Overview").unwrap();
    app.wait_state("text:11%").unwrap();
    app.wait_state("text:<1%").unwrap();
    app.wait_state("text:0%").unwrap();
    app.press("label:Sort nodes by Memory").unwrap();
    wait_order(
        &mut app,
        &["node-005", "node-134", "node-001", "node-003", "node-002"],
    );
    app.press("label:Sort nodes by Memory · Descending")
        .unwrap();
    wait_order(
        &mut app,
        &["node-002", "node-003", "node-001", "node-134", "node-005"],
    );
    app.press("label:Sort nodes by Memory · Ascending").unwrap();
    wait_order(
        &mut app,
        &["node-000", "node-001", "node-002", "node-003", "node-004"],
    );
    app.press("label:View all nodes").unwrap();
    app.wait_state("text:1.0 GiB · 50%").unwrap();
    let reads = || {
        fixture
            .requests()
            .iter()
            .filter(|r| {
                r["path"]
                    .as_str()
                    .is_some_and(|p| p.split('?').next() == Some("/api/v1/nodes"))
            })
            .count()
    };
    let before = reads();
    app.press("label:Generic resources >> text:Memory").unwrap();
    wait_order(
        &mut app,
        &["node-134", "node-005", "node-001", "node-002", "node-000"],
    );
    app.press("id:sort:memory").unwrap();
    wait_order(
        &mut app,
        &["node-002", "node-001", "node-005", "node-134", "node-000"],
    );
    app.press("id:sort:memory").unwrap();
    wait_order(
        &mut app,
        &["node-000", "node-001", "node-002", "node-003", "node-004"],
    );
    app.press("label:Generic resources >> text:CPU").unwrap();
    wait_order(
        &mut app,
        &["node-001", "node-134", "node-005", "node-002", "node-000"],
    );
    assert_eq!(before, reads(), "sorting should not relist nodes");
    app.press("label:Generic resources >> text:Memory").unwrap();
    wait_order(&mut app, &["node-134", "node-005"]);
    fixture.control("node-metrics.json", &json!(samples("256Mi")));
    wait_order(
        &mut app,
        &["node-005", "node-001", "node-134", "node-002", "node-000"],
    );
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}
