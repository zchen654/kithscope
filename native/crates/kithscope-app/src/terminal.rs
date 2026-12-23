//! Open Terminal: the user's own terminal app on one connection's context.
//!
//! Each terminal gets a private kubeconfig with its context, namespace and
//! accepted cluster transport. A guard context comes next in `KUBECONFIG`,
//! then the credential source through a session-local link. No credentials are copied, the
//! user's kubeconfig and other shells are untouched, and `kubectl config
//! use-context` in that shell writes only its own file. zsh, bash and fish set
//! `KUBECONFIG` again after the user's startup files, so an rc file that exports
//! its own cannot silently point the shell elsewhere. A context that signs in
//! with a known provider's plugin also gets that plugin's account and
//! non-secret selectors (`AWS_PROFILE`, `AWS_CONFIG_FILE`,
//! `DIGITALOCEAN_CONTEXT`, …), set the same way, so `aws sso login`, `doctl
//! auth init` or `aliyun configure` there act on the same account.
use kithscope_kube::ShellContext;
use nsh_core::prelude::*;
use serde_json::json;
use std::path::{Path, PathBuf};

/// Session folders older than this are removed when the next one is made.
const KEEP_DAYS: u64 = 30;

#[derive(Debug)]
pub(crate) struct Session {
    /// In the session's own folder, beside its kubeconfig.
    pub script: PathBuf,
    /// `export KUBECONFIG=…` for a shell that is already open.
    pub export: String,
}

/// Where terminal sessions live: beside the settings.
pub(crate) fn root() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_ROOT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    #[cfg(not(test))]
    crate::appearance::settings_path().map(|p| p.with_file_name("terminals"))
}
/// Tests keep terminal files here and record launches instead of opening a window.
#[cfg(test)]
pub(crate) static TEST_ROOT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
#[cfg(test)]
pub(crate) static LAUNCHED: std::sync::Mutex<Vec<Launch>> = std::sync::Mutex::new(Vec::new());
/// Held by a test while it sets `TEST_ROOT`.
#[cfg(test)]
pub(crate) static TEST_ROOT_OWNER: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub use crate::appearance::TerminalApp;

impl TerminalApp {
    /// `/usr/bin/open` arguments that run `script` in this app. Ghostty and
    /// Alacritty take the script as a command (`-n`: a running instance ignores
    /// `--args`); the others open an executable file by running it.
    pub fn open_args(self, script: &Path) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = Vec::new();
        if matches!(self, Self::Ghostty | Self::Alacritty) {
            args.push("-n".into());
        }
        args.extend(["-b".into(), self.bundle_id().into()]);
        if matches!(self, Self::Ghostty | Self::Alacritty) {
            args.extend(["--args".into(), "-e".into()]);
        }
        args.push(script.as_os_str().to_owned());
        args
    }
}

/// The supported terminals this Mac has, and the one LaunchServices would open
/// a session script with (when it is a supported one).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detected {
    pub installed: Vec<TerminalApp>,
    pub handler: Option<TerminalApp>,
}
impl Detected {
    /// Automatic: the system's choice when it is a third-party terminal, else
    /// the first installed third-party terminal, else Terminal.
    pub fn automatic(&self) -> TerminalApp {
        self.handler
            .filter(|app| *app != TerminalApp::Terminal)
            .or_else(|| {
                TerminalApp::ALL
                    .into_iter()
                    .find(|app| *app != TerminalApp::Terminal && self.installed.contains(app))
            })
            .unwrap_or(TerminalApp::Terminal)
    }
    /// The chosen app while it is installed; otherwise Automatic.
    pub fn resolve(&self, choice: Option<TerminalApp>) -> TerminalApp {
        choice
            .filter(|app| self.installed.contains(app))
            .unwrap_or_else(|| self.automatic())
    }
}

/// Asks LaunchServices which supported terminals are installed and which app
/// opens `script`. Blocking; call it off the UI thread.
pub(crate) fn detect(script: Option<&Path>) -> Detected {
    #[cfg(test)]
    {
        let _ = script;
        // Tests run on a fixed Mac: Ghostty installed beside Terminal, which
        // still opens `.command` files.
        Detected {
            installed: vec![TerminalApp::Ghostty, TerminalApp::Terminal],
            handler: Some(TerminalApp::Terminal),
        }
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        native::detect(script)
    }
    #[cfg(all(not(test), not(target_os = "macos")))]
    {
        let _ = script;
        Detected::default()
    }
}

