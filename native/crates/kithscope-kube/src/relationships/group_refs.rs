//! References that declare a group/kind but no API version. Use accepted discovery.
use super::*;

pub(super) fn references(object: &Value, discovery: &DiscoverySnapshot) -> Vec<Reference> {
    let ns = object["metadata"]["namespace"].as_str();
    let mut refs = Vec::new();
    match (object["apiVersion"].as_str(), object["kind"].as_str()) {
        (Some("v1"), Some("PersistentVolumeClaim")) => {
            // API validation mirrors these fields when namespace is absent. Prefer
            // dataSourceRef so cross-namespace sources never navigate locally.
            let reference = object
                .pointer("/spec/dataSourceRef")
                .filter(|v| v.is_object())
                .or_else(|| object.pointer("/spec/dataSource").filter(|v| v.is_object()));
            if let Some(reference) = reference {
                push(
                    &mut refs,
                    discovery,
                    reference,
                    reference["namespace"].as_str().or(ns),
                    Some(true),
                    "data source",
                );
            }
        }
        (Some("networking.k8s.io/v1"), Some("IngressClass")) => {
            if let Some(reference) = object.pointer("/spec/parameters").filter(|v| v.is_object()) {
                let (namespace, scope) = match reference["scope"].as_str() {
                    None | Some("Cluster") => (None, Some(false)),
                    Some("Namespace") => (reference["namespace"].as_str(), Some(true)),
                    _ => (None, None),
                };
                push(
                    &mut refs,
                    discovery,
                    reference,
                    namespace,
                    scope,
                    "class parameters",
                );
            }
        }
        _ => (),
    }
    refs
}
fn push(
    out: &mut Vec<Reference>,
    discovery: &DiscoverySnapshot,
    reference: &Value,
    namespace: Option<&str>,
    scope: Option<bool>,
    role: &str,
) {
    let Some((kind, name)) = reference["kind"]
        .as_str()
        .zip(reference["name"].as_str())
        .filter(|(_, n)| !n.is_empty())
    else {
        return;
    };
    let group = reference["apiGroup"].as_str().unwrap_or("");
    let resource = discovery
        .resources
        .iter()
        .filter(|r| {
            r.group == group
                && r.kind == kind
                && Some(r.namespaced) == scope
                && (!r.namespaced || namespace.is_some())
        })
        .min_by_key(|r| {
            (
                discovery.preferred_versions.get(group) != Some(&r.version),
                r.version.as_str(),
            )
        });
    // An undiscovered/invalid-scope reference stays visible but cannot create a
    // request or navigation target. There is no guessed version or plural route.
    let version = resource.map_or_else(
        || format!("undiscovered:{group}"),
        ResourceType::api_version,
    );
    out.push((
        role.into(),
        version,
        kind.into(),
        name.into(),
        namespace.map(str::to_owned),
        None,
    ));
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn class_parameter_link_uses_served_version_and_checked_returned_uid() {
        let connection = crate::tests::fake(|request| {
            assert_eq!(request.method(), http::Method::GET);
            let value = match request.uri().path() {
                "/apis/networking.k8s.io/v1/ingressclasses/public" => {
                    json!({"apiVersion":"networking.k8s.io/v1","kind":"IngressClass","metadata":{"name":"public","uid":"class-uid"},"spec":{"parameters":{"apiGroup":"example.io","kind":"Config","name":"settings"}}})
                }
                "/apis/example.io/v2/configs/settings" => {
                    json!({"apiVersion":"example.io/v2","kind":"Config","metadata":{"name":"settings","uid":"config-uid"}})
                }
                other => panic!("Unexpected request {other}"),
            };
            (200, serde_json::to_vec(&value).unwrap())
        });
        let class = ResourceType {
            group: "networking.k8s.io".into(),
            version: "v1".into(),
            kind: "IngressClass".into(),
            plural: "ingressclasses".into(),
            ..Default::default()
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![
                class.clone(),
                ResourceType {
                    group: "example.io".into(),
                    version: "v2".into(),
                    kind: "Config".into(),
                    plural: "configs".into(),
                    ..Default::default()
                },
            ],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let parent = ResourceTarget {
            stamp: connection.stamp(7),
            resource: class,
            namespace: None,
            name: "public".into(),
            uid: "class-uid".into(),
        };
        let relationships = connection
            .resource_relationships(&parent, &discovery)
            .await
            .unwrap();
        let reference = relationships
            .references
            .iter()
            .find(|r| r.role == "class parameters")
            .unwrap()
            .target
            .as_ref()
            .unwrap();
        assert_eq!(reference.uid, "config-uid");
        assert_eq!(reference.resource.version, "v2");
        assert_eq!(reference.stamp, parent.stamp);
        assert_eq!(reference.namespace, None);
    }
    #[test]
    fn selected_discovery_and_reference_scope_control_navigation() {
        let mut discovery = DiscoverySnapshot {
            stamp: Stamp {
                connection: "fixture".into(),
                epoch: 0,
                generation: 0,
            },
            resources: vec![],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        discovery.resources.push(ResourceType {
            group: "snapshot.storage.k8s.io".into(),
            version: "v1".into(),
            kind: "VolumeSnapshot".into(),
            plural: "volumesnapshots".into(),
            namespaced: true,
            ..Default::default()
        });
        let claim = json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":{"namespace":"app"},"spec":{"dataSource":{"kind":"PersistentVolumeClaim","name":"local"},"dataSourceRef":{"apiGroup":"snapshot.storage.k8s.io","kind":"VolumeSnapshot","name":"copy","namespace":"backup"}}});
        let refs = references(&claim, &discovery);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].1, "snapshot.storage.k8s.io/v1");
        assert_eq!(refs[0].4.as_deref(), Some("backup"));
        discovery.resources.push(ResourceType {
            group: "example.io".into(),
            version: "v2".into(),
            kind: "Config".into(),
            plural: "configs".into(),
            namespaced: false,
            ..Default::default()
        });
        let mut class = json!({"apiVersion":"networking.k8s.io/v1","kind":"IngressClass","spec":{"parameters":{"apiGroup":"example.io","kind":"Config","name":"settings"}}});
        assert_eq!(references(&class, &discovery)[0].1, "example.io/v2");
        class["spec"]["parameters"]["scope"] = json!("Namespace");
        assert!(references(&class, &discovery)[0].1.contains("undiscovered"));
    }
}
