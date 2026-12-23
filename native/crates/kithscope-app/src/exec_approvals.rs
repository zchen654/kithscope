//! Credential-plugin approvals the user chose to remember, in
//! `exec-approvals.json` beside the settings (0600, at most 64, newest kept).
//! An entry binds the canonical executable and its SHA-256, the arguments,
//! the environment names and values, the protocol and the kubeconfig source:
//! digests only, never an argument or environment value. The executable is
//! hashed again on every lookup, so any change asks again. Every function
//! does blocking file IO: callers run it off the UI thread.
use kithscope_kube::auth::{ApprovalBinding, ExecTrust, ExecTrustRequest, ProviderCommand};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_ENTRIES: usize = 64;
/// A credential plugin (`exec` user).
const PLUGIN: &str = "credential-plugin";
/// A provider's own sign-in command (`aws sso login`).
const PROVIDER: &str = "provider-sign-in";
/// One read-modify-write at a time.
static WRITE: Mutex<()> = Mutex::new(());

fn path() -> Option<PathBuf> {
    crate::appearance::settings_path().map(|p| p.with_file_name("exec-approvals.json"))
}

/// The display list excludes arguments, environment values and file contents.
pub(crate) fn summaries() -> Vec<crate::connections_ui::ApprovalView> {
    let Some(path) = path() else { return vec![] };
    load(&path)
        .into_iter()
        .filter_map(|v| {
            let fingerprint = v.get("fingerprint")?.as_str()?;
            if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let kind = match v.get("kind")?.as_str()? {
                PLUGIN => "Credential plugin",
                PROVIDER => "Provider sign-in",
                "cloud-credentials" => "Cloud credentials",
                _ => return None,
            };
            let executable = v.get("executable")?.as_str()?;
            Some(crate::connections_ui::ApprovalView {
                fingerprint: fingerprint.into(),
                executable: executable.chars().take(4096).collect(),
                kind: kind.into(),
            })
        })
        .collect()
}

pub(crate) fn forget_one(fingerprint: &str) -> Result<(), String> {
    let path = location()?;
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load(&path);
    let before = entries.len();
    entries.retain(|v| v.get("fingerprint").and_then(Value::as_str) != Some(fingerprint));
    if entries.len() == before {
        return Ok(());
    }
    write_entries(&path, entries)
}

pub(crate) fn remembered_cloud(binding: &ApprovalBinding) -> bool {
    path().is_some_and(|path| load(&path).contains(&entry("cloud-credentials", binding)))
}
pub(crate) fn remember_cloud(binding: &ApprovalBinding) -> Result<(), String> {
    store(&location()?, entry("cloud-credentials", binding))
}

/// An approval remembered on disk for this exact request, re-verified now.
pub(crate) fn remembered(request: &ExecTrustRequest) -> Option<ExecTrust> {
    remembered_in(&path()?, request)
}

/// Remembers `request`'s approval (after the user ticked "Remember").
// Called from connections.rs (Connect, Allow and Settings).
pub(crate) fn remember(request: &ExecTrustRequest) -> Result<(), String> {
    remember_in(&location()?, request)
}

/// Whether the user remembered approving this exact provider sign-in command.
pub(crate) fn remembered_command(command: &ProviderCommand) -> bool {
    path().is_some_and(|path| remembered_command_in(&path, command))
}

/// Remembers the approval of a provider sign-in command.
pub(crate) fn remember_command(command: &ProviderCommand) -> Result<(), String> {
    remember_command_in(&location()?, command)
}

/// Forgets every remembered approval.
// Called from connections.rs (Connect, Allow and Settings).
pub(crate) fn forget_all() -> Result<(), String> {
    forget_all_in(&location()?)
}

fn location() -> Result<PathBuf, String> {
    path().ok_or_else(|| "There is no settings folder to remember approvals in.".into())
}

fn remembered_in(path: &Path, request: &ExecTrustRequest) -> Option<ExecTrust> {
    // Hash the executable now: an approval never outlives its bytes.
    if !request.executable_unchanged() {
        return None;
    }
    let wanted = entry(PLUGIN, &request.binding());
    load(path)
        .contains(&wanted)
        .then(|| request.clone().approve())
}

