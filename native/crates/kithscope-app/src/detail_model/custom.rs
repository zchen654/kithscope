//! CustomResourceDefinitions, and custom resources' Summary: the printer
//! columns the API server evaluates for one object (the list reads the same
//! columns, `kithscope_kube::columns::custom`), ahead of the generic fields.
use super::networking::{Cell, table};
use super::*;
use kithscope_kube::columns::MISSING;

/// The section a custom resource's printer columns lead with.
pub(crate) const SUMMARY: &str = "Summary";

/// The kinds this module lays out.
pub(super) fn handles(kind: &str) -> bool {
    kind == "CustomResourceDefinition"
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    if kind == "CustomResourceDefinition" {
        definition(b, o);
    }
}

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
fn strings(o: &Value, path: &str) -> Option<String> {
    let items: Vec<&str> = array(o, path)
        .iter()
        .filter_map(Value::as_str)
        .take(32)
        .collect();
    (!items.is_empty()).then(|| items.join(", "))
}
fn yes_no(value: &Value) -> &'static str {
    match value.as_bool() {
        Some(true) => "Yes",
        Some(false) => "No",
        None => MISSING,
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

/// A custom resource's printer columns as the server evaluated them:
/// kubectl's standard columns, then its wide ones. Age is left to Metadata.
/// A failed read says so in the warning tone; nothing else is explained.
pub(super) fn printer(
    b: &mut Builder,
    printer: &[kithscope_kube::dynamic::PrinterField],
    note: &str,
) {
    let mut s = DetailSection {
        title: SUMMARY.into(),
        ..Default::default()
    };
    let mut fields: Vec<(usize, &kithscope_kube::dynamic::PrinterField)> = printer
        .iter()
        .enumerate()
        .filter(|(_, f)| !(f.name == "Age" && f.value_type == "date"))
        .collect();
    fields.sort_by_key(|(i, f)| (f.priority > 0, *i));
    for (i, field) in fields {
        let value = match &field.value {
            Value::Null => MISSING.into(),
            Value::String(v) if v.is_empty() => MISSING.into(),
            Value::String(v) => text(v),
            Value::Bool(v) => if *v { "Yes" } else { "No" }.into(),
            other => text(&other.to_string()),
        };
        let path = if field.description.is_empty() {
            format!("(server column {i})")
        } else {
            format!("(server column {i}) {}", field.description)
        };
        let name = if field.name.is_empty() {
            "Unnamed column"
        } else {
            &field.name
        };
        b.push(&mut s.fields, name, &path, value, "");
    }
    if !note.is_empty() {
        b.push(
            &mut s.fields,
            "Columns",
            "(server table)",
            text(note),
            "warning",
        );
    }
    if !s.fields.is_empty() {
        b.model.sections.push(s);
    }
}

/// Definition facts, then Versions and Printer columns. Conditions and
/// Metadata follow from the shared projection; full schemas are in Schema.
fn definition(b: &mut Builder, o: &Value) {
    let mut s = DetailSection {
        title: "Definition".into(),
        ..Default::default()
    };
    let value = |path: &str| string(o, path).map(str::to_owned);
    fact(
        b,
        &mut s,
        "Kind",
        "/spec/names/kind",
        value("/spec/names/kind"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Group",
        "/spec/group",
        value("/spec/group"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Scope",
        "/spec/scope",
        value("/spec/scope"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Plural",
        "/spec/names/plural",
        value("/spec/names/plural"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Singular",
        "/spec/names/singular",
        value("/spec/names/singular"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Short names",
        "/spec/names/shortNames",
        strings(o, "/spec/names/shortNames"),
        "",
        0,
    );
    fact(
        b,
        &mut s,
        "Categories",
        "/spec/names/categories",
        strings(o, "/spec/names/categories"),
        "",
        0,
    );
    let versions = array(o, "/spec/versions");
    let storage = versions
        .iter()
        .find(|v| v["storage"] == true)
        .and_then(|v| string(v, "/name"));
    fact(
        b,
        &mut s,
        "Storage version",
        "/spec/versions (storage)",
        Some(storage.unwrap_or(MISSING).into()),
        "",
        0,
    );
    // Objects still stored at another version need a storage migration.
    let stored: Vec<&str> = array(o, "/status/storedVersions")
        .iter()
        .filter_map(Value::as_str)
        .take(16)
        .collect();
    if stored.iter().any(|v| Some(*v) != storage) {
        fact(
            b,
            &mut s,
            "Stored versions",
            "/status/storedVersions",
            Some(stored.join(", ")),
            "warning",
            0,
        );
    }
    let strategy = string(o, "/spec/conversion/strategy").unwrap_or("None");
    fact(
        b,
        &mut s,
        "Conversion",
        "/spec/conversion/strategy",
        Some(strategy.into()),
        "",
        0,
    );
    let client = "/spec/conversion/webhook/clientConfig";
    if let Some(service) = o
        .pointer(&format!("{client}/service"))
        .filter(|v| v.is_object())
    {
        let name = string(service, "/name").unwrap_or_default();
        let namespace = string(service, "/namespace");
        let port = service["port"].as_u64().unwrap_or(443);
        let mut shown = format!("{}/{name}:{port}", namespace.unwrap_or(MISSING));
        if let Some(path) = string(service, "/path") {
            shown.push_str(path);
        }
        let link = b.model.link("v1", "Service", namespace, name, None);
        fact(
            b,
            &mut s,
            "Webhook Service",
            &format!("{client}/service"),
            Some(shown),
            "",
            link,
        );
    }
    fact(
        b,
        &mut s,
        "Webhook URL",
        &format!("{client}/url"),
        value(&format!("{client}/url")),
        "",
        0,
    );
    if !s.fields.is_empty() {
        b.model.sections.push(s);
    }

    b.model.limited |= versions.len() > 32;
    table(
        b,
        "Versions",
        &["Version", "Served", "Storage", "Deprecated"],
        versions.iter().take(32).enumerate().map(|(i, v)| {
            let p = format!("/spec/versions/{i}");
            let deprecated = match (v["deprecated"].as_bool(), string(v, "/deprecationWarning")) {
                (Some(true), Some(warning)) => format!("Yes · {warning}"),
                (Some(true), None) => "Yes".into(),
                _ => "No".into(),
            };
            vec![
                cell(string(v, "/name").unwrap_or(MISSING), format!("{p}/name")),
                cell(yes_no(&v["served"]), format!("{p}/served")),
                cell(yes_no(&v["storage"]), format!("{p}/storage")),
                cell(deprecated, format!("{p}/deprecated")),
            ]
        }),
    );
    let several = versions
        .iter()
        .filter(|v| !array(v, "/additionalPrinterColumns").is_empty())
        .count()
        > 1;
    let mut header = vec!["Column", "Type", "JSONPath", "Priority"];
    if several {
        header.insert(0, "Version");
    }
    let rows: Vec<Vec<Cell>> = versions
        .iter()
        .take(32)
        .enumerate()
        .flat_map(|(i, v)| {
            array(v, "/additionalPrinterColumns")
                .iter()
                .take(32)
                .enumerate()
                .map(move |(j, c)| (i, v, j, c))
        })
        .map(|(i, v, j, c)| {
            let p = format!("/spec/versions/{i}/additionalPrinterColumns/{j}");
            let mut row = vec![
                cell(string(c, "/name").unwrap_or(MISSING), format!("{p}/name")),
                cell(string(c, "/type").unwrap_or(MISSING), format!("{p}/type")),
                cell(
                    string(c, "/jsonPath").unwrap_or(MISSING),
                    format!("{p}/jsonPath"),
                ),
                cell(
                    c["priority"].as_u64().unwrap_or(0).to_string(),
                    format!("{p}/priority"),
                ),
            ];
            if several {
                row.insert(
                    0,
                    cell(
                        string(v, "/name").unwrap_or(MISSING),
                        format!("/spec/versions/{i}/name"),
                    ),
                );
            }
            row
        })
        .collect();
    table(b, "Printer columns", &header, rows);
    // Schemas have their own tree (Schema); the whole definition is in YAML.
    b.covered.insert("/spec/versions".into());
    b.covered.insert(format!("{client}/caBundle"));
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
    fn value<'a>(s: &'a DetailSection, name: &str) -> &'a str {
        &s.fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name}"))
            .value
    }
    fn titles(m: &DetailModel) -> Vec<&str> {
        m.sections.iter().map(|s| s.title.as_str()).collect()
    }

    #[test]
    fn definition_leads_with_names_then_versions_columns_conditions_and_metadata() {
        let o = json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition",
            "metadata":{"name":"widgets.sample.io","uid":"crd-uid","creationTimestamp":"2026-11-01T00:00:00Z"},
            "spec":{"group":"sample.io","scope":"Namespaced",
                "names":{"kind":"Widget","plural":"widgets","singular":"widget","shortNames":["wd","wdg"],"categories":["all"],"listKind":"WidgetList"},
                "conversion":{"strategy":"Webhook","webhook":{"clientConfig":{"service":{"name":"converter","namespace":"system","path":"/convert"},"caBundle":"PRIVATE_CA"}}},
                "versions":[
                    {"name":"v2","served":true,"storage":true,"additionalPrinterColumns":[{"name":"Ready","type":"string","jsonPath":".status.conditions[?(@.type==\"Ready\")].status"},{"name":"Replicas","type":"integer","jsonPath":".spec.replicas","priority":1}],
                     "schema":{"openAPIV3Schema":{"properties":{"huge":{"description":"Huge schema belongs in Schema"}}}}},
                    {"name":"v1","served":true,"storage":false,"deprecated":true,"deprecationWarning":"use v2","additionalPrinterColumns":[{"name":"Size","type":"integer","jsonPath":".spec.size"}]},
                    {"name":"v0","served":false,"storage":false}]},
            "status":{"storedVersions":["v1","v2"],"conditions":[{"type":"Established","status":"True"},{"type":"NamesAccepted","status":"True"}]}});
        let m = project(&o);
        assert_eq!(
            titles(&m),
            [
                "Definition",
                "Versions",
                "Printer columns",
                "Conditions",
                "Metadata"
            ]
        );
        let d = section(&m, "Definition");
        assert_eq!(value(d, "Kind"), "Widget");
        assert_eq!(value(d, "Scope"), "Namespaced");
        assert_eq!(value(d, "Short names"), "wd, wdg");
        assert_eq!(value(d, "Categories"), "all");
        assert_eq!(value(d, "Storage version"), "v2");
        let stored = d
            .fields
            .iter()
            .find(|f| f.name == "Stored versions")
            .unwrap();
        assert_eq!(
            (stored.value.as_str(), stored.tone.as_str()),
            ("v1, v2", "warning")
        );
        assert_eq!(value(d, "Conversion"), "Webhook");
        let webhook = d
            .fields
            .iter()
            .find(|f| f.name == "Webhook Service")
            .unwrap();
        assert_eq!(webhook.value, "system/converter:443/convert");
        let link = &m.links[webhook.link as usize - 1];
        assert_eq!(
            (
                link.kind.as_str(),
                link.namespace.as_str(),
                link.name.as_str()
            ),
            ("Service", "system", "converter")
        );
        let versions = section(&m, "Versions");
        let row = |i: usize| {
            versions.rows[i]
                .cells
                .iter()
                .map(|c| c.value.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(row(0), ["v2", "Yes", "Yes", "No"]);
        assert_eq!(row(1), ["v1", "Yes", "No", "Yes · use v2"]);
        assert_eq!(row(2), ["v0", "No", "No", "No"]);
        let columns = section(&m, "Printer columns");
        assert_eq!(
            columns.columns,
            ["Version", "Column", "Type", "JSONPath", "Priority"]
        );
        let first: Vec<_> = columns.rows[0]
            .cells
            .iter()
            .map(|c| c.value.as_str())
            .collect();
        assert_eq!(
            first,
            [
                "v2",
                "Ready",
                "string",
                ".status.conditions[?(@.type==\"Ready\")].status",
                "0"
            ]
        );
        assert_eq!(columns.rows[1].cells[4].value, "1");
        assert_eq!(columns.rows[2].cells[1].value, "Size");
        let printed = format!("{m:?}");
        assert!(!printed.contains("Huge schema belongs in Schema"));
        assert!(!printed.contains("PRIVATE_CA"));
        assert!(m.sections.iter().all(|s| s.note.is_empty()), "no notes");
        use kithscope_kube::columns::custom::reads_definition;
        assert!(reads_definition("sample.io", "Widget"));
        assert!(!reads_definition(
            "apiextensions.k8s.io",
            "CustomResourceDefinition"
        ));
    }

    #[test]
    fn a_bare_definition_reads_dashes_and_one_version_drops_the_version_column() {
        let o = json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition",
            "spec":{"group":"sample.io","names":{"kind":"Widget"},"versions":[{"name":"v1","served":true,"storage":true,"additionalPrinterColumns":[{"name":"Size","type":"integer","jsonPath":".spec.size"}]}]},
            "status":{"storedVersions":["v1"],"conditions":[{"type":"Established","status":"False","reason":"Installing"}]}});
        let m = project(&o);
        let d = section(&m, "Definition");
        assert_eq!(value(d, "Conversion"), "None");
        assert!(
            d.fields.iter().all(|f| f.name != "Stored versions"),
            "no migration pending"
        );
        assert!(
            d.fields
                .iter()
                .all(|f| f.name != "Short names" && f.name != "Webhook URL")
        );
        assert_eq!(
            section(&m, "Printer columns").columns,
            ["Column", "Type", "JSONPath", "Priority"]
        );
        assert_eq!(
            m.tone, "danger",
            "a definition that is not established needs attention"
        );
        let none = project(
            &json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","spec":{"versions":[]}}),
        );
        assert_eq!(
            value(section(&none, "Definition"), "Storage version"),
            MISSING
        );
        assert!(none.sections.iter().all(|s| s.title != "Printer columns"));
    }

    #[test]
    fn a_custom_resource_leads_with_its_printer_columns_then_generic_fields() {
        use kithscope_kube::dynamic::PrinterField;
        let field = |name: &str, value: Value, value_type: &str, priority: u64| PrinterField {
            name: name.into(),
            value,
            value_type: value_type.into(),
            description: if name == "Enabled" {
                "Configured enablement".into()
            } else {
                String::new()
            },
            priority,
        };
        let columns = vec![
            field("Observed", Value::Null, "string", 1),
            field("Enabled", json!(false), "boolean", 0),
            field("Count", json!(0), "integer", 0),
            field("Phase", json!(""), "string", 0),
            field("Age", json!("2026-11-01T00:00:00Z"), "date", 0),
        ];
        let o = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","uid":"u"},
            "spec":{"enabled":false},"status":{"observedGeneration":2,"conditions":[{"type":"Ready","status":"True"}]}});
        let m = project_printer(&o, &columns, "");
        assert_eq!(titles(&m)[0], SUMMARY);
        let s = section(&m, SUMMARY);
        let shown: Vec<_> = s
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("Enabled", "No"),
                ("Count", "0"),
                ("Phase", MISSING),
                ("Observed", MISSING)
            ],
            "standard columns first, wide last, Age left to Metadata"
        );
        assert!(
            s.fields[0].path.contains("server column")
                && s.fields[0].path.contains("Configured enablement")
        );
        assert!(!s.advanced && s.note.is_empty());
        assert!(titles(&m).contains(&"Conditions") && titles(&m).contains(&"Specification"));
        assert_eq!(*titles(&m).last().unwrap(), "Metadata");
        // A failed read is the one thing the section says.
        let failed = project_printer(&o, &[], "Printer fields unavailable: denied");
        let warning = &section(&failed, SUMMARY).fields[0];
        assert_eq!(
            (warning.value.as_str(), warning.tone.as_str()),
            ("Printer fields unavailable: denied", "warning")
        );
        // A plain object without server columns has no Summary.
        assert!(
            project_printer(&o, &[], "")
                .sections
                .iter()
                .all(|s| s.title != SUMMARY)
        );
    }
}
