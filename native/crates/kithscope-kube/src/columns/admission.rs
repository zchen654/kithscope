//! Mutating and validating webhook configurations, ValidatingAdmissionPolicies
//! and their bindings. Webhook configurations are cluster-scoped and hold a list
//! of webhooks rather than a spec.
use super::{Align, Cell, Column, Kind, SortKey};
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
const fn end(column: Column) -> Column {
    Column {
        align: Align::End,
        ..column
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
/// The first `limit` items, then "+N".
fn listed(items: Vec<String>, limit: usize) -> String {
    let more = items.len().saturating_sub(limit);
    let mut text = items.into_iter().take(limit).collect::<Vec<_>>().join(", ");
    if more > 0 {
        text.push_str(&format!(" +{more}"));
    }
    text
}
/// Distinct values in first-seen order.
fn distinct<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for value in values {
        if !seen.iter().any(|s| s == value) {
            seen.push(value.to_owned());
        }
    }
    seen
}

/// Where a webhook is called: "namespace/service:port/path" or its URL.
pub fn webhook_endpoint(webhook: &Value) -> Option<String> {
    let config = &webhook["clientConfig"];
    if let Some(url) = string(config, "/url") {
        return Some(url.to_owned());
    }
    let service = &config["service"];
    let (namespace, name) = (string(service, "/namespace")?, string(service, "/name")?);
    let mut text = format!("{namespace}/{name}");
    if let Some(port) = service["port"].as_u64().filter(|p| *p != 443) {
        text.push_str(&format!(":{port}"));
    }
    if let Some(path) = string(service, "/path") {
        text.push_str(path);
    }
    Some(text)
}
/// A webhook's failure policy as the API server applies it (default Fail).
pub fn failure_policy(item: &Value) -> &str {
    string(item, "/failurePolicy").unwrap_or("Fail")
}
/// The resources a list of admission rules targets, as "deployments, pods".
pub fn rule_resources(rules: &[Value]) -> Vec<String> {
    distinct(
        rules
            .iter()
            .flat_map(|r| array(r, "/resources"))
            .filter_map(Value::as_str),
    )
}

pub(crate) static WEBHOOK_CONFIGURATION: Kind = Kind {
    columns: &[
        end(column("webhooks", "Webhooks", 80., 1, false)),
        column("failure-policy", "Failure policy", 110., 2, false),
        column("webhook-endpoint", "Endpoint", 220., 3, true),
        column("admission-targets", "Targets", 200., 4, false),
    ],
    cells: webhook_configuration,
};
fn webhook_configuration(o: &Value) -> Vec<Cell> {
    let webhooks = array(o, "/webhooks");
    let policies = distinct(webhooks.iter().map(failure_policy));
    let endpoints: Vec<String> = webhooks.iter().filter_map(webhook_endpoint).collect();
    let endpoints = distinct(endpoints.iter().map(String::as_str));
    let rules: Vec<Value> = webhooks
        .iter()
        .flat_map(|w| array(w, "/rules"))
        .cloned()
        .collect();
    let targets = rule_resources(&rules);
    vec![
        Cell::number(webhooks.len().to_string(), webhooks.len() as f64),
        if webhooks.is_empty() {
            Cell::missing()
        } else {
            Cell::text(policies.join(", "))
        },
        if endpoints.is_empty() {
            Cell::missing()
        } else {
            Cell::text(listed(endpoints, 2))
        },
        if targets.is_empty() {
            Cell::missing()
        } else {
            Cell::text(listed(targets, 4))
        },
    ]
}

pub(crate) static VALIDATING_ADMISSION_POLICY: Kind = Kind {
    columns: &[
        column("failure-policy", "Failure policy", 110., 2, false),
        column("param-kind", "Param kind", 140., 3, false),
        end(column("validations", "Validations", 90., 1, false)),
        column("admission-targets", "Targets", 200., 4, true),
    ],
    cells: validating_admission_policy,
};
fn validating_admission_policy(o: &Value) -> Vec<Cell> {
    let validations = array(o, "/spec/validations").len();
    let targets = rule_resources(array(o, "/spec/matchConstraints/resourceRules"));
    vec![
        Cell::text(failure_policy(&o["spec"])),
        string(o, "/spec/paramKind/kind").map_or_else(Cell::missing, Cell::text),
        Cell::number(validations.to_string(), validations as f64),
        if targets.is_empty() {
            Cell::missing()
        } else {
            Cell::text(listed(targets, 4))
        },
    ]
}

pub(crate) static VALIDATING_ADMISSION_POLICY_BINDING: Kind = Kind {
    columns: &[
        column("/spec/policyName", "Policy", 200., 1, true),
        column("validation-actions", "Actions", 130., 2, false),
        column("param-ref", "Param", 180., 3, false),
    ],
    cells: validating_admission_policy_binding,
};
/// A binding's parameter: "namespace/name", "name", or its selector.
pub fn param_ref(o: &Value) -> Option<String> {
    let param = &o["spec"]["paramRef"];
    if let Some(name) = string(param, "/name") {
        return Some(match string(param, "/namespace") {
            Some(namespace) => format!("{namespace}/{name}"),
            None => name.to_owned(),
        });
    }
    param
        .get("selector")
        .map(super::networking::selector_text)
        .map(|s| if s.is_empty() { "All".into() } else { s })
}
fn validation_actions(o: &Value) -> Vec<String> {
    array(o, "/spec/validationActions")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn validating_admission_policy_binding(o: &Value) -> Vec<Cell> {
    let actions = validation_actions(o);
    vec![
        string(o, "/spec/policyName").map_or_else(Cell::missing, Cell::text),
        if actions.is_empty() {
            Cell::missing()
        } else {
            // Deny sorts first: it is the action that rejects requests.
            let deny = actions.iter().any(|a| a == "Deny");
            Cell::sorted(
                actions.join(", "),
                Some(SortKey::Text(format!(
                    "{}{}",
                    u8::from(!deny),
                    actions.join(",")
                ))),
            )
        },
        param_ref(o).map_or_else(Cell::missing, Cell::text),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn texts(cells: Vec<Cell>) -> Vec<String> {
        cells.into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn webhook_configurations_summarise_their_webhooks() {
        let o = json!({"webhooks":[
            {"name":"a","clientConfig":{"service":{"namespace":"kube-system","name":"lb-webhook","path":"/mutate-v1-pod"}},
             "rules":[{"resources":["pods"]}]},
            {"name":"b","failurePolicy":"Ignore","clientConfig":{"service":{"namespace":"kube-system","name":"lb-webhook","port":9443}},
             "rules":[{"resources":["services","pods"]}]},
            {"name":"c","failurePolicy":"Fail","clientConfig":{"url":"https://hooks.example/validate"},"rules":[{"resources":["ingresses"]}]}
        ]});
        assert_eq!(
            texts(webhook_configuration(&o)),
            [
                "3",
                "Fail, Ignore",
                "kube-system/lb-webhook/mutate-v1-pod, kube-system/lb-webhook:9443 +1",
                "pods, services, ingresses"
            ]
        );
        assert_eq!(
            texts(webhook_configuration(&json!({}))),
            ["0", "—", "—", "—"]
        );
    }

    #[test]
    fn admission_policies_and_bindings_read_their_spec() {
        let policy = json!({"spec":{"paramKind":{"apiVersion":"v1","kind":"ConfigMap"},
            "matchConstraints":{"resourceRules":[{"resources":["deployments"]}]},
            "validations":[{"expression":"object.spec.replicas <= 5"}]}});
        assert_eq!(
            texts(validating_admission_policy(&policy)),
            ["Fail", "ConfigMap", "1", "deployments"]
        );
        let binding = json!({"spec":{"policyName":"replica-limit","validationActions":["Warn","Audit"],
            "paramRef":{"namespace":"policy","name":"limits"}}});
        assert_eq!(
            texts(validating_admission_policy_binding(&binding)),
            ["replica-limit", "Warn, Audit", "policy/limits"]
        );
        let selected = json!({"spec":{"paramRef":{"selector":{}}}});
        assert_eq!(param_ref(&selected).as_deref(), Some("All"));
    }
}
