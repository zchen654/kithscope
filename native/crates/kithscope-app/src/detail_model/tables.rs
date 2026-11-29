//! Small comparison tables, prepared from the captured object without more API calls.
use super::*;
type Cell = (String, String); // displayed value, exact source path (or labelled derivation)

pub(super) fn handles(kind: &str, path: &str) -> bool {
    roots(kind).contains(&path)
}
fn roots(kind: &str) -> &'static [&'static str] {
    match kind {
        "EndpointSlice" => &["/ports", "/endpoints"],
        "Endpoints" => &["/subsets"],
        "CustomResourceDefinition" => &["/spec/versions"],
        _ => &[],
    }
}
fn value(object: &Value, path: &str, absent: &str) -> Cell {
    let display = match object.pointer(path) {
        None | Some(Value::Null) => absent.into(),
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return (absent.into(), path.into());
            }
            let mut value = items
                .iter()
                .take(32)
                .map(scalar)
                .collect::<Vec<_>>()
                .join(", ");
            if items.len() > 32 {
                value.push_str(&format!(" … +{} more", items.len() - 32));
            }
            value
        }
        Some(v) => scalar(v),
    };
    (text(&display), path.into())
}
fn derived(display: impl Into<String>, path: impl Into<String>) -> Cell {
    (
        text(&display.into()),
        text(&format!("{} (summary)", path.into())),
    )
}
fn array<'a>(object: &'a Value, path: &str) -> &'a [Value] {
    object
        .pointer(path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn table(
    b: &mut Builder,
    title: &str,
    note: &str,
    columns: &[&str],
    rows: impl IntoIterator<Item = Vec<Cell>>,
) {
    let mut section = DetailSection {
        title: title.into(),
        note: note.into(),
        columns: columns.iter().map(|s| (*s).into()).collect(),
        ..Default::default()
    };
    for row in rows {
        if section.rows.len() >= 32 || b.remaining < columns.len() {
            b.model.limited = true;
            break;
        }
        let mut cells = Vec::new();
        for (name, (value, path)) in columns.iter().zip(row) {
            b.remaining -= 1;
            b.covered.insert(path.clone());
            cells.push(DetailField {
                id: (MAX_FIELDS - b.remaining) as u32,
                name: (*name).into(),
                value,
                path: text(&path),
                tone: String::new(),
                group: vec![],
                link: 0,
            });
        }
        section.rows.push(DetailRow { cells });
    }
    if section.rows.is_empty() {
        b.push(
            &mut section.fields,
            "Entries",
            &format!("(summary)/{title}"),
            "None reported".into(),
            "",
        );
    }
    if !section.rows.is_empty() || !section.fields.is_empty() {
        b.model.sections.push(section);
    }
}
pub(super) fn add(b: &mut Builder, o: &Value, kind: &str) {
    // Only legacy Endpoints still draw their tables here.
    #[allow(clippy::single_match)]
    match kind {
        "Endpoints" => {
            let mut addresses = Vec::new();
            let mut ports = Vec::new();
            for (i, subset) in array(o, "/subsets").iter().enumerate().take(33) {
                for (key, state) in [("addresses", "Ready"), ("notReadyAddresses", "Not ready")] {
                    for (j, _) in array(subset, &format!("/{key}"))
                        .iter()
                        .enumerate()
                        .take(33)
                    {
                        let p = format!("/subsets/{i}/{key}/{j}");
                        addresses.push(vec![
                            derived((i + 1).to_string(), format!("/subsets/{i}")),
                            value(o, &format!("{p}/ip"), "Not reported"),
                            derived(state, format!("{p} (subset readiness)")),
                            value(o, &format!("{p}/targetRef/name"), "Not set"),
                            value(o, &format!("{p}/nodeName"), "Not set"),
                        ]);
                    }
                }
                for (j, _) in array(subset, "/ports").iter().enumerate().take(33) {
                    let p = format!("/subsets/{i}/ports/{j}");
                    ports.push(vec![
                        derived((i + 1).to_string(), format!("/subsets/{i}")),
                        value(o, &format!("{p}/name"), "Unnamed"),
                        value(o, &format!("{p}/port"), "Not reported"),
                        value(o, &format!("{p}/protocol"), "Not reported"),
                    ]);
                }
            }
            table(
                b,
                "Addresses",
                "",
                &["Subset", "Address", "State", "Target", "Node"],
                addresses,
            );
            table(
                b,
                "Subset ports",
                "",
                &["Subset", "Name", "Port", "Protocol"],
                ports,
            );
        }
        _ => {}
    }
    // Retain fields outside table columns under a disclosure (hints, target
    // namespaces, future API additions). Exact paths already displayed are skipped.
    if matches!(kind, "EndpointSlice" | "Endpoints") {
        let entries: Vec<_> = roots(kind).iter().map(|path| ("Details", *path)).collect();
        b.section("Additional fields", "", true, &entries, o);
    }
}