/// Detection for Settings, where no session exists yet: LaunchServices only
/// answers for a file that exists, so an empty script beside the sessions
/// stands in for one.
pub(crate) fn detect_for_settings() -> Detected {
    let probe = root().and_then(|root| {
        std::fs::create_dir_all(&root)
            .and_then(|()| private(&root, 0o700))
            .ok()?;
        let probe = root.join("probe.command");
        (probe.exists() || write(&probe, "#!/bin/sh\n", 0o700).is_ok()).then_some(probe)
    });
    detect(probe.as_deref())
}

#[cfg(all(not(test), target_os = "macos"))]
mod native {
    use super::{Detected, TerminalApp};
    use nsh_platform_macos::objc2_foundation::{NSString, NSURL};
    use objc2_app_kit::NSWorkspace;
    use std::path::Path;

    pub(super) fn detect(script: Option<&Path>) -> Detected {
        let workspace = NSWorkspace::sharedWorkspace();
        let installed = TerminalApp::ALL
            .into_iter()
            .filter(|app| {
                workspace
                    .URLForApplicationWithBundleIdentifier(&NSString::from_str(app.bundle_id()))
                    .is_some()
            })
            .collect::<Vec<_>>();
        let handler = script
            .and_then(|script| script.to_str())
            .and_then(|script| {
                workspace.URLForApplicationToOpenURL(&NSURL::fileURLWithPath(&NSString::from_str(
                    script,
                )))
            })
            .and_then(|url| url.path())
            .and_then(|path| {
                let path = path.to_string();
                installed.iter().copied().find(|app| {
                    workspace
                        .URLsForApplicationsWithBundleIdentifier(&NSString::from_str(
                            app.bundle_id(),
                        ))
                        .to_vec()
                        .iter()
                        .any(|url| url.path().is_some_and(|p| p.to_string() == path))
                })
            });
        Detected { installed, handler }
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn private(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn private(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

fn write(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    std::fs::write(path, text)
        .and_then(|()| private(path, mode))
        .map_err(|_| "Cannot write the terminal's files.".to_string())
}

fn prune(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let limit = std::time::Duration::from_secs(KEEP_DAYS * 86_400);
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > limit);
        if old && entry.file_name().to_string_lossy().starts_with("session-") {
            let retired = root.join(entry.file_name()).with_extension("retired");
            if std::fs::rename(entry.path(), &retired).is_ok() {
                let _ = std::fs::remove_dir_all(retired);
            }
        }
    }
}

/// Writes one terminal's kubeconfig, shell startup files and launch script.
/// `endpoint` is the connected API authority: a context that now points
/// elsewhere is refused.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    root: &Path,
    kubeconfig: &Path,
    context: &str,
    shell: &ShellContext,
    endpoint: &str,
    namespace: Option<&str>,
    label: &str,
    account: Option<&str>,
    environment: &[(String, String)],
) -> Result<Session, String> {
    // Names are the kube core's fixed selectors; values travel through
    // `KITHSCOPE_ENV_‹name›`, never into a startup file.
    if environment.iter().any(|(name, _)| {
        !name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    }) {
        return Err("A provider variable has an unexpected name.".into());
    }
    if shell.authority != endpoint {
        return Err(format!(
            "{context} now points at {} instead of the connected cluster. Reconnect first.",
            shell.authority
        ));
    }
    let original = kubeconfig.to_string_lossy();
    if original.contains(':') {
        return Err("The kubeconfig path contains “:”, which KUBECONFIG cannot list.".into());
    }
    std::fs::create_dir_all(root)
        .and_then(|()| private(root, 0o700))
        .map_err(|_| "Cannot create the terminal folder.".to_string())?;
    prune(root);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = root.join(format!("session-{stamp:x}-{:x}", std::process::id()));
    std::fs::create_dir(&dir)
        .and_then(|()| private(&dir, 0o700))
        .map_err(|_| "Cannot create the terminal folder.".to_string())?;
    let namespace = namespace
        .map(str::to_owned)
        .or_else(|| shell.namespace.clone());
    let mut entry = json!({"cluster": shell.cluster});
    if !shell.user.is_empty() {
        entry["user"] = json!(shell.user);
    }
    if let Some(namespace) = &namespace {
        entry["namespace"] = json!(namespace);
    }
    // JSON is YAML; kubectl reads it as a kubeconfig.
    let config = json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":shell.cluster,"cluster":shell.transport}],"current-context":context,"contexts":[{"name":context,"context":entry}]});
    let config_path = dir.join("kubeconfig");
    write(&config_path, &config.to_string(), 0o600)?;
    if config_path.to_string_lossy().contains(':') {
        return Err("The terminal folder's path contains “:”.".into());
    }
    // client-go skips missing files in KUBECONFIG. If the overlay disappears,
    // stop at an invalid context before the source file can supply a default.
    let guard = root.join("unavailable");
    let fresh_guard = dir.join("unavailable");
    let unavailable = "kithscope-closed-session";
    write(
        &fresh_guard,
        &json!({"apiVersion":"v1","kind":"Config","current-context":unavailable,
        "contexts":[{"name":unavailable,"context":{"cluster":unavailable}}],
        "clusters":[{"name":unavailable,"cluster":{"server":"https://127.0.0.1:0"}}]})
        .to_string(),
        0o600,
    )?;
    // Publish the complete guard atomically. It outlives the session, including
    // pruning, so client-go always has an explicit default destination.
    std::fs::rename(fresh_guard, &guard).map_err(|_| "Cannot pin the terminal guard.")?;
    // Link the directory so relative credential references keep their origin.
    // Removing the session also removes access to this final merge source.
    let source_dir = dir.join("source");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        kubeconfig.parent().ok_or("Invalid kubeconfig path.")?,
        &source_dir,
    )
    .map_err(|_| "Cannot link the terminal credential source.")?;
    #[cfg(not(unix))]
    return Err("External terminal sessions require macOS.".into());
    let source = source_dir.join(kubeconfig.file_name().ok_or("Invalid kubeconfig path.")?);
    let list = format!(
        "{}:{}:{}",
        config_path.display(),
        guard.display(),
        source.display()
    );
    let profile_again: String = environment
        .iter()
        .map(|(name, _)| format!("export {name}=\"$KITHSCOPE_ENV_{name}\"\n"))
        .collect();
    let zsh = dir.join("zsh");
    std::fs::create_dir(&zsh)
        .and_then(|()| private(&zsh, 0o700))
        .map_err(|_| "Cannot create the terminal folder.".to_string())?;
    // zsh reads startup files from ZDOTDIR: each sources the user's own with
    // ZDOTDIR restored, and .zshrc sets KUBECONFIG again and hands ZDOTDIR back.
    let source = |file: &str| {
        format!(
            "ZDOTDIR=\"$KITHSCOPE_USER_ZDOTDIR\"\n[ -f \"$ZDOTDIR/{file}\" ] && . \"$ZDOTDIR/{file}\"\n"
        )
    };
    write(
        &zsh.join(".zshenv"),
        &format!(
            "KITHSCOPE_ZDOTDIR=\"$ZDOTDIR\"\n{}KITHSCOPE_USER_ZDOTDIR=\"$ZDOTDIR\"\nZDOTDIR=\"$KITHSCOPE_ZDOTDIR\"\n",
            source(".zshenv")
        ),
        0o600,
    )?;
    write(
        &zsh.join(".zprofile"),
        &format!("{}ZDOTDIR=\"$KITHSCOPE_ZDOTDIR\"\n", source(".zprofile")),
        0o600,
    )?;
    write(
        &zsh.join(".zshrc"),
        &format!(
            "{}export KUBECONFIG=\"$KITHSCOPE_KUBECONFIG\"\n{profile_again}",
            source(".zshrc")
        ),
        0o600,
    )?;
    write(
        &dir.join("bashrc"),
        &format!(
            "if [ -f \"$HOME/.bash_profile\" ]; then . \"$HOME/.bash_profile\"; elif [ -f \"$HOME/.bashrc\" ]; then . \"$HOME/.bashrc\"; fi\nexport KUBECONFIG=\"$KITHSCOPE_KUBECONFIG\"\n{profile_again}"
        ),
        0o600,
    )?;
    let mut banner = match &namespace {
        Some(namespace) => format!("Kithscope · {label} · {context} · namespace {namespace}"),
        None => format!("Kithscope · {label} · {context}"),
    };
    if let Some(account) = account {
        banner.push_str(&format!(" · {account}"));
    }
    let script = dir.join("open.command");
    write(
        &script,
        &format!(
            "#!/bin/sh\nKITHSCOPE_KUBECONFIG={list}\nexport KITHSCOPE_KUBECONFIG\nKUBECONFIG=\"$KITHSCOPE_KUBECONFIG\"\nexport KUBECONFIG\n{profile}printf '%s\\n' {banner}\nshell=\"${{SHELL:-/bin/zsh}}\"\ncase \"${{shell##*/}}\" in\n  zsh) KITHSCOPE_USER_ZDOTDIR=\"${{ZDOTDIR:-$HOME}}\"; export KITHSCOPE_USER_ZDOTDIR; ZDOTDIR={zsh}; export ZDOTDIR; exec \"$shell\" -l ;;\n  bash) exec \"$shell\" --rcfile {bashrc} -i ;;\n  fish) exec \"$shell\" -l -C 'set -gx KUBECONFIG $KITHSCOPE_KUBECONFIG{fish_profile}' ;;\n  *) exec \"$shell\" -l ;;\nesac\n",
            list = quote(&list),
            banner = quote(&banner),
            zsh = quote(&zsh.to_string_lossy()),
            bashrc = quote(&dir.join("bashrc").to_string_lossy()),
            profile = environment
                .iter()
                .map(|(name, value)| format!(
                    "KITHSCOPE_ENV_{name}={}\nexport KITHSCOPE_ENV_{name}\n{name}=\"$KITHSCOPE_ENV_{name}\"\nexport {name}\n",
                    quote(value)
                ))
                .collect::<String>(),
            fish_profile = environment
                .iter()
                .map(|(name, _)| format!("; set -gx {name} $KITHSCOPE_ENV_{name}"))
                .collect::<String>(),
        ),
        0o700,
    )?;
    let mut export = format!("export KUBECONFIG={}", quote(&list));
    for (name, value) in environment {
        export.push_str(&format!(" {name}={}", quote(value)));
    }
    Ok(Session { export, script })
}

