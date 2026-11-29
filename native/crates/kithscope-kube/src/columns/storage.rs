//! PersistentVolumeClaims, PersistentVolumes, StorageClasses,
//! VolumeAttachments, CSIDrivers and CSINodes.
use super::{Align, Cell, CellTone, Column, Kind, SortKey};
use crate::metrics::quantity;
use serde_json::Value;

const fn column(
    key: &'static str,
    title: &'static str,
    width: f32,
    priority: u8,
    grow: bool,
) -> Column {
    Column {
        key,
        title,
        width,
        align: Align::Start,
        sortable: true,
        priority,
        grow,
    }
}
const fn end(column: Column) -> Column {
    Column {
        align: Align::End,
        ..column
    }
}
fn array<'a>(object: &'a Value, pointer: &str) -> &'a [Value] {
    object
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn string<'a>(object: &'a Value, pointer: &str) -> Option<&'a str> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
fn boolean(object: &Value, pointer: &str) -> Option<bool> {
    object.pointer(pointer).and_then(Value::as_bool)
}
/// At most `limit` items joined by ", ", then "+N".
fn list(items: impl IntoIterator<Item = String>, limit: usize) -> String {
    let items: Vec<String> = items.into_iter().collect();
    let mut text = items
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > limit {
        text.push_str(&format!(" +{}", items.len() - limit));
    }
    text
}
fn text_or_missing(value: Option<&str>) -> Cell {
    value.map_or_else(Cell::missing, Cell::text)
}
/// "Yes" sorts before "No".
fn yes_no(value: bool) -> Cell {
    if value {
        Cell::sorted("Yes", Some(SortKey::Number(0.)))
    } else {
        Cell::sorted("No", Some(SortKey::Number(1.)))
    }
}
/// An access mode as kubectl abbreviates it.
pub(crate) fn access_mode(mode: &str) -> &str {
    match mode {
        "ReadWriteOnce" => "RWO",
        "ReadOnlyMany" => "ROX",
        "ReadWriteMany" => "RWX",
        "ReadWriteOncePod" => "RWOP",
        other => other,
    }
}
fn access_modes(modes: &[Value]) -> Cell {
    let short: Vec<String> = modes
        .iter()
        .filter_map(Value::as_str)
        .map(|m| access_mode(m).to_owned())
        .collect();
    if short.is_empty() {
        Cell::missing()
    } else {
        Cell::text(list(short, 4))
    }
}
/// A claim's access modes: what it was bound with, else what it asks for.
pub fn claim_access_modes(o: &Value) -> &[Value] {
    let bound = array(o, "/status/accessModes");
    if bound.is_empty() {
        array(o, "/spec/accessModes")
    } else {
        bound
    }
}

pub(crate) static PERSISTENT_VOLUME_CLAIM: Kind = Kind {
    columns: &[
        end(column("capacity", "Capacity", 112., 1, false)),
        column("access-modes", "Access modes", 104., 2, false),
        column("/spec/storageClassName", "Storage class", 140., 2, false),
        column("/spec/volumeName", "Volume", 200., 3, true),
        column("volume-mode", "Volume mode", 104., 5, false),
    ],
    cells: persistent_volume_claim,
};
/// A claim's size: the bound capacity, the request while unbound, and both
/// when they differ (`10Gi → 20Gi` while an expansion is pending, `5Gi (1Gi
/// requested)` when the volume is larger than asked for).
pub(crate) fn claim_capacity(o: &Value) -> Option<(String, f64)> {
    let requested = string(o, "/spec/resources/requests/storage");
    let capacity = string(o, "/status/capacity/storage");
    let size = |q: &str| quantity(q).unwrap_or(f64::MAX);
    Some(match (capacity, requested) {
        (None, None) => return None,
        (Some(c), None) => (c.into(), size(c)),
        (None, Some(r)) => (r.into(), size(r)),
        (Some(c), Some(r)) => match (quantity(c), quantity(r)) {
            (Some(cb), Some(rb)) if rb > cb => (format!("{c} → {r}"), cb),
            (Some(cb), Some(rb)) if cb > rb => (format!("{c} ({r} requested)"), cb),
            _ => (c.into(), size(c)),
        },
    })
}
/// A volume or claim phase that warns: Failed and Lost are danger, Pending a
/// warning.
pub(crate) fn phase_tone(phase: Option<&str>) -> Option<CellTone> {
    match phase? {
        "Failed" | "Lost" => Some(CellTone::Danger),
        "Pending" => Some(CellTone::Warning),
        _ => None,
    }
}
fn persistent_volume_claim(o: &Value) -> Vec<Cell> {
    // A Lost claim's volume is gone; the Status column carries the rest.
    let lost = (string(o, "/status/phase") == Some("Lost")).then_some(CellTone::Danger);
    vec![
        claim_capacity(o).map_or_else(Cell::missing, |(text, size)| Cell::number(text, size)),
        access_modes(claim_access_modes(o)),
        text_or_missing(string(o, "/spec/storageClassName")),
        text_or_missing(string(o, "/spec/volumeName")).toned(lost),
        Cell::text(string(o, "/spec/volumeMode").unwrap_or("Filesystem")),
    ]
}

