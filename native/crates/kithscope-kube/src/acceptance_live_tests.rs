//! Explicitly ignored real-service acceptance; ordinary tests exercise only the
//! guard against synthetic transports. No default kubeconfig/helper discovery.
use super::*;
use crate::dynamic::{ResourceTarget, ResourceType, ValueAccess};
use crate::operations::{Mutation, MutationOutcome};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf, sync::Mutex};

const PINNED_UUID: &str = "0e4fdba0-50bf-4c0a-bc66-8c898ce4c403";

/// The approved cluster: the pinned 1.37 one, or with
/// `KITHSCOPE_TEST_CLUSTER_PROFILE` a compatibility-matrix profile's own UUID,
/// which the harness checks against that profile's private record.
fn uuid() -> &'static str {
    static UUID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    UUID.get_or_init(|| match std::env::var("KITHSCOPE_TEST_CLUSTER_PROFILE") {
        Ok(profile) if !profile.is_empty() => std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_UUID")
            .ok()
            .filter(|u| u.len() == 36 && u.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
            .unwrap_or_default(),
        _ => PINNED_UUID.to_owned(),
    })
}
fn cluster_context() -> String {
    format!("kind-kithscope-alpha-{}", uuid().get(..8).unwrap_or("-"))
}
/// The selected cluster's private harness state.
fn state_dir() -> PathBuf {
    let profile = std::env::var("KITHSCOPE_TEST_CLUSTER_PROFILE").unwrap_or_default();
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(if profile.is_empty() {
        "../../artifacts/test-cluster".to_owned()
    } else {
        format!("../../artifacts/test-cluster-{profile}")
    })
}
const OWNER: &str = "kithscope.test/owner";
const RUN: &str = "kithscope.test/acceptance-run";
const IMAGE: &str = "registry.k8s.io/e2e-test-images/busybox:1.29-4";
const RELEASE: &str = "kithscope-acceptance";
const TYPES: &[(&str, &str, &str)] = &[
    ("v1", "ConfigMap", "configmaps"),
    ("v1", "Secret", "secrets"),
    ("v1", "Pod", "pods"),
    ("v1", "Service", "services"),
    ("apps/v1", "Deployment", "deployments"),
    ("apps/v1", "StatefulSet", "statefulsets"),
    ("apps/v1", "DaemonSet", "daemonsets"),
    ("batch/v1", "Job", "jobs"),
    ("batch/v1", "CronJob", "cronjobs"),
    ("policy/v1", "PodDisruptionBudget", "poddisruptionbudgets"),
];
#[track_caller]
fn refused() -> Error {
    err(
        ErrorKind::Validation,
        &format!(
            "Acceptance ownership policy refused this request or its response at policy line {}; inspect run reservations before retrying.",
            std::panic::Location::caller().line()
        ),
    )
}
#[derive(Clone)]
struct RunIdentity {
    run: String,
    namespace: String,
    namespace_uid: String,
    context: String,
    harness_calls: Arc<tokio::sync::Mutex<()>>,
}
impl RunIdentity {
    fn new(run: &str, uid: &str, context: &str) -> Result<Self, Error> {
        if run.is_empty()
            || run.len() > 20
            || !valid_namespace(run)
            || uid.is_empty()
            || context != cluster_context()
        {
            return Err(refused());
        }
        Ok(Self {
            run: run.into(),
            namespace: format!("kithscope-backend-acceptance-{run}"),
            namespace_uid: uid.into(),
            context: context.into(),
            harness_calls: Arc::new(tokio::sync::Mutex::new(())),
        })
    }
    fn owned(&self, object: &Value, namespace: bool) -> bool {
        object["metadata"]["labels"][OWNER] == uuid()
            && object["metadata"]["labels"][RUN] == self.run
            && object["metadata"]["deletionTimestamp"].is_null()
            && if namespace {
                object["metadata"]["name"] == self.namespace
                    && object["metadata"]["uid"] == self.namespace_uid
            } else {
                object["metadata"]["namespace"] == self.namespace
            }
    }
    async fn harness(
        &self,
        command: &str,
        resource: Option<(&str, &str, &str)>,
    ) -> Result<Value, Error> {
        let identity = self.clone();
        let command = command.to_owned();
        let resource = resource.map(|(k, n, u)| (k.to_owned(), n.to_owned(), u.to_owned()));
        self.serialized_harness_work(move || {
            let script =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-cluster/acceptance.py");
            let mut process = std::process::Command::new("python3");
            process
                .arg(script)
                .arg(&command)
                .args(["--uuid", uuid(), "--run-id", &identity.run]);
            if let Some((kind, name, uid)) = &resource {
                process.args(["--kind", kind, "--name", name]);
                if !uid.is_empty() {
                    process.args(["--uid", uid]);
                }
            }
            let result = process.output().map_err(|_| refused())?;
            if !result.status.success() || result.stdout.len() > 64 * 1024 {
                return Err(refused());
            }
            serde_json::from_slice(&result.stdout).map_err(|_| refused())
        })
        .await
    }
    async fn serialized_harness_work<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let serial = self.harness_calls.clone().lock_owned().await;
        file_work(&FILE_LOADS, move || {
            // Keep the journal-call lock with the actual subprocess worker.
            // Cancelling/timing out its async waiter cannot release it while
            // that worker still owns a running trusted harness child.
            let _serial = serial;
            work()
        })
        .await
    }
}
#[derive(Clone, Debug)]
struct Route {
    version: String,
    kind: String,
    plural: String,
    name: Option<String>,
    sub: Option<String>,
}
impl Route {
    fn parse(identity: &RunIdentity, path: &str) -> Result<Self, Error> {
        for &(version, kind, plural) in TYPES {
            let base = format!(
                "{}/{}/namespaces/{}/{}",
                if version == "v1" { "/api" } else { "/apis" },
                version,
                identity.namespace,
                plural
            );
            if path == base {
                return Ok(Self {
                    version: version.into(),
                    kind: kind.into(),
                    plural: plural.into(),
                    name: None,
                    sub: None,
                });
            }
            if let Some(suffix) = path.strip_prefix(&(base + "/")) {
                let parts: Vec<_> = suffix.split('/').collect();
                if parts.is_empty() || parts.len() > 2 || !allowed_name(kind, parts[0]) {
                    return Err(refused());
                }
                let sub = parts.get(1).map(|s| s.to_string());
                if sub.as_ref().is_some_and(|s| {
                    !((kind == "Pod"
                        && ["log", "exec", "attach", "portforward"].contains(&s.as_str()))
                        || (kind == "Deployment" && s == "scale"))
                }) {
                    return Err(refused());
                }
                return Ok(Self {
                    version: version.into(),
                    kind: kind.into(),
                    plural: plural.into(),
                    name: Some(parts[0].into()),
                    sub,
                });
            }
        }
        Err(refused())
    }
    fn resource(&self) -> ResourceType {
        let (group, version) = self.version.split_once('/').unwrap_or(("", &self.version));
        ResourceType {
            group: group.into(),
            version: version.into(),
            plural: self.plural.clone(),
            kind: self.kind.clone(),
            namespaced: true,
            verbs: [
                "get", "list", "watch", "create", "update", "patch", "delete",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            subresources: if self.kind == "Deployment" {
                [("scale".into(), ["get".into(), "update".into()].into())].into()
            } else {
                Default::default()
            },
        }
    }
    fn path(&self, identity: &RunIdentity) -> String {
        format!(
            "{}/{}/namespaces/{}/{}/{}",
            if self.version == "v1" {
                "/api"
            } else {
                "/apis"
            },
            self.version,
            identity.namespace,
            self.plural,
            self.name.as_deref().unwrap_or_default()
        )
    }
    fn key(&self) -> String {
        format!("{}/{}", self.kind, self.name.as_deref().unwrap_or_default())
    }
}
fn revision_route(identity: &RunIdentity, path: &str) -> Option<Result<Route, Error>> {
    for (kind, plural) in [
        ("ReplicaSet", "replicasets"),
        ("ControllerRevision", "controllerrevisions"),
    ] {
        let base = format!("/apis/apps/v1/namespaces/{}/{plural}", identity.namespace);
        let name = if path == base {
            None
        } else if let Some(name) = path.strip_prefix(&(base + "/")) {
            if !dynamic::valid_resource_name(name) {
                return Some(Err(refused()));
            }
            Some(name.to_owned())
        } else {
            continue;
        };
        return Some(Ok(Route {
            version: "apps/v1".into(),
            kind: kind.into(),
            plural: plural.into(),
            name,
            sub: None,
        }));
    }
    None
}
fn allowed_name(kind: &str, name: &str) -> bool {
    name == format!("fixture-{}", kind.to_lowercase())
        || (kind == "Job" && name == "fixture-cronjob-now")
        || (kind == "ConfigMap"
            && ["fixture-helm-configmap", "fixture-configmap-recovery"].contains(&name))
        || (kind == "Secret"
            && (1..=3).any(|revision| name == format!("sh.helm.release.v1.{RELEASE}.v{revision}")))
}
fn storage(route: &Route) -> bool {
    route.kind == "Secret"
        && route
            .name
            .as_deref()
            .is_some_and(|n| n.starts_with("sh.helm.release.v1."))
}
fn owned_resource(identity: &RunIdentity, route: &Route, object: &Value) -> bool {
    object["apiVersion"] == route.version
        && object["kind"] == route.kind
        && object["metadata"]["namespace"] == identity.namespace
        && object["metadata"]["name"].as_str() == route.name.as_deref()
        && object["metadata"]["deletionTimestamp"].is_null()
        && if storage(route) {
            object["type"] == "helm.sh/release.v1"
                && object["metadata"]["labels"]["owner"] == "helm"
                && object["metadata"]["labels"]["name"] == RELEASE
        } else {
            identity.owned(object, false)
        }
}
#[derive(Default)]
struct Claims {
    uids: BTreeMap<String, String>,
    reserved: BTreeSet<String>,
    writes: usize,
    conditioned_helm_requests: usize,
}
#[derive(Clone)]
struct Guard {
    identity: RunIdentity,
    raw: Client,
    claims: Arc<Mutex<Claims>>,
    live: bool,
}
impl Guard {
    async fn check_revision(&self, route: &Route, object: &mut Value) -> Result<(), Error> {
        for (field, expected) in [("apiVersion", "apps/v1"), ("kind", route.kind.as_str())] {
            if object[field].is_null() {
                object[field] = json!(expected);
            } else if object[field] != expected {
                return Err(refused());
            }
        }
        if !self.identity.owned(object, false)
            || object["metadata"]["uid"].as_str().is_none_or(str::is_empty)
            || object["metadata"]["resourceVersion"]
                .as_str()
                .is_none_or(str::is_empty)
            || object["metadata"]["name"].as_str().is_none_or(|name| {
                !dynamic::valid_resource_name(name)
                    || route
                        .name
                        .as_deref()
                        .is_some_and(|expected| name != expected)
            })
        {
            return Err(refused());
        }
        let owners: Vec<_> = object["metadata"]["ownerReferences"]
            .as_array()
            .ok_or_else(refused)?
            .iter()
            .filter(|owner| owner["controller"] == true)
            .collect();
        if owners.len() != 1 {
            return Err(refused());
        }
        let owner = owners[0];
        let kind = owner["kind"].as_str().ok_or_else(refused)?;
        if owner["apiVersion"] != "apps/v1"
            || !match route.kind.as_str() {
                "ReplicaSet" => kind == "Deployment",
                "ControllerRevision" => ["StatefulSet", "DaemonSet"].contains(&kind),
                _ => false,
            }
        {
            return Err(refused());
        }
        let name = owner["name"]
            .as_str()
            .filter(|name| allowed_name(kind, name))
            .ok_or_else(refused)?;
        let (_, _, plural) = TYPES
            .iter()
            .find(|(_, k, _)| *k == kind)
            .ok_or_else(refused)?;
        let parent = Route {
            version: "apps/v1".into(),
            kind: kind.into(),
            plural: (*plural).into(),
            name: Some(name.into()),
            sub: None,
        };
        let current = self.existing(&parent).await?;
        if owner["uid"] != current["metadata"]["uid"] {
            return Err(refused());
        }
        Ok(())
    }
    async fn revisions(
        &self,
        request: http::Request<kube::client::Body>,
        route: &Route,
    ) -> Result<http::Response<kube::client::Body>, Error> {
        if request.method() != http::Method::GET
            || request
                .uri()
                .query()
                .is_some_and(|query| query.split('&').any(|part| part.starts_with("watch=")))
        {
            return Err(refused());
        }
        self.check_namespace().await?;
        let response = bounded_request(self.raw.send(request))
            .await
            .map_err(api_error)?;
        if !response.status().is_success() {
            return Ok(response);
        }
        let (mut parts, body) = response.into_parts();
        parts.headers.remove(http::header::CONTENT_LENGTH);
        let bytes = tokio::time::timeout(
            REQUEST_TIMEOUT,
            http_body_util::Limited::new(body, MAX_RESPONSE_BYTES).collect(),
        )
        .await
        .map_err(|_| refused())?
        .map_err(|_| refused())?
        .to_bytes();
        let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| refused())?;
        if route.name.is_some() {
            self.check_revision(route, &mut value).await?;
        } else {
            let items = value["items"]
                .as_array_mut()
                .filter(|items| items.len() <= MAX_OBJECTS)
                .ok_or_else(refused)?;
            for item in items {
                self.check_revision(route, item).await?;
            }
        }
        Ok(http::Response::from_parts(
            parts,
            kube::client::Body::from(serde_json::to_vec(&value).map_err(|_| refused())?),
        ))
    }
    async fn check_namespace(&self) -> Result<(), Error> {
        if self.live {
            // The harness rechecks the cluster and the namespace's UID and run
            // labels live. Its full inventory (`ready`) runs before and after
            // a run; inside a write's 40 s request deadline it could overrun a
            // busy namespace and turn the write into an unknown outcome.
            let current = self.identity.harness("identity", None).await?;
            if current["namespace"] != self.identity.namespace
                || current["namespace_uid"] != self.identity.namespace_uid
            {
                return Err(refused());
            }
        }
        let ns = self
            .get(&format!("/api/v1/namespaces/{}", self.identity.namespace))
            .await?;
        if !self.identity.owned(&ns, true) {
            return Err(refused());
        }
        Ok(())
    }
    async fn get(&self, path: &str) -> Result<Value, Error> {
        bounded_request(
            self.raw.request(
                http::Request::get(path)
                    .body(Vec::new())
                    .map_err(|_| refused())?,
            ),
        )
        .await
        .map_err(api_error)
    }
    async fn register(&self, route: &Route, object: &Value) -> Result<(), Error> {
        if !owned_resource(&self.identity, route, object) {
            return Err(refused());
        }
        let uid = object["metadata"]["uid"]
            .as_str()
            .filter(|u| !u.is_empty())
            .ok_or_else(refused)?;
        if self.live {
            self.identity
                .harness(
                    "claim-resource",
                    Some((&route.kind, route.name.as_deref().unwrap(), uid)),
                )
                .await?;
        }
        self.claims
            .lock()
            .map_err(|_| refused())?
            .uids
            .insert(route.key(), uid.into());
        Ok(())
    }
    async fn existing(&self, route: &Route) -> Result<Value, Error> {
        let expected = self
            .claims
            .lock()
            .map_err(|_| refused())?
            .uids
            .get(&route.key())
            .cloned()
            .ok_or_else(refused)?;
        let object = self.get(&route.path(&self.identity)).await?;
        if !owned_resource(&self.identity, route, &object) || object["metadata"]["uid"] != expected
        {
            return Err(refused());
        }
        Ok(object)
    }
    async fn dispatch(
        &self,
        request: http::Request<kube::client::Body>,
    ) -> Result<http::Response<kube::client::Body>, kube::Error> {
        self.checked(request).await.map_err(|error| {
            if !self.live {
                eprintln!("{}", error.message);
            }
            kube::Error::Service(Box::new(std::io::Error::other(
                "Acceptance ownership policy refused request",
            )))
        })
    }
    async fn checked(
        &self,
        request: http::Request<kube::client::Body>,
    ) -> Result<http::Response<kube::client::Body>, Error> {
        let path = request.uri().path();
        let method = request.method().clone();
        if request.uri().authority().is_some() || path.contains('%') || path.contains("..") {
            return Err(refused());
        }
        let discovery = path == "/version"
            || path == "/api"
            || path == "/apis"
            || path.starts_with("/openapi/")
            || TYPES.iter().any(|(v, _, _)| {
                path == format!("{}/{v}", if *v == "v1" { "/api" } else { "/apis" })
            });
        if discovery && method == http::Method::GET {
            return self.raw.send(request).await.map_err(api_error);
        }
        if method == http::Method::GET
            && path
                == format!(
                    "/apis/metrics.k8s.io/v1beta1/namespaces/{}/pods",
                    self.identity.namespace
                )
        {
            self.check_namespace().await?;
            return self.raw.send(request).await.map_err(api_error);
        }
        if let Some(route) = revision_route(&self.identity, path) {
            return self.revisions(request, &route?).await;
        }
        let mut route = Route::parse(&self.identity, path)?;
        let query = request.uri().query().unwrap_or_default();
        let dry_parameters: Vec<_> = query
            .split('&')
            .filter(|part| part.starts_with("dryRun"))
            .collect();
        if dry_parameters.len() > 1
            || dry_parameters
                .first()
                .is_some_and(|part| *part != "dryRun=All")
        {
            return Err(refused());
        }
        let dry = !dry_parameters.is_empty();
        let session = route.kind == "Pod"
            && route
                .sub
                .as_deref()
                .is_some_and(|s| ["log", "exec", "attach", "portforward"].contains(&s));
        let mutation = method != http::Method::GET && method != http::Method::HEAD;
        if !mutation && !session {
            return self.raw.send(request).await.map_err(api_error);
        }
        self.check_namespace().await?;
        if session {
            self.existing(&route).await?;
            return self.raw.send(request).await.map_err(api_error);
        }
        let (mut parts, body) = request.into_parts();
        let bytes = tokio::time::timeout(
            REQUEST_TIMEOUT,
            http_body_util::Limited::new(body, operations::MAX_OPERATION_BYTES).collect(),
        )
        .await
        .map_err(|_| refused())?
        .map_err(|_| refused())?
        .to_bytes();
        let mut object: Value = if bytes.is_empty() {
            Value::Null
        } else if bytes.starts_with(b"k8s\0") {
            decode_acceptance_protobuf(
                &bytes,
                if method == http::Method::DELETE {
                    "DeleteOptions"
                } else {
                    &route.kind
                },
            )?
        } else {
            serde_json::from_slice(&bytes).map_err(|_| refused())?
        };
        if !object.is_object()
            && !(method == http::Method::PATCH && object.is_array())
            && !(method == http::Method::DELETE && object.is_null())
        {
            return Err(refused());
        }
        let mut conditioned = false;
        let create = method == http::Method::POST && route.name.is_none();
        if create {
            let name = object["metadata"]["name"]
                .as_str()
                .filter(|n| allowed_name(&route.kind, n))
                .ok_or_else(refused)?;
            route.name = Some(name.into());
            if storage(&route) && object["metadata"]["namespace"].is_null() {
                object["metadata"]["namespace"] = json!(self.identity.namespace);
                conditioned = true;
            }
            if !owned_resource(&self.identity, &route, &object)
                || !object["metadata"]["uid"].is_null()
                || !object["metadata"]["resourceVersion"].is_null()
            {
                return Err(refused());
            }
            match self.get(&route.path(&self.identity)).await {
                Err(error) if error.kind == ErrorKind::NotFound => {}
                _ => return Err(refused()),
            }
            {
                let claimed = self.claims.lock().map_err(|_| refused())?;
                if claimed.uids.contains_key(&route.key())
                    || claimed.reserved.contains(&route.key())
                {
                    return Err(refused());
                }
            }
            validate_bounded_object(&route, &object)?;
            if !dry {
                if self.live {
                    self.identity
                        .harness(
                            "reserve-resource",
                            Some((&route.kind, route.name.as_deref().unwrap(), "")),
                        )
                        .await?;
                }
                if !self
                    .claims
                    .lock()
                    .map_err(|_| refused())?
                    .reserved
                    .insert(route.key())
                {
                    return Err(refused());
                }
            }
        } else {
            let current = self.existing(&route).await?;
            let uid = &current["metadata"]["uid"];
            let rv = &current["metadata"]["resourceVersion"];
            if uid.as_str().is_none() || rv.as_str().is_none() {
                return Err(refused());
            }
            let helm = storage(&route) || route.name.as_deref() == Some("fixture-helm-configmap");
            if storage(&route)
                && method == http::Method::PUT
                && object["metadata"]["namespace"].is_null()
            {
                object["metadata"]["namespace"] = json!(self.identity.namespace);
                conditioned = true;
            }
            if helm
                && (method == http::Method::DELETE
                    || method == http::Method::PATCH
                    || (method == http::Method::PUT && storage(&route)))
            {
                if object.is_null() {
                    object = json!({});
                }
                if !object.is_object() {
                    return Err(refused());
                }
                // Disposable acceptance policy augments Helm's requests with
                // optimistic identity conditions after the original UID is
                // checked. Production Helm forwarding remains unchanged.
                let pointer = if method == http::Method::DELETE {
                    "preconditions"
                } else {
                    "metadata"
                };
                if !object[pointer].is_null() && !object[pointer].is_object() {
                    return Err(refused());
                }
                for (key, value) in [("uid", uid), ("resourceVersion", rv)] {
                    if !object[pointer][key].is_null() && object[pointer][key] != *value {
                        return Err(refused());
                    }
                    object[pointer][key] = value.clone();
                }
                if method == http::Method::DELETE {
                    object["apiVersion"] = json!("v1");
                    object["kind"] = json!("DeleteOptions");
                    object["propagationPolicy"] = json!("Orphan");
                }
                conditioned = true;
            }
            if method == http::Method::DELETE {
                if object.as_object().is_none_or(|fields| {
                    fields.keys().any(|key| {
                        ![
                            "apiVersion",
                            "kind",
                            "preconditions",
                            "propagationPolicy",
                            "gracePeriodSeconds",
                            "dryRun",
                            "orphanDependents",
                        ]
                        .contains(&key.as_str())
                    })
                }) || object["preconditions"].as_object().is_none_or(|fields| {
                    fields.len() != 2
                        || fields
                            .keys()
                            .any(|key| !["uid", "resourceVersion"].contains(&key.as_str()))
                }) || object
                    .get("gracePeriodSeconds")
                    .is_some_and(|grace| !grace.is_null() && grace.as_u64().is_none_or(|n| n > 30))
                    || object
                        .get("dryRun")
                        .is_some_and(|value| !dry || *value != json!(["All"]))
                    || object.get("orphanDependents").is_some()
                {
                    return Err(refused());
                }
                if object["preconditions"]["uid"] != *uid
                    || object["preconditions"]["resourceVersion"] != *rv
                    || (object["propagationPolicy"] != "Orphan"
                        && !["ConfigMap", "Secret", "Service"].contains(&route.kind.as_str()))
                {
                    return Err(refused());
                }
            } else if method == http::Method::PATCH {
                if helm {
                    let content = parts
                        .headers
                        .get(http::header::CONTENT_TYPE)
                        .and_then(|h| h.to_str().ok())
                        .unwrap_or_default();
                    if ![
                        "application/strategic-merge-patch+json",
                        "application/merge-patch+json",
                    ]
                    .contains(&content)
                        || object.get("$patch").is_some()
                        || object.as_object().is_none_or(|fields| {
                            fields.keys().any(|key| {
                                !["metadata", "data", "binaryData", "type"].contains(&key.as_str())
                            })
                        })
                    {
                        return Err(refused());
                    }
                    if object["metadata"].as_object().is_none_or(|metadata| {
                        metadata.keys().any(|key| {
                            !["uid", "resourceVersion", "labels", "annotations"]
                                .contains(&key.as_str())
                        })
                    }) {
                        return Err(refused());
                    }
                    policy_no_directives(&object)?;
                    let mut candidate = current.clone();
                    policy_merge(&mut candidate, &object);
                    if !owned_resource(&self.identity, &route, &candidate) {
                        return Err(refused());
                    }
                    if let Some(labels) = object.pointer("/metadata/labels")
                        && (labels.get(OWNER).is_some_and(|v| v != uuid())
                            || labels.get(RUN).is_some_and(|v| v != &self.identity.run)
                            || labels.get("owner").is_some_and(|v| v != "helm")
                            || labels.get("name").is_some_and(|v| v != RELEASE))
                    {
                        return Err(refused());
                    }
                } else {
                    // Application patch requests must carry their exact UID/RV tests
                    // and one whole-object replacement. Do not authorize freeform patches.
                    if object[0] != json!({"op":"test","path":"/metadata/uid","value":uid})
                        || object[1]
                            != json!({"op":"test","path":"/metadata/resourceVersion","value":rv})
                        || object[2]["op"] != "replace"
                        || object[2]["path"] != ""
                        || object.as_array().map(Vec::len) != Some(3)
                    {
                        return Err(refused());
                    }
                    let candidate = &object[2]["value"];
                    if !owned_resource(&self.identity, &route, candidate) {
                        return Err(refused());
                    }
                    validate_bounded_object(&route, candidate)?;
                }
            } else if method == http::Method::PUT {
                if object["metadata"]["uid"] != *uid || object["metadata"]["resourceVersion"] != *rv
                {
                    return Err(refused());
                }
                if route.sub.as_deref() == Some("scale") {
                    if object["spec"]["replicas"].as_u64().is_none_or(|n| n > 2) {
                        return Err(refused());
                    }
                } else {
                    if !owned_resource(&self.identity, &route, &object) {
                        return Err(refused());
                    }
                    validate_bounded_object(&route, &object)?;
                }
            } else {
                return Err(refused());
            }
        }
        let payload = if conditioned {
            self.claims
                .lock()
                .map_err(|_| refused())?
                .conditioned_helm_requests += 1;
            if method == http::Method::DELETE || method == http::Method::PUT || create {
                parts.headers.insert(
                    http::header::CONTENT_TYPE,
                    http::HeaderValue::from_static("application/json"),
                );
            }
            parts.headers.remove(http::header::CONTENT_LENGTH);
            serde_json::to_vec(&object).map_err(|_| refused())?
        } else {
            bytes.to_vec()
        };
        parts.headers.insert(
            http::header::ACCEPT,
            http::HeaderValue::from_static("application/json"),
        );
        let response = self
            .raw
            .send(http::Request::from_parts(
                parts,
                kube::client::Body::from(payload),
            ))
            .await
            .map_err(api_error)?;
        if response.status().is_success() && !dry {
            self.claims.lock().map_err(|_| refused())?.writes += 1;
            if create {
                let (parts, body) = response.into_parts();
                let bytes = http_body_util::Limited::new(body, MAX_RESPONSE_BYTES)
                    .collect()
                    .await
                    .map_err(|_| refused())?
                    .to_bytes();
                let created: Value = serde_json::from_slice(&bytes).map_err(|_| refused())?;
                self.register(&route, &created).await?;
                return Ok(http::Response::from_parts(
                    parts,
                    kube::client::Body::from(bytes),
                ));
            }
        }
        Ok(response)
    }
    fn wrap(&self, mut connection: Connection) -> Connection {
        let guard = self.clone();
        connection.client = Client::new(
            tower::service_fn(move |request| {
                let guard = guard.clone();
                async move { guard.dispatch(request).await }
            }),
            &self.identity.namespace,
        );
        connection.log_client = connection.client.clone();
        connection
    }
}
fn validate_bounded_object(route: &Route, object: &Value) -> Result<(), Error> {
    let spec = match route.kind.as_str() {
        "Pod" => Some(&object["spec"]),
        "Deployment" | "StatefulSet" | "DaemonSet" | "Job" => {
            Some(&object["spec"]["template"]["spec"])
        }
        "CronJob" => Some(&object["spec"]["jobTemplate"]["spec"]["template"]["spec"]),
        _ => None,
    };
    if ["Deployment", "StatefulSet"].contains(&route.kind.as_str())
        && object["spec"]["replicas"].as_u64().is_none_or(|n| n > 2)
    {
        return Err(refused());
    }
    if let Some(spec) = spec {
        if spec["automountServiceAccountToken"] != false
            || ["hostNetwork", "hostPID", "hostIPC"]
                .iter()
                .any(|key| spec[*key] == true)
            || spec.get("volumes").is_some_and(|volumes|route.kind!="Pod" || *volumes!=json!([{"name":"history","emptyDir":{"medium":"Memory","sizeLimit":"1Mi"}}]))
            || spec.get("initContainers").is_some()
            || spec.get("ephemeralContainers").is_some()
        {
            return Err(refused());
        }
        let containers = spec["containers"]
            .as_array()
            .filter(|c| !c.is_empty() && c.len() <= 2)
            .ok_or_else(refused)?;
        for c in containers {
            if c["image"] != IMAGE
                || c["imagePullPolicy"] != "Never"
                || c["resources"]
                    != json!({"requests":{"cpu":"10m","memory":"16Mi"},"limits":{"cpu":"100m","memory":"32Mi"}})
                || c["securityContext"]["allowPrivilegeEscalation"] != false
                || c["securityContext"]["readOnlyRootFilesystem"] != true
                || c["securityContext"]["capabilities"]["drop"] != json!(["ALL"])
                || c["securityContext"]["privileged"] == true
                || c.pointer("/securityContext/capabilities/add")
                    .is_some_and(|v| v.as_array().is_none_or(|v| !v.is_empty()))
                || c["securityContext"]
                    .get("runAsUser")
                    .is_some_and(|v| *v != 65534)
                || c["securityContext"]
                    .get("runAsNonRoot")
                    .is_some_and(|v| *v != true)
                || c.get("volumeDevices").is_some()
                || c["ports"].as_array().is_some_and(|ports| {
                    ports
                        .iter()
                        .any(|port| port["hostPort"].as_u64().is_some_and(|p| p != 0))
                })
                || c.get("volumeMounts").is_some_and(|mounts| {
                    route.kind != "Pod"
                        || c["name"] != "app"
                        || *mounts != json!([{"name":"history","mountPath":"/history"}])
                })
            {
                return Err(refused());
            }
        }
        if spec["securityContext"]["runAsNonRoot"] != true
            || spec["securityContext"]["runAsUser"] != 65534
        {
            return Err(refused());
        }
    }
    if route.kind == "Job"
        && (object["spec"]["activeDeadlineSeconds"] != 30 || object["spec"]["backoffLimit"] != 0)
    {
        return Err(refused());
    }
    if route.kind == "CronJob"
        && (object["spec"]["suspend"] != true
            || object["spec"]["jobTemplate"]["spec"]["activeDeadlineSeconds"] != 30
            || object["spec"]["jobTemplate"]["spec"]["backoffLimit"] != 0
            || object["spec"]["schedule"] != "0 0 1 1 *"
            || object["spec"]["successfulJobsHistoryLimit"] != 1
            || object["spec"]["failedJobsHistoryLimit"] != 1)
    {
        return Err(refused());
    }
    if ["Deployment", "StatefulSet", "DaemonSet"].contains(&route.kind.as_str())
        && (object["spec"]["selector"]["matchLabels"] != object["metadata"]["labels"]
            || object["spec"]["template"]["metadata"]["labels"] != object["metadata"]["labels"])
    {
        return Err(refused());
    }
    if ["Service", "PodDisruptionBudget"].contains(&route.kind.as_str()) {
        let selector = if route.kind == "Service" {
            &object["spec"]["selector"]
        } else {
            &object["spec"]["selector"]["matchLabels"]
        };
        if *selector
            != json!({OWNER:uuid(),RUN:object["metadata"]["labels"][RUN],"kithscope.test/fixture":"pod"})
        {
            return Err(refused());
        }
    }
    if route.kind == "Service"
        && (object["spec"]["type"] != "ClusterIP" || object["spec"].get("externalIPs").is_some())
    {
        return Err(refused());
    }
    Ok(())
}

