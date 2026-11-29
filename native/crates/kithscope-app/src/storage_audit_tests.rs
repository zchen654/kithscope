//! Storage lists and detail pages in the actual TSX workflow against the
//! owned loopback API: per-kind columns, a computed sort, the detail pages'
//! key sections and the resources they open. Every request is a GET.
use super::{Fixture, connect, shows_all};
use crate::test_wait::StateWait;
use serde_json::{Value, json};
use std::time::Duration;

/// Owned storage objects: three claims (bound, pending, larger than asked),
/// their volume, class, attachment, CSI driver and CSI node.
fn storage_fixture(fixture: &Fixture) {
    let meta = |name: &str, namespace: Option<&str>| {
        let mut m = json!({"name":name,"uid":format!("owned-{name}-uid"),"resourceVersion":"st-1","creationTimestamp":"2026-11-10T00:00:00Z"});
        if let Some(ns) = namespace {
            m["namespace"] = json!(ns);
        }
        m
    };
    let claim = |name: &str, request: &str, status: Value| {
        json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":meta(name, Some("test")),
            "spec":{"accessModes":[if name == "scratch" {"ReadWriteMany"} else {"ReadWriteOnce"}],"resources":{"requests":{"storage":request}},"storageClassName":"fast","volumeName":if name == "orders-db" {json!("pvc-orders")} else {Value::Null}},
            "status":status})
    };
    let mut class = json!({"apiVersion":"storage.k8s.io/v1","kind":"StorageClass","metadata":meta("fast", None),"provisioner":"csi.example.com","reclaimPolicy":"Delete","volumeBindingMode":"WaitForFirstConsumer","allowVolumeExpansion":true,"parameters":{"type":"ssd"}});
    class["metadata"]["annotations"] =
        json!({"storageclass.kubernetes.io/is-default-class":"true"});
    fixture.control(
        "storage-audit.json",
        &json!({
            "persistentvolumeclaims":[
                claim("orders-db","10Gi",json!({"phase":"Bound","accessModes":["ReadWriteOnce"],"capacity":{"storage":"10Gi"}})),
                claim("scratch","1Gi",json!({"phase":"Pending"})),
                claim("archive","50Gi",json!({"phase":"Bound","accessModes":["ReadWriteOnce"],"capacity":{"storage":"100Gi"}})),
            ],
            "persistentvolumes":[{"apiVersion":"v1","kind":"PersistentVolume","metadata":meta("pvc-orders", None),
                "spec":{"capacity":{"storage":"10Gi"},"accessModes":["ReadWriteOnce"],"persistentVolumeReclaimPolicy":"Delete","storageClassName":"fast",
                    "claimRef":{"kind":"PersistentVolumeClaim","namespace":"test","name":"orders-db","uid":"owned-orders-db-uid"},
                    "csi":{"driver":"csi.example.com","volumeHandle":"vol-orders","fsType":"ext4"},
                    "nodeAffinity":{"required":{"nodeSelectorTerms":[{"matchExpressions":[{"key":"topology.kubernetes.io/zone","operator":"In","values":["zone-a"]}]}]}}},
                "status":{"phase":"Bound"}}],
            "storageclasses":[class],
            "volumeattachments":[{"apiVersion":"storage.k8s.io/v1","kind":"VolumeAttachment","metadata":meta("csi-orders", None),
                "spec":{"attacher":"csi.example.com","nodeName":"owned-node","source":{"persistentVolumeName":"pvc-orders"}},"status":{"attached":true}}],
            "csidrivers":[{"apiVersion":"storage.k8s.io/v1","kind":"CSIDriver","metadata":meta("csi.example.com", None),"spec":{"attachRequired":true,"podInfoOnMount":false,"volumeLifecycleModes":["Persistent","Ephemeral"]}}],
            "csinodes":[{"apiVersion":"storage.k8s.io/v1","kind":"CSINode","metadata":meta("owned-node", None),"spec":{"drivers":[{"name":"csi.example.com","nodeID":"owned-node","allocatable":{"count":25}}]}}]
        }),
    );
}
fn in_order<T: AsRef<str>>(texts: &[T], names: &[&str]) -> bool {
    let at: Vec<Option<usize>> = names
        .iter()
        .map(|n| texts.iter().position(|t| t.as_ref() == *n))
        .collect();
    at.iter().all(Option::is_some) && at.windows(2).all(|w| w[0] < w[1])
}