pub(crate) static PERSISTENT_VOLUME: Kind = Kind {
    columns: &[
        end(column("capacity", "Capacity", 96., 1, false)),
        column("access-modes", "Access modes", 104., 2, false),
        column(
            "/spec/persistentVolumeReclaimPolicy",
            "Reclaim policy",
            108.,
            3,
            false,
        ),
        column("/status/phase", "Phase", 96., 1, false),
        column("claim", "Claim", 200., 1, true),
        column("/spec/storageClassName", "Storage class", 140., 2, false),
        column("source", "Source", 160., 4, true),
    ],
    cells: persistent_volume,
};
/// The claim a volume is bound to as `namespace/name`.
pub fn claim_ref(o: &Value) -> Option<String> {
    let name = string(o, "/spec/claimRef/name")?;
    Some(match string(o, "/spec/claimRef/namespace") {
        Some(namespace) => format!("{namespace}/{name}"),
        None => name.into(),
    })
}
/// Volume sources a PersistentVolume can name, in the order they are read.
pub(crate) const SOURCES: &[&str] = &[
    "csi",
    "nfs",
    "local",
    "hostPath",
    "awsElasticBlockStore",
    "azureDisk",
    "azureFile",
    "gcePersistentDisk",
    "iscsi",
    "fc",
    "rbd",
    "cephfs",
    "glusterfs",
    "cinder",
    "flexVolume",
    "vsphereVolume",
    "portworxVolume",
    "scaleIO",
    "storageos",
    "photonPersistentDisk",
    "quobyte",
    "flocker",
];
/// The volume's source key (`csi`, `nfs`, …), if it names a known one.
pub fn source_kind(o: &Value) -> Option<&'static str> {
    SOURCES
        .iter()
        .copied()
        .find(|s| o["spec"].get(*s).is_some_and(Value::is_object))
}
/// What backs a volume in a few words: the CSI driver, `server:/path` for
/// NFS, the path of a host or local volume, else the source's name.
pub fn source_summary(o: &Value) -> Option<String> {
    let kind = source_kind(o)?;
    let source = &o["spec"][kind];
    Some(match kind {
        "csi" => string(source, "/driver").unwrap_or("CSI").into(),
        "nfs" => format!(
            "NFS {}:{}",
            string(source, "/server").unwrap_or("?"),
            string(source, "/path").unwrap_or("/")
        ),
        "hostPath" => format!("Host path {}", string(source, "/path").unwrap_or("?")),
        "local" => format!("Local {}", string(source, "/path").unwrap_or("?")),
        other => other.into(),
    })
}
fn persistent_volume(o: &Value) -> Vec<Cell> {
    let capacity = string(o, "/spec/capacity/storage");
    vec![
        capacity.map_or_else(Cell::missing, |c| {
            Cell::number(c, quantity(c).unwrap_or(f64::MAX))
        }),
        access_modes(array(o, "/spec/accessModes")),
        text_or_missing(string(o, "/spec/persistentVolumeReclaimPolicy")),
        text_or_missing(string(o, "/status/phase")).toned(phase_tone(string(o, "/status/phase"))),
        claim_ref(o).map_or_else(Cell::missing, Cell::text),
        text_or_missing(string(o, "/spec/storageClassName")),
        source_summary(o).map_or_else(Cell::missing, Cell::text),
    ]
}

