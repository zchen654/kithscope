//! ServiceAccounts, Roles, ClusterRoles, RoleBindings and ClusterRoleBindings:
//! summary facts, then their rule, subject and secret tables. Named roles,
//! ServiceAccounts and Secrets open (`DetailField::link`); the bindings that
//! grant a role or account are under Related. The list columns share their
//! readings (`kithscope_kube::columns::access`).
use super::*;
use kithscope_kube::columns::{MISSING, access as list};

const RBAC: &str = "rbac.authorization.k8s.io/v1";

/// The kinds this module owns; their generic fact list and tables are skipped.
pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "ServiceAccount" | "Role" | "ClusterRole" | "RoleBinding" | "ClusterRoleBinding"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    match kind {
        "ServiceAccount" => service_account(b, o),
        "Role" | "ClusterRole" => role(b, o, kind),
        "RoleBinding" | "ClusterRoleBinding" => binding(b, o),
        _ => {}
    }
}

/// One table cell: shown value, source path, tone, link.
struct Cell(String, String, &'static str, u32);
fn cell(value: impl AsRef<str>, path: impl AsRef<str>) -> Cell {
    Cell(text(value.as_ref()), text(path.as_ref()), "", 0)
}
fn string<'a>(o: &'a Value, path: &str) -> Option<&'a str> {
    o.pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn array<'a>(o: &'a Value, path: &str) -> &'a [Value] {
    o.pointer(path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn strings<'a>(o: &'a Value, path: &str) -> Vec<&'a str> {
    array(o, path).iter().filter_map(Value::as_str).collect()
}
/// One summary fact.
fn fact(b: &mut Builder, s: &mut DetailSection, name: &str, path: &str, value: &str, tone: &str) {
    fact_link(b, s, name, path, value, tone, 0);
}
fn fact_link(
    b: &mut Builder,
    s: &mut DetailSection,
    name: &str,
    path: &str,
    value: &str,
    tone: &str,
    link: u32,
) {
    b.push(&mut s.fields, name, path, text(value), tone);
    if let Some(field) = s.fields.last_mut().filter(|f| f.path == text(path)) {
        field.link = link;
    }
}
fn finish(b: &mut Builder, section: DetailSection) {
    if !section.fields.is_empty() || !section.rows.is_empty() {
        b.model.sections.push(section);
    }
}
/// Rows (at most 32) of toned, linked cells within the projection's bound.
fn table(b: &mut Builder, title: &str, columns: &[&str], rows: Vec<Vec<Cell>>) {
    let mut section = DetailSection {
        title: title.into(),
        columns: columns.iter().map(|s| (*s).into()).collect(),
        ..Default::default()
    };
    for row in rows {
        if section.rows.len() >= 32 || b.remaining < columns.len() {
            b.model.limited = true;
            break;
        }
        let mut cells = Vec::new();
        for (name, Cell(value, path, tone, link)) in columns.iter().zip(row) {
            b.remaining -= 1;
            b.covered.insert(path.clone());
            cells.push(DetailField {
                id: (MAX_FIELDS - b.remaining) as u32,
                name: (*name).into(),
                value,
                path,
                tone: tone.into(),
                group: vec![],
                link,
            });
        }
        section.rows.push(DetailRow { cells });
    }
    finish(b, section);
}
fn joined(items: &[&str]) -> String {
    if items.is_empty() {
        MISSING.into()
    } else {
        items.join(", ")
    }
}

fn service_account(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Account".into(),
        ..Default::default()
    };
    fact(
        b,
        &mut s,
        "Automount token",
        "/automountServiceAccountToken",
        if list::automount(o) { "Yes" } else { "No" },
        "",
    );
    finish(b, s);
    let ns = string(o, "/metadata/namespace");
    let mut rows = Vec::new();
    for (pointer, usage) in [("imagePullSecrets", "Image pull"), ("secrets", "Mountable")] {
        for (i, reference) in array(o, &format!("/{pointer}")).iter().enumerate().take(33) {
            let name = string(reference, "/name");
            let link = name.map_or(0, |name| {
                b.model.link(
                    "v1",
                    "Secret",
                    string(reference, "/namespace").or(ns),
                    name,
                    None,
                )
            });
            rows.push(vec![
                Cell(
                    text(name.unwrap_or(MISSING)),
                    format!("/{pointer}/{i}"),
                    "",
                    link,
                ),
                cell(usage, format!("/{pointer}/{i} (use)")),
            ]);
        }
    }
    table(b, "Secrets", &["Name", "Use"], rows);
}

