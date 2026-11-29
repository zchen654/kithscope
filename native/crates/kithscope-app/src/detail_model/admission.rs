//! Mutating and validating webhook configurations, ValidatingAdmissionPolicies
//! and their bindings: one section per webhook (its endpoint opens the Service),
//! then the rules each one matches. The list columns share their readings
//! (`kithscope_kube::columns::admission`).
use super::networking::{Cell, table};
use super::*;
use kithscope_kube::columns::{MISSING, admission as list, workloads::selector_parts};

const ADMISSION: &str = "admissionregistration.k8s.io/v1";
/// Webhooks shown as sections; the rest are counted as limited.
const MAX_WEBHOOKS: usize = 16;

pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "MutatingWebhookConfiguration"
            | "ValidatingWebhookConfiguration"
            | "ValidatingAdmissionPolicy"
            | "ValidatingAdmissionPolicyBinding"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    match kind {
        "MutatingWebhookConfiguration" | "ValidatingWebhookConfiguration" => {
            webhooks(b, o, kind == "MutatingWebhookConfiguration")
        }
        "ValidatingAdmissionPolicy" => policy(b, o),
        "ValidatingAdmissionPolicyBinding" => binding(b, o),
        _ => {}
    }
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
fn strings(o: &Value, path: &str) -> Option<String> {
    let items: Vec<&str> = array(o, path).iter().filter_map(Value::as_str).collect();
    (!items.is_empty()).then(|| items.join(", "))
}
fn section(title: &str) -> DetailSection {
    DetailSection {
        title: text(title),
        ..Default::default()
    }
}
/// One summary fact; skipped when `value` is None.
fn fact(
    b: &mut Builder,
    s: &mut DetailSection,
    name: &str,
    path: &str,
    value: Option<String>,
    tone: &str,
    link: u32,
) {
    let Some(value) = value else {
        return;
    };
    b.push(&mut s.fields, name, path, text(&value), tone);
    if let Some(field) = s.fields.last_mut().filter(|f| f.path == text(path)) {
        field.link = link;
    }
}
fn finish(b: &mut Builder, section: DetailSection) {
    if !section.fields.is_empty() || !section.rows.is_empty() {
        b.model.sections.push(section);
    }
}
/// A selector as chips, or None when it selects everything.
fn selector(value: &Value) -> Option<String> {
    // One chip per requirement: `key in (a, b)` stays whole.
    let parts = selector_parts(value);
    (!parts.is_empty()).then(|| parts.into_iter().take(32).collect::<Vec<_>>().join("\n"))
}
/// One row per admission rule under `base`, led by `owner` when given.
/// A rule's API groups, the empty core group named as RBAC tables name it.
fn api_groups(rule: &Value) -> Option<String> {
    let groups: Vec<&str> = array(rule, "/apiGroups")
        .iter()
        .filter_map(Value::as_str)
        .map(|g| if g.is_empty() { "core" } else { g })
        .collect();
    (!groups.is_empty()).then(|| groups.join(", "))
}
fn rule_rows(rules: &[Value], base: &str, owner: Option<&str>) -> Vec<Vec<Cell>> {
    rules
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, rule)| {
            let at = |key: &str| format!("{base}/{i}/{key}");
            let all = |key: &str| strings(rule, &format!("/{key}")).unwrap_or_else(|| "*".into());
            let mut row = vec![];
            if let Some(owner) = owner {
                row.push(Cell(text(owner), text(&format!("{base}/{i}")), 0));
            }
            row.extend([
                Cell(text(&all("operations")), at("operations"), 0),
                Cell(
                    text(&api_groups(rule).unwrap_or_else(|| "*".into())),
                    at("apiGroups"),
                    0,
                ),
                Cell(text(&all("apiVersions")), at("apiVersions"), 0),
                Cell(text(&all("resources")), at("resources"), 0),
                Cell(text(string(rule, "/scope").unwrap_or("*")), at("scope"), 0),
            ]);
            row
        })
        .collect()
}