pub(crate) static STORAGE_CLASS: Kind = Kind {
    columns: &[
        column("/provisioner", "Provisioner", 200., 1, true),
        column("/reclaimPolicy", "Reclaim policy", 108., 2, false),
        column("/volumeBindingMode", "Binding mode", 150., 2, false),
        column("expansion", "Expansion", 88., 3, false),
        column("default", "Default", 80., 1, false),
    ],
    cells: storage_class,
};
const DEFAULT_CLASS: &str = "/metadata/annotations/storageclass.kubernetes.io~1is-default-class";
const BETA_DEFAULT_CLASS: &str =
    "/metadata/annotations/storageclass.beta.kubernetes.io~1is-default-class";
/// Whether the class is the cluster default, and the annotation that says so
/// (the beta annotation is still honoured).
pub fn default_class(o: &Value) -> Option<&'static str> {
    [DEFAULT_CLASS, BETA_DEFAULT_CLASS]
        .into_iter()
        .find(|path| string(o, path) == Some("true"))
}
fn storage_class(o: &Value) -> Vec<Cell> {
    vec![
        text_or_missing(string(o, "/provisioner")),
        Cell::text(string(o, "/reclaimPolicy").unwrap_or("Delete")),
        Cell::text(string(o, "/volumeBindingMode").unwrap_or("Immediate")),
        yes_no(boolean(o, "/allowVolumeExpansion") == Some(true)),
        yes_no(default_class(o).is_some()),
    ]
}

pub(crate) static VOLUME_ATTACHMENT: Kind = Kind {
    columns: &[
        column("/spec/attacher", "Attacher", 180., 2, true),
        column("persistent-volume", "PV", 200., 1, true),
        column("/spec/nodeName", "Node", 160., 1, false),
        column("attached", "Attached", 104., 1, false),
    ],
    cells: volume_attachment,
};
/// Attached, with an attach or detach error winning.
pub fn attachment_state(o: &Value) -> Option<&'static str> {
    let error = |key: &str| o["status"].get(key).is_some_and(|e| !e.is_null());
    if error("attachError") {
        Some("Attach error")
    } else if error("detachError") {
        Some("Detach error")
    } else {
        boolean(o, "/status/attached").map(|a| if a { "Yes" } else { "No" })
    }
}
fn volume_attachment(o: &Value) -> Vec<Cell> {
    let volume = string(o, "/spec/source/persistentVolumeName").or_else(|| {
        o.pointer("/spec/source/inlineVolumeSpec")
            .is_some()
            .then_some("Inline")
    });
    vec![
        text_or_missing(string(o, "/spec/attacher")),
        text_or_missing(volume),
        text_or_missing(string(o, "/spec/nodeName")),
        match attachment_state(o) {
            Some("Yes") => Cell::sorted("Yes", Some(SortKey::Number(0.))),
            Some("No") => Cell::sorted("No", Some(SortKey::Number(1.))),
            Some(error) => Cell::sorted(error, Some(SortKey::Number(2.))),
            None => Cell::missing(),
        },
    ]
}

