//! Starting YAML for New resource. Common built-in kinds get a short, valid
//! object; any other served type gets its apiVersion, kind and metadata.
use kithscope_kube::dynamic as api;

/// The draft text for `resource` (blank without one) in `namespace`.
pub(crate) fn template(resource: Option<&api::ResourceType>, namespace: &str) -> String {
    let Some(resource) = resource else {
        return format!(
            "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: new-configmap\n  namespace: {namespace}\ndata: {{}}\n"
        );
    };
    let name = format!("new-{}", resource.kind.to_ascii_lowercase());
    let metadata = if resource.namespaced {
        format!("metadata:\n  name: {name}\n  namespace: {namespace}\n")
    } else {
        format!("metadata:\n  name: {name}\n")
    };
    let head = format!(
        "apiVersion: {}\nkind: {}\n{metadata}",
        resource.api_version(),
        resource.kind
    );
    let pod = |indent: &str| {
        format!(
            "{indent}containers:\n{indent}  - name: app\n{indent}    image: nginx:1.27\n{indent}    ports:\n{indent}      - containerPort: 80\n"
        )
    };
    let workload = |extra: &str| {
        format!(
            "spec:\n{extra}  selector:\n    matchLabels:\n      app: {name}\n  template:\n    metadata:\n      labels:\n        app: {name}\n    spec:\n{}",
            pod("      ")
        )
    };
    let body = match (resource.group.as_str(), resource.kind.as_str()) {
        ("", "Pod") => format!("spec:\n{}", pod("  ")),
        ("apps", "Deployment") => workload("  replicas: 1\n"),
        ("apps", "StatefulSet") => workload(&format!("  serviceName: {name}\n  replicas: 1\n")),
        ("apps", "DaemonSet") => workload(""),
        ("", "Service") => format!(
            "spec:\n  selector:\n    app: {name}\n  ports:\n    - port: 80\n      targetPort: 80\n"
        ),
        ("", "ConfigMap") => "data:\n  key: value\n".into(),
        ("", "Secret") => "type: Opaque\nstringData:\n  key: value\n".into(),
        ("", "ServiceAccount") | ("", "Namespace") => String::new(),
        ("", "PersistentVolumeClaim") => "spec:\n  accessModes:\n    - ReadWriteOnce\n  resources:\n    requests:\n      storage: 1Gi\n".into(),
        ("batch", "Job") => "spec:\n  backoffLimit: 0\n  template:\n    spec:\n      restartPolicy: Never\n      containers:\n        - name: job\n          image: busybox:1.36\n          command: [\"sh\", \"-c\", \"echo done\"]\n"
            .into(),
        ("batch", "CronJob") => "spec:\n  schedule: \"0 * * * *\"\n  jobTemplate:\n    spec:\n      template:\n        spec:\n          restartPolicy: OnFailure\n          containers:\n            - name: job\n              image: busybox:1.36\n              command: [\"sh\", \"-c\", \"echo done\"]\n"
            .into(),
        ("networking.k8s.io", "Ingress") => format!(
            "spec:\n  rules:\n    - host: example.local\n      http:\n        paths:\n          - path: /\n            pathType: Prefix\n            backend:\n              service:\n                name: {name}\n                port:\n                  number: 80\n"
        ),
        _ => String::new(),
    };
    format!("{head}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(group: &str, version: &str, kind: &str, namespaced: bool) -> api::ResourceType {
        api::ResourceType {
            group: group.into(),
            version: version.into(),
            plural: format!("{}s", kind.to_ascii_lowercase()),
            kind: kind.into(),
            namespaced,
            ..Default::default()
        }
    }

    fn built_in() -> Vec<api::ResourceType> {
        vec![
            kind("", "v1", "Pod", true),
            kind("apps", "v1", "Deployment", true),
            kind("apps", "v1", "StatefulSet", true),
            kind("apps", "v1", "DaemonSet", true),
            kind("", "v1", "Service", true),
            kind("", "v1", "ConfigMap", true),
            kind("", "v1", "Secret", true),
            kind("", "v1", "ServiceAccount", true),
            kind("", "v1", "Namespace", false),
            kind("", "v1", "PersistentVolumeClaim", true),
            kind("batch", "v1", "Job", true),
            kind("batch", "v1", "CronJob", true),
            kind("networking.k8s.io", "v1", "Ingress", true),
            kind("sample.io", "v1", "Widget", true),
        ]
    }

    /// Writes each template to `KITHSCOPE_TEMPLATE_DUMP` for a server dry run in an
    /// owned cluster's run namespace (`kubectl create --dry-run=server`).
    #[test]
    #[ignore = "Writes templates for an explicit owned-cluster dry run"]
    fn dump_templates_for_a_server_dry_run() {
        let dir = std::path::PathBuf::from(std::env::var("KITHSCOPE_TEMPLATE_DUMP").unwrap());
        let namespace = std::env::var("KITHSCOPE_TEMPLATE_NAMESPACE").unwrap();
        for resource in built_in().into_iter().filter(|r| r.group != "sample.io") {
            let text = template(Some(&resource), &namespace);
            std::fs::write(dir.join(format!("{}.yaml", resource.kind)), text).unwrap();
        }
    }

    #[test]
    fn every_template_parses_as_one_object_of_its_type() {
        for resource in built_in() {
            let text = template(Some(&resource), "team");
            let value = kithscope_kube::operations::parse_resource_yaml(&text)
                .unwrap_or_else(|_| panic!("{} template: {text}", resource.kind));
            assert_eq!(value["apiVersion"], resource.api_version());
            assert_eq!(value["kind"], resource.kind.as_str());
            assert_eq!(
                value["metadata"]["namespace"].as_str(),
                resource.namespaced.then_some("team")
            );
        }
        let blank =
            kithscope_kube::operations::parse_resource_yaml(&template(None, "team")).unwrap();
        assert_eq!(blank["metadata"]["namespace"], "team");
    }
}
