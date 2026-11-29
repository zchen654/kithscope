//! Explicit Related-tab reads. Associations are configured references/selectors,
//! never inferred ownership, connectivity or an effective-permissions verdict.
use super::*;
use kube::core::SelectorExt;
mod node;

fn unavailable(result: &mut Relationships, title: &str, message: &str) {
    result.incomplete = true;
    result
        .observations
        .push((format!("{title} unavailable"), bounded_summary(message)));
}
#[allow(clippy::too_many_arguments)]
async fn scan(
    connection: &Connection,
    target: &ResourceTarget,
    discovery: &DiscoverySnapshot,
    api: &str,
    kind: &str,
    namespace: Option<&str>,
    query: ResourceQuery,
    title: &str,
    note: &str,
    role: &str,
    matches: impl Fn(&Value) -> bool,
    result: &mut Relationships,
) {
    let Some(resource) = discovered(discovery, api, kind) else {
        unavailable(
            result,
            title,
            &format!("{kind} was not discovered on this connection."),
        );
        return;
    };
    match connection
        .resource_list(&resource, namespace, &query, target.stamp.generation)
        .await
    {
        Ok(list) => {
            let rows: Vec<_> = list.objects.into_iter().filter(matches).collect();
            let summary = if kind == "Pod" {
                pod_observation(&rows)
            } else {
                format!("{} references", rows.len())
            };
            let observation = if note.is_empty() {
                summary
            } else {
                format!("{summary}. {note}")
            };
            result
                .observations
                .push((title.into(), bounded_summary(&observation)));
            add_links(target, &resource, rows, role, result);
        }
        Err(error) => unavailable(result, title, &error.to_string()),
    }
}
fn add_links(
    target: &ResourceTarget,
    resource: &ResourceType,
    mut rows: Vec<Value>,
    role: &str,
    result: &mut Relationships,
) {
    rows.sort_by(|a, b| {
        a.pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .cmp(&b.pointer("/metadata/namespace").and_then(Value::as_str))
            .then_with(|| {
                a.pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .cmp(&b.pointer("/metadata/name").and_then(Value::as_str))
            })
    });
    let available = 256usize.saturating_sub(result.references.len());
    result.incomplete |= rows.len() > available;
    for row in rows.into_iter().take(available) {
        if let Some(reference) = listed_relation(target, resource, &row, role) {
            result.references.push(reference);
        } else {
            result.incomplete = true;
        }
    }
}
fn binding_matches(binding: &Value, target: &ResourceTarget) -> bool {
    if target.resource.kind == "ServiceAccount" {
        array_at(binding, "/subjects").iter().any(|s| {
            s["kind"] == "ServiceAccount"
                && s["name"].as_str() == Some(&target.name)
                && crate::columns::access::subject_namespace(binding, s)
                    == target.namespace.as_deref()
        })
    } else {
        binding["roleRef"]["apiGroup"] == "rbac.authorization.k8s.io"
            && binding["roleRef"]["kind"].as_str() == Some(&target.resource.kind)
            && binding["roleRef"]["name"].as_str() == Some(&target.name)
    }
}
fn selector(
    object: &Value,
    kind: &str,
    version: &str,
) -> Result<Option<kube::core::Selector>, String> {
    let path = if kind == "NetworkPolicy" {
        "/spec/podSelector"
    } else {
        "/spec/selector"
    };
    let value = object.pointer(path).filter(|v| !v.is_null());
    if kind == "PodDisruptionBudget" && version != "v1" {
        return Err("Selector interpretation is not supplied for this API version.".into());
    }
    let Some(value) = value else {
        return if kind == "PodDisruptionBudget" {
            Ok(None)
        } else {
            Err("The Pod selector is not reported.".into())
        };
    };
    let labels = serde_json::from_value::<
        k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector,
    >(value.clone())
    .map_err(|_| "The Pod selector is invalid.".to_string())?;
    kube::core::Selector::try_from(labels)
        .map(Some)
        .map_err(|_| "The Pod selector is invalid.".into())
}
pub(super) async fn collect(
    connection: &Connection,
    target: &ResourceTarget,
    discovery: &DiscoverySnapshot,
    object: &Value,
    result: &mut Relationships,
) {
    let kind = target.resource.kind.as_str();
    let group = target.resource.group.as_str();
    match (group, kind) {
        ("", "ConfigMap" | "Secret" | "PersistentVolumeClaim" | "ServiceAccount") => {
            scan(connection,target,discovery,"v1","Pod",target.namespace.as_deref(),ResourceQuery::default(),"Consumer Pods","Configuration references in current Pod specs; this does not prove values were read or a volume mounted.","configuration reference",|pod|{
                if kind=="ServiceAccount" {pod["spec"]["serviceAccountName"].as_str()==Some(&target.name)}else{extract_references(pod).iter().any(|r|r.1=="v1"&&r.2==kind&&r.3==target.name&&r.4==target.namespace)}
            },result).await;
        }
        ("networking.k8s.io", "NetworkPolicy") | ("policy", "PodDisruptionBudget") => {
            match selector(object, kind, &target.resource.version) {
                Ok(Some(selector)) => {
                    let query = ResourceQuery {
                        labels: selector.to_string(),
                        ..Default::default()
                    };
                    scan(connection,target,discovery,"v1","Pod",target.namespace.as_deref(),query,"Selected Pods",if kind=="NetworkPolicy"{""}else{"Selected by this resource's selector; other policies or budgets can also apply."},"selector match",|pod|{
                        let labels:std::collections::BTreeMap<String,String>=pod["metadata"]["labels"].as_object().into_iter().flat_map(|m|m.iter()).filter_map(|(k,v)|v.as_str().map(|v|(k.clone(),v.into()))).collect();
                        selector.matches(&labels)
                    },result).await;
                }
                Ok(None) => result.observations.push((
                    "Selected Pods".into(),
                    "No Pods selected: the policy/v1 disruption budget selector is null or unset."
                        .into(),
                )),
                Err(error) => unavailable(result, "Selected Pods", &error),
            }
        }
        ("", "Node") => {
            node::collect(connection, target, discovery, object, result).await;
        }
        ("", "Namespace") => {
            for (api, kind) in [
                ("v1", "Pod"),
                ("apps/v1", "Deployment"),
                ("v1", "Service"),
                ("v1", "PersistentVolumeClaim"),
                ("v1", "ResourceQuota"),
                ("v1", "LimitRange"),
            ] {
                scan(
                    connection,
                    target,
                    discovery,
                    api,
                    kind,
                    Some(&target.name),
                    ResourceQuery::default(),
                    &format!("Namespace {kind} resources"),
                    "",
                    "namespace resource",
                    |_| true,
                    result,
                )
                .await;
            }
        }
        ("", "PersistentVolume") => {
            scan(
                connection,
                target,
                discovery,
                "storage.k8s.io/v1",
                "VolumeAttachment",
                None,
                ResourceQuery::default(),
                "Volume attachment references",
                "",
                "volume attachment",
                |v| v["spec"]["source"]["persistentVolumeName"].as_str() == Some(&target.name),
                result,
            )
            .await;
        }
        ("storage.k8s.io", "StorageClass") => {
            for kind in ["PersistentVolume", "PersistentVolumeClaim"] {
                scan(
                    connection,
                    target,
                    discovery,
                    "v1",
                    kind,
                    None,
                    ResourceQuery::default(),
                    &format!("Referencing {kind} resources"),
                    "",
                    "storage class reference",
                    |v| v["spec"]["storageClassName"].as_str() == Some(&target.name),
                    result,
                )
                .await;
            }
        }
        ("networking.k8s.io", "IngressClass") => {
            scan(
                connection,
                target,
                discovery,
                "networking.k8s.io/v1",
                "Ingress",
                None,
                ResourceQuery::default(),
                "Referencing Ingresses",
                "",
                "ingress class reference",
                |v| v["spec"]["ingressClassName"].as_str() == Some(&target.name),
                result,
            )
            .await;
        }
        _ => {}
    }
    if (group == "rbac.authorization.k8s.io" && matches!(kind, "Role" | "ClusterRole"))
        || (group.is_empty() && kind == "ServiceAccount")
    {
        let namespace = if kind == "Role" {
            target.namespace.as_deref()
        } else {
            None
        };
        scan(
            connection,
            target,
            discovery,
            "rbac.authorization.k8s.io/v1",
            "RoleBinding",
            namespace,
            ResourceQuery::default(),
            "RoleBinding references",
            "",
            "binding reference",
            |v| binding_matches(v, target),
            result,
        )
        .await;
        if kind != "Role" {
            scan(
                connection,
                target,
                discovery,
                "rbac.authorization.k8s.io/v1",
                "ClusterRoleBinding",
                None,
                ResourceQuery::default(),
                "ClusterRoleBinding references",
                "",
                "binding reference",
                |v| binding_matches(v, target),
                result,
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn resource(group: &str, kind: &str, plural: &str, namespaced: bool) -> ResourceType {
        ResourceType {
            group: group.into(),
            version: "v1".into(),
            kind: kind.into(),
            plural: plural.into(),
            namespaced,
            ..Default::default()
        }
    }
    #[test]
    fn selector_semantics_distinguish_null_empty_and_expressions() {
        assert!(
            selector(
                &json!({"spec":{"selector":null}}),
                "PodDisruptionBudget",
                "v1"
            )
            .unwrap()
            .is_none()
        );
        assert!(
            selector(
                &json!({"spec":{"selector":{}}}),
                "PodDisruptionBudget",
                "v1"
            )
            .unwrap()
            .unwrap()
            .matches(&Default::default())
        );
        assert!(
            selector(
                &json!({"spec":{"selector":{}}}),
                "PodDisruptionBudget",
                "v1beta1"
            )
            .is_err()
        );
        let selected=selector(&json!({"spec":{"podSelector":{"matchLabels":{"app":"web"},"matchExpressions":[{"key":"tier","operator":"In","values":["frontend"]}]}}}),"NetworkPolicy","v1").unwrap().unwrap();
        assert!(
            selected.matches(
                &[
                    ("app".into(), "web".into()),
                    ("tier".into(), "frontend".into())
                ]
                .into_iter()
                .collect()
            )
        );
        assert!(
            !selected.matches(
                &[
                    ("app".into(), "web".into()),
                    ("tier".into(), "database".into())
                ]
                .into_iter()
                .collect()
            )
        );
    }
    #[tokio::test]
    async fn consumer_references_do_not_match_literal_values_or_expose_payloads() {
        let pod = |name: &str, reference: bool| json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":"n","uid":format!("uid-{name}")},"spec":{"containers":[{"name":"app","env":if reference{json!([{"name":"CONFIG","valueFrom":{"configMapKeyRef":{"name":"cfg","key":"token"}}}])}else{json!([{"name":"CONFIG","value":"cfg PRIVATE_LITERAL"}])}}]}});
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            let value = match request.uri().path() {
                "/api/v1/namespaces/n/configmaps/cfg" => {
                    json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"cfg","namespace":"n","uid":"cfg-uid"},"data":{"token":"PRIVATE_PAYLOAD"}})
                }
                "/api/v1/namespaces/n/pods" => {
                    json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"1"},"items":[pod("reference",true),pod("literal",false)]})
                }
                path => panic!("Unexpected query {path}"),
            };
            (200, serde_json::to_vec(&value).unwrap())
        });
        let cfg = resource("", "ConfigMap", "configmaps", true);
        let target = ResourceTarget {
            stamp: connection.stamp(2),
            resource: cfg.clone(),
            namespace: Some("n".into()),
            name: "cfg".into(),
            uid: "cfg-uid".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![cfg, resource("", "Pod", "pods", true)],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.references.len(), 1);
        assert_eq!(result.references[0].name, "reference");
        assert!(!format!("{result:?}").contains("PRIVATE_"));
    }
    #[tokio::test]
    async fn denied_consumer_list_is_unavailable_instead_of_zero() {
        let connection = crate::tests::fake(|request| {
            assert_eq!(request.method(), http::Method::GET);
            if request.uri().path().ends_with("/configmaps/cfg") {
                (200,serde_json::to_vec(&json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"cfg","namespace":"n","uid":"cfg-uid"}})).unwrap())
            } else {
                (403,serde_json::to_vec(&json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Forbidden","message":"Denied consumer list","code":403})).unwrap())
            }
        });
        let cfg = resource("", "ConfigMap", "configmaps", true);
        let target = ResourceTarget {
            stamp: connection.stamp(2),
            resource: cfg.clone(),
            namespace: Some("n".into()),
            name: "cfg".into(),
            uid: "cfg-uid".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![cfg, resource("", "Pod", "pods", true)],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(result.incomplete);
        assert!(result.observations[0].0.contains("unavailable"));
        assert!(!result.observations[0].1.contains("0 Pods"));
    }
    #[tokio::test]
    async fn service_account_bindings_are_scanned_across_namespaces_with_the_authorizer_subject_scope()
     {
        // A subject without a namespace is in its RoleBinding's namespace.
        let binding = |name: &str, namespace: Value| {
            let at = if name == "local" { "a" } else { "b" };
            json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBinding","metadata":{"name":name,"namespace":at,"uid":format!("uid-{name}")},"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":"reader"},"subjects":[{"kind":"ServiceAccount","name":"web","namespace":namespace}]})
        };
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), http::Method::GET);
            let value = match request.uri().path() {
                "/api/v1/namespaces/a/serviceaccounts/web" => {
                    json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"web","namespace":"a","uid":"sa-uid"}})
                }
                "/api/v1/namespaces/a/pods" => {
                    json!({"apiVersion":"v1","kind":"PodList","metadata":{"resourceVersion":"1"},"items":[]})
                }
                "/apis/rbac.authorization.k8s.io/v1/rolebindings" => {
                    json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBindingList","metadata":{"resourceVersion":"1"},"items":[binding("explicit",json!("a")),binding("other",json!("b")),binding("omitted",Value::Null),binding("local",Value::Null)]})
                }
                "/apis/rbac.authorization.k8s.io/v1/clusterrolebindings" => {
                    json!({"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRoleBindingList","metadata":{"resourceVersion":"1"},"items":[]})
                }
                path => panic!("Wrong namespace or extra inspection query: {path}"),
            };
            (200, serde_json::to_vec(&value).unwrap())
        });
        let sa = resource("", "ServiceAccount", "serviceaccounts", true);
        let target = ResourceTarget {
            stamp: connection.stamp(2),
            resource: sa.clone(),
            namespace: Some("a".into()),
            name: "web".into(),
            uid: "sa-uid".into(),
        };
        let discovery = DiscoverySnapshot {
            stamp: connection.stamp(0),
            resources: vec![
                sa,
                resource("", "Pod", "pods", true),
                resource(
                    "rbac.authorization.k8s.io",
                    "RoleBinding",
                    "rolebindings",
                    true,
                ),
                resource(
                    "rbac.authorization.k8s.io",
                    "ClusterRoleBinding",
                    "clusterrolebindings",
                    false,
                ),
            ],
            preferred_versions: Default::default(),
            failures: vec![],
        };
        let result = connection
            .resource_relationships(&target, &discovery)
            .await
            .unwrap();
        assert!(!result.incomplete);
        let mut found: Vec<_> = result
            .references
            .iter()
            .map(|r| (r.namespace.as_deref(), r.name.as_str()))
            .collect();
        found.sort();
        assert_eq!(found, [(Some("a"), "local"), (Some("b"), "explicit")]);
        assert!(
            result
                .observations
                .iter()
                .all(|(_, v)| !v.contains("effective-access"))
        );
    }
}
