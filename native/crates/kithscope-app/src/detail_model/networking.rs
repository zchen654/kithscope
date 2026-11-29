//! Services, Ingresses, EndpointSlices, NetworkPolicies and IngressClasses:
//! summary facts, then their routing tables. Names of other resources open
//! them (`DetailField::link`). The list columns share their readings
//! (`kithscope_kube::columns::networking`).
use super::*;
use kithscope_kube::columns::{MISSING, networking as list};

/// The kinds this module owns; their generic fact list and tables are skipped.
pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "Service" | "Ingress" | "EndpointSlice" | "NetworkPolicy" | "IngressClass"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    match kind {
        "Service" => service(b, o),
        "Ingress" => ingress(b, o),
        "EndpointSlice" => endpoint_slice(b, o),
        "NetworkPolicy" => network_policy(b, o),
        "IngressClass" => ingress_class(b, o),
        _ => {}
    }
}

/// One table cell: shown value, source path, link.
pub(crate) struct Cell(pub String, pub String, pub u32);
fn cell(value: impl AsRef<str>, path: impl AsRef<str>) -> Cell {
    Cell(text(value.as_ref()), text(path.as_ref()), 0)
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
fn yes_no(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "Yes",
        Some(false) => "No",
        None => MISSING,
    }
}
fn namespace(o: &Value) -> Option<&str> {
    string(o, "/metadata/namespace")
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
/// Fields of `section`, then the section itself when it holds any.
fn finish(b: &mut Builder, section: DetailSection) {
    if !section.fields.is_empty() || !section.rows.is_empty() {
        b.model.sections.push(section);
    }
}
/// Rows of linked cells, within the projection's global field bound.
pub(crate) fn table(
    b: &mut Builder,
    title: &str,
    columns: &[&str],
    rows: impl IntoIterator<Item = Vec<Cell>>,
) {
    let mut section = DetailSection {
        title: title.into(),
        ..Default::default()
    };
    fill(b, &mut section, columns, rows);
    finish(b, section);
}
/// Adds `rows` (at most 32) under `columns` to `section`.
fn fill(
    b: &mut Builder,
    section: &mut DetailSection,
    columns: &[&str],
    rows: impl IntoIterator<Item = Vec<Cell>>,
) {
    section.columns = columns.iter().map(|s| (*s).into()).collect();
    for row in rows {
        if section.rows.len() >= 32 || b.remaining < columns.len() {
            b.model.limited = true;
            break;
        }
        let mut cells = Vec::new();
        for (name, Cell(value, path, link)) in columns.iter().zip(row) {
            b.remaining -= 1;
            b.covered.insert(path.clone());
            cells.push(DetailField {
                id: (MAX_FIELDS - b.remaining) as u32,
                name: (*name).into(),
                value,
                path,
                tone: String::new(),
                group: vec![],
                link,
            });
        }
        section.rows.push(DetailRow { cells });
    }
}
/// A label selector as chips: one `key=value` (or expression) per line.
/// One chip per requirement: a LabelSelector's expressions stay whole
/// (`tier in (a, b)` is one chip).
fn selector_chips(selector: &Value) -> Option<String> {
    if selector.get("matchLabels").is_some() || selector.get("matchExpressions").is_some() {
        let parts = kithscope_kube::columns::workloads::selector_parts(selector);
        return (!parts.is_empty())
            .then(|| parts.into_iter().take(32).collect::<Vec<_>>().join("\n"));
    }
    let text = list::selector_text(selector);
    (!text.is_empty()).then(|| text.replace(", ", "\n"))
}
fn labels_of(map: &Value) -> Option<String> {
    let map = map.as_object().filter(|m| !m.is_empty())?;
    Some(
        map.iter()
            .take(32)
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn service(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Routing".into(),
        ..Default::default()
    };
    let kind = string(o, "/spec/type").unwrap_or("ClusterIP");
    fact(b, &mut s, "Type", "/spec/type", Some(kind.into()), "", 0);
    if kind != "ExternalName" {
        let ips: Vec<&str> = array(o, "/spec/clusterIPs")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let ips = if ips.is_empty() {
            string(o, "/spec/clusterIP").into_iter().collect()
        } else {
            ips
        };
        fact(
            b,
            &mut s,
            "Cluster IP",
            "/spec/clusterIPs",
            Some(match ips.first() {
                None => MISSING.into(),
                Some(&"None") => "None (headless)".into(),
                Some(_) => ips.join(", "),
            }),
            "",
            0,
        );
        let families = array(o, "/spec/ipFamilies")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        fact(
            b,
            &mut s,
            "IP families",
            "/spec/ipFamilies",
            (!families.is_empty()).then(|| match string(o, "/spec/ipFamilyPolicy") {
                Some(policy) => format!("{families} · {policy}"),
                None => families,
            }),
            "",
            0,
        );
    }
    let balancer = list::load_balancer(o);
    let external_ips: Vec<&str> = array(o, "/spec/externalIPs")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    match kind {
        "ExternalName" => fact(
            b,
            &mut s,
            "External name",
            "/spec/externalName",
            Some(string(o, "/spec/externalName").unwrap_or(MISSING).into()),
            "",
            0,
        ),
        "LoadBalancer" => fact(
            b,
            &mut s,
            "Load balancer",
            "/status/loadBalancer/ingress",
            Some(if balancer.is_empty() {
                "Pending".into()
            } else {
                balancer.join(", ")
            }),
            if balancer.is_empty() { "warning" } else { "" },
            0,
        ),
        _ => {}
    }
    fact(
        b,
        &mut s,
        "External IPs",
        "/spec/externalIPs",
        (!external_ips.is_empty()).then(|| external_ips.join(", ")),
        "",
        0,
    );
    if kind != "ExternalName" {
        fact(
            b,
            &mut s,
            "Selector",
            "/spec/selector",
            Some(labels_of(&o["spec"]["selector"]).unwrap_or_else(|| MISSING.into())),
            LABELS,
            0,
        );
        let affinity = string(o, "/spec/sessionAffinity").unwrap_or("None");
        fact(
            b,
            &mut s,
            "Session affinity",
            "/spec/sessionAffinity",
            Some(
                match o
                    .pointer("/spec/sessionAffinityConfig/clientIP/timeoutSeconds")
                    .and_then(Value::as_u64)
                {
                    Some(timeout) if affinity == "ClientIP" => {
                        format!("ClientIP · {timeout}s timeout")
                    }
                    _ => affinity.into(),
                },
            ),
            "",
            0,
        );
    }
    if matches!(kind, "NodePort" | "LoadBalancer") {
        fact(
            b,
            &mut s,
            "External traffic policy",
            "/spec/externalTrafficPolicy",
            Some(
                string(o, "/spec/externalTrafficPolicy")
                    .unwrap_or("Cluster")
                    .into(),
            ),
            "",
            0,
        );
        fact(
            b,
            &mut s,
            "Health check node port",
            "/spec/healthCheckNodePort",
            o.pointer("/spec/healthCheckNodePort")
                .and_then(Value::as_u64)
                .map(|p| p.to_string()),
            "",
            0,
        );
    }
    fact(
        b,
        &mut s,
        "Internal traffic policy",
        "/spec/internalTrafficPolicy",
        string(o, "/spec/internalTrafficPolicy")
            .filter(|p| *p != "Cluster")
            .map(str::to_owned),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Load balancer class",
        "/spec/loadBalancerClass",
        string(o, "/spec/loadBalancerClass").map(str::to_owned),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Publishes not-ready addresses",
        "/spec/publishNotReadyAddresses",
        (o.pointer("/spec/publishNotReadyAddresses") == Some(&Value::Bool(true)))
            .then(|| "Yes".into()),
        "",
        0,
    );
    finish(b, s);
    let ports = array(o, "/spec/ports");
    let application = ports.iter().any(|p| p.get("appProtocol").is_some());
    let mut columns = vec!["Name", "Port", "Target", "Protocol", "Node port"];
    if application {
        columns.push("Application");
    }
    table(
        b,
        "Ports",
        &columns,
        ports.iter().enumerate().map(|(i, p)| {
            let at = |key: &str| format!("/spec/ports/{i}/{key}");
            let scalar = |key: &str| {
                p.get(key)
                    .filter(|v| !v.is_null())
                    .map_or_else(|| MISSING.into(), super::scalar)
            };
            let mut row = vec![
                cell(scalar("name"), at("name")),
                cell(scalar("port"), at("port")),
                cell(
                    p.get("targetPort")
                        .filter(|v| !v.is_null())
                        .map_or_else(|| scalar("port"), super::scalar),
                    at("targetPort"),
                ),
                cell(p["protocol"].as_str().unwrap_or("TCP"), at("protocol")),
                cell(scalar("nodePort"), at("nodePort")),
            ];
            if application {
                row.push(cell(scalar("appProtocol"), at("appProtocol")));
            }
            row
        }),
    );
}

/// A backend as "service:port", or "Kind name" for a resource backend.
fn backend(b: &mut Builder, o: &Value, path: &str) -> Cell {
    let backend = o.pointer(path).unwrap_or(&Value::Null);
    let ns = namespace(o);
    if let Some(name) = string(backend, "/service/name") {
        let port = string(backend, "/service/port/name")
            .map(str::to_owned)
            .or_else(|| {
                backend
                    .pointer("/service/port/number")
                    .and_then(Value::as_u64)
                    .map(|n| n.to_string())
            });
        let link = b.model.link("v1", "Service", ns, name, None);
        let shown = port.map_or_else(|| name.to_owned(), |port| format!("{name}:{port}"));
        return Cell(text(&shown), text(&format!("{path}/service")), link);
    }
    if let Some(resource) = backend.get("resource") {
        let kind = string(resource, "/kind").unwrap_or("Resource");
        let name = string(resource, "/name").unwrap_or(MISSING);
        return cell(format!("{kind} {name}"), format!("{path}/resource"));
    }
    cell(MISSING, path)
}
fn ingress(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Routing".into(),
        ..Default::default()
    };
    match string(o, "/spec/ingressClassName") {
        Some(class) => {
            let link = b
                .model
                .link("networking.k8s.io/v1", "IngressClass", None, class, None);
            fact(
                b,
                &mut s,
                "Class",
                "/spec/ingressClassName",
                Some(class.into()),
                "",
                link,
            );
        }
        None => fact(
            b,
            &mut s,
            "Class",
            "/metadata/annotations/kubernetes.io~1ingress.class",
            Some(
                string(o, "/metadata/annotations/kubernetes.io~1ingress.class")
                    .map_or_else(|| MISSING.into(), |c| format!("{c} (annotation)")),
            ),
            "",
            0,
        ),
    }
    let address = list::load_balancer(o);
    fact(
        b,
        &mut s,
        "Address",
        "/status/loadBalancer/ingress",
        Some(if address.is_empty() {
            MISSING.into()
        } else {
            address.join(", ")
        }),
        "",
        0,
    );
    if o.pointer("/spec/defaultBackend").is_some() {
        let Cell(value, path, link) = backend(b, o, "/spec/defaultBackend");
        fact(b, &mut s, "Default backend", &path, Some(value), "", link);
    }
    finish(b, s);
    let mut rows = Vec::new();
    for (i, rule) in array(o, "/spec/rules").iter().enumerate().take(64) {
        let host = string(rule, "/host").unwrap_or("*");
        let paths = array(rule, "/http/paths");
        if paths.is_empty() {
            rows.push(vec![
                cell(host, format!("/spec/rules/{i}/host")),
                cell(MISSING, format!("/spec/rules/{i}/http")),
                cell(MISSING, format!("/spec/rules/{i}/http (path type)")),
                cell(MISSING, format!("/spec/rules/{i}/http (backend)")),
            ]);
        }
        for (j, p) in paths.iter().enumerate().take(33) {
            let at = format!("/spec/rules/{i}/http/paths/{j}");
            rows.push(vec![
                cell(host, format!("/spec/rules/{i}/host")),
                cell(string(p, "/path").unwrap_or("/"), format!("{at}/path")),
                cell(
                    string(p, "/pathType").unwrap_or(MISSING),
                    format!("{at}/pathType"),
                ),
                backend(b, o, &format!("{at}/backend")),
            ]);
        }
        if rows.len() > 32 {
            break;
        }
    }
    table(b, "Rules", &["Host", "Path", "Path type", "Backend"], rows);
    let ns = namespace(o).map(str::to_owned);
    let tls: Vec<Vec<Cell>> = array(o, "/spec/tls")
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, entry)| {
            let hosts = array(entry, "/hosts")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            let secret = string(entry, "/secretName");
            vec![
                cell(
                    if hosts.is_empty() { MISSING } else { &hosts },
                    format!("/spec/tls/{i}/hosts"),
                ),
                Cell(
                    text(secret.unwrap_or(MISSING)),
                    format!("/spec/tls/{i}/secretName"),
                    secret.map_or(0, |name| {
                        b.model.link("v1", "Secret", ns.as_deref(), name, None)
                    }),
                ),
            ]
        })
        .collect();
    table(b, "TLS", &["Hosts", "Secret"], tls);
}

