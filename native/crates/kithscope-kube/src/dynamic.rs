//! One bounded dynamic API engine for built-ins and custom resources.
//! GVR, scope, connection epoch and UID are retained independently of navigation.
use super::*;
mod data;
pub use data::{DataKey, DataKeyValue, data_key_inventory};
mod owned_events;
pub use owned_events::{MAX_MERGED_EVENTS, ObjectEvents};
mod printer;
use kube::core::{ApiResource, DynamicObject, GroupVersionKind};
pub use printer::{PrinterField, PrinterInspection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Mutex, Weak},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ResourceType {
    pub group: String,
    pub version: String,
    pub plural: String,
    pub kind: String,
    pub namespaced: bool,
    pub verbs: BTreeSet<String>,
    pub subresources: BTreeMap<String, BTreeSet<String>>,
}
impl ResourceType {
    pub fn api_version(&self) -> String {
        if self.group.is_empty() {
            self.version.clone()
        } else {
            format!("{}/{}", self.group, self.version)
        }
    }
    pub fn volatile(&self) -> bool {
        !self
            .verbs
            .iter()
            .any(|verb| ["watch", "create", "update", "patch", "delete"].contains(&verb.as_str()))
    }
    pub fn supports(&self, verb: &str) -> bool {
        self.verbs.contains(verb)
    }
    pub fn supports_subresource(&self, name: &str, verb: &str) -> bool {
        self.subresources
            .get(name)
            .is_some_and(|verbs| verbs.contains(verb))
    }
    pub(crate) fn api(
        &self,
        connection: &Connection,
        namespace: Option<&str>,
    ) -> Result<Api<DynamicObject>, Error> {
        self.validate_scope(namespace)?;
        let mut ar = ApiResource::from_gvk(&GroupVersionKind::gvk(
            &self.group,
            &self.version,
            &self.kind,
        ));
        ar.plural.clone_from(&self.plural);
        Ok(match namespace {
            Some(ns) => Api::namespaced_with(connection.client.clone(), ns, &ar),
            None => Api::all_with(connection.client.clone(), &ar),
        })
    }
    pub(crate) fn validate_scope(&self, namespace: Option<&str>) -> Result<(), Error> {
        if !segment(&self.version)
            || !segment(&self.plural)
            || self.kind.is_empty()
            || self.kind.len() > 128
            || !self
                .kind
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || (!self.group.is_empty() && !segment(&self.group))
            || namespace.is_some_and(|ns| !valid_namespace(ns))
            || (!self.namespaced && namespace.is_some())
        {
            return Err(err(
                ErrorKind::Validation,
                "Invalid API resource type or namespace scope.",
            ));
        }
        if self.verbs.len() > 32
            || self.verbs.iter().any(|v| v.len() > 64)
            || self.subresources.len() > 64
            || self.subresources.iter().any(|(name, verbs)| {
                !segment(name) || verbs.len() > 32 || verbs.iter().any(|v| v.len() > 64)
            })
        {
            return Err(err(
                ErrorKind::Capacity,
                "Resource capabilities exceed their safety bounds.",
            ));
        }
        Ok(())
    }
}
pub(crate) fn segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.')
}
/// Kubernetes path-segment names include RBAC names such as system:discovery.
/// Group/version/plural tokens use the stricter `segment` validator separately.
pub(crate) fn valid_resource_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && value != "."
        && value != ".."
        && !value.contains(['/', '%'])
        && !value.chars().any(char::is_control)
}
pub(crate) fn encoded_name(value: &str) -> String {
    value
        .bytes()
        .flat_map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                vec![byte as char]
            } else {
                format!("%{byte:02X}").chars().collect()
            }
        })
        .collect()
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceTarget {
    pub stamp: Stamp,
    pub resource: ResourceType,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: String,
}
impl ResourceTarget {
    pub(crate) fn validate(&self, connection: &Connection) -> Result<(), Error> {
        connection.check_stamp(&self.stamp)?;
        self.resource.validate_scope(self.namespace.as_deref())?;
        if !valid_resource_name(&self.name)
            || self.uid.is_empty()
            || self.uid.len() > 256
            || (self.resource.namespaced && self.namespace.is_none())
        {
            return Err(err(
                ErrorKind::Validation,
                "Choose an exact resource name, scope and UID.",
            ));
        }
        Ok(())
    }
    pub(crate) fn check_object(&self, object: &Value) -> Result<(), Error> {
        if object.pointer("/metadata/uid").and_then(Value::as_str) != Some(self.uid.as_str()) {
            return Err(err(
                ErrorKind::Replaced,
                "The selected resource UID no longer exists. Open its replacement explicitly.",
            ));
        }
        if object.pointer("/metadata/name").and_then(Value::as_str) != Some(&self.name)
            || object
                .pointer("/metadata/namespace")
                .and_then(Value::as_str)
                != self.namespace.as_deref()
            || object.get("apiVersion").and_then(Value::as_str)
                != Some(&self.resource.api_version())
            || object.get("kind").and_then(Value::as_str) != Some(&self.resource.kind)
        {
            return Err(err(
                ErrorKind::Validation,
                "The server returned a different resource identity.",
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct DiscoveryFailure {
    pub route: String,
    pub error: Error,
}
#[derive(Clone, Debug)]
pub struct DiscoverySnapshot {
    pub stamp: Stamp,
    pub resources: Vec<ResourceType>,
    pub preferred_versions: BTreeMap<String, String>,
    pub failures: Vec<DiscoveryFailure>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ResourceQuery {
    pub labels: String,
    pub fields: String,
    pub search: String,
    /// JSON pointer into a redacted object, e.g. /metadata/name, or a computed
    /// column key (`age`, `ports`; see `columns`).
    pub sort: String,
    pub descending: bool,
}
impl ResourceQuery {
    fn validate(&self) -> Result<(), Error> {
        if [&self.labels, &self.fields, &self.search, &self.sort]
            .iter()
            .any(|s| s.len() > 1024)
            || (!self.sort.is_empty()
                && !self.sort.starts_with('/')
                && !crate::columns::sorts_computed(&self.sort))
        {
            return Err(err(
                ErrorKind::Validation,
                "Resource filters exceed their bounds or use an invalid sort pointer.",
            ));
        }
        Ok(())
    }
    fn list_params(&self, token: &str) -> ListParams {
        let mut lp = ListParams::default().limit(PAGE_SIZE).continue_token(token);
        if !self.labels.is_empty() {
            lp = lp.labels(&self.labels);
        }
        if !self.fields.is_empty() {
            lp = lp.fields(&self.fields);
        }
        lp
    }
    fn watch_params(&self) -> WatchParams {
        let mut wp = WatchParams::default().timeout(25);
        if !self.labels.is_empty() {
            wp = wp.labels(&self.labels);
        }
        if !self.fields.is_empty() {
            wp = wp.fields(&self.fields);
        }
        wp
    }
}
#[derive(Clone, Debug)]
pub struct ResourceList {
    pub stamp: Stamp,
    pub objects: Vec<Value>,
    pub resource_version: String,
}
/// Values are never included implicitly in list/cache/bridge snapshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueAccess {
    MetadataOnly,
    ExplicitValues,
}
fn normalize(
    mut object: Value,
    resource: &ResourceType,
    namespace: Option<&str>,
) -> Result<Value, Error> {
    for (field, expected) in [
        ("apiVersion", resource.api_version()),
        ("kind", resource.kind.clone()),
    ] {
        match object.get(field).and_then(Value::as_str) {
            Some(actual) if actual != expected => {
                return Err(err(
                    ErrorKind::Validation,
                    "Resource response type differs from its requested API endpoint.",
                ));
            }
            None => object[field] = Value::String(expected),
            _ => {}
        }
    }
    let ns = object["metadata"]["namespace"].as_str();
    if resource.namespaced {
        if ns.is_none_or(|ns| !valid_namespace(ns))
            || namespace.is_some_and(|expected| ns != Some(expected))
        {
            return Err(err(
                ErrorKind::Validation,
                "Resource response namespace differs from its requested scope.",
            ));
        }
    } else if ns.is_some() {
        return Err(err(
            ErrorKind::Validation,
            "Cluster resource unexpectedly has a namespace.",
        ));
    }
    if object["metadata"]["name"]
        .as_str()
        .is_none_or(|name| !valid_resource_name(name))
        || (!resource.volatile()
            && object["metadata"]["uid"]
                .as_str()
                .is_none_or(|uid| uid.is_empty() || uid.len() > 256))
    {
        return Err(err(
            ErrorKind::Validation,
            "Resource response has invalid name or UID.",
        ));
    }
    Ok(object)
}
pub(crate) fn redact_detail(mut object: Value) -> Value {
    let kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
    if object["apiVersion"] == "v1"
        && (kind == "Secret" || kind == "ConfigMap")
        && let Some(map) = object.as_object_mut()
    {
        for field in ["data", "stringData", "binaryData"] {
            map.remove(field);
        }
    }
    if object["apiVersion"] == "v1"
        && matches!(object["kind"].as_str(), Some("Secret" | "ConfigMap"))
        && let Some(meta) = object.get_mut("metadata").and_then(Value::as_object_mut)
    {
        meta.remove("annotations");
        meta.remove("managedFields");
    }
    object
}
/// A listed object: [`redact`], with a ConfigMap's or Secret's key count (and
/// size) kept for its list columns (`columns::configuration::DATA_SUMMARY`).
pub(crate) fn redact_listed(mut object: Value) -> Value {
    crate::columns::configuration::summarize_data(&mut object);
    redact(object)
}
pub(crate) fn redact(object: Value) -> Value {
    let mut object = redact_detail(object);
    if let Some(meta) = object.get_mut("metadata").and_then(Value::as_object_mut) {
        // kubectl's last-applied annotation may contain an entire Secret. Only
        // the short flags list columns read survive (`columns::LIST_ANNOTATIONS`).
        let kept: serde_json::Map<String, Value> = match meta.remove("annotations") {
            Some(Value::Object(map)) => map
                .into_iter()
                .filter(|(key, value)| {
                    (crate::columns::LIST_ANNOTATIONS.contains(&key.as_str())
                        || (key == "deployment.kubernetes.io/revision"
                            && value.as_str().is_some_and(|v| v.parse::<u64>().is_ok())))
                        && value.as_str().is_some_and(|v| v.len() <= 256)
                })
                .collect(),
            _ => serde_json::Map::new(),
        };
        if !kept.is_empty() {
            meta.insert("annotations".into(), Value::Object(kept));
        }
        meta.remove("managedFields");
    }
    object
}
fn select_schema(document: Value, resource: &ResourceType) -> Result<Value, Error> {
    let schemas = document
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            err(
                ErrorKind::NotFound,
                "This API has no published object schemas.",
            )
        })?;
    let (_, root) = schemas
        .iter()
        .find(|(_, schema)| {
            schema
                .get("x-kubernetes-group-version-kind")
                .and_then(Value::as_array)
                .is_some_and(|gvks| {
                    gvks.iter().any(|gvk| {
                        gvk["group"] == resource.group
                            && gvk["version"] == resource.version
                            && gvk["kind"] == resource.kind
                    })
                })
        })
        .ok_or_else(|| {
            err(
                ErrorKind::NotFound,
                "No schema is published for this selected kind and version.",
            )
        })?;
    fn references(value: &mut Value, pending: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(reference)) = map.get_mut("$ref")
                    && let Some(name) = reference.strip_prefix("#/components/schemas/")
                {
                    pending.insert(name.to_string());
                    *reference = format!("#/supportingSchemas/{name}");
                }
                for child in map.values_mut() {
                    references(child, pending);
                }
            }
            Value::Array(values) => {
                for child in values {
                    references(child, pending);
                }
            }
            _ => {}
        }
    }
    let mut root = root.clone();
    let mut pending = BTreeSet::new();
    let mut supporting = serde_json::Map::new();
    references(&mut root, &mut pending);
    while let Some(name) = pending.pop_first() {
        if supporting.contains_key(&name) {
            continue;
        }
        if supporting.len() >= 128 {
            return Err(err(
                ErrorKind::Capacity,
                "Selected schema exceeds 128 referenced definitions.",
            ));
        }
        let mut schema = schemas.get(&name).cloned().ok_or_else(|| {
            err(
                ErrorKind::NotFound,
                "A selected schema reference is unavailable.",
            )
        })?;
        references(&mut schema, &mut pending);
        supporting.insert(name, schema);
    }
    Ok(
        serde_json::json!({"schema":root,"selectedKind":resource.kind,"selectedVersion":resource.api_version(),"supportingSchemas":supporting}),
    )
}

