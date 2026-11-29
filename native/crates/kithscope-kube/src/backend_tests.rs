//! Resource rows, pages and health read models.
use super::*;
use crate::{backend::*, dynamic::*};
use serde_json::{Value, json};
fn resource() -> ResourceType {
    ResourceType {
        group: "sample.io".into(),
        version: "v1".into(),
        plural: "widgets".into(),
        kind: "Widget".into(),
        namespaced: true,
        verbs: ["get", "list"].into_iter().map(str::to_owned).collect(),
        ..Default::default()
    }
}
fn object(uid: &str, replicas: u64) -> Value {
    json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":uid,"resourceVersion":"opaque","annotations":{"factual":"retained"}},"spec":{"replicas":replicas},"status":{"observation":"not a health condition"}})
}
fn response(value: Value) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(&value).unwrap())
}
#[test]
fn configuration_facts_do_not_invent_runtime_health_or_echo_values() {
    let stamp = Stamp {
        connection: "fixture".into(),
        epoch: 1,
        generation: 1,
    };
    for (version, kind) in [
        ("v1", "Secret"),
        ("v1", "ConfigMap"),
        ("rbac.authorization.k8s.io/v1", "Role"),
        ("v1", "Service"),
        ("storage.k8s.io/v1", "StorageClass"),
        ("policy/v1", "PodDisruptionBudget"),
    ] {
        let resource = ResourceType {
            kind: kind.into(),
            version: "v1".into(),
            ..self::resource()
        };
        let object = json!({"apiVersion":version,"kind":kind,"metadata":{"name":"one","namespace":"test","uid":"owned"},"data":{"password":"sensitive-fixture-value"}});
        let row = resource_row(&stamp, &resource, &object).unwrap();
        assert_eq!(row.health, Health::NotApplicable, "{kind}");
        assert!(!row.summary.contains("health"));
        assert!(!row.summary.contains("sensitive-fixture-value"));
        if kind == "Secret" || kind == "ConfigMap" {
            let masked = resource_row(&stamp, &resource, &crate::dynamic::redact(object)).unwrap();
            assert!(
                !masked.summary.contains("0 keys"),
                "Redaction is not an empty inventory"
            );
        }
    }
    assert!(
        reports_health("example.io", "Secret"),
        "Custom kinds do not inherit core Secret semantics"
    );
    let unknown = resource_row(&stamp, &resource(), &object("uid", 2)).unwrap();
    assert_eq!(unknown.health, Health::Unknown);
}

#[test]
fn operational_status_uses_kind_specific_evidence() {
    let stamp = Stamp {
        connection: "fixture".into(),
        epoch: 1,
        generation: 1,
    };
    for (version, kind, status, health) in [
        (
            "autoscaling/v2",
            "HorizontalPodAutoscaler",
            json!({"conditions":[{"type":"AbleToScale","status":"True"},{"type":"ScalingActive","status":"True"},{"type":"ScalingLimited","status":"True"}]}),
            Health::Healthy,
        ),
        (
            "autoscaling/v2",
            "HorizontalPodAutoscaler",
            json!({"conditions":[{"type":"ScalingActive","status":"False"}]}),
            Health::Unhealthy,
        ),
        (
            "apiextensions.k8s.io/v1",
            "CustomResourceDefinition",
            json!({"conditions":[{"type":"Established","status":"True"}]}),
            Health::Healthy,
        ),
        (
            "storage.k8s.io/v1",
            "VolumeAttachment",
            json!({"attached":false}),
            Health::Progressing,
        ),
        (
            "storage.k8s.io/v1",
            "VolumeAttachment",
            json!({}),
            Health::Unknown,
        ),
        (
            "storage.k8s.io/v1",
            "VolumeAttachment",
            json!({"attached":true,"attachError":{"message":"Synthetic attachment error"}}),
            Health::Unhealthy,
        ),
    ] {
        let object = json!({"apiVersion":version,"kind":kind,"metadata":{"name":"one","namespace":"test","uid":"owned"},"status":status});
        assert_eq!(
            resource_row(&stamp, &resource(), &object).unwrap().health,
            health,
            "{kind}"
        );
    }
}

