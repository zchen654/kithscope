//! Admission and render binding for the trusted Helm secret driver.
use super::*;
use std::io::Read;

pub(super) fn inspect_request(method: &http::Method, path: &str) -> bool {
    if !matches!(*method, http::Method::GET | http::Method::HEAD)
        || path.replace("%3A", ":").replace("%3a", ":").contains('%')
        || path.contains("//")
    {
        return false;
    }
    let parts: Vec<_> = path.trim_matches('/').split('/').collect();
    if parts
        .iter()
        .any(|p| matches!(*p, "." | ".." | "proxy" | "exec" | "attach" | "portforward"))
    {
        return false;
    }
    match parts.as_slice() {
        ["version" | "api" | "apis"] | ["openapi", ..] => true,
        ["api", _, tail @ ..] | ["apis", _, _, tail @ ..] => matches!(
            tail,
            [] | [_] | [_, _] | ["namespaces", _, _] | ["namespaces", _, _, _]
        ),
        ["apis", _] => true,
        _ => false,
    }
}

pub(super) fn admission_request(
    parts: &http::request::Parts,
    body: &[u8],
) -> Result<http::Request<Vec<u8>>, Error> {
    if !inspect_request(&http::Method::GET, parts.uri.path()) {
        return Err(err(
            ErrorKind::Validation,
            "Helm may only change Kubernetes resources.",
        ));
    }
    let mut query = reqwest::Url::parse("http://localhost").expect("static URL");
    query.set_query(parts.uri.query());
    if query.query_pairs().any(|(key, _)| key == "dryRun") {
        return Err(err(
            ErrorKind::Validation,
            "Ambiguous Helm admission request.",
        ));
    }
    query.query_pairs_mut().append_pair("dryRun", "All");
    let uri = format!("{}?{}", parts.uri.path(), query.query().unwrap());
    let mut payload = body.to_vec();
    if parts.method == http::Method::DELETE {
        // Kubernetes decodes a nonempty DeleteOptions body instead of query options.
        let mut options: Value = if body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(body)
                .map_err(|_| err(ErrorKind::Validation, "Cannot verify Helm delete options."))?
        };
        if !options.is_object() {
            return Err(err(ErrorKind::Validation, "Invalid Helm delete options."));
        }
        options["dryRun"] = json!(["All"]);
        payload = serde_json::to_vec(&options).map_err(|_| conflict())?;
    }
    let mut request = http::Request::builder()
        .method(parts.method.clone())
        .uri(uri)
        .body(payload)
        .map_err(|_| err(ErrorKind::Validation, "Invalid Helm admission request."))?;
    *request.headers_mut() = parts.headers.clone();
    request.headers_mut().insert(
        http::header::ACCEPT,
        http::HeaderValue::from_static("application/json"),
    );
    if parts.method == http::Method::DELETE {
        request.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
    }
    Ok(request)
}

/// Revision Secrets change as Helm records progress. Each successful write
/// supplies the only new UID/version accepted by this invocation.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct StorageIdentity {
    uid: String,
    version: String,
}
impl StorageIdentity {
    pub(super) fn read(meta: &Value) -> Result<Self, Error> {
        let field = |key: &str| {
            meta[key]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .ok_or_else(conflict)
        };
        Ok(Self {
            uid: field("uid")?,
            version: field("resourceVersion")?,
        })
    }

    pub(super) fn delete_options(&self) -> Value {
        json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":self.uid,"resourceVersion":self.version}})
    }

    pub(super) fn pin_update(&self, path: &str, mut secret: Value) -> Result<Value, Error> {
        if secret["kind"] != "Secret"
            || secret["type"] != "helm.sh/release.v1"
            || secret["metadata"]["name"].as_str() != path.rsplit('/').next()
            || secret["metadata"]["uid"] != self.uid
        {
            return Err(conflict());
        }
        secret["metadata"]["uid"] = self.uid.clone().into();
        secret["metadata"]["resourceVersion"] = self.version.clone().into();
        Ok(secret)
    }
}