fn endpoint_slice(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Slice".into(),
        ..Default::default()
    };
    let ns = namespace(o).map(str::to_owned);
    let service = string(o, "/metadata/labels/kubernetes.io~1service-name");
    let link = service.map_or(0, |name| {
        b.model.link("v1", "Service", ns.as_deref(), name, None)
    });
    fact(
        b,
        &mut s,
        "Service",
        "/metadata/labels/kubernetes.io~1service-name",
        Some(service.unwrap_or(MISSING).into()),
        "",
        link,
    );
    fact(
        b,
        &mut s,
        "Address type",
        "/addressType",
        Some(string(o, "/addressType").unwrap_or(MISSING).into()),
        "",
        0,
    );
    let (ready, total) = list::endpoint_readiness(o);
    fact(
        b,
        &mut s,
        "Ready",
        "/endpoints (ready of total)",
        Some(format!("{ready} of {total}")),
        if ready < total { "warning" } else { "" },
        0,
    );
    fact(
        b,
        &mut s,
        "Managed by",
        "/metadata/labels/endpointslice.kubernetes.io~1managed-by",
        string(
            o,
            "/metadata/labels/endpointslice.kubernetes.io~1managed-by",
        )
        .map(str::to_owned),
        "",
        0,
    );
    finish(b, s);
    let rows: Vec<Vec<Cell>> = array(o, "/endpoints")
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, e)| endpoint_row(b, e, &format!("/endpoints/{i}"), ns.as_deref()))
        .collect();
    table(
        b,
        "Endpoints",
        &[
            "Address",
            "Ready",
            "Serving",
            "Terminating",
            "Pod",
            "Node",
            "Zone",
        ],
        rows,
    );
    let ports = array(o, "/ports");
    let application = ports.iter().any(|p| p.get("appProtocol").is_some());
    let mut columns = vec!["Name", "Port", "Protocol"];
    if application {
        columns.push("Application");
    }
    table(
        b,
        "Ports",
        &columns,
        ports.iter().enumerate().map(|(i, p)| {
            let at = |key: &str| format!("/ports/{i}/{key}");
            let mut row = vec![
                cell(string(p, "/name").unwrap_or(MISSING), at("name")),
                cell(
                    p["port"].as_u64().map_or("Any".into(), |n| n.to_string()),
                    at("port"),
                ),
                cell(p["protocol"].as_str().unwrap_or("TCP"), at("protocol")),
            ];
            if application {
                row.push(cell(
                    string(p, "/appProtocol").unwrap_or(MISSING),
                    at("appProtocol"),
                ));
            }
            row
        }),
    );
}
/// One endpoint: addresses, conditions, its Pod and Node (both open).
pub(crate) fn endpoint_row(b: &mut Builder, e: &Value, at: &str, ns: Option<&str>) -> Vec<Cell> {
    let addresses = array(e, "/addresses")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let condition = |key: &str| {
        cell(
            yes_no(
                e.pointer(&format!("/conditions/{key}"))
                    .and_then(Value::as_bool),
            ),
            format!("{at}/conditions/{key}"),
        )
    };
    let target = &e["targetRef"];
    let pod = (target["kind"] == "Pod")
        .then(|| string(target, "/name"))
        .flatten();
    let pod_link = pod.map_or(0, |name| {
        b.model.link(
            "v1",
            "Pod",
            string(target, "/namespace").or(ns),
            name,
            string(target, "/uid"),
        )
    });
    let node = string(e, "/nodeName");
    let node_link = node.map_or(0, |name| b.model.link("v1", "Node", None, name, None));
    vec![
        cell(
            if addresses.is_empty() {
                MISSING
            } else {
                &addresses
            },
            format!("{at}/addresses"),
        ),
        condition("ready"),
        condition("serving"),
        condition("terminating"),
        Cell(
            text(
                &pod.map(str::to_owned)
                    .or_else(|| {
                        string(target, "/name").map(|n| {
                            format!("{} {n}", target["kind"].as_str().unwrap_or("Resource"))
                        })
                    })
                    .unwrap_or_else(|| MISSING.into()),
            ),
            format!("{at}/targetRef"),
            pod_link,
        ),
        Cell(
            text(node.unwrap_or(MISSING)),
            format!("{at}/nodeName"),
            node_link,
        ),
        cell(string(e, "/zone").unwrap_or(MISSING), format!("{at}/zone")),
    ]
}