fn object(identity: &RunIdentity, kind: &str) -> Value {
    let version = TYPES.iter().find(|(_, k, _)| *k == kind).unwrap().0;
    let mut value = json!({"apiVersion":version,"kind":kind,"metadata":{"name":format!("fixture-{}",kind.to_lowercase()),"namespace":identity.namespace,"labels":{OWNER:uuid(),RUN:identity.run}}});
    value[if kind == "Secret" {
        "stringData"
    } else {
        "data"
    }] = json!({"synthetic":"acceptance"});
    value
}
fn target(connection: &Connection, resource: ResourceType, object: &Value) -> ResourceTarget {
    ResourceTarget {
        stamp: connection.stamp(1),
        resource,
        namespace: object["metadata"]["namespace"].as_str().map(str::to_owned),
        name: object["metadata"]["name"].as_str().unwrap().into(),
        uid: object["metadata"]["uid"].as_str().unwrap().into(),
    }
}
async fn accepted(connection: &Connection, mutation: Mutation) -> Result<(), Error> {
    let preview = connection.preview_mutation(mutation, 1).await?;
    match connection.apply_mutation(&preview).await? {
        MutationOutcome::Accepted { .. } => Ok(()),
        MutationOutcome::Unknown { error, .. } => Err(error),
    }
}
type OfflineFixture = (
    Guard,
    Arc<Mutex<Vec<(String, String)>>>,
    Arc<Mutex<Option<Value>>>,
    Arc<Mutex<Value>>,
);
fn offline() -> OfflineFixture {
    let identity = RunIdentity::new("offline", "namespace-original", &cluster_context()).unwrap();
    let ns = Arc::new(Mutex::new(
        json!({"apiVersion":"v1","kind":"Namespace","metadata":{"name":identity.namespace,"uid":identity.namespace_uid,"labels":{OWNER:uuid(),RUN:identity.run}}}),
    ));
    let stored: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let records = Arc::new(Mutex::new(Vec::new()));
    let captured = records.clone();
    let data = stored.clone();
    let namespace = ns.clone();
    let client=crate::tests::fake_async(move|request|{let captured=captured.clone();let data=data.clone();let namespace=namespace.clone();async move{
        let path=request.uri().path().to_owned();let method=request.method().to_string();let dry=request.uri().query().unwrap_or_default().contains("dryRun=All");
        captured.lock().unwrap().push((method.clone(),path.clone()));
        if method=="GET"&&path.ends_with("/namespaces/kithscope-backend-acceptance-offline"){return (200,serde_json::to_vec(&*namespace.lock().unwrap()).unwrap());}
        if method=="GET" {return match &*data.lock().unwrap(){Some(value)=>(200,serde_json::to_vec(value).unwrap()),None=>(404,serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404})).unwrap())};}
        let bytes=request.into_body().collect().await.unwrap().to_bytes();let mut body:Value=serde_json::from_slice(&bytes).unwrap();
        if method=="POST" {body["metadata"]["uid"]=json!("object-original");body["metadata"]["resourceVersion"]=json!("1");if !dry{*data.lock().unwrap()=Some(body.clone());}}
        (200,serde_json::to_vec(&body).unwrap())
    }}).client;
    (
        Guard {
            identity,
            raw: client,
            claims: Arc::new(Mutex::new(Claims::default())),
            live: false,
        },
        records,
        stored,
        ns,
    )
}
fn request(method: http::Method, path: String, body: Value) -> http::Request<kube::client::Body> {
    http::Request::builder()
        .method(method)
        .uri(path)
        .body(kube::client::Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}
#[tokio::test]
async fn acceptance_guard_rejects_cross_namespace_cluster_scope_and_existing_name_adoption() {
    let (guard, requests, stored, _) = offline();
    let body = object(&guard.identity, "ConfigMap");
    for path in [
        "/api/v1/namespaces/default/configmaps".into(),
        "/api/v1/nodes".into(),
        format!(
            "/api/v1/namespaces/{}/configmaps/../secrets",
            guard.identity.namespace
        ),
        format!(
            "/apis/rbac.authorization.k8s.io/v1/namespaces/{}/roles",
            guard.identity.namespace
        ),
    ] {
        assert!(
            guard
                .checked(request(http::Method::POST, path, body.clone()))
                .await
                .is_err()
        );
    }
    assert!(requests.lock().unwrap().is_empty());
    *stored.lock().unwrap() = Some(body.clone());
    let path = format!("/api/v1/namespaces/{}/configmaps", guard.identity.namespace);
    assert!(
        guard
            .checked(request(http::Method::POST, path, body))
            .await
            .is_err()
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method == "GET")
    );
}
#[tokio::test]
async fn acceptance_guard_dry_run_never_claims_and_replacement_uid_blocks_later_writes() {
    let (guard, requests, stored, ns) = offline();
    let body = object(&guard.identity, "ConfigMap");
    let path = format!("/api/v1/namespaces/{}/configmaps", guard.identity.namespace);
    guard
        .checked(request(
            http::Method::POST,
            format!("{path}?dryRun=All"),
            body.clone(),
        ))
        .await
        .unwrap();
    assert!(guard.claims.lock().unwrap().uids.is_empty());
    assert!(guard.claims.lock().unwrap().reserved.is_empty());
    assert!(stored.lock().unwrap().is_none());
    guard
        .checked(request(http::Method::POST, path.clone(), body))
        .await
        .unwrap();
    let before = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method != "GET")
        .count();
    let mut replacement = stored.lock().unwrap().clone().unwrap();
    replacement["metadata"]["uid"] = json!("replacement");
    *stored.lock().unwrap() = Some(replacement.clone());
    assert!(
        guard
            .checked(request(
                http::Method::PUT,
                format!("{path}/fixture-configmap"),
                replacement
            ))
            .await
            .is_err()
    );
    ns.lock().unwrap()["metadata"]["uid"] = json!("new-namespace");
    assert!(
        guard
            .checked(request(
                http::Method::POST,
                format!("/api/v1/namespaces/{}/secrets", guard.identity.namespace),
                object(&guard.identity, "Secret")
            ))
            .await
            .is_err()
    );
    assert_eq!(
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method != "GET")
            .count(),
        before
    );
}
#[tokio::test]
async fn acceptance_guard_rejects_unconditioned_delete_protobuf_and_unsafe_workload_before_forwarding()
 {
    let (guard, requests, stored, _) = offline();
    let mut value = object(&guard.identity, "ConfigMap");
    value["metadata"]["uid"] = json!("original");
    value["metadata"]["resourceVersion"] = json!("7");
    *stored.lock().unwrap() = Some(value.clone());
    guard
        .claims
        .lock()
        .unwrap()
        .uids
        .insert("ConfigMap/fixture-configmap".into(), "original".into());
    let path = format!(
        "/api/v1/namespaces/{}/configmaps/fixture-configmap",
        guard.identity.namespace
    );
    assert!(
        guard
            .checked(request(http::Method::DELETE, path, json!({})))
            .await
            .is_err()
    );
    let mut pod = object(&guard.identity, "Pod");
    pod["spec"] = json!({"hostNetwork":true,"containers":[{"name":"app","image":"foreign"}]});
    assert!(
        guard
            .checked(request(
                http::Method::POST,
                format!("/api/v1/namespaces/{}/pods", guard.identity.namespace),
                pod
            ))
            .await
            .is_err()
    );
    let req = http::Request::post(format!(
        "/api/v1/namespaces/{}/secrets",
        guard.identity.namespace
    ))
    .body(kube::client::Body::from(b"k8s\0\xff".to_vec()))
    .unwrap();
    assert!(guard.checked(req).await.is_err());
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method == "GET")
    );
}