/// Opens a terminal (or copies its export) for the connected context, off the
/// UI thread. Failures, and a copy, are reported through `notice`.
pub(crate) fn open(
    c: crate::workspace::State,
    notice: Signal<Option<crate::tsx::TerminalNotice>>,
    copy: bool,
    namespace: Option<String>,
) {
    let report = move |text: String, failed: bool| {
        crate::tsx::TerminalNotice::show(notice, text, failed);
    };
    if !cfg!(target_os = "macos") {
        report("Opening an external terminal requires macOS.".into(), true);
        return;
    }
    let (config, connection) = c
        .kube_service
        .with(|s| (s.connection_config(), s.accepted_connection()));
    let (Some(config), Some(connection)) = (config, connection) else {
        report("Connect a cluster first.".into(), true);
        return;
    };
    if connection.shell.is_none() || config.path.to_string_lossy().starts_with("cloud:") {
        report(
            "Open Terminal requires a file-backed kubeconfig.".into(),
            true,
        );
        return;
    }
    let Some(root) = root() else {
        report(
            "Kithscope has no settings folder for terminal files.".into(),
            true,
        );
        return;
    };
    let label = c
        .connections
        .with_untracked(|catalog| {
            catalog
                .entries
                .iter()
                .find(|e| Path::new(&e.path) == config.path && e.context == config.context)
                .map(|e| e.name.clone())
        })
        .unwrap_or_else(|| config.context.clone());
    let endpoint = connection.endpoint.to_string();
    let session = c.kube_service.with(|s| s.auth_session(connection.epoch));
    // "AWS profile dev" for the banner, and the variables that select it.
    let account = session.as_ref().and_then(|session| {
        session
            .provider()
            .and_then(|(provider, subject)| Some(format!("{} {}", provider.name(), subject?)))
    });
    let environment = session
        .as_ref()
        .map(|session| session.terminal_environment())
        .unwrap_or_default();
    let choice = c.settings.get_untracked().terminal_app;
    c.owner.run(|| {
        spawn(async move {
            let result = crate::connections::background(move || {
                let shell = kithscope_kube::shell_context(&config.path, &config.context)
                    .map_err(|e| e.to_string())?;
                if connection.shell.as_deref() != Some(&shell) {
                    return Err(
                        "The terminal transport or context changed. Reconnect first.".into(),
                    );
                }
                let session = prepare(
                    &root,
                    &config.path,
                    &config.context,
                    &shell,
                    &endpoint,
                    namespace.as_deref(),
                    &label,
                    account.as_deref(),
                    &environment,
                )?;
                if !copy {
                    launch(&session.script, choice)?;
                }
                Ok::<_, String>(session.export)
            })
            .await
            .and_then(|result| result);
            match result {
                Ok(export) if copy => {
                    drop(nsh_core::element::set_clipboard_text(export));
                    report("KUBECONFIG export copied.".into(), false);
                }
                Ok(_) => {}
                Err(error) => report(error, true),
            }
        });
    });
}

