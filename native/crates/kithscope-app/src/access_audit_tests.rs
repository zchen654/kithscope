//! Access control lists and detail pages in the actual TSX app against the
//! owned loopback API.
use super::*;

const RBAC: &str = "rbac.authorization.k8s.io";

/// Owned ServiceAccounts, roles and bindings (access-audit.json).
fn access_fixture(fixture: &Fixture) {
    let meta = |name: &str, created: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"rbac-1","creationTimestamp":created});
    let cluster = |name: &str, created: &str| {
        let mut m = meta(name, created);
        m.as_object_mut().unwrap().remove("namespace");
        m
    };
    let version = format!("{RBAC}/v1");
    let role_ref = |kind: &str, name: &str| json!({"apiGroup":RBAC,"kind":kind,"name":name});
    fixture.control(
        "access-audit.json",
        &json!({
            "serviceaccounts":[
                {"apiVersion":"v1","kind":"ServiceAccount","metadata":meta("web","2026-11-10T00:00:00Z"),"automountServiceAccountToken":false,"imagePullSecrets":[{"name":"regcred"}],"secrets":[{"name":"private-values"}]},
                {"apiVersion":"v1","kind":"ServiceAccount","metadata":meta("default","2026-11-01T00:00:00Z")}
            ],
            "roles":[{"apiVersion":version,"kind":"Role","metadata":meta("pod-reader","2026-11-05T00:00:00Z"),"rules":[{"apiGroups":[""],"resources":["pods","pods/log"],"verbs":["get","list","watch"]}]}],
            "rolebindings":[
                {"apiVersion":version,"kind":"RoleBinding","metadata":meta("web-view","2026-11-10T00:00:00Z"),"roleRef":role_ref("ClusterRole","view"),
                 "subjects":[{"kind":"User","name":"alice","apiGroup":RBAC},{"kind":"ServiceAccount","name":"web"},{"kind":"Group","name":"devs","apiGroup":RBAC}]},
                {"apiVersion":version,"kind":"RoleBinding","metadata":meta("read-pods","2026-11-05T00:00:00Z"),"roleRef":role_ref("Role","pod-reader"),
                 "subjects":[{"kind":"ServiceAccount","name":"default","namespace":"test"}]}
            ],
            "clusterroles":[
                {"apiVersion":version,"kind":"ClusterRole","metadata":cluster("cluster-admin","2026-10-01T00:00:00Z"),"rules":[{"apiGroups":["*"],"resources":["*"],"verbs":["*"]},{"nonResourceURLs":["*"],"verbs":["*"]}]},
                {"apiVersion":version,"kind":"ClusterRole","metadata":cluster("view","2026-10-01T00:00:00Z"),"aggregationRule":{"clusterRoleSelectors":[{"matchLabels":{"rbac.authorization.k8s.io/aggregate-to-view":"true"}}]},
                 "rules":[{"apiGroups":[""],"resources":["pods","services","configmaps"],"verbs":["get","list","watch"]}]},
                {"apiVersion":version,"kind":"ClusterRole","metadata":cluster("node-reader","2026-11-02T00:00:00Z"),"rules":[{"apiGroups":[""],"resources":["nodes"],"verbs":["get"]}]}
            ],
            "clusterrolebindings":[
                {"apiVersion":version,"kind":"ClusterRoleBinding","metadata":cluster("admins","2026-10-01T00:00:00Z"),"roleRef":role_ref("ClusterRole","cluster-admin"),
                 "subjects":[{"kind":"Group","name":"system:masters","apiGroup":RBAC}]}
            ]
        }),
    );
}
fn in_order(app: &mut nsh_testing::Headless, what: &str, names: [&'static str; 3]) {
    app.wait_until(what, Duration::from_secs(10), move |screen| {
        let texts = screen.texts();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        matches!((at(names[0]), at(names[1]), at(names[2])), (Some(a), Some(b), Some(c)) if a < b && b < c)
    })
    .unwrap();
}

/// Each Access control list shows its kind's columns; Verbs sort by how much
/// they grant; detail pages lead with their facts, flag full wildcards and
/// open the roles, ServiceAccounts and Secrets they name. Every request is a GET.
#[test]
fn actual_tsx_access_control_lists_show_grants_sort_and_open_named_resources() {
    let fixture = Fixture::new();
    access_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Access control").unwrap();
    app.wait_state("label:ClusterRoles").unwrap();
    app.press("label:ClusterRoles").unwrap();
    app.wait_state("text:pods, services, configmaps").unwrap();
    shows_all(
        &app,
        &[
            "Rules",
            "Resources",
            "Verbs",
            "Aggregation",
            "Age",
            "*",
            "get, list, watch",
            "nodes",
            "Yes",
            "No",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );
    in_order(
        &mut app,
        "sorted by name",
        ["cluster-admin", "node-reader", "view"],
    );
    // Verbs sort by breadth: one verb, three, then every verb.
    app.press("id:sort:rule-verbs").unwrap();
    in_order(
        &mut app,
        "sorted by verbs",
        ["node-reader", "view", "cluster-admin"],
    );
    app.press("text:cluster-admin").unwrap();
    wait_fragment(&mut app, "All resources · All non-resource URLs");
    shows_all(&app, &["All verbs", "API groups", "Resource names"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:RoleBindings").unwrap();
    app.wait_state("text:ClusterRole/view").unwrap();
    shows_all(
        &app,
        &[
            "Role",
            "Subjects",
            "Role/pod-reader",
            "User alice, ServiceAccount web +1",
            "ServiceAccount default",
        ],
    );
    app.press("text:web-view").unwrap();
    app.wait_state("text:Binding").unwrap();
    wait_fragment(&mut app, "devs");
    shows_all(&app, &["Kind", "Namespace", "alice", "ServiceAccount"]);
    // The role it grants opens by name.
    app.press("label:Open Role ClusterRole/view").unwrap();
    app.wait_state("label:Resource details ClusterRole view")
        .unwrap();
    wait_fragment(&mut app, "Aggregates");
    app.press("label:Close resource inspector").unwrap();

    app.press("label:ClusterRoleBindings").unwrap();
    app.wait_state("text:ClusterRole/cluster-admin").unwrap();
    shows_all(&app, &["Group system:masters"]);

    app.press("label:ServiceAccounts").unwrap();
    app.wait_state("text:regcred").unwrap();
    shows_all(
        &app,
        &[
            "Secrets",
            "Pull secrets",
            "Automount",
            "1",
            "0",
            "No",
            "Yes",
        ],
    );
    app.press("text:web").unwrap();
    app.wait_state("text:Account").unwrap();
    wait_fragment(&mut app, "Mountable");
    shows_all(&app, &["Automount token", "Image pull", "private-values"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Roles").unwrap();
    app.wait_state("text:pod-reader").unwrap();
    shows_all(&app, &["pods, pods/log", "get, list, watch"]);
    app.press("text:pod-reader").unwrap();
    wait_fragment(&mut app, "core");
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "Access control lists and details only read"
    );
}
