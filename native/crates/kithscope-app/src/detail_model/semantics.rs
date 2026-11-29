//! Source-aware defaults and API-version normalization. No inferred health/metrics.
use super::*;

pub(super) fn builtin_kind<'a>(o: &Value, kind: &'a str) -> &'a str {
    // Missing apiVersion is accepted for pure projections/fixtures. A declared
    // foreign group must never acquire built-in behavior merely by sharing a name.
    let group = o
        .get("apiVersion")
        .and_then(Value::as_str)
        .map(|v| v.split_once('/').map_or("", |(group, _)| group));
    let expected = match kind {
        "Pod"
        | "Service"
        | "Endpoints"
        | "ConfigMap"
        | "Secret"
        | "Node"
        | "Namespace"
        | "PersistentVolume"
        | "PersistentVolumeClaim"
        | "ServiceAccount"
        | "ResourceQuota"
        | "LimitRange" => "",
        "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet" => "apps",
        "Job" | "CronJob" => "batch",
        "Ingress" | "IngressClass" | "NetworkPolicy" => "networking.k8s.io",
        "EndpointSlice" => "discovery.k8s.io",
        "PriorityClass" => "scheduling.k8s.io",
        "RuntimeClass" => "node.k8s.io",
        "APIService" => "apiregistration.k8s.io",
        "CertificateSigningRequest" => "certificates.k8s.io",
        "HorizontalPodAutoscaler" => "autoscaling",
        "PodDisruptionBudget" => "policy",
        "StorageClass" | "CSINode" | "CSIDriver" | "VolumeAttachment" => "storage.k8s.io",
        "Role" | "ClusterRole" | "RoleBinding" | "ClusterRoleBinding" => {
            "rbac.authorization.k8s.io"
        }
        "CustomResourceDefinition" => "apiextensions.k8s.io",
        "MutatingWebhookConfiguration"
        | "ValidatingWebhookConfiguration"
        | "ValidatingAdmissionPolicy"
        | "ValidatingAdmissionPolicyBinding" => "admissionregistration.k8s.io",
        "Event" if group.is_none_or(|g| g == "events.k8s.io" || g.is_empty()) => return kind,
        _ => return "",
    };
    if group.is_none_or(|g| g == expected) {
        kind
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn field(o: Value, name: &str) -> String {
        project(&o)
            .sections
            .into_iter()
            .flat_map(|s| s.fields)
            .find(|f| f.name == name)
            .unwrap()
            .value
    }
    #[test]
    fn defaults_are_explicit_and_foreign_kinds_keep_neutral_semantics() {
        assert_eq!(
            field(json!({"kind":"ServiceAccount"}), "Automount token"),
            "Yes"
        );
        let config = project(&json!({"kind":"ConfigMap"}));
        assert!(
            !config
                .sections
                .iter()
                .flat_map(|s| &s.fields)
                .any(|f| f.name == "Type")
        );
        let foreign = project(
            &json!({"apiVersion":"example.io/v1","kind":"Deployment","spec":{"replicas":1},"status":{"availableReplicas":1}}),
        );
        assert!(foreign.status.is_empty());
        assert!(!foreign.sections.iter().any(|s| s.title == "Rollout"));
    }
    #[test]
    fn storage_defaults_preserve_api_meaning() {
        assert_eq!(
            field(json!({"kind":"StorageClass"}), "Reclaim policy"),
            "Delete"
        );
        assert_eq!(
            field(json!({"kind":"PersistentVolume"}), "Reclaim policy"),
            "Retain"
        );
        assert_eq!(
            field(
                json!({"kind":"PersistentVolumeClaim","spec":{"storageClassName":""}}),
                "Storage class"
            ),
            "None"
        );
        assert_eq!(
            field(json!({"kind":"PersistentVolumeClaim"}), "Storage class"),
            "—"
        );
        assert_eq!(
            field(json!({"kind":"PersistentVolumeClaim"}), "Volume mode"),
            "Filesystem"
        );
        assert_eq!(
            field(
                json!({"kind":"StorageClass","allowVolumeExpansion":false}),
                "Expansion"
            ),
            "No"
        );
    }
}