pub(super) struct ReviewedRelease {
    namespace: String,
    name: String,
    revision: u64,
    pub(super) expects_pending_release: bool,
    pub(super) storage: BTreeMap<String, StorageIdentity>,
    digest: [u8; 32],
    resources: BTreeMap<String, PlannedObject>,
}

fn conflict() -> Error {
    err(
        ErrorKind::Conflict,
        "Helm rendered a different release. Review the chart again before applying.",
    )
}

impl ReviewedRelease {
    pub fn new(namespace: &str, name: &str, revision: u64, release: &Value) -> Result<Self, Error> {
        Ok(Self {
            namespace: namespace.into(),
            name: name.into(),
            revision,
            expects_pending_release: true,
            storage: BTreeMap::new(),
            digest: render_digest(release)?,
            resources: BTreeMap::new(),
        })
    }

    pub fn storage_path(&self) -> String {
        format!("/api/v1/namespaces/{}/secrets", self.namespace)
    }

    pub(super) async fn capture_storage(
        &mut self,
        connection: &Connection,
        before: &Value,
    ) -> Result<(), Error> {
        if before.is_null() {
            return Ok(());
        }
        let collection = self.storage_path();
        let list = connection
            .json_get_accepting(
                &format!(
                    "{collection}?labelSelector=owner%3Dhelm%2Cname%3D{}&limit=257",
                    self.name
                ),
                Some("application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1"),
            )
            .await?;
        let items = list["items"].as_array().ok_or_else(conflict)?;
        if items.len() > 256
            || list["metadata"]["continue"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        {
            return Err(err(
                ErrorKind::Capacity,
                "Helm history exceeds the bounded storage review.",
            ));
        }
        for item in items {
            let meta = &item["metadata"];
            let name = meta["name"].as_str().ok_or_else(conflict)?;
            let path = format!("{collection}/{name}");
            if self.storage_update(&path) && meta["namespace"] == self.namespace {
                self.storage.insert(path, StorageIdentity::read(meta)?);
            }
        }
        let latest = &before["kithscopeStorageIdentity"];
        let path = format!(
            "{collection}/{}",
            latest["name"].as_str().ok_or_else(conflict)?
        );
        let identity = StorageIdentity::read(latest)?;
        if self
            .storage
            .insert(path, identity.clone())
            .is_some_and(|old| old != identity)
        {
            return Err(conflict());
        }
        Ok(())
    }

    /// Helm stores its complete rendered release before hooks and chart resources.
    /// Verify the admitted pending Secret while its creation is still a dry run.
    pub fn verify_storage(&self, secret: &Value) -> Result<(), Error> {
        if secret["kind"] != "Secret"
            || secret["type"] != "helm.sh/release.v1"
            || secret["metadata"]["namespace"] != self.namespace
            || secret["metadata"]["name"]
                != format!("sh.helm.release.v1.{}.v{}", self.name, self.revision)
        {
            return Err(err(
                ErrorKind::Conflict,
                "Pending Helm storage identity differs from the reviewed release.",
            ));
        }
        let base64 = base64::engine::general_purpose::STANDARD;
        let encoded = secret["data"]["release"].as_str().ok_or_else(conflict)?;
        let storage = base64.decode(encoded).map_err(|_| conflict())?;
        let compressed = base64.decode(storage).map_err(|_| conflict())?;
        let mut decoded = Vec::new();
        std::io::Read::take(
            flate2::read::GzDecoder::new(&compressed[..]),
            MAX_HELM_OUTPUT as u64 + 1,
        )
        .read_to_end(&mut decoded)
        .map_err(|_| conflict())?;
        if decoded.len() > MAX_HELM_OUTPUT {
            return Err(err(
                ErrorKind::Capacity,
                "Stored Helm release exceeds the review limit.",
            ));
        }
        let release: Value = serde_json::from_slice(&decoded).map_err(|_| conflict())?;
        if release["name"] != self.name
            || release["namespace"] != self.namespace
            || release["version"] != self.revision
        {
            return Err(err(
                ErrorKind::Conflict,
                "Stored Helm release identity differs from the reviewed release.",
            ));
        }
        if render_digest(&release)? != self.digest {
            return Err(conflict());
        }
        Ok(())
    }
}

fn render_digest(release: &Value) -> Result<[u8; 32], Error> {
    let mut digest = Sha256::new();
    for object in manifest_objects(release)? {
        digest.update(object_digest(&object)?);
    }
    Ok(digest.finalize().into())
}
fn manifest_objects(release: &Value) -> Result<Vec<Value>, Error> {
    let mut manifest = release["manifest"]
        .as_str()
        .ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "Helm dry-run omitted rendered manifest.",
            )
        })?
        .to_string();
    for hook in release["hooks"].as_array().into_iter().flatten() {
        if let Some(body) = hook["manifest"].as_str() {
            manifest.push_str("\n---\n");
            manifest.push_str(body);
        }
    }
    if manifest.len() > MAX_HELM_OUTPUT {
        return Err(err(
            ErrorKind::Capacity,
            "Rendered Helm manifest exceeds its bound.",
        ));
    }
    let docs: Vec<Value> = serde_saphyr::from_multiple(&manifest).map_err(|_| {
        err(
            ErrorKind::Validation,
            "Helm dry-run rendered invalid Kubernetes YAML.",
        )
    })?;
    Ok(docs.into_iter().filter(|doc| !doc.is_null()).collect())
}

