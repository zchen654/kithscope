//! UID-checked owner, workload, network and configuration references.
use super::*;
use crate::dynamic::{DiscoverySnapshot, ResourceQuery, ResourceTarget, ResourceType};
use serde_json::Value;
use std::collections::BTreeSet;
mod group_refs;
mod lists;
#[derive(Clone, Debug)]
pub struct Relationship {
    /// Bounded facts from the same captured list; never an extra inspection request.
    pub summary: String,
    pub role: String,
    pub api_version: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    pub target: Option<ResourceTarget>,
    pub error: Option<Error>,
}
#[derive(Clone, Debug)]
pub struct Relationships {
    pub stamp: Stamp,
    pub references: Vec<Relationship>,
    pub incomplete: bool,
    /// Bounded observations from the same captured lists, not extra probes.
    pub observations: Vec<(String, String)>,
}
fn discovered(
    discovery: &DiscoverySnapshot,
    api_version: &str,
    kind: &str,
) -> Option<ResourceType> {
    discovery
        .resources
        .iter()
        .find(|resource| resource.api_version() == api_version && resource.kind == kind)
        .cloned()
}
fn ordinal(object: &Value, parent: &str) -> (u64, String) {
    let name = object["metadata"]["name"].as_str().unwrap_or("");
    (
        name.strip_prefix(parent)
            .and_then(|s| s.strip_prefix('-'))
            .and_then(|s| s.parse().ok())
            .unwrap_or(u64::MAX),
        name.to_string(),
    )
}
fn timestamp(value: &Value) -> Option<i128> {
    serde_json::from_value::<k8s_openapi::apimachinery::pkg::apis::meta::v1::Time>(value.clone())
        .ok()
        .map(|t| t.0.as_nanosecond())
}
fn created(object: &Value) -> Option<i128> {
    timestamp(&object["metadata"]["creationTimestamp"])
}
fn array_at<'a>(object: &'a Value, path: &str) -> &'a [Value] {
    object
        .pointer(path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn owned_by(object: &Value, parent: &ResourceTarget) -> bool {
    array_at(object, "/metadata/ownerReferences")
        .iter()
        .any(|owner| {
            owner["uid"].as_str() == Some(&parent.uid)
                && owner["name"].as_str() == Some(&parent.name)
                && owner["kind"].as_str() == Some(&parent.resource.kind)
                && owner["apiVersion"].as_str().is_some_and(|v| {
                    v.split_once('/').map_or("", |(group, _)| group) == parent.resource.group
                })
                && owner["controller"] == true
        })
}
fn bounded_summary(value: &str) -> String {
    crate::ellipsize(value, 2048)
}
fn listed_relation(
    parent: &ResourceTarget,
    resource: &ResourceType,
    object: &Value,
    role: &str,
) -> Option<Relationship> {
    let name = object["metadata"]["name"].as_str()?;
    let uid = object["metadata"]["uid"].as_str()?;
    let namespace = if resource.namespaced {
        Some(object["metadata"]["namespace"].as_str()?.to_owned())
    } else {
        None
    };
    let target = ResourceTarget {
        stamp: parent.stamp.clone(),
        resource: resource.clone(),
        namespace: namespace.clone(),
        name: name.into(),
        uid: uid.into(),
    };
    target.check_object(object).ok()?;
    Some(Relationship {
        summary: child_summary(&parent.stamp, resource, object),
        role: role.into(),
        api_version: resource.api_version(),
        kind: resource.kind.clone(),
        namespace,
        name: name.into(),
        target: Some(target),
        error: None,
    })
}
fn pod_observation(pods: &[Value]) -> String {
    if pods.is_empty() {
        return "No Pods in the retained list".into();
    }
    let (mut ready, mut not_ready, mut unknown, mut completed, mut failed) = (0, 0, 0, 0, 0);
    let mut restarts = Some(0u64);
    for pod in pods {
        match pod["status"]["phase"].as_str() {
            Some("Succeeded") => completed += 1,
            Some("Failed") => failed += 1,
            _ => match array_at(pod, "/status/conditions")
                .iter()
                .find(|c| c["type"] == "Ready")
                .and_then(|c| c["status"].as_str())
            {
                Some("True") => ready += 1,
                Some("False") => not_ready += 1,
                _ => unknown += 1,
            },
        }
        let statuses: Vec<_> = ["/status/containerStatuses", "/status/initContainerStatuses"]
            .into_iter()
            .flat_map(|path| array_at(pod, path))
            .collect();
        if statuses.is_empty() {
            restarts = None;
        }
        for c in statuses {
            restarts = restarts
                .zip(c["restartCount"].as_u64())
                .and_then(|(sum, n)| sum.checked_add(n));
        }
    }
    format!(
        "{} Pods · {ready} ready · {not_ready} not ready · {unknown} readiness not reported · {completed} completed · {failed} failed. {}",
        pods.len(),
        restarts.map_or(
            "Restart total is not reported for every Pod".into(),
            |n| format!("{n} recorded container restarts")
        )
    )
}
fn latest_job_failure(jobs: &[Value]) -> String {
    let failures: Vec<_> = jobs
        .iter()
        .flat_map(|job| {
            array_at(job, "/status/conditions")
                .iter()
                .filter(|c| c["type"] == "Failed" && c["status"] == "True")
                .map(move |c| (job, c))
        })
        .collect();
    let latest = failures
        .iter()
        .filter_map(|(job, c)| timestamp(&c["lastTransitionTime"]).map(|time| (time, job, c)))
        .max_by_key(|(time, _, _)| *time);
    match latest {
        Some((_, job, c)) => bounded_summary(&format!(
            "{} · {} · {}{}",
            job["metadata"]["name"].as_str().unwrap_or("Unnamed Job"),
            c["reason"].as_str().unwrap_or("Reason not reported"),
            c["lastTransitionTime"].as_str().unwrap_or(""),
            if failures
                .iter()
                .any(|(_, c)| timestamp(&c["lastTransitionTime"]).is_none())
            {
                " · some failure times are not reported"
            } else {
                ""
            }
        )),
        None if failures.is_empty() => "None in the retained Job list".into(),
        None => format!(
            "{} failed Jobs; failure times are not reported",
            failures.len()
        ),
    }
}
/// Bounded status/readiness facts from an already captured object; never queries.
pub fn child_summary(stamp: &Stamp, resource: &ResourceType, object: &Value) -> String {
    let Ok(row) = crate::backend::resource_row(stamp, resource, object) else {
        return String::new();
    };
    let completed = row.health == crate::backend::Health::Completed;
    let mut summary = if completed && resource.kind == "Pod" {
        "Completed".into()
    } else {
        row.summary
    };
    if !completed && let (Some(ready), Some(desired)) = (row.ready, row.desired) {
        // A Pod row's own summary already counts its ready containers.
        let counted = format!("{ready}/{desired} ready");
        if !summary.contains(&counted) {
            summary.push_str(&format!(" · {counted}"));
        }
    }
    if resource.kind == "Pod" {
        let statuses: Vec<_> = ["containerStatuses", "initContainerStatuses"]
            .into_iter()
            .flat_map(|key| object["status"][key].as_array().into_iter().flatten())
            .collect();
        let restarts = (!statuses.is_empty())
            .then(|| {
                statuses
                    .iter()
                    .try_fold(0u64, |sum, c| sum.checked_add(c["restartCount"].as_u64()?))
            })
            .flatten();
        if let Some(restarts) = restarts {
            summary.push_str(&format!(" · {restarts} restarts"));
        }
        if let Some(reason) = statuses
            .iter()
            .find_map(|c| c.pointer("/state/waiting/reason").and_then(Value::as_str))
        {
            summary.push_str(&format!(" · {reason}"));
        }
    } else if resource.kind == "Job" {
        for (key, name) in [
            ("succeeded", "succeeded"),
            ("failed", "failed"),
            ("active", "active"),
        ] {
            if let Some(n) = object["status"][key].as_u64() {
                summary.push_str(&format!(" · {n} {name}"));
            }
        }
        let conditions = object["status"]["conditions"].as_array();
        if let Some(state) = conditions
            .into_iter()
            .flatten()
            .find(|c| (c["type"] == "Failed" || c["type"] == "Complete") && c["status"] == "True")
        {
            summary = format!("{} · {summary}", state["type"].as_str().unwrap_or(""));
        }
    }
    if resource.group == "storage.k8s.io" && resource.kind == "VolumeAttachment" {
        summary = format!(
            "{} · node {} · attached {}",
            object["spec"]["attacher"]
                .as_str()
                .unwrap_or("Attacher not reported"),
            object["spec"]["nodeName"]
                .as_str()
                .unwrap_or("not reported"),
            match object["status"]["attached"].as_bool() {
                Some(true) => "Yes",
                Some(false) => "No",
                None => "not reported",
            }
        );
        for field in ["attachError", "detachError"] {
            if let Some(message) = object["status"][field]["message"].as_str() {
                summary.push_str(&format!(" · {field}: {message}"));
            }
        }
    }
    bounded_summary(&summary)
}

impl Connection {
    pub async fn resolve_reference(
        &self,
        resource: &ResourceType,
        namespace: Option<&str>,
        name: &str,
        expected_uid: Option<&str>,
        generation: u64,
    ) -> Result<ResourceTarget, Error> {
        self.resolve_reference_document(resource, namespace, name, expected_uid, generation)
            .await
            .map(|(target, _)| target)
    }
    async fn resolve_reference_document(
        &self,
        resource: &ResourceType,
        namespace: Option<&str>,
        name: &str,
        expected_uid: Option<&str>,
        generation: u64,
    ) -> Result<(ResourceTarget, Value), Error> {
        if !crate::dynamic::valid_resource_name(name) {
            return Err(err(
                ErrorKind::Validation,
                "Invalid referenced resource name.",
            ));
        }
        let api = resource.api(self, namespace)?;
        let object = self
            .json_get(&format!(
                "{}/{}",
                api.resource_url(),
                crate::dynamic::encoded_name(name)
            ))
            .await?;
        let uid = object["metadata"]["uid"]
            .as_str()
            .filter(|uid| !uid.is_empty())
            .ok_or_else(|| err(ErrorKind::Validation, "Reference returned no UID."))?;
        if expected_uid.is_some_and(|expected| expected != uid) {
            return Err(err(
                ErrorKind::Replaced,
                "The referenced UID was replaced; no replacement target was selected.",
            ));
        }
        let target = ResourceTarget {
            stamp: self.stamp(generation),
            resource: resource.clone(),
            namespace: namespace.map(str::to_owned),
            name: name.into(),
            uid: uid.into(),
        };
        target.check_object(&object)?;
        Ok((target, object))
    }
    /// Unknown owner kinds stay factual references; denied paths do not hide accessible relationships.
    pub async fn resource_relationships(
        &self,
        target: &ResourceTarget,
        discovery: &DiscoverySnapshot,
    ) -> Result<Relationships, Error> {
        self.check_stamp(&discovery.stamp)?;
        let original = self.resource_get_raw(target).await?;
        let mut result = Relationships {
            stamp: target.stamp.clone(),
            references: Vec::new(),
            incomplete: false,
            observations: Vec::new(),
        };
        let mut next = original.clone();
        let mut owners = BTreeSet::new();
        for depth in 0..8 {
            let references = next["metadata"]["ownerReferences"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut controller_target = None;
            result.incomplete |= references.len() > 32;
            for owner in references.iter().take(32) {
                let Some((api_version, kind, name, uid)) = owner["apiVersion"]
                    .as_str()
                    .zip(owner["kind"].as_str())
                    .zip(owner["name"].as_str())
                    .zip(owner["uid"].as_str())
                    .map(|(((a, k), n), u)| (a, k, n, u))
                else {
                    result.incomplete = true;
                    continue;
                };
                if !owners.insert(uid.to_owned()) {
                    continue;
                }
                let mut relationship = Relationship {
                    summary: String::new(),
                    role: "owner".into(),
                    api_version: api_version.into(),
                    kind: kind.into(),
                    namespace: target.namespace.clone(),
                    name: name.into(),
                    target: None,
                    error: None,
                };
                if let Some(resource) = discovered(discovery, api_version, kind) {
                    let namespace = if resource.namespaced {
                        target.namespace.as_deref()
                    } else {
                        None
                    };
                    match self
                        .resolve_reference_document(
                            &resource,
                            namespace,
                            name,
                            Some(uid),
                            target.stamp.generation,
                        )
                        .await
                    {
                        Ok((target, document)) => {
                            relationship.namespace = target.namespace.clone();
                            if owner["controller"] == true {
                                controller_target = Some(document);
                            }
                            relationship.target = Some(target);
                        }
                        Err(error) => {
                            relationship.error = Some(error);
                            result.incomplete = true;
                        }
                    }
                } else {
                    result.incomplete = true;
                    relationship.error = Some(err(
                        ErrorKind::NotFound,
                        "The referenced API type was not discovered on this connection.",
                    ));
                }
                result.references.push(relationship);
            }
            let Some(owner) = controller_target else {
                break;
            };
            next = owner;
            if depth == 7
                && next["metadata"]["ownerReferences"]
                    .as_array()
                    .is_some_and(|owners| !owners.is_empty())
            {
                result.incomplete = true;
            }
        }
        let mut references = extract_references(&original);
        references.extend(group_refs::references(&original, discovery));
        let mut unique = BTreeSet::new();
        references.retain(|reference| unique.insert(reference.clone()));
        if references.len() > 64 {
            result.incomplete = true;
        }
        references.truncate(64);
        for (role, api_version, kind, name, namespace, uid) in references {
            if result.references.len() >= 256 {
                result.incomplete = true;
                break;
            }
            let mut relationship = Relationship {
                summary: String::new(),
                role,
                api_version: api_version.clone(),
                kind: kind.clone(),
                namespace: namespace.clone(),
                name: name.clone(),
                target: None,
                error: None,
            };
            if let Some(resource) = discovered(discovery, &api_version, &kind) {
                match self
                    .resolve_reference(
                        &resource,
                        namespace.as_deref(),
                        &name,
                        uid.as_deref(),
                        target.stamp.generation,
                    )
                    .await
                {
                    Ok(target) => relationship.target = Some(target),
                    Err(error) => {
                        relationship.error = Some(error);
                        result.incomplete = true;
                    }
                }
            } else {
                result.incomplete = true;
                relationship.error = Some(err(
                    ErrorKind::NotFound,
                    "The referenced API type was not discovered on this connection.",
                ));
            }
            result.references.push(relationship);
        }
        // Workload child traversal follows controller UIDs; labels alone are never ownership.
        let child_types: Vec<(&str, &str)> = match (
            target.resource.group.as_str(),
            target.resource.kind.as_str(),
        ) {
            ("apps", "Deployment") => vec![("apps/v1", "ReplicaSet")],
            ("apps", "ReplicaSet" | "StatefulSet" | "DaemonSet") | ("batch", "Job") => {
                vec![("v1", "Pod")]
            }
            ("batch", "CronJob") => vec![("batch/v1", "Job")],
            _ => Vec::new(),
        };
        let mut owned_replicas = std::collections::BTreeMap::new();
        for (api_version, kind) in child_types {
            if let Some(resource) = discovered(discovery, api_version, kind) {
                match self
                    .resource_list(
                        &resource,
                        target.namespace.as_deref(),
                        &ResourceQuery::default(),
                        target.stamp.generation,
                    )
                    .await
                {
                    Ok(mut list) => {
                        if target.resource.kind == "StatefulSet" {
                            list.objects.sort_by_key(|o| ordinal(o, &target.name));
                        } else if target.resource.kind == "CronJob" {
                            list.objects.sort_by_key(|o| std::cmp::Reverse(created(o)));
                        }
                        let children: Vec<_> = list
                            .objects
                            .into_iter()
                            .filter(|child| owned_by(child, target))
                            .collect();
                        if kind == "Pod" {
                            result
                                .observations
                                .push(("Owned Pods".into(), pod_observation(&children)));
                        }
                        if kind == "Job" {
                            result.observations.push(("Retained Jobs".into(),format!("{} Jobs owned by this CronJob. Earlier Jobs may have been removed by history limits.",children.len())));
                            result.observations.push((
                                "Latest reported failure".into(),
                                latest_job_failure(&children),
                            ));
                        }
                        if kind == "ReplicaSet" {
                            result
                                .observations
                                .push(("Owned ReplicaSets".into(), children.len().to_string()));
                            owned_replicas.extend(children.iter().filter_map(|child| {
                                child["metadata"]["uid"]
                                    .as_str()
                                    .zip(child["metadata"]["name"].as_str())
                                    .map(|(uid, name)| (uid.to_owned(), name.to_owned()))
                            }));
                        }
                        for child in children {
                            if result.references.len() >= 256 {
                                result.incomplete = true;
                                break;
                            }
                            if let Some(reference) =
                                listed_relation(target, &resource, &child, "owned child")
                            {
                                result.references.push(reference);
                            } else {
                                result.incomplete = true;
                            }
                        }
                    }
                    Err(error) => {
                        result.incomplete = true;
                        result.references.push(Relationship {
                            summary: String::new(),
                            role: "children unavailable".into(),
                            api_version: api_version.into(),
                            kind: kind.into(),
                            namespace: target.namespace.clone(),
                            name: String::new(),
                            target: None,
                            error: Some(error),
                        });
                    }
                }
            } else {
                result.incomplete = true;
                result.observations.push((
                    "Children unavailable".into(),
                    format!("{kind} was not discovered on this connection."),
                ));
            }
        }
        if target.resource.group == "apps"
            && target.resource.kind == "Deployment"
            && !owned_replicas.is_empty()
        {
            if let Some(resource) = discovered(discovery, "v1", "Pod") {
                match self
                    .resource_list(
                        &resource,
                        target.namespace.as_deref(),
                        &ResourceQuery::default(),
                        target.stamp.generation,
                    )
                    .await
                {
                    Ok(list) => {
                        let pods: Vec<_> = list
                            .objects
                            .into_iter()
                            .filter(|pod| {
                                array_at(pod, "/metadata/ownerReferences")
                                    .iter()
                                    .any(|owner| {
                                        owner["controller"] == true
                                            && owner["apiVersion"]
                                                .as_str()
                                                .is_some_and(|v| v.starts_with("apps/"))
                                            && owner["kind"] == "ReplicaSet"
                                            && owner["uid"]
                                                .as_str()
                                                .and_then(|uid| owned_replicas.get(uid))
                                                .is_some_and(|name| {
                                                    owner["name"].as_str() == Some(name)
                                                })
                                    })
                            })
                            .collect();
                        result.observations.push((
                            "Pods through owned ReplicaSets".into(),
                            pod_observation(&pods),
                        ));
                        for pod in pods {
                            if result.references.len() >= 256 {
                                result.incomplete = true;
                                break;
                            }
                            if let Some(reference) =
                                listed_relation(target, &resource, &pod, "owned descendant")
                            {
                                result.references.push(reference);
                            }
                        }
                    }
                    Err(error) => {
                        result.incomplete = true;
                        result.observations.push((
                            "Descendant Pods unavailable".into(),
                            bounded_summary(&error.to_string()),
                        ));
                    }
                }
            } else {
                result.incomplete = true;
                result.observations.push((
                    "Descendant Pods unavailable".into(),
                    "Pod was not discovered on this connection.".into(),
                ));
            }
        }
        if target.resource.group.is_empty()
            && target.resource.kind == "Service"
            && let Some(resource) = discovered(discovery, "discovery.k8s.io/v1", "EndpointSlice")
        {
            let query = ResourceQuery {
                labels: format!("kubernetes.io/service-name={}", target.name),
                ..Default::default()
            };
            match self
                .resource_list(
                    &resource,
                    target.namespace.as_deref(),
                    &query,
                    target.stamp.generation,
                )
                .await
            {
                Ok(list) => {
                    let mut ready = 0;
                    let mut not_ready = 0;
                    let mut unset = 0;
                    for endpoint in list
                        .objects
                        .iter()
                        .flat_map(|slice| array_at(slice, "/endpoints"))
                    {
                        match endpoint
                            .pointer("/conditions/ready")
                            .and_then(Value::as_bool)
                        {
                            Some(true) => ready += 1,
                            Some(false) => not_ready += 1,
                            None => unset += 1,
                        }
                    }
                    result.observations.push(("Endpoint entries".into(),format!("{ready} ready · {not_ready} not ready · {unset} readiness not reported · {} EndpointSlices",list.objects.len())));
                    let mut endpoint_pods = BTreeSet::new();
                    for slice in list.objects {
                        if result.references.len() >= 256 {
                            result.incomplete = true;
                            break;
                        }
                        if let Some(reference) =
                            listed_relation(target, &resource, &slice, "EndpointSlice")
                        {
                            result.references.push(reference);
                        }
                        for endpoint in slice["endpoints"].as_array().into_iter().flatten() {
                            let reference = &endpoint["targetRef"];
                            if reference["kind"] != "Pod" {
                                continue;
                            }
                            if let Some(resource) = discovered(discovery, "v1", "Pod") {
                                let name = reference["name"].as_str().unwrap_or("");
                                let namespace = reference["namespace"]
                                    .as_str()
                                    .or(target.namespace.as_deref());
                                let uid = reference["uid"].as_str();
                                if !endpoint_pods.insert((
                                    namespace.map(str::to_owned),
                                    name.to_string(),
                                    uid.map(str::to_owned),
                                )) {
                                    continue;
                                }
                                let mut relation = Relationship {
                                    summary: String::new(),
                                    role: "service endpoint".into(),
                                    api_version: "v1".into(),
                                    kind: "Pod".into(),
                                    namespace: namespace.map(str::to_owned),
                                    name: name.into(),
                                    target: None,
                                    error: None,
                                };
                                match self
                                    .resolve_reference(
                                        &resource,
                                        namespace,
                                        name,
                                        uid,
                                        target.stamp.generation,
                                    )
                                    .await
                                {
                                    Ok(target) => relation.target = Some(target),
                                    Err(error) => {
                                        relation.error = Some(error);
                                        result.incomplete = true;
                                    }
                                }
                                result.references.push(relation);
                                if result.references.len() >= 256 {
                                    result.incomplete = true;
                                    return Ok(result);
                                }
                            }
                        }
                    }
                }
                Err(error) => {
                    result.incomplete = true;
                    result.references.push(Relationship {
                        summary: String::new(),
                        role: "endpoints unavailable".into(),
                        api_version: resource.api_version(),
                        kind: resource.kind,
                        namespace: target.namespace.clone(),
                        name: target.name.clone(),
                        target: None,
                        error: Some(error),
                    });
                }
            }
        }
        if target.resource.group.is_empty()
            && target.resource.kind == "Service"
            && discovered(discovery, "discovery.k8s.io/v1", "EndpointSlice").is_none()
        {
            result.incomplete = true;
            result.observations.push((
                "Endpoint entries unavailable".into(),
                "EndpointSlice was not discovered on this connection.".into(),
            ));
        }
        lists::collect(self, target, discovery, &original, &mut result).await;
        result.incomplete |= result.observations.len() > 16 || result.references.len() > 256;
        result.references.truncate(256);
        result.observations.truncate(16);
        for (name, value) in &mut result.observations {
            *name = bounded_summary(name);
            *value = bounded_summary(value);
        }
        Ok(result)
    }
}
type Reference = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);
fn extract_references(object: &Value) -> Vec<Reference> {
    let mut result = Vec::new();
    let namespace = object["metadata"]["namespace"].as_str().map(str::to_owned);
    let mut add =
        |role: &str, kind: &str, name: Option<&str>, ns: Option<String>, uid: Option<String>| {
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                result.push((role.into(), "v1".into(), kind.into(), name.into(), ns, uid));
            }
        };
    match (object["apiVersion"].as_str(), object["kind"].as_str()) {
        (Some("v1"), Some("Pod")) => {
            add(
                "node",
                "Node",
                object["spec"]["nodeName"].as_str(),
                None,
                None,
            );
            for secret in object["spec"]["imagePullSecrets"]
                .as_array()
                .into_iter()
                .flatten()
            {
                add(
                    "image pull",
                    "Secret",
                    secret["name"].as_str(),
                    namespace.clone(),
                    None,
                );
            }
            add(
                "service account",
                "ServiceAccount",
                object["spec"]["serviceAccountName"].as_str(),
                namespace.clone(),
                None,
            );
            for volume in object["spec"]["volumes"].as_array().into_iter().flatten() {
                add(
                    "volume",
                    "ConfigMap",
                    volume["configMap"]["name"].as_str(),
                    namespace.clone(),
                    None,
                );
                add(
                    "volume",
                    "Secret",
                    volume["secret"]["secretName"].as_str(),
                    namespace.clone(),
                    None,
                );
                add(
                    "volume",
                    "PersistentVolumeClaim",
                    volume["persistentVolumeClaim"]["claimName"].as_str(),
                    namespace.clone(),
                    None,
                );
                for source in volume["projected"]["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    add(
                        "projected volume",
                        "Secret",
                        source["secret"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                    add(
                        "projected volume",
                        "ConfigMap",
                        source["configMap"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                }
            }
            for container in object["spec"]["containers"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(
                    object["spec"]["initContainers"]
                        .as_array()
                        .into_iter()
                        .flatten(),
                )
                .chain(
                    object["spec"]["ephemeralContainers"]
                        .as_array()
                        .into_iter()
                        .flatten(),
                )
            {
                for env in container["envFrom"].as_array().into_iter().flatten() {
                    add(
                        "environment",
                        "Secret",
                        env["secretRef"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                    add(
                        "environment",
                        "ConfigMap",
                        env["configMapRef"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                }
                for env in container["env"].as_array().into_iter().flatten() {
                    add(
                        "environment",
                        "Secret",
                        env["valueFrom"]["secretKeyRef"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                    add(
                        "environment",
                        "ConfigMap",
                        env["valueFrom"]["configMapKeyRef"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                }
            }
        }
        (Some("apps/v1"), Some("StatefulSet")) => {
            add(
                "governing service",
                "Service",
                object["spec"]["serviceName"].as_str(),
                namespace.clone(),
                None,
            );
            for (field, role) in [
                ("currentRevision", "current revision"),
                ("updateRevision", "update revision"),
            ] {
                if let Some(name) = object["status"][field].as_str().filter(|s| !s.is_empty()) {
                    result.push((
                        role.into(),
                        "apps/v1".into(),
                        "ControllerRevision".into(),
                        name.into(),
                        namespace.clone(),
                        None,
                    ));
                }
            }
        }
        (Some("v1"), Some("PersistentVolumeClaim")) => add(
            "bound volume",
            "PersistentVolume",
            object["spec"]["volumeName"].as_str(),
            None,
            None,
        ),
        (Some("v1"), Some("PersistentVolume")) => add(
            "claim",
            "PersistentVolumeClaim",
            object["spec"]["claimRef"]["name"].as_str(),
            object["spec"]["claimRef"]["namespace"]
                .as_str()
                .map(str::to_owned),
            object["spec"]["claimRef"]["uid"]
                .as_str()
                .map(str::to_owned),
        ),
        (Some("networking.k8s.io/v1"), Some("Ingress")) => {
            add(
                "default backend",
                "Service",
                object["spec"]["defaultBackend"]["service"]["name"].as_str(),
                namespace.clone(),
                None,
            );
            for rule in object["spec"]["rules"].as_array().into_iter().flatten() {
                for path in rule["http"]["paths"].as_array().into_iter().flatten() {
                    add(
                        "backend",
                        "Service",
                        path["backend"]["service"]["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                }
            }
            for tls in object["spec"]["tls"].as_array().into_iter().flatten() {
                add(
                    "TLS",
                    "Secret",
                    tls["secretName"].as_str(),
                    namespace.clone(),
                    None,
                );
            }
        }
        _ => {}
    }
    let kind = object["kind"].as_str().unwrap_or("");
    let api = object["apiVersion"].as_str().unwrap_or("");
    let mut api_ref = |role: &str,
                       version: &str,
                       kind: &str,
                       name: Option<&str>,
                       ns: Option<String>,
                       uid: Option<String>| {
        if let Some(name) = name.filter(|s| !s.is_empty()) {
            result.push((
                role.into(),
                version.into(),
                kind.into(),
                name.into(),
                ns,
                uid,
            ));
        }
    };
    match (api, kind) {
        ("autoscaling/v1" | "autoscaling/v2", "HorizontalPodAutoscaler") => {
            let reference = &object["spec"]["scaleTargetRef"];
            if let Some((version, kind)) = reference["apiVersion"]
                .as_str()
                .zip(reference["kind"].as_str())
            {
                api_ref(
                    "scale target",
                    version,
                    kind,
                    reference["name"].as_str(),
                    namespace.clone(),
                    None,
                );
            }
        }
        ("rbac.authorization.k8s.io/v1", "RoleBinding" | "ClusterRoleBinding") => {
            let reference = &object["roleRef"];
            if reference["apiGroup"] == "rbac.authorization.k8s.io"
                && let Some(kind @ ("Role" | "ClusterRole")) = reference["kind"].as_str()
            {
                api_ref(
                    "granted role",
                    "rbac.authorization.k8s.io/v1",
                    kind,
                    reference["name"].as_str(),
                    if kind == "Role" {
                        namespace.clone()
                    } else {
                        None
                    },
                    None,
                );
            }
            for subject in array_at(object, "/subjects") {
                // An unqualified subject is in the RoleBinding's namespace.
                if subject["kind"] == "ServiceAccount"
                    && let Some(ns) = crate::columns::access::subject_namespace(object, subject)
                {
                    api_ref(
                        "subject",
                        "v1",
                        "ServiceAccount",
                        subject["name"].as_str(),
                        Some(ns.into()),
                        None,
                    );
                }
            }
        }
        ("networking.k8s.io/v1", "Ingress") => api_ref(
            "ingress class",
            "networking.k8s.io/v1",
            "IngressClass",
            object["spec"]["ingressClassName"].as_str(),
            None,
            None,
        ),
        ("v1", "PersistentVolumeClaim" | "PersistentVolume") => {
            api_ref(
                "storage class",
                "storage.k8s.io/v1",
                "StorageClass",
                object["spec"]["storageClassName"].as_str(),
                None,
                None,
            );
            if kind == "PersistentVolume" {
                api_ref(
                    "CSI driver",
                    "storage.k8s.io/v1",
                    "CSIDriver",
                    object["spec"]["csi"]["driver"].as_str(),
                    None,
                    None,
                );
                for field in [
                    "controllerPublishSecretRef",
                    "nodeStageSecretRef",
                    "nodePublishSecretRef",
                    "controllerExpandSecretRef",
                    "nodeExpandSecretRef",
                ] {
                    let reference = &object["spec"]["csi"][field];
                    if let Some(ns) = reference["namespace"].as_str() {
                        api_ref(
                            "CSI Secret",
                            "v1",
                            "Secret",
                            reference["name"].as_str(),
                            Some(ns.into()),
                            None,
                        );
                    }
                }
            }
        }
        ("storage.k8s.io/v1", "CSINode") => {
            let name = object["metadata"]["name"].as_str();
            if !array_at(object, "/metadata/ownerReferences")
                .iter()
                .any(|r| {
                    r["apiVersion"] == "v1" && r["kind"] == "Node" && r["name"].as_str() == name
                })
            {
                api_ref("registered node", "v1", "Node", name, None, None);
            }
        }
        ("v1", "ServiceAccount") => {
            for field in ["imagePullSecrets", "secrets"] {
                for reference in array_at(object, &format!("/{field}")) {
                    api_ref(
                        if field == "imagePullSecrets" {
                            "image pull"
                        } else {
                            "Secret reference"
                        },
                        "v1",
                        "Secret",
                        reference["name"].as_str(),
                        namespace.clone(),
                        None,
                    );
                }
            }
        }
        ("discovery.k8s.io/v1", "EndpointSlice") => {
            let service = object["metadata"]["labels"]["kubernetes.io/service-name"].as_str();
            if !array_at(object, "/metadata/ownerReferences")
                .iter()
                .any(|r| r["kind"] == "Service" && r["name"].as_str() == service)
            {
                api_ref(
                    "service label",
                    "v1",
                    "Service",
                    service,
                    namespace.clone(),
                    None,
                );
            }
            for endpoint in array_at(object, "/endpoints") {
                let reference = &endpoint["targetRef"];
                if reference["kind"] == "Pod" {
                    api_ref(
                        "endpoint target",
                        "v1",
                        "Pod",
                        reference["name"].as_str(),
                        reference["namespace"]
                            .as_str()
                            .map(str::to_owned)
                            .or_else(|| namespace.clone()),
                        reference["uid"].as_str().map(str::to_owned),
                    );
                }
                api_ref(
                    "endpoint node",
                    "v1",
                    "Node",
                    endpoint["nodeName"].as_str(),
                    None,
                    None,
                );
            }
        }
        _ => {}
    }
    let template = match object["kind"].as_str() {
        Some("Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job") => {
            object.pointer("/spec/template/spec")
        }
        Some("CronJob") => object.pointer("/spec/jobTemplate/spec/template/spec"),
        _ => None,
    };
    if let Some(spec) = template {
        result.extend(extract_references(&serde_json::json!({"apiVersion":"v1","kind":"Pod","metadata":{"namespace":namespace},"spec":spec})));
    }
    let mut seen = BTreeSet::new();
    result.retain(|reference| seen.insert(reference.clone()));
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn resource(group: &str, kind: &str, plural: &str) -> ResourceType {
        ResourceType {
            group: group.into(),
            version: "v1".into(),
            kind: kind.into(),
            plural: plural.into(),
            namespaced: true,
            ..Default::default()
        }
    }
    #[tokio::test]
    async fn owner_chain_reuses_each_uid_checked_document_once() {
        use std::sync::{Arc, Mutex};
        let paths = Arc::new(Mutex::new(BTreeSet::new()));
        let observed = paths.clone();
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            assert!(
                observed
                    .lock()
                    .unwrap()
                    .insert(request.uri().path().to_string()),
                "No second GET for an already UID-checked owner document"
            );
            let value = match request.uri().path() {
                "/api/v1/namespaces/n/pods/web" => {
                    json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"web","namespace":"n","uid":"pod","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"rs","uid":"rs-uid","controller":true}]}})
                }
                "/apis/apps/v1/namespaces/n/replicasets/rs" => {
                    json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"rs","namespace":"n","uid":"rs-uid","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":"deployment","uid":"deployment-uid","controller":true}]}})
                }
                "/apis/apps/v1/namespaces/n/deployments/deployment" => {
                    json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"deployment","namespace":"n","uid":"deployment-uid"}})
                }
                path => panic!("Unexpected request {path}"),
            };
            (200, serde_json::to_vec(&value).unwrap())
        });
        let pod = resource("", "Pod", "pods");
        let target = ResourceTarget {
            stamp: connection.stamp(1),
            resource: pod.clone(),
            namespace: Some("n".into()),
            name: "web".into(),
            uid: "pod".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![
                pod,
                resource("apps", "ReplicaSet", "replicasets"),
                resource("apps", "Deployment", "deployments"),
            ],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert_eq!(result.references.len(), 2);
        assert!(!result.incomplete);
        assert_eq!(paths.lock().unwrap().len(), 3);
    }
    #[test]
    fn configured_links_keep_api_group_scope_and_the_authorizer_subject_namespace() {
        let binding = json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBinding","metadata":{"namespace":"n"},"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"ClusterRole","name":"reader"},"subjects":[{"kind":"ServiceAccount","name":"explicit","namespace":"other"},{"kind":"ServiceAccount","name":"omitted"},{"kind":"User","name":"alice"}]});
        let references = extract_references(&binding);
        assert_eq!(references.len(), 3);
        assert!(
            references.iter().any(|r| r.2 == "ServiceAccount"
                && r.3 == "omitted"
                && r.4.as_deref() == Some("n"))
        );
        assert!(
            references
                .iter()
                .any(|r| r.1 == "rbac.authorization.k8s.io/v1"
                    && r.2 == "ClusterRole"
                    && r.4.is_none())
        );
        assert!(references.iter().any(|r| r.2 == "ServiceAccount"
            && r.3 == "explicit"
            && r.4.as_deref() == Some("other")));
        let hpa = extract_references(
            &json!({"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","metadata":{"namespace":"n"},"spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"web"}}}),
        );
        assert_eq!(hpa[0].1, "apps/v1");
        assert_eq!(hpa[0].4.as_deref(), Some("n"));
    }
    #[tokio::test]
    async fn deployment_descendants_follow_both_controller_uids_without_per_pod_queries() {
        let replica = |name: &str, uid: &str, owner: &str| json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":name,"namespace":"n","uid":uid,"ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":if owner=="deployment"{"web"}else{"other"},"uid":owner,"controller":true}]}});
        let pod = |name: &str, owner: &str| json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"n","uid":format!("uid-{name}"),"ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":if owner=="current-rs"{"web-rs"}else{"other-rs"},"uid":owner,"controller":true}]},"status":{"phase":"Running","conditions":[{"type":"Ready","status":"True"}],"containerStatuses":[{"restartCount":2}]}});
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            let object = match request.uri().path() {
                "/apis/apps/v1/namespaces/n/deployments/web" => {
                    json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"web","namespace":"n","uid":"deployment"}})
                }
                "/apis/apps/v1/namespaces/n/replicasets" => {
                    json!({"apiVersion":"apps/v1","kind":"ReplicaSetList","metadata":{"resourceVersion":"1"},"items":[replica("web-rs","current-rs","deployment"),replica("other-rs","foreign-rs","other-deployment")]})
                }
                "/api/v1/namespaces/n/pods" => {
                    json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"1"},"items":[pod("owned-pod","current-rs"),pod("foreign-pod","foreign-rs"),pod("old-pod","replaced-rs")]})
                }
                path => panic!("No per-child inspection query expected: {path}"),
            };
            (200, serde_json::to_vec(&object).unwrap())
        });
        let deployment = resource("apps", "Deployment", "deployments");
        let target = ResourceTarget {
            stamp: connection.stamp(8),
            resource: deployment.clone(),
            namespace: Some("n".into()),
            name: "web".into(),
            uid: "deployment".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![
                deployment,
                resource("apps", "ReplicaSet", "replicasets"),
                resource("", "Pod", "pods"),
            ],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(!result.incomplete);
        assert_eq!(
            result
                .references
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["web-rs", "owned-pod"]
        );
        let summary = &result
            .observations
            .iter()
            .find(|(name, _)| name == "Pods through owned ReplicaSets")
            .unwrap()
            .1;
        assert!(
            summary.contains("1 Pods · 1 ready")
                && summary.contains("2 recorded container restarts")
        );
    }
    #[tokio::test]
    async fn service_counts_reported_conditions_and_deduplicates_pod_inspections() {
        use std::sync::{Arc, Mutex};
        let counts = Arc::new(Mutex::new(
            std::collections::BTreeMap::<String, usize>::new(),
        ));
        let observed = counts.clone();
        let endpoint = |name: &str, ready: Value| json!({"addresses":["10.0.0.1"],"conditions":{"ready":ready},"targetRef":{"kind":"Pod","name":name,"namespace":"n","uid":format!("uid-{name}")}});
        let slices = vec![
            json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSlice","metadata":{"name":"a","namespace":"n","uid":"slice-a"},"endpoints":[endpoint("one",json!(true)),endpoint("two",json!(false))]}),
            json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSlice","metadata":{"name":"b","namespace":"n","uid":"slice-b"},"endpoints":[endpoint("one",Value::Null),{"addresses":["10.0.0.9"]}]}),
        ];
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            let path = request.uri().path();
            *observed.lock().unwrap().entry(path.into()).or_default() += 1;
            let value = match path {
                "/api/v1/namespaces/n/services/web" => {
                    json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"web","namespace":"n","uid":"service"}})
                }
                "/apis/discovery.k8s.io/v1/namespaces/n/endpointslices" => {
                    assert!(request.uri().query().unwrap().contains("labelSelector="));
                    json!({"apiVersion":"discovery.k8s.io/v1","kind":"EndpointSliceList","metadata":{"resourceVersion":"1"},"items":slices})
                }
                "/api/v1/namespaces/n/pods/one" | "/api/v1/namespaces/n/pods/two" => {
                    let name = path.rsplit('/').next().unwrap();
                    json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"n","uid":format!("uid-{name}")}})
                }
                path => panic!("Unexpected request {path}"),
            };
            (200, serde_json::to_vec(&value).unwrap())
        });
        let service = resource("", "Service", "services");
        let target = ResourceTarget {
            stamp: connection.stamp(9),
            resource: service.clone(),
            namespace: Some("n".into()),
            name: "web".into(),
            uid: "service".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![
                service,
                resource("discovery.k8s.io", "EndpointSlice", "endpointslices"),
                resource("", "Pod", "pods"),
            ],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(!result.incomplete);
        assert!(
            result.observations[0]
                .1
                .contains("1 ready · 1 not ready · 2 readiness not reported · 2 EndpointSlices")
        );
        assert_eq!(counts.lock().unwrap()["/api/v1/namespaces/n/pods/one"], 1);
        assert_eq!(
            result
                .references
                .iter()
                .filter(|r| r.kind == "EndpointSlice")
                .count(),
            2
        );
    }
    #[test]
    fn aggregates_preserve_unknown_readiness_and_use_failure_transition_instants() {
        let summary = pod_observation(&[
            json!({"status":{"phase":"Succeeded","conditions":[{"type":"Ready","status":"False"}]}}),
            json!({"status":{"phase":"Running"}}),
        ]);
        assert!(summary.contains("0 not ready · 1 readiness not reported · 1 completed"));
        assert!(summary.contains("Restart total is not reported"));
        let jobs = [
            json!({"metadata":{"name":"created-earlier"},"status":{"conditions":[{"type":"Failed","status":"True","lastTransitionTime":"2026-11-13T03:00:00Z"}]}}),
            json!({"metadata":{"name":"created-later"},"status":{"conditions":[{"type":"Failed","status":"True","lastTransitionTime":"2026-11-13T10:00:00+08:00"}]}}),
        ];
        assert!(latest_job_failure(&jobs).starts_with("created-earlier"));
        assert!(
            created(&json!({"metadata":{"creationTimestamp":"2026-11-13T00:00:00.002Z"}}))
                > created(&json!({"metadata":{"creationTimestamp":"2026-11-13T00:00:00.001Z"}}))
        );
    }
    #[tokio::test]
    async fn workload_children_use_controller_uids_ordinal_order_and_reported_readiness() {
        let pod = |name: &str, owner: &str| json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"n","uid":format!("uid-{name}"),"resourceVersion":"1","ownerReferences":[{"apiVersion":"apps/v1","kind":"StatefulSet","name":"db","uid":owner,"controller":true}]},"spec":{"containers":[{"name":"db"}]},"status":{"phase":"Running","containerStatuses":[{"name":"db","ready":false,"restartCount":3,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}});
        let items = vec![
            pod("db-10", "parent"),
            pod("db-2", "parent"),
            pod("db-1", "replacement-parent"),
        ];
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            let value = match request.uri().path() {
                "/apis/apps/v1/namespaces/n/statefulsets/db" => {
                    json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"name":"db","namespace":"n","uid":"parent","resourceVersion":"1"}})
                }
                "/api/v1/namespaces/n/pods" => {
                    json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"1"},"items":items})
                }
                path => panic!("Unexpected additional query: {path}"),
            };
            (200, serde_json::to_vec(&value).unwrap())
        });
        let resource = ResourceType {
            group: "apps".into(),
            version: "v1".into(),
            kind: "StatefulSet".into(),
            plural: "statefulsets".into(),
            namespaced: true,
            ..Default::default()
        };
        let pods = ResourceType {
            version: "v1".into(),
            kind: "Pod".into(),
            plural: "pods".into(),
            namespaced: true,
            ..Default::default()
        };
        let target = ResourceTarget {
            stamp: connection.stamp(7),
            resource: resource.clone(),
            namespace: Some("n".into()),
            name: "db".into(),
            uid: "parent".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![resource, pods],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let related = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(!related.incomplete);
        assert_eq!(
            related
                .references
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["db-2", "db-10"]
        );
        assert!(
            related
                .references
                .iter()
                .all(|r| r.summary.contains("0/1 ready")
                    && r.summary.contains("3 restarts")
                    && r.summary.contains("CrashLoopBackOff"))
        );
        assert_eq!(
            related.references[0].target.as_ref().unwrap().uid,
            "uid-db-2"
        );
    }
    #[test]
    fn recent_jobs_order_uses_instants_instead_of_timestamp_text() {
        let later = json!({"metadata":{"creationTimestamp":"2026-11-13T10:00:00+08:00"}});
        let earlier = json!({"metadata":{"creationTimestamp":"2026-11-13T01:30:00Z"}});
        assert!(created(&later) > created(&earlier));
    }
    #[tokio::test]
    async fn completed_pod_summary_does_not_present_zero_readiness_as_an_outage() {
        let connection = crate::tests::fake(|_| panic!("Summary must not query"));
        let pods = ResourceType {
            version: "v1".into(),
            kind: "Pod".into(),
            plural: "pods".into(),
            namespaced: true,
            ..Default::default()
        };
        let pod = json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"finished","namespace":"n","uid":"finished-uid"},"spec":{"containers":[{"name":"job"}]},"status":{"phase":"Succeeded","containerStatuses":[{"name":"job","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0}}}]}});
        let summary = child_summary(&connection.stamp(1), &pods, &pod);
        assert!(summary.starts_with("Completed"));
        assert!(!summary.contains("0/1 ready"));
    }
    #[test]
    fn pod_configuration_references_are_factual() {
        let object = json!({"apiVersion":"v1","kind":"Pod","metadata":{"namespace":"n"},"spec":{"nodeName":"node","serviceAccountName":"sa","volumes":[{"secret":{"secretName":"password"}}],"containers":[{"env":[{"valueFrom":{"configMapKeyRef":{"name":"config","key":"x"}}}]}]}});
        let references = extract_references(&object);
        assert_eq!(references.len(), 4);
        assert!(references.iter().any(|r| r.2 == "Node" && r.4.is_none()));
        assert!(
            references
                .iter()
                .any(|r| r.2 == "Secret" && r.3 == "password")
        );
    }
    #[test]
    fn stateful_configuration_keeps_service_revisions_and_template_references() {
        let object = json!({"apiVersion":"apps/v1","kind":"StatefulSet","metadata":{"namespace":"n"},"spec":{"serviceName":"db-headless","template":{"spec":{"imagePullSecrets":[{"name":"registry"}],"ephemeralContainers":[{"name":"debug","env":[{"valueFrom":{"secretKeyRef":{"name":"debug-config","key":"x"}}}]}]}}},"status":{"currentRevision":"db-old","updateRevision":"db-new"}});
        let references = extract_references(&object);
        for (kind, name) in [
            ("Service", "db-headless"),
            ("ControllerRevision", "db-old"),
            ("ControllerRevision", "db-new"),
            ("Secret", "registry"),
            ("Secret", "debug-config"),
        ] {
            assert!(
                references
                    .iter()
                    .any(|r| r.2 == kind && r.3 == name && r.4.as_deref() == Some("n")),
                "Missing {kind}/{name}"
            );
        }
    }
    #[tokio::test]
    async fn reference_uid_replacement_is_not_navigable() {
        let connection = crate::tests::fake(|_| {
            (200,serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"same","namespace":"n","uid":"new"}})).unwrap())
        });
        let resource = ResourceType {
            version: "v1".into(),
            kind: "Pod".into(),
            plural: "pods".into(),
            namespaced: true,
            ..Default::default()
        };
        assert_eq!(
            connection
                .resolve_reference(&resource, Some("n"), "same", Some("old"), 1)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Replaced
        );
    }
}
