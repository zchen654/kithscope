//! Services, Ingresses, IngressClasses, NetworkPolicies and EndpointSlices.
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
/// At most `limit` items joined by ", ", then "+N".
fn list(items: impl IntoIterator<Item = String>, limit: usize) -> String {
    let items: Vec<String> = items.into_iter().collect();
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
fn scalar(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}
/// IPv4 addresses sort numerically; anything else as lowercase text after them.
fn ip_key(address: &str) -> SortKey {
    match address.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => SortKey::Number(u32::from(v4) as f64),
        _ => SortKey::Text(address.to_lowercase()),
    }
}
/// "k=v, k2=v2" for `matchLabels`, then "key In (a, b)" for expressions;
/// empty when the selector selects everything.
pub fn selector_text(selector: &Value) -> String {
    let mut parts: Vec<String> = selector["matchLabels"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{k}={}", scalar(v)))
        .collect();
    for expression in array(selector, "/matchExpressions") {
        let key = expression["key"].as_str().unwrap_or("?");
        let operator = expression["operator"].as_str().unwrap_or("?");
        let values = array(expression, "/values")
            .iter()
            .map(scalar)
            .collect::<Vec<_>>();
        parts.push(if values.is_empty() {
            match operator {
                "Exists" => key.to_owned(),
                "DoesNotExist" => format!("!{key}"),
                _ => format!("{key} {operator}"),
            }
        } else {
            format!("{key} {} ({})", operator.to_lowercase(), values.join(", "))
        });
    }
    list(parts, 8)
}
/// The addresses a load balancer reports: IPs, else hostnames.
pub fn load_balancer(object: &Value) -> Vec<String> {
    array(object, "/status/loadBalancer/ingress")
        .iter()
        .filter_map(|i| string(i, "/ip").or_else(|| string(i, "/hostname")))
        .map(str::to_owned)
        .collect()
}

pub(crate) static SERVICE: Kind = Kind {
    columns: &[
        column("/spec/type", "Type", 104., 1, false),
        column("cluster-ip", "Cluster IP", 120., 2, false),
        column("external", "External", 140., 4, false),
        column("ports", "Ports", 150., 1, true),
        column("selector", "Selector", 160., 5, true),
    ],
    cells: service,
};
/// One Service port as kubectl reads it, plus its target: `80:31080/TCP→8080`.
pub(crate) fn service_port(port: &Value) -> String {
    let number = port["port"].as_u64().map_or("?".into(), |n| n.to_string());
    let mut text = number.clone();
    if let Some(node) = port["nodePort"].as_u64() {
        text.push_str(&format!(":{node}"));
    }
    text.push_str(&format!("/{}", port["protocol"].as_str().unwrap_or("TCP")));
    if let Some(target) = port.get("targetPort").filter(|t| !t.is_null()) {
        let target = scalar(target);
        if target != number {
            text.push_str(&format!("→{target}"));
        }
    }
    text
}
fn service(o: &Value) -> Vec<Cell> {
    let kind = string(o, "/spec/type").unwrap_or("ClusterIP");
    let external_name = kind == "ExternalName";
    let ips: Vec<String> = {
        let all: Vec<String> = array(o, "/spec/clusterIPs")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if all.is_empty() {
            string(o, "/spec/clusterIP")
                .map(str::to_owned)
                .into_iter()
                .collect()
        } else {
            all
        }
    };
    let cluster_ip = if external_name || ips.is_empty() {
        Cell::missing()
    } else if ips[0] == "None" {
        Cell::sorted("Headless", Some(SortKey::Text("~headless".into())))
    } else {
        Cell::sorted(list(ips.clone(), 2), Some(ip_key(&ips[0])))
    };
    let mut external = load_balancer(o);
    external.extend(
        array(o, "/spec/externalIPs")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    let external = if external_name {
        string(o, "/spec/externalName").map_or_else(Cell::missing, Cell::text)
    } else if !external.is_empty() {
        Cell::sorted(list(external.clone(), 2), Some(ip_key(&external[0])))
    } else if kind == "LoadBalancer" {
        Cell::text("Pending")
    } else {
        Cell::missing()
    };
    let ports = array(o, "/spec/ports");
    let port_cell = if ports.is_empty() {
        Cell::missing()
    } else {
        Cell::number(
            list(ports.iter().map(service_port), 4),
            ports[0]["port"].as_f64().unwrap_or(f64::MAX),
        )
    };
    let selector = o["spec"]["selector"]
        .as_object()
        .filter(|m| !m.is_empty())
        .map_or_else(Cell::missing, |m| {
            Cell::text(list(m.iter().map(|(k, v)| format!("{k}={}", scalar(v))), 8))
        });
    vec![Cell::text(kind), cluster_ip, external, port_cell, selector]
}

pub(crate) static INGRESS: Kind = Kind {
    columns: &[
        column("class", "Class", 110., 2, false),
        column("hosts", "Hosts", 200., 1, true),
        column("address", "Address", 140., 3, false),
        Column {
            align: Align::End,
            ..column("ingress-ports", "Ports", 72., 4, false)
        },
    ],
    cells: ingress,
};
/// The Ingress class, else the legacy annotation.
pub(crate) fn ingress_class(o: &Value) -> Option<&str> {
    string(o, "/spec/ingressClassName")
        .or_else(|| string(o, "/metadata/annotations/kubernetes.io~1ingress.class"))
}
fn ingress(o: &Value) -> Vec<Cell> {
    let mut hosts: Vec<String> = Vec::new();
    for rule in array(o, "/spec/rules") {
        let host = string(rule, "/host").unwrap_or("*").to_owned();
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    if hosts.is_empty() && o.pointer("/spec/defaultBackend").is_some() {
        hosts.push("*".into());
    }
    let address = load_balancer(o);
    let tls = !array(o, "/spec/tls").is_empty();
    vec![
        ingress_class(o).map_or_else(Cell::missing, Cell::text),
        if hosts.is_empty() {
            Cell::missing()
        } else {
            Cell::text(list(hosts, 4))
        },
        if address.is_empty() {
            Cell::missing()
        } else {
            Cell::sorted(list(address.clone(), 2), Some(ip_key(&address[0])))
        },
        if tls {
            Cell::number("80, 443", 443.)
        } else {
            Cell::number("80", 80.)
        },
    ]
}

pub(crate) static ENDPOINT_SLICE: Kind = Kind {
    columns: &[
        column("service", "Service", 150., 1, false),
        column("/addressType", "Address type", 104., 3, false),
        Column {
            align: Align::End,
            ..column("ready", "Ready", 72., 1, false)
        },
        column("slice-ports", "Ports", 140., 2, true),
    ],
    cells: endpoint_slice,
};
/// Ready and total endpoints; an unset ready condition counts as ready, as
/// the API asks consumers to read it.
pub fn endpoint_readiness(slice: &Value) -> (usize, usize) {
    let endpoints = array(slice, "/endpoints");
    let ready = endpoints
        .iter()
        .filter(|e| e.pointer("/conditions/ready") != Some(&Value::Bool(false)))
        .count();
    (ready, endpoints.len())
}
fn endpoint_slice(o: &Value) -> Vec<Cell> {
    let (ready, total) = endpoint_readiness(o);
    let ports = array(o, "/ports");
    vec![
        string(o, "/metadata/labels/kubernetes.io~1service-name")
            .map_or_else(Cell::missing, Cell::text),
        string(o, "/addressType").map_or_else(Cell::missing, Cell::text),
        Cell::number(
            format!("{ready}/{total}"),
            ready as f64 + total as f64 / 1e6,
        ),
        if ports.is_empty() {
            Cell::missing()
        } else {
            Cell::number(
                list(
                    ports.iter().map(|p| {
                        format!(
                            "{}/{}",
                            p["port"].as_u64().map_or("Any".into(), |n| n.to_string()),
                            p["protocol"].as_str().unwrap_or("TCP")
                        )
                    }),
                    4,
                ),
                ports[0]["port"].as_f64().unwrap_or(f64::MAX),
            )
        },
    ]
}

pub(crate) static ENDPOINTS: Kind = Kind {
    columns: &[
        Column {
            align: Align::End,
            ..column("endpoints-ready", "Ready", 72., 1, false)
        },
        column("addresses", "Endpoints", 220., 1, true),
    ],
    cells: endpoints,
};
/// Legacy Endpoints: ready addresses as `ip:port` (kubectl's ENDPOINTS), and
/// how many of all addresses are ready.
fn endpoints(o: &Value) -> Vec<Cell> {
    let (mut ready, mut total) = (0, 0);
    let mut shown = Vec::new();
    for subset in array(o, "/subsets") {
        let ports: Vec<u64> = array(subset, "/ports")
            .iter()
            .filter_map(|p| p["port"].as_u64())
            .collect();
        let addresses = array(subset, "/addresses");
        ready += addresses.len();
        total += addresses.len() + array(subset, "/notReadyAddresses").len();
        for address in addresses {
            let ip = string(address, "/ip").unwrap_or("?");
            if ports.is_empty() {
                shown.push(ip.to_owned());
            }
            shown.extend(ports.iter().map(|p| format!("{ip}:{p}")));
        }
    }
    vec![
        Cell::number(
            format!("{ready}/{total}"),
            ready as f64 + total as f64 / 1e6,
        ),
        if shown.is_empty() {
            Cell::missing()
        } else {
            Cell::text(list(shown, 3))
        },
    ]
}

pub(crate) static NETWORK_POLICY: Kind = Kind {
    columns: &[
        column("pod-selector", "Pod selector", 170., 1, true),
        column("policy-types", "Policy types", 120., 2, false),
        column("rules", "Rules", 170., 1, true),
    ],
    cells: network_policy,
};
/// The directions a policy isolates: `policyTypes`, else Ingress plus Egress
/// when it has egress rules (the API default).
pub fn policy_types(o: &Value) -> Vec<&'static str> {
    let declared = array(o, "/spec/policyTypes");
    let has = |name: &str| declared.iter().any(|v| v == name);
    if declared.is_empty() {
        let mut types = vec!["Ingress"];
        if !array(o, "/spec/egress").is_empty() {
            types.push("Egress");
        }
        types
    } else {
        ["Ingress", "Egress"]
            .into_iter()
            .filter(|t| has(t))
            .collect()
    }
}
/// How one isolated direction reads: "Deny all ingress", "Allow all egress"
/// or "2 ingress".
pub fn direction_summary(o: &Value, direction: &str) -> String {
    let lower = direction.to_lowercase();
    let rules = array(o, &format!("/spec/{lower}"));
    if rules.is_empty() {
        format!("Deny all {lower}")
    } else if rules
        .iter()
        .any(|r| r.as_object().is_none_or(|m| m.is_empty()))
    {
        format!("Allow all {lower}")
    } else {
        format!("{} {lower}", rules.len())
    }
}
fn network_policy(o: &Value) -> Vec<Cell> {
    let types = policy_types(o);
    let selector = selector_text(&o["spec"]["podSelector"]);
    let rules = array(o, "/spec/ingress").len() + array(o, "/spec/egress").len();
    vec![
        if selector.is_empty() {
            Cell::sorted("All Pods", Some(SortKey::Text(String::new())))
        } else {
            Cell::text(selector)
        },
        Cell::text(types.join(", ")),
        Cell::number(
            types
                .iter()
                .map(|t| direction_summary(o, t))
                .collect::<Vec<_>>()
                .join(" · "),
            rules as f64,
        ),
    ]
}

pub(crate) static INGRESS_CLASS: Kind = Kind {
    columns: &[
        column("/spec/controller", "Controller", 220., 1, true),
        column("default", "Default", 80., 2, false),
        column("parameters", "Parameters", 180., 3, true),
    ],
    cells: ingress_class_cells,
};
/// Whether the class is the cluster default.
pub fn default_class(o: &Value) -> bool {
    string(
        o,
        "/metadata/annotations/ingressclass.kubernetes.io~1is-default-class",
    ) == Some("true")
}
/// "Kind name" of the parameters reference, with its namespace when scoped.
pub fn parameters(o: &Value) -> Option<String> {
    let p = o.pointer("/spec/parameters").filter(|p| p.is_object())?;
    let mut text = format!(
        "{} {}",
        string(p, "/kind").unwrap_or("Resource"),
        string(p, "/name").unwrap_or("?")
    );
    if let Some(namespace) = string(p, "/namespace") {
        text.push_str(&format!(" · {namespace}"));
    }
    Some(text)
}
fn ingress_class_cells(o: &Value) -> Vec<Cell> {
    vec![
        string(o, "/spec/controller").map_or_else(Cell::missing, Cell::text),
        if default_class(o) {
            Cell::sorted("Yes", Some(SortKey::Number(0.)))
        } else {
            Cell::sorted("No", Some(SortKey::Number(1.)))
        },
        parameters(o).map_or_else(Cell::missing, Cell::text),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::{MISSING, compare, sort_key};
    use super::*;
    use serde_json::json;
    fn texts(kind: &Kind, o: Value) -> Vec<String> {
        let cells = (kind.cells)(&o);
        assert_eq!(cells.len(), kind.columns.len());
        cells.into_iter().map(|c| c.text).collect()
    }
    #[test]
    fn service_columns_read_like_kubectl_with_targets_and_edge_cases() {
        let cluster = json!({"apiVersion":"v1","kind":"Service","spec":{"type":"ClusterIP","clusterIP":"10.0.0.8","clusterIPs":["10.0.0.8"],"selector":{"app":"web","tier":"fe"},"ports":[{"port":80,"targetPort":8080,"protocol":"TCP"},{"port":443,"targetPort":443}]}});
        assert_eq!(
            texts(&SERVICE, cluster),
            [
                "ClusterIP",
                "10.0.0.8",
                MISSING,
                "80/TCP→8080, 443/TCP",
                "app=web, tier=fe"
            ]
        );
        let headless =
            json!({"spec":{"clusterIP":"None","ports":[{"port":5432,"targetPort":"pg"}]}});
        assert_eq!(
            texts(&SERVICE, headless)[..4],
            ["ClusterIP", "Headless", MISSING, "5432/TCP→pg"]
        );
        let external = json!({"spec":{"type":"ExternalName","externalName":"db.example.com"}});
        assert_eq!(
            texts(&SERVICE, external),
            ["ExternalName", MISSING, "db.example.com", MISSING, MISSING]
        );
        let pending = json!({"spec":{"type":"LoadBalancer","clusterIP":"10.0.0.9","ports":[{"port":443,"nodePort":31443,"protocol":"TCP","targetPort":"https"}]},"status":{"loadBalancer":{}}});
        assert_eq!(texts(&SERVICE, pending.clone())[2], "Pending");
        assert_eq!(texts(&SERVICE, pending)[3], "443:31443/TCP→https");
        let assigned = json!({"spec":{"type":"LoadBalancer","clusterIPs":["fd00::8","10.0.0.8"],"ipFamilies":["IPv6","IPv4"]},"status":{"loadBalancer":{"ingress":[{"hostname":"lb.example.com"}]}}});
        let cells = texts(&SERVICE, assigned);
        assert_eq!(cells[1], "fd00::8, 10.0.0.8");
        assert_eq!(cells[2], "lb.example.com");
        let ips = json!({"spec":{"externalIPs":["203.0.113.4"],"selector":{}}});
        assert_eq!(texts(&SERVICE, ips)[2..], ["203.0.113.4", MISSING, MISSING]);
    }
    #[test]
    fn numeric_and_ip_columns_sort_by_value() {
        let at = |ip: &str, port: u64| json!({"apiVersion":"v1","kind":"Service","spec":{"clusterIP":ip,"ports":[{"port":port}]}});
        let (a, b) = (at("10.0.0.9", 8080), at("10.0.0.10", 443));
        assert_eq!(
            compare(
                &sort_key(&a, "cluster-ip"),
                &sort_key(&b, "cluster-ip"),
                false
            ),
            std::cmp::Ordering::Less,
            "10.0.0.9 before 10.0.0.10"
        );
        assert_eq!(
            compare(&sort_key(&a, "ports"), &sort_key(&b, "ports"), false),
            std::cmp::Ordering::Greater,
            "443 before 8080"
        );
        let none = json!({"apiVersion":"v1","kind":"Service","spec":{"type":"ExternalName"}});
        assert_eq!(
            compare(
                &sort_key(&none, "cluster-ip"),
                &sort_key(&a, "cluster-ip"),
                true
            ),
            std::cmp::Ordering::Greater,
            "missing stays last when descending"
        );
        let slice = |ready: bool| json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSlice","endpoints":[{"conditions":{"ready":ready}},{"conditions":{}}]});
        assert_eq!(
            compare(
                &sort_key(&slice(false), "ready"),
                &sort_key(&slice(true), "ready"),
                false
            ),
            std::cmp::Ordering::Less
        );
    }
    #[test]
    fn ingress_columns_name_class_hosts_address_and_tls_ports() {
        let o = json!({"metadata":{"annotations":{"kubernetes.io/ingress.class":"legacy"}},"spec":{"rules":[{"host":"a.example.com"},{"host":"a.example.com"},{}],"tls":[{"hosts":["a.example.com"],"secretName":"tls"}]},"status":{"loadBalancer":{"ingress":[{"ip":"203.0.113.9"}]}}});
        assert_eq!(
            texts(&INGRESS, o),
            ["legacy", "a.example.com, *", "203.0.113.9", "80, 443"]
        );
        let bare = json!({"spec":{"ingressClassName":"nginx","defaultBackend":{"service":{"name":"web","port":{"number":80}}}}});
        assert_eq!(texts(&INGRESS, bare), ["nginx", "*", MISSING, "80"]);
    }
    #[test]
    fn endpoint_slice_columns_count_ready_and_keep_unset_ready() {
        let o = json!({"metadata":{"labels":{"kubernetes.io/service-name":"web"}},"addressType":"IPv6","ports":[{"port":8080,"protocol":"TCP"},{"protocol":"UDP"}],"endpoints":[{"addresses":["fd00::1"],"conditions":{"ready":true}},{"addresses":["fd00::2"],"conditions":{"ready":false}},{"addresses":["fd00::3"]}]});
        assert_eq!(
            texts(&ENDPOINT_SLICE, o),
            ["web", "IPv6", "2/3", "8080/TCP, Any/UDP"]
        );
        assert_eq!(
            texts(&ENDPOINT_SLICE, json!({}))[..3],
            [MISSING, MISSING, "0/0"]
        );
    }
    #[test]
    fn legacy_endpoints_list_ready_addresses_with_ports() {
        let o = json!({"subsets":[{"addresses":[{"ip":"10.1.0.4"},{"ip":"10.1.0.5"}],"notReadyAddresses":[{"ip":"10.1.0.6"}],"ports":[{"port":8080},{"port":9090}]}]});
        assert_eq!(
            texts(&ENDPOINTS, o),
            ["2/3", "10.1.0.4:8080, 10.1.0.4:9090, 10.1.0.5:8080 +1"]
        );
        assert_eq!(texts(&ENDPOINTS, json!({})), ["0/0", MISSING]);
    }
    #[test]
    fn network_policy_columns_detect_deny_all_allow_all_and_selectors() {
        let deny = json!({"spec":{"podSelector":{},"policyTypes":["Ingress","Egress"]}});
        assert_eq!(
            texts(&NETWORK_POLICY, deny),
            [
                "All Pods",
                "Ingress, Egress",
                "Deny all ingress · Deny all egress"
            ]
        );
        let implicit = json!({"spec":{"podSelector":{"matchLabels":{"app":"db"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]},{"key":"canary","operator":"DoesNotExist"}]},"ingress":[{"from":[{"podSelector":{}}]},{"ports":[{"port":5432}]}],"egress":[{}]}});
        assert_eq!(
            texts(&NETWORK_POLICY, implicit),
            [
                "app=db, tier in (a, b), !canary",
                "Ingress, Egress",
                "2 ingress · Allow all egress"
            ]
        );
        let ingress_only = json!({"spec":{"podSelector":{"matchLabels":{"app":"web"}}}});
        assert_eq!(
            texts(&NETWORK_POLICY, ingress_only)[1..],
            ["Ingress", "Deny all ingress"]
        );
    }
    #[test]
    fn ingress_class_columns_name_default_and_parameters() {
        let o = json!({"metadata":{"annotations":{"ingressclass.kubernetes.io/is-default-class":"true"}},"spec":{"controller":"k8s.io/ingress-nginx","parameters":{"apiGroup":"k8s.example.com","kind":"IngressParameters","name":"external-lb","scope":"Namespace","namespace":"edge"}}});
        assert_eq!(
            texts(&INGRESS_CLASS, o),
            [
                "k8s.io/ingress-nginx",
                "Yes",
                "IngressParameters external-lb · edge"
            ]
        );
        assert_eq!(
            texts(
                &INGRESS_CLASS,
                json!({"spec":{"controller":"example.com/lb"}})
            ),
            ["example.com/lb", "No", MISSING]
        );
    }
}