/// The scope a rule grants every verb on, or None.
fn full_access(rule: &Value) -> Option<String> {
    if !strings(rule, "/verbs").contains(&"*") {
        return None;
    }
    if strings(rule, "/nonResourceURLs").contains(&"*") {
        return Some("All non-resource URLs".into());
    }
    if !strings(rule, "/resources").contains(&"*") {
        return None;
    }
    let groups = strings(rule, "/apiGroups");
    Some(if groups.contains(&"*") {
        "All resources".into()
    } else {
        let groups: Vec<&str> = groups
            .iter()
            .map(|g| if g.is_empty() { "core" } else { g })
            .collect();
        format!("All resources in {}", groups.join(", "))
    })
}
fn role(b: &mut Builder, o: &Value, kind: &str) {
    let rules = array(o, "/rules");
    let mut s = DetailSection {
        title: "Role".into(),
        ..Default::default()
    };
    fact(
        b,
        &mut s,
        "Rules",
        "/rules (count)",
        &rules.len().to_string(),
        "",
    );
    let mut wide: Vec<String> = Vec::new();
    for scope in rules.iter().filter_map(full_access) {
        if !wide.contains(&scope) {
            wide.push(scope);
        }
    }
    if !wide.is_empty() {
        fact(
            b,
            &mut s,
            "All verbs",
            "/rules (wildcards)",
            &wide.join(" · "),
            "warning",
        );
    }
    if kind == "ClusterRole" {
        if let Some(rule) = o.pointer("/aggregationRule").filter(|v| v.is_object()) {
            let selectors: Vec<String> = array(rule, "/clusterRoleSelectors")
                .iter()
                .map(kithscope_kube::columns::networking::selector_text)
                .filter(|t| !t.is_empty())
                .collect();
            fact(
                b,
                &mut s,
                "Aggregates",
                "/aggregationRule/clusterRoleSelectors",
                &if selectors.is_empty() {
                    MISSING.into()
                } else {
                    selectors.join("\n").replace(", ", "\n")
                },
                LABELS,
            );
        }
        // `aggregate-to-<role>` labels add this role's rules to another.
        let mut into = Vec::new();
        for (key, value) in o["metadata"]["labels"].as_object().into_iter().flatten() {
            if let Some(target) = key.strip_prefix("rbac.authorization.k8s.io/aggregate-to-")
                && value == "true"
            {
                into.push(target.to_owned());
                b.covered.insert(format!(
                    "/metadata/labels/{}",
                    key.replace('~', "~0").replace('/', "~1")
                ));
            }
        }
        if !into.is_empty() {
            fact(
                b,
                &mut s,
                "Aggregated into",
                "/metadata/labels (aggregate-to)",
                &into.join(", "),
                "",
            );
        }
    }
    finish(b, s);
    let urls = rules.iter().any(|r| r.get("nonResourceURLs").is_some());
    let mut columns = vec!["API groups", "Resources", "Resource names", "Verbs"];
    if urls {
        columns.push("Non-resource URLs");
    }
    let rows = rules
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, rule)| {
            let at = |key: &str| format!("/rules/{i}/{key}");
            let groups: Vec<&str> = strings(rule, "/apiGroups")
                .into_iter()
                .map(|g| if g.is_empty() { "core" } else { g })
                .collect();
            // A `*` grant warns as its list cell does.
            let toned = |items: &[&str], path: &str| {
                Cell(
                    text(&joined(items)),
                    at(path),
                    cell_tone(list::wildcard(items)),
                    0,
                )
            };
            let mut row = vec![
                cell(joined(&groups), at("apiGroups")),
                toned(&strings(rule, "/resources"), "resources"),
                cell(
                    joined(&strings(rule, "/resourceNames")),
                    at("resourceNames"),
                ),
                toned(&strings(rule, "/verbs"), "verbs"),
            ];
            if urls {
                row.push(toned(&strings(rule, "/nonResourceURLs"), "nonResourceURLs"));
            }
            row
        })
        .collect();
    table(b, "Rules", &columns, rows);
}