pub(super) fn check_lifecycle_hooks(hooks: &Value, event: &str) -> Result<(), Error> {
    for hook in manifest_objects(&json!({"manifest":"","hooks":hooks}))? {
        let events = hook
            .pointer("/metadata/annotations/helm.sh~1hook")
            .and_then(Value::as_str)
            .ok_or_else(conflict)?;
        if events.split(',').map(str::trim).any(|e| {
            e.strip_prefix("pre-") == Some(event) || e.strip_prefix("post-") == Some(event)
        }) {
            return Err(err(
                ErrorKind::Validation,
                "This release has lifecycle hooks whose writes cannot be pinned for review.",
            ));
        }
    }
    Ok(())
}

/// The admission result and the live identity against which the user reviewed it.
struct PlannedObject {
    uid: Option<String>,
    version: Option<String>,
    after: Option<[u8; 32]>,
    automatic_service_ip: bool,
}

fn changes(before: &Value, after: &Value) -> Value {
    if let (Some(old), Some(new)) = (before.as_object(), after.as_object()) {
        let mut result = serde_json::Map::new();
        for (key, value) in new {
            if old.get(key) != Some(value) {
                result.insert(key.clone(), changes(&before[key], value));
            }
        }
        for key in old.keys().filter(|key| !new.contains_key(*key)) {
            result.insert(key.clone(), Value::Null);
        }
        Value::Object(result)
    } else {
        after.clone()
    }
}

// Strip only fields allocated independently for each dry run or written by controllers.
fn comparable(mut object: Value, automatic_service_ip: bool) -> Value {
    if let Some(meta) = object["metadata"].as_object_mut() {
        for key in [
            "creationTimestamp",
            "resourceVersion",
            "uid",
            "generation",
            "managedFields",
        ] {
            meta.remove(key);
        }
    }
    if automatic_service_ip && let Some(spec) = object["spec"].as_object_mut() {
        spec.remove("clusterIP");
        spec.remove("clusterIPs");
    }
    object
}

pub(super) fn same_admission(before: &Value, after: &Value) -> bool {
    comparable(before.clone(), false) == comparable(after.clone(), false)
}

fn object_digest(object: &Value) -> Result<[u8; 32], Error> {
    let mut canonical = object.clone();
    canonical.sort_all_objects();
    Ok(Sha256::digest(serde_json::to_vec(&canonical).map_err(|_| conflict())?).into())
}