pub(crate) static CSI_DRIVER: Kind = Kind {
    columns: &[
        column("attach-required", "Attach required", 116., 1, false),
        column("pod-info", "Pod info on mount", 128., 2, false),
        column("storage-capacity", "Storage capacity", 120., 3, false),
        column("/spec/fsGroupPolicy", "FS group policy", 180., 4, false),
        column("modes", "Modes", 160., 1, true),
    ],
    cells: csi_driver,
};
/// A CSIDriver's settings, with the API defaults for unset ones.
pub struct DriverSettings<'a> {
    pub attach_required: bool,
    pub pod_info_on_mount: bool,
    pub storage_capacity: bool,
    pub requires_republish: bool,
    pub fs_group_policy: &'a str,
    pub modes: Vec<&'a str>,
}
pub fn driver_settings(o: &Value) -> DriverSettings<'_> {
    let modes: Vec<&str> = array(o, "/spec/volumeLifecycleModes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    DriverSettings {
        attach_required: boolean(o, "/spec/attachRequired").unwrap_or(true),
        pod_info_on_mount: boolean(o, "/spec/podInfoOnMount").unwrap_or(false),
        storage_capacity: boolean(o, "/spec/storageCapacity").unwrap_or(false),
        requires_republish: boolean(o, "/spec/requiresRepublish").unwrap_or(false),
        fs_group_policy: string(o, "/spec/fsGroupPolicy").unwrap_or("ReadWriteOnceWithFSType"),
        modes: if modes.is_empty() {
            vec!["Persistent"]
        } else {
            modes
        },
    }
}
fn csi_driver(o: &Value) -> Vec<Cell> {
    let s = driver_settings(o);
    vec![
        yes_no(s.attach_required),
        yes_no(s.pod_info_on_mount),
        yes_no(s.storage_capacity),
        Cell::text(s.fs_group_policy),
        Cell::text(s.modes.join(", ")),
    ]
}

pub(crate) static CSI_NODE: Kind = Kind {
    columns: &[column("csi-drivers", "Drivers", 260., 1, true)],
    cells: csi_node,
};
/// The node's registered drivers by name, sorted by how many there are.
fn csi_node(o: &Value) -> Vec<Cell> {
    let drivers = array(o, "/spec/drivers");
    let names: Vec<String> = drivers
        .iter()
        .map(|d| string(d, "/name").unwrap_or("?").to_owned())
        .collect();
    vec![if names.is_empty() {
        Cell::sorted("None", Some(SortKey::Number(0.)))
    } else {
        Cell::number(list(names, 3), drivers.len() as f64)
    }]
}

