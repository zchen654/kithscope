//! The ConfigMaps, Secrets and claims a workload's volumes and environment
//! name open like the projection's other links: by name, in the object's
//! namespace. One implementation for generic detail pages, the native
//! inspector and the native resource page.
use super::*;

/// Links each Volumes and Environment field naming a ConfigMap, Secret or
/// PersistentVolumeClaim. Only names are read; values never enter the model.
pub(crate) fn link_sources(model: &mut DetailModel, object: &Value) {
    let namespace = object["metadata"]["namespace"].as_str();
    let mut sections = std::mem::take(&mut model.sections);
    for field in sections
        .iter_mut()
        .filter(|s| matches!(s.title.as_str(), "Volumes" | ENVIRONMENT))
        .flat_map(|s| s.fields.iter_mut())
        .filter(|f| f.link == 0)
    {
        if let Some((kind, name)) = source_reference(object, &field.path) {
            field.link = model.link("v1", kind, namespace, name, None);
        }
    }
    model.sections = sections;
}
/// The resource a volume or environment field's path names, if any.
fn source_reference<'a>(object: &'a Value, path: &str) -> Option<(&'static str, &'a str)> {
    let value = object.pointer(path)?;
    let named = |v: &'a Value| v.as_str().filter(|n| !n.is_empty());
    let reference = if path.ends_with("/persistentVolumeClaim/claimName") {
        ("PersistentVolumeClaim", named(value)?)
    } else if path.ends_with("/secret/secretName") {
        ("Secret", named(value)?)
    } else if path.ends_with("/configMap/name") {
        ("ConfigMap", named(value)?)
    } else if path.contains("/projected/sources/") && path.ends_with("/configMap") {
        ("ConfigMap", named(&value["name"])?)
    } else if path.contains("/projected/sources/") && path.ends_with("/secret") {
        ("Secret", named(&value["name"])?)
    } else if !path.contains("/env") {
        return None;
    } else if let Some(name) = named(&value["valueFrom"]["secretKeyRef"]["name"])
        .or_else(|| named(&value["secretRef"]["name"]))
    {
        ("Secret", name)
    } else {
        (
            "ConfigMap",
            named(&value["valueFrom"]["configMapKeyRef"]["name"])
                .or_else(|| named(&value["configMapRef"]["name"]))?,
        )
    };
    Some(reference)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn linked(m: &DetailModel, section: &str, name: &str) -> Vec<(String, String, String)> {
        m.sections
            .iter()
            .filter(|s| s.title == section)
            .flat_map(|s| &s.fields)
            .filter(|f| f.name == name && f.link > 0)
            .map(|f| &m.links[f.link as usize - 1])
            .map(|l| (l.kind.clone(), l.name.clone(), l.namespace.clone()))
            .collect()
    }

    /// The generic projection (a detail page's) links what the native
    /// inspector links, without reading any value.
    #[test]
    fn generic_pod_projection_links_volume_and_environment_sources() {
        let pod = json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"web","namespace":"lab","uid":"pod-uid"},
            "spec":{"containers":[{"name":"app","image":"app:1",
                "env":[{"name":"TOKEN","valueFrom":{"secretKeyRef":{"name":"creds","key":"token"}}},
                       {"name":"REGION","valueFrom":{"configMapKeyRef":{"name":"settings","key":"region"}}},
                       {"name":"MODE","value":"literal"}],
                "envFrom":[{"configMapRef":{"name":"bulk"}}]}],
              "volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data-claim"}},
                         {"name":"conf","configMap":{"name":"app-config"}},
                         {"name":"keys","secret":{"secretName":"tls"}},
                         {"name":"bundle","projected":{"sources":[{"configMap":{"name":"ca"}},{"secret":{"name":"bundle-key"}}]}},
                         {"name":"scratch","emptyDir":{}}]}});
        let m = project(&pod);
        let lab = |kind: &str, name: &str| (kind.to_owned(), name.to_owned(), "lab".to_owned());
        assert_eq!(
            linked(&m, "Volumes", "Source"),
            [
                lab("PersistentVolumeClaim", "data-claim"),
                lab("ConfigMap", "app-config"),
                lab("Secret", "tls")
            ]
        );
        assert_eq!(linked(&m, "Volumes", "ConfigMap"), [lab("ConfigMap", "ca")]);
        assert_eq!(
            linked(&m, "Volumes", "Secret"),
            [lab("Secret", "bundle-key")]
        );
        assert!(linked(&m, "Volumes", "Type").is_empty());
        assert_eq!(linked(&m, ENVIRONMENT, "TOKEN"), [lab("Secret", "creds")]);
        assert_eq!(
            linked(&m, ENVIRONMENT, "REGION"),
            [lab("ConfigMap", "settings")]
        );
        assert_eq!(
            linked(&m, ENVIRONMENT, "All of ConfigMap bulk"),
            [lab("ConfigMap", "bulk")]
        );
        assert!(linked(&m, ENVIRONMENT, "MODE").is_empty());
        assert!(
            m.links.iter().all(|l| l.uid.is_empty()),
            "sources open by name"
        );
        // A Deployment's template links the same way.
        let deployment = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"web","namespace":"lab"},
            "spec":{"template":{"spec":{"containers":[{"name":"app","image":"app:1"}],
                "volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"shared"}}]}}}});
        assert_eq!(
            linked(&project(&deployment), "Volumes", "Source"),
            [lab("PersistentVolumeClaim", "shared")]
        );
    }
}