fn display_object(mut value: Value, previous: Option<&Value>) -> Result<String, Error> {
    if let Some(annotations) = value
        .pointer_mut("/metadata/annotations")
        .and_then(Value::as_object_mut)
    {
        annotations.remove("kubectl.kubernetes.io/last-applied-configuration");
    }
    if value["apiVersion"] == "v1" && matches!(value["kind"].as_str(), Some("Secret" | "ConfigMap"))
    {
        for field in [
            "/data",
            "/binaryData",
            "/stringData",
            "/metadata/annotations",
        ] {
            if let Some(data) = value.pointer_mut(field).and_then(Value::as_object_mut) {
                for (key, v) in data {
                    let changed = previous
                        .and_then(|p| p.pointer(field)?.get(key))
                        .is_some_and(|old| old != v);
                    *v = if changed {
                        "••• (changed)"
                    } else {
                        "•••"
                    }
                    .into();
                }
            }
        }
    }
    serde_saphyr::to_string(&value).map_err(|_| conflict())
}

pub(super) fn masked_manifest(raw: &str) -> Result<String, Error> {
    fn mask(value: &mut Value, secret_item: bool) -> Option<()> {
        let kind = value.get("kind").and_then(Value::as_str);
        let secret = secret_item || kind == Some("Secret");
        let secret_list = kind == Some("SecretList");
        let generic_list = kind == Some("List");
        let list = generic_list
            || secret_list
            || (kind.is_some_and(|k| k.ends_with("List")) && value["items"].is_array());
        if let Some(annotations) = value.pointer_mut("/metadata/annotations") {
            let fields = annotations.as_object_mut()?;
            fields.remove("kubectl.kubernetes.io/last-applied-configuration");
            if secret {
                for v in fields.values_mut() {
                    *v = "•••••".into();
                }
            }
        }
        if secret {
            for key in ["data", "stringData", "binaryData"] {
                if let Some(data) = value.get_mut(key) {
                    for entry in data.as_object_mut()?.values_mut() {
                        *entry = "•••••".into();
                    }
                }
            }
        } else if list {
            for item in value.get_mut("items")?.as_array_mut()? {
                if !item.is_object() || (generic_list && !item["kind"].is_string()) {
                    return None;
                }
                mask(item, secret_list)?;
            }
        }
        Some(())
    }
    let invalid = || {
        err(
            ErrorKind::Validation,
            "Cannot safely display this Helm manifest.",
        )
    };
    let options = serde_saphyr::options! {budget:serde_saphyr::budget!{max_documents:MAX_OBJECTS,max_depth:64,max_nodes:262144,max_aliases:0,max_anchors:0,max_merge_keys:0},duplicate_keys:serde_saphyr::DuplicateKeyPolicy::Error,merge_keys:serde_saphyr::MergeKeyPolicy::Error};
    let docs: Vec<Value> =
        serde_saphyr::from_multiple_with_options(raw, options).map_err(|_| invalid())?;
    let mut text = String::new();
    for mut doc in docs.into_iter().filter(|v| !v.is_null()) {
        if !doc["kind"].is_string() {
            return Err(invalid());
        }
        mask(&mut doc, false).ok_or_else(invalid)?;
        text.push_str("---\n");
        text.push_str(&serde_saphyr::to_string(&doc).map_err(|_| invalid())?);
        if text.len() > MAX_HELM_OUTPUT {
            return Err(invalid());
        }
    }
    Ok(text)
}

fn safe_segment(s: &str) -> bool {
    crate::dynamic::segment(s) && s != "." && s != ".."
}