fn remember_in(path: &Path, request: &ExecTrustRequest) -> Result<(), String> {
    store(path, entry(PLUGIN, &request.binding()))
}

fn remembered_command_in(path: &Path, command: &ProviderCommand) -> bool {
    if !command.executable_unchanged() {
        return false;
    }
    let wanted = entry(PROVIDER, &command.binding());
    load(path).contains(&wanted)
}

fn remember_command_in(path: &Path, command: &ProviderCommand) -> Result<(), String> {
    store(path, entry(PROVIDER, &command.binding()))
}

fn forget_all_in(path: &Path) -> Result<(), String> {
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot forget approvals: {}", e.kind())),
    }
}

fn entry(kind: &str, binding: &ApprovalBinding) -> Value {
    json!({
        "kind": kind,
        "executable": binding.executable.to_string_lossy(),
        "executableSha256": binding.executable_sha256,
        "argumentsSha256": binding.arguments_sha256,
        "environmentNames": binding.environment_names,
        "environmentSha256": binding.environment_sha256,
        "protocol": binding.protocol,
        "source": binding.source,
        "fingerprint": binding.fingerprint,
    })
}

/// The remembered entries; none when the file is missing, unreadable,
/// malformed, or writable by anyone but its owner.
fn load(path: &Path) -> Vec<Value> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() && metadata.mode() & 0o022 == 0 => {}
            _ => return Vec::new(),
        }
    }
    let Ok(document) = crate::appearance::read_document(path) else {
        return Vec::new();
    };
    match document.get("approvals") {
        Some(Value::Array(entries)) => entries
            .iter()
            .filter(|e| e.is_object())
            .take(MAX_ENTRIES)
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

fn store(path: &Path, entry: Value) -> Result<(), String> {
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load(path);
    entries.retain(|e| *e != entry);
    entries.push(entry);
    if entries.len() > MAX_ENTRIES {
        entries.drain(..entries.len() - MAX_ENTRIES);
    }
    write_entries(path, entries)
}
fn write_entries(path: &Path, entries: Vec<Value>) -> Result<(), String> {
    let mut document = Map::new();
    document.insert("version".into(), json!(1));
    document.insert("approvals".into(), Value::Array(entries));
    crate::appearance::write_document(path, document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir() -> Dir {
        let path = std::env::temp_dir().join(format!(
            "kithscope-exec-approvals-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Dir(std::fs::canonicalize(path).unwrap())
    }
    fn executable(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }
    /// Writes a kubeconfig whose user runs `helper` and inspects it; runs nothing.
    fn request(dir: &Path, helper: &Path, args: &[&str], value: &str) -> ExecTrustRequest {
        let config = dir.join("config");
        std::fs::write(
            &config,
            json!({"apiVersion":"v1","kind":"Config",
                "clusters":[{"name":"c","cluster":{"server":"https://localhost:65534"}}],
                "users":[{"name":"u","user":{"exec":{
                    "apiVersion":"client.authentication.k8s.io/v1beta1",
                    "command":helper,"args":args,
                    "env":[{"name":"AWS_PROFILE","value":value}]}}}],
                "contexts":[{"name":"chosen","context":{"cluster":"c","user":"u"}}]})
            .to_string(),
        )
        .unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(kithscope_kube::auth::inspect_auth(&[config], "chosen"))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_remembered_approval_is_bound_to_the_exact_plugin() {
        let dir = dir();
        let store = dir.0.join("exec-approvals.json");
        let helper = executable(&dir.0, "aws", "exit 0");
        let args = ["eks", "get-token", "--cluster-name", "prod"];
        let approved = request(&dir.0, &helper, &args, "prod-secret-value");
        assert!(remembered_in(&store, &approved).is_none());
        remember_in(&store, &approved).unwrap();
        let trust = remembered_in(&store, &approved).expect("remembered");
        assert_eq!(trust, approved.clone().approve());
        // The same plugin read again (a new launch) is still remembered.
        let again = request(&dir.0, &helper, &args, "prod-secret-value");
        assert!(remembered_in(&store, &again).is_some());
        // Values never reach the file.
        let text = std::fs::read_to_string(&store).unwrap();
        assert!(!text.contains("prod-secret-value"));
        assert!(!text.contains("--cluster-name"));
        assert!(text.contains("AWS_PROFILE"));

        // A changed argument, environment value or executable is a new decision.
        let argument = request(
            &dir.0,
            &helper,
            &["eks", "get-token", "--cluster-name", "dev"],
            "prod-secret-value",
        );
        assert!(remembered_in(&store, &argument).is_none());
        let value = request(&dir.0, &helper, &args, "other");
        assert!(remembered_in(&store, &value).is_none());
        std::fs::write(&helper, "#!/bin/sh\nexit 1\n").unwrap();
        assert!(
            remembered_in(&store, &again).is_none(),
            "the executable is hashed again on lookup"
        );
        let changed = request(&dir.0, &helper, &args, "prod-secret-value");
        assert!(remembered_in(&store, &changed).is_none());

        forget_all_in(&store).unwrap();
        assert!(!store.exists());
        forget_all_in(&store).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_private_bounded_and_refuses_a_shared_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir();
        let store = dir.0.join("exec-approvals.json");
        let mut requests = Vec::new();
        for index in 0..MAX_ENTRIES + 3 {
            let helper = executable(&dir.0, "helper", &format!("exit {}", index % 2));
            let cluster = format!("c{index}");
            let request = request(&dir.0, &helper, &["get-token", &cluster], "v");
            remember_in(&store, &request).unwrap();
            requests.push((helper, request));
        }
        let mode = std::fs::metadata(&store).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(load(&store).len(), MAX_ENTRIES, "bounded");
        // Remembering again does not duplicate.
        let newest = &requests.last().unwrap().1;
        remember_in(&store, newest).unwrap();
        assert_eq!(load(&store).len(), MAX_ENTRIES);
        // The newest are kept, the oldest dropped. (Helper bytes alternate, so
        // re-check the remembered bindings directly.)
        let kept = load(&store);
        assert_eq!(kept.last(), Some(&entry(PLUGIN, &newest.binding())));
        assert!(!kept.contains(&entry(PLUGIN, &requests[0].1.binding())));
        assert!(kept.contains(&entry(PLUGIN, &requests[3].1.binding())));
        // A file others can write approves nothing.
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(load(&store).is_empty());
        // Writing again makes it private.
        remember_in(&store, newest).unwrap();
        let mode = std::fs::metadata(&store).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Malformed files approve nothing.
        std::fs::write(&store, "{not json").unwrap();
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(load(&store).is_empty());
    }

    #[test]
    fn provider_commands_are_remembered_separately() {
        let dir = dir();
        let store = dir.0.join("exec-approvals.json");
        let helper = executable(&dir.0, "aws", "exit 0");
        let request = request(
            &dir.0,
            &helper,
            &["eks", "get-token", "--profile", "p"],
            "v",
        );
        let command = kithscope_kube::auth::ProviderFailure::new(
            kithscope_kube::auth::Provider::Aws,
            kithscope_kube::auth::FailureKind::SsoExpired,
        )
        .command(&request)
        .unwrap()
        .unwrap();
        assert!(!remembered_command_in(&store, &command));
        remember_in(&store, &request).unwrap();
        assert!(
            !remembered_command_in(&store, &command),
            "the plugin's approval is not the sign-in's"
        );
        remember_command_in(&store, &command).unwrap();
        assert!(remembered_command_in(&store, &command));
        let other = request_for_profile(&dir.0, &helper, "q");
        assert!(!remembered_command_in(&store, &other));
        std::fs::write(&helper, "#!/bin/sh\nexit 2\n").unwrap();
        assert!(!remembered_command_in(&store, &command));
    }

    fn request_for_profile(dir: &Path, helper: &Path, profile: &str) -> ProviderCommand {
        let request = request(
            dir,
            helper,
            &["eks", "get-token", "--profile", profile],
            "v",
        );
        kithscope_kube::auth::ProviderFailure::new(
            kithscope_kube::auth::Provider::Aws,
            kithscope_kube::auth::FailureKind::SsoExpired,
        )
        .command(&request)
        .unwrap()
        .unwrap()
    }
}
