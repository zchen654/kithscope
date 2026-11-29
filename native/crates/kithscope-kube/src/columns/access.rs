//! ServiceAccounts, Roles, ClusterRoles, RoleBindings and ClusterRoleBindings.
use super::{Align, Cell, CellTone, Column, Kind, SortKey};
use serde_json::Value;

const fn column(
    key: &'static str,
    title: &'static str,
    width: f32,
    priority: u8,
    grow: bool,
) -> Column {
    Column {
        key,
        title,
        width,
        align: Align::Start,
        sortable: true,
        priority,
        grow,
    }
}
const fn count(key: &'static str, title: &'static str, width: f32, priority: u8) -> Column {
    Column {
        align: Align::End,
        ..column(key, title, width, priority, false)
    }
}
fn array<'a>(object: &'a Value, pointer: &str) -> &'a [Value] {
    object
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn string<'a>(object: &'a Value, pointer: &str) -> Option<&'a str> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn strings<'a>(object: &'a Value, pointer: &str) -> impl Iterator<Item = &'a str> {
    array(object, pointer).iter().filter_map(Value::as_str)
}
/// At most `limit` items joined by ", ", then "+N".
fn list(items: &[String], limit: usize) -> String {
    let mut text = items
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > limit {
        text.push_str(&format!(" +{}", items.len() - limit));
    }
    text
}

pub(crate) static SERVICE_ACCOUNT: Kind = Kind {
    columns: &[
        count("sa-secrets", "Secrets", 80., 3),
        column("pull-secrets", "Pull secrets", 160., 2, true),
        column("automount", "Automount", 96., 1, false),
    ],
    cells: service_account,
};
/// Whether Pods using the account mount its token by default: the field, else
/// the API default (Yes).
pub fn automount(o: &Value) -> bool {
    o.pointer("/automountServiceAccountToken") != Some(&Value::Bool(false))
}
fn names(o: &Value, pointer: &str) -> Vec<String> {
    array(o, pointer)
        .iter()
        .filter_map(|r| string(r, "/name"))
        .map(str::to_owned)
        .collect()
}
fn service_account(o: &Value) -> Vec<Cell> {
    let secrets = array(o, "/secrets").len();
    let pull = names(o, "/imagePullSecrets");
    vec![
        Cell::number(secrets.to_string(), secrets as f64),
        if pull.is_empty() {
            Cell::missing()
        } else {
            Cell::text(list(&pull, 2))
        },
        if automount(o) {
            Cell::sorted("Yes", Some(SortKey::Number(0.)))
        } else {
            Cell::sorted("No", Some(SortKey::Number(1.)))
        },
    ]
}

const RULE_COLUMNS: [Column; 3] = [
    count("rule-count", "Rules", 72., 2),
    column("rule-resources", "Resources", 200., 1, true),
    column("rule-verbs", "Verbs", 180., 1, true),
];
pub(crate) static ROLE: Kind = Kind {
    columns: &RULE_COLUMNS,
    cells: role,
};
pub(crate) static CLUSTER_ROLE: Kind = Kind {
    columns: &[
        RULE_COLUMNS[0],
        RULE_COLUMNS[1],
        RULE_COLUMNS[2],
        column("aggregation", "Aggregation", 104., 3, false),
    ],
    cells: cluster_role,
};
/// The verbs kubectl lists first, in its order; others follow alphabetically.
const VERB_ORDER: [&str; 8] = [
    "get",
    "list",
    "watch",
    "create",
    "update",
    "patch",
    "delete",
    "deletecollection",
];
/// Every verb the rules grant, `*` alone when any rule grants all verbs.
pub(crate) fn verbs(o: &Value) -> Vec<String> {
    let mut all: Vec<&str> = array(o, "/rules")
        .iter()
        .flat_map(|r| strings(r, "/verbs"))
        .collect();
    if all.contains(&"*") {
        return vec!["*".into()];
    }
    all.sort_by_key(|v| {
        (
            VERB_ORDER
                .iter()
                .position(|k| k == v)
                .unwrap_or(VERB_ORDER.len()),
            *v,
        )
    });
    all.dedup();
    all.into_iter().map(str::to_owned).collect()
}
/// Resources and non-resource URLs the rules name, the most often named first
/// (ties in order of appearance); a group other than the core one qualifies
/// its resources as kubectl does (`deployments.apps`).
pub(crate) fn resources(o: &Value) -> Vec<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut add = |name: String| match counts.iter_mut().find(|(n, _)| *n == name) {
        Some((_, n)) => *n += 1,
        None => counts.push((name, 1)),
    };
    for rule in array(o, "/rules") {
        let groups: Vec<&str> = strings(rule, "/apiGroups").collect();
        for resource in strings(rule, "/resources") {
            if resource == "*" || groups.is_empty() {
                add(resource.to_owned());
                continue;
            }
            for group in &groups {
                add(if group.is_empty() || *group == "*" {
                    resource.to_owned()
                } else {
                    format!("{resource}.{group}")
                });
            }
        }
        for url in strings(rule, "/nonResourceURLs") {
            add(url.to_owned());
        }
    }
    // A stable sort keeps the order of appearance among equals.
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    if let Some(i) = counts.iter().position(|(n, _)| n == "*") {
        let all = counts.remove(i);
        counts.insert(0, all);
    }
    counts.into_iter().map(|(n, _)| n).collect()
}
/// How broad a list of grants is: its length, or above any length for `*`.
fn breadth(items: &[String]) -> f64 {
    if items.iter().any(|i| i == "*") {
        1e9
    } else {
        items.len() as f64
    }
}
/// A grant list that includes `*` warns (list cells and the detail page's
/// Rules table alike).
pub fn wildcard<S: AsRef<str>>(items: &[S]) -> Option<CellTone> {
    items
        .iter()
        .any(|i| i.as_ref() == "*")
        .then_some(CellTone::Warning)
}
fn role(o: &Value) -> Vec<Cell> {
    let rules = array(o, "/rules").len();
    let resources = resources(o);
    let verbs = verbs(o);
    vec![
        Cell::number(rules.to_string(), rules as f64),
        if resources.is_empty() {
            Cell::missing()
        } else {
            Cell::number(list(&resources, 3), breadth(&resources)).toned(wildcard(&resources))
        },
        if verbs.is_empty() {
            Cell::missing()
        } else {
            Cell::number(list(&verbs, 6), breadth(&verbs)).toned(wildcard(&verbs))
        },
    ]
}
fn cluster_role(o: &Value) -> Vec<Cell> {
    let mut cells = role(o);
    cells.push(
        if o.pointer("/aggregationRule").is_some_and(Value::is_object) {
            Cell::sorted("Yes", Some(SortKey::Number(0.)))
        } else {
            Cell::sorted("No", Some(SortKey::Number(1.)))
        },
    );
    cells
}