type Versions = BTreeMap<String, Value>;
async fn routes(
    connection: &Connection,
    release_ns: &str,
    release: &Value,
    versions: &mut Versions,
) -> Result<BTreeMap<String, Value>, Error> {
    let mut result = BTreeMap::new();
    for mut doc in manifest_objects(release)? {
        let version = doc["apiVersion"].as_str().ok_or_else(conflict)?;
        let kind = doc["kind"].as_str().ok_or_else(conflict)?;
        let name = doc
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .filter(|n| crate::dynamic::valid_resource_name(n))
            .ok_or_else(conflict)?;
        let prefix = match version.split_once('/') {
            Some((g, v)) if safe_segment(g) && safe_segment(v) => {
                format!("/apis/{g}/{v}")
            }
            None if safe_segment(version) => format!("/api/{version}"),
            _ => return Err(conflict()),
        };
        if !versions.contains_key(version) {
            if versions.len() >= 128 {
                return Err(err(
                    ErrorKind::Capacity,
                    "Too many API versions in this release.",
                ));
            }
            let discovery = connection.json_get(&prefix).await?;
            if discovery["groupVersion"] != version {
                return Err(conflict());
            }
            // Keep only the small REST mapping needed for this version.
            let resources = discovery["resources"].as_array().ok_or_else(conflict)?;
            let mut mappings = serde_json::Map::new();
            for r in resources {
                if let (Some(k), Some(p), Some(ns)) = (
                    r["kind"].as_str(),
                    r["name"].as_str(),
                    r["namespaced"].as_bool(),
                ) && safe_segment(p)
                {
                    mappings.insert(k.to_owned(), json!([p, ns]));
                }
            }
            versions.insert(version.to_owned(), Value::Object(mappings));
        }
        let mapping = &versions[version][kind];
        let plural = mapping[0].as_str().ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "The rendered resource kind is absent from API discovery.",
            )
        })?;
        let encoded = crate::dynamic::encoded_name(name);
        let path = if mapping[1].as_bool().ok_or_else(conflict)? {
            let namespace = doc["metadata"]["namespace"]
                .as_str()
                .unwrap_or(release_ns)
                .to_owned();
            if !valid_namespace(&namespace) {
                return Err(conflict());
            }
            doc["metadata"]["namespace"] = namespace.clone().into();
            format!("{prefix}/namespaces/{namespace}/{plural}/{encoded}")
        } else {
            if !doc["metadata"]["namespace"].is_null() {
                return Err(conflict());
            }
            format!("{prefix}/{plural}/{encoded}")
        };
        if !inspect_request(&http::Method::GET, &path) {
            return Err(err(
                ErrorKind::Validation,
                "Helm resource has an unsupported API route.",
            ));
        }
        if result.len() >= MAX_OBJECTS || result.insert(path, doc).is_some() {
            return Err(err(
                ErrorKind::Validation,
                "Too many or duplicate rendered Helm resource identities.",
            ));
        }
    }
    Ok(result)
}