/// One NetworkPolicy peer in words.
fn peer(p: &Value) -> String {
    if let Some(block) = p.get("ipBlock") {
        let except = array(block, "/except")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let cidr = string(block, "/cidr").unwrap_or(MISSING);
        return if except.is_empty() {
            cidr.into()
        } else {
            format!("{cidr} except {}", except.join(", "))
        };
    }
    let selector = |key: &str| {
        p.get(key).map(|s| {
            let t = list::selector_text(s);
            if t.is_empty() { "all".to_owned() } else { t }
        })
    };
    match (selector("namespaceSelector"), selector("podSelector")) {
        (Some(ns), Some(pods)) => format!("Namespaces {ns} · Pods {pods}"),
        (Some(ns), None) => format!("Namespaces {ns}"),
        (None, Some(pods)) if pods == "all" => "All Pods in namespace".into(),
        (None, Some(pods)) => format!("Pods {pods}"),
        (None, None) => MISSING.into(),
    }
}
fn policy_port(p: &Value) -> String {
    let protocol = p["protocol"].as_str().unwrap_or("TCP");
    match (
        p.get("port").filter(|v| !v.is_null()),
        p["endPort"].as_u64(),
    ) {
        (Some(port), Some(end)) => format!("{}–{end}/{protocol}", super::scalar(port)),
        (Some(port), None) => format!("{}/{protocol}", super::scalar(port)),
        (None, _) => format!("All/{protocol}"),
    }
}
fn network_policy(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Policy".into(),
        ..Default::default()
    };
    fact(
        b,
        &mut s,
        "Applies to",
        "/spec/podSelector",
        Some(
            selector_chips(&o["spec"]["podSelector"])
                .unwrap_or_else(|| "All Pods in namespace".into()),
        ),
        LABELS,
        0,
    );
    let types = list::policy_types(o);
    fact(
        b,
        &mut s,
        "Policy types",
        "/spec/policyTypes",
        Some(types.join(", ")),
        "",
        0,
    );
    for direction in ["Ingress", "Egress"] {
        let lower = direction.to_lowercase();
        let rules = array(o, &format!("/spec/{lower}")).len();
        let (value, tone) = if !types.contains(&direction) {
            ("Not restricted".to_owned(), "")
        } else if rules == 0 {
            (format!("Denies all {lower}"), "warning")
        } else {
            let summary = list::direction_summary(o, direction);
            if summary.starts_with("Allow all") {
                (format!("Allows all {lower}"), "")
            } else {
                (
                    format!("{rules} rule{}", if rules == 1 { "" } else { "s" }),
                    "",
                )
            }
        };
        fact(
            b,
            &mut s,
            direction,
            &format!("/spec/{lower}"),
            Some(value),
            tone,
            0,
        );
    }
    finish(b, s);
    for (direction, peers, title) in [("ingress", "from", "From"), ("egress", "to", "To")] {
        let rules = array(o, &format!("/spec/{direction}"));
        let rows = rules.iter().enumerate().map(|(i, rule)| {
            let at = format!("/spec/{direction}/{i}");
            let listed = array(rule, &format!("/{peers}"));
            let ports = array(rule, "/ports");
            vec![
                cell(
                    if listed.is_empty() {
                        if direction == "ingress" {
                            "All sources".into()
                        } else {
                            "All destinations".into()
                        }
                    } else {
                        listed
                            .iter()
                            .take(16)
                            .map(peer)
                            .collect::<Vec<_>>()
                            .join("; ")
                    },
                    format!("{at}/{peers}"),
                ),
                cell(
                    if ports.is_empty() {
                        "All ports".into()
                    } else {
                        ports
                            .iter()
                            .take(16)
                            .map(policy_port)
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                    format!("{at}/ports"),
                ),
            ]
        });
        let heading = if direction == "ingress" {
            "Ingress rules"
        } else {
            "Egress rules"
        };
        let rows: Vec<_> = rows.collect();
        table(b, heading, &[title, "Ports"], rows);
    }
}