#[cfg(test)]
mod selected_schema_tests {
    use super::*;
    #[test]
    fn starts_with_selected_kind_and_keeps_only_reachable_definitions() {
        let resource = ResourceType {
            kind: "Event".into(),
            version: "v1".into(),
            ..Default::default()
        };
        let result = select_schema(serde_json::json!({"components":{"schemas":{
            "Authentication":{"description":"Unrelated authentication"},
            "Event":{"description":"Selected event", "x-kubernetes-group-version-kind":[{"group":"","version":"v1","kind":"Event"}],"properties":{"metadata":{"$ref":"#/components/schemas/Metadata"}}},
            "Metadata":{"type":"object","properties":{"recursive":{"$ref":"#/components/schemas/Metadata"}}}
        }}}), &resource).unwrap();
        assert_eq!(result["schema"]["description"], "Selected event");
        assert_eq!(
            result["schema"]["properties"]["metadata"]["$ref"],
            "#/supportingSchemas/Metadata"
        );
        assert_eq!(result["supportingSchemas"].as_object().unwrap().len(), 1);
        assert!(!result.to_string().contains("Unrelated authentication"));
    }
}

impl Connection {
    pub(crate) async fn json_get(&self, path: &str) -> Result<Value, Error> {
        self.json_get_accepting(path, None).await
    }
    pub(crate) async fn json_get_accepting(
        &self,
        path: &str,
        accept: Option<&str>,
    ) -> Result<Value, Error> {
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let mut request = http::Request::get(path);
        if let Some(accept) = accept {
            request = request.header(http::header::ACCEPT, accept);
        }
        let request = request
            .body(Vec::new())
            .map_err(|_| err(ErrorKind::Validation, "Invalid API route."))?;
        bounded_request(self.client.request(request))
            .await
            .map_err(|e| operation_error(e, "get", path))
    }
    /// Re-running replaces discovery; disappeared kinds/versions are not retained.
    pub async fn discover_resources(&self, generation: u64) -> DiscoverySnapshot {
        let mut snapshot = DiscoverySnapshot {
            stamp: self.stamp(generation),
            resources: Vec::new(),
            preferred_versions: BTreeMap::new(),
            failures: Vec::new(),
        };
        let mut routes = Vec::new();
        // Aggregated discovery answers each root in one document; servers
        // without it return the legacy index and each group version is read.
        let mut aggregated: Vec<(String, Value)> = Vec::new();
        for root in ["/api", "/apis"] {
            match self
                .json_get_accepting(root, Some(AGGREGATED_DISCOVERY))
                .await
            {
                Ok(value) if value["kind"] == "APIGroupDiscoveryList" => {
                    aggregated_lists(&value, &mut snapshot, &mut aggregated);
                }
                Ok(value) if root == "/api" => {
                    for version in value["versions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if segment(version) {
                            routes.push(format!("/api/{version}"));
                        }
                    }
                    snapshot
                        .preferred_versions
                        .insert(String::new(), "v1".into());
                }
                Ok(value) => {
                    let groups = value["groups"].as_array();
                    if groups.is_some_and(|groups| groups.len() > 512) {
                        snapshot.failures.push(DiscoveryFailure {
                            route: "/apis".into(),
                            error: err(ErrorKind::Capacity, "Discovery exceeds512 API groups."),
                        });
                    }
                    for group in groups.into_iter().flatten().take(512) {
                        if let (Some(name), Some(preferred)) = (
                            group["name"].as_str(),
                            group["preferredVersion"]["version"].as_str(),
                        ) && segment(name)
                            && segment(preferred)
                        {
                            snapshot
                                .preferred_versions
                                .insert(name.into(), preferred.into());
                        }
                        for version in group["versions"].as_array().into_iter().flatten() {
                            if let Some(gv) = version["groupVersion"].as_str() {
                                let parts: Vec<_> = gv.split('/').collect();
                                if parts.len() == 2 && parts.iter().all(|p| segment(p)) {
                                    routes.push(format!("/apis/{gv}"));
                                }
                            }
                        }
                    }
                }
                Err(error) => snapshot.failures.push(DiscoveryFailure {
                    route: root.into(),
                    error,
                }),
            }
        }
        routes.sort();
        routes.dedup();
        // One bound across aggregated and legacy group versions.
        if aggregated.len() + routes.len() > 512 {
            routes.truncate(512_usize.saturating_sub(aggregated.len()));
            snapshot.failures.push(DiscoveryFailure {
                route: "/apis".into(),
                error: err(
                    ErrorKind::Capacity,
                    "API discovery exceeds 512 group versions.",
                ),
            });
        }
        if routes.len() > 512 {
            snapshot.failures.push(DiscoveryFailure {
                route: "/apis".into(),
                error: err(
                    ErrorKind::Capacity,
                    "API discovery exceeds 512 group versions.",
                ),
            });
            routes.truncate(512);
        }
        let mut retained_bytes = 0_usize;
        let fetched = stream::iter(routes.into_iter().map(|route| async move {
            let result = self.json_get(&route).await;
            (route, result)
        }))
        .buffer_unordered(4);
        let mut results = stream::iter(
            aggregated
                .into_iter()
                .map(|(route, value)| (route, Ok(value))),
        )
        .chain(fetched);
        while let Some((route, result)) = results.next().await {
            match result.and_then(parse_discovery) {
                Ok(resources) => {
                    let remaining = 8192_usize.saturating_sub(snapshot.resources.len());
                    if resources.len() > remaining {
                        snapshot.failures.push(DiscoveryFailure {
                            route: route.clone(),
                            error: err(
                                ErrorKind::Capacity,
                                "Discovery exceeds 8192 resource versions.",
                            ),
                        });
                    }
                    for resource in resources.into_iter().take(remaining) {
                        let size = encoded_size(&resource).unwrap_or(MAX_CACHE_BYTES + 1);
                        if retained_bytes.saturating_add(size) > MAX_CACHE_BYTES {
                            snapshot.failures.push(DiscoveryFailure {
                                route: route.clone(),
                                error: err(
                                    ErrorKind::Capacity,
                                    "Discovery exceeds32MiB of retained descriptors.",
                                ),
                            });
                            break;
                        }
                        retained_bytes += size;
                        snapshot.resources.push(resource);
                    }
                }
                Err(error) => snapshot.failures.push(DiscoveryFailure { route, error }),
            }
        }
        snapshot.resources.sort();
        if snapshot.resources.len() > 8192 {
            snapshot.resources.truncate(8192);
            snapshot.failures.push(DiscoveryFailure {
                route: "/apis".into(),
                error: err(
                    ErrorKind::Capacity,
                    "Discovery exceeds 8192 resource versions.",
                ),
            });
        }
        snapshot
    }
    /// Server schemas are obtained on demand, never fetched on every render.
    pub async fn resource_schema(&self, resource: &ResourceType) -> Result<Value, Error> {
        resource.validate_scope(None)?;
        let index = self.json_get("/openapi/v3").await?;
        let key = if resource.group.is_empty() {
            format!("api/{}", resource.version)
        } else {
            format!("apis/{}/{}", resource.group, resource.version)
        };
        let url = index["paths"][&key]["serverRelativeURL"]
            .as_str()
            .ok_or_else(|| {
                err(
                    ErrorKind::NotFound,
                    "This API version has no published OpenAPI schema.",
                )
            })?;
        if !url.starts_with("/openapi/v3/")
            || url.contains("://")
            || url.contains("..")
            || url.len() > 4096
        {
            return Err(err(
                ErrorKind::Validation,
                "Invalid server OpenAPI reference.",
            ));
        }
        self.json_get(url).await
    }
    /// Inspector help starts at the selected GVK. The full version document
    /// remains available to existing schema/discovery consumers.
    pub async fn resource_kind_schema(&self, resource: &ResourceType) -> Result<Value, Error> {
        select_schema(self.resource_schema(resource).await?, resource)
    }
    pub(crate) async fn resource_get_raw(&self, target: &ResourceTarget) -> Result<Value, Error> {
        target.validate(self)?;
        let api = target.resource.api(self, target.namespace.as_deref())?;
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let object = bounded_request(api.get(&encoded_name(&target.name)))
            .await
            .map_err(|e| operation_error(e, "get", api.resource_url()))?;
        let value = serde_json::to_value(object)
            .map_err(|_| err(ErrorKind::Capacity, "Resource serialization failed."))?;
        target.check_object(&value)?;
        Ok(value)
    }
    /// Inspect a volatile read-only API object without inventing a persistent UID.
    /// No returned object can become a mutation/session ResourceTarget.
    pub async fn inspect_volatile(
        &self,
        resource: &ResourceType,
        namespace: Option<&str>,
        name: &str,
        generation: u64,
    ) -> Result<(Stamp, Value), Error> {
        if !resource.volatile() || !valid_resource_name(name) {
            return Err(err(
                ErrorKind::Validation,
                "Persistent resources require a selected server UID.",
            ));
        }
        let api = resource.api(self, namespace)?;
        let object = self
            .json_get(&format!("{}/{}", api.resource_url(), encoded_name(name)))
            .await?;
        let object = normalize(object, resource, namespace)?;
        Ok((self.stamp(generation), redact_detail(object)))
    }
    pub async fn resource_get(&self, target: &ResourceTarget) -> Result<Value, Error> {
        self.resource_values(target, ValueAccess::MetadataOnly)
            .await
    }
    /// Payload-free key inventory and a masked document from the same UID-checked
    /// GET. No Secret value is retained in the result or a shared watch snapshot.
    pub async fn resource_inspection(
        &self,
        target: &ResourceTarget,
    ) -> Result<(Value, Vec<DataKey>), Error> {
        let object = self.resource_get_raw(target).await?;
        let keys = data_key_inventory(&object);
        Ok((redact_detail(object), keys))
    }
    pub async fn resource_values(
        &self,
        target: &ResourceTarget,
        access: ValueAccess,
    ) -> Result<Value, Error> {
        let object = self.resource_get_raw(target).await?;
        Ok(if access == ValueAccess::ExplicitValues {
            object
        } else {
            redact_detail(object)
        })
    }
    /// Resolve only our own Kubernetes identity. SelfSubjectReview is a
    /// non-persisting API review. Older servers or restricted users may deny it.
    pub async fn current_user(&self) -> Result<String, Error> {
        use k8s_openapi::api::authentication::v1::SelfSubjectReview;
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let api = Api::<SelfSubjectReview>::all(self.client.clone());
        let response =
            bounded_request(api.create(&Default::default(), &SelfSubjectReview::default()))
                .await
                .map_err(|e| operation_error(e, "create", "selfsubjectreviews"))?;
        response
            .status
            .and_then(|s| s.user_info)
            .and_then(|u| u.username)
            .filter(|name| {
                !name.is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
            })
            .ok_or_else(|| {
                err(
                    ErrorKind::Authentication,
                    "The API server did not supply a username.",
                )
            })
    }

    /// The API server's `gitVersion` (as "v1.30.1-aliyun.1"), bounded.
    pub async fn server_version(&self) -> Result<String, Error> {
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let info = bounded_request(self.client.apiserver_version())
            .await
            .map_err(|e| operation_error(e, "get", "/version"))?;
        Ok(info.git_version.chars().take(128).collect())
    }
    /// The size of a collection from one `limit=1` LIST: its item plus
    /// `metadata.remainingItemCount`. `None` when the server continues the list
    /// without saying how many remain. A background clone counts on the
    /// background lane.
    pub async fn resource_count(
        &self,
        resource: &ResourceType,
        namespace: Option<&str>,
    ) -> Result<Option<u64>, Error> {
        #[derive(Deserialize)]
        struct CountList {
            #[serde(default)]
            items: Option<Vec<serde::de::IgnoredAny>>,
            #[serde(default)]
            metadata: CountMetadata,
        }
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CountMetadata {
            #[serde(rename = "continue")]
            continue_: Option<String>,
            remaining_item_count: Option<i64>,
        }
        let api = resource.api(self, namespace)?;
        let mut request = kube::core::Request::new(api.resource_url())
            .list(&ListParams::default().limit(1))
            .map_err(|_| err(ErrorKind::Validation, "Invalid API route."))?;
        // Only the number of items and list metadata matter. Aggregated APIs
        // that serve full objects can return ordinary JSON in the same request.
        request.headers_mut().insert(
            http::header::ACCEPT,
            http::HeaderValue::from_static(
                "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1,application/json;q=0.9",
            ),
        );
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let body = bounded_request(async {
            let reader = self.client.request_stream(request).await?;
            let mut body = Vec::new();
            reader
                .take(MAX_COUNT_BYTES as u64 + 1)
                .read_to_end(&mut body)
                .await
                .map_err(kube::Error::ReadEvents)?;
            Ok(body)
        })
        .await
        .map_err(|e| operation_error(e, "list", api.resource_url()))?;
        if body.len() > MAX_COUNT_BYTES {
            return Err(err(
                ErrorKind::Capacity,
                "The count response exceeds its size limit.",
            ));
        }
        let list: CountList = serde_json::from_slice(&body).map_err(|_| {
            err(
                ErrorKind::Validation,
                "The API server returned an invalid list.",
            )
        })?;
        let items = list.items.map_or(0, |items| items.len()) as u64;
        if list.metadata.continue_.as_deref().is_none_or(str::is_empty) {
            return Ok(Some(items));
        }
        Ok(list
            .metadata
            .remaining_item_count
            .and_then(|remaining| u64::try_from(remaining).ok())
            .map(|remaining| items.saturating_add(remaining)))
    }
    pub async fn resource_list(
        &self,
        resource: &ResourceType,
        namespace: Option<&str>,
        query: &ResourceQuery,
        generation: u64,
    ) -> Result<ResourceList, Error> {
        let (mut objects, resource_version) = self.dynamic_list(resource, namespace, query).await?;
        filter_sort(&mut objects, query);
        Ok(ResourceList {
            stamp: self.stamp(generation),
            objects,
            resource_version,
        })
    }
    async fn dynamic_list(
        &self,
        resource: &ResourceType,
        namespace: Option<&str>,
        query: &ResourceQuery,
    ) -> Result<(Vec<Value>, String), Error> {
        query.validate()?;
        let api = resource.api(self, namespace)?;
        let mut objects = Vec::new();
        let mut bytes = 0;
        let mut token = String::new();
        let mut pagination = Pagination::default();
        let mut version = String::new();
        loop {
            let page = {
                let _permit = self
                    .requests
                    .acquire()
                    .await
                    .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
                bounded_request(api.list(&query.list_params(&token)))
                    .await
                    .map_err(|e| operation_error(e, "list", api.resource_url()))?
            };
            if !resource.volatile() || page.metadata.resource_version.is_some() {
                pagination.check_version(page.metadata.resource_version.as_deref())?;
            }
            if version.is_empty() {
                version = page.metadata.resource_version.unwrap_or_default();
            }
            for object in page.items {
                let object = redact_listed(normalize(
                    serde_json::to_value(object)
                        .map_err(|_| err(ErrorKind::Capacity, "Resource serialization failed."))?,
                    resource,
                    namespace,
                )?);
                bytes += encoded_size(&object)?;
                if objects.len() >= MAX_OBJECTS || bytes > MAX_CACHE_BYTES {
                    return Err(err(
                        ErrorKind::Capacity,
                        "Complete resource list exceeds 10000 objects or 32 MiB. Narrow the namespace or selectors.",
                    ));
                }
                if !resource.volatile()
                    && object
                        .pointer("/metadata/uid")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty)
                {
                    return Err(err(ErrorKind::Validation, "A listed resource has no UID."));
                }
                objects.push(object);
            }
            token = pagination.next(page.metadata.continue_)?;
            if token.is_empty() {
                break;
            }
        }
        Ok((objects, version))
    }
    /// Generic UID-filtered events, including cluster-scoped objects.
    #[cfg(test)]
    pub(crate) async fn resource_events(
        &self,
        target: &ResourceTarget,
    ) -> Result<ResourceList, Error> {
        self.resource_get(target).await?;
        let resource = ResourceType {
            version: "v1".into(),
            plural: "events".into(),
            kind: "Event".into(),
            namespaced: true,
            ..Default::default()
        };
        let query = ResourceQuery {
            fields: format!("involvedObject.uid={}", target.uid),
            ..Default::default()
        };
        let mut result = self
            .resource_list(
                &resource,
                target.namespace.as_deref(),
                &query,
                target.stamp.generation,
            )
            .await?;
        result.objects.retain(|o| {
            o.pointer("/involvedObject/uid").and_then(Value::as_str) == Some(&target.uid)
        });
        Ok(result)
    }
}
const AGGREGATED_DISCOVERY: &str = "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList,application/json;g=apidiscovery.k8s.io;v=v2beta1;as=APIGroupDiscoveryList,application/json";