async fn live() -> Result<(Connection, Guard), Error> {
    if std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_UUID")
        .ok()
        .as_deref()
        != Some(uuid())
    {
        return Err(refused());
    }
    let run = std::env::var("KITHSCOPE_BACKEND_ACCEPTANCE_RUN").map_err(|_| refused())?;
    let mut identity = RunIdentity::new(&run, "pending", &cluster_context())?;
    let checked = identity.harness("ready", None).await?;
    identity.namespace_uid = checked["namespace_uid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(refused)?
        .into();
    if checked["uuid"] != uuid()
        || checked["namespace"] != identity.namespace
        || checked["context"] != identity.context
    {
        return Err(refused());
    }
    let config = state_dir().join("admin.kubeconfig");
    let original = Connection::load(config, &identity.context, 1).await?;
    if original.context.as_ref() != identity.context
        || !matches_endpoint(
            checked["endpoint"].as_str().ok_or_else(refused)?,
            original.endpoint.as_ref(),
        )
    {
        return Err(refused());
    }
    let guard = Guard {
        identity,
        raw: original.client.clone(),
        claims: Arc::new(Mutex::new(Claims::default())),
        live: true,
    };
    guard.check_namespace().await?;
    Ok((guard.wrap(original), guard))
}
fn matches_endpoint(endpoint: &str, accepted_authority: &str) -> bool {
    endpoint.parse::<http::Uri>().ok().is_some_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri.authority().map(|a| a.as_str()) == Some(accepted_authority)
            && uri.host() == Some("127.0.0.1")
            && uri.port_u16().is_some()
            && uri.path() == "/"
            && uri.query().is_none()
    })
}
#[test]
fn acceptance_guard_compares_verified_endpoint_authority_without_loosening_origin() {
    assert!(matches_endpoint(
        "https://127.0.0.1:12345",
        "127.0.0.1:12345"
    ));
    for endpoint in [
        "http://127.0.0.1:12345",
        "https://127.0.0.1:12346",
        "https://foreign:12345",
        "https://user@127.0.0.1:12345",
        "https://127.0.0.1:12345/foreign",
        "https://127.0.0.1:12345/?token=x",
    ] {
        assert!(!matches_endpoint(endpoint, "127.0.0.1:12345"));
    }
}
async fn crud_journey(config_map_name: &str) {
    let (connection, guard) = live()
        .await
        .expect("live prerequisites refused before writes");
    for (kind, name) in [("ConfigMap", config_map_name), ("Secret", "fixture-secret")] {
        let mut original = object(&guard.identity, kind);
        original["metadata"]["name"] = json!(name);
        let path = format!(
            "/api/v1/namespaces/{}/{}",
            guard.identity.namespace,
            if kind == "Secret" {
                "secrets"
            } else {
                "configmaps"
            }
        );
        let resource = Route::parse(&guard.identity, &path).unwrap().resource();
        let preview = connection
            .preview_mutation(
                Mutation::Create {
                    resource: resource.clone(),
                    namespace: Some(guard.identity.namespace.clone()),
                    object: original,
                },
                1,
            )
            .await
            .unwrap();
        assert!(
            guard.claims.lock().unwrap().uids.is_empty() || kind == "Secret",
            "dry run did not create a claim"
        );
        assert!(matches!(
            connection.apply_mutation(&preview).await.unwrap(),
            MutationOutcome::Accepted { .. }
        ));
        let created = guard.get(&format!("{path}/{name}")).await.unwrap();
        let target = target(&connection, resource, &created);
        let mut replacement = connection
            .resource_values(&target, ValueAccess::ExplicitValues)
            .await
            .unwrap();
        replacement["metadata"]["annotations"] = json!({"kithscope.test/stage":"replace"});
        accepted(
            &connection,
            Mutation::Replace {
                target: target.clone(),
                object: replacement,
            },
        )
        .await
        .unwrap();
        let stale = connection
            .preview_mutation(
                Mutation::MergePatch {
                    target: target.clone(),
                    patch: json!({"metadata":{"annotations":{"kithscope.test/stage":"stale"}}}),
                },
                1,
            )
            .await
            .unwrap();
        accepted(
            &connection,
            Mutation::MergePatch {
                target: target.clone(),
                patch: json!({"metadata":{"annotations":{"kithscope.test/stage":"newer"}}}),
            },
        )
        .await
        .unwrap();
        let count = guard.claims.lock().unwrap().writes;
        assert_eq!(
            connection.apply_mutation(&stale).await.unwrap_err().kind,
            ErrorKind::Conflict
        );
        assert_eq!(
            guard.claims.lock().unwrap().writes,
            count,
            "conflict sent no write"
        );
        assert!(
            connection
                .observe_mutation(&preview)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            connection.apply_mutation(&preview).await.is_err(),
            "create review remains single use"
        );
        let before_delete = connection.resource_get(&target).await.unwrap();
        let deletion = connection
            .preview_mutation(
                Mutation::Delete {
                    target: target.clone(),
                    grace_seconds: Some(5),
                    foreground: false,
                },
                1,
            )
            .await
            .unwrap();
        let after_preview = connection
            .resource_get(&target)
            .await
            .expect("DELETE preview must preserve the original resource");
        assert_eq!(
            after_preview["metadata"]["uid"],
            before_delete["metadata"]["uid"]
        );
        assert_eq!(
            after_preview["metadata"]["resourceVersion"],
            before_delete["metadata"]["resourceVersion"]
        );
        assert!(matches!(
            connection.apply_mutation(&deletion).await.unwrap(),
            MutationOutcome::Accepted { .. }
        ));
        assert!(
            matches!(guard.get(&format!("{path}/{name}")).await,Err(error)if error.kind==ErrorKind::NotFound)
        );
    }
    println!(
        "actual Rust CRUD create/replace/patch/delete/server dry-run/conflict/single-use/original observe passed; UID tombstones retained for verified harness cleanup"
    );
}

