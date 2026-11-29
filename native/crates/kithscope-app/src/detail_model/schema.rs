//! Bounded schema outline prepared off the presentation thread. References are
//! local only; recursive/foreign references remain labelled leaves.
use super::text;
use nsh_core::prelude::*;
use serde_json::Value;
use std::collections::BTreeSet;
const MAX_NODES: usize = 192;
const MAX_DEPTH: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct SchemaVersion {
    pub name: String,
    pub served: Option<bool>,
    pub storage: bool,
    pub deprecated: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct SchemaNode {
    pub id: u32,
    pub parent: u32,
    pub name: String,
    pub path: String,
    pub source: String,
    pub value_type: String,
    pub required: bool,
    pub description: String,
    pub constraints: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, JsObject)]
pub struct SchemaModel {
    pub kind: String,
    pub version: String,
    pub versions: Vec<SchemaVersion>,
    pub nodes: Vec<SchemaNode>,
    pub limited: bool,
    pub message: String,
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}
fn pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}
fn is_crd(v: &Value) -> bool {
    string(v, "kind") == "CustomResourceDefinition"
        && string(v, "apiVersion").starts_with("apiextensions.k8s.io/")
}

pub fn project(document: &Value, version: Option<&str>) -> SchemaModel {
    let mut model = SchemaModel::default();
    let (root, source) = if is_crd(document) {
        model.kind = text(
            document
                .pointer("/spec/names/kind")
                .and_then(Value::as_str)
                .unwrap_or("Custom resource"),
        );
        let versions = document
            .pointer("/spec/versions")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        model.versions = versions
            .iter()
            .take(32)
            .map(|v| SchemaVersion {
                name: text(string(v, "name")),
                served: v["served"].as_bool(),
                storage: v["storage"] == true,
                deprecated: v["deprecated"] == true,
            })
            .collect();
        model.limited = versions.len() > 32;
        let selected = version
            .and_then(|name| {
                versions
                    .iter()
                    .take(32)
                    .position(|v| string(v, "name") == name)
            })
            .or_else(|| versions.iter().take(32).position(|v| v["storage"] == true))
            .unwrap_or(0);
        let Some(selected_version) = versions.get(selected) else {
            model.message = "No version schema is reported by this definition.".into();
            return model;
        };
        model.version = text(string(selected_version, "name"));
        if selected_version["deprecated"] == true {
            model.message = text(
                selected_version
                    .get("deprecationWarning")
                    .and_then(Value::as_str)
                    .unwrap_or("This API version is deprecated."),
            );
        }
        if version.is_some_and(|v| v != model.version) {
            model.message =
                "The requested schema version is not retained. Refresh the definition.".into();
            return model;
        }
        let Some(root) = selected_version.pointer("/schema/openAPIV3Schema") else {
            model.message = "No OpenAPI schema is reported for this version.".into();
            return model;
        };
        (
            root,
            format!("/spec/versions/{selected}/schema/openAPIV3Schema"),
        )
    } else {
        model.kind = text(string(document, "selectedKind"));
        model.version = text(string(document, "selectedVersion"));
        let Some(root) = document.get("schema") else {
            model.message =
                "No selected-kind schema is available. Raw text remains available.".into();
            return model;
        };
        (root, "/schema".into())
    };
    let root_name = if model.kind.is_empty() {
        "Resource".into()
    } else {
        model.kind.clone()
    };
    let mut builder = Outline {
        document,
        model: &mut model,
        references: BTreeSet::new(),
    };
    builder.walk(root, 0, &root_name, "/", &source, false, 0);
    model
}
struct Outline<'a> {
    document: &'a Value,
    model: &'a mut SchemaModel,
    references: BTreeSet<String>,
}
impl Outline<'_> {
    #[allow(clippy::too_many_arguments)]
    fn walk(
        &mut self,
        schema: &Value,
        parent: u32,
        name: &str,
        path: &str,
        source: &str,
        required: bool,
        depth: usize,
    ) {
        if self.model.nodes.len() >= MAX_NODES {
            self.model.limited = true;
            return;
        }
        let reference = schema.get("$ref").and_then(Value::as_str);
        let mut resolved_source = None;
        let resolved = reference
            .and_then(|r| r.strip_prefix("#/supportingSchemas/"))
            .and_then(|name| {
                self.document
                    .get("supportingSchemas")
                    .and_then(|s| s.get(name))
                    .inspect(|_| {
                        resolved_source = Some(format!("/supportingSchemas/{}", pointer(name)));
                    })
            });
        let local = resolved.unwrap_or(schema);
        let ty = if local["x-kubernetes-int-or-string"] == true {
            "integer or string"
        } else {
            local.get("type").and_then(Value::as_str).unwrap_or(
                if local.get("properties").is_some() {
                    "object"
                } else {
                    "unspecified"
                },
            )
        };
        let mut constraints = Vec::new();
        for key in [
            "format",
            "default",
            "enum",
            "nullable",
            "minimum",
            "maximum",
            "minLength",
            "maxLength",
            "pattern",
            "minItems",
            "maxItems",
            "uniqueItems",
            "additionalProperties",
            "x-kubernetes-preserve-unknown-fields",
            "x-kubernetes-list-type",
            "x-kubernetes-map-type",
        ] {
            if let Some(value) = local.get(key) {
                // A large nested schema belongs to child rows/raw text, not a
                // JSON wall in the selected field's constraints.
                if key == "additionalProperties" && value.is_object() {
                    continue;
                }
                constraints.push(format!("{key}: {}", text(&value.to_string())));
            }
        }
        let recursive = reference.is_some_and(|r| self.references.contains(r));
        if let Some(r) = reference {
            constraints.push(if recursive {
                format!("Recursive reference: {r}")
            } else if resolved.is_none() {
                format!("Unresolved reference: {r} (not fetched)")
            } else {
                format!("Reference: {r}")
            });
        }
        let id = self.model.nodes.len() as u32 + 1;
        self.model.nodes.push(SchemaNode {
            id,
            parent,
            name: text(name),
            path: text(path),
            source: text(source),
            value_type: text(ty),
            required,
            description: text(
                schema
                    .get("description")
                    .or_else(|| local.get("description"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
            constraints: text(&constraints.join("\n")),
        });
        if recursive || (reference.is_some() && resolved.is_none()) {
            return;
        }
        let children = local.get("properties").is_some()
            || local.get("items").is_some()
            || local
                .get("additionalProperties")
                .is_some_and(Value::is_object)
            || ["allOf", "oneOf", "anyOf"]
                .iter()
                .any(|k| local.get(k).is_some());
        if depth >= MAX_DEPTH {
            self.model.limited |= children;
            return;
        }
        if let Some(r) = reference {
            self.references.insert(r.into());
        }
        let source = resolved_source.as_deref().unwrap_or(source);
        if let Some(properties) = local.get("properties").and_then(Value::as_object) {
            let required = local.get("required").and_then(Value::as_array);
            let mut properties: Vec<_> = properties.iter().collect();
            if depth == 0 {
                properties.sort_by_key(|(name, _)| match name.as_str() {
                    "spec" => 0,
                    "status" => 1,
                    "metadata" => 3,
                    _ => 2,
                });
            }
            for (name, child) in properties {
                if self.model.nodes.len() >= MAX_NODES {
                    self.model.limited = true;
                    break;
                }
                let required = required.is_some_and(|r| r.iter().any(|v| v.as_str() == Some(name)));
                self.walk(
                    child,
                    id,
                    name,
                    &format!("{}/{}", path.trim_end_matches('/'), pointer(name)),
                    &format!("{source}/properties/{}", pointer(name)),
                    required,
                    depth + 1,
                );
            }
        }
        if let Some(items) = local.get("items") {
            self.walk(
                items,
                id,
                "[item]",
                &format!("{path}/[]"),
                &format!("{source}/items"),
                false,
                depth + 1,
            );
        }
        if let Some(additional) = local.get("additionalProperties").filter(|v| v.is_object()) {
            self.walk(
                additional,
                id,
                "[additional key]",
                &format!("{path}/*"),
                &format!("{source}/additionalProperties"),
                false,
                depth + 1,
            );
        }
        for key in ["allOf", "oneOf", "anyOf"] {
            if let Some(branches) = local.get(key).and_then(Value::as_array) {
                for (i, child) in branches.iter().take(MAX_NODES).enumerate() {
                    self.walk(
                        child,
                        id,
                        &format!("{key} [{}]", i + 1),
                        path,
                        &format!("{source}/{key}/{i}"),
                        false,
                        depth + 1,
                    );
                    if self.model.nodes.len() >= MAX_NODES {
                        self.model.limited = true;
                        break;
                    }
                }
            }
        }
        if let Some(r) = reference {
            self.references.remove(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn version_schema_preserves_required_false_defaults_and_descriptions() {
        let d = json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","spec":{"names":{"kind":"Widget"},"versions":[{"name":"v1","served":true,"storage":false,"deprecated":true,"schema":{"openAPIV3Schema":{"type":"object","properties":{"old":{"type":"string"}}}}},{"name":"v2","served":true,"storage":true,"schema":{"openAPIV3Schema":{"type":"object","required":["enabled"],"properties":{"enabled":{"type":"boolean","default":false,"description":"Whether enabled"}}}}}]}});
        let model = project(&d, None);
        assert_eq!(model.version, "v2");
        let enabled = model.nodes.iter().find(|n| n.name == "enabled").unwrap();
        assert!(enabled.required);
        assert!(enabled.constraints.contains("default: false"));
        assert_eq!(enabled.description, "Whether enabled");
        assert!(
            project(&d, Some("v1"))
                .nodes
                .iter()
                .any(|n| n.name == "old")
        );
        assert!(project(&d, Some("v3")).nodes.is_empty());
    }
    #[test]
    fn outline_bounds_cycles_and_never_follows_external_references() {
        let d = json!({"selectedKind":"Widget","schema":{"type":"object","properties":{"local":{"$ref":"#/supportingSchemas/Recursive"},"foreign":{"$ref":"https://example.invalid/schema"}}},"supportingSchemas":{"Recursive":{"type":"object","properties":{"again":{"$ref":"#/supportingSchemas/Recursive"}}}}});
        let m = project(&d, None);
        assert!(m.nodes.len() < 10);
        assert!(
            m.nodes
                .iter()
                .any(|n| n.constraints.contains("Recursive reference"))
        );
        assert!(
            m.nodes
                .iter()
                .any(|n| n.constraints.contains("not fetched"))
        );
        let properties: serde_json::Map<String, Value> = (0..1000)
            .map(|i| {
                (
                    format!("field-{i}"),
                    json!({"type":"string","description":"界".repeat(2000)}),
                )
            })
            .collect();
        let m = project(&json!({"schema":{"properties":properties}}), None);
        assert_eq!(m.nodes.len(), MAX_NODES);
        assert!(m.limited);
        assert!(m.nodes.iter().all(|n| n.description.len() <= 2048));
    }
}