/// Turns an aggregated discovery document into one legacy resource list per
/// group version, so both paths share `parse_discovery`'s bounds and checks.
/// The first version a group lists is its preferred one. A stale version (an
/// unavailable aggregated API) is a failure, as its legacy read would be.
fn aggregated_lists(
    value: &Value,
    snapshot: &mut DiscoverySnapshot,
    lists: &mut Vec<(String, Value)>,
) {
    let groups = value["items"].as_array();
    if groups.is_some_and(|groups| groups.len() > 512) {
        snapshot.failures.push(DiscoveryFailure {
            route: "/apis".into(),
            error: err(ErrorKind::Capacity, "Discovery exceeds512 API groups."),
        });
    }
    for group in groups.into_iter().flatten().take(512) {
        let name = group["metadata"]["name"].as_str().unwrap_or_default();
        if !name.is_empty() && !segment(name) {
            continue;
        }
        let versions = group["versions"].as_array();
        if let Some(preferred) = versions
            .and_then(|v| v.first())
            .and_then(|v| v["version"].as_str())
            .filter(|v| segment(v))
        {
            snapshot
                .preferred_versions
                .insert(name.into(), preferred.into());
        }
        for version in versions.into_iter().flatten().take(64) {
            let Some(number) = version["version"].as_str().filter(|v| segment(v)) else {
                continue;
            };
            let (route, group_version) = if name.is_empty() {
                (format!("/api/{number}"), number.to_owned())
            } else {
                (format!("/apis/{name}/{number}"), format!("{name}/{number}"))
            };
            if lists.len() >= 512 {
                snapshot.failures.push(DiscoveryFailure {
                    route: "/apis".into(),
                    error: err(
                        ErrorKind::Capacity,
                        "API discovery exceeds 512 group versions.",
                    ),
                });
                return;
            }
            if version["freshness"] == "Stale" {
                snapshot.failures.push(DiscoveryFailure {
                    route,
                    error: err(
                        ErrorKind::Offline,
                        "This API group version's discovery is stale.",
                    ),
                });
                continue;
            }
            let mut resources = Vec::new();
            for resource in version["resources"]
                .as_array()
                .into_iter()
                .flatten()
                .take(8193)
            {
                // Legacy lists always name a kind; one without stays out.
                let (Some(plural), Some(_)) = (
                    resource["resource"].as_str(),
                    resource["responseKind"]["kind"]
                        .as_str()
                        .filter(|k| !k.is_empty()),
                ) else {
                    continue;
                };
                let namespaced = resource["scope"] == "Namespaced";
                resources.push(serde_json::json!({
                    "name": plural,
                    "kind": resource["responseKind"]["kind"],
                    "namespaced": namespaced,
                    "verbs": resource["verbs"],
                }));
                for sub in resource["subresources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(65)
                {
                    if let Some(subresource) = sub["subresource"].as_str() {
                        resources.push(serde_json::json!({
                            "name": format!("{plural}/{subresource}"),
                            "kind": sub["responseKind"]["kind"],
                            "namespaced": namespaced,
                            "verbs": sub["verbs"],
                        }));
                    }
                }
            }
            lists.push((
                route,
                serde_json::json!({"groupVersion": group_version, "resources": resources}),
            ));
        }
    }
}
fn parse_discovery(value: Value) -> Result<Vec<ResourceType>, Error> {
    let gv = value["groupVersion"]
        .as_str()
        .ok_or_else(|| err(ErrorKind::Validation, "Discovery omitted groupVersion."))?;
    let (group, version) = gv.split_once('/').unwrap_or(("", gv));
    let entries = value["resources"].as_array().ok_or_else(|| {
        err(
            ErrorKind::Validation,
            "Discovery omitted its resource list.",
        )
    })?;
    if entries.len() > 8192 {
        return Err(err(
            ErrorKind::Capacity,
            "A discovery group exceeds 8192 resources.",
        ));
    }
    let verbs = |entry: &Value| -> Result<BTreeSet<String>, Error> {
        let values = entry["verbs"].as_array().ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "Discovery verbs must be a bounded list.",
            )
        })?;
        if values.len() > 32
            || values.iter().any(|value| {
                value.as_str().is_none_or(|verb| {
                    verb.is_empty()
                        || verb.len() > 64
                        || !verb.bytes().all(|c| c.is_ascii_alphabetic() || c == b'*')
                })
            })
        {
            return Err(err(
                ErrorKind::Capacity,
                "Discovery verbs exceed their safety bounds.",
            ));
        }
        Ok(values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect())
    };
    let mut subresources: BTreeMap<&str, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    for entry in entries {
        if let Some((parent, name)) = entry["name"].as_str().and_then(|s| s.split_once('/'))
            && segment(name)
        {
            let subs = subresources.entry(parent).or_default();
            if subs.len() >= 64 {
                return Err(err(
                    ErrorKind::Capacity,
                    "A resource has more than64 subresources.",
                ));
            }
            subs.insert(name.into(), verbs(entry)?);
        }
    }
    let mut resources = Vec::new();
    for entry in entries {
        let Some(plural) = entry["name"].as_str().filter(|s| !s.contains('/')) else {
            continue;
        };
        let mut resource = ResourceType {
            group: group.into(),
            version: version.into(),
            plural: plural.into(),
            kind: entry["kind"].as_str().unwrap_or("").into(),
            namespaced: entry["namespaced"].as_bool().unwrap_or(false),
            verbs: verbs(entry)?,
            ..Default::default()
        };
        resource.validate_scope(None)?;
        resource.subresources = subresources.remove(plural).unwrap_or_default();
        resources.push(resource);
    }
    Ok(resources)
}
pub(crate) fn filter_sort(objects: &mut Vec<Value>, query: &ResourceQuery) {
    if !query.search.is_empty() {
        let search = query.search.to_lowercase();
        objects.retain(|o| {
            o.pointer("/metadata/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase()
                .contains(&search)
                || o.pointer("/metadata/namespace")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&search)
                || o.pointer("/metadata/labels")
                    .is_some_and(|v| v.to_string().to_lowercase().contains(&search))
        });
    }
    if crate::columns::sorts_computed(&query.sort) {
        // Each object's key is computed once, not once per comparison.
        let mut keyed: Vec<_> = std::mem::take(objects)
            .into_iter()
            .map(|o| (crate::columns::sort_key(&o, &query.sort), o))
            .collect();
        keyed.sort_by(|(ka, a), (kb, b)| {
            crate::columns::compare(ka, kb, query.descending).then_with(|| {
                let order = a["metadata"]["name"]
                    .as_str()
                    .cmp(&b["metadata"]["name"].as_str())
                    .then_with(|| {
                        a["metadata"]["uid"]
                            .as_str()
                            .cmp(&b["metadata"]["uid"].as_str())
                    });
                if query.descending {
                    order.reverse()
                } else {
                    order
                }
            })
        });
        *objects = keyed.into_iter().map(|(_, o)| o).collect();
        return;
    }
    objects.sort_by(|a, b| compare_objects(a, b, query));
}
/// The list order a query asks for: its sort pointer (name by default), numbers
/// by value, then UID, reversed when descending.
pub(crate) fn compare_objects(a: &Value, b: &Value, query: &ResourceQuery) -> std::cmp::Ordering {
    let pointer = if query.sort.is_empty() {
        "/metadata/name"
    } else {
        &query.sort
    };
    let av = a.pointer(pointer).unwrap_or(&Value::Null);
    let bv = b.pointer(pointer).unwrap_or(&Value::Null);
    let order = match (av.as_f64(), bv.as_f64()) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        _ => av.to_string().cmp(&bv.to_string()),
    };
    let order = order.then_with(|| {
        a["metadata"]["uid"]
            .as_str()
            .cmp(&b["metadata"]["uid"].as_str())
    });
    if query.descending {
        order.reverse()
    } else {
        order
    }
}
#[derive(Clone, Debug)]
pub enum ResourceState {
    Loading,
    Ready,
    Stale(Error),
    Degraded(Error),
    Failed(Error),
}
#[derive(Clone, Debug)]
pub struct ResourceSnapshot {
    pub stamp: Stamp,
    pub state: ResourceState,
    pub revision: u64,
    pub objects: Arc<Vec<Value>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SubscriptionKey {
    resource: ResourceType,
    namespaces: Vec<String>,
    query: ResourceQuery,
    generation: u64,
}
struct Lease {
    refresh: Arc<tokio::sync::Notify>,
    task: JoinHandle<()>,
    retained: Arc<Retained>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.task.abort();
        self.retained.release();
    }
}
#[derive(Clone)]
pub struct ResourceSubscription {
    pub receiver: watch::Receiver<ResourceSnapshot>,
    lease: Arc<Lease>,
}
impl ResourceSubscription {
    /// Re-list the same scope after a reviewed write, including during watch backoff.
    pub fn refresh(&self) {
        self.lease.refresh.notify_one();
    }
}
type SharedSubscriptions =
    Arc<Mutex<HashMap<SubscriptionKey, (Weak<Lease>, watch::Receiver<ResourceSnapshot>)>>>;