/// One resolved launch: the app and the `/usr/bin/open` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launch {
    pub app: TerminalApp,
    pub args: Vec<std::ffi::OsString>,
}
impl Launch {
    pub(crate) fn new(script: &Path, choice: Option<TerminalApp>, detected: &Detected) -> Self {
        let app = detected.resolve(choice);
        Self {
            app,
            args: app.open_args(script),
        }
    }
}

/// Runs the script in the chosen terminal, or Automatic's, through LaunchServices.
pub(crate) fn launch(script: &Path, choice: Option<TerminalApp>) -> Result<(), String> {
    let launch = Launch::new(script, choice, &detect(Some(script)));
    #[cfg(test)]
    {
        LAUNCHED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(launch);
        Ok(())
    }
    #[cfg(not(test))]
    std::process::Command::new("/usr/bin/open")
        .args(&launch.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()
        .filter(|status| status.success())
        .map(|_| ())
        .ok_or_else(|| format!("{} could not open.", launch.app.label()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ShellContext {
        ShellContext {
            transport: json!({"server":"https://127.0.0.1:6443"}),
            cluster: "kind-owned".into(),
            user: "owned-user".into(),
            namespace: Some("from-config".into()),
            authority: "127.0.0.1:6443".into(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kithscope-terminal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_terminal_runs_the_script_through_open() {
        let script = Path::new("/Users/me/Library/Application Support/Kithscope/s/open.command");
        let argv = |app: TerminalApp| {
            app.open_args(script)
                .into_iter()
                .map(|a| a.into_string().unwrap())
                .collect::<Vec<_>>()
        };
        let s = script.to_str().unwrap();
        assert_eq!(
            argv(TerminalApp::Ghostty),
            ["-n", "-b", "com.mitchellh.ghostty", "--args", "-e", s]
        );
        assert_eq!(argv(TerminalApp::ITerm), ["-b", "com.googlecode.iterm2", s]);
        assert_eq!(
            argv(TerminalApp::WezTerm),
            ["-b", "com.github.wez.wezterm", s]
        );
        assert_eq!(argv(TerminalApp::Kitty), ["-b", "net.kovidgoyal.kitty", s]);
        assert_eq!(
            argv(TerminalApp::Alacritty),
            ["-n", "-b", "org.alacritty", "--args", "-e", s]
        );
        assert_eq!(argv(TerminalApp::Terminal), ["-b", "com.apple.Terminal", s]);
        for app in TerminalApp::ALL {
            assert_eq!(TerminalApp::from_bundle_id(app.bundle_id()), Some(app));
        }
        assert_eq!(TerminalApp::from_bundle_id("dev.warp.Warp-Stable"), None);
    }

    #[test]
    fn automatic_prefers_the_system_choice_then_third_party_terminals() {
        use TerminalApp::*;
        let mac = |installed: &[TerminalApp], handler| Detected {
            installed: installed.to_vec(),
            handler,
        };
        // Only Terminal.
        assert_eq!(mac(&[Terminal], Some(Terminal)).automatic(), Terminal);
        assert_eq!(mac(&[], None).automatic(), Terminal);
        // Terminal still opens `.command` files, but a third-party one is installed.
        assert_eq!(
            mac(&[Ghostty, Terminal], Some(Terminal)).automatic(),
            Ghostty
        );
        // The first installed in order: Ghostty, iTerm2, WezTerm, kitty, Alacritty.
        assert_eq!(
            mac(&[Alacritty, Kitty, WezTerm, ITerm, Terminal], None).automatic(),
            ITerm
        );
        assert_eq!(mac(&[Alacritty, Kitty, Terminal], None).automatic(), Kitty);
        // The system's own third-party choice wins over the order.
        assert_eq!(
            mac(&[Ghostty, WezTerm, Terminal], Some(WezTerm)).automatic(),
            WezTerm
        );
        // A chosen app applies while installed; otherwise Automatic does.
        let here = mac(&[Ghostty, ITerm, Terminal], Some(Terminal));
        assert_eq!(here.resolve(Some(ITerm)), ITerm);
        assert_eq!(here.resolve(Some(Terminal)), Terminal);
        assert_eq!(here.resolve(Some(Kitty)), Ghostty);
        assert_eq!(here.resolve(None), Ghostty);
        let launch = Launch::new(Path::new("/s/open.command"), Some(Kitty), &here);
        assert_eq!(launch.app, Ghostty);
        assert_eq!(
            launch.args,
            [
                "-n",
                "-b",
                "com.mitchellh.ghostty",
                "--args",
                "-e",
                "/s/open.command"
            ]
            .map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn a_session_names_only_the_context_and_refuses_another_cluster() {
        let root = scratch("files");
        let original = root.join("selected.kubeconfig");
        let session = prepare(
            &root.join("terminals"),
            &original,
            "owned's",
            &context(),
            "127.0.0.1:6443",
            Some("team"),
            "Owned",
            None,
            &[],
        )
        .unwrap();
        let config: serde_json::Value = serde_json::from_slice(
            &std::fs::read(session.script.parent().unwrap().join("kubeconfig")).unwrap(),
        )
        .unwrap();
        assert_eq!(config["current-context"], "owned's");
        assert_eq!(
            config["contexts"][0]["context"],
            json!({"cluster":"kind-owned","user":"owned-user","namespace":"team"})
        );
        assert!(config.get("users").is_none());
        assert_eq!(config["clusters"][0]["cluster"], context().transport);
        assert!(session.export.starts_with("export KUBECONFIG='"));
        assert!(session.export.ends_with("source/selected.kubeconfig'"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(session.script.parent().unwrap()), 0o700);
            assert_eq!(
                mode(&session.script.parent().unwrap().join("kubeconfig")),
                0o600
            );
            assert_eq!(mode(&session.script), 0o700);
        }
        let moved = prepare(
            &root.join("terminals"),
            &original,
            "owned",
            &context(),
            "10.0.0.1:443",
            None,
            "Owned",
            None,
            &[],
        )
        .unwrap_err();
        assert!(moved.contains("Reconnect"), "{moved}");
        assert!(
            prepare(
                &root.join("terminals"),
                Path::new("/a:b"),
                "owned",
                &context(),
                "127.0.0.1:6443",
                None,
                "Owned",
                None,
                &[]
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// An `aws eks get-token` context: the launch script and zsh/bash startup
    /// keep the helper's profile after an rc file exports another.
    #[test]
    fn an_aws_context_terminal_keeps_its_profile_after_user_startup_files() {
        let root = scratch("aws-profile");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for rc in [".zshrc", ".bashrc"] {
            std::fs::write(home.join(rc), "export AWS_PROFILE=wrong\n").unwrap();
        }
        let session = prepare(
            &root.join("terminals"),
            &root.join("selected.kubeconfig"),
            "owned",
            &context(),
            "127.0.0.1:6443",
            None,
            "Owned",
            Some("AWS profile it's"),
            &[
                ("AWS_PROFILE".into(), "it's".into()),
                ("AWS_CONFIG_FILE".into(), "/owned/aws config".into()),
            ],
        )
        .unwrap();
        assert!(
            session
                .export
                .ends_with(" AWS_PROFILE='it'\\''s' AWS_CONFIG_FILE='/owned/aws config'"),
            "{}",
            session.export
        );
        let script = |shell: &str, commands: &str| {
            use std::io::Write;
            let mut child = std::process::Command::new("/bin/sh")
                .arg(&session.script)
                .env_clear()
                .env("HOME", &home)
                .env("SHELL", shell)
                .env("PATH", "/usr/bin:/bin")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(commands.as_bytes())
                .unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        if Path::new("/bin/bash").exists() {
            let out = script(
                "/bin/bash",
                "echo \"profile=$AWS_PROFILE config=$AWS_CONFIG_FILE\"\nexit\n",
            );
            assert!(out.contains("· AWS profile it's\n"), "{out}");
            assert!(
                out.contains("profile=it's config=/owned/aws config"),
                "{out}"
            );
        }
        if Path::new("/bin/zsh").exists() {
            let out = std::process::Command::new("/bin/zsh")
                .args(["-i", "-c", "print -r -- \"profile=$AWS_PROFILE\""])
                .env_clear()
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .env("KITHSCOPE_ENV_AWS_PROFILE", "it's")
                .env("KITHSCOPE_USER_ZDOTDIR", &home)
                .env("ZDOTDIR", session.script.parent().unwrap().join("zsh"))
                .output()
                .unwrap();
            let out = String::from_utf8(out.stdout).unwrap();
            assert_eq!(out.trim(), "profile=it's");
        }
        // Only the kube core's selector names reach a startup file.
        assert!(
            prepare(
                &root.join("terminals"),
                &root.join("selected.kubeconfig"),
                "owned",
                &context(),
                "127.0.0.1:6443",
                None,
                "Owned",
                None,
                &[("X;rm -rf ~".into(), "v".into())],
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Real zsh and bash startup: an rc file that exports its own KUBECONFIG
    /// is overridden after it runs, and the user's rc still runs.
    #[test]
    fn shells_keep_the_session_kubeconfig_after_user_startup_files() {
        let root = scratch("shells");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(".zshrc"),
            "export KUBECONFIG=/wrong\nexport USER_RC=zsh\n",
        )
        .unwrap();
        std::fs::write(
            home.join(".bashrc"),
            "export KUBECONFIG=/wrong\nexport USER_RC=bash\n",
        )
        .unwrap();
        let session = prepare(
            &root.join("terminals"),
            &root.join("selected.kubeconfig"),
            "owned",
            &context(),
            "127.0.0.1:6443",
            None,
            "Owned",
            None,
            &[],
        )
        .unwrap();
        let expected = session
            .export
            .trim_start_matches("export KUBECONFIG=")
            .trim_matches('\'')
            .to_owned();
        let run = |shell: &str, args: &[&str], env: &[(&str, String)]| {
            let mut command = std::process::Command::new(shell);
            command
                .args(args)
                .env_clear()
                .env("HOME", &home)
                .env("KITHSCOPE_KUBECONFIG", &expected)
                .env("PATH", "/usr/bin:/bin");
            for (key, value) in env {
                command.env(key, value);
            }
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        if Path::new("/bin/zsh").exists() {
            let out = run(
                "/bin/zsh",
                &["-i", "-c", "print -r -- \"$USER_RC $KUBECONFIG $ZDOTDIR\""],
                &[
                    (
                        "ZDOTDIR",
                        session
                            .script
                            .parent()
                            .unwrap()
                            .join("zsh")
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    (
                        "KITHSCOPE_USER_ZDOTDIR",
                        home.to_string_lossy().into_owned(),
                    ),
                ],
            );
            assert_eq!(out.trim(), format!("zsh {expected} {}", home.display()));
        }
        // The launch script itself, through the bash branch, reading commands
        // from stdin instead of a terminal.
        if Path::new("/bin/bash").exists() {
            use std::io::Write;
            let mut child = std::process::Command::new("/bin/sh")
                .arg(&session.script)
                .env_clear()
                .env("HOME", &home)
                .env("SHELL", "/bin/bash")
                .env("PATH", "/usr/bin:/bin")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"echo \"rc=$USER_RC kc=$KUBECONFIG\"\nexit\n")
                .unwrap();
            let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
            assert!(
                out.starts_with("Kithscope · Owned · owned · namespace from-config\n"),
                "{out}"
            );
            assert!(out.contains(&format!("rc=bash kc={expected}")), "{out}");
        }
        if Path::new("/bin/bash").exists() {
            let out = run(
                "/bin/bash",
                &[
                    "--rcfile",
                    &session
                        .script
                        .parent()
                        .unwrap()
                        .join("bashrc")
                        .to_string_lossy(),
                    "-i",
                    "-c",
                    "echo \"$USER_RC $KUBECONFIG\"",
                ],
                &[],
            );
            assert_eq!(out.trim(), format!("bash {expected}"));
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