fn binding(b: &mut Builder, o: &Value) {
    let ns = string(o, "/metadata/namespace");
    let mut s = DetailSection {
        title: "Binding".into(),
        ..Default::default()
    };
    let role_kind = string(o, "/roleRef/kind").unwrap_or("Role");
    let link = match string(o, "/roleRef/name") {
        Some(name) if o["roleRef"]["apiGroup"] == "rbac.authorization.k8s.io" => b.model.link(
            RBAC,
            role_kind,
            if role_kind == "Role" { ns } else { None },
            name,
            None,
        ),
        _ => 0,
    };
    fact_link(
        b,
        &mut s,
        "Role",
        "/roleRef",
        &list::role_ref(o).unwrap_or_else(|| MISSING.into()),
        "",
        link,
    );
    finish(b, s);
    let rows = array(o, "/subjects")
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, subject)| {
            let at = |key: &str| format!("/subjects/{i}/{key}");
            let kind = string(subject, "/kind").unwrap_or(MISSING);
            let name = string(subject, "/name");
            let account = kind == "ServiceAccount";
            let namespace = account
                .then(|| list::subject_namespace(o, subject))
                .flatten();
            let link = match (account, name) {
                (true, Some(name)) if namespace.is_some() => {
                    b.model.link("v1", "ServiceAccount", namespace, name, None)
                }
                _ => 0,
            };
            // The subject's API group is implied by its kind.
            b.covered.insert(at("apiGroup"));
            vec![
                cell(kind, at("kind")),
                Cell(text(name.unwrap_or(MISSING)), at("name"), "", link),
                cell(namespace.unwrap_or(MISSING), at("namespace")),
            ]
        })
        .collect();
    table(b, "Subjects", &["Kind", "Name", "Namespace"], rows);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn section<'a>(m: &'a DetailModel, title: &str) -> &'a DetailSection {
        m.sections
            .iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| {
                panic!(
                    "{title} in {:?}",
                    m.sections.iter().map(|s| &s.title).collect::<Vec<_>>()
                )
            })
    }
    fn facts(m: &DetailModel, title: &str) -> Vec<(String, String)> {
        section(m, title)
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.value.clone()))
            .collect()
    }
    fn rows(m: &DetailModel, title: &str) -> Vec<Vec<String>> {
        section(m, title)
            .rows
            .iter()
            .map(|r| r.cells.iter().map(|c| c.value.clone()).collect())
            .collect()
    }
    fn titles(m: &DetailModel) -> Vec<&str> {
        m.sections.iter().map(|s| s.title.as_str()).collect()
    }
    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect()
    }
    fn opened(m: &DetailModel, link: u32) -> (String, String, String) {
        assert!(link > 0, "links");
        let l = &m.links[link as usize - 1];
        (l.kind.clone(), l.namespace.clone(), l.name.clone())
    }
    #[test]
    fn service_account_reads_automount_and_opens_its_secrets() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"web","namespace":"shop"},"automountServiceAccountToken":false,"imagePullSecrets":[{"name":"regcred"}],"secrets":[{"name":"web-token"}]}),
        );
        assert_eq!(facts(&m, "Account"), pairs(&[("Automount token", "No")]));
        assert_eq!(
            rows(&m, "Secrets"),
            [["regcred", "Image pull"], ["web-token", "Mountable"]]
        );
        assert_eq!(
            opened(&m, section(&m, "Secrets").rows[1].cells[0].link),
            ("Secret".into(), "shop".into(), "web-token".into())
        );
        assert_eq!(titles(&m), ["Account", "Secrets", "Metadata"]);
        assert!(m.sections.iter().all(|s| s.note.is_empty()));
        let bare = project(
            &json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"default","namespace":"shop"}}),
        );
        assert_eq!(
            facts(&bare, "Account"),
            pairs(&[("Automount token", "Yes")])
        );
        assert_eq!(titles(&bare), ["Account", "Metadata"]);
    }
    #[test]
    fn role_rules_table_marks_wildcards_and_shows_urls_only_when_named() {
        let m = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"Role","metadata":{"name":"reader","namespace":"shop"},"rules":[
                {"apiGroups":[""],"resources":["pods","pods/log"],"verbs":["get","list"]},
                {"apiGroups":["apps"],"resources":["deployments"],"resourceNames":["web"],"verbs":["patch"]}
            ]}),
        );
        assert_eq!(facts(&m, "Role"), pairs(&[("Rules", "2")]));
        assert_eq!(
            section(&m, "Rules").columns,
            ["API groups", "Resources", "Resource names", "Verbs"]
        );
        assert_eq!(
            rows(&m, "Rules"),
            [
                ["core", "pods, pods/log", MISSING, "get, list"],
                ["apps", "deployments", "web", "patch"]
            ]
        );
        assert!(
            !m.sections.iter().any(|s| s.title == "Additional fields"),
            "the table covers every rule field"
        );
        assert_eq!(titles(&m), ["Role", "Rules", "Metadata"]);
        let admin = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":{"name":"admin-ish","labels":{"rbac.authorization.k8s.io/aggregate-to-admin":"true","team":"platform"}},
                "aggregationRule":{"clusterRoleSelectors":[{"matchLabels":{"rbac.example.com/aggregate-to-ops":"true"}},{"matchExpressions":[{"key":"tier","operator":"Exists"}]}]},
                "rules":[{"apiGroups":["*"],"resources":["*"],"verbs":["*"]},{"apiGroups":["batch"],"resources":["*"],"verbs":["*"]},{"apiGroups":[""],"resources":["secrets"],"verbs":["*"]},{"nonResourceURLs":["*"],"verbs":["*"]}]}),
        );
        assert_eq!(
            facts(&admin, "Role"),
            pairs(&[
                ("Rules", "4"),
                (
                    "All verbs",
                    "All resources · All resources in batch · All non-resource URLs"
                ),
                ("Aggregates", "rbac.example.com/aggregate-to-ops=true\ntier"),
                ("Aggregated into", "admin"),
            ])
        );
        let role = section(&admin, "Role");
        assert_eq!(role.fields[1].tone, "warning");
        assert_eq!(role.fields[2].tone, LABELS);
        let rules = section(&admin, "Rules");
        assert_eq!(rules.columns.len(), 5);
        assert_eq!(
            rows(&admin, "Rules")[3],
            [MISSING, MISSING, MISSING, "*", "*"]
        );
        let tones = |row: usize| -> Vec<&str> {
            rules.rows[row]
                .cells
                .iter()
                .map(|c| c.tone.as_str())
                .collect()
        };
        // Every `*` in Resources, Verbs or URLs warns, as in the list.
        assert_eq!(tones(0), ["", "warning", "", "warning", ""]);
        assert_eq!(tones(1), ["", "warning", "", "warning", ""]);
        assert_eq!(tones(2), ["", "", "", "warning", ""], "* verbs on secrets");
        assert_eq!(tones(3), ["", "", "", "warning", "warning"]);
        // The aggregation label reads as a fact, not again under Metadata.
        let metadata: Vec<_> = section(&admin, "Metadata")
            .fields
            .iter()
            .map(|f| f.value.as_str())
            .collect();
        assert!(metadata.contains(&"platform"));
        assert!(!metadata.contains(&"true"), "{metadata:?}");
        let plain = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":{"name":"empty"}}),
        );
        assert_eq!(facts(&plain, "Role"), pairs(&[("Rules", "0")]));
        assert_eq!(titles(&plain), ["Role", "Metadata"]);
    }
    #[test]
    fn bindings_open_their_role_and_service_accounts() {
        let m = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBinding","metadata":{"name":"readers","namespace":"shop"},
                "roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":"reader"},
                "subjects":[{"kind":"User","name":"alice","apiGroup":"rbac.authorization.k8s.io"},{"kind":"Group","name":"devs","apiGroup":"rbac.authorization.k8s.io"},{"kind":"ServiceAccount","name":"web"},{"kind":"ServiceAccount","name":"ci","namespace":"build"}]}),
        );
        assert_eq!(facts(&m, "Binding"), pairs(&[("Role", "Role/reader")]));
        assert_eq!(
            opened(&m, section(&m, "Binding").fields[0].link),
            ("Role".into(), "shop".into(), "reader".into())
        );
        assert_eq!(
            rows(&m, "Subjects"),
            [
                ["User", "alice", MISSING],
                ["Group", "devs", MISSING],
                ["ServiceAccount", "web", "shop"],
                ["ServiceAccount", "ci", "build"],
            ]
        );
        let subjects = section(&m, "Subjects");
        assert_eq!(subjects.rows[0].cells[1].link, 0);
        assert_eq!(
            opened(&m, subjects.rows[3].cells[1].link),
            ("ServiceAccount".into(), "build".into(), "ci".into())
        );
        assert_eq!(titles(&m), ["Binding", "Subjects", "Metadata"]);
        assert!(m.sections.iter().all(|s| s.note.is_empty()));
        let cluster = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRoleBinding","metadata":{"name":"admins"},
                "roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"ClusterRole","name":"cluster-admin"},
                "subjects":[{"kind":"ServiceAccount","name":"orphan"}]}),
        );
        let role = opened(&cluster, section(&cluster, "Binding").fields[0].link);
        assert_eq!(
            role,
            ("ClusterRole".into(), "".into(), "cluster-admin".into())
        );
        assert_eq!(
            rows(&cluster, "Subjects"),
            [["ServiceAccount", "orphan", MISSING]]
        );
        assert_eq!(section(&cluster, "Subjects").rows[0].cells[1].link, 0);
        let empty = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRoleBinding","metadata":{"name":"none"}}),
        );
        assert_eq!(facts(&empty, "Binding"), pairs(&[("Role", MISSING)]));
        assert_eq!(titles(&empty), ["Binding", "Metadata"]);
    }
    #[test]
    fn rules_tables_share_the_global_bound() {
        let rules: Vec<Value> = (0..500)
            .map(|i| json!({"apiGroups":[""],"resources":[format!("r{i}")],"verbs":["get"]}))
            .collect();
        let m = project(
            &json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","rules":rules}),
        );
        assert!(m.limited);
        assert_eq!(section(&m, "Rules").rows.len(), 32);
        assert_eq!(facts(&m, "Role")[0].1, "500");
        assert!(
            m.sections
                .iter()
                .map(DetailSection::cell_count)
                .sum::<usize>()
                <= MAX_FIELDS
        );
    }
}
