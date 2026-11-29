//! Kubernetes condition polarity is defined by its type, not by the word False.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConditionAttention {
    None,
    Warning,
    Failure,
}

pub fn attention(name: &str, status: &str) -> ConditionAttention {
    use ConditionAttention::*;
    let negative = matches!(
        name,
        "DiskPressure"
            | "MemoryPressure"
            | "PIDPressure"
            | "NetworkUnavailable"
            | "ReplicaFailure"
            | "FileSizeExceeded"
            | "Failed"
            | "Degraded"
            | "NamespaceDeletionDiscoveryFailure"
            | "NamespaceDeletionGroupVersionParsingFailure"
            | "NamespaceDeletionContentFailure"
    );
    let positive = matches!(
        name,
        "Ready"
            | "Available"
            | "PodScheduled"
            | "Initialized"
            | "ContainersReady"
            | "PodReadyToStartContainers"
            | "NamesAccepted"
            | "Established"
            | "AbleToScale"
            | "ScalingActive"
    );
    if (negative || positive) && status == "Unknown" {
        Warning
    } else if (negative && status == "True") || (positive && status == "False") {
        Failure
    } else if (matches!(
        name,
        "ScalingLimited" | "NamespaceContentRemaining" | "NamespaceFinalizersRemaining"
    ) && status == "True")
        || (name == "DisruptionAllowed" && status == "False")
    {
        Warning
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn false_is_not_a_generic_failure() {
        assert_eq!(
            attention("FileSizeExceeded", "False"),
            ConditionAttention::None
        );
        assert_eq!(
            attention("CustomOperatorCondition", "False"),
            ConditionAttention::None
        );
        assert_eq!(
            attention("CustomPressure", "True"),
            ConditionAttention::None
        );
        assert_eq!(attention("Ready", "False"), ConditionAttention::Failure);
        assert_eq!(
            attention("MemoryPressure", "True"),
            ConditionAttention::Failure
        );
    }
    #[test]
    fn constraints_are_not_application_failure() {
        assert_eq!(
            attention("DisruptionAllowed", "False"),
            ConditionAttention::Warning
        );
        assert_eq!(
            attention("ScalingLimited", "True"),
            ConditionAttention::Warning
        );
        assert_eq!(attention("Ready", "Unknown"), ConditionAttention::Warning);
        assert_eq!(
            attention("NamespaceDeletionDiscoveryFailure", "False"),
            ConditionAttention::None
        );
        assert_eq!(
            attention("NamespaceDeletionContentFailure", "True"),
            ConditionAttention::Failure
        );
        assert_eq!(
            attention("NamespaceContentRemaining", "True"),
            ConditionAttention::Warning
        );
    }
}