#[cfg(test)]
mod tests {
    use super::super::{MISSING, compare, for_kind, sort_key};
    use super::*;
    use serde_json::json;
    fn texts(kind: &Kind, o: Value) -> Vec<String> {
        let cells = (kind.cells)(&o);
        assert_eq!(cells.len(), kind.columns.len());
        cells.into_iter().map(|c| c.text).collect()
    }
    #[test]
    fn every_storage_kind_is_registered_under_its_group() {
        for (group, kind) in [
            ("", "PersistentVolumeClaim"),
            ("", "PersistentVolume"),
            ("storage.k8s.io", "StorageClass"),
            ("storage.k8s.io", "VolumeAttachment"),
            ("storage.k8s.io", "CSIDriver"),
            ("storage.k8s.io", "CSINode"),
        ] {
            assert!(for_kind(group, kind).is_some(), "{kind}");
        }
        assert!(for_kind("example.io", "StorageClass").is_none());
    }
    #[test]
    fn claim_columns_read_capacity_modes_class_and_volume() {
        let bound = json!({"spec":{"accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"10Gi"}},"storageClassName":"fast","volumeName":"pvc-0a1b","volumeMode":"Block"},"status":{"phase":"Bound","accessModes":["ReadWriteOnce","ReadOnlyMany"],"capacity":{"storage":"10Gi"}}});
        assert_eq!(
            texts(&PERSISTENT_VOLUME_CLAIM, bound),
            ["10Gi", "RWO, ROX", "fast", "pvc-0a1b", "Block"]
        );
        let pending = json!({"spec":{"accessModes":["ReadWriteOncePod"],"resources":{"requests":{"storage":"1Gi"}},"storageClassName":""},"status":{"phase":"Pending"}});
        assert_eq!(
            texts(&PERSISTENT_VOLUME_CLAIM, pending),
            ["1Gi", "RWOP", MISSING, MISSING, "Filesystem"]
        );
        let growing = json!({"spec":{"resources":{"requests":{"storage":"20Gi"}}},"status":{"capacity":{"storage":"10Gi"}}});
        assert_eq!(texts(&PERSISTENT_VOLUME_CLAIM, growing)[0], "10Gi → 20Gi");
        let rounded = json!({"spec":{"resources":{"requests":{"storage":"1G"}}},"status":{"capacity":{"storage":"5Gi"}}});
        assert_eq!(
            texts(&PERSISTENT_VOLUME_CLAIM, rounded)[0],
            "5Gi (1G requested)"
        );
        let same = json!({"spec":{"resources":{"requests":{"storage":"1024Mi"}}},"status":{"capacity":{"storage":"1Gi"}}});
        assert_eq!(texts(&PERSISTENT_VOLUME_CLAIM, same)[0], "1Gi");
        assert_eq!(
            texts(&PERSISTENT_VOLUME_CLAIM, json!({}))[..2],
            [MISSING, MISSING]
        );
    }
    #[test]
    fn capacities_sort_by_bytes_with_missing_last() {
        let claim = |size: &str| json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","spec":{"resources":{"requests":{"storage":size}}}});
        let (small, large) = (claim("900Mi"), claim("1Gi"));
        assert_eq!(
            compare(
                &sort_key(&small, "capacity"),
                &sort_key(&large, "capacity"),
                false
            ),
            std::cmp::Ordering::Less,
            "900Mi before 1Gi, not by text"
        );
        let none = json!({"apiVersion":"v1","kind":"PersistentVolumeClaim"});
        assert_eq!(
            compare(
                &sort_key(&none, "capacity"),
                &sort_key(&small, "capacity"),
                true
            ),
            std::cmp::Ordering::Greater
        );
        let volume = |size: &str| json!({"apiVersion":"v1","kind":"PersistentVolume","spec":{"capacity":{"storage":size}}});
        assert_eq!(
            compare(
                &sort_key(&volume("2Ti"), "capacity"),
                &sort_key(&volume("500Gi"), "capacity"),
                false
            ),
            std::cmp::Ordering::Greater
        );
    }
    #[test]
    fn volume_columns_name_claim_phase_and_source() {
        let csi = json!({"spec":{"capacity":{"storage":"10Gi"},"accessModes":["ReadWriteOnce"],"persistentVolumeReclaimPolicy":"Delete","storageClassName":"fast","claimRef":{"kind":"PersistentVolumeClaim","namespace":"shop","name":"data","uid":"u1"},"csi":{"driver":"ebs.csi.aws.com","volumeHandle":"vol-1"}},"status":{"phase":"Bound"}});
        assert_eq!(
            texts(&PERSISTENT_VOLUME, csi),
            [
                "10Gi",
                "RWO",
                "Delete",
                "Bound",
                "shop/data",
                "fast",
                "ebs.csi.aws.com"
            ]
        );
        let nfs = json!({"spec":{"capacity":{"storage":"1Ti"},"accessModes":["ReadWriteMany","ReadOnlyMany"],"persistentVolumeReclaimPolicy":"Retain","nfs":{"server":"10.0.0.5","path":"/exports"}},"status":{"phase":"Released"}});
        assert_eq!(
            texts(&PERSISTENT_VOLUME, nfs),
            [
                "1Ti",
                "RWX, ROX",
                "Retain",
                "Released",
                MISSING,
                MISSING,
                "NFS 10.0.0.5:/exports"
            ]
        );
        let local = json!({"spec":{"local":{"path":"/mnt/disks/a"}}});
        assert_eq!(texts(&PERSISTENT_VOLUME, local)[6], "Local /mnt/disks/a");
        let host = json!({"spec":{"hostPath":{"path":"/data"}}});
        assert_eq!(texts(&PERSISTENT_VOLUME, host)[6], "Host path /data");
        let legacy = json!({"spec":{"rbd":{"image":"x"}}});
        assert_eq!(texts(&PERSISTENT_VOLUME, legacy)[6], "rbd");
        assert_eq!(
            texts(&PERSISTENT_VOLUME, json!({}))
                .iter()
                .filter(|t| *t == MISSING)
                .count(),
            7
        );
    }
    #[test]
    fn storage_class_columns_apply_api_defaults_and_both_default_annotations() {
        let o = json!({"metadata":{"annotations":{"storageclass.kubernetes.io/is-default-class":"true"}},"provisioner":"ebs.csi.aws.com","reclaimPolicy":"Retain","volumeBindingMode":"WaitForFirstConsumer","allowVolumeExpansion":true});
        assert_eq!(
            texts(&STORAGE_CLASS, o),
            [
                "ebs.csi.aws.com",
                "Retain",
                "WaitForFirstConsumer",
                "Yes",
                "Yes"
            ]
        );
        let bare = json!({"provisioner":"kubernetes.io/no-provisioner"});
        assert_eq!(
            texts(&STORAGE_CLASS, bare),
            [
                "kubernetes.io/no-provisioner",
                "Delete",
                "Immediate",
                "No",
                "No"
            ]
        );
        let beta = json!({"metadata":{"annotations":{"storageclass.kubernetes.io/is-default-class":"false","storageclass.beta.kubernetes.io/is-default-class":"true"}}});
        assert_eq!(texts(&STORAGE_CLASS, beta)[4], "Yes");
        for key in [
            "storageclass.kubernetes.io/is-default-class",
            "storageclass.beta.kubernetes.io/is-default-class",
        ] {
            assert!(super::super::LIST_ANNOTATIONS.contains(&key), "{key}");
        }
    }
    #[test]
    fn volume_attachment_columns_show_errors_before_attached() {
        let o = json!({"spec":{"attacher":"ebs.csi.aws.com","nodeName":"node-a","source":{"persistentVolumeName":"pvc-1"}},"status":{"attached":true}});
        assert_eq!(
            texts(&VOLUME_ATTACHMENT, o),
            ["ebs.csi.aws.com", "pvc-1", "node-a", "Yes"]
        );
        let failed = json!({"spec":{"source":{"inlineVolumeSpec":{"csi":{"driver":"d"}}}},"status":{"attached":false,"attachError":{"message":"timeout"}}});
        assert_eq!(
            texts(&VOLUME_ATTACHMENT, failed),
            [MISSING, "Inline", MISSING, "Attach error"]
        );
        let detaching = json!({"status":{"attached":true,"detachError":{"message":"busy"}}});
        assert_eq!(texts(&VOLUME_ATTACHMENT, detaching)[3], "Detach error");
        assert_eq!(texts(&VOLUME_ATTACHMENT, json!({}))[3], MISSING);
    }
    #[test]
    fn claims_volumes_and_attachments_report_health_and_classes_do_not() {
        use crate::backend::{Health, reports_health, resource_row};
        let stamp = crate::Stamp {
            connection: "fixture".into(),
            epoch: 1,
            generation: 1,
        };
        let health = |kind: &str, status: Value| {
            let (group, version) = if kind.starts_with("Persistent") {
                ("", "v1")
            } else {
                ("storage.k8s.io", "storage.k8s.io/v1")
            };
            let resource = crate::dynamic::ResourceType {
                group: group.into(),
                version: "v1".into(),
                kind: kind.into(),
                ..Default::default()
            };
            let object = json!({"apiVersion":version,"kind":kind,"metadata":{"name":"one","uid":"u"},"status":status});
            resource_row(&stamp, &resource, &object).unwrap().health
        };
        for (kind, phase, expected) in [
            ("PersistentVolumeClaim", "Bound", Health::Healthy),
            ("PersistentVolumeClaim", "Pending", Health::Progressing),
            ("PersistentVolumeClaim", "Lost", Health::Unhealthy),
            ("PersistentVolume", "Available", Health::Healthy),
            ("PersistentVolume", "Bound", Health::Healthy),
            ("PersistentVolume", "Released", Health::Progressing),
            ("PersistentVolume", "Failed", Health::Unhealthy),
        ] {
            assert_eq!(
                health(kind, json!({"phase":phase})),
                expected,
                "{kind} {phase}"
            );
        }
        assert_eq!(
            health("VolumeAttachment", json!({"attached":true})),
            Health::Healthy
        );
        for kind in ["StorageClass", "CSIDriver", "CSINode"] {
            assert!(!reports_health("storage.k8s.io", kind), "{kind}");
        }
    }
    #[test]
    fn csi_driver_and_node_columns() {
        assert_eq!(
            texts(&CSI_DRIVER, json!({"spec":{}})),
            ["Yes", "No", "No", "ReadWriteOnceWithFSType", "Persistent"]
        );
        let o = json!({"spec":{"attachRequired":false,"podInfoOnMount":true,"storageCapacity":true,"fsGroupPolicy":"File","volumeLifecycleModes":["Persistent","Ephemeral"]}});
        assert_eq!(
            texts(&CSI_DRIVER, o),
            ["No", "Yes", "Yes", "File", "Persistent, Ephemeral"]
        );
        let node = json!({"apiVersion":"storage.k8s.io/v1","kind":"CSINode","spec":{"drivers":[{"name":"a.csi"},{"name":"b.csi"},{"name":"c.csi"},{"name":"d.csi"}]}});
        assert_eq!(texts(&CSI_NODE, node.clone()), ["a.csi, b.csi, c.csi +1"]);
        let empty =
            json!({"apiVersion":"storage.k8s.io/v1","kind":"CSINode","spec":{"drivers":[]}});
        assert_eq!(texts(&CSI_NODE, empty.clone()), ["None"]);
        assert_eq!(
            compare(
                &sort_key(&empty, "csi-drivers"),
                &sort_key(&node, "csi-drivers"),
                false
            ),
            std::cmp::Ordering::Less
        );
    }
    fn tones(kind: &Kind, o: Value) -> Vec<Option<CellTone>> {
        (kind.cells)(&o).into_iter().map(|c| c.tone).collect()
    }
    #[test]
    fn volume_phases_tone_failed_and_lost_as_danger_and_pending_as_warning() {
        let volume =
            |phase: &str| json!({"spec":{"capacity":{"storage":"1Gi"}},"status":{"phase":phase}});
        let phase = |p: &str| tones(&PERSISTENT_VOLUME, volume(p))[3];
        assert_eq!(phase("Failed"), Some(CellTone::Danger));
        assert_eq!(phase("Pending"), Some(CellTone::Warning));
        for quiet in ["Available", "Bound", "Released"] {
            assert_eq!(phase(quiet), None, "{quiet}");
        }
        assert!(
            tones(&PERSISTENT_VOLUME, json!({}))
                .iter()
                .all(Option::is_none)
        );
        // Only the Phase cell is toned.
        let failed = tones(&PERSISTENT_VOLUME, volume("Failed"));
        assert_eq!(failed.iter().filter(|t| t.is_some()).count(), 1);
        // A Lost claim's volume is danger; Pending and Bound claims are not toned
        // (the Status column reads their phase).
        let claim = |phase: &str, volume: Option<&str>| json!({"spec":{"volumeName":volume},"status":{"phase":phase}});
        assert_eq!(
            tones(&PERSISTENT_VOLUME_CLAIM, claim("Lost", Some("pv-1")))[3],
            Some(CellTone::Danger)
        );
        assert_eq!(
            tones(&PERSISTENT_VOLUME_CLAIM, claim("Lost", None))[3],
            None,
            "a missing volume is not toned"
        );
        for quiet in ["Pending", "Bound"] {
            assert!(
                tones(&PERSISTENT_VOLUME_CLAIM, claim(quiet, Some("pv-1")))
                    .iter()
                    .all(Option::is_none),
                "{quiet}"
            );
        }
    }
}