#[tokio::test]
#[ignore = "LIVE WRITES: explicit approved UUID/run and ready ownership/cleanup harness required"]
async fn owned_backend_acceptance_crud_conflict_and_original_transport() {
    crud_journey("fixture-configmap").await;
}
#[tokio::test]
#[ignore = "LIVE RECOVERY ONLY: preserve original ConfigMap UID tombstone; explicit approved same run and new fixed recovery name/uncreated Secret required"]
async fn owned_backend_acceptance_crud_recovery_after_delete_preview_failure() {
    crud_journey("fixture-configmap-recovery").await;
}

fn pod_spec(previous: bool) -> Value {
    let container = |name: &str, command: Value| json!({"name":name,"image":IMAGE,"imagePullPolicy":"Never","command":command,"resources":{"requests":{"cpu":"10m","memory":"16Mi"},"limits":{"cpu":"100m","memory":"32Mi"}},"securityContext":{"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,"capabilities":{"drop":["ALL"]},"seccompProfile":{"type":"RuntimeDefault"}}});
    let mut spec = json!({"automountServiceAccountToken":false,"restartPolicy":"Always","securityContext":{"runAsNonRoot":true,"runAsUser":65534,"fsGroup":65534},"containers":[container("app",json!(["sh","-c","echo kithscope-acceptance-current; while true; do echo kithscope-acceptance-current; sleep 2; done"]))]});
    if previous {
        spec["volumes"] =
            json!([{"name":"history","emptyDir":{"medium":"Memory","sizeLimit":"1Mi"}}]);
        spec["containers"][0]["volumeMounts"] = json!([{"name":"history","mountPath":"/history"}]);
        spec["containers"][0]["command"] = json!([
            "sh",
            "-c",
            "if [ ! -f /history/started ]; then touch /history/started; echo kithscope-acceptance-previous; exit 42; fi; while true; do echo kithscope-acceptance-current; sleep 2; done"
        ]);
        spec["containers"]
            .as_array_mut()
            .unwrap()
            .push(container("http", json!(["httpd", "-f", "-p", "8080"])));
    }
    spec
}
fn workload(identity: &RunIdentity, kind: &str) -> Value {
    let mut value = object(identity, kind);
    value.as_object_mut().unwrap().remove("data");
    value["metadata"]["labels"]["kithscope.test/fixture"] = json!(kind.to_lowercase());
    let labels = value["metadata"]["labels"].clone();
    let template = json!({"metadata":{"labels":labels},"spec":pod_spec(false)});
    match kind {
        "Pod" => value["spec"] = pod_spec(true),
        "Deployment" | "StatefulSet" | "DaemonSet" => {
            value["spec"] = json!({"selector":{"matchLabels":labels},"template":template});
            if kind != "DaemonSet" {
                value["spec"]["replicas"] = json!(1);
            }
            if kind == "StatefulSet" {
                value["spec"]["serviceName"] = json!("fixture-service");
            }
        }
        "Job" | "CronJob" => {
            let mut job = json!({"template":template,"backoffLimit":0,"activeDeadlineSeconds":30});
            job["template"]["spec"]["restartPolicy"] = json!("Never");
            job["template"]["spec"]["containers"][0]["command"] =
                json!(["sh", "-c", "echo kithscope-acceptance-job"]);
            if kind == "Job" {
                value["spec"] = job;
            } else {
                value["spec"] = json!({"schedule":"0 0 1 1 *","suspend":true,"concurrencyPolicy":"Forbid","successfulJobsHistoryLimit":1,"failedJobsHistoryLimit":1,"jobTemplate":{"metadata":{"labels":labels},"spec":job}});
            }
        }
        "Service" => {
            let mut selected = labels;
            selected["kithscope.test/fixture"] = json!("pod");
            value["spec"] = json!({"type":"ClusterIP","selector":selected,"ports":[{"name":"http","port":8080,"targetPort":8080,"protocol":"TCP"}]})
        }
        "PodDisruptionBudget" => {
            let mut selected = labels;
            selected["kithscope.test/fixture"] = json!("pod");
            value["spec"] = json!({"minAvailable":0,"selector":{"matchLabels":selected}})
        }
        _ => unreachable!(),
    }
    value
}
async fn create_resource(
    connection: &Connection,
    guard: &Guard,
    kind: &str,
) -> Result<ResourceTarget, Error> {
    let value = workload(&guard.identity, kind);
    let (_, _, plural) = TYPES.iter().find(|(_, k, _)| *k == kind).unwrap();
    let route = Route {
        version: value["apiVersion"].as_str().unwrap().into(),
        kind: kind.into(),
        plural: (*plural).into(),
        name: Some(value["metadata"]["name"].as_str().unwrap().into()),
        sub: None,
    };
    accepted(
        connection,
        Mutation::Create {
            resource: route.resource(),
            namespace: Some(guard.identity.namespace.clone()),
            object: value,
        },
    )
    .await?;
    Ok(target(
        connection,
        route.resource(),
        &guard.get(&route.path(&guard.identity)).await?,
    ))
}
async fn wait_object(
    connection: &Connection,
    target: &ResourceTarget,
    check: impl Fn(&Value) -> bool,
) -> Result<Value, Error> {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let value = connection
                .resource_values(target, ValueAccess::ExplicitValues)
                .await?;
            if check(&value) {
                return Ok(value);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .map_err(|_| {
        err(
            ErrorKind::Timeout,
            "Owned acceptance resource did not reach its observed condition within120seconds.",
        )
    })?
}
#[tokio::test]
#[ignore = "LIVE WRITES/SESSIONS: explicit approved UUID/run and ready ownership/cleanup harness required"]
async fn owned_backend_acceptance_workloads_and_sessions() {
    use crate::sessions::{
        PodSessionTarget, TerminalEvent, TerminalInput, TerminalMode, TerminalRequest,
    };
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt};
    let (connection, guard) = live()
        .await
        .expect("live prerequisites refused before writes");
    let deployment = create_resource(&connection, &guard, "Deployment")
        .await
        .unwrap();
    wait_object(&connection, &deployment, |value| {
        operations::rollout_status(value).state == operations::RolloutState::Complete
    })
    .await
    .unwrap();
    let prior_revision = connection
        .rollout_revisions(&deployment)
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("completed Deployment has a UID-owned prior ReplicaSet")
        .target;
    accepted(
        &connection,
        Mutation::Scale {
            target: deployment.clone(),
            replicas: 2,
        },
    )
    .await
    .unwrap();
    wait_object(&connection, &deployment, |value| {
        operations::rollout_status(value).state == operations::RolloutState::Complete
            && value["spec"]["replicas"] == 2
    })
    .await
    .unwrap();
    // All additional writes reuse the existing fixed bounded templates. Their
    // factual detail read is separate from observed rollout/completion gates.
    let mut service = None;
    for kind in [
        "Service",
        "PodDisruptionBudget",
        "StatefulSet",
        "DaemonSet",
        "Job",
    ] {
        let target = create_resource(&connection, &guard, kind).await.unwrap();
        let detail = connection.resource_get(&target).await.unwrap();
        assert_eq!(detail["metadata"]["uid"], target.uid);
        assert_eq!(detail["kind"], kind);
        match kind {
            "Service" => service = Some(target),
            "StatefulSet" | "DaemonSet" => {
                wait_object(&connection, &target, |value| {
                    operations::rollout_status(value).state == operations::RolloutState::Complete
                })
                .await
                .unwrap();
            }
            "Job" => {
                wait_object(&connection, &target, |value| {
                    value["status"]["conditions"]
                        .as_array()
                        .is_some_and(|conditions| {
                            conditions.iter().any(|condition| {
                                condition["type"] == "Complete" && condition["status"] == "True"
                            })
                        })
                })
                .await
                .unwrap();
            }
            _ => {}
        }
    }
    accepted(
        &connection,
        Mutation::Restart {
            target: deployment.clone(),
            timestamp: chrono::Utc::now().to_rfc3339(),
        },
    )
    .await
    .unwrap();
    wait_object(&connection, &deployment, |value| {
        operations::rollout_status(value).state == operations::RolloutState::Complete
    })
    .await
    .unwrap();
    let history = connection.rollout_revisions(&deployment).await.unwrap();
    assert!(
        history
            .iter()
            .any(|revision| revision.target.uid == prior_revision.uid)
    );
    assert!(
        history.len() >= 2,
        "restart produced a separately UID-owned revision"
    );
    // The controller may still write status after Complete, which changes the
    // reviewed version, and a review's read can meet a dropped connection.
    // Both are refused unsent, and a fresh review is what a user does next. An
    // unknown outcome is never retried.
    let mut attempts = 0;
    loop {
        attempts += 1;
        match accepted(
            &connection,
            Mutation::Rollback {
                target: deployment.clone(),
                revision: Box::new(prior_revision.clone()),
            },
        )
        .await
        {
            Ok(_) => break,
            Err(error) if !error.message.contains("Outcome is unknown") && attempts < 3 => {
                eprintln!(
                    "ACCEPTANCE rollback review {attempts} refused unsent: {:?}",
                    error.kind
                );
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(error) => panic!("rollback after {attempts} reviews: {error:?}"),
        }
    }
    wait_object(&connection, &deployment, |value| {
        operations::rollout_status(value).state == operations::RolloutState::Complete
    })
    .await
    .unwrap();
    let cron = create_resource(&connection, &guard, "CronJob")
        .await
        .unwrap();
    accepted(
        &connection,
        Mutation::RunCronJob {
            target: cron,
            job_name: "fixture-cronjob-now".into(),
        },
    )
    .await
    .unwrap();
    let pod = create_resource(&connection, &guard, "Pod").await.unwrap();
    wait_object(&connection, &pod, |value| {
        value["status"]["containerStatuses"]
            .as_array()
            .is_some_and(|statuses| {
                statuses.len() == 2
                    && statuses.iter().all(|s| s["ready"] == true)
                    && statuses.iter().any(|s| {
                        s["name"] == "app"
                            && s["restartCount"] == 1
                            && s["lastState"]["terminated"]["exitCode"] == 42
                    })
            })
    })
    .await
    .unwrap();
    let session = PodSessionTarget {
        target: Target {
            stamp: pod.stamp.clone(),
            kind: Kind::Pods,
            namespace: guard.identity.namespace.clone(),
            name: pod.name.clone(),
            uid: pod.uid.clone(),
        },
        container: "app".into(),
    };
    // Previous and current container logs stream from the original Pod UID; a
    // fresh request for the previous log reads it again from the same target.
    let first_line = |previous: bool, marker: &'static str| {
        let mut stream =
            connection.logs(session.target.clone(), session.container.clone(), previous);
        async move {
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    match stream
                        .receiver
                        .recv()
                        .await
                        .expect("owned log stream ended early")
                    {
                        LogMessage::Line { text, .. } if text.contains(marker) => break,
                        LogMessage::Error(error) => {
                            panic!("owned log source failed: {:?}", error.kind)
                        }
                        LogMessage::End => panic!("owned log ended without {marker}"),
                        _ => {}
                    }
                }
            })
            .await
            .unwrap();
        }
    };
    first_line(true, "kithscope-acceptance-previous").await;
    first_line(false, "kithscope-acceptance-current").await;
    first_line(true, "kithscope-acceptance-previous").await;
    let mut terminal = connection.terminal(TerminalRequest {
        target: session.clone(),
        mode: TerminalMode::Exec(vec![
            "sh".into(),
            "-c".into(),
            "printf kithscope-acceptance-exec".into(),
        ]),
        tty: false,
        stdin: false,
    });
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = terminal.events.recv().await {
            match event {
                TerminalEvent::Stdout(bytes) => output.extend(bytes),
                TerminalEvent::Exit { success, .. } => assert!(success),
                TerminalEvent::Error(error) => panic!("owned exec failed: {:?}", error.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("kithscope-acceptance-exec")
    );
    let mut attach = connection.terminal(TerminalRequest {
        target: session.clone(),
        mode: TerminalMode::Attach,
        tty: false,
        stdin: false,
    });
    let mut attached_output = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match attach.events.recv().await.unwrap() {
                TerminalEvent::Stdout(bytes) => {
                    attached_output.extend(bytes);
                    if String::from_utf8_lossy(&attached_output)
                        .contains("kithscope-acceptance-current")
                    {
                        break;
                    }
                }
                TerminalEvent::Error(error) => panic!("owned attach failed: {:?}", error.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    drop(attach);
    let mut tty = connection.terminal(TerminalRequest {
        target: session.clone(),
        mode: TerminalMode::Exec(vec![
            "sh".into(),
            "-c".into(),
            // The arm64 busybox 1.29 fixture's `read` builtin segfaults (exit
            // 139); `head` reads the one line instead.
            "head -n 1".into(),
        ]),
        tty: true,
        stdin: true,
    });
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match tty.events.recv().await.unwrap() {
                TerminalEvent::Connected => break,
                TerminalEvent::Error(error) => panic!("owned TTY failed: {:?}", error.kind),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    tty.send(TerminalInput::Resize {
        width: 80,
        height: 24,
    })
    .await
    .unwrap();
    tty.send(TerminalInput::Bytes(
        b"kithscope-acceptance-stdin\n".to_vec(),
    ))
    .await
    .unwrap();
    let mut tty_output = Vec::new();
    let mut tty_success = false;
    let mut tty_exit_seen = false;
    let mut tty_code = None;
    let mut tty_end = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = tty.events.recv().await {
            match event {
                TerminalEvent::Stdout(bytes) => tty_output.extend(bytes),
                TerminalEvent::Exit { success, code } => {
                    tty_success = success;
                    tty_code = code;
                    tty_exit_seen = true;
                }
                TerminalEvent::End => tty_end = true,
                TerminalEvent::Error(error) => {
                    panic!("owned resize/stdin failed: {:?}", error.kind)
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    println!(
        "main TTY evidence: stdout_bytes={} marker={} exit_seen={} success={} code={:?} end={}",
        tty_output.len(),
        String::from_utf8_lossy(&tty_output).contains("kithscope-acceptance-stdin"),
        tty_exit_seen,
        tty_success,
        tty_code,
        tty_end
    );
    assert!(
        tty_exit_seen
            && tty_success
            && String::from_utf8_lossy(&tty_output).contains("kithscope-acceptance-stdin")
    );
    let service = service.unwrap();
    let resolved = connection
        .resolve_forward(
            sessions::SessionResource {
                stamp: service.stamp.clone(),
                api_version: service.resource.api_version(),
                kind: service.resource.kind.clone(),
                namespace: guard.identity.namespace.clone(),
                name: service.name.clone(),
                uid: service.uid.clone(),
            },
            sessions::PortChoice::Name("http".into()),
        )
        .await
        .unwrap();
    assert_eq!(resolved.pod.target.uid, pod.uid);
    assert_eq!(resolved.port, 8080);
    let forward = connection
        .forward(resolved.pod, resolved.port, 0)
        .await
        .unwrap();
    assert!(forward.local.ip().is_loopback());
    let address = forward.local;
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.write_all(b"GET / HTTP/1.0\r\n\r\n").await.unwrap();
    let mut response = [0; 4096];
    let count = tokio::time::timeout(Duration::from_secs(20), socket.read(&mut response))
        .await
        .unwrap()
        .unwrap();
    assert!(response[..count].starts_with(b"HTTP/1."));
    drop(socket);
    drop(forward);
    drop(terminal);
    drop(tty);
    tokio::time::timeout(Duration::from_secs(5), async {
        while connection.log_streams.available_permits() != 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
    println!(
        "actual owned scale/restart/rollout/CronJob/current+previous logs/search/export/reconnect/exec/attach/TTYinput+resize/loopbackforward passed; cleanup remains explicit harness operation"
    );
}
// Test-policy parser only; production continues forwarding the original bytes.
// Sources (selected Helm3.22.1 embeds client-go/API v0.37.1; field numbers verified):
// https://raw.githubusercontent.com/kubernetes/apimachinery/v0.37.1/pkg/runtime/generated.proto
// https://raw.githubusercontent.com/kubernetes/apimachinery/v0.37.1/pkg/apis/meta/v1/generated.proto
// https://raw.githubusercontent.com/kubernetes/api/v0.37.1/core/v1/generated.proto
// Unknown: typeMeta=1/raw=2/encoding=3/contentType=4. TypeMeta: apiVersion=1/kind=2.
// ObjectMeta: name=1/namespace=3/uid=5/resourceVersion=6/labels=11/annotations=12.
// Secret: metadata=1/data=2/type=3/stringData=4/immutable=5.
// ConfigMap: metadata=1/data=2/binaryData=3/immutable=4.
// DeleteOptions: grace=1/preconditions=2/orphan=3/propagation=4/dryRun=5/unsafe=6.
// Preconditions: uid=1/resourceVersion=2.
// This deliberately supports a small known test shape. Unrecognized/duplicate
// fields, owner/finalizer/deletion metadata and unsupported encodings are refused,
// not silently dropped while forwarding bytes the policy did not understand.

#[derive(Clone, Copy)]
enum PolicyWire<'a> {
    Bytes(&'a [u8]),
    Varint(u64),
}
fn policy_varint(bytes: &[u8], at: &mut usize) -> Result<u64, Error> {
    let mut value = 0_u64;
    for shift in (0..70).step_by(7) {
        let byte = *bytes.get(*at).ok_or_else(refused)?;
        *at += 1;
        if shift == 63 && byte > 1 {
            return Err(refused());
        }
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            if shift > 0 && byte == 0 {
                return Err(refused());
            }
            return Ok(value);
        }
    }
    Err(refused())
}
fn policy_fields(bytes: &[u8]) -> Result<Vec<(u32, PolicyWire<'_>)>, Error> {
    if bytes.len() > operations::MAX_OPERATION_BYTES {
        return Err(refused());
    }
    let mut at = 0;
    let mut fields = Vec::new();
    while at < bytes.len() {
        if fields.len() >= 4096 {
            return Err(refused());
        }
        let tag = policy_varint(bytes, &mut at)?;
        let number = u32::try_from(tag >> 3).map_err(|_| refused())?;
        if number == 0 || number > 0x1fff_ffff {
            return Err(refused());
        }
        let value = match tag & 7 {
            0 => PolicyWire::Varint(policy_varint(bytes, &mut at)?),
            2 => {
                let len = usize::try_from(policy_varint(bytes, &mut at)?).map_err(|_| refused())?;
                let end = at
                    .checked_add(len)
                    .filter(|end| *end <= bytes.len())
                    .ok_or_else(refused)?;
                let value = PolicyWire::Bytes(&bytes[at..end]);
                at = end;
                value
            }
            _ => return Err(refused()),
        };
        fields.push((number, value));
    }
    Ok(fields)
}
fn policy_bytes(value: PolicyWire<'_>) -> Result<&[u8], Error> {
    match value {
        PolicyWire::Bytes(bytes) => Ok(bytes),
        _ => Err(refused()),
    }
}
fn policy_text(value: PolicyWire<'_>) -> Result<String, Error> {
    let bytes = policy_bytes(value)?;
    if bytes.len() > 64 * 1024 {
        return Err(refused());
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| refused())
}
fn policy_bool(value: PolicyWire<'_>) -> Result<bool, Error> {
    match value {
        PolicyWire::Varint(0) => Ok(false),
        PolicyWire::Varint(1) => Ok(true),
        _ => Err(refused()),
    }
}
fn policy_once(seen: &mut BTreeSet<u32>, field: u32) -> Result<(), Error> {
    if !seen.insert(field) {
        return Err(refused());
    }
    Ok(())
}
fn policy_map_entry(bytes: &[u8], binary: bool) -> Result<(String, Value), Error> {
    use base64::Engine as _;
    let mut seen = BTreeSet::new();
    let mut key = None;
    let mut value = None;
    for (number, wire) in policy_fields(bytes)? {
        policy_once(&mut seen, number)?;
        match number {
            1 => {
                let text = policy_text(wire)?;
                if text.is_empty() || text.len() > 1024 {
                    return Err(refused());
                }
                key = Some(text)
            }
            2 => {
                value = Some(if binary {
                    Value::String(
                        base64::engine::general_purpose::STANDARD.encode(policy_bytes(wire)?),
                    )
                } else {
                    Value::String(policy_text(wire)?)
                })
            }
            _ => return Err(refused()),
        }
    }
    Ok((key.ok_or_else(refused)?, value.ok_or_else(refused)?))
}
fn policy_map_insert(
    map: &mut serde_json::Map<String, Value>,
    wire: PolicyWire<'_>,
    binary: bool,
) -> Result<(), Error> {
    if map.len() >= 256 {
        return Err(refused());
    }
    let (key, value) = policy_map_entry(policy_bytes(wire)?, binary)?;
    if map.insert(key, value).is_some() {
        return Err(refused());
    }
    Ok(())
}
fn policy_metadata(bytes: &[u8]) -> Result<Value, Error> {
    let mut seen = BTreeSet::new();
    let mut result = serde_json::Map::new();
    let mut labels = serde_json::Map::new();
    let mut annotations = serde_json::Map::new();
    for (number, wire) in policy_fields(bytes)? {
        if ![11, 12].contains(&number) {
            policy_once(&mut seen, number)?;
        }
        match number {
            1 | 3 | 5 | 6 => {
                let name = match number {
                    1 => "name",
                    3 => "namespace",
                    5 => "uid",
                    _ => "resourceVersion",
                };
                let text = policy_text(wire)?;
                if !text.is_empty() {
                    result.insert(name.into(), text.into());
                }
            }
            2 | 4 | 15 => {
                if !policy_bytes(wire)?.is_empty() {
                    return Err(refused());
                }
            }
            7 => {
                if !matches!(wire, PolicyWire::Varint(0)) {
                    return Err(refused());
                }
            }
            // Zero-value creationTime is emitted as an empty nested message by
            // generated Go serializers; nonempty server metadata isn't needed.
            8 | 9 => {
                if !policy_bytes(wire)?.is_empty() {
                    return Err(refused());
                }
            }
            11 => policy_map_insert(&mut labels, wire, false)?,
            12 => policy_map_insert(&mut annotations, wire, false)?,
            _ => return Err(refused()),
        }
    }
    if !labels.is_empty() {
        result.insert("labels".into(), labels.into());
    }
    if !annotations.is_empty() {
        result.insert("annotations".into(), annotations.into());
    }
    Ok(result.into())
}
fn policy_delete(bytes: &[u8]) -> Result<Value, Error> {
    let mut result = json!({"apiVersion":"v1","kind":"DeleteOptions"});
    let mut seen = BTreeSet::new();
    for (number, wire) in policy_fields(bytes)? {
        if number != 5 {
            policy_once(&mut seen, number)?;
        }
        match number {
            1 => match wire {
                PolicyWire::Varint(n) if n <= 30 => result["gracePeriodSeconds"] = n.into(),
                _ => return Err(refused()),
            },
            2 => {
                let mut conditions = json!({});
                let mut fields = BTreeSet::new();
                for (field, wire) in policy_fields(policy_bytes(wire)?)? {
                    policy_once(&mut fields, field)?;
                    let key = match field {
                        1 => "uid",
                        2 => "resourceVersion",
                        _ => return Err(refused()),
                    };
                    let value = policy_text(wire)?;
                    if value.is_empty() {
                        return Err(refused());
                    }
                    conditions[key] = value.into();
                }
                result["preconditions"] = conditions;
            }
            3 => result["orphanDependents"] = policy_bool(wire)?.into(),
            4 => {
                let policy = policy_text(wire)?;
                if !["Orphan", "Background", "Foreground"].contains(&policy.as_str()) {
                    return Err(refused());
                }
                result["propagationPolicy"] = policy.into();
            }
            5 => {
                let value = policy_text(wire)?;
                if value != "All" {
                    return Err(refused());
                }
                if result.get("dryRun").is_some() {
                    return Err(refused());
                }
                result["dryRun"] = json!([value]);
            }
            // Explicit false can be represented; dangerous true is always denied.
            6 => {
                if policy_bool(wire)? {
                    return Err(refused());
                }
            }
            _ => return Err(refused()),
        }
    }
    Ok(result)
}
fn decode_acceptance_protobuf(bytes: &[u8], expected_kind: &str) -> Result<Value, Error> {
    if bytes.len() > operations::MAX_OPERATION_BYTES
        || !bytes.starts_with(b"k8s\0")
        || !["Secret", "ConfigMap", "DeleteOptions"].contains(&expected_kind)
    {
        return Err(refused());
    }
    let mut seen = BTreeSet::new();
    let mut meta = None;
    let mut raw = None;
    for (field, wire) in policy_fields(&bytes[4..])? {
        policy_once(&mut seen, field)?;
        match field {
            1 => meta = Some(policy_bytes(wire)?),
            2 => raw = Some(policy_bytes(wire)?),
            3 => {
                if !policy_bytes(wire)?.is_empty() {
                    return Err(refused());
                }
            }
            4 => {
                let value = policy_text(wire)?;
                if !value.is_empty() && value != "application/vnd.kubernetes.protobuf" {
                    return Err(refused());
                }
            }
            _ => return Err(refused()),
        }
    }
    let mut type_seen = BTreeSet::new();
    let mut version = None;
    let mut kind = None;
    for (field, wire) in policy_fields(meta.ok_or_else(refused)?)? {
        policy_once(&mut type_seen, field)?;
        match field {
            1 => version = Some(policy_text(wire)?),
            2 => kind = Some(policy_text(wire)?),
            _ => return Err(refused()),
        }
    }
    if version.as_deref() != Some("v1") || kind.as_deref() != Some(expected_kind) {
        return Err(refused());
    }
    let raw = raw.ok_or_else(refused)?;
    if expected_kind == "DeleteOptions" {
        return policy_delete(raw);
    }
    let mut result = json!({"apiVersion":"v1","kind":expected_kind});
    let mut seen = BTreeSet::new();
    let mut data = serde_json::Map::new();
    let mut extra = serde_json::Map::new();
    for (field, wire) in policy_fields(raw)? {
        let map = field == 2
            || (expected_kind == "Secret" && field == 4)
            || (expected_kind == "ConfigMap" && field == 3);
        if !map {
            policy_once(&mut seen, field)?;
        }
        match (expected_kind, field) {
            (_, 1) => result["metadata"] = policy_metadata(policy_bytes(wire)?)?,
            (_, 2) => policy_map_insert(&mut data, wire, expected_kind == "Secret")?,
            ("Secret", 3) => result["type"] = policy_text(wire)?.into(),
            ("Secret", 4) => policy_map_insert(&mut extra, wire, false)?,
            ("ConfigMap", 3) => policy_map_insert(&mut extra, wire, true)?,
            ("Secret", 5) | ("ConfigMap", 4) => result["immutable"] = policy_bool(wire)?.into(),
            _ => return Err(refused()),
        }
    }
    if result.get("metadata").is_none() {
        return Err(refused());
    }
    if !data.is_empty() {
        result["data"] = data.into();
    }
    if !extra.is_empty() {
        result[if expected_kind == "Secret" {
            "stringData"
        } else {
            "binaryData"
        }] = extra.into();
    }
    Ok(result)
}

#[cfg(test)]
mod protobuf_policy_tests {
    use super::*;
    fn varint(mut value: u64) -> Vec<u8> {
        let mut result = Vec::new();
        while value >= 128 {
            result.push(value as u8 | 128);
            value >>= 7;
        }
        result.push(value as u8);
        result
    }
    fn field(number: u32, value: &[u8]) -> Vec<u8> {
        [
            varint(u64::from(number) << 3 | 2),
            varint(value.len() as u64),
            value.to_vec(),
        ]
        .concat()
    }
    fn scalar(number: u32, value: u64) -> Vec<u8> {
        [varint(u64::from(number) << 3), varint(value)].concat()
    }
    fn envelope(kind: &str, body: &[u8]) -> Vec<u8> {
        [
            b"k8s\0".to_vec(),
            field(1, &[field(1, b"v1"), field(2, kind.as_bytes())].concat()),
            field(2, body),
        ]
        .concat()
    }
    fn metadata() -> Vec<u8> {
        [
            field(1, b"sh.helm.release.v1.kithscope-acceptance.v1"),
            field(3, b"kithscope-backend-acceptance-run"),
            field(5, b"original-uid"),
            field(6, b"opaque-rv"),
            field(11, &[field(1, b"owner"), field(2, b"helm")].concat()),
        ]
        .concat()
    }
    fn secret(meta: &[u8]) -> Vec<u8> {
        [
            field(1, meta),
            field(
                2,
                &[field(1, b"release"), field(2, b"\xff\0private")].concat(),
            ),
            field(3, b"helm.sh/release.v1"),
        ]
        .concat()
    }
    #[test]
    fn policy_decodes_exact_original_secret_uid_version_and_binary_data_without_mutating_bytes() {
        let bytes = envelope("Secret", &secret(&metadata()));
        let original = bytes.clone();
        let parsed = decode_acceptance_protobuf(&bytes, "Secret").unwrap();
        assert_eq!(parsed["metadata"]["uid"], "original-uid");
        assert_eq!(parsed["metadata"]["resourceVersion"], "opaque-rv");
        assert_eq!(parsed["type"], "helm.sh/release.v1");
        assert_eq!(parsed["data"]["release"], "/wBwcml2YXRl");
        assert_eq!(bytes, original);
    }
    #[test]
    fn policy_rejects_duplicate_identity_truncation_overflow_wrong_type_and_unsafe_metadata() {
        let good = envelope("Secret", &secret(&metadata()));
        for end in 0..good.len() {
            assert!(decode_acceptance_protobuf(&good[..end], "Secret").is_err());
        }
        let duplicate = [metadata(), field(5, b"replacement-uid")].concat();
        assert!(
            decode_acceptance_protobuf(&envelope("Secret", &secret(&duplicate)), "Secret").is_err()
        );
        for unsafe_field in [9, 10, 13, 14, 17] {
            let mut meta = metadata();
            meta.extend(field(unsafe_field, b"unsafe"));
            assert!(
                decode_acceptance_protobuf(&envelope("Secret", &secret(&meta)), "Secret").is_err()
            );
        }
        assert!(
            decode_acceptance_protobuf(&envelope("ConfigMap", &secret(&metadata())), "Secret")
                .is_err()
        );
        assert!(
            decode_acceptance_protobuf(&[b"k8s\0".as_slice(), &[0xff; 11]].concat(), "Secret")
                .is_err()
        );
        let mut trailing = good.clone();
        trailing.extend(field(100, b"unknown"));
        assert!(decode_acceptance_protobuf(&trailing, "Secret").is_err());
        let mut encoded = good;
        encoded.extend(field(3, b"gzip"));
        assert!(decode_acceptance_protobuf(&encoded, "Secret").is_err());
    }
    #[test]
    fn policy_delete_preserves_preconditions_and_denies_unsafe_or_duplicate_fields() {
        let body = [
            field(2, &[field(1, b"uid"), field(2, b"version")].concat()),
            field(4, b"Orphan"),
        ]
        .concat();
        let parsed =
            decode_acceptance_protobuf(&envelope("DeleteOptions", &body), "DeleteOptions").unwrap();
        assert_eq!(
            parsed["preconditions"],
            json!({"uid":"uid","resourceVersion":"version"})
        );
        assert_eq!(parsed["propagationPolicy"], "Orphan");
        for bad in [
            scalar(6, 1),
            field(4, b"Background"),
            field(2, &field(1, b"other")),
        ] {
            assert!(
                decode_acceptance_protobuf(
                    &envelope("DeleteOptions", &[body.clone(), bad].concat()),
                    "DeleteOptions"
                )
                .is_err()
            );
        }
    }
}

fn policy_no_directives(value: &Value) -> Result<(), Error> {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if key.starts_with('$') {
                    return Err(refused());
                }
                policy_no_directives(value)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                policy_no_directives(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn policy_merge(value: &mut Value, patch: &Value) {
    if let Some(fields) = patch.as_object() {
        if !value.is_object() {
            *value = json!({});
        }
        let object = value.as_object_mut().unwrap();
        for (key, patch) in fields {
            if patch.is_null() {
                object.remove(key);
            } else {
                policy_merge(object.entry(key).or_insert(Value::Null), patch);
            }
        }
    } else {
        *value = patch.clone();
    }
}

struct ChartDirectory(PathBuf);
impl Drop for ChartDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn chart_archive(identity: &RunIdentity) -> ChartDirectory {
    let mut random = [0; 16];
    getrandom::fill(&mut random).unwrap();
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let directory =
        ChartDirectory(std::env::temp_dir().join(format!("kithscope-guard-chart-{suffix}")));
    std::fs::create_dir(&directory.0).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::create_dir(directory.0.join("fixture")).unwrap();
    std::fs::create_dir(directory.0.join("fixture/templates")).unwrap();
    std::fs::write(
        directory.0.join("fixture/Chart.yaml"),
        "apiVersion: v2\nname: fixture\nversion: 1.0.0\n",
    )
    .unwrap();
    let template = format!(
        "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fixture-helm-configmap\n  namespace: {}\n  labels:\n    '{}': '{}'\n    '{}': '{}'\ndata:\n  value: '{{{{ .Values.value }}}}'\n",
        identity.namespace,
        OWNER,
        uuid(),
        RUN,
        identity.run
    );
    std::fs::write(
        directory.0.join("fixture/templates/configmap.yaml"),
        template,
    )
    .unwrap();
    let status=std::process::Command::new("python3").args(["-c","import sys,tarfile; from pathlib import Path; p=Path(sys.argv[1]); t=tarfile.open(p/'fixture-1.0.0.tgz','w:gz'); t.add(p/'fixture',arcname='fixture'); t.close()"]).arg(&directory.0).status().unwrap();
    assert!(status.success());
    directory
}
async fn helm_lifecycle(connection: Connection, identity: &RunIdentity) {
    use crate::ecosystem::helm::real_helm_tests::{owned_helm_executable, second_helm};
    use crate::ecosystem::helm::{HelmOperation, HelmService};
    let service = HelmService::new(connection.clone(), owned_helm_executable().await)
        .await
        .unwrap();
    let second = match second_helm().await {
        Some(executable) => Some(HelmService::new(connection, executable).await.unwrap()),
        None => None,
    };
    let directory = chart_archive(identity);
    let chart = service
        .import_chart(directory.0.join("fixture-1.0.0.tgz"))
        .await
        .unwrap();
    for operation in [
        HelmOperation::Install {
            chart: chart.clone(),
            values: "value: first\n".into(),
        },
        HelmOperation::Upgrade {
            chart: chart.clone(),
            values: "value: second\n".into(),
        },
        HelmOperation::Rollback { revision: 1 },
        HelmOperation::Uninstall {
            keep_history: false,
        },
    ] {
        let later = matches!(
            operation,
            HelmOperation::Rollback { .. } | HelmOperation::Uninstall { .. }
        );
        let service = if later {
            second.as_ref().unwrap_or(&service)
        } else {
            &service
        };
        if matches!(operation, HelmOperation::Uninstall { .. }) {
            // The reads the Helm releases page uses, on the rolled-back release.
            let listed = service.list(Some(&identity.namespace)).await.unwrap();
            assert_eq!(listed[0]["name"], RELEASE, "{listed}");
            let details = service.details(&identity.namespace, RELEASE).await.unwrap();
            assert_eq!(details["info"]["status"], "deployed", "{details}");
            let history = service.history(&identity.namespace, RELEASE).await.unwrap();
            assert_eq!(history.as_array().unwrap().len(), 3, "{history}");
            let values = service
                .values(&identity.namespace, RELEASE, None)
                .await
                .unwrap();
            assert!(values.contains("value: first"), "{values}");
            let all = service
                .all_values(&identity.namespace, RELEASE)
                .await
                .unwrap();
            assert!(all.contains("value: first"), "{all}");
            let manifest = service
                .manifests(&identity.namespace, RELEASE, None)
                .await
                .unwrap();
            assert!(manifest.contains("kind: ConfigMap"), "{manifest}");
        }
        let preview = service
            .prepare(&identity.namespace, RELEASE, operation)
            .await
            .unwrap();
        preview.apply().await.unwrap();
        assert!(preview.apply().await.is_err());
    }
    assert_eq!(
        service.list(Some(&identity.namespace)).await.unwrap(),
        json!([])
    );
}
#[tokio::test]
#[ignore = "OWNED SYNTHETIC ENGINE ONLY: requires explicit checksum-reviewed .tools Helm3; no cluster access"]
async fn owned_helm_acceptance_policy_fixture_roundtrip() {
    let (original, _calls) = crate::ecosystem::helm::real_helm_tests::fixture();
    let identity = RunIdentity::new("offline", "namespace-original", &cluster_context()).unwrap();
    let ns = json!({"apiVersion":"v1","kind":"Namespace","metadata":{"name":identity.namespace,"uid":identity.namespace_uid,"labels":{OWNER:uuid(),RUN:identity.run}}});
    let api = original.client.clone();
    let namespace = identity.namespace.clone();
    let client = Client::new(
        tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let api = api.clone();
            let ns = ns.clone();
            let namespace = namespace.clone();
            async move {
                if request.method() == http::Method::GET
                    && request.uri().path() == format!("/api/v1/namespaces/{namespace}")
                {
                    return Ok(http::Response::new(kube::client::Body::from(
                        serde_json::to_vec(&ns).unwrap(),
                    )));
                }
                api.send(request).await
            }
        }),
        &identity.namespace,
    );
    let guard = Guard {
        identity: identity.clone(),
        raw: client,
        claims: Arc::new(Mutex::new(Claims::default())),
        live: false,
    };
    helm_lifecycle(guard.wrap(original), &identity).await;
    let claims = guard.claims.lock().unwrap();
    assert_eq!(claims.uids.len(), 4);
    assert!(claims.conditioned_helm_requests >= 3);
    assert!(claims.writes >= 8);
}
#[tokio::test]
#[ignore = "LIVE HELM WRITES: explicit approved UUID/run, ready ownership/cleanup harness and checksum-reviewed .tools Helm3 required"]
async fn owned_backend_acceptance_helm_lifecycle() {
    let (connection, guard) = live()
        .await
        .expect("live prerequisites refused before writes");
    helm_lifecycle(connection, &guard.identity).await;
    println!(
        "actual owned Helm install/upgrade/rollback/uninstall passed through test-only perwrite UID/RV ownership policy; this does not prove unaugmented production Helm race semantics"
    );
}

#[test]
fn acceptance_guard_workloads_reject_node_privileges_unbounded_jobs_and_foreign_selectors() {
    let identity = RunIdentity::new("offline", "namespace-original", &cluster_context()).unwrap();
    let route = Route {
        version: "v1".into(),
        kind: "Pod".into(),
        plural: "pods".into(),
        name: Some("fixture-pod".into()),
        sub: None,
    };
    let safe = workload(&identity, "Pod");
    assert!(validate_bounded_object(&route, &safe).is_ok());
    for (pointer, value) in [
        ("/spec/containers/0/securityContext/privileged", json!(true)),
        ("/spec/containers/0/securityContext/runAsUser", json!(0)),
        (
            "/spec/containers/0/securityContext/capabilities/add",
            json!(["NET_ADMIN"]),
        ),
        (
            "/spec/containers/0/ports",
            json!([{"containerPort":8080,"hostPort":8080}]),
        ),
        (
            "/spec/volumes",
            json!([{"name":"host","hostPath":{"path":"/"}}]),
        ),
    ] {
        let mut changed = safe.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        changed
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), value);
        assert!(validate_bounded_object(&route, &changed).is_err());
    }
    for kind in ["CronJob", "Service", "PodDisruptionBudget"] {
        let mut value = workload(&identity, kind);
        let (_, _, plural) = TYPES.iter().find(|(_, k, _)| *k == kind).unwrap();
        let route = Route {
            version: value["apiVersion"].as_str().unwrap().into(),
            kind: kind.into(),
            plural: (*plural).into(),
            name: Some(value["metadata"]["name"].as_str().unwrap().into()),
            sub: None,
        };
        assert!(validate_bounded_object(&route, &value).is_ok());
        if kind == "CronJob" {
            value["spec"]["suspend"] = json!(false);
        } else if kind == "Service" {
            value["spec"]["selector"] = json!({"foreign":"true"});
        } else {
            value["spec"]["selector"]["matchLabels"] = json!({"foreign":"true"});
        }
        assert!(validate_bounded_object(&route, &value).is_err());
    }
}

#[tokio::test]
async fn acceptance_guard_helm_conditions_replacement_races_and_denies_foreign_storage_labels() {
    let (mut guard, _requests, stored, _) = offline();
    let mut current = object(&guard.identity, "ConfigMap");
    current["metadata"]["name"] = json!("fixture-helm-configmap");
    current["metadata"]["uid"] = json!("old-uid");
    current["metadata"]["resourceVersion"] = json!("old-rv");
    *stored.lock().unwrap() = Some(current);
    guard
        .claims
        .lock()
        .unwrap()
        .uids
        .insert("ConfigMap/fixture-helm-configmap".into(), "old-uid".into());
    let base = guard.raw.clone();
    let replaced = stored.clone();
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = writes.clone();
    guard.raw = Client::new(
        tower::service_fn(move |request: http::Request<kube::client::Body>| {
            let base = base.clone();
            let replaced = replaced.clone();
            let seen = seen.clone();
            async move {
                if request.method() == http::Method::PATCH {
                    let body: Value = serde_json::from_slice(
                        &request.into_body().collect().await.unwrap().to_bytes(),
                    )
                    .unwrap();
                    assert_eq!(body["metadata"]["uid"], "old-uid");
                    assert_eq!(body["metadata"]["resourceVersion"], "old-rv");
                    let mut current = replaced.lock().unwrap();
                    current.as_mut().unwrap()["metadata"]["uid"] = json!("replacement-uid");
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    return Ok(http::Response::builder().status(409).body(kube::client::Body::from(serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Conflict","code":409})).unwrap())).unwrap());
                }
                base.send(request).await
            }
        }),
        "acceptance",
    );
    let path = format!(
        "/api/v1/namespaces/{}/configmaps/fixture-helm-configmap",
        guard.identity.namespace
    );
    let mut patch = request(
        http::Method::PATCH,
        path,
        json!({"data":{"value":"reviewed"}}),
    );
    patch.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/strategic-merge-patch+json"),
    );
    assert_eq!(guard.checked(patch).await.unwrap().status(), 409);
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        stored.lock().unwrap().as_ref().unwrap()["metadata"]["uid"],
        "replacement-uid"
    );
    assert!(
        stored.lock().unwrap().as_ref().unwrap()["data"]
            .get("value")
            .is_none()
    );
    let mut secret = json!({"apiVersion":"v1","kind":"Secret","type":"helm.sh/release.v1","metadata":{"name":"sh.helm.release.v1.kithscope-acceptance.v1","namespace":guard.identity.namespace,"labels":{"owner":"foreign","name":RELEASE}}});
    for wrong in ["owner", "name"] {
        secret["metadata"]["labels"]["owner"] = json!("helm");
        secret["metadata"]["labels"]["name"] = json!(RELEASE);
        secret["metadata"]["labels"][wrong] = json!("foreign");
        assert!(
            guard
                .checked(request(
                    http::Method::POST,
                    format!("/api/v1/namespaces/{}/secrets", guard.identity.namespace),
                    secret.clone()
                ))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn acceptance_guard_rejects_unsafe_json_delete_even_with_exact_preconditions() {
    for helm in [false, true] {
        let (guard, requests, stored, _) = offline();
        let name = if helm {
            "fixture-helm-configmap"
        } else {
            "fixture-configmap"
        };
        let mut value = object(&guard.identity, "ConfigMap");
        value["metadata"]["name"] = json!(name);
        value["metadata"]["uid"] = json!("original");
        value["metadata"]["resourceVersion"] = json!("rv");
        *stored.lock().unwrap() = Some(value);
        guard
            .claims
            .lock()
            .unwrap()
            .uids
            .insert(format!("ConfigMap/{name}"), "original".into());
        let path = format!(
            "/api/v1/namespaces/{}/configmaps/{name}",
            guard.identity.namespace
        );
        for extra in [
            json!({"ignoreStoreReadErrorWithClusterBreakingPotential":true}),
            json!({"ignoreStoreReadErrorWithClusterBreakingPotential":false}),
            json!({"unrecognized":"unsafe"}),
        ] {
            let mut options = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":"original","resourceVersion":"rv"},"propagationPolicy":"Orphan"});
            options
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(
                guard
                    .checked(request(http::Method::DELETE, path.clone(), options))
                    .await
                    .is_err()
            );
        }
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .all(|(method, _)| method == "GET")
        );
    }
}

#[tokio::test]
async fn acceptance_guard_revision_reads_require_fresh_owned_parent_and_never_allow_writes() {
    for (kind, plural, parent_kind) in [
        ("ReplicaSet", "replicasets", "Deployment"),
        ("ControllerRevision", "controllerrevisions", "StatefulSet"),
    ] {
        let (mut guard, requests, stored, _) = offline();
        let mut parent = object(&guard.identity, parent_kind);
        parent["metadata"]["uid"] = json!("parent-original");
        parent["metadata"]["resourceVersion"] = json!("parent-rv");
        *stored.lock().unwrap() = Some(parent.clone());
        guard.claims.lock().unwrap().uids.insert(
            format!("{parent_kind}/fixture-{}", parent_kind.to_lowercase()),
            "parent-original".into(),
        );
        let mut revision = object(&guard.identity, "ConfigMap");
        revision["apiVersion"] = json!("apps/v1");
        revision["kind"] = json!(kind);
        revision["metadata"]["name"] = json!("owned-revision");
        revision["metadata"]["uid"] = json!("revision-original");
        revision["metadata"]["resourceVersion"] = json!("revision-rv");
        revision["metadata"]["ownerReferences"] = json!([{"apiVersion":"apps/v1","kind":parent_kind,"name":format!("fixture-{}",parent_kind.to_lowercase()),"uid":"parent-original","controller":true}]);
        let revision = Arc::new(Mutex::new(revision));
        let reply = revision.clone();
        let base = guard.raw.clone();
        let prefix = format!(
            "/apis/apps/v1/namespaces/{}/{plural}",
            guard.identity.namespace
        );
        let watched = prefix.clone();
        guard.raw = Client::new(
            tower::service_fn(move |request: http::Request<kube::client::Body>| {
                let reply = reply.clone();
                let base = base.clone();
                let watched = watched.clone();
                async move {
                    if request.uri().path().starts_with(&watched) {
                        assert_eq!(request.method(), http::Method::GET);
                        let object = reply.lock().unwrap().clone();
                        let value = if request.uri().path() == watched {
                            json!({"apiVersion":"apps/v1","kind":format!("{kind}List"),"metadata":{"resourceVersion":"list-rv"},"items":[object]})
                        } else {
                            object
                        };
                        return Ok(http::Response::new(kube::client::Body::from(
                            serde_json::to_vec(&value).unwrap(),
                        )));
                    }
                    base.send(request).await
                }
            }),
            "acceptance",
        );
        for path in [&prefix, &format!("{prefix}/owned-revision")] {
            assert!(
                guard
                    .checked(request(http::Method::GET, path.clone(), Value::Null))
                    .await
                    .is_ok()
            );
        }
        assert!(
            guard
                .checked(request(http::Method::POST, prefix.clone(), json!({})))
                .await
                .is_err()
        );
        assert!(
            guard
                .checked(request(
                    http::Method::GET,
                    format!("{prefix}/owned-revision/status"),
                    Value::Null
                ))
                .await
                .is_err()
        );
        assert!(
            guard
                .checked(request(
                    http::Method::GET,
                    format!("{prefix}?watch=true"),
                    Value::Null
                ))
                .await
                .is_err()
        );
        revision.lock().unwrap()["metadata"]["ownerReferences"][0]["uid"] = json!("foreign");
        assert!(
            guard
                .checked(request(http::Method::GET, prefix.clone(), Value::Null))
                .await
                .is_err()
        );
        revision.lock().unwrap()["metadata"]["ownerReferences"][0]["uid"] =
            json!("parent-original");
        stored.lock().unwrap().as_mut().unwrap()["metadata"]["uid"] = json!("replacement-parent");
        assert!(
            guard
                .checked(request(http::Method::GET, prefix, Value::Null))
                .await
                .is_err()
        );
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .all(|(method, _)| method == "GET")
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acceptance_harness_calls_serialize_across_clones_even_after_waiter_cancellation() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let identity = RunIdentity::new("offline", "namespace-original", &cluster_context()).unwrap();
    let active = Arc::new(AtomicUsize::new(0));
    let maximum = Arc::new(AtomicUsize::new(0));
    let (entered, entering) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let first = identity.clone();
    let current = active.clone();
    let peak = maximum.clone();
    let caller = tokio::spawn(async move {
        first
            .serialized_harness_work(move || {
                let count = current.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(count, Ordering::SeqCst);
                entered.send(()).unwrap();
                released.recv().unwrap();
                current.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), entering)
        .await
        .unwrap()
        .unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    assert!(
        identity.harness_calls.try_lock().is_err(),
        "actual worker retains serialization after async waiter cancellation"
    );
    let (second_entered, mut second_entering) = tokio::sync::oneshot::channel();
    let second = identity.clone();
    let current = active.clone();
    let peak = maximum.clone();
    let queued = tokio::spawn(async move {
        second
            .serialized_harness_work(move || {
                let count = current.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(count, Ordering::SeqCst);
                second_entered.send(()).unwrap();
                current.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut second_entering)
            .await
            .is_err(),
        "cloned identity must not start a second journal subprocess"
    );
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), second_entering)
        .await
        .unwrap()
        .unwrap();
    queued.await.unwrap().unwrap();
    assert_eq!(maximum.load(Ordering::SeqCst), 1);
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert!(identity.harness_calls.try_lock().is_ok());
}

// No creation/adoption: guard-resource reloads and checks the originally claimed
// durable Pod UID, then the original Rust transport independently checks it.
async fn original_claimed_resource(
    connection: &Connection,
    guard: &Guard,
    kind: &str,
) -> Result<ResourceTarget, Error> {
    if !["Pod", "Service"].contains(&kind) {
        return Err(refused());
    }
    let name = format!("fixture-{}", kind.to_lowercase());
    let recorded = guard
        .identity
        .harness("guard-resource", Some((kind, &name, "")))
        .await?;
    if recorded["verified"] != true || recorded["kind"] != kind || recorded["name"] != name {
        return Err(refused());
    }
    let uid = recorded["uid"]
        .as_str()
        .filter(|uid| !uid.is_empty())
        .ok_or_else(refused)?;
    let (_, _, plural) = TYPES
        .iter()
        .find(|(_, candidate, _)| *candidate == kind)
        .ok_or_else(refused)?;
    let path = format!(
        "/api/v1/namespaces/{}/{plural}/{name}",
        guard.identity.namespace
    );
    let route = Route::parse(&guard.identity, &path)?;
    let object = guard.get(&path).await?;
    if !owned_resource(&guard.identity, &route, &object) || object["metadata"]["uid"] != uid {
        return Err(refused());
    }
    let mut claims = guard.claims.lock().map_err(|_| refused())?;
    if claims
        .uids
        .get(&route.key())
        .is_some_and(|original| original != uid)
    {
        return Err(refused());
    }
    claims.uids.insert(route.key(), uid.to_owned());
    Ok(target(connection, route.resource(), &object))
}

#[tokio::test]
#[ignore = "LIVE SESSION OBSERVATION ONLY: explicit approved same run and originally claimed Pod UID required; never creates or adopts a resource"]
async fn owned_backend_acceptance_observed_terminal_resize() {
    use crate::sessions::{TerminalEvent, TerminalInput, TerminalMode, TerminalRequest};
    let (connection, guard) = live()
        .await
        .expect("verified original run prerequisites required");
    let pod = original_claimed_resource(&connection, &guard, "Pod")
        .await
        .expect("original durable Pod UID must still exist");
    let pod = sessions::PodSessionTarget {
        target: Target {
            stamp: pod.stamp,
            kind: Kind::Pods,
            namespace: guard.identity.namespace.clone(),
            name: pod.name,
            uid: pod.uid,
        },
        container: "app".into(),
    };
    // Each probe follows a remote response, so resize delivery is observed rather
    // than inferred from queue admission or a fixed sleep. The command is bounded
    // to32 probes and only reports stty dimensions from this new original-Pod TTY.
    let command = r#"initial=$(stty size) || exit 41
printf 'KITHSCOPE_SIZE_INITIAL=%s\n' "$initial"
printf 'KITHSCOPE_SIZE_READY\n'
i=0
while [ "$i" -lt 32 ]; do
  probe=$(head -n 1) || exit 42
  size=$(stty size) || exit 43
  if [ "$size" = '37 101' ]; then
    printf 'KITHSCOPE_SIZE_CONFIRMED_37x101\n'
    exit 0
  fi
  printf 'KITHSCOPE_SIZE_WAIT\n'
  i=$((i + 1))
done
exit 44"#;
    let mut terminal = connection.terminal(TerminalRequest {
        target: pod,
        mode: TerminalMode::Exec(vec!["sh".into(), "-c".into(), command.into()]),
        tty: true,
        stdin: true,
    });
    let mut output = Vec::new();
    let mut probes = 0_usize;
    let mut confirmed = false;
    let mut exited = false;
    let mut exit_success = false;
    let mut exit_code = None;
    let mut ended = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = terminal.events.recv().await {
            match event {
                TerminalEvent::Stdout(bytes) => {
                    assert!(output.len() + bytes.len() <= 32 * 1024, "resize observation output exceeded its bound");
                    output.extend(bytes);
                    let text = String::from_utf8_lossy(&output);
                    if probes == 0 && text.contains("KITHSCOPE_SIZE_READY") {
                        let initial = text.lines().find_map(|line| line.strip_prefix("KITHSCOPE_SIZE_INITIAL=")).expect("remote TTY reported its initial dimensions");
                        assert_ne!(initial.trim(), "37 101", "requested dimensions must differ from the observed initial TTY");
                        terminal.send(TerminalInput::Resize { width: 101, height: 37 }).await.unwrap();
                        terminal.send(TerminalInput::Bytes(b"kithscope-resize-probe\n".to_vec())).await.unwrap();
                        probes = 1;
                    }
                    confirmed |= text.contains("KITHSCOPE_SIZE_CONFIRMED_37x101");
                    if probes > 0 && !confirmed && text.matches("KITHSCOPE_SIZE_WAIT").count() >= probes {
                        assert!(probes < 32, "remote TTY never observed the requested dimensions");
                        terminal.send(TerminalInput::Bytes(b"kithscope-resize-probe\n".to_vec())).await.unwrap();
                        probes += 1;
                    }
                }
                TerminalEvent::Exit { success, code } => { exit_success = success; exit_code = code; exited = true; }
                TerminalEvent::End=>ended=true,
                TerminalEvent::Error(error) => panic!("original-Pod resize session failed: kind={:?}, stdout_bytes={}, ready={}, probes={}, confirmed={}, exit_seen={}, success={}, code={:?}, end={}", error.kind, output.len(), String::from_utf8_lossy(&output).contains("KITHSCOPE_SIZE_READY"), probes, confirmed, exited,exit_success,exit_code,ended),
                _ => {}
            }
        }
    }).await.expect("remote resize observation timed out");
    println!(
        "resize evidence: stdout_bytes={} probes={} confirmed={} exit_seen={} exit_success={} exit_code={:?} end={}",
        output.len(),
        probes,
        confirmed,
        exited,
        exit_success,
        exit_code,
        ended
    );
    assert!(
        confirmed && exited && exit_success && probes > 0,
        "remote stty must confirm101x37 and exit successfully"
    );
    drop(terminal);
    tokio::time::timeout(Duration::from_secs(5), async {
        while connection.log_streams.available_permits() != 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    println!(
        "original durable Pod UID retained; remote stty observed101x37 after explicit resize; successful exit and session permit cleanup observed"
    );
}

#[tokio::test]
#[ignore = "LIVE SESSION OBSERVATION ONLY: explicit approved same run and originally claimed Pod/Service UIDs required; never creates or adopts a resource"]
async fn owned_backend_acceptance_retained_service_forward() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt};
    let (connection, guard) = live()
        .await
        .expect("verified original run prerequisites required");
    let metrics = connection
        .metrics(false, Some(&guard.identity.namespace), 1, 120)
        .await;
    println!(
        "run namespace admin Pod metrics: state={:?} resources={}",
        metrics.state,
        metrics.resources.len()
    );
    if matches!(
        metrics.state,
        metrics::MetricState::Missing | metrics::MetricState::Denied | metrics::MetricState::Failed
    ) {
        assert!(metrics.resources.is_empty());
    }
    let pod = original_claimed_resource(&connection, &guard, "Pod")
        .await
        .expect("original durable Pod UID must still exist");
    let service = original_claimed_resource(&connection, &guard, "Service")
        .await
        .expect("original durable Service UID must still exist");
    let resolved = connection
        .resolve_forward(
            sessions::SessionResource {
                stamp: service.stamp,
                api_version: service.resource.api_version(),
                kind: service.resource.kind,
                namespace: guard.identity.namespace.clone(),
                name: service.name,
                uid: service.uid,
            },
            sessions::PortChoice::Name("http".into()),
        )
        .await
        .unwrap();
    assert_eq!(resolved.pod.target.uid, pod.uid);
    assert_eq!(resolved.port, 8080);
    let forward = connection
        .forward(resolved.pod, resolved.port, 0)
        .await
        .unwrap();
    let address = forward.local;
    assert!(address.ip().is_loopback());
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.write_all(b"GET / HTTP/1.0\r\n\r\n").await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !response.windows(2).any(|pair| pair == b"\r\n") {
            let mut bytes = [0; 512];
            let count = socket.read(&mut bytes).await.unwrap();
            assert!(count > 0, "forward closed before an HTTP status line");
            assert!(response.len() + count <= 4096);
            response.extend_from_slice(&bytes[..count]);
        }
    })
    .await
    .unwrap();
    assert!(response.starts_with(b"HTTP/1."));
    drop(socket);
    drop(forward);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if connection.log_streams.available_permits() == 8
                && tokio::net::TcpStream::connect(address).await.is_err()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    println!(
        "original durable Pod and Service UIDs retained; named-port loopback forwarding returned HTTP status; listener closed and all8 session permits returned"
    );
}

#[tokio::test]
#[ignore = "LIVE TERMINAL DIFFERENTIAL ONLY: explicit approved same run/original Pod UID; four bounded readonly commands, no new resources or fixture image changes"]
async fn owned_backend_acceptance_terminal_fixture_differential() {
    use sessions::{TerminalEvent, TerminalInput, TerminalMode, TerminalRequest};
    let (connection, guard) = live()
        .await
        .expect("verified original run prerequisites required");
    let pod = original_claimed_resource(&connection, &guard, "Pod")
        .await
        .expect("original durable Pod UID must still exist");
    let session = sessions::PodSessionTarget {
        target: Target {
            stamp: pod.stamp,
            kind: Kind::Pods,
            namespace: guard.identity.namespace.clone(),
            name: pod.name,
            uid: pod.uid,
        },
        container: "app".into(),
    };
    let no_read_resize = r#"initial=$(stty size) || exit 41
printf 'KITHSCOPE_STTY_INITIAL=%s\n' "$initial"
printf 'KITHSCOPE_STTY_READY\n'
i=0
while [ "$i" -lt 50 ]; do
  size=$(stty size) || exit 43
  if [ "$size" = '37 101' ]; then printf 'KITHSCOPE_STTY_CONFIRMED_37x101\n'; exit 0; fi
  sleep 0.1
  i=$((i + 1))
done
exit 44"#;
    let cases = [
        (
            "ash_read_tty_no_resize",
            true,
            vec![
                "sh",
                "-c",
                r#"printf 'KITHSCOPE_READ_READY\n'
read line
printf 'KITHSCOPE_READ_DONE=%s\n' "$line""#,
            ],
            "KITHSCOPE_READ_DONE=kithscope-ash-probe",
        ),
        ("cat_non_tty", false, vec!["cat"], "kithscope-cat-probe"),
        (
            "tr_tty_no_resize",
            true,
            vec!["tr", "a-z", "A-Z"],
            "KITHSCOPE-TR-PROBE",
        ),
        (
            "stty_resize_no_read",
            true,
            vec!["sh", "-c", no_read_resize],
            "KITHSCOPE_STTY_CONFIRMED_37x101",
        ),
    ];
    let mut observed = Vec::new();
    for (name, tty, command, marker) in cases {
        let mut terminal = connection.terminal(TerminalRequest {
            target: session.clone(),
            mode: TerminalMode::Exec(command.into_iter().map(str::to_owned).collect()),
            tty,
            stdin: true,
        });
        let mut output = Vec::new();
        let mut connected = false;
        let mut sent = false;
        let mut exit_seen = false;
        let mut success = false;
        let mut code = None;
        let mut ended = false;
        let mut error = None;
        let timed_out = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(event) = terminal.events.recv().await {
                match event {
                    TerminalEvent::Connected => {
                        connected = true;
                        let input = match name {
                            "cat_non_tty" => Some(b"kithscope-cat-probe\n".to_vec()),
                            "tr_tty_no_resize" => Some(b"kithscope-tr-probe\n\x04".to_vec()),
                            _ => None,
                        };
                        if let Some(input) = input {
                            if let Err(failure) = terminal.send(TerminalInput::Bytes(input)).await {
                                error = Some(failure.kind);
                                break;
                            }
                            sent = true;
                            if name == "cat_non_tty"
                                && let Err(failure) = terminal.send(TerminalInput::CloseStdin).await
                            {
                                error = Some(failure.kind);
                                break;
                            }
                        }
                    }
                    TerminalEvent::Stdout(bytes) => {
                        assert!(
                            output.len() + bytes.len() <= 32 * 1024,
                            "terminal differential output exceeded bound"
                        );
                        output.extend(bytes);
                        let text = String::from_utf8_lossy(&output);
                        if name == "ash_read_tty_no_resize"
                            && !sent
                            && text.contains("KITHSCOPE_READ_READY")
                        {
                            if let Err(failure) = terminal
                                .send(TerminalInput::Bytes(b"kithscope-ash-probe\n".to_vec()))
                                .await
                            {
                                error = Some(failure.kind);
                                break;
                            }
                            sent = true;
                        }
                        if name == "stty_resize_no_read"
                            && !sent
                            && text.contains("KITHSCOPE_STTY_READY")
                        {
                            let initial = text
                                .lines()
                                .find_map(|line| line.strip_prefix("KITHSCOPE_STTY_INITIAL="))
                                .expect("remote stty initial dimensions required");
                            assert_ne!(initial.trim(), "37 101");
                            if let Err(failure) = terminal
                                .send(TerminalInput::Resize {
                                    width: 101,
                                    height: 37,
                                })
                                .await
                            {
                                error = Some(failure.kind);
                                break;
                            }
                            sent = true;
                        }
                    }
                    TerminalEvent::Exit {
                        success: accepted,
                        code: exit_code,
                    } => {
                        exit_seen = true;
                        success = accepted;
                        code = exit_code;
                    }
                    TerminalEvent::End => ended = true,
                    TerminalEvent::Error(failure) => {
                        error = Some(failure.kind);
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .is_err();
        let marker_seen = String::from_utf8_lossy(&output).contains(marker);
        println!(
            "terminal differential: case={} connected={} action_sent={} stdout_bytes={} known_marker={} exit_seen={} success={} code={:?} end={} error_kind={:?} timed_out={}",
            name,
            connected,
            sent,
            output.len(),
            marker_seen,
            exit_seen,
            success,
            code,
            ended,
            error,
            timed_out
        );
        drop(terminal);
        tokio::time::timeout(Duration::from_secs(5), async {
            while connection.log_streams.available_permits() != 8 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        observed.push((
            name,
            exit_seen,
            success,
            marker_seen,
            error.is_none(),
            !timed_out,
        ));
    }
    // The ash case is diagnostic: retain its actual remote exit, including139,
    // while requiring independent stdin/TTY/remote-size controls to pass.
    for (name, exit_seen, success, marker_seen, no_error, finished) in observed {
        if name == "ash_read_tty_no_resize" {
            assert!(
                exit_seen && finished,
                "ash diagnostic must produce a factual remote exit"
            );
        } else {
            assert!(
                exit_seen && success && marker_seen && no_error && finished,
                "independent control failed: {name}"
            );
        }
    }
}