#[test]
fn node_health_distinguishes_pressure_from_cordoning_and_false_conditions() {
    let resource = ResourceType {
        version: "v1".into(),
        kind: "Node".into(),
        plural: "nodes".into(),
        ..Default::default()
    };
    let stamp = Stamp {
        connection: "fixture".into(),
        epoch: 1,
        generation: 1,
    };
    for (pressure, cordoned, health) in [
        ("False", false, Health::Healthy),
        ("True", false, Health::Unhealthy),
        ("False", true, Health::Healthy),
    ] {
        let node = json!({"apiVersion":"v1","kind":"Node","metadata":{"name":"node","uid":"n"},"spec":{"unschedulable":cordoned},"status":{"conditions":[{"type":"Ready","status":"True"},{"type":"MemoryPressure","status":pressure}]}});
        let row = resource_row(&stamp, &resource, &node).unwrap();
        assert_eq!(row.health, health);
        if cordoned {
            assert_eq!(row.summary, "Cordoned");
        }
    }
}
#[tokio::test]
async fn bounded_frontend_pages_preserve_stamp_selection_identity_and_unknown_health() {
    let connection = crate::tests::fake(|_| response(json!({})));
    let stamp = connection.stamp(99);
    let snapshot = ResourceSnapshot {
        stamp: stamp.clone(),
        revision: 7,
        state: ResourceState::Ready,
        objects: Arc::new(
            (0..129)
                .map(|index| object(&format!("uid-{index}"), 2))
                .collect(),
        ),
    };
    let page = resource_page(&snapshot, &resource(), 1, 128).unwrap();
    assert_eq!(page.stamp, stamp);
    assert_eq!(page.rows.len(), 128);
    assert_eq!(page.rows[0].target.as_ref().unwrap().uid, "uid-1");
    assert_eq!(page.total, 129);
    assert!(
        page.rows.iter().all(|row| row.health == Health::Unknown
            && row.ready.is_none()
            && row.desired.is_none())
    );
    assert!(resource_page(&snapshot, &resource(), 0, 129).is_err());
    assert!(resource_page(&snapshot, &resource(), 130, 1).is_err());
}
#[tokio::test]
async fn volatile_read_only_rows_do_not_invent_target_uid_or_resource_version() {
    let connection = crate::tests::fake(|_| {
        response(
            json!({"apiVersion":"metrics.k8s.io/v1beta1","kind":"PodMetricsList","metadata":{},"items":[{"metadata":{"name":"one","namespace":"test"},"timestamp":"2026-11-06T00:00:00Z","containers":[{"name":"main","usage":{"cpu":"5m","memory":"1Mi"}}]}]}),
        )
    });
    let resource = ResourceType {
        group: "metrics.k8s.io".into(),
        version: "v1beta1".into(),
        plural: "pods".into(),
        kind: "PodMetrics".into(),
        namespaced: true,
        verbs: ["get".into(), "list".into()].into_iter().collect(),
        ..Default::default()
    };
    let result = connection
        .resource_list(&resource, Some("test"), &ResourceQuery::default(), 55)
        .await
        .unwrap();
    assert!(result.resource_version.is_empty());
    assert!(result.objects[0]["metadata"].get("uid").is_none());
    let snapshot = ResourceSnapshot {
        stamp: result.stamp,
        revision: 1,
        state: ResourceState::Ready,
        objects: Arc::new(result.objects),
    };
    let page = resource_page(&snapshot, &resource, 0, 1).unwrap();
    assert_eq!(page.rows[0].name, "one");
    assert!(page.rows[0].uid.is_none());
    assert!(page.rows[0].target.is_none());
    let mut persistent = resource;
    persistent.verbs.insert("watch".into());
    assert_eq!(
        connection
            .resource_list(&persistent, Some("test"), &ResourceQuery::default(), 56)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}