type DynamicWatch = BoxStream<'static, Option<Result<WatchEvent<DynamicObject>, kube::Error>>>;
#[derive(Clone)]
pub struct ResourceEngine {
    connection: Connection,
    subscriptions: SharedSubscriptions,
}
impl ResourceEngine {
    pub fn new(connection: Connection) -> Self {
        Self {
            connection,
            subscriptions: Arc::new(Mutex::new(HashMap::new())),
        }
    }
    pub fn connection(&self) -> &Connection {
        &self.connection
    }
    pub fn subscribe(
        &self,
        resource: ResourceType,
        mut namespaces: Vec<String>,
        query: ResourceQuery,
        generation: u64,
    ) -> Result<ResourceSubscription, Error> {
        namespaces.sort();
        namespaces.dedup();
        query.validate()?;
        resource.validate_scope(None)?;
        if namespaces.len() > 32
            || namespaces.iter().any(|ns| !valid_namespace(ns))
            || (!resource.namespaced && !namespaces.is_empty())
        {
            return Err(err(
                ErrorKind::Validation,
                "Invalid or oversized namespace selection.",
            ));
        }
        let key = SubscriptionKey {
            resource,
            namespaces,
            query,
            generation,
        };
        let mut map = self
            .subscriptions
            .lock()
            .map_err(|_| err(ErrorKind::Cancelled, "Resource engine closed."))?;
        map.retain(|_, (weak, _)| weak.strong_count() > 0);
        if let Some((lease, receiver)) = map
            .get(&key)
            .and_then(|(weak, receiver)| weak.upgrade().map(|lease| (lease, receiver.clone())))
        {
            return Ok(ResourceSubscription { receiver, lease });
        }
        if map.len() >= 16 {
            return Err(err(
                ErrorKind::Capacity,
                "At most sixteen distinct generic resource scopes may be retained.",
            ));
        }
        let permit = self
            .connection
            .subscriptions
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                err(
                    ErrorKind::Capacity,
                    "At most sixteen active resource subscriptions may run per connection.",
                )
            })?;
        let stamp = self.connection.stamp(generation);
        let (tx, receiver) = watch::channel(ResourceSnapshot {
            stamp,
            state: ResourceState::Loading,
            revision: 0,
            objects: Arc::new(Vec::new()),
        });
        let connection = self.connection.clone();
        let worker_key = key.clone();
        let retained = Retained::new(&connection);
        let revision = Revision::new(retained.clone());
        let refresh = Arc::new(tokio::sync::Notify::new());
        let task = tokio::spawn(dynamic_worker(
            connection,
            worker_key,
            tx,
            revision,
            refresh.clone(),
        ));
        let lease = Arc::new(Lease {
            refresh,
            task,
            retained,
            _permit: permit,
        });
        map.insert(key, (Arc::downgrade(&lease), receiver.clone()));
        Ok(ResourceSubscription { receiver, lease })
    }
}
async fn dynamic_worker(
    connection: Connection,
    key: SubscriptionKey,
    tx: watch::Sender<ResourceSnapshot>,
    mut revision: Revision,
    refresh: Arc<tokio::sync::Notify>,
) {
    let mut last = Arc::new(Vec::new());
    let mut denied = None;
    let mut attempt = 0_u32;
    loop {
        let result = tokio::select! {
            result = dynamic_cycle(&connection, &key, &tx, &mut last, &mut revision, &mut denied) => result,
            _ = refresh.notified() => { attempt = 0; continue; }
        };
        if tx.is_closed() {
            return;
        }
        let error = match result {
            Ok(()) => {
                attempt = 0;
                let delay = if key.resource.supports("watch") {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(15)
                };
                tokio::select! {
                    _ = tx.closed() => return,
                    _ = refresh.notified() => {}
                    _ = tokio::time::sleep(delay) => {}
                }
                continue;
            }
            Err(error) => error,
        };
        if matches!(error.kind, ErrorKind::Forbidden) && denied.is_none() {
            // A list denial is not mistaken for a watch denial.
            publish_dynamic(
                &tx,
                &mut revision,
                ResourceState::Failed(error),
                last.clone(),
            );
            return;
        }
        if matches!(
            error.kind,
            ErrorKind::Capacity | ErrorKind::Validation | ErrorKind::Authentication
        ) {
            publish_dynamic(&tx, &mut revision, ResourceState::Failed(error), last);
            return;
        }
        let delay = if denied.is_some() {
            Duration::from_secs(15)
        } else {
            Duration::from_millis(250 * (1_u64 << attempt.min(6)))
                .max(error.retry_after.unwrap_or_default())
        };
        publish_dynamic(
            &tx,
            &mut revision,
            if denied.is_some() {
                ResourceState::Degraded(error)
            } else {
                ResourceState::Stale(error)
            },
            last.clone(),
        );
        attempt = attempt.saturating_add(1);
        tokio::select! {
            _ = tx.closed() => return,
            _ = refresh.notified() => { attempt = 0; }
            _ = tokio::time::sleep(delay) => {}
        }
    }
}
fn publish_dynamic(
    tx: &watch::Sender<ResourceSnapshot>,
    revision: &mut Revision,
    state: ResourceState,
    objects: Arc<Vec<Value>>,
) {
    let revision = revision.next(objects.len());
    let stamp = tx.borrow().stamp.clone();
    tx.send_replace(ResourceSnapshot {
        stamp,
        state,
        revision,
        objects,
    });
}
async fn dynamic_cycle(
    connection: &Connection,
    key: &SubscriptionKey,
    tx: &watch::Sender<ResourceSnapshot>,
    last: &mut Arc<Vec<Value>>,
    revision: &mut Revision,
    denied: &mut Option<Error>,
) -> Result<(), Error> {
    let scopes: Vec<Option<&str>> = if key.namespaces.is_empty() {
        vec![None]
    } else {
        key.namespaces.iter().map(|ns| Some(ns.as_str())).collect()
    };
    let mut objects = Vec::new();
    let mut versions = Vec::new();
    // Shares the connection's list slots with the legacy subscriptions.
    let slot = connection.budget.list_slot().await?;
    for namespace in &scopes {
        let (mut values, version) = connection
            .dynamic_list(&key.resource, *namespace, &key.query)
            .await?;
        objects.append(&mut values);
        versions.push(version);
        if objects.len() > MAX_OBJECTS || encoded_size(&objects)? > MAX_CACHE_BYTES {
            return Err(err(
                ErrorKind::Capacity,
                "Combined namespace snapshot exceeds resource cache limits.",
            ));
        }
    }
    let mut cache: BTreeMap<(String, String), Value> = objects
        .into_iter()
        .map(|v| {
            (
                (
                    v["metadata"]["namespace"].as_str().unwrap_or("").into(),
                    v["metadata"]["name"].as_str().unwrap_or("").into(),
                ),
                v,
            )
        })
        .collect();
    *last = dynamic_snapshot(&cache, &key.query);
    drop(slot);
    if let Some(error) = denied {
        publish_dynamic(
            tx,
            revision,
            ResourceState::Degraded(error.clone()),
            last.clone(),
        );
        return Err(error.clone());
    }
    publish_dynamic(tx, revision, ResourceState::Ready, last.clone());
    if !key.resource.supports("watch") {
        return Ok(());
    }
    let mut streams: Vec<DynamicWatch> = Vec::new();
    let deadline = tokio::time::Instant::now() + WATCH_TIMEOUT;
    for (scope, version) in scopes.iter().zip(&versions) {
        let api = key.resource.api(connection, *scope)?;
        let result =
            tokio::time::timeout_at(deadline, api.watch(&key.query.watch_params(), version))
                .await
                .map_err(|_| err(ErrorKind::Timeout, "Resource watch setup timed out."))?;
        match result {
            Ok(events) => {
                streams.push(events.map(Some).chain(stream::once(async { None })).boxed())
            }
            Err(error) => {
                let error = operation_error(error, "watch", api.resource_url());
                if error.kind == ErrorKind::Forbidden {
                    *denied = Some(error.clone());
                }
                return Err(error);
            }
        }
    }
    let mut events = stream::select_all(streams);
    let mut bytes = encoded_size(&cache.values().collect::<Vec<_>>())?;
    let mut dirty = false;
    let mut publication = tokio::time::interval(Duration::from_millis(100));
    publication.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let event = tokio::select! {
            _=tx.closed()=>return Err(err(ErrorKind::Cancelled,"Subscription released.")),
            _=publication.tick()=>{ if dirty { *last=dynamic_snapshot(&cache,&key.query);publish_dynamic(tx,revision,ResourceState::Ready,last.clone());dirty=false; } continue; },
            _=tokio::time::sleep_until(deadline)=>None,
            event=events.next()=>event,
        };
        let Some(Some(event)) = event else {
            if dirty {
                *last = dynamic_snapshot(&cache, &key.query);
            }
            return Ok(());
        };
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                if dirty {
                    *last = dynamic_snapshot(&cache, &key.query);
                }
                let error = operation_error(error, "watch", &key.resource.plural);
                if error.kind == ErrorKind::Forbidden {
                    *denied = Some(error.clone());
                }
                return Err(error);
            }
        };
        match event {
            WatchEvent::Added(object) | WatchEvent::Modified(object) => {
                let value = match serde_json::to_value(object)
                    .map_err(|_| err(ErrorKind::Validation, "Invalid watched object."))
                    .and_then(|value| normalize(value, &key.resource, None))
                    .and_then(|value| {
                        if !key.namespaces.is_empty()
                            && !key
                                .namespaces
                                .iter()
                                .any(|ns| value["metadata"]["namespace"].as_str() == Some(ns))
                        {
                            return Err(err(
                                ErrorKind::Validation,
                                "Watch returned a namespace outside its selected scope.",
                            ));
                        }
                        Ok(redact_listed(value))
                    }) {
                    Ok(value) => value,
                    Err(error) => {
                        if dirty {
                            *last = dynamic_snapshot(&cache, &key.query);
                        }
                        return Err(error);
                    }
                };
                let object_key = (
                    value["metadata"]["namespace"].as_str().unwrap_or("").into(),
                    value["metadata"]["name"].as_str().unwrap_or("").into(),
                );
                if value["metadata"]["uid"].as_str().is_none_or(str::is_empty) {
                    return Err(err(ErrorKind::Validation, "Watched resource has no UID."));
                }
                let old_size = cache
                    .get(&object_key)
                    .map(encoded_size)
                    .transpose()?
                    .unwrap_or_default();
                let next_bytes = bytes.saturating_sub(old_size) + encoded_size(&value)?;
                if cache.len() + usize::from(!cache.contains_key(&object_key)) > MAX_OBJECTS
                    || next_bytes > MAX_CACHE_BYTES
                {
                    if dirty {
                        *last = dynamic_snapshot(&cache, &key.query);
                    }
                    return Err(err(
                        ErrorKind::Capacity,
                        "Watch resource cache exceeds its safety bound.",
                    ));
                }
                bytes = next_bytes;
                cache.insert(object_key, value);
                dirty = true;
            }
            WatchEvent::Deleted(object) => {
                let value = match serde_json::to_value(object)
                    .map_err(|_| err(ErrorKind::Validation, "Invalid watch deletion."))
                    .and_then(|value| normalize(value, &key.resource, None))
                    .and_then(|value| {
                        if !key.namespaces.is_empty()
                            && !key
                                .namespaces
                                .iter()
                                .any(|ns| value["metadata"]["namespace"].as_str() == Some(ns))
                        {
                            return Err(err(
                                ErrorKind::Validation,
                                "Watch deletion belongs to a namespace outside the selected scope.",
                            ));
                        }
                        Ok(value)
                    }) {
                    Ok(value) => value,
                    Err(error) => {
                        if dirty {
                            *last = dynamic_snapshot(&cache, &key.query);
                        }
                        return Err(error);
                    }
                };
                let object_key = (
                    value["metadata"]["namespace"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned(),
                    value["metadata"]["name"].as_str().unwrap_or("").to_owned(),
                );
                if cache
                    .get(&object_key)
                    .and_then(|v| v["metadata"]["uid"].as_str())
                    == value["metadata"]["uid"].as_str()
                    && let Some(value) = cache.remove(&object_key)
                {
                    bytes = bytes.saturating_sub(encoded_size(&value)?);
                    dirty = true;
                }
            }
            WatchEvent::Bookmark(_) => continue,
            WatchEvent::Error(status) => {
                if dirty {
                    *last = dynamic_snapshot(&cache, &key.query);
                }
                let error = api_error(kube::Error::Api(status));
                if error.kind == ErrorKind::Forbidden {
                    *denied = Some(error.clone());
                }
                return Err(error);
            }
        }
    }
}
fn dynamic_snapshot(
    cache: &BTreeMap<(String, String), Value>,
    query: &ResourceQuery,
) -> Arc<Vec<Value>> {
    let mut objects = cache.values().cloned().collect();
    filter_sort(&mut objects, query);
    Arc::new(objects)
}

