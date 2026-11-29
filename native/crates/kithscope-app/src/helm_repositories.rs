//! Helm repositories the user added, kept beside the settings in
//! `helm-repositories.json`: names and HTTPS URLs only, never credentials.
//! Each connection's Helm workspace is private and temporary, so they are
//! added back when Helm starts.
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

const MAX: usize = 64;
static WRITE: Mutex<()> = Mutex::new(());
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_PATH: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn path() -> Option<PathBuf> {
    TEST_PATH.with(|p| p.borrow().clone())
}
#[cfg(not(test))]
fn path() -> Option<PathBuf> {
    crate::appearance::settings_path().map(|p| p.with_file_name("helm-repositories.json"))
}

/// The saved (name, url) pairs, bounded and validated.
pub(crate) fn load() -> Vec<(String, String)> {
    let Some(bytes) = path().and_then(|p| std::fs::read(p).ok()) else {
        return vec![];
    };
    if bytes.len() > 128 * 1024 {
        return vec![];
    }
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            Some((
                r["name"].as_str()?.to_owned(),
                r["url"].as_str()?.to_owned(),
            ))
        })
        .filter(|(name, url)| {
            crate::namespace::valid_namespace(name)
                && url.starts_with("https://")
                && url.len() <= 2048
        })
        .take(MAX)
        .collect()
}

/// Replaces the saved list with what Helm lists now.
pub(crate) fn save(repositories: &[(String, String)]) {
    let Some(path) = path() else {
        return;
    };
    let document = Value::Array(
        repositories
            .iter()
            .filter(|(_, url)| url.starts_with("https://"))
            .take(MAX)
            .map(|(name, url)| json!({"name": name, "url": url}))
            .collect(),
    );
    let _guard = WRITE.lock();
    let temporary = path.with_extension("json.next");
    if std::fs::write(&temporary, document.to_string()).is_ok() {
        let _ = std::fs::rename(&temporary, &path);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn repositories_round_trip_without_anything_but_https_names() {
        let dir = std::env::temp_dir().join(format!("kithscope-helm-repos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        super::TEST_PATH.with(|p| *p.borrow_mut() = Some(dir.join("helm-repositories.json")));
        super::save(&[
            (
                "bitnami".into(),
                "https://charts.bitnami.com/bitnami".into(),
            ),
            ("local".into(), "http://insecure.example".into()),
        ]);
        assert_eq!(
            super::load(),
            vec![(
                "bitnami".to_owned(),
                "https://charts.bitnami.com/bitnami".to_owned()
            )]
        );
        super::TEST_PATH.with(|p| *p.borrow_mut() = None);
        assert!(super::load().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