pub(crate) static BINDING: Kind = Kind {
    columns: &[
        column("role-ref", "Role", 200., 1, false),
        column("subjects", "Subjects", 260., 1, true),
    ],
    cells: binding,
};
/// The bound role as kubectl names it: `ClusterRole/view`.
pub fn role_ref(o: &Value) -> Option<String> {
    let name = string(o, "/roleRef/name")?;
    Some(format!(
        "{}/{name}",
        string(o, "/roleRef/kind").unwrap_or("Role")
    ))
}
/// The namespace a ServiceAccount subject lives in: its own, else (in a
/// RoleBinding) the binding's, as the authorizer reads it.
pub fn subject_namespace<'a>(binding: &'a Value, subject: &'a Value) -> Option<&'a str> {
    string(subject, "/namespace").or_else(|| {
        (binding["kind"] != "ClusterRoleBinding")
            .then(|| string(binding, "/metadata/namespace"))
            .flatten()
    })
}
/// One subject: "User alice", "Group devs", "ServiceAccount ns/web" (the
/// namespace only when it is not the binding's own).
pub(crate) fn subject(binding: &Value, s: &Value) -> String {
    let kind = string(s, "/kind").unwrap_or("Subject");
    let name = string(s, "/name").unwrap_or("?");
    match (kind, subject_namespace(binding, s)) {
        ("ServiceAccount", Some(ns)) if Some(ns) != string(binding, "/metadata/namespace") => {
            format!("{kind} {ns}/{name}")
        }
        _ => format!("{kind} {name}"),
    }
}
fn binding(o: &Value) -> Vec<Cell> {
    let subjects: Vec<String> = array(o, "/subjects")
        .iter()
        .map(|s| subject(o, s))
        .collect();
    vec![
        role_ref(o).map_or_else(Cell::missing, Cell::text),
        if subjects.is_empty() {
            Cell::missing()
        } else {
            Cell::number(list(&subjects, 2), subjects.len() as f64)
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::super::{MISSING, compare, sort_key};
    use super::*;
    use serde_json::json;
    use std::cmp::Ordering;
    fn texts(kind: &Kind, o: Value) -> Vec<String> {
        let cells = (kind.cells)(&o);
        assert_eq!(cells.len(), kind.columns.len());
        cells.into_iter().map(|c| c.text).collect()
    }
    #[test]
    fn service_account_columns_count_secrets_name_pull_secrets_and_read_automount() {
        let o = json!({"secrets":[{"name":"web-token"}],"imagePullSecrets":[{"name":"regcred"},{"name":"mirror"},{"name":"backup"}],"automountServiceAccountToken":false});
        assert_eq!(
            texts(&SERVICE_ACCOUNT, o),
            ["1", "regcred, mirror +1", "No"]
        );
        // Unset automount is the API default: mounted.
        assert_eq!(texts(&SERVICE_ACCOUNT, json!({})), ["0", MISSING, "Yes"]);
        assert_eq!(
            texts(
                &SERVICE_ACCOUNT,
                json!({"imagePullSecrets":[{}],"automountServiceAccountToken":true})
            ),
            ["0", MISSING, "Yes"]
        );
    }
    #[test]
    fn role_columns_summarise_rules_resources_and_verbs() {
        let o = json!({"rules":[
            {"apiGroups":[""],"resources":["pods","pods/log"],"verbs":["watch","get","list"]},
            {"apiGroups":[""],"resources":["pods"],"resourceNames":["web-1"],"verbs":["delete"]},
            {"apiGroups":["apps"],"resources":["deployments","statefulsets"],"verbs":["get","patch"]},
            {"apiGroups":["custom.example.com"],"resources":["widgets"],"verbs":["approve"]}
        ]});
        assert_eq!(
            texts(&ROLE, o),
            [
                "4",
                "pods, pods/log, deployments.apps +2",
                "get, list, watch, patch, delete, approve"
            ]
        );
        assert_eq!(texts(&ROLE, json!({})), ["0", MISSING, MISSING]);
        assert_eq!(
            texts(
                &ROLE,
                json!({"rules":[{"apiGroups":[""],"resources":[],"verbs":[]}]})
            ),
            ["1", MISSING, MISSING]
        );
    }
    #[test]
    fn wildcards_lead_and_non_resource_urls_count_as_resources() {
        let admin = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","rules":[
            {"apiGroups":["*"],"resources":["*"],"verbs":["*"]},
            {"nonResourceURLs":["*"],"verbs":["*"]}
        ]});
        assert_eq!(texts(&CLUSTER_ROLE, admin.clone()), ["2", "*", "*", "No"]);
        let probe = json!({"rules":[{"nonResourceURLs":["/healthz","/healthz/*"],"verbs":["get"]}],"aggregationRule":{"clusterRoleSelectors":[{"matchLabels":{"a":"b"}}]}});
        assert_eq!(
            texts(&CLUSTER_ROLE, probe),
            ["1", "/healthz, /healthz/*", "get", "Yes"]
        );
        let multi = json!({"rules":[{"apiGroups":["","apps"],"resources":["deployments"],"verbs":["get"]}]});
        assert_eq!(texts(&ROLE, multi)[1], "deployments, deployments.apps");
        // Broader grants sort after narrower ones; `*` is broadest.
        let reader = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","rules":[{"apiGroups":[""],"resources":["pods","services"],"verbs":["get","list","watch"]}]});
        for key in ["rule-verbs", "rule-resources", "rule-count"] {
            assert_eq!(
                compare(&sort_key(&reader, key), &sort_key(&admin, key), false),
                Ordering::Less,
                "{key}"
            );
        }
        let aggregated = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","aggregationRule":{}});
        assert_eq!(
            compare(
                &sort_key(&aggregated, "aggregation"),
                &sort_key(&reader, "aggregation"),
                false
            ),
            Ordering::Less
        );
    }
    fn tones(kind: &Kind, o: Value) -> Vec<Option<CellTone>> {
        (kind.cells)(&o).into_iter().map(|c| c.tone).collect()
    }
    #[test]
    fn wildcard_verbs_or_resources_warn_and_nothing_else_does() {
        const W: Option<CellTone> = Some(CellTone::Warning);
        let admin = json!({"rules":[{"apiGroups":["*"],"resources":["*"],"verbs":["*"]}]});
        assert_eq!(tones(&CLUSTER_ROLE, admin), [None, W, W, None]);
        // A `*` verb on named resources warns on Verbs alone.
        let editor = json!({"rules":[{"apiGroups":[""],"resources":["pods"],"verbs":["*"]},
            {"apiGroups":["apps"],"resources":["*"],"verbs":["get"]}]});
        assert_eq!(tones(&ROLE, editor), [None, W, W]);
        let verbs_only = json!({"rules":[{"apiGroups":[""],"resources":["pods"],"verbs":["*"]}]});
        assert_eq!(tones(&ROLE, verbs_only), [None, None, W]);
        // Subresource and URL patterns and a wildcard API group are not `*`.
        let narrow = json!({"rules":[{"apiGroups":["*"],"resources":["pods/*"],"verbs":["get"]},
            {"nonResourceURLs":["/healthz/*"],"verbs":["get"]}]});
        assert_eq!(tones(&ROLE, narrow), [None, None, None]);
        assert_eq!(tones(&ROLE, json!({})), [None, None, None]);
        assert_eq!(
            tones(&CLUSTER_ROLE, json!({"aggregationRule":{}})),
            [None, None, None, None]
        );
    }
    #[test]
    fn binding_columns_name_role_and_subjects_with_foreign_namespaces() {
        let o = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBinding","metadata":{"namespace":"shop"},"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"ClusterRole","name":"view"},"subjects":[
            {"kind":"User","name":"alice","apiGroup":"rbac.authorization.k8s.io"},
            {"kind":"ServiceAccount","name":"web"},
            {"kind":"ServiceAccount","name":"ci","namespace":"build"},
            {"kind":"Group","name":"devs"}
        ]});
        assert_eq!(
            texts(&BINDING, o.clone()),
            ["ClusterRole/view", "User alice, ServiceAccount web +2"]
        );
        let subjects: Vec<String> = array(&o, "/subjects")
            .iter()
            .map(|s| subject(&o, s))
            .collect();
        assert_eq!(subjects[2], "ServiceAccount build/ci");
        let cluster = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRoleBinding","roleRef":{"kind":"ClusterRole","name":"cluster-admin"},"subjects":[{"kind":"ServiceAccount","name":"admin","namespace":"kube-system"}]});
        assert_eq!(
            texts(&BINDING, cluster.clone()),
            [
                "ClusterRole/cluster-admin",
                "ServiceAccount kube-system/admin"
            ]
        );
        assert_eq!(texts(&BINDING, json!({})), [MISSING, MISSING]);
        // Subjects sort by how many there are.
        assert_eq!(
            compare(
                &sort_key(&cluster, "subjects"),
                &sort_key(&o, "subjects"),
                false
            ),
            Ordering::Less
        );
        let orphan = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRoleBinding","subjects":[{"kind":"ServiceAccount","name":"x"}]});
        assert_eq!(subject_namespace(&orphan, &orphan["subjects"][0]), None);
    }
}