#[cfg(test)]
mod aggregated_discovery_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_redaction_keeps_only_short_column_flags() {
        let object = redact(
            serde_json::json!({"apiVersion":"networking.k8s.io/v1","kind":"IngressClass","metadata":{"annotations":{
            "ingressclass.kubernetes.io/is-default-class":"true",
            "kubernetes.io/ingress.class":"x".repeat(300),
            "kubectl.kubernetes.io/last-applied-configuration":"{\"secret\":true}"}}}),
        );
        assert_eq!(
            object["metadata"]["annotations"],
            serde_json::json!({"ingressclass.kubernetes.io/is-default-class":"true"})
        );
        let none = redact(
            serde_json::json!({"metadata":{"annotations":{"kubectl.kubernetes.io/last-applied-configuration":"{}"}}}),
        );
        assert!(none["metadata"].get("annotations").is_none());
    }
    #[test]
    fn sorts_accept_pointers_and_computed_column_keys_only() {
        for (sort, valid) in [
            ("", true),
            ("/spec/type", true),
            ("ports", true),
            ("age", true),
            ("cluster-ip", true),
            ("Not a key", false),
            ("../x", false),
        ] {
            let query = ResourceQuery {
                sort: sort.into(),
                ..Default::default()
            };
            assert_eq!(query.validate().is_ok(), valid, "{sort}");
        }
    }
    #[test]
    fn aggregated_discovery_matches_the_legacy_lists() {
        let aggregated = json!({"kind":"APIGroupDiscoveryList","items":[
            {"metadata":{"name":"apps"},"versions":[
                {"version":"v1","resources":[
                    {"resource":"deployments","responseKind":{"group":"apps","version":"v1","kind":"Deployment"},"scope":"Namespaced",
                     "verbs":["get","list","watch","patch"],"subresources":[
                        {"subresource":"scale","responseKind":{"group":"autoscaling","version":"v1","kind":"Scale"},"verbs":["get","update"]}]}]}]},
            {"metadata":{"name":"metrics.k8s.io"},"versions":[{"version":"v1beta1","freshness":"Stale","resources":[]}]},
            {"metadata":{"name":"sample.io"},"versions":[
                {"version":"v2","resources":[{"resource":"widgets","responseKind":{"kind":"Widget"},"scope":"Cluster","verbs":["list"]},
                    {"resource":"kindless","scope":"Cluster","verbs":["list"]}]},
                {"version":"v1","resources":[{"resource":"widgets","responseKind":{"kind":"Widget"},"scope":"Cluster","verbs":["list"]}]}]}
        ]});
        let mut snapshot = DiscoverySnapshot {
            stamp: Stamp {
                connection: "c".into(),
                epoch: 1,
                generation: 1,
            },
            resources: Vec::new(),
            preferred_versions: BTreeMap::new(),
            failures: Vec::new(),
        };
        let mut lists = Vec::new();
        aggregated_lists(&aggregated, &mut snapshot, &mut lists);
        let routes: Vec<_> = lists.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(
            routes,
            ["/apis/apps/v1", "/apis/sample.io/v2", "/apis/sample.io/v1"]
        );
        assert_eq!(snapshot.preferred_versions["sample.io"], "v2");
        assert_eq!(snapshot.failures.len(), 1, "a stale version is a failure");
        let from_aggregated = parse_discovery(lists[0].1.clone()).unwrap();
        let legacy = parse_discovery(json!({"groupVersion":"apps/v1","resources":[
            {"name":"deployments","kind":"Deployment","namespaced":true,"verbs":["get","list","watch","patch"]},
            {"name":"deployments/scale","kind":"Scale","namespaced":true,"verbs":["get","update"]}]}))
        .unwrap();
        assert_eq!(from_aggregated, legacy);
        assert!(from_aggregated[0].subresources.contains_key("scale"));
        let widgets = parse_discovery(lists[1].1.clone()).unwrap();
        assert!(!widgets[0].namespaced);
        assert_eq!(widgets.len(), 1, "a resource without a kind is left out");
    }
}