fn webhooks(b: &mut Builder, o: &Value, mutating: bool) {
    let all = array(o, "/webhooks");
    if all.len() > MAX_WEBHOOKS {
        b.model.limited = true;
    }
    let mut rules = Vec::new();
    for (i, w) in all.iter().enumerate().take(MAX_WEBHOOKS) {
        let at = |key: &str| format!("/webhooks/{i}/{key}");
        let name = string(w, "/name").unwrap_or(MISSING);
        let mut s = section(name);
        let service = &w["clientConfig"]["service"];
        let link = match (string(service, "/namespace"), string(service, "/name")) {
            (Some(ns), Some(name)) => b.model.link("v1", "Service", Some(ns), name, None),
            _ => 0,
        };
        fact(
            b,
            &mut s,
            "Endpoint",
            &at("clientConfig"),
            Some(list::webhook_endpoint(w).unwrap_or_else(|| MISSING.into())),
            "",
            link,
        );
        fact(
            b,
            &mut s,
            "Failure policy",
            &at("failurePolicy"),
            Some(list::failure_policy(w).into()),
            "",
            0,
        );
        for (label, key) in [
            ("Match policy", "matchPolicy"),
            ("Side effects", "sideEffects"),
        ] {
            fact(
                b,
                &mut s,
                label,
                &at(key),
                string(w, &format!("/{key}")).map(Into::into),
                "",
                0,
            );
        }
        fact(
            b,
            &mut s,
            "Timeout",
            &at("timeoutSeconds"),
            Some(format!("{}s", w["timeoutSeconds"].as_u64().unwrap_or(10))),
            "",
            0,
        );
        if mutating {
            fact(
                b,
                &mut s,
                "Reinvocation",
                &at("reinvocationPolicy"),
                string(w, "/reinvocationPolicy").map(Into::into),
                "",
                0,
            );
        }
        for (label, key) in [
            ("Namespaces", "namespaceSelector"),
            ("Objects", "objectSelector"),
        ] {
            fact(b, &mut s, label, &at(key), selector(&w[key]), LABELS, 0);
        }
        let conditions = array(w, "/matchConditions").len();
        fact(
            b,
            &mut s,
            "Match conditions",
            &at("matchConditions"),
            (conditions > 0).then(|| conditions.to_string()),
            "",
            0,
        );
        fact(
            b,
            &mut s,
            "Review versions",
            &at("admissionReviewVersions"),
            strings(w, "/admissionReviewVersions"),
            "",
            0,
        );
        finish(b, s);
        rules.extend(rule_rows(array(w, "/rules"), &at("rules"), Some(name)));
    }
    table(
        b,
        "Rules",
        &[
            "Webhook",
            "Operations",
            "API groups",
            "Versions",
            "Resources",
            "Scope",
        ],
        rules,
    );
}

