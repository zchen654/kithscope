//! CustomResourceDefinitions, and the columns of custom resources: the
//! `additionalPrinterColumns` their definition declares for the listed
//! version, read like kubectl reads them.
//!
//! A custom kind's columns are not static. The list's worker reads its
//! definition once per discovered type ([`Printer::from_definition`]); the
//! resulting [`Printer`] travels with the list's rows and computes their cells.
//! Each column's key names its type and JSON path (`integer:.spec.replicas`),
//! so sorting ([`sort_key`]) and alignment ([`end_aligned`]) need nothing but
//! the key.
#[cfg(test)]
use super::MISSING;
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
fn string<'a>(object: &'a Value, pointer: &str) -> Option<&'a str> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn array<'a>(object: &'a Value, pointer: &str) -> &'a [Value] {
    object
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(crate) static CRD: Kind = Kind {
    columns: &[
        column("/spec/names/kind", "Kind", 140., 1, false),
        column("/spec/group", "Group", 180., 2, false),
        column("versions", "Versions", 170., 3, true),
        column("/spec/scope", "Scope", 104., 4, false),
    ],
    cells: crd,
};
/// A version as the Versions column and the definition's page read it:
/// `v1 (storage)`, `v1beta1 (deprecated)`, `v1alpha1 (not served)`.
pub(crate) fn version_label(version: &Value) -> Option<String> {
    let name = string(version, "/name")?;
    let marks: Vec<&str> = [
        (version["storage"] == true).then_some("storage"),
        (version["deprecated"] == true).then_some("deprecated"),
        (version["served"] == false).then_some("not served"),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(if marks.is_empty() {
        name.into()
    } else {
        format!("{name} ({})", marks.join(", "))
    })
}
fn crd(o: &Value) -> Vec<Cell> {
    let versions: Vec<String> = array(o, "/spec/versions")
        .iter()
        .take(16)
        .filter_map(version_label)
        .collect();
    let storage = array(o, "/spec/versions")
        .iter()
        .find(|v| v["storage"] == true)
        .and_then(|v| string(v, "/name"));
    vec![
        string(o, "/spec/names/kind").map_or_else(Cell::missing, Cell::text),
        string(o, "/spec/group").map_or_else(Cell::missing, Cell::text),
        if versions.is_empty() {
            Cell::missing()
        } else {
            // Sorted by the version objects are stored as.
            Cell::sorted(
                versions.join(", "),
                Some(SortKey::Text(storage.unwrap_or_default().to_lowercase())),
            )
        },
        string(o, "/spec/scope").map_or_else(Cell::missing, Cell::text),
    ]
}

/// The most columns a custom kind shows besides Name, Namespace, Status and Age.
pub(crate) const MAX_COLUMNS: usize = 6;
const MAX_PATH: usize = 256;
const MAX_STEPS: usize = 16;
/// Nodes a wildcard or filter step may carry forward.
const MAX_NODES: usize = 64;

/// A printer column's declared type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Integer,
    Number,
    Boolean,
    Date,
    String,
}
impl Type {
    fn parse(name: &str) -> Self {
        match name {
            "integer" => Self::Integer,
            "number" => Self::Number,
            "boolean" => Self::Boolean,
            "date" => Self::Date,
            _ => Self::String,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::String => "string",
        }
    }
    fn align(self) -> Align {
        match self {
            Self::Integer | Self::Number | Self::Date => Align::End,
            Self::Boolean | Self::String => Align::Start,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Literal {
    Text(String),
    Number(f64),
    Bool(bool),
}
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Field(String),
    Index(i64),
    All,
    /// `[?(@.a.b == literal)]`, `!=`, or `[?(@.a)]` (present).
    Filter {
        path: Vec<String>,
        equal: bool,
        literal: Option<Literal>,
    },
}
/// The JSONPath subset printer columns use: `.a.b`, `['a.b']`, `[0]`, `[-1]`,
/// `[*]` and `[?(@.type=="Ready")]`. Recursive descent, unions, slices and
/// functions are not read; such a column is left out.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Path(Vec<Step>);

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '$' | '/')
}
fn quoted(chars: &[char], at: &mut usize) -> Option<String> {
    let quote = *chars.get(*at)?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    *at += 1;
    let mut out = String::new();
    while let Some(&c) = chars.get(*at) {
        *at += 1;
        if c == quote {
            return Some(out);
        }
        out.push(c);
    }
    None
}
fn name(chars: &[char], at: &mut usize) -> Option<String> {
    let start = *at;
    while chars.get(*at).copied().is_some_and(name_char) {
        *at += 1;
    }
    (*at > start).then(|| chars[start..*at].iter().collect())
}
fn skip_space(chars: &[char], at: &mut usize) {
    while chars.get(*at).is_some_and(|c| c.is_whitespace()) {
        *at += 1;
    }
}
fn literal(text: &str) -> Option<Literal> {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    if let Some(s) = quoted(&chars, &mut at) {
        return (at == chars.len()).then_some(Literal::Text(s));
    }
    match text {
        "true" => Some(Literal::Bool(true)),
        "false" => Some(Literal::Bool(false)),
        _ => text
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Literal::Number),
    }
}
fn filter(inner: &str) -> Option<Step> {
    // inner is what sits between `[?(` and `)]`.
    let inner = inner.trim();
    let (left, equal, right) = if let Some((l, r)) = inner.split_once("==") {
        (l, true, Some(r))
    } else if let Some((l, r)) = inner.split_once("!=") {
        (l, false, Some(r))
    } else {
        (inner, true, None)
    };
    let left = left.trim().strip_prefix('@')?;
    let path: Vec<String> = if left.is_empty() {
        Vec::new()
    } else {
        left.strip_prefix('.')?
            .split('.')
            .map(|s| {
                (!s.is_empty() && s.chars().all(name_char))
                    .then(|| s.to_owned())
                    .ok_or(())
            })
            .collect::<Result<_, _>>()
            .ok()?
    };
    let literal = match right {
        Some(r) => Some(literal(r)?),
        None => None,
    };
    if path.is_empty() && literal.is_none() {
        return None;
    }
    Some(Step::Filter {
        path,
        equal,
        literal,
    })
}
impl Path {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .unwrap_or(text)
            .trim();
        if text.is_empty() || text.len() > MAX_PATH {
            return None;
        }
        let text = text.strip_prefix('$').unwrap_or(text);
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let mut steps = Vec::new();
        while at < chars.len() {
            if steps.len() >= MAX_STEPS {
                return None;
            }
            match chars[at] {
                '.' => {
                    at += 1;
                    if chars.get(at) == Some(&'*') {
                        at += 1;
                        steps.push(Step::All);
                    } else {
                        // `..` (recursive descent) has no name here.
                        steps.push(Step::Field(name(&chars, &mut at)?));
                    }
                }
                '[' => {
                    at += 1;
                    skip_space(&chars, &mut at);
                    match chars.get(at)? {
                        '\'' | '"' => {
                            let field = quoted(&chars, &mut at)?;
                            steps.push(Step::Field(field));
                        }
                        '*' => {
                            at += 1;
                            steps.push(Step::All);
                        }
                        '?' => {
                            at += 1;
                            if chars.get(at) != Some(&'(') {
                                return None;
                            }
                            at += 1;
                            let start = at;
                            // Up to the `)` that closes the filter; quotes may hold `)`.
                            let mut quote = None;
                            while let Some(&c) = chars.get(at) {
                                match quote {
                                    Some(q) if c == q => quote = None,
                                    Some(_) => {}
                                    None if c == '\'' || c == '"' => quote = Some(c),
                                    None if c == ')' => break,
                                    None => {}
                                }
                                at += 1;
                            }
                            let inner: String = chars.get(start..at)?.iter().collect();
                            at += 1;
                            steps.push(filter(&inner)?);
                        }
                        _ => {
                            let start = at;
                            if chars.get(at) == Some(&'-') {
                                at += 1;
                            }
                            while chars.get(at).is_some_and(char::is_ascii_digit) {
                                at += 1;
                            }
                            let number: String = chars.get(start..at)?.iter().collect();
                            steps.push(Step::Index(number.parse().ok()?));
                        }
                    }
                    skip_space(&chars, &mut at);
                    if chars.get(at) != Some(&']') {
                        return None;
                    }
                    at += 1;
                }
                _ => return None,
            }
        }
        (!steps.is_empty()).then_some(Self(steps))
    }
    /// The first value the path finds, as kubectl prints a printer column.
    pub(crate) fn first<'a>(&self, object: &'a Value) -> Option<&'a Value> {
        let mut nodes = vec![object];
        for step in &self.0 {
            let mut next = Vec::new();
            for node in nodes {
                match step {
                    Step::Field(name) => next.extend(node.as_object().and_then(|m| m.get(name))),
                    Step::Index(i) => {
                        if let Some(items) = node.as_array() {
                            let len = items.len() as i64;
                            let i = if *i < 0 { len + i } else { *i };
                            if (0..len).contains(&i) {
                                next.push(&items[i as usize]);
                            }
                        }
                    }
                    Step::All => match node {
                        Value::Array(items) => next.extend(items.iter().take(MAX_NODES)),
                        Value::Object(map) => next.extend(map.values().take(MAX_NODES)),
                        _ => {}
                    },
                    Step::Filter {
                        path,
                        equal,
                        literal,
                    } => {
                        for item in node.as_array().into_iter().flatten().take(MAX_NODES) {
                            let found = path
                                .iter()
                                .try_fold(item, |v, key| v.as_object().and_then(|m| m.get(key)));
                            let keep = match (found, literal) {
                                (None, None) => false,
                                (Some(v), None) => !v.is_null(),
                                (found, Some(literal)) => {
                                    let same = found.is_some_and(|v| matches(v, literal));
                                    same == *equal
                                }
                            };
                            if keep {
                                next.push(item);
                            }
                        }
                    }
                }
                if next.len() >= MAX_NODES {
                    next.truncate(MAX_NODES);
                    break;
                }
            }
            if next.is_empty() {
                return None;
            }
            nodes = next;
        }
        nodes.into_iter().next().filter(|v| !v.is_null())
    }
}
fn matches(value: &Value, literal: &Literal) -> bool {
    match (value, literal) {
        (Value::String(s), Literal::Text(t)) => s == t,
        (Value::Bool(b), Literal::Bool(l)) => b == l,
        (Value::Number(n), Literal::Number(l)) => n.as_f64() == Some(*l),
        // kubectl compares a quoted number or boolean with its printed value.
        (Value::Number(n), Literal::Text(t)) => n.to_string() == *t,
        (Value::Bool(b), Literal::Text(t)) => b.to_string() == *t,
        _ => false,
    }
}

