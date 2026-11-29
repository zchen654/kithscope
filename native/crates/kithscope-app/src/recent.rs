//! Recently inspected resources, per connection, for Go to. Kept beside the
//! settings in `recent.json` (names and UIDs only, never values) and shared by the
//! Pods and Deployments lists and the generic resource workflow.
use crate::appearance::{read_unversioned_document, write_document};
use kithscope_kube::dynamic as api;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Resources kept for each connection.
pub(crate) const PER_CONNECTION: usize = 20;
/// Entries kept in all.
const MAX_ENTRIES: usize = 400;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub context: String,
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: String,
    /// Unix seconds when it was last inspected.
    pub seen: u64,
}

struct Store {
    loaded: bool,
    entries: Vec<Entry>,
}
static STORE: Mutex<Store> = Mutex::new(Store {
    loaded: false,
    entries: Vec::new(),
});
/// Bumped on every change, so a view can tell its copy is current.
static REVISION: AtomicU64 = AtomicU64::new(0);
static WRITE: Mutex<()> = Mutex::new(());

fn store_path() -> Option<PathBuf> {
    crate::appearance::settings_path().map(|p| p.with_file_name("recent.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn bounded(value: &Value, key: &str, limit: usize) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .filter(|s| s.len() <= limit)
        .map(str::to_owned)
}

fn parse(document: &Map<String, Value>) -> Vec<Entry> {
    let Some(items) = document.get("recent").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_ENTRIES)
        .filter_map(|item| {
            let entry = Entry {
                context: bounded(item, "context", 253)?,
                group: bounded(item, "group", 253)?,
                version: bounded(item, "version", 63)?,
                kind: bounded(item, "kind", 63)?,
                plural: bounded(item, "plural", 63)?,
                namespace: bounded(item, "namespace", 63),
                name: bounded(item, "name", 253)?,
                uid: bounded(item, "uid", 128)?,
                seen: item.get("seen").and_then(Value::as_u64).unwrap_or(0),
            };
            (!entry.context.is_empty()
                && !entry.kind.is_empty()
                && !entry.name.is_empty()
                && !entry.uid.is_empty())
            .then_some(entry)
        })
        .collect()
}

fn document(entries: &[Entry]) -> Map<String, Value> {
    let mut document = Map::new();
    document.insert("version".into(), json!(1));
    document.insert(
        "recent".into(),
        Value::Array(
            entries
                .iter()
                .map(|e| {
                    json!({"context":e.context,"group":e.group,"version":e.version,"kind":e.kind,
                        "plural":e.plural,"namespace":e.namespace,"name":e.name,"uid":e.uid,"seen":e.seen})
                })
                .collect(),
        ),
    );
    document
}

fn with_store<T>(f: impl FnOnce(&mut Vec<Entry>) -> T) -> T {
    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if !store.loaded {
        store.loaded = true;
        if let Some(path) = store_path()
            && let Ok(saved) = read_unversioned_document(&path)
        {
            store.entries = parse(&saved);
        }
    }
    f(&mut store.entries)
}

fn persist(entries: Vec<Entry>) {
    let Some(path) = store_path() else {
        return;
    };
    let revision = REVISION.load(Ordering::Acquire);
    let _ = std::thread::Builder::new()
        .name("kithscope-recent-store".into())
        .spawn(move || {
            let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
            // A newer change writes its own copy.
            if REVISION.load(Ordering::Acquire) == revision {
                let _ = write_document(&path, document(&entries));
            }
        });
}

/// Puts a resource first in its connection's Recent.
pub(crate) fn record(
    context: &str,
    resource: &api::ResourceType,
    namespace: Option<&str>,
    name: &str,
    uid: &str,
) {
    if context.is_empty() || name.is_empty() || uid.is_empty() {
        return;
    }
    let entry = Entry {
        context: context.to_owned(),
        group: resource.group.clone(),
        version: resource.version.clone(),
        kind: resource.kind.clone(),
        plural: resource.plural.clone(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
        uid: uid.to_owned(),
        seen: now(),
    };
    let saved = with_store(|entries| {
        if entries
            .first()
            .is_some_and(|e| e.context == entry.context && e.uid == entry.uid)
        {
            return None;
        }
        entries.retain(|e| {
            !(e.context == entry.context && (e.uid == entry.uid || same_name(e, &entry)))
        });
        entries.insert(0, entry);
        let mut kept = 0;
        entries.retain(|e| {
            if e.context != context {
                return true;
            }
            kept += 1;
            kept <= PER_CONNECTION
        });
        entries.truncate(MAX_ENTRIES);
        REVISION.fetch_add(1, Ordering::AcqRel);
        Some(entries.clone())
    });
    if let Some(entries) = saved {
        persist(entries);
    }
}

/// A newer object of the same name replaces an older UID's entry.
fn same_name(a: &Entry, b: &Entry) -> bool {
    a.group == b.group && a.kind == b.kind && a.namespace == b.namespace && a.name == b.name
}

/// The Pods and Deployments lists' targets in the generic form.
pub(crate) fn legacy_type(kind: kithscope_kube::Kind) -> api::ResourceType {
    let (group, kind, plural) = match kind {
        kithscope_kube::Kind::Pods => ("", "Pod", "pods"),
        kithscope_kube::Kind::Deployments => ("apps", "Deployment", "deployments"),
    };
    api::ResourceType {
        group: group.into(),
        version: "v1".into(),
        plural: plural.into(),
        kind: kind.into(),
        namespaced: true,
        verbs: Default::default(),
        subresources: Default::default(),
    }
}

/// One connection's Recent, newest first.
pub(crate) fn list(context: &str) -> Vec<Entry> {
    with_store(|entries| {
        entries
            .iter()
            .filter(|e| e.context == context)
            .cloned()
            .collect()
    })
}

/// Drops one connection's entry whose object is gone.
pub(crate) fn forget(context: &str, uid: &str) {
    let saved = with_store(|entries| {
        let before = entries.len();
        entries.retain(|e| !(e.context == context && e.uid == uid));
        (entries.len() != before).then(|| {
            REVISION.fetch_add(1, Ordering::AcqRel);
            entries.clone()
        })
    });
    if let Some(entries) = saved {
        persist(entries);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget() -> api::ResourceType {
        api::ResourceType {
            group: "sample.io".into(),
            version: "v1".into(),
            plural: "widgets".into(),
            kind: "Widget".into(),
            namespaced: true,
            verbs: Default::default(),
            subresources: Default::default(),
        }
    }

    #[test]
    fn entries_round_trip_and_reject_bad_values() {
        let entry = Entry {
            context: "a".into(),
            group: "".into(),
            version: "v1".into(),
            kind: "Pod".into(),
            plural: "pods".into(),
            namespace: Some("test".into()),
            name: "p".into(),
            uid: "u".into(),
            seen: 7,
        };
        let mut saved = document(std::slice::from_ref(&entry));
        assert_eq!(saved["version"], 1);
        assert_eq!(parse(&saved), vec![entry.clone()]);
        // A store written before it carried a version still loads after a restart.
        let directory =
            std::env::temp_dir().join(format!("kithscope-recent-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("recent.json");
        let mut unversioned = saved.clone();
        unversioned.remove("version");
        std::fs::write(&path, Value::Object(unversioned).to_string()).unwrap();
        let read = read_unversioned_document(&path);
        let _ = std::fs::remove_dir_all(&directory);
        assert_eq!(parse(&read.unwrap()), vec![entry]);
        saved.insert("recent".into(), json!([{"context":"a","kind":"Pod","name":"p"}, {"context":"a","group":"","version":"v1","kind":"Pod","plural":"pods","name":"x".repeat(300),"uid":"u"}]));
        assert!(parse(&saved).is_empty());
    }

    #[test]
    fn recording_moves_first_dedupes_and_caps_each_connection() {
        let context = "recent-test-context";
        for i in 0..PER_CONNECTION + 5 {
            record(
                context,
                &widget(),
                Some("test"),
                &format!("w{i}"),
                &format!("uid{i}"),
            );
        }
        record(context, &widget(), Some("test"), "w3", "uid3");
        let list = list(context);
        assert_eq!(list.len(), PER_CONNECTION);
        assert_eq!(list[0].name, "w3");
        assert_eq!(list.iter().filter(|e| e.name == "w3").count(), 1);
        // A replacement of the same name takes the old UID's place.
        record(context, &widget(), Some("test"), "w4", "uid4-new");
        let list = super::list(context);
        assert_eq!(list[0].uid, "uid4-new");
        assert!(!list.iter().any(|e| e.uid == "uid4"));
        forget(context, "uid4-new");
        assert!(!super::list(context).iter().any(|e| e.name == "w4"));
        assert!(super::list("another-context").is_empty());
    }
}