fn policy(b: &mut Builder, o: &Value) {
    let mut s = section("Policy");
    let spec = &o["spec"];
    fact(
        b,
        &mut s,
        "Failure policy",
        "/spec/failurePolicy",
        Some(list::failure_policy(spec).into()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Param kind",
        "/spec/paramKind",
        string(spec, "/paramKind/kind").map(|kind| match string(spec, "/paramKind/apiVersion") {
            Some(version) => format!("{kind} · {version}"),
            None => kind.to_owned(),
        }),
        "",
        0,
    );
    let constraints = &spec["matchConstraints"];
    for (label, key) in [
        ("Namespaces", "namespaceSelector"),
        ("Objects", "objectSelector"),
    ] {
        fact(
            b,
            &mut s,
            label,
            &format!("/spec/matchConstraints/{key}"),
            selector(&constraints[key]),
            LABELS,
            0,
        );
    }
    for (label, key) in [
        ("Match conditions", "matchConditions"),
        ("Variables", "variables"),
        ("Audit annotations", "auditAnnotations"),
    ] {
        let count = array(spec, &format!("/{key}")).len();
        fact(
            b,
            &mut s,
            label,
            &format!("/spec/{key}"),
            (count > 0).then(|| count.to_string()),
            "",
            0,
        );
    }
    let warnings = array(o, "/status/typeChecking/expressionWarnings").len();
    fact(
        b,
        &mut s,
        "Type-check warnings",
        "/status/typeChecking",
        (warnings > 0).then(|| warnings.to_string()),
        "warning",
        0,
    );
    if warnings > 0 {
        b.model.status = "Type-check warnings".into();
        b.model.tone = "warning".into();
    }
    finish(b, s);
    table(
        b,
        "Validations",
        &["Expression", "Message", "Reason"],
        array(spec, "/validations")
            .iter()
            .enumerate()
            .take(33)
            .map(|(i, v)| {
                let at = |key: &str| format!("/spec/validations/{i}/{key}");
                vec![
                    Cell(
                        text(string(v, "/expression").unwrap_or(MISSING)),
                        at("expression"),
                        0,
                    ),
                    Cell(
                        text(
                            string(v, "/message")
                                .or_else(|| string(v, "/messageExpression"))
                                .unwrap_or(MISSING),
                        ),
                        at("message"),
                        0,
                    ),
                    Cell(
                        text(string(v, "/reason").unwrap_or("Invalid")),
                        at("reason"),
                        0,
                    ),
                ]
            })
            .collect::<Vec<_>>(),
    );
    resource_rules(
        b,
        array(constraints, "/resourceRules"),
        "/spec/matchConstraints/resourceRules",
    );
}

fn binding(b: &mut Builder, o: &Value) {
    let mut s = section("Binding");
    let name = string(o, "/spec/policyName");
    let link = name.map_or(0, |name| {
        b.model
            .link(ADMISSION, "ValidatingAdmissionPolicy", None, name, None)
    });
    fact(
        b,
        &mut s,
        "Policy",
        "/spec/policyName",
        Some(name.unwrap_or(MISSING).into()),
        "",
        link,
    );
    fact(
        b,
        &mut s,
        "Actions",
        "/spec/validationActions",
        strings(o, "/spec/validationActions"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Param",
        "/spec/paramRef",
        list::param_ref(o),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Missing param",
        "/spec/paramRef/parameterNotFoundAction",
        string(o, "/spec/paramRef/parameterNotFoundAction").map(Into::into),
        "",
        0,
    );
    let resources = &o["spec"]["matchResources"];
    for (label, key) in [
        ("Namespaces", "namespaceSelector"),
        ("Objects", "objectSelector"),
    ] {
        fact(
            b,
            &mut s,
            label,
            &format!("/spec/matchResources/{key}"),
            selector(&resources[key]),
            LABELS,
            0,
        );
    }
    finish(b, s);
    resource_rules(
        b,
        array(resources, "/resourceRules"),
        "/spec/matchResources/resourceRules",
    );
}
fn resource_rules(b: &mut Builder, rules: &[Value], base: &str) {
    table(
        b,
        "Resource rules",
        &["Operations", "API groups", "Versions", "Resources", "Scope"],
        rule_rows(rules, base, None),
    );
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
    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect()
    }

    #[test]
    fn webhook_configurations_show_each_webhook_and_open_its_service() {
        let m = project(
            &json!({"apiVersion":"admissionregistration.k8s.io/v1","kind":"MutatingWebhookConfiguration",
            "metadata":{"name":"lb-webhook"},
            "webhooks":[{"name":"mpod.elbv2.k8s.aws",
                "clientConfig":{"service":{"namespace":"kube-system","name":"lb-webhook-service","path":"/mutate-v1-pod"}},
                "failurePolicy":"Fail","matchPolicy":"Equivalent","sideEffects":"None","timeoutSeconds":10,
                "reinvocationPolicy":"Never","admissionReviewVersions":["v1beta1"],
                "namespaceSelector":{"matchExpressions":[{"key":"elbv2.k8s.aws/pod-readiness-gate-inject","operator":"In","values":["enabled","yes"]}]},
                "rules":[{"operations":["CREATE"],"apiGroups":[""],"apiVersions":["v1"],"resources":["pods"],"scope":"Namespaced"}]}]}),
        );
        assert_eq!(
            facts(&m, "mpod.elbv2.k8s.aws"),
            pairs(&[
                ("Endpoint", "kube-system/lb-webhook-service/mutate-v1-pod"),
                ("Failure policy", "Fail"),
                ("Match policy", "Equivalent"),
                ("Side effects", "None"),
                ("Timeout", "10s"),
                ("Reinvocation", "Never"),
                (
                    "Namespaces",
                    "elbv2.k8s.aws/pod-readiness-gate-inject in (enabled, yes)"
                ),
                ("Review versions", "v1beta1"),
            ])
        );
        let endpoint = &section(&m, "mpod.elbv2.k8s.aws").fields[0];
        assert_ne!(endpoint.link, 0, "the endpoint opens its Service");
        assert_eq!(
            rows(&m, "Rules"),
            [[
                "mpod.elbv2.k8s.aws",
                "CREATE",
                "core",
                "v1",
                "pods",
                "Namespaced"
            ]]
        );
        assert!(
            !m.sections.iter().any(|s| s.title == "Specification"),
            "laid out, not a raw tree"
        );
    }

    #[test]
    fn admission_policies_list_validations_and_bindings_open_their_policy() {
        let m = project(
            &json!({"apiVersion":"admissionregistration.k8s.io/v1","kind":"ValidatingAdmissionPolicy",
            "metadata":{"name":"replica-limit"},
            "spec":{"failurePolicy":"Fail","paramKind":{"apiVersion":"v1","kind":"ConfigMap"},
                "matchConstraints":{"resourceRules":[{"apiGroups":["apps"],"apiVersions":["v1"],"operations":["CREATE","UPDATE"],"resources":["deployments"]}]},
                "validations":[{"expression":"object.spec.replicas <= 5","reason":"Forbidden"}]},
            "status":{"typeChecking":{"expressionWarnings":[{"fieldRef":"spec.validations[0].expression","warning":"x"}]}}}),
        );
        assert_eq!(
            (m.status.as_str(), m.tone.as_str()),
            ("Type-check warnings", "warning")
        );
        assert_eq!(
            facts(&m, "Policy"),
            pairs(&[
                ("Failure policy", "Fail"),
                ("Param kind", "ConfigMap · v1"),
                ("Type-check warnings", "1"),
            ])
        );
        assert_eq!(
            rows(&m, "Validations"),
            [["object.spec.replicas <= 5", "—", "Forbidden"]]
        );
        assert_eq!(
            rows(&m, "Resource rules"),
            [["CREATE, UPDATE", "apps", "v1", "deployments", "*"]]
        );
        let b = project(
            &json!({"apiVersion":"admissionregistration.k8s.io/v1","kind":"ValidatingAdmissionPolicyBinding",
            "metadata":{"name":"replica-limit-binding"},
            "spec":{"policyName":"replica-limit","validationActions":["Deny"],"paramRef":{"name":"limits","namespace":"policy","parameterNotFoundAction":"Deny"}}}),
        );
        assert_eq!(
            facts(&b, "Binding"),
            pairs(&[
                ("Policy", "replica-limit"),
                ("Actions", "Deny"),
                ("Param", "policy/limits"),
                ("Missing param", "Deny"),
            ])
        );
        assert_ne!(section(&b, "Binding").fields[0].link, 0, "the policy opens");
    }
}
