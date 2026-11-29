//! PersistentVolumeClaims, PersistentVolumes, StorageClasses,
//! VolumeAttachments, CSIDrivers and CSINodes: summary facts, then their
//! tables. Classes, volumes, claims, drivers, Nodes and Secrets they name open
//! (`DetailField::link`). The list columns share their readings
//! (`kithscope_kube::columns::storage`).
use super::networking::{Cell, table};
use super::*;
use kithscope_kube::columns::{MISSING, storage as list};

const STORAGE: &str = "storage.k8s.io/v1";

/// The kinds this module owns; their generic fact list and tables are skipped.
pub(super) fn handles(kind: &str) -> bool {
    matches!(
        kind,
        "PersistentVolumeClaim"
            | "PersistentVolume"
            | "StorageClass"
            | "VolumeAttachment"
            | "CSIDriver"
            | "CSINode"
    )
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    match kind {
        "PersistentVolumeClaim" => claim(b, o),
        "PersistentVolume" => volume(b, o),
        "StorageClass" => class(b, o),
        "VolumeAttachment" => attachment(b, o),
        "CSIDriver" => driver(b, o),
        "CSINode" => csi_node(b, o),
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
fn strings(o: &Value, path: &str) -> Vec<String> {
    array(o, path)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn yes_no(value: bool) -> String {
    if value { "Yes" } else { "No" }.into()
}
fn section(title: &str) -> DetailSection {
    DetailSection {
        title: title.into(),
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
/// A fact that always shows: the value, else "—".
fn always(b: &mut Builder, s: &mut DetailSection, name: &str, path: &str, value: Option<&str>) {
    fact(
        b,
        s,
        name,
        path,
        Some(value.unwrap_or(MISSING).into()),
        "",
        0,
    );
}
/// A resource a fact opens: API version, kind, namespace, name, UID.
type Target<'a> = (&'a str, &'a str, Option<&'a str>, &'a str, Option<&'a str>);
/// A fact naming another resource, which opens it; "—" without a name.
fn named(
    b: &mut Builder,
    s: &mut DetailSection,
    name: &str,
    path: &str,
    shown: Option<String>,
    target: Option<Target>,
) {
    let link = target.map_or(0, |(api, kind, ns, name, uid)| {
        b.model.link(api, kind, ns, name, uid)
    });
    fact(
        b,
        s,
        name,
        path,
        Some(shown.unwrap_or_else(|| MISSING.into())),
        "",
        link,
    );
}
fn finish(b: &mut Builder, s: DetailSection) {
    if !s.fields.is_empty() || !s.rows.is_empty() {
        b.model.sections.push(s);
    }
}
fn access_modes(modes: &[Value]) -> Option<String> {
    let modes: Vec<&str> = modes.iter().filter_map(Value::as_str).collect();
    (!modes.is_empty()).then(|| modes.join(", "))
}
/// A storage class name: "None" for an explicit empty class, which opts out
/// of the default; the StorageClass opens otherwise.
fn storage_class(b: &mut Builder, s: &mut DetailSection, o: &Value) {
    let path = "/spec/storageClassName";
    match o.pointer(path).and_then(Value::as_str) {
        Some("") => always(b, s, "Storage class", path, Some("None")),
        Some(class) => named(
            b,
            s,
            "Storage class",
            path,
            Some(class.into()),
            Some((STORAGE, "StorageClass", None, class, None)),
        ),
        None => always(b, s, "Storage class", path, None),
    }
}
/// One node selector requirement as a chip: `zone in (a, b)`, `ssd`, `!gpu`,
/// `cores > 4`.
fn requirement(r: &Value) -> String {
    let key = r["key"].as_str().unwrap_or("?");
    let values = strings(r, "/values");
    match r["operator"].as_str().unwrap_or("In") {
        "Exists" => key.into(),
        "DoesNotExist" => format!("!{key}"),
        "Gt" => format!("{key} > {}", values.join(", ")),
        "Lt" => format!("{key} < {}", values.join(", ")),
        operator => format!("{key} {} ({})", operator.to_lowercase(), values.join(", ")),
    }
}
/// Node selector terms as facts of chips, "Term 1", "Term 2"; any one term
/// suffices.
fn terms(b: &mut Builder, title: &str, path: &str, terms: &[Value], expressions: &[&str]) {
    let mut s = section(title);
    for (i, term) in terms.iter().enumerate().take(16) {
        let chips: Vec<String> = expressions
            .iter()
            .flat_map(|key| array(term, &format!("/{key}")).iter().take(32))
            .map(requirement)
            .collect();
        fact(
            b,
            &mut s,
            &format!("Term {}", i + 1),
            &format!("{path}/{i}"),
            Some(if chips.is_empty() {
                MISSING.into()
            } else {
                chips.join("\n")
            }),
            LABELS,
            0,
        );
    }
    b.model.limited |= terms.len() > 16;
    finish(b, s);
}

fn claim(b: &mut Builder, o: &Value) {
    let ns = string(o, "/metadata/namespace").map(str::to_owned);
    let ns = ns.as_deref();
    let mut s = section("Claim");
    always(
        b,
        &mut s,
        "Requested",
        "/spec/resources/requests/storage",
        string(o, "/spec/resources/requests/storage"),
    );
    always(
        b,
        &mut s,
        "Capacity",
        "/status/capacity/storage",
        string(o, "/status/capacity/storage"),
    );
    fact(
        b,
        &mut s,
        "Access modes",
        "/status/accessModes",
        Some(access_modes(list::claim_access_modes(o)).unwrap_or_else(|| MISSING.into())),
        "",
        0,
    );
    storage_class(b, &mut s, o);
    always(
        b,
        &mut s,
        "Volume mode",
        "/spec/volumeMode",
        Some(string(o, "/spec/volumeMode").unwrap_or("Filesystem")),
    );
    let volume = string(o, "/spec/volumeName");
    named(
        b,
        &mut s,
        "Volume",
        "/spec/volumeName",
        volume.map(str::to_owned),
        volume.map(|name| ("v1", "PersistentVolume", None, name, None)),
    );
    // A clone or restore: the reference wins over the legacy data source.
    for path in ["/spec/dataSourceRef", "/spec/dataSource"] {
        let Some(source) = o.pointer(path).filter(|v| v.is_object()) else {
            continue;
        };
        let kind = string(source, "/kind").unwrap_or("Resource");
        let name = string(source, "/name").unwrap_or(MISSING);
        let source_ns = string(source, "/namespace").or(ns);
        let target = match (string(source, "/apiGroup"), kind) {
            (None, "PersistentVolumeClaim") => Some(("v1", kind, source_ns, name, None)),
            (Some("snapshot.storage.k8s.io"), "VolumeSnapshot") => {
                Some(("snapshot.storage.k8s.io/v1", kind, source_ns, name, None))
            }
            _ => None,
        };
        let shown = match string(source, "/namespace") {
            Some(other) if Some(other) != ns => format!("{kind} {other}/{name}"),
            _ => format!("{kind} {name}"),
        };
        named(b, &mut s, "Data source", path, Some(shown), target);
        break;
    }
    if o.pointer("/spec/selector").is_some_and(Value::is_object) {
        let selector = kithscope_kube::columns::networking::selector_text(&o["spec"]["selector"]);
        fact(
            b,
            &mut s,
            "Selector",
            "/spec/selector",
            Some(if selector.is_empty() {
                "All volumes".into()
            } else {
                selector_lines(&o["spec"]["selector"])
            }),
            LABELS,
            0,
        );
    }
    fact(
        b,
        &mut s,
        "Volume attributes class",
        "/spec/volumeAttributesClassName",
        string(o, "/spec/volumeAttributesClassName").map(str::to_owned),
        "",
        0,
    );
    if let Some(state) = string(o, "/status/allocatedResourceStatuses/storage") {
        fact(
            b,
            &mut s,
            "Resize",
            "/status/allocatedResourceStatuses/storage",
            Some(state.into()),
            if state.contains("Failed") || state.contains("Infeasible") {
                "warning"
            } else {
                ""
            },
            0,
        );
    }
    finish(b, s);
}
/// A label selector as chip lines, one `key=value` or expression each.
fn selector_lines(selector: &Value) -> String {
    let mut lines: Vec<String> = selector["matchLabels"]
        .as_object()
        .into_iter()
        .flatten()
        .take(32)
        .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
        .collect();
    lines.extend(
        array(selector, "/matchExpressions")
            .iter()
            .take(32)
            .map(requirement),
    );
    lines.join("\n")
}

fn volume(b: &mut Builder, o: &Value) {
    let mut s = section("Volume");
    always(
        b,
        &mut s,
        "Capacity",
        "/spec/capacity/storage",
        string(o, "/spec/capacity/storage"),
    );
    fact(
        b,
        &mut s,
        "Access modes",
        "/spec/accessModes",
        Some(access_modes(array(o, "/spec/accessModes")).unwrap_or_else(|| MISSING.into())),
        "",
        0,
    );
    always(
        b,
        &mut s,
        "Reclaim policy",
        "/spec/persistentVolumeReclaimPolicy",
        Some(string(o, "/spec/persistentVolumeReclaimPolicy").unwrap_or("Retain")),
    );
    storage_class(b, &mut s, o);
    always(
        b,
        &mut s,
        "Volume mode",
        "/spec/volumeMode",
        Some(string(o, "/spec/volumeMode").unwrap_or("Filesystem")),
    );
    let claim = string(o, "/spec/claimRef/name");
    let claim_ns = string(o, "/spec/claimRef/namespace");
    named(
        b,
        &mut s,
        "Claim",
        "/spec/claimRef",
        list::claim_ref(o),
        claim.map(|name| {
            (
                "v1",
                "PersistentVolumeClaim",
                claim_ns,
                name,
                string(o, "/spec/claimRef/uid"),
            )
        }),
    );
    // A volume pinned to one node (local volumes) names that Node; the term
    // then reads as this fact rather than again under Node affinity.
    let required = array(o, "/spec/nodeAffinity/required/nodeSelectorTerms");
    if let [term] = required
        && let [expression] = array(term, "/matchExpressions")
        && expression["key"] == "kubernetes.io/hostname"
        && expression["operator"] == "In"
        && let [Value::String(node)] = array(expression, "/values")
    {
        named(
            b,
            &mut s,
            "Node",
            "/spec/nodeAffinity/required/nodeSelectorTerms/0",
            Some(node.clone()),
            Some(("v1", "Node", None, node, None)),
        );
    }
    let failed = string(o, "/status/phase") == Some("Failed");
    let tone = if failed { "warning" } else { "" };
    for (name, path) in [("Reason", "/status/reason"), ("Message", "/status/message")] {
        fact(
            b,
            &mut s,
            name,
            path,
            string(o, path).map(str::to_owned),
            tone,
            0,
        );
    }
    let options = strings(o, "/spec/mountOptions");
    fact(
        b,
        &mut s,
        "Mount options",
        "/spec/mountOptions",
        (!options.is_empty()).then(|| options.join(", ")),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Volume attributes class",
        "/spec/volumeAttributesClassName",
        string(o, "/spec/volumeAttributesClassName").map(str::to_owned),
        "",
        0,
    );
    finish(b, s);
    source(b, o);
    let terms_path = "/spec/nodeAffinity/required/nodeSelectorTerms";
    terms(
        b,
        "Node affinity",
        terms_path,
        array(o, terms_path),
        &["matchExpressions", "matchFields"],
    );
}
/// What backs a volume: CSI (driver, handle, attributes, Secrets), NFS, a
/// host or local path, or any other source's fields.
fn source(b: &mut Builder, o: &Value) {
    let mut s = section("Source");
    let Some(kind) = list::source_kind(o) else {
        always(b, &mut s, "Type", "/spec (volume source)", None);
        finish(b, s);
        return;
    };
    let base = format!("/spec/{kind}");
    let source = &o["spec"][kind];
    let at = |key: &str| format!("{base}/{key}");
    let kind_name = match kind {
        "csi" => "CSI".to_owned(),
        "nfs" => "NFS".into(),
        "hostPath" => "Host path".into(),
        "local" => "Local".into(),
        other => label(other),
    };
    fact(
        b,
        &mut s,
        "Type",
        &format!("{base} (source)"),
        Some(kind_name),
        "",
        0,
    );
    let plain = |b: &mut Builder, s: &mut DetailSection, name: &str, key: &str| {
        let value = source.get(key).filter(|v| !v.is_null()).map(scalar);
        fact(b, s, name, &at(key), value, "", 0);
    };
    match kind {
        "csi" => {
            let driver = string(source, "/driver");
            named(
                b,
                &mut s,
                "Driver",
                &at("driver"),
                driver.map(str::to_owned),
                driver.map(|d| (STORAGE, "CSIDriver", None, d, None)),
            );
            always(
                b,
                &mut s,
                "Volume handle",
                &at("volumeHandle"),
                string(source, "/volumeHandle"),
            );
            plain(b, &mut s, "Filesystem", "fsType");
            if source["readOnly"] == true {
                fact(
                    b,
                    &mut s,
                    "Read only",
                    &at("readOnly"),
                    Some("Yes".into()),
                    "",
                    0,
                );
            }
            if let Some(attributes) = source["volumeAttributes"]
                .as_object()
                .filter(|m| !m.is_empty())
            {
                let lines: Vec<String> = attributes
                    .iter()
                    .take(32)
                    .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
                    .collect();
                fact(
                    b,
                    &mut s,
                    "Attributes",
                    &at("volumeAttributes"),
                    Some(lines.join("\n")),
                    LABELS,
                    0,
                );
            }
            for (name, key) in [
                ("Controller publish Secret", "controllerPublishSecretRef"),
                ("Node stage Secret", "nodeStageSecretRef"),
                ("Node publish Secret", "nodePublishSecretRef"),
                ("Controller expand Secret", "controllerExpandSecretRef"),
                ("Node expand Secret", "nodeExpandSecretRef"),
            ] {
                let Some(secret) = string(source, &format!("/{key}/name")) else {
                    continue;
                };
                let ns = string(source, &format!("/{key}/namespace"));
                named(
                    b,
                    &mut s,
                    name,
                    &at(key),
                    Some(ns.map_or_else(|| secret.into(), |ns| format!("{ns}/{secret}"))),
                    Some(("v1", "Secret", ns, secret, None)),
                );
            }
        }
        "nfs" => {
            always(
                b,
                &mut s,
                "Server",
                &at("server"),
                string(source, "/server"),
            );
            always(b, &mut s, "Path", &at("path"), string(source, "/path"));
            if source["readOnly"] == true {
                fact(
                    b,
                    &mut s,
                    "Read only",
                    &at("readOnly"),
                    Some("Yes".into()),
                    "",
                    0,
                );
            }
        }
        "hostPath" => {
            always(b, &mut s, "Path", &at("path"), string(source, "/path"));
            plain(b, &mut s, "Path type", "type");
        }
        "local" => {
            always(b, &mut s, "Path", &at("path"), string(source, "/path"));
            plain(b, &mut s, "Filesystem", "fsType");
        }
        _ => {
            if let Some(map) = source.as_object() {
                for (key, value) in map.iter().take(32) {
                    b.walk(&mut s.fields, &label(key), &at(key), value, 0);
                }
            }
        }
    }
    finish(b, s);
}

fn class(b: &mut Builder, o: &Value) {
    let mut s = section("Class");
    let provisioner = string(o, "/provisioner");
    // CSI provisioners are registered as CSIDrivers of the same name; in-tree
    // ones (`kubernetes.io/…`) are not.
    named(
        b,
        &mut s,
        "Provisioner",
        "/provisioner",
        provisioner.map(str::to_owned),
        provisioner
            .filter(|p| !p.starts_with("kubernetes.io/"))
            .map(|p| (STORAGE, "CSIDriver", None, p, None)),
    );
    let default = list::default_class(o);
    fact(
        b,
        &mut s,
        "Default",
        default.unwrap_or("/metadata/annotations/storageclass.kubernetes.io~1is-default-class"),
        Some(match default {
            Some(path) if path.contains("beta") => "Yes (beta annotation)".into(),
            Some(_) => "Yes".into(),
            None => "No".into(),
        }),
        "",
        0,
    );
    always(
        b,
        &mut s,
        "Reclaim policy",
        "/reclaimPolicy",
        Some(string(o, "/reclaimPolicy").unwrap_or("Delete")),
    );
    always(
        b,
        &mut s,
        "Binding mode",
        "/volumeBindingMode",
        Some(string(o, "/volumeBindingMode").unwrap_or("Immediate")),
    );
    fact(
        b,
        &mut s,
        "Expansion",
        "/allowVolumeExpansion",
        Some(yes_no(o["allowVolumeExpansion"] == true)),
        "",
        0,
    );
    let options = strings(o, "/mountOptions");
    fact(
        b,
        &mut s,
        "Mount options",
        "/mountOptions",
        (!options.is_empty()).then(|| options.join(", ")),
        "",
        0,
    );
    finish(b, s);
    let parameters = o["parameters"].as_object();
    let parameter = |key: &str| {
        parameters
            .and_then(|p| p.get(key))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty() && !v.contains("${"))
    };
    let rows: Vec<Vec<Cell>> = parameters
        .into_iter()
        .flatten()
        .take(33)
        .map(|(key, value)| {
            let shown = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            let path = format!("/parameters/{}", key.replace('~', "~0").replace('/', "~1"));
            // `…-secret-name` with a literal `…-secret-namespace` opens the Secret.
            let link = key
                .strip_suffix("-secret-name")
                .and_then(|prefix| {
                    let name = parameter(key)?;
                    let ns = parameter(&format!("{prefix}-secret-namespace"))?;
                    Some(b.model.link("v1", "Secret", Some(ns), name, None))
                })
                .unwrap_or(0);
            vec![
                Cell(text(key), format!("{path} (key)"), 0),
                Cell(text(&shown), path, link),
            ]
        })
        .collect();
    table(b, "Parameters", &["Parameter", "Value"], rows);
    // Allowed topologies are terms of `key in (values)`.
    let topologies: Vec<Value> = array(o, "/allowedTopologies")
        .iter()
        .map(|t| serde_json::json!({"matchExpressions": t["matchLabelExpressions"]}))
        .collect();
    terms(
        b,
        "Allowed topologies",
        "/allowedTopologies",
        &topologies,
        &["matchExpressions"],
    );
}

fn attachment(b: &mut Builder, o: &Value) {
    let state = list::attachment_state(o);
    (b.model.status, b.model.tone) = match state {
        Some("Yes") => ("Attached".into(), "success".into()),
        Some("No") => ("Not attached".into(), "warning".into()),
        Some(error) => (error.into(), "danger".into()),
        None => (String::new(), String::new()),
    };
    let mut s = section("Attachment");
    let attacher = string(o, "/spec/attacher");
    named(
        b,
        &mut s,
        "Attacher",
        "/spec/attacher",
        attacher.map(str::to_owned),
        attacher.map(|d| (STORAGE, "CSIDriver", None, d, None)),
    );
    let volume = string(o, "/spec/source/persistentVolumeName");
    if volume.is_some() || o.pointer("/spec/source/inlineVolumeSpec").is_none() {
        named(
            b,
            &mut s,
            "Persistent volume",
            "/spec/source/persistentVolumeName",
            volume.map(str::to_owned),
            volume.map(|v| ("v1", "PersistentVolume", None, v, None)),
        );
    } else {
        let source = list::source_summary(&json_spec(&o["spec"]["source"]["inlineVolumeSpec"]));
        fact(
            b,
            &mut s,
            "Persistent volume",
            "/spec/source/inlineVolumeSpec",
            Some(source.map_or_else(|| "Inline".into(), |s| format!("Inline · {s}"))),
            "",
            0,
        );
    }
    let node = string(o, "/spec/nodeName");
    named(
        b,
        &mut s,
        "Node",
        "/spec/nodeName",
        node.map(str::to_owned),
        node.map(|n| ("v1", "Node", None, n, None)),
    );
    fact(
        b,
        &mut s,
        "Attached",
        "/status/attached",
        Some(
            o.pointer("/status/attached")
                .and_then(Value::as_bool)
                .map_or_else(|| MISSING.into(), yes_no),
        ),
        "",
        0,
    );
    for (name, key) in [
        ("Attach error", "attachError"),
        ("Detach error", "detachError"),
    ] {
        let error = &o["status"][key];
        if error.is_null() {
            continue;
        }
        let message = [error["message"].as_str(), error["time"].as_str()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        fact(
            b,
            &mut s,
            name,
            &format!("/status/{key}"),
            Some(if message.is_empty() {
                "Reported".into()
            } else {
                message
            }),
            "warning",
            0,
        );
    }
    finish(b, s);
    let rows: Vec<Vec<Cell>> = o["status"]["attachmentMetadata"]
        .as_object()
        .into_iter()
        .flatten()
        .take(33)
        .map(|(key, value)| {
            let path = format!(
                "/status/attachmentMetadata/{}",
                key.replace('~', "~0").replace('/', "~1")
            );
            vec![
                Cell(text(key), format!("{path} (key)"), 0),
                Cell(text(value.as_str().unwrap_or(MISSING)), path, 0),
            ]
        })
        .collect();
    table(b, "Attachment metadata", &["Key", "Value"], rows);
}
/// An inline volume spec read as a PersistentVolume's.
fn json_spec(spec: &Value) -> Value {
    serde_json::json!({ "spec": spec })
}

fn driver(b: &mut Builder, o: &Value) {
    let settings = list::driver_settings(o);
    let mut s = section("Driver");
    for (name, path, value) in [
        (
            "Attach required",
            "/spec/attachRequired",
            settings.attach_required,
        ),
        (
            "Pod info on mount",
            "/spec/podInfoOnMount",
            settings.pod_info_on_mount,
        ),
        (
            "Storage capacity",
            "/spec/storageCapacity",
            settings.storage_capacity,
        ),
        (
            "Requires republish",
            "/spec/requiresRepublish",
            settings.requires_republish,
        ),
    ] {
        fact(b, &mut s, name, path, Some(yes_no(value)), "", 0);
    }
    always(
        b,
        &mut s,
        "FS group policy",
        "/spec/fsGroupPolicy",
        Some(settings.fs_group_policy),
    );
    always(
        b,
        &mut s,
        "Lifecycle modes",
        "/spec/volumeLifecycleModes",
        Some(&settings.modes.join(", ")),
    );
    if let Some(mount) = o.pointer("/spec/seLinuxMount").and_then(Value::as_bool) {
        fact(
            b,
            &mut s,
            "SELinux mount",
            "/spec/seLinuxMount",
            Some(yes_no(mount)),
            "",
            0,
        );
    }
    let audiences: Vec<String> = array(o, "/spec/tokenRequests")
        .iter()
        .take(16)
        .map(|t| {
            let audience = t["audience"]
                .as_str()
                .filter(|a| !a.is_empty())
                .unwrap_or("API server");
            match t["expirationSeconds"].as_u64() {
                Some(seconds) => format!("{audience} · {seconds}s"),
                None => audience.into(),
            }
        })
        .collect();
    fact(
        b,
        &mut s,
        "Token requests",
        "/spec/tokenRequests",
        (!audiences.is_empty()).then(|| audiences.join(", ")),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Allocatable update period",
        "/spec/nodeAllocatableUpdatePeriodSeconds",
        o.pointer("/spec/nodeAllocatableUpdatePeriodSeconds")
            .and_then(Value::as_u64)
            .map(|n| format!("{n}s")),
        "",
        0,
    );
    finish(b, s);
}

fn csi_node(b: &mut Builder, o: &Value) {
    let mut s = section("Node");
    let node = string(o, "/metadata/name");
    named(
        b,
        &mut s,
        "Node",
        "/metadata/name (Node)",
        node.map(str::to_owned),
        node.map(|n| ("v1", "Node", None, n, None)),
    );
    let drivers = array(o, "/spec/drivers");
    fact(
        b,
        &mut s,
        "Drivers",
        "/spec/drivers (count)",
        Some(drivers.len().to_string()),
        "",
        0,
    );
    finish(b, s);
    let rows: Vec<Vec<Cell>> = drivers
        .iter()
        .enumerate()
        .take(33)
        .map(|(i, d)| {
            let at = |key: &str| format!("/spec/drivers/{i}/{key}");
            let name = string(d, "/name");
            let link = name.map_or(0, |n| b.model.link(STORAGE, "CSIDriver", None, n, None));
            let keys = strings(d, "/topologyKeys");
            vec![
                Cell(text(name.unwrap_or(MISSING)), at("name"), link),
                Cell(
                    text(string(d, "/nodeID").unwrap_or(MISSING)),
                    at("nodeID"),
                    0,
                ),
                Cell(
                    text(&if keys.is_empty() {
                        MISSING.into()
                    } else {
                        keys.join(", ")
                    }),
                    at("topologyKeys"),
                    0,
                ),
                Cell(
                    d.pointer("/allocatable/count")
                        .and_then(Value::as_u64)
                        .map_or_else(|| MISSING.into(), |n| n.to_string()),
                    at("allocatable/count"),
                    0,
                ),
            ]
        })
        .collect();
    table(
        b,
        "Drivers",
        &["Driver", "Node ID", "Topology keys", "Volume limit"],
        rows,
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
    fn titles(m: &DetailModel) -> Vec<&str> {
        m.sections.iter().map(|s| s.title.as_str()).collect()
    }
    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect()
    }
    /// The link a fact carries: (kind, namespace, name, uid).
    fn link(m: &DetailModel, title: &str, name: &str) -> (String, String, String, String) {
        let field = section(m, title)
            .fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} in {title}"));
        assert!(field.link > 0, "{name} links");
        let l = &m.links[field.link as usize - 1];
        (
            l.kind.clone(),
            l.namespace.clone(),
            l.name.clone(),
            l.uid.clone(),
        )
    }
    fn no_notes(m: &DetailModel) {
        assert!(
            m.sections.iter().all(|s| s.note.is_empty()),
            "{:?}",
            m.sections
                .iter()
                .map(|s| (&s.title, &s.note))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn claim_leads_with_size_modes_and_opens_class_volume_and_source() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":{"name":"data","namespace":"shop"},"spec":{"accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"20Gi"}},"storageClassName":"fast","volumeName":"pvc-0a1b","dataSourceRef":{"apiGroup":"snapshot.storage.k8s.io","kind":"VolumeSnapshot","name":"nightly"},"dataSource":{"apiGroup":"snapshot.storage.k8s.io","kind":"VolumeSnapshot","name":"nightly"}},"status":{"phase":"Bound","accessModes":["ReadWriteOnce"],"capacity":{"storage":"10Gi"},"allocatedResourceStatuses":{"storage":"ControllerResizeInProgress"},"conditions":[{"type":"Resizing","status":"True"}]}}),
        );
        assert_eq!(
            facts(&m, "Claim"),
            pairs(&[
                ("Requested", "20Gi"),
                ("Capacity", "10Gi"),
                ("Access modes", "ReadWriteOnce"),
                ("Storage class", "fast"),
                ("Volume mode", "Filesystem"),
                ("Volume", "pvc-0a1b"),
                ("Data source", "VolumeSnapshot nightly"),
                ("Resize", "ControllerResizeInProgress"),
            ])
        );
        assert_eq!(
            link(&m, "Claim", "Storage class"),
            ("StorageClass".into(), "".into(), "fast".into(), "".into())
        );
        assert_eq!(link(&m, "Claim", "Volume").0, "PersistentVolume");
        assert_eq!(
            link(&m, "Claim", "Data source"),
            (
                "VolumeSnapshot".into(),
                "shop".into(),
                "nightly".into(),
                "".into()
            )
        );
        assert_eq!((m.status.as_str(), m.tone.as_str()), ("Bound", "success"));
        assert_eq!(titles(&m), ["Claim", "Conditions", "Metadata"]);
        no_notes(&m);
    }
    #[test]
    fn pending_claim_reads_missing_values_and_explicit_no_class() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":{"name":"scratch","namespace":"n"},"spec":{"accessModes":["ReadWriteMany"],"resources":{"requests":{"storage":"1Gi"}},"storageClassName":"","volumeMode":"Block","selector":{"matchLabels":{"tier":"gold"},"matchExpressions":[{"key":"zone","operator":"In","values":["a","b"]}]},"dataSource":{"kind":"PersistentVolumeClaim","name":"origin"}},"status":{"phase":"Pending"}}),
        );
        assert_eq!(
            facts(&m, "Claim"),
            pairs(&[
                ("Requested", "1Gi"),
                ("Capacity", MISSING),
                ("Access modes", "ReadWriteMany"),
                ("Storage class", "None"),
                ("Volume mode", "Block"),
                ("Volume", MISSING),
                ("Data source", "PersistentVolumeClaim origin"),
                ("Selector", "tier=gold\nzone in (a, b)"),
            ])
        );
        let fields = &section(&m, "Claim").fields;
        assert_eq!(fields[3].link, 0, "an explicit empty class opens nothing");
        assert_eq!(fields[5].link, 0);
        assert_eq!(fields[7].tone, LABELS);
        assert_eq!(link(&m, "Claim", "Data source").1, "n");
        assert_eq!(m.tone, "warning");
        let bare = project(&json!({"apiVersion":"v1","kind":"PersistentVolumeClaim"}));
        assert_eq!(
            facts(&bare, "Claim")[3],
            ("Storage class".into(), MISSING.into())
        );
    }
    #[test]
    fn volume_names_claim_class_and_csi_source_with_secrets() {
        let m = project(
            &json!({"apiVersion":"v1","kind":"PersistentVolume","metadata":{"name":"pvc-0a1b"},"spec":{"capacity":{"storage":"10Gi"},"accessModes":["ReadWriteOnce"],"persistentVolumeReclaimPolicy":"Delete","storageClassName":"fast","volumeMode":"Filesystem","mountOptions":["noatime"],"claimRef":{"kind":"PersistentVolumeClaim","namespace":"shop","name":"data","uid":"claim-uid"},"csi":{"driver":"ebs.csi.aws.com","volumeHandle":"vol-123","fsType":"ext4","volumeAttributes":{"storage.kubernetes.io/csiProvisionerIdentity":"abc"},"nodePublishSecretRef":{"name":"creds","namespace":"kube-system"}},"nodeAffinity":{"required":{"nodeSelectorTerms":[{"matchExpressions":[{"key":"topology.ebs.csi.aws.com/zone","operator":"In","values":["us-east-1a"]}]}]}}},"status":{"phase":"Bound"}}),
        );
        assert_eq!(
            facts(&m, "Volume"),
            pairs(&[
                ("Capacity", "10Gi"),
                ("Access modes", "ReadWriteOnce"),
                ("Reclaim policy", "Delete"),
                ("Storage class", "fast"),
                ("Volume mode", "Filesystem"),
                ("Claim", "shop/data"),
                ("Mount options", "noatime"),
            ])
        );
        assert_eq!(
            link(&m, "Volume", "Claim"),
            (
                "PersistentVolumeClaim".into(),
                "shop".into(),
                "data".into(),
                "claim-uid".into()
            )
        );
        assert_eq!(
            facts(&m, "Source"),
            pairs(&[
                ("Type", "CSI"),
                ("Driver", "ebs.csi.aws.com"),
                ("Volume handle", "vol-123"),
                ("Filesystem", "ext4"),
                (
                    "Attributes",
                    "storage.kubernetes.io/csiProvisionerIdentity=abc"
                ),
                ("Node publish Secret", "kube-system/creds"),
            ])
        );
        assert_eq!(link(&m, "Source", "Driver").0, "CSIDriver");
        assert_eq!(
            link(&m, "Source", "Node publish Secret"),
            (
                "Secret".into(),
                "kube-system".into(),
                "creds".into(),
                "".into()
            )
        );
        assert_eq!(
            facts(&m, "Node affinity"),
            pairs(&[("Term 1", "topology.ebs.csi.aws.com/zone in (us-east-1a)")])
        );
        assert_eq!(
            &titles(&m)[..3],
            ["Volume", "Source", "Node affinity"],
            "summary, then the tables"
        );
        no_notes(&m);
    }
    #[test]
    fn local_nfs_and_unknown_sources_and_failed_volumes_read_plainly() {
        let local = project(
            &json!({"apiVersion":"v1","kind":"PersistentVolume","spec":{"capacity":{"storage":"100Gi"},"local":{"path":"/mnt/disks/ssd1"},"nodeAffinity":{"required":{"nodeSelectorTerms":[{"matchExpressions":[{"key":"kubernetes.io/hostname","operator":"In","values":["node-a"]}]}]}}},"status":{"phase":"Available"}}),
        );
        assert_eq!(link(&local, "Volume", "Node").2, "node-a");
        assert!(!local.sections.iter().any(|s| s.title == "Node affinity"));
        assert_eq!(
            facts(&local, "Source"),
            pairs(&[("Type", "Local"), ("Path", "/mnt/disks/ssd1")])
        );
        assert!(facts(&local, "Volume").contains(&("Claim".into(), MISSING.into())));
        assert!(facts(&local, "Volume").contains(&("Reclaim policy".into(), "Retain".into())));
        let nfs = project(
            &json!({"apiVersion":"v1","kind":"PersistentVolume","spec":{"nfs":{"server":"storage.internal","path":"/exports/data","readOnly":true}},"status":{"phase":"Failed","message":"Recycle failed"}}),
        );
        assert_eq!(
            facts(&nfs, "Source"),
            pairs(&[
                ("Type", "NFS"),
                ("Server", "storage.internal"),
                ("Path", "/exports/data"),
                ("Read only", "Yes")
            ])
        );
        let message = section(&nfs, "Volume")
            .fields
            .iter()
            .find(|f| f.name == "Message")
            .unwrap();
        assert_eq!(
            (message.value.as_str(), message.tone.as_str()),
            ("Recycle failed", "warning")
        );
        assert_eq!(nfs.tone, "danger");
        assert!(!nfs.sections.iter().any(|s| s.title == "Node affinity"));
        let rbd = project(
            &json!({"apiVersion":"v1","kind":"PersistentVolume","spec":{"rbd":{"image":"img","pool":"rbd"}}}),
        );
        let source = facts(&rbd, "Source");
        assert_eq!(source[0], ("Type".into(), "Rbd".into()));
        assert!(source.contains(&("Image".into(), "img".into())));
        let none = project(&json!({"apiVersion":"v1","kind":"PersistentVolume"}));
        assert_eq!(facts(&none, "Source"), pairs(&[("Type", MISSING)]));
    }
    #[test]
    fn storage_class_shows_defaults_parameters_and_topologies() {
        let m = project(
            &json!({"apiVersion":"storage.k8s.io/v1","kind":"StorageClass","metadata":{"name":"fast","annotations":{"storageclass.kubernetes.io/is-default-class":"true"}},"provisioner":"ebs.csi.aws.com","reclaimPolicy":"Retain","volumeBindingMode":"WaitForFirstConsumer","allowVolumeExpansion":true,"mountOptions":["debug"],"parameters":{"type":"gp3","csi.storage.k8s.io/provisioner-secret-name":"ebs-creds","csi.storage.k8s.io/provisioner-secret-namespace":"kube-system","csi.storage.k8s.io/node-stage-secret-name":"${pvc.name}","csi.storage.k8s.io/node-stage-secret-namespace":"${pvc.namespace}"},"allowedTopologies":[{"matchLabelExpressions":[{"key":"topology.kubernetes.io/zone","values":["us-east-1a","us-east-1b"]}]}]}),
        );
        assert_eq!(
            facts(&m, "Class"),
            pairs(&[
                ("Provisioner", "ebs.csi.aws.com"),
                ("Default", "Yes"),
                ("Reclaim policy", "Retain"),
                ("Binding mode", "WaitForFirstConsumer"),
                ("Expansion", "Yes"),
                ("Mount options", "debug"),
            ])
        );
        assert_eq!(link(&m, "Class", "Provisioner").0, "CSIDriver");
        let parameters = rows(&m, "Parameters");
        assert_eq!(section(&m, "Parameters").columns, ["Parameter", "Value"]);
        assert!(parameters.contains(&vec!["type".into(), "gp3".into()]));
        let secret = section(&m, "Parameters")
            .rows
            .iter()
            .find(|r| r.cells[1].value == "ebs-creds")
            .unwrap()
            .cells[1]
            .link;
        let secret = &m.links[secret as usize - 1];
        assert_eq!(
            (secret.kind.as_str(), secret.namespace.as_str()),
            ("Secret", "kube-system")
        );
        assert_eq!(
            section(&m, "Parameters")
                .rows
                .iter()
                .find(|r| r.cells[1].value == "${pvc.name}")
                .unwrap()
                .cells[1]
                .link,
            0,
            "a templated Secret name opens nothing"
        );
        assert_eq!(
            facts(&m, "Allowed topologies"),
            pairs(&[(
                "Term 1",
                "topology.kubernetes.io/zone in (us-east-1a, us-east-1b)"
            )])
        );
        assert_eq!(
            titles(&m),
            ["Class", "Parameters", "Allowed topologies", "Metadata"]
        );
        no_notes(&m);
        let bare = project(
            &json!({"apiVersion":"storage.k8s.io/v1","kind":"StorageClass","provisioner":"kubernetes.io/no-provisioner","metadata":{"annotations":{"storageclass.beta.kubernetes.io/is-default-class":"true"}}}),
        );
        assert_eq!(
            facts(&bare, "Class"),
            pairs(&[
                ("Provisioner", "kubernetes.io/no-provisioner"),
                ("Default", "Yes (beta annotation)"),
                ("Reclaim policy", "Delete"),
                ("Binding mode", "Immediate"),
                ("Expansion", "No"),
            ])
        );
        assert_eq!(section(&bare, "Class").fields[0].link, 0, "in-tree");
        assert_eq!(titles(&bare), ["Class", "Metadata"]);
    }
    #[test]
    fn volume_attachment_opens_driver_volume_and_node_and_shows_errors() {
        let m = project(
            &json!({"apiVersion":"storage.k8s.io/v1","kind":"VolumeAttachment","metadata":{"name":"csi-abc"},"spec":{"attacher":"ebs.csi.aws.com","nodeName":"node-a","source":{"persistentVolumeName":"pvc-0a1b"}},"status":{"attached":true,"attachmentMetadata":{"devicePath":"/dev/xvdba"}}}),
        );
        assert_eq!(
            facts(&m, "Attachment"),
            pairs(&[
                ("Attacher", "ebs.csi.aws.com"),
                ("Persistent volume", "pvc-0a1b"),
                ("Node", "node-a"),
                ("Attached", "Yes"),
            ])
        );
        assert_eq!(link(&m, "Attachment", "Attacher").0, "CSIDriver");
        assert_eq!(
            link(&m, "Attachment", "Persistent volume").0,
            "PersistentVolume"
        );
        assert_eq!(link(&m, "Attachment", "Node").0, "Node");
        assert_eq!(
            rows(&m, "Attachment metadata"),
            [["devicePath", "/dev/xvdba"]]
        );
        assert_eq!(
            (m.status.as_str(), m.tone.as_str()),
            ("Attached", "success")
        );
        assert!(!m.sections.iter().any(|s| s.hierarchy), "not a raw dump");
        let failed = project(
            &json!({"apiVersion":"storage.k8s.io/v1","kind":"VolumeAttachment","spec":{"attacher":"d","nodeName":"n","source":{"inlineVolumeSpec":{"csi":{"driver":"d","volumeHandle":"h"}}}},"status":{"attached":false,"attachError":{"message":"rpc timeout","time":"2026-11-17T00:00:00Z"}}}),
        );
        let f = facts(&failed, "Attachment");
        assert!(f.contains(&("Persistent volume".into(), "Inline · d".into())));
        assert!(f.contains(&(
            "Attach error".into(),
            "rpc timeout · 2026-11-17T00:00:00Z".into()
        )));
        assert_eq!(
            (failed.status.as_str(), failed.tone.as_str()),
            ("Attach error", "danger")
        );
    }
    #[test]
    fn csi_driver_reads_api_defaults_and_csi_node_lists_drivers() {
        let m = project(
            &json!({"apiVersion":"storage.k8s.io/v1","kind":"CSIDriver","metadata":{"name":"ebs.csi.aws.com"},"spec":{"attachRequired":true,"tokenRequests":[{"audience":"sts.amazonaws.com","expirationSeconds":3600}]}}),
        );
        assert_eq!(
            facts(&m, "Driver"),
            pairs(&[
                ("Attach required", "Yes"),
                ("Pod info on mount", "No"),
                ("Storage capacity", "No"),
                ("Requires republish", "No"),
                ("FS group policy", "ReadWriteOnceWithFSType"),
                ("Lifecycle modes", "Persistent"),
                ("Token requests", "sts.amazonaws.com · 3600s"),
            ])
        );
        assert_eq!(titles(&m), ["Driver", "Metadata"]);
        let node = project(
            &json!({"apiVersion":"storage.k8s.io/v1","kind":"CSINode","metadata":{"name":"node-a"},"spec":{"drivers":[{"name":"ebs.csi.aws.com","nodeID":"i-123","topologyKeys":["topology.ebs.csi.aws.com/zone"],"allocatable":{"count":0}},{"name":"efs.csi.aws.com","nodeID":"i-123"}]}}),
        );
        assert_eq!(
            facts(&node, "Node"),
            pairs(&[("Node", "node-a"), ("Drivers", "2")])
        );
        assert_eq!(link(&node, "Node", "Node").0, "Node");
        assert_eq!(
            rows(&node, "Drivers"),
            [
                [
                    "ebs.csi.aws.com",
                    "i-123",
                    "topology.ebs.csi.aws.com/zone",
                    "0"
                ],
                ["efs.csi.aws.com", "i-123", MISSING, MISSING],
            ]
        );
        assert!(section(&node, "Drivers").rows[0].cells[0].link > 0);
        no_notes(&node);
    }
    #[test]
    fn foreign_groups_never_take_storage_layouts() {
        let foreign =
            project(&json!({"apiVersion":"example.io/v1","kind":"StorageClass","provisioner":"x"}));
        assert!(!foreign.sections.iter().any(|s| s.title == "Class"));
    }
}