/// API groups served by Kubernetes itself, never by a definition.
const BUILT_IN_GROUPS: &[&str] = &[
    "admissionregistration.k8s.io",
    "apiextensions.k8s.io",
    "apiregistration.k8s.io",
    "authentication.k8s.io",
    "authorization.k8s.io",
    "certificates.k8s.io",
    "coordination.k8s.io",
    "discovery.k8s.io",
    "events.k8s.io",
    "flowcontrol.apiserver.k8s.io",
    "internal.apiserver.k8s.io",
    "metrics.k8s.io",
    "networking.k8s.io",
    "node.k8s.io",
    "rbac.authorization.k8s.io",
    "resource.k8s.io",
    "scheduling.k8s.io",
    "storage.k8s.io",
    "storagemigration.k8s.io",
];
/// Whether a kind's list reads its definition's printer columns: a group a
/// definition can declare (it holds a dot), not built in, without registered
/// columns and not a GitOps kind (those keep their status summary).
pub fn reads_definition(group: &str, kind: &str) -> bool {
    group.contains('.')
        && !BUILT_IN_GROUPS.contains(&group)
        && super::for_kind(group, kind).is_none()
        && crate::backend::gitops(group, kind).is_none()
}

/// One printer column of a custom kind.
#[derive(Clone, Debug, PartialEq)]
pub struct PrinterColumn {
    /// `{type}:{jsonPath}`; a DataTable key and the list's sort key.
    pub key: String,
    pub title: String,
    pub kind: Type,
    pub width: f32,
    pub priority: u8,
    pub grow: bool,
    path: Path,
}
impl PrinterColumn {
    pub fn align(&self) -> Align {
        self.kind.align()
    }
    /// The column's layout for `fit` (its key and title are its own).
    pub fn layout(&self) -> Column {
        Column {
            key: "",
            title: "",
            width: self.width,
            align: self.align(),
            sortable: true,
            priority: self.priority,
            grow: self.grow,
        }
    }
    pub(crate) fn cell(&self, object: &Value) -> Cell {
        cell(self.kind, self.path.first(object))
    }
}
/// A custom kind's columns, from its definition's printer columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Printer {
    pub columns: Vec<PrinterColumn>,
}
impl Printer {
    /// The columns `definition` declares for `version`, at most
    /// [`MAX_COLUMNS`]: kubectl's standard columns first, then its wide ones,
    /// each kept in declared order. Name, namespace and creation time are left
    /// out (the list shows them); so are paths outside the subset [`Path`]
    /// reads. None when no column remains or the definition is not for
    /// `group`/`kind`.
    pub fn from_definition(
        definition: &Value,
        group: &str,
        kind: &str,
        version: &str,
    ) -> Option<Self> {
        if definition["kind"] != "CustomResourceDefinition"
            || definition["spec"]["group"] != group
            || definition["spec"]["names"]["kind"] != kind
        {
            return None;
        }
        let declared = array(definition, "/spec/versions")
            .iter()
            .find(|v| v["name"] == version)
            .map(|v| array(v, "/additionalPrinterColumns"))
            .filter(|c| !c.is_empty())
            // apiextensions v1beta1 declared them once for every version.
            .unwrap_or_else(|| array(definition, "/spec/additionalPrinterColumns"));
        let mut candidates: Vec<(usize, PrinterColumn, u64)> = Vec::new();
        for (index, c) in declared.iter().take(64).enumerate() {
            let Some(json_path) = c["jsonPath"].as_str().or_else(|| c["JSONPath"].as_str()) else {
                continue;
            };
            let Some(path) = Path::parse(json_path) else {
                continue;
            };
            if matches!(
                path.0.as_slice(),
                [Step::Field(m), Step::Field(f)]
                    if m == "metadata" && matches!(f.as_str(), "name" | "namespace" | "creationTimestamp")
            ) {
                continue;
            }
            let Some(title) = c["name"].as_str().map(str::trim).filter(|t| !t.is_empty()) else {
                continue;
            };
            let kind = Type::parse(c["type"].as_str().unwrap_or("string"));
            let key = format!("{}:{}", kind.name(), json_path.trim());
            if candidates.iter().any(|(_, p, _)| p.key == key) {
                continue;
            }
            let title: String = title.chars().take(48).collect();
            let base: f32 = match kind {
                Type::Integer | Type::Number | Type::Boolean | Type::Date => 80.,
                Type::String => 120.,
            };
            let width = base.max((title.chars().count() as f32 * 7.5 + 28.).min(200.));
            candidates.push((
                index,
                PrinterColumn {
                    key,
                    title,
                    kind,
                    width,
                    priority: 0,
                    grow: kind == Type::String,
                    path,
                },
                c["priority"].as_u64().unwrap_or(0),
            ));
        }
        // Standard columns before wide ones, each in declared order.
        candidates.sort_by_key(|(index, _, priority)| (*priority > 0, *index));
        candidates.truncate(MAX_COLUMNS);
        let rank: Vec<usize> = candidates.iter().map(|(index, _, _)| *index).collect();
        candidates.sort_by_key(|(index, _, _)| *index);
        let columns: Vec<PrinterColumn> = candidates
            .into_iter()
            .map(|(index, mut column, _)| {
                // The least important (later, or wide) columns hide first.
                column.priority = rank.iter().position(|i| *i == index).unwrap_or(0) as u8 + 1;
                column
            })
            .collect();
        (!columns.is_empty()).then_some(Self { columns })
    }
    /// One cell per column, in order.
    pub fn cells(&self, object: &Value) -> Vec<String> {
        self.columns.iter().map(|c| c.cell(object).text).collect()
    }
    pub fn sortable(&self, key: &str) -> bool {
        self.columns.iter().any(|c| c.key == key)
    }
}