fn ingress_class(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Class".into(),
        ..Default::default()
    };
    fact(
        b,
        &mut s,
        "Controller",
        "/spec/controller",
        Some(string(o, "/spec/controller").unwrap_or(MISSING).into()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Default",
        "/metadata/annotations/ingressclass.kubernetes.io~1is-default-class",
        Some(if list::default_class(o) { "Yes" } else { "No" }.into()),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Parameters",
        "/spec/parameters",
        Some(list::parameters(o).unwrap_or_else(|| MISSING.into())),
        "",
        0,
    );
    if let Some(group) = string(o, "/spec/parameters/apiGroup") {
        fact(
            b,
            &mut s,
            "Parameters group",
            "/spec/parameters/apiGroup",
            Some(group.into()),
            "",
            0,
        );
    }
    finish(b, s);
}

/// A Service's endpoints, read on the worker when its Overview loads: one
/// label-selected EndpointSlice list (GET). Placed after Ports. Omitted for an
/// ExternalName Service or when EndpointSlices are not served.
pub(crate) async fn service_endpoints(
    connection: &kithscope_kube::Connection,
    target: &kithscope_kube::dynamic::ResourceTarget,
    discovery: Option<&kithscope_kube::dynamic::DiscoverySnapshot>,
    object: &Value,
    model: &mut DetailModel,
) {
    if !target.resource.group.is_empty()
        || target.resource.kind != "Service"
        || object.pointer("/spec/type").and_then(Value::as_str) == Some("ExternalName")
    {
        return;
    }
    let Some(resource) = discovery.and_then(|d| {
        d.resources
            .iter()
            .filter(|r| {
                r.group == "discovery.k8s.io" && r.kind == "EndpointSlice" && r.supports("list")
            })
            .max_by_key(|r| d.preferred_versions.get(&r.group) == Some(&r.version))
            .cloned()
    }) else {
        return;
    };
    let query = kithscope_kube::dynamic::ResourceQuery {
        labels: format!("kubernetes.io/service-name={}", target.name),
        ..Default::default()
    };
    let listed = connection
        .resource_list(
            &resource,
            target.namespace.as_deref(),
            &query,
            target.stamp.generation,
        )
        .await;
    service_endpoint_section(model, object, listed.map(|l| l.objects));
}
/// The Endpoints section from the slices read (or why they could not be).
pub(crate) fn service_endpoint_section(
    model: &mut DetailModel,
    object: &Value,
    slices: Result<Vec<Value>, kithscope_kube::Error>,
) {
    let used: usize = model.sections.iter().map(DetailSection::cell_count).sum();
    let mut b = Builder {
        model: std::mem::take(model),
        remaining: MAX_FIELDS.saturating_sub(used),
        covered: Default::default(),
        protected: vec![],
    };
    let mut s = DetailSection {
        title: "Endpoints".into(),
        ..Default::default()
    };
    let mut rows = Vec::new();
    match slices {
        Ok(slices) => {
            let (mut ready, mut total) = (0, 0);
            for slice in &slices {
                let (r, t) = list::endpoint_readiness(slice);
                ready += r;
                total += t;
            }
            let selector = object["spec"]["selector"]
                .as_object()
                .is_some_and(|m| !m.is_empty());
            let tone = if ready < total || (total == 0 && selector) {
                "warning"
            } else {
                ""
            };
            fact(
                &mut b,
                &mut s,
                "Ready",
                "EndpointSlices (ready of total)",
                Some(if total == 0 {
                    "No endpoints".into()
                } else {
                    format!("{ready} of {total}")
                }),
                tone,
                0,
            );
            let namespace = object["metadata"]["namespace"].as_str().map(str::to_owned);
            for (i, slice) in slices.iter().enumerate() {
                for (j, endpoint) in array(slice, "/endpoints").iter().enumerate() {
                    if rows.len() > 32 {
                        break;
                    }
                    let mut row = endpoint_row(
                        &mut b,
                        endpoint,
                        &format!("EndpointSlice {i} /endpoints/{j}"),
                        namespace.as_deref(),
                    );
                    // Address, Ready, Pod, Node.
                    row.truncate(6);
                    row.drain(2..4);
                    rows.push(row);
                }
            }
        }
        Err(error) => fact(
            &mut b,
            &mut s,
            "Ready",
            "EndpointSlices (ready of total)",
            Some(format!("Cannot list EndpointSlices · {error}")),
            "warning",
            0,
        ),
    }
    fill(&mut b, &mut s, &["Address", "Ready", "Pod", "Node"], rows);
    let at = b
        .model
        .sections
        .iter()
        .position(|s| s.title == "Ports")
        .map_or(1.min(b.model.sections.len()), |i| i + 1);
    // Field ids above the projection's own, as GitOps sections do.
    for (i, field) in s
        .fields
        .iter_mut()
        .chain(s.rows.iter_mut().flat_map(|r| r.cells.iter_mut()))
        .enumerate()
    {
        field.id = 20_000 + i as u32;
    }
    if !s.fields.is_empty() {
        b.model.sections.insert(at, s);
    }
    *model = b.model;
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
    #[test]
    fn selector_expressions_stay_one_chip_each() {
        let selector = serde_json::json!({
            "matchLabels": {"app": "web"},
            "matchExpressions": [{"key": "tier", "operator": "In", "values": ["a", "b"]}]
        });
        assert_eq!(
            super::selector_chips(&selector).unwrap(),
            "app=web\ntier in (a, b)"
        );
    }
    #[test]
    fn service_leads_with_routing_facts_then_ports_without_explanatory_notes() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"web","namespace":"n"},"spec":{"type":"LoadBalancer","clusterIP":"10.0.0.8","clusterIPs":["10.0.0.8","fd00::8"],"ipFamilies":["IPv4","IPv6"],"ipFamilyPolicy":"PreferDualStack","selector":{"app":"web","tier":"fe"},"sessionAffinity":"ClientIP","sessionAffinityConfig":{"clientIP":{"timeoutSeconds":600}},"externalTrafficPolicy":"Local","healthCheckNodePort":32000,"internalTrafficPolicy":"Cluster","ports":[{"name":"http","port":80,"targetPort":8080,"protocol":"TCP","nodePort":31080}]},"status":{"loadBalancer":{}}}),
        );
        assert_eq!(
            facts(&m, "Routing"),
            pairs(&[
                ("Type", "LoadBalancer"),
                ("Cluster IP", "10.0.0.8, fd00::8"),
                ("IP families", "IPv4, IPv6 · PreferDualStack"),
                ("Load balancer", "Pending"),
                ("Selector", "app=web\ntier=fe"),
                ("Session affinity", "ClientIP · 600s timeout"),
                ("External traffic policy", "Local"),
                ("Health check node port", "32000"),
            ])
        );
        assert_eq!(section(&m, "Routing").fields[3].tone, "warning");
        assert_eq!(section(&m, "Routing").fields[4].tone, LABELS);
        assert_eq!(
            section(&m, "Ports").columns,
            ["Name", "Port", "Target", "Protocol", "Node port"]
        );
        assert_eq!(rows(&m, "Ports"), [["http", "80", "8080", "TCP", "31080"]]);
        assert_eq!(&titles(&m)[..2], ["Routing", "Ports"]);
        assert!(m.sections.iter().all(|s| s.note.is_empty()));
        assert!(
            !m.sections
                .iter()
                .any(|s| s.title == "Configuration and observations")
        );
    }
    #[test]
    fn headless_external_name_and_selectorless_services_say_so() {
        let headless = project(
            &json!({"apiVersion":"v1","kind":"Service","spec":{"clusterIP":"None","ports":[{"port":5432,"appProtocol":"postgresql"}]}}),
        );
        let f = facts(&headless, "Routing");
        assert!(f.contains(&("Type".into(), "ClusterIP".into())));
        assert!(f.contains(&("Cluster IP".into(), "None (headless)".into())));
        assert!(f.contains(&("Selector".into(), MISSING.into())));
        assert!(f.contains(&("Session affinity".into(), "None".into())));
        assert_eq!(
            rows(&headless, "Ports"),
            [["—", "5432", "5432", "TCP", "—", "postgresql"]]
        );
        let external = project(
            &json!({"apiVersion":"v1","kind":"Service","spec":{"type":"ExternalName","externalName":"db.example.com"}}),
        );
        assert_eq!(
            facts(&external, "Routing"),
            pairs(&[
                ("Type", "ExternalName"),
                ("External name", "db.example.com")
            ])
        );
        assert!(!external.sections.iter().any(|s| s.title == "Ports"));
    }
    #[test]
    fn ingress_rules_and_tls_open_their_services_secrets_and_class() {
        let m = project(
            &json!({"apiVersion":"networking.k8s.io/v1","kind":"Ingress","metadata":{"name":"public","namespace":"shop"},"spec":{"ingressClassName":"nginx","defaultBackend":{"service":{"name":"fallback","port":{"number":80}}},"rules":[{"host":"shop.example.com","http":{"paths":[{"path":"/api","pathType":"Prefix","backend":{"service":{"name":"api","port":{"name":"http"}}}},{"path":"/","pathType":"Prefix","backend":{"service":{"name":"web","port":{"number":8080}}}}]}},{"http":{"paths":[{"pathType":"ImplementationSpecific","backend":{"resource":{"apiGroup":"k8s.example.com","kind":"StorageBucket","name":"assets"}}}]}}],"tls":[{"hosts":["shop.example.com"],"secretName":"shop-tls"}]},"status":{"loadBalancer":{"ingress":[{"ip":"203.0.113.9"}]}}}),
        );
        assert_eq!(
            facts(&m, "Routing"),
            pairs(&[
                ("Class", "nginx"),
                ("Address", "203.0.113.9"),
                ("Default backend", "fallback:80")
            ])
        );
        assert_eq!(
            rows(&m, "Rules"),
            [
                ["shop.example.com", "/api", "Prefix", "api:http"],
                ["shop.example.com", "/", "Prefix", "web:8080"],
                ["*", "/", "ImplementationSpecific", "StorageBucket assets"],
            ]
        );
        assert_eq!(rows(&m, "TLS"), [["shop.example.com", "shop-tls"]]);
        let link = |title: &str, row: usize, column: usize| {
            let id = section(&m, title).rows[row].cells[column].link;
            assert!(id > 0, "{title} {row} {column} links");
            m.links[id as usize - 1].clone()
        };
        let api = link("Rules", 0, 3);
        assert_eq!(
            (api.kind.as_str(), api.namespace.as_str(), api.name.as_str()),
            ("Service", "shop", "api")
        );
        assert_eq!(link("TLS", 0, 1).kind, "Secret");
        assert_eq!(section(&m, "Rules").rows[2].cells[3].link, 0);
        let class = section(&m, "Routing").fields[0].link;
        assert_eq!(m.links[class as usize - 1].namespace, "");
        assert_eq!(&titles(&m)[..3], ["Routing", "Rules", "TLS"]);
        let bare = project(
            &json!({"apiVersion":"networking.k8s.io/v1","kind":"Ingress","metadata":{"annotations":{"kubernetes.io/ingress.class":"legacy"}}}),
        );
        assert_eq!(
            facts(&bare, "Routing"),
            pairs(&[("Class", "legacy (annotation)"), ("Address", MISSING)])
        );
        assert!(
            !bare
                .sections
                .iter()
                .any(|s| s.title == "TLS" || s.title == "Rules")
        );
    }
    #[test]
    fn endpoint_slice_counts_ready_and_opens_service_pods_and_nodes() {
        let m = project(
            &json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSlice","metadata":{"name":"web-abc","namespace":"n","labels":{"kubernetes.io/service-name":"web","endpointslice.kubernetes.io/managed-by":"endpointslice-controller.k8s.io"}},"addressType":"IPv4","ports":[{"name":"http","port":8080,"protocol":"TCP"},{"protocol":"UDP"}],"endpoints":[{"addresses":["10.1.0.4"],"conditions":{"ready":true,"serving":true,"terminating":false},"nodeName":"node-a","zone":"z1","targetRef":{"kind":"Pod","name":"web-1","namespace":"n","uid":"pod-uid"}},{"addresses":["10.1.0.5"],"conditions":{"ready":false},"hints":{"forZones":[{"name":"z1"}]}}]}),
        );
        assert_eq!(
            facts(&m, "Slice"),
            pairs(&[
                ("Service", "web"),
                ("Address type", "IPv4"),
                ("Ready", "1 of 2"),
                ("Managed by", "endpointslice-controller.k8s.io"),
            ])
        );
        assert_eq!(section(&m, "Slice").fields[2].tone, "warning");
        assert_eq!(
            rows(&m, "Endpoints"),
            [
                ["10.1.0.4", "Yes", "Yes", "No", "web-1", "node-a", "z1"],
                [
                    "10.1.0.5", "No", MISSING, MISSING, MISSING, MISSING, MISSING
                ],
            ]
        );
        let pod = section(&m, "Endpoints").rows[0].cells[4].link;
        assert_eq!(m.links[pod as usize - 1].uid, "pod-uid");
        assert_eq!(
            rows(&m, "Ports"),
            [["http", "8080", "TCP"], [MISSING, "Any", "UDP"]]
        );
        assert!(
            m.sections
                .iter()
                .filter(|s| s.advanced)
                .flat_map(|s| &s.fields)
                .any(|f| f.value == "z1" && f.path.contains("hints")),
            "fields beyond the tables stay available"
        );
    }
    #[test]
    fn network_policy_reads_deny_all_allow_all_and_peers() {
        let deny = project(
            &json!({"apiVersion":"networking.k8s.io/v1","kind":"NetworkPolicy","spec":{"podSelector":{},"policyTypes":["Ingress"]}}),
        );
        assert_eq!(
            facts(&deny, "Policy"),
            pairs(&[
                ("Applies to", "All Pods in namespace"),
                ("Policy types", "Ingress"),
                ("Ingress", "Denies all ingress"),
                ("Egress", "Not restricted"),
            ])
        );
        assert_eq!(section(&deny, "Policy").fields[2].tone, "warning");
        assert!(!deny.sections.iter().any(|s| s.title.ends_with("rules")));
        let m = project(
            &json!({"apiVersion":"networking.k8s.io/v1","kind":"NetworkPolicy","spec":{"podSelector":{"matchLabels":{"app":"db"}},"ingress":[{"from":[{"namespaceSelector":{"matchLabels":{"team":"a"}},"podSelector":{"matchLabels":{"app":"api"}}},{"ipBlock":{"cidr":"10.0.0.0/8","except":["10.1.0.0/16"]}},{"podSelector":{}}],"ports":[{"port":5432},{"port":8000,"endPort":8080,"protocol":"UDP"}]},{}],"egress":[{"to":[{"namespaceSelector":{}}]}]}}),
        );
        assert_eq!(
            facts(&m, "Policy"),
            pairs(&[
                ("Applies to", "app=db"),
                ("Policy types", "Ingress, Egress"),
                ("Ingress", "Allows all ingress"),
                ("Egress", "1 rule"),
            ])
        );
        assert_eq!(
            rows(&m, "Ingress rules"),
            [
                [
                    "Namespaces team=a · Pods app=api; 10.0.0.0/8 except 10.1.0.0/16; All Pods in namespace",
                    "5432/TCP, 8000–8080/UDP"
                ],
                ["All sources", "All ports"],
            ]
        );
        assert_eq!(rows(&m, "Egress rules"), [["Namespaces all", "All ports"]]);
        assert_eq!(section(&m, "Egress rules").columns, ["To", "Ports"]);
    }
    #[test]
    fn ingress_class_names_controller_default_and_parameters() {
        let m = project(
            &json!({"apiVersion":"networking.k8s.io/v1","kind":"IngressClass","metadata":{"annotations":{"ingressclass.kubernetes.io/is-default-class":"true"}},"spec":{"controller":"k8s.io/ingress-nginx","parameters":{"apiGroup":"k8s.example.com","kind":"IngressParameters","name":"external-lb"}}}),
        );
        assert_eq!(
            facts(&m, "Class"),
            pairs(&[
                ("Controller", "k8s.io/ingress-nginx"),
                ("Default", "Yes"),
                ("Parameters", "IngressParameters external-lb"),
                ("Parameters group", "k8s.example.com"),
            ])
        );
        let plain = project(
            &json!({"apiVersion":"networking.k8s.io/v1","kind":"IngressClass","spec":{"controller":"example.com/lb"}}),
        );
        assert_eq!(
            facts(&plain, "Class"),
            pairs(&[
                ("Controller", "example.com/lb"),
                ("Default", "No"),
                ("Parameters", MISSING)
            ])
        );
        assert_eq!(titles(&plain), ["Class", "Metadata"]);
    }
    #[test]
    fn service_endpoints_follow_ports_count_ready_and_keep_denied_reads_visible() {
        let service = json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"web","namespace":"n"},"spec":{"selector":{"app":"web"},"ports":[{"port":80}]}});
        let slice = json!({"endpoints":[{"addresses":["10.1.0.4"],"conditions":{"ready":true},"nodeName":"node-a","targetRef":{"kind":"Pod","name":"web-1","namespace":"n","uid":"u1"}},{"addresses":["10.1.0.5"],"conditions":{"ready":false},"targetRef":{"kind":"Pod","name":"web-2"}}]});
        let mut m = project(&service);
        service_endpoint_section(&mut m, &service, Ok(vec![slice]));
        assert_eq!(&titles(&m)[..3], ["Routing", "Ports", "Endpoints"]);
        assert_eq!(facts(&m, "Endpoints"), pairs(&[("Ready", "1 of 2")]));
        assert_eq!(section(&m, "Endpoints").fields[0].tone, "warning");
        assert_eq!(
            rows(&m, "Endpoints"),
            [
                ["10.1.0.4", "Yes", "web-1", "node-a"],
                ["10.1.0.5", "No", "web-2", MISSING]
            ]
        );
        let pod = section(&m, "Endpoints").rows[1].cells[2].link;
        let link = &m.links[pod as usize - 1];
        assert_eq!((link.kind.as_str(), link.namespace.as_str()), ("Pod", "n"));
        let ids: std::collections::BTreeSet<_> = m
            .sections
            .iter()
            .flat_map(|s| s.fields.iter().chain(s.rows.iter().flat_map(|r| &r.cells)))
            .map(|f| f.id)
            .collect();
        assert_eq!(
            ids.len(),
            m.sections
                .iter()
                .map(DetailSection::cell_count)
                .sum::<usize>()
        );
        let mut empty = project(&service);
        service_endpoint_section(&mut empty, &service, Ok(vec![]));
        assert_eq!(
            facts(&empty, "Endpoints"),
            pairs(&[("Ready", "No endpoints")])
        );
        let mut denied = project(&service);
        service_endpoint_section(
            &mut denied,
            &service,
            Err(kithscope_kube::Error {
                kind: kithscope_kube::ErrorKind::Forbidden,
                message: "Access denied".into(),
                retry_after: None,
            }),
        );
        let fact = &section(&denied, "Endpoints").fields[0];
        assert!(
            fact.value.starts_with("Cannot list EndpointSlices"),
            "{}",
            fact.value
        );
        assert_eq!(fact.tone, "warning");
    }
    #[test]
    fn endpoint_tables_share_the_global_bound_and_keep_complete_rows() {
        let m = project(
            &json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSlice","endpoints":(0..1000).map(|i|json!({"addresses":[format!("10.0.0.{i}")],"conditions":{"ready":true},"targetRef":{"kind":"Pod","name":format!("p{i}")}})).collect::<Vec<_>>()}),
        );
        assert!(m.limited);
        assert!(m.links.len() <= MAX_LINKS);
        assert!(
            m.sections
                .iter()
                .map(DetailSection::cell_count)
                .sum::<usize>()
                <= MAX_FIELDS
        );
        for section in &m.sections {
            assert!(
                section
                    .rows
                    .iter()
                    .all(|r| r.cells.len() == section.columns.len())
            );
        }
    }
}