/// Each Storage list shows its kind's columns; capacities sort by size; the
/// claim, volume and class pages lead with their facts and open the class
/// and claim they name.
#[test]
fn actual_tsx_storage_lists_show_per_kind_columns_sort_by_size_and_open_named_resources() {
    let fixture = Fixture::new();
    storage_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Storage").unwrap();
    app.wait_state("label:PersistentVolumeClaims").unwrap();
    app.press("label:PersistentVolumeClaims").unwrap();
    app.wait_state("text:100Gi (50Gi requested)").unwrap();
    shows_all(
        &app,
        &[
            "Capacity",
            "Access modes",
            "Storage class",
            "Volume",
            "Age",
            "10Gi",
            "1Gi",
            "RWO",
            "RWX",
            "fast",
            "pvc-orders",
            "Progressing",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );
    // Capacity sorts by size, not text: 1Gi, 10Gi, 100Gi.
    app.press("id:sort:capacity").unwrap();
    app.wait_until("sorted by capacity", Duration::from_secs(10), |screen| {
        in_order(&screen.texts(), &["scratch", "orders-db", "archive"])
    })
    .unwrap();
    app.press("id:sort:capacity").unwrap();
    app.wait_until(
        "sorted by capacity, descending",
        Duration::from_secs(10),
        |screen| in_order(&screen.texts(), &["archive", "orders-db", "scratch"]),
    )
    .unwrap();
    // The claim leads with its size, modes, class and volume; the class opens.
    app.press("text:orders-db").unwrap();
    app.wait_state("text:Requested").unwrap();
    shows_all(
        &app,
        &["Claim", "ReadWriteOnce", "Volume mode", "Filesystem"],
    );
    app.press("label:Open Storage class fast").unwrap();
    app.wait_state("label:Resource details StorageClass fast")
        .unwrap();
    app.press("label:Close resource inspector").unwrap();

    app.press("label:PersistentVolumes").unwrap();
    app.wait_state("text:test/orders-db").unwrap();
    shows_all(
        &app,
        &[
            "Reclaim policy",
            "Phase",
            "Claim",
            "Source",
            "Bound",
            "Delete",
            "csi.example.com",
        ],
    );
    app.press("text:pvc-orders").unwrap();
    app.wait_state("text:Volume handle").unwrap();
    shows_all(
        &app,
        &[
            "vol-orders",
            "Node affinity",
            "topology.kubernetes.io/zone in (zone-a)",
        ],
    );
    app.press("label:Open Claim test/orders-db").unwrap();
    app.wait_state("label:Resource details PersistentVolumeClaim orders-db")
        .unwrap();
    app.press("label:Close resource inspector").unwrap();

    app.press("label:StorageClasses").unwrap();
    app.wait_state("text:WaitForFirstConsumer").unwrap();
    shows_all(
        &app,
        &["Provisioner", "Binding mode", "Expansion", "Default", "Yes"],
    );
    app.press("text:fast").unwrap();
    app.wait_state("text:Parameters").unwrap();
    shows_all(&app, &["type", "ssd", "Reclaim policy"]);
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Volume Attachments").unwrap();
    app.wait_state("text:csi-orders").unwrap();
    shows_all(&app, &["Attacher", "PV", "Attached", "owned-node", "Yes"]);

    app.press("label:CSI drivers").unwrap();
    app.wait_state("text:Persistent, Ephemeral").unwrap();
    shows_all(&app, &["Attach required", "Pod info on mount", "Modes"]);

    app.press("label:CSI nodes").unwrap();
    app.wait_state("text:owned-node").unwrap();
    shows_all(&app, &["Drivers", "csi.example.com"]);
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "Storage lists and details only read"
    );
}