impl ReviewedRelease {
    pub(super) async fn preview_resources(
        &mut self,
        connection: &Connection,
        previous: &Value,
        next: &Value,
    ) -> Result<(String, String), Error> {
        let mut versions = Versions::new();
        let mut old = routes(connection, &self.namespace, previous, &mut versions).await?;
        let mut new = routes(connection, &self.namespace, next, &mut versions).await?;
        let paths: std::collections::BTreeSet<_> = old.keys().chain(new.keys()).cloned().collect();
        let mut before_text = String::new();
        let mut after_text = String::new();
        for path in paths {
            if self.storage_update(&path) {
                return Err(conflict());
            }

            let prior = old.remove(&path);
            let desired = new.remove(&path);
            let live = {
                let _permit = connection
                    .requests
                    .acquire()
                    .await
                    .map_err(|_| conflict())?;
                let req = http::Request::get(&path)
                    .body(Vec::new())
                    .map_err(|_| conflict())?;
                match bounded_request(connection.client.request::<Value>(req)).await {
                    Ok(v) => Some(v),
                    Err(kube::Error::Api(status)) if status.code == 404 => None,
                    Err(e) => return Err(operation_error(e, "inspect", &path)),
                }
            };
            if desired.is_none()
                && (live.is_none()
                    || prior
                        .as_ref()
                        .and_then(|d| d.pointer("/metadata/annotations/helm.sh~1resource-policy"))
                        .and_then(Value::as_str)
                        == Some("keep"))
            {
                continue;
            }
            if let Some(object) = &live {
                let meta = &object["metadata"];
                if meta["annotations"]["meta.helm.sh/release-name"] != self.name
                    || meta["annotations"]["meta.helm.sh/release-namespace"] != self.namespace
                    || meta["labels"]["app.kubernetes.io/managed-by"] != "Helm"
                {
                    return Err(err(
                        ErrorKind::Conflict,
                        &format!(
                            "Cannot verify ownership by Helm release {}/{} for {path}.",
                            self.namespace, self.name
                        ),
                    ));
                }
            }
            let uid = live
                .as_ref()
                .map(|v| {
                    v["metadata"]["uid"]
                        .as_str()
                        .ok_or_else(conflict)
                        .map(str::to_owned)
                })
                .transpose()?;
            let version = live
                .as_ref()
                .map(|v| {
                    v["metadata"]["resourceVersion"]
                        .as_str()
                        .ok_or_else(conflict)
                        .map(str::to_owned)
                })
                .transpose()?;
            let auto_ip = desired.as_ref().is_some_and(|v| {
                v["apiVersion"] == "v1"
                    && v["kind"] == "Service"
                    && v["spec"]["clusterIP"].is_null()
                    && v["spec"]["clusterIPs"].is_null()
            }) && live.is_none();
            let after = if let Some(mut desired) = desired {
                if desired
                    .pointer("/metadata/annotations/helm.sh~1hook")
                    .is_none()
                {
                    desired["metadata"]["labels"]["app.kubernetes.io/managed-by"] = "Helm".into();
                    desired["metadata"]["annotations"]["meta.helm.sh/release-name"] =
                        self.name.clone().into();
                    desired["metadata"]["annotations"]["meta.helm.sh/release-namespace"] =
                        self.namespace.clone().into();
                }
                let admitted = if live.is_none() {
                    connection
                        .operation_request(
                            http::Method::POST,
                            path.rsplit_once('/').ok_or_else(conflict)?.0,
                            "application/json",
                            &desired,
                            true,
                        )
                        .await
                } else {
                    let mut patch = changes(&prior.unwrap_or(Value::Null), &desired);
                    patch["metadata"]["resourceVersion"] = version.clone().into();
                    connection
                        .operation_request(
                            http::Method::PATCH,
                            &path,
                            "application/merge-patch+json",
                            &patch,
                            true,
                        )
                        .await
                }
                .map_err(|e| operation_error(e, "preview", &path))?;
                if admitted["kind"] != desired["kind"]
                    || admitted["metadata"]["name"] != desired["metadata"]["name"]
                {
                    return Err(conflict());
                }
                Some(comparable(admitted, auto_ip))
            } else {
                let options = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":uid,"resourceVersion":version}});
                connection
                    .operation_request(
                        http::Method::DELETE,
                        &path,
                        "application/json",
                        &options,
                        true,
                    )
                    .await
                    .map_err(|e| operation_error(e, "preview deletion", &path))?;
                None
            };
            let before = live.map(|v| comparable(v, false));
            if let Some(v) = &before {
                before_text.push_str("---\n");
                before_text.push_str(&display_object(v.clone(), None)?);
            }
            if let Some(v) = &after {
                after_text.push_str("---\n");
                after_text.push_str(&display_object(v.clone(), before.as_ref())?);
            }
            if before_text.len() + after_text.len() > MAX_HELM_OUTPUT {
                return Err(err(
                    ErrorKind::Capacity,
                    "Helm resource comparison exceeds 8 MiB.",
                ));
            }
            self.resources.insert(
                path,
                PlannedObject {
                    uid,
                    version,
                    after: after.as_ref().map(object_digest).transpose()?,
                    automatic_service_ip: auto_ip,
                },
            );
        }
        Ok((before_text, after_text))
    }