fn timestamp(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp())
}
fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        other => other.to_string(),
    }
}
/// A found value as its column's type reads and sorts.
fn cell(kind: Type, value: Option<&Value>) -> Cell {
    let Some(value) = value else {
        return Cell::missing();
    };
    match (kind, value) {
        (Type::Integer | Type::Number, Value::Number(n)) => {
            let text = match (kind, n.as_i64()) {
                (Type::Integer, Some(i)) => i.to_string(),
                (Type::Integer, None) => n
                    .as_f64()
                    .map_or_else(|| n.to_string(), |f| format!("{}", f.trunc())),
                _ => n.to_string(),
            };
            Cell::number(text, n.as_f64().unwrap_or(f64::NAN))
        }
        (Type::Boolean, Value::Bool(b)) => {
            Cell::number(if *b { "Yes" } else { "No" }, f64::from(u8::from(*b)))
        }
        (Type::Date, Value::String(s)) => match timestamp(s) {
            // Ascending is youngest first, like Age.
            Some(t) => Cell::number(super::relative::since(t), -(t as f64)),
            None => Cell::text(s),
        },
        (_, Value::String(s)) if s.is_empty() => Cell::missing(),
        (_, value) => Cell::text(plain(value)),
    }
}

/// Whether `key` names a printer column (`{type}:{jsonPath}`).
pub(crate) fn is_key(key: &str) -> bool {
    parse_key(key).is_some()
}
fn parse_key(key: &str) -> Option<(Type, Path)> {
    let (kind, path) = key.split_once(':')?;
    if !matches!(kind, "integer" | "number" | "boolean" | "date" | "string") {
        return None;
    }
    Some((Type::parse(kind), Path::parse(path)?))
}
/// Whether a printer column key holds numbers or dates, which align at the end.
pub fn end_aligned(key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(kind, _)| matches!(kind, "integer" | "number" | "date"))
}
/// Reads a printer column key once, for sorting many objects by it.
pub(crate) fn sorter(key: &str) -> Option<impl Fn(&Value) -> Option<SortKey>> {
    let (kind, path) = parse_key(key)?;
    Some(move |object: &Value| cell(kind, path.first(object)).sort)
}
/// An object's sort value for a printer column key.
pub(crate) fn sort_key(object: &Value, key: &str) -> Option<SortKey> {
    sorter(key)?(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn definition(columns: Value) -> Value {
        json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition",
            "metadata":{"name":"widgets.sample.io"},
            "spec":{"group":"sample.io","scope":"Namespaced","names":{"kind":"Widget","plural":"widgets"},
                "versions":[{"name":"v1","served":true,"storage":true,"additionalPrinterColumns":columns},
                            {"name":"v1beta1","served":false,"storage":false,"deprecated":true}]}})
    }

    #[test]
    fn paths_read_fields_indexes_wildcards_and_condition_filters() {
        let o = json!({"spec":{"replicas":3,"ports":[{"port":80},{"port":443}],"a.b":"dotted"},
            "status":{"conditions":[{"type":"Synced","status":"True"},{"type":"Ready","status":"False","reason":"Pending"}],
                "count":0,"enabled":false,"none":null}});
        let read = |p: &str| Path::parse(p).and_then(|p| p.first(&o).cloned());
        assert_eq!(read(".spec.replicas"), Some(json!(3)));
        assert_eq!(read("{.spec.replicas}"), Some(json!(3)));
        assert_eq!(read("$.spec.replicas"), Some(json!(3)));
        assert_eq!(read(".spec.ports[1].port"), Some(json!(443)));
        assert_eq!(read(".spec.ports[-1].port"), Some(json!(443)));
        assert_eq!(
            read(".spec.ports[*].port"),
            Some(json!(80)),
            "the first result, as kubectl"
        );
        assert_eq!(read(".spec['a.b']"), Some(json!("dotted")));
        assert_eq!(
            read(".status.conditions[?(@.type==\"Ready\")].status"),
            Some(json!("False"))
        );
        assert_eq!(
            read(".status.conditions[?(@.type=='Ready')].reason"),
            Some(json!("Pending"))
        );
        assert_eq!(
            read(".status.conditions[?(@.type!=\"Synced\")].type"),
            Some(json!("Ready"))
        );
        assert_eq!(
            read(".status.conditions[?(@.reason)].type"),
            Some(json!("Ready"))
        );
        assert_eq!(read(".status.count"), Some(json!(0)), "zero is a value");
        assert_eq!(
            read(".status.enabled"),
            Some(json!(false)),
            "false is a value"
        );
        assert_eq!(read(".status.none"), None);
        assert_eq!(read(".status.absent"), None);
        assert_eq!(read(".spec.ports[9].port"), None);
        assert_eq!(read(".status.conditions[?(@.type==\"Gone\")].status"), None);
        for unsupported in [
            "",
            "..spec",
            ".spec.ports[0:1]",
            ".spec.ports[0,1]",
            "spec",
            ".spec[",
            ".a[?(@.x==)]",
            &format!(".{}", "a".repeat(300)),
        ] {
            assert!(Path::parse(unsupported).is_none(), "{unsupported}");
        }
        let deep = (0..20).map(|_| ".a").collect::<String>();
        assert!(Path::parse(&deep).is_none(), "steps are bounded");
    }

    #[test]
    fn definition_columns_skip_metadata_cap_and_rank_wide_columns_last() {
        let d = definition(json!([
            {"name":"Ready","type":"string","jsonPath":".status.conditions[?(@.type==\"Ready\")].status"},
            {"name":"Wide","type":"string","jsonPath":".status.wide","priority":1},
            {"name":"Replicas","type":"integer","jsonPath":".spec.replicas"},
            {"name":"Age","type":"date","jsonPath":".metadata.creationTimestamp"},
            {"name":"Name","type":"string","jsonPath":".metadata.name"},
            {"name":"Bad","type":"string","jsonPath":"..recursive"},
            {"name":"","type":"string","jsonPath":".spec.untitled"},
            {"name":"Enabled","type":"boolean","jsonPath":".spec.enabled"},
            {"name":"Ratio","type":"number","jsonPath":".status.ratio"},
            {"name":"Synced","type":"date","jsonPath":".status.lastSync"},
            {"name":"Message","type":"string","jsonPath":".status.message"},
            {"name":"Again","type":"integer","jsonPath":".spec.replicas"}
        ]));
        let p = Printer::from_definition(&d, "sample.io", "Widget", "v1").unwrap();
        let titles: Vec<_> = p.columns.iter().map(|c| c.title.as_str()).collect();
        // Six standard columns win over the wide one; declared order is kept.
        assert_eq!(
            titles,
            ["Ready", "Replicas", "Enabled", "Ratio", "Synced", "Message"]
        );
        assert_eq!(p.columns[1].key, "integer:.spec.replicas");
        assert_eq!(p.columns[1].align(), Align::End);
        assert_eq!(p.columns[2].align(), Align::Start);
        assert_eq!(
            p.columns.iter().map(|c| c.priority).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6]
        );
        assert!(p.columns.iter().all(|c| c.width >= super::super::MIN_WIDTH));
        let few = definition(json!([
            {"name":"Wide","type":"string","jsonPath":".status.wide","priority":1},
            {"name":"Replicas","type":"integer","jsonPath":".spec.replicas"}
        ]));
        let p = Printer::from_definition(&few, "sample.io", "Widget", "v1").unwrap();
        assert_eq!(
            p.columns
                .iter()
                .map(|c| (c.title.as_str(), c.priority))
                .collect::<Vec<_>>(),
            [("Wide", 2), ("Replicas", 1)]
        );
        // Only Age, another kind or version, or a foreign definition: no columns.
        let age = definition(
            json!([{"name":"Age","type":"date","jsonPath":".metadata.creationTimestamp"}]),
        );
        assert!(Printer::from_definition(&age, "sample.io", "Widget", "v1").is_none());
        assert!(Printer::from_definition(&few, "sample.io", "Gadget", "v1").is_none());
        assert!(Printer::from_definition(&few, "other.io", "Widget", "v1").is_none());
        assert!(Printer::from_definition(&few, "sample.io", "Widget", "v1beta1").is_none());
        // v1beta1 definitions declared the columns once, for every version.
        let legacy = json!({"kind":"CustomResourceDefinition","spec":{"group":"sample.io","names":{"kind":"Widget"},
            "versions":[{"name":"v1"}],"additionalPrinterColumns":[{"name":"Size","type":"integer","JSONPath":".spec.size"}]}});
        let p = Printer::from_definition(&legacy, "sample.io", "Widget", "v1").unwrap();
        assert_eq!(p.columns[0].key, "integer:.spec.size");
    }

    #[test]
    fn cells_format_and_sort_by_type_with_missing_last() {
        let d = definition(json!([
            {"name":"Replicas","type":"integer","jsonPath":".spec.replicas"},
            {"name":"Ratio","type":"number","jsonPath":".status.ratio"},
            {"name":"Enabled","type":"boolean","jsonPath":".spec.enabled"},
            {"name":"Synced","type":"date","jsonPath":".status.lastSync"},
            {"name":"Ready","type":"string","jsonPath":".status.conditions[?(@.type==\"Ready\")].status"},
            {"name":"Spec","type":"string","jsonPath":".spec.nested"}
        ]));
        let p = Printer::from_definition(&d, "sample.io", "Widget", "v1").unwrap();
        let synced = chrono::Utc::now() - chrono::Duration::hours(3);
        let o = json!({"spec":{"replicas":10,"enabled":false,"nested":{"a":1}},
            "status":{"ratio":0.5,"lastSync":synced.to_rfc3339(),"conditions":[{"type":"Ready","status":"True"}]}});
        assert_eq!(p.cells(&o), ["10", "0.5", "No", "3h", "True", "{\"a\":1}"]);
        let empty = json!({"spec":{"replicas":"many","nested":""}});
        assert_eq!(
            p.cells(&empty),
            ["many", MISSING, MISSING, MISSING, MISSING, MISSING]
        );
        // Numbers by value, not text: 9 before 10.
        let nine = json!({"spec":{"replicas":9}});
        let key = &p.columns[0].key;
        let order = super::super::compare(&sort_key(&nine, key), &sort_key(&o, key), false);
        assert_eq!(order, std::cmp::Ordering::Less);
        // Missing sorts last both ways.
        for descending in [false, true] {
            assert_eq!(
                super::super::compare(
                    &sort_key(&empty, "integer:.spec.absent"),
                    &sort_key(&o, key),
                    descending
                ),
                std::cmp::Ordering::Greater
            );
        }
        // Dates sort like Age: ascending is the most recent first.
        let older = json!({"status":{"lastSync":"2020-01-01T00:00:00Z"}});
        let date = &p.columns[3].key;
        assert_eq!(
            super::super::compare(&sort_key(&o, date), &sort_key(&older, date), false),
            std::cmp::Ordering::Less
        );
        assert!(is_key(key) && is_key("string:.status.conditions[?(@.type==\"Ready\")].status"));
        assert!(
            !is_key("ports") && !is_key("/spec/x") && !is_key("weird:.a") && !is_key("integer:..a")
        );
        assert!(end_aligned("integer:.a") && end_aligned("date:.a") && !end_aligned("string:.a"));
        assert!(p.sortable(key) && !p.sortable("integer:.other"));
    }

    #[test]
    fn lists_sort_by_a_printer_column_with_missing_last() {
        let objects = vec![
            json!({"metadata":{"name":"a","uid":"1"},"spec":{"replicas":10}}),
            json!({"metadata":{"name":"b","uid":"2"},"spec":{}}),
            json!({"metadata":{"name":"c","uid":"3"},"spec":{"replicas":9}}),
        ];
        let names = |descending: bool| {
            let mut sorted = objects.clone();
            let query = crate::dynamic::ResourceQuery {
                sort: "integer:.spec.replicas".into(),
                descending,
                ..Default::default()
            };
            crate::dynamic::filter_sort(&mut sorted, &query);
            sorted
                .iter()
                .map(|o| o["metadata"]["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["c", "a", "b"]);
        assert_eq!(names(true), ["a", "c", "b"]);
        assert!(super::super::sorts_computed("string:.status.phase"));
        assert!(!super::super::sorts_computed("/status/phase"));
    }

    #[test]
    fn custom_status_follows_ready_conditions_before_a_free_form_phase() {
        use crate::backend::Health;
        let stamp = crate::Stamp {
            connection: "owned".into(),
            epoch: 0,
            generation: 0,
        };
        let resource = crate::dynamic::ResourceType {
            group: "sample.io".into(),
            version: "v1".into(),
            plural: "widgets".into(),
            kind: "Widget".into(),
            namespaced: true,
            ..Default::default()
        };
        let row = |status: Value| {
            let o = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"w","uid":"u"},"status":status});
            let row = crate::backend::resource_row(&stamp, &resource, &o).unwrap();
            (row.health, row.summary)
        };
        let ready = |s: &str| json!([{"type":"Ready","status":s}]);
        assert_eq!(
            row(json!({"phase":"Running","conditions":ready("True")})),
            (Health::Healthy, "Running".into())
        );
        assert_eq!(
            row(json!({"phase":"Running","conditions":ready("False")})),
            (Health::Unhealthy, "Running".into())
        );
        assert_eq!(
            row(json!({"conditions":ready("True")})),
            (Health::Healthy, "Ready".into())
        );
        assert_eq!(
            row(json!({"phase":"Pending"})),
            (Health::Progressing, "Pending".into())
        );
        assert_eq!(
            row(json!({"phase":"Running"})),
            (Health::Unknown, "Running".into())
        );
        assert_eq!(row(json!({})).0, Health::Unknown);
    }

    #[test]
    fn definitions_list_kind_group_marked_versions_and_scope() {
        let d = json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition",
            "spec":{"group":"sample.io","scope":"Namespaced","names":{"kind":"Widget"},
                "versions":[{"name":"v2","served":true,"storage":true},{"name":"v1","served":true,"storage":false,"deprecated":true},{"name":"v0","served":false,"storage":false}]}});
        let cells: Vec<_> = crd(&d).into_iter().map(|c| c.text).collect();
        assert_eq!(
            cells,
            [
                "Widget",
                "sample.io",
                "v2 (storage), v1 (deprecated), v0 (not served)",
                "Namespaced"
            ]
        );
        let bare: Vec<_> = crd(&json!({"kind":"CustomResourceDefinition"}))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(bare, [MISSING, MISSING, MISSING, MISSING]);
        assert_eq!(
            super::super::for_kind("apiextensions.k8s.io", "CustomResourceDefinition")
                .unwrap()
                .columns
                .len(),
            4
        );
    }
}