    pub(super) async fn recheck_resources(&self, connection: &Connection) -> Result<(), Error> {
        for (path, planned) in &self.resources {
            match connection.json_get(path).await {
                Ok(live)
                    if planned.uid.as_deref().is_some()
                        && live["metadata"]["uid"].as_str() == planned.uid.as_deref()
                        && live["metadata"]["resourceVersion"].as_str()
                            == planned.version.as_deref() => {}
                Err(error) if planned.uid.is_none() && error.kind == ErrorKind::NotFound => {}
                Err(error) if error.kind != ErrorKind::NotFound => return Err(error),
                _ => {
                    return Err(err(
                        ErrorKind::Conflict,
                        "A reviewed Helm resource changed. Prepare a fresh review.",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn storage_update(&self, path: &str) -> bool {
        let prefix = format!("{}/sh.helm.release.v1.{}.v", self.storage_path(), self.name);
        path.strip_prefix(&prefix)
            .is_some_and(|v| v.parse::<u64>().is_ok_and(|n| n > 0 && n <= self.revision))
    }

    pub(super) fn pin_write(
        &self,
        parts: &http::request::Parts,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, Error> {
        let canonical = parts.uri.path().replace(':', "%3A").replace("%3a", "%3A");
        let path = canonical.as_str();
        // A create is conditional on absence. Admission identifies the named object,
        // including protobuf writes from Helm's typed Secret store.
        if parts.method == http::Method::POST
            && path.starts_with("/api/v1/namespaces/")
            && path.ends_with("/services")
        {
            let body: Value = serde_json::from_slice(bytes).map_err(|_| conflict())?;
            let name = body["metadata"]["name"].as_str().ok_or_else(conflict)?;
            let planned = self
                .resources
                .get(&format!("{path}/{}", crate::dynamic::encoded_name(name)))
                .ok_or_else(conflict)?;
            if planned.automatic_service_ip
                && (!body["spec"]["clusterIP"].is_null() || !body["spec"]["clusterIPs"].is_null())
            {
                return Err(conflict());
            }
        }
        if parts.method == http::Method::POST || self.storage_update(path) {
            return Ok(None);
        }
        let planned = self.resources.get(path).ok_or_else(conflict)?;
        let uid = planned.uid.as_ref().ok_or_else(conflict)?;
        let rv = planned.version.as_ref().ok_or_else(conflict)?;
        let mut body: Value = if bytes.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(bytes).map_err(|_| conflict())?
        };
        match parts.method {
            http::Method::PATCH if body.is_array() => {
                let ops = body.as_array_mut().ok_or_else(conflict)?;
                ops.splice(
                    0..0,
                    [
                        json!({"op":"test","path":"/metadata/uid","value":uid}),
                        json!({"op":"test","path":"/metadata/resourceVersion","value":rv}),
                    ],
                );
            }
            http::Method::PATCH | http::Method::PUT if body.is_object() => {
                if !body["metadata"].is_null() && !body["metadata"].is_object() {
                    return Err(conflict());
                }
                body["metadata"]["uid"] = uid.clone().into();
                body["metadata"]["resourceVersion"] = rv.clone().into();
            }
            http::Method::DELETE if planned.after.is_none() && body.is_object() => {
                body["preconditions"] = json!({"uid":uid,"resourceVersion":rv});
            }
            _ => return Err(conflict()),
        }
        serde_json::to_vec(&body).map(Some).map_err(|_| conflict())
    }

    pub(super) fn check_write(
        &self,
        parts: &http::request::Parts,
        admitted: &Value,
    ) -> Result<(), Error> {
        let canonical = parts.uri.path().replace(':', "%3A").replace("%3a", "%3A");
        let path = canonical.as_str();
        // Helm updates its own revision storage as its transaction progresses.
        if self.storage_update(path) {
            return Ok(());
        }
        let key = if parts.method == http::Method::POST {
            format!(
                "{path}/{}",
                crate::dynamic::encoded_name(
                    admitted["metadata"]["name"].as_str().ok_or_else(conflict)?
                )
            )
        } else {
            path.to_owned()
        };
        let planned = self.resources.get(&key).ok_or_else(conflict)?;
        if parts.method == http::Method::POST && planned.uid.is_some() {
            return Err(conflict());
        }
        if parts.method == http::Method::DELETE {
            if planned.after.is_some() {
                return Err(conflict());
            }
        } else {
            let actual =
                object_digest(&comparable(admitted.clone(), planned.automatic_service_ip))?;
            if Some(actual) != planned.after {
                return Err(conflict());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn changed_role_rules_are_visible_and_only_the_admitted_change_is_authorized() {
        let (mut conn, _) = super::super::real_helm_tests::fixture();
        let old = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":{"name":"reader"},"rules":[{"verbs":["get"]}]});
        let mut new = old.clone();
        new["rules"][0]["verbs"] = json!(["get", "list"]);
        let mut live = old.clone();
        live["metadata"]["annotations"] =
            json!({"meta.helm.sh/release-name":"owned", "meta.helm.sh/release-namespace":"test"});
        live["metadata"]["labels"] = json!({"app.kubernetes.io/managed-by":"Helm"});
        live["metadata"]["uid"] = "role-1".into();
        live["metadata"]["resourceVersion"] = "rv1".into();
        let server = live.clone();
        conn.client = Client::new(
            tower::service_fn(move |req: http::Request<kube::client::Body>| {
                let mut live = server.clone();
                async move {
                    let reply = if req.uri().path().ends_with("/v1") {
                        json!({"groupVersion":"rbac.authorization.k8s.io/v1","resources":[{"name":"clusterroles","kind":"ClusterRole","namespaced":false}]})
                    } else if req.method() == http::Method::GET {
                        live
                    } else {
                        assert!(req.uri().query().unwrap().contains("dryRun=All"));
                        let patch: Value = serde_json::from_slice(
                            &req.into_body().collect().await.unwrap().to_bytes(),
                        )
                        .unwrap();
                        live["rules"] = patch["rules"].clone();
                        live["metadata"]["labels"] = patch["metadata"]["labels"].clone();
                        live["metadata"]["annotations"] = patch["metadata"]["annotations"].clone();
                        live
                    };
                    Ok::<_, std::convert::Infallible>(http::Response::new(
                        kube::client::Body::from(serde_json::to_vec(&reply).unwrap()),
                    ))
                }
            }),
            "test",
        );
        let release = |obj: &Value| json!({"manifest":serde_saphyr::to_string(obj).unwrap()});
        let mut plan = ReviewedRelease::new("test", "owned", 2, &release(&new)).unwrap();
        let (before, after) = plan
            .preview_resources(&conn, &release(&old), &release(&new))
            .await
            .unwrap();
        assert!(!before.contains("list") && after.contains("list"));
        let (parts, _) =
            http::Request::patch("/apis/rbac.authorization.k8s.io/v1/clusterroles/reader")
                .body(())
                .unwrap()
                .into_parts();
        let bytes = plan.pin_write(&parts, b"{}").unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["metadata"],
            json!({"uid":"role-1","resourceVersion":"rv1"})
        );
        let admitted: Value = serde_saphyr::from_str(&after).unwrap();
        plan.check_write(&parts, &admitted).unwrap();
        let (recreate, _) = http::Request::post("/apis/rbac.authorization.k8s.io/v1/clusterroles")
            .body(())
            .unwrap()
            .into_parts();
        assert!(plan.check_write(&recreate, &admitted).is_err());
        let mut changed = admitted;
        changed["rules"][0]["verbs"] = json!(["delete"]);
        assert!(plan.check_write(&parts, &changed).is_err());
    }
    #[test]
    fn inspector_masks_list_secrets_and_refuses_partial_or_unparseable_manifests() {
        let manifest = json!({"kind":"List","items":[{"kind":"SecretList","items":[{"data":{"token":"fixture-encoded"},"metadata":{"annotations":{"private":"fixture-plain"}}}]}]});
        let text = masked_manifest(&manifest.to_string()).unwrap();
        assert!(text.contains("token") && !text.contains("fixture-"));
        assert!(masked_manifest("kind: Service\n---\nkind: Secret\ndata: [bad").is_err());
        assert!(masked_manifest("kind: List\nitems: [missing-type]").is_err());
    }

    #[test]
    fn only_hooks_for_the_requested_lifecycle_block_review() {
        let hooks = json!([{"manifest":"kind: Job\nmetadata:\n  annotations:\n    helm.sh/hook: pre-install,post-delete"}]);
        assert!(check_lifecycle_hooks(&hooks, "rollback").is_ok());
        assert!(check_lifecycle_hooks(&hooks, "delete").is_err());
    }

    #[test]
    fn secret_value_changes_are_visible_without_exposing_either_value() {
        let before = json!({"apiVersion":"v1","kind":"Secret","data":{"credential":"old-private"}});
        let mut after = before.clone();
        after["data"]["credential"] = "new-private".into();
        let display = display_object(after, Some(&before)).unwrap();
        assert!(display.contains("(changed)"));
        assert!(!display.contains("private"));
    }
}
