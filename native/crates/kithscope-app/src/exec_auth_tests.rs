//! Contexts that sign in through a kubeconfig `exec` credential plugin. The
//! plugin is a test-owned script; no user helper ever runs.
use super::{Fixture, connect};
use crate::test_wait::StateWait;
use serde_json::{Value, json};
use std::time::Duration;

const TOKEN: &str = "exec-fixture-token";

/// Rewrites the fixture's kubeconfig so its user is an exec plugin printing a
/// bearer token, and returns the plugin's path. `fail` makes it exit 1.
fn plugin(fixture: &Fixture, fail: bool) -> std::path::PathBuf {
    let script = fixture.state.join("credential-plugin");
    let body = if fail {
        "#!/bin/sh\necho 'fixture plugin refused' >&2\nexit 1\n".to_owned()
    } else {
        format!(
            "#!/bin/sh\necho run >> '{}'\ncat <<'JSON'\n{{\"apiVersion\":\"client.authentication.k8s.io/v1\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"{TOKEN}\"}}}}\nJSON\n",
            fixture.state.join("plugin-runs").display()
        )
    };
    std::fs::write(&script, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"] = json!({"exec": {
        "apiVersion": "client.authentication.k8s.io/v1",
        "command": script,
        "args": ["--cluster", "fixture", "--token", "never-shown"],
        "env": [{"name": "FIXTURE_REGION", "value": "never-shown"}],
        "interactiveMode": "Never"
    }});
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    script
}

fn runs(fixture: &Fixture) -> usize {
    std::fs::read_to_string(fixture.state.join("plugin-runs"))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

fn authorized(fixture: &Fixture) -> bool {
    fixture
        .requests()
        .iter()
        .any(|r| r["auth"].as_str() == Some(&format!("Bearer {TOKEN}")))
}

fn review_shown(app: &mut nsh_testing::Headless) {
    app.wait_state("label:Credential plugin review").unwrap();
}

#[test]
fn a_plugin_runs_only_after_review_and_its_token_reaches_the_api() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let script = plugin(&fixture, false);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    // The review names the command; secret-looking values stay hidden.
    let texts = app.screen().texts().join("\n");
    let selected: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    let endpoint = selected["clusters"][0]["cluster"]["server"]
        .as_str()
        .unwrap();
    assert!(
        texts.contains("API server") && texts.contains(endpoint.strip_prefix("https://").unwrap())
    );
    assert!(texts.contains(&script.canonicalize().unwrap().display().to_string()));
    assert!(texts.contains("--cluster fixture --token •••"));
    assert!(texts.contains("FIXTURE_REGION"));
    assert!(!texts.contains("never-shown"));
    let remember = "role:checkbox[Remember this credential plugin]";
    assert!(app.screen().matches(remember).unwrap());
    let checked =
        |app: &nsh_testing::Headless| app.screen().accessibility_state(remember).unwrap().checked;
    assert_eq!(checked(&app), Some(nsh_core::Checked::False));
    app.press(remember).unwrap();
    assert_eq!(checked(&app), Some(nsh_core::Checked::True));
    app.press(remember).unwrap();
    assert_eq!(runs(&fixture), 0, "nothing runs before Allow");
    assert!(
        fixture.requests().is_empty(),
        "nothing connects before Allow"
    );
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(runs(&fixture) >= 1);
    assert!(
        authorized(&fixture),
        "the plugin's token signs the requests"
    );
}

#[test]
fn cancel_leaves_the_connection_unconnected() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    plugin(&fixture, false);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    app.press("label:Cancel credential plugin").unwrap();
    app.wait_for_gone("label:Credential plugin review", Duration::from_secs(2))
        .unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(runs(&fixture), 0);
    assert!(fixture.requests().is_empty());
}

#[test]
fn an_approval_is_reused_until_the_plugin_changes() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let script = plugin(&fixture, false);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    app.wait_until("plugin ran", Duration::from_secs(10), |_| {
        runs(&fixture) >= 1
    })
    .unwrap();
    // Connecting again with the same plugin asks nothing.
    let before = runs(&fixture);
    app.press_key("mod+,").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    app.press("label:Settings Connections").unwrap();
    app.press("label:Disconnect").unwrap();
    app.press("label:Connect Owned resource workflows").unwrap();
    app.wait_until("plugin ran again", Duration::from_secs(10), |_| {
        runs(&fixture) > before
    })
    .unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(
        !app.screen()
            .matches("label:Credential plugin review")
            .unwrap()
    );
    // A changed plugin is a new decision.
    let mut body = std::fs::read_to_string(&script).unwrap();
    body.push_str("# changed\n");
    std::fs::write(&script, body).unwrap();
    app.press_key("mod+,").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    app.press("label:Settings Connections").unwrap();
    app.press("label:Disconnect").unwrap();
    app.press("label:Connect Owned resource workflows").unwrap();
    review_shown(&mut app);
}

#[test]
fn a_failing_plugin_reports_the_authentication_failure() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    plugin(&fixture, true);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    app.wait_until("authentication failure", Duration::from_secs(15), |s| {
        s.matches("label:Owned resource workflows · Authentication failed")
            .unwrap_or(false)
    })
    .unwrap();
    assert!(!authorized(&fixture));
}

#[test]
fn secret_looking_argument_values_are_masked() {
    let shown = crate::connections::masked_arguments(&[
        "eks".into(),
        "get-token".into(),
        "--cluster-name".into(),
        "prod".into(),
        "--token".into(),
        "abc".into(),
        "--client-secret=xyz".into(),
        "--api-key".into(),
        "k".into(),
    ]);
    assert_eq!(
        shown,
        [
            "eks",
            "get-token",
            "--cluster-name",
            "prod",
            "--token",
            "•••",
            "--client-secret=•••",
            "--api-key",
            "•••"
        ]
    );
}

/// A plugin that signs in with a person: `interactiveMode` is `mode`, and
/// `body` runs after it records the run. `emit` prints the ExecCredential.
/// Background runs (no stdin) fail, as a helper that needs input does.
fn interactive_plugin(fixture: &Fixture, mode: &str, body: &str) -> std::path::PathBuf {
    let script = fixture.state.join("credential-plugin");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho run >> '{runs}'\nemit() {{ printf '%s' '{{\"apiVersion\":\"client.authentication.k8s.io/v1\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"{TOKEN}\"}}}}'; }}\ncase \"$KUBERNETES_EXEC_INFO\" in *'\"interactive\":true'*) ;; *) echo 'needs input' >&2; exit 1;; esac\n{body}",
            runs = fixture.state.join("plugin-runs").display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"] = json!({"exec": {
        "apiVersion": "client.authentication.k8s.io/v1",
        "command": script,
        "args": ["get-token", "--token", "never-shown"],
        "interactiveMode": mode
    }});
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    script
}

const DEVICE_URL: &str = "https://login.example.test/device";
const DEVICE_CODE: &str = "K7Q4-9XWD";

/// Prints a device-code prompt, then waits for `go` before emitting a token.
/// Each wait records a tick, so a killed helper stops ticking.
fn device_plugin(fixture: &Fixture, mode: &str) {
    interactive_plugin(
        fixture,
        mode,
        &format!(
            "echo 'To sign in, open {DEVICE_URL} and enter the code {DEVICE_CODE}.' >&2\ni=0\nwhile [ ! -f '{go}' ]; do\n  echo tick >> '{ticks}'\n  i=$((i+1)); [ $i -gt 600 ] && exit 1\n  sleep 0.05\ndone\nemit\n",
            go = fixture.state.join("go").display(),
            ticks = fixture.state.join("ticks").display(),
        ),
    );
}

const PASSPHRASE: &str = "open-sesame-typed";

/// Reads one line from stdin and signs in only with the right one.
fn prompt_plugin(fixture: &Fixture, mode: &str) {
    interactive_plugin(
        fixture,
        mode,
        &format!(
            "printf 'Passphrase: ' >&2\nread -r line\n[ \"$line\" = '{PASSPHRASE}' ] || {{ echo 'Wrong passphrase' >&2; exit 1; }}\nemit\n"
        ),
    );
}

fn ticks(fixture: &Fixture) -> usize {
    std::fs::read_to_string(fixture.state.join("ticks"))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

// The heartbeat is a file written by the owned plugin. It can advance while
// the sign-in sheet has no new UI batches to wake a screen predicate.
fn wait_for_ticks(app: &mut nsh_testing::Headless, fixture: &Fixture, minimum: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while ticks(fixture) < minimum {
        assert!(
            std::time::Instant::now() < deadline,
            "helper heartbeat did not advance"
        );
        app.wait(Duration::from_millis(25)).unwrap();
    }
}

const SHEET: &str = "label:Sign in to Owned resource workflows";

/// Connects the saved reference and allows its interactive plugin.
fn allow_and_sign_in(app: &mut nsh_testing::Headless, fixture: &Fixture) {
    connect(app, fixture);
    review_shown(app);
    app.press("label:Allow credential plugin and sign in")
        .unwrap();
    app.wait_state(SHEET).unwrap();
}

fn never_shows_passphrase(app: &nsh_testing::Headless) {
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|text| text.contains(PASSPHRASE)),
        "typed input never appears on screen"
    );
}

fn failed(screen: &nsh_testing::Screen) -> bool {
    screen
        .texts()
        .iter()
        .any(|text| text.starts_with("Sign-in failed: "))
}

#[test]
fn an_interactive_plugin_runs_only_after_review() {
    let fixture = Fixture::new();
    device_plugin(&fixture, "Always");
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    assert!(
        app.screen()
            .enabled("label:Allow credential plugin and sign in")
            .unwrap()
    );
    assert!(app.shows("Allow and sign in"));
    app.wait(Duration::from_millis(500)).unwrap();
    assert_eq!(runs(&fixture), 0, "nothing runs before Allow");
    assert!(fixture.requests().is_empty());
    assert!(!app.screen().matches(SHEET).unwrap());
    app.press("label:Cancel credential plugin").unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(runs(&fixture), 0);
    assert!(fixture.requests().is_empty());
}

#[test]
fn a_device_code_sign_in_shows_the_page_and_code_then_connects() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    device_plugin(&fixture, "Always");
    let mut app = crate::tsx::tests::start();
    allow_and_sign_in(&mut app, &fixture);
    app.wait_state(&format!("text:{DEVICE_CODE}")).unwrap();
    assert!(app.shows(DEVICE_URL));
    assert!(app.shows("Open this page and enter the code"));
    assert!(app.shows("credential-plugin · get-token"));
    assert!(app.shows("Waiting for the browser…"));
    // The parsed output folds away behind Show output.
    let prompt = format!("To sign in, open {DEVICE_URL} and enter the code {DEVICE_CODE}.");
    assert!(!app.shows(&prompt));
    app.press("label:Show output").unwrap();
    app.wait_until("output shown", Duration::from_secs(2), |s| s.shows(&prompt))
        .unwrap();
    app.press("label:Copy sign-in link").unwrap();
    app.wait_until("link copied", Duration::from_secs(2), |s| {
        s.clipboard() == Some(DEVICE_URL)
    })
    .unwrap();
    // The primary action copies the code and opens the page.
    app.press("label:Copy code and open").unwrap();
    app.wait_until("code copied and page opened", Duration::from_secs(2), |s| {
        s.clipboard() == Some(DEVICE_CODE) && s.opened_urls().iter().any(|url| url == DEVICE_URL)
    })
    .unwrap();
    assert_eq!(app.screen().opened_urls().len(), 1);
    assert!(
        fixture.requests().is_empty(),
        "nothing connects before signing in"
    );
    std::fs::write(fixture.state.join("go"), "").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(runs(&fixture), 1, "the signed-in session is reused");
    assert!(
        authorized(&fixture),
        "the plugin's token signs the requests"
    );
}

#[test]
fn a_prompt_sign_in_sends_the_masked_line() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    prompt_plugin(&fixture, "Always");
    let mut app = crate::tsx::tests::start();
    let masked = Arc::new(AtomicBool::new(false));
    let seen = masked.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let nsh_core::MountItem::Input { config, .. } = item
                && config.secure
            {
                seen.store(true, Ordering::Relaxed);
            }
        }
    });
    allow_and_sign_in(&mut app, &fixture);
    app.wait_state("label:Passphrase:").unwrap();
    assert!(masked.load(Ordering::Relaxed), "the input is masked");
    app.type_text("label:Passphrase:", PASSPHRASE).unwrap();
    never_shows_passphrase(&app);
    app.press("label:Send sign-in input").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    never_shows_passphrase(&app);
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
    never_shows_passphrase(&app);
}

#[test]
fn cancel_kills_the_helper_and_nothing_connects() {
    let fixture = Fixture::new();
    device_plugin(&fixture, "Always");
    let mut app = crate::tsx::tests::start();
    allow_and_sign_in(&mut app, &fixture);
    wait_for_ticks(&mut app, &fixture, 3);
    app.press("label:Cancel sign-in").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(2)).unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    let after = ticks(&fixture);
    app.wait(Duration::from_millis(600)).unwrap();
    assert_eq!(ticks(&fixture), after, "the helper was killed");
    std::fs::write(fixture.state.join("go"), "").unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(fixture.requests().is_empty(), "nothing connects");
    assert!(!authorized(&fixture));
}

#[test]
fn a_failed_sign_in_shows_the_error_and_tries_again() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    prompt_plugin(&fixture, "Always");
    let mut app = crate::tsx::tests::start();
    allow_and_sign_in(&mut app, &fixture);
    app.wait_state("label:Passphrase:").unwrap();
    app.type_text("label:Passphrase:", "wrong").unwrap();
    app.press("label:Send sign-in input").unwrap();
    app.wait_until("failure", Duration::from_secs(10), failed)
        .unwrap();
    assert!(app.shows("Try again"));
    assert!(fixture.requests().is_empty());
    app.press("text:Try again").unwrap();
    app.wait_until("running again", Duration::from_secs(10), |s| {
        !failed(s) && s.matches("label:Passphrase:").unwrap_or(false)
    })
    .unwrap();
    app.type_text("label:Passphrase:", PASSPHRASE).unwrap();
    app.press("label:Send sign-in input").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(runs(&fixture), 2);
    assert!(authorized(&fixture));
}

fn dismiss_initial_sign_in(app: &mut nsh_testing::Headless) {
    app.wait_state(SHEET).unwrap();
    app.press("label:Cancel sign-in").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(5)).unwrap();
}

#[test]
fn a_connection_whose_plugin_needs_input_offers_sign_in_on_its_notice() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    // Background runs get no stdin and fail; a sign-in session prompts.
    prompt_plugin(&fixture, "IfAvailable");
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    dismiss_initial_sign_in(&mut app);
    app.press("label:Pods").unwrap();
    app.wait_until("authentication notice", Duration::from_secs(15), |s| {
        s.shows("Cannot list pods · authentication failed")
            && s.matches("label:Sign in").unwrap_or(false)
    })
    .unwrap();
    assert!(!authorized(&fixture));
    app.press("label:Sign in").unwrap();
    app.wait_state(SHEET).unwrap();
    app.wait_state("label:Passphrase:").unwrap();
    app.type_text("label:Passphrase:", PASSPHRASE).unwrap();
    app.press("label:Send sign-in input").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
    never_shows_passphrase(&app);
}

#[test]
fn a_connection_switch_cancels_its_sign_in() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    device_plugin(&fixture, "IfAvailable");
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    dismiss_initial_sign_in(&mut app);
    app.press("label:Pods").unwrap();
    app.wait_until("sign in offered", Duration::from_secs(15), |s| {
        s.matches("label:Sign in").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Sign in").unwrap();
    app.wait_state(&format!("text:{DEVICE_CODE}")).unwrap();
    wait_for_ticks(&mut app, &fixture, 3);
    app.press_key("mod+,").unwrap();
    app.wait_state("label:Disconnect").unwrap();
    // Model an already queued Disconnect action while the sheet is modal.
    app.press_at(
        "label:Disconnect",
        nsh_core::geometry::point(nsh_core::geometry::px(8.), nsh_core::geometry::px(8.)),
    )
    .unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(2)).unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    let after = ticks(&fixture);
    app.wait(Duration::from_millis(600)).unwrap();
    assert_eq!(ticks(&fixture), after, "the helper was killed");
    assert!(!authorized(&fixture));
}

/// A shorter sheet limit for one test-owned plugin, removed when the test ends.
struct TimeLimit(std::path::PathBuf);
impl TimeLimit {
    fn set(executable: &std::path::Path, limit: Duration) -> Self {
        let executable = executable.canonicalize().unwrap();
        crate::sign_in::TEST_TIME_LIMITS
            .lock()
            .unwrap()
            .push((executable.clone(), limit));
        Self(executable)
    }
}
impl Drop for TimeLimit {
    fn drop(&mut self) {
        if let Ok(mut limits) = crate::sign_in::TEST_TIME_LIMITS.lock() {
            limits.retain(|(path, _)| *path != self.0);
        }
    }
}

#[test]
fn a_sign_in_that_never_finishes_is_stopped_at_its_limit() {
    let fixture = Fixture::new();
    device_plugin(&fixture, "Always");
    let _limit = TimeLimit::set(
        &fixture.state.join("credential-plugin"),
        Duration::from_secs(3),
    );
    let mut app = crate::tsx::tests::start();
    allow_and_sign_in(&mut app, &fixture);
    wait_for_ticks(&mut app, &fixture, 1);
    app.wait_until("stopped", Duration::from_secs(10), |s| {
        s.shows("Stopped credential-plugin after 3 seconds without finishing.")
    })
    .unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    let after = ticks(&fixture);
    app.wait(Duration::from_millis(600)).unwrap();
    assert_eq!(ticks(&fixture), after, "the helper was killed");
    assert!(app.shows("Try again"));
    assert!(!app.shows("Waiting for the browser…"));
    assert!(
        !app.shows("Copy code and open"),
        "a stopped helper's code is gone"
    );
    // Its output stays readable.
    assert!(app.shows(&format!(
        "To sign in, open {DEVICE_URL} and enter the code {DEVICE_CODE}."
    )));
    assert!(fixture.requests().is_empty(), "nothing connects");
}

const AWS_URL: &str = "https://device.sso.example.test/";
const AWS_CODE: &str = "WXYZ-ABCD";

/// A fake `aws`: `eks get-token` fails as an expired SSO session does until
/// `sso login` ran; `sso login` prints its page and code, then waits for `go`.
/// Runs are recorded in `plugin-runs`, sign-ins (with their arguments) in
/// `aws-logins`.
fn aws_plugin(fixture: &Fixture, exec: Value) -> std::path::PathBuf {
    let bin = fixture.state.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("aws");
    let signed = fixture.state.join("aws-signed-in");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  sso)\n    echo \"$*\" >> '{logins}'\n    echo 'Attempting to automatically open the SSO authorization page in your default browser.'\n    echo 'If the browser does not open or you wish to use a different device to authorize this request, open the following URL:'\n    echo\n    echo '{AWS_URL}'\n    echo\n    echo 'Then enter the code:'\n    echo\n    echo '{AWS_CODE}'\n    i=0\n    while [ ! -f '{go}' ]; do i=$((i+1)); [ $i -gt 600 ] && exit 1; sleep 0.05; done\n    : > '{signed}'\n    echo 'Successfully logged into Start URL: https://example.test/start'\n    exit 0;;\nesac\necho run >> '{runs}'\nif [ -f '{signed}' ]; then\n  printf '%s' '{{\"apiVersion\":\"{protocol}\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"{TOKEN}\"}}}}'\n  exit 0\nfi\necho 'Error when retrieving token from sso: Token has expired and refresh failed' >&2\nexit 255\n",
            logins = fixture.state.join("aws-logins").display(),
            go = fixture.state.join("go").display(),
            signed = signed.display(),
            runs = fixture.state.join("plugin-runs").display(),
            protocol = exec["apiVersion"].as_str().unwrap(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut exec = exec;
    exec["command"] = json!(script);
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"] = json!({ "exec": exec });
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    script
}

fn logins(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.state.join("aws-logins"))
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The provider sign-in's page and code show; Copy code and open opens the
/// page; then the fake signs in.
fn complete_aws_sign_in(app: &mut nsh_testing::Headless, fixture: &Fixture) {
    app.wait_state(&format!("text:{AWS_CODE}")).unwrap();
    assert!(app.shows("aws · sso"));
    assert!(app.shows("Waiting for the browser…"));
    assert!(
        !app.screen().matches("label:Send sign-in input").unwrap(),
        "the provider sign-in reads no input"
    );
    app.press("label:Copy code and open").unwrap();
    app.wait_until("code copied and page opened", Duration::from_secs(2), |s| {
        s.clipboard() == Some(AWS_CODE) && s.opened_urls().iter().any(|url| url == AWS_URL)
    })
    .unwrap();
    std::fs::write(fixture.state.join("go"), "").unwrap();
}

#[test]
fn an_expired_aws_sso_session_offers_sign_in_with_aws_then_lists_again() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let script = aws_plugin(
        &fixture,
        json!({
            "apiVersion": "client.authentication.k8s.io/v1beta1",
            "args": ["--region", "eu-west-1", "eks", "get-token", "--cluster-name", "fixture", "--profile", "p"],
        }),
    );
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    review_shown(&mut app);
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    // The approved plugin's first answer is an expired session: the sheet
    // offers the sign-in at once, and runs it only after its own approval.
    app.wait_state(SHEET).unwrap();
    app.wait_until("sign-in offered", Duration::from_secs(10), |s| {
        s.matches(&format!("{SHEET} >> text:Run sign-in command"))
            .unwrap_or(false)
    })
    .unwrap();
    assert!(logins(&fixture).is_empty(), "nothing signs in on its own");
    app.press("label:Cancel sign-in").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(5)).unwrap();
    // Overview, where a connection lands, offers the same recovery, and the
    // sheet does not open again by itself.
    app.wait_until("Overview sign-in", Duration::from_secs(15), |s| {
        s.texts().contains(&"Pods unavailable")
            && s.matches("label:Sign in with AWS").unwrap_or(false)
            && s.matches("label:Try again").unwrap_or(false)
    })
    .unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(!app.screen().matches(SHEET).unwrap());
    app.press("label:Pods").unwrap();
    app.wait_until("expired session notice", Duration::from_secs(15), |s| {
        s.texts()
            .iter()
            .any(|t| t.ends_with(" AWS profile p: SSO session expired."))
            && s.matches("label:Sign in with AWS").unwrap_or(false)
    })
    .unwrap();
    assert!(!app.screen().matches("label:Sign in").unwrap());
    assert!(logins(&fixture).is_empty(), "nothing signs in on its own");
    // The kubeconfig moves to another profile under the connection: its
    // sign-in stays the session's (`--profile p`, checked below).
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"]["exec"]["args"][7] = json!("other");
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    let failed_runs = runs(&fixture);
    app.press("label:Sign in with AWS").unwrap();
    app.wait_state(SHEET).unwrap();
    // The different command is shown exactly and runs only after approval.
    let command = format!(
        "{} sso login --profile p",
        script.canonicalize().unwrap().display()
    );
    app.wait_until("command shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    assert!(app.shows("Sign-in failed: AWS profile p: SSO session expired."));
    assert!(!app.shows("Open Terminal"), "a sign-in fixes it");
    assert!(
        app.screen()
            .matches("label:Remember this approval")
            .unwrap()
    );
    // The sheet's own Try again is not offered (the notice keeps one).
    assert!(
        !app.screen()
            .matches(&format!("{SHEET} >> text:Try again"))
            .unwrap()
    );
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(logins(&fixture).is_empty());
    app.press(&format!("{SHEET} >> text:Run sign-in command"))
        .unwrap();
    complete_aws_sign_in(&mut app, &fixture);
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    // Namespace choices that failed before the sign-in load again.
    app.wait_for_gone(
        "text:Cannot load namespace choices",
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(
        logins(&fixture),
        ["sso login --profile p"],
        "signed in once"
    );
    assert!(runs(&fixture) > failed_runs, "the plugin ran again");
    assert!(authorized(&fixture));
}

#[test]
fn a_sign_in_sheet_offers_aws_when_the_plugin_reports_an_expired_session() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let script = aws_plugin(
        &fixture,
        json!({
            "apiVersion": "client.authentication.k8s.io/v1",
            "args": ["eks", "get-token", "--cluster-name", "fixture"],
            "env": [{"name": "AWS_PROFILE", "value": "q"}],
            "interactiveMode": "Always",
        }),
    );
    let mut app = crate::tsx::tests::start();
    allow_and_sign_in(&mut app, &fixture);
    let command = format!(
        "{} sso login --profile q",
        script.canonicalize().unwrap().display()
    );
    app.wait_until("command shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    assert!(app.shows("Sign-in failed: AWS profile q: SSO session expired."));
    assert!(app.shows("Environment: AWS_PROFILE"));
    assert!(!app.shows("Try again"));
    assert_eq!(runs(&fixture), 1);
    assert!(logins(&fixture).is_empty());
    app.press("label:Remember this approval").unwrap();
    app.press(&format!("{SHEET} >> text:Run sign-in command"))
        .unwrap();
    complete_aws_sign_in(&mut app, &fixture);
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(logins(&fixture), ["sso login --profile q"]);
    assert_eq!(
        runs(&fixture),
        2,
        "the plugin ran once more, then connected"
    );
    assert!(authorized(&fixture));
}

const EXPIRED_KEYS_TOKEN: &str = "k8s-aws-v1.signed-with-expired-keys";

/// A fake `aws` whose behaviour follows the `aws-mode` file, read on every
/// run so a test can change it as the user would fix their keys:
/// - `expired`: get-token signs a token the API rejects; sts reports
///   ExpiredToken.
/// - `accepted`: the same token; sts accepts the keys.
/// - `nocreds`, `login`: get-token fails as the CLI does without
///   credentials, or with an expired `aws login` session.
/// - `mfa`: get-token asks for an MFA code on its input; 123456 signs in.
/// - `ok`: get-token signs a token the API accepts; sts accepts the keys.
///
/// `aws login` switches to `ok`. Every call is recorded in `aws-calls`.
fn aws_cli(fixture: &Fixture, mode: &str) -> std::path::PathBuf {
    let bin = fixture.state.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("aws");
    let mode_file = fixture.state.join("aws-mode");
    std::fs::write(&mode_file, mode).unwrap();
    let token = |token: &str| {
        format!(
            "printf '%s' '{{\"apiVersion\":\"client.authentication.k8s.io/v1beta1\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"{token}\"}}}}'"
        )
    };
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{calls}'\nmode=$(cat '{mode}')\ncase \"$1\" in\n  sts) if [ \"$mode\" = accepted ] || [ \"$mode\" = ok ]; then echo '{{\"Arn\": \"arn:aws:iam::111111111111:user/u\"}}'; exit 0; fi\n    echo 'aws: [ERROR]: An error occurred (ExpiredToken) when calling the GetCallerIdentity operation: The security token included in the request is expired' >&2; exit 254;;\n  login) echo ok > '{mode}'; echo 'Updated profile p'; exit 0;;\nesac\necho run >> '{runs}'\ncase \"$mode\" in\n  expired|accepted) {rejected}; exit 0;;\n  ok) {accepted}; exit 0;;\n  nocreds) echo 'aws: [ERROR]: An error occurred (NoCredentials): Unable to locate credentials. You can configure credentials by running \"aws login\".' >&2; exit 253;;\n  login) echo \"aws: [ERROR]: Your session has expired. Please reauthenticate using 'aws login'.\" >&2; exit 255;;\n  mfa) printf 'Enter MFA code for arn:aws:iam::111111111111:mfa/u: ' >&2; read code; if [ \"$code\" = 123456 ]; then {accepted}; exit 0; fi; exit 255;;\nesac\nexit 9\n",
            calls = fixture.state.join("aws-calls").display(),
            mode = mode_file.display(),
            runs = fixture.state.join("plugin-runs").display(),
            rejected = token(EXPIRED_KEYS_TOKEN),
            accepted = token(TOKEN),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    fixture.control("reject-tokens.json", &json!([EXPIRED_KEYS_TOKEN]));
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"] = json!({"exec": {
        "apiVersion": "client.authentication.k8s.io/v1beta1",
        "command": script,
        "args": ["--region", "eu-west-1", "eks", "get-token", "--cluster-name", "fixture"],
        "env": [{"name": "AWS_PROFILE", "value": "p"}],
    }});
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    script
}

fn aws_calls(fixture: &Fixture, command: &str) -> usize {
    std::fs::read_to_string(fixture.state.join("aws-calls"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with(command))
        .count()
}

/// Connects the fixture through the fake `aws` and waits for the Pods
/// notice ending in `failure` with the notice actions `actions`.
fn provider_notice(
    app: &mut nsh_testing::Headless,
    fixture: &Fixture,
    failure: &str,
    actions: &[&str],
) {
    connect(app, fixture);
    review_shown(app);
    app.press("label:Allow credential plugin and connect")
        .unwrap();
    if actions
        .first()
        .is_some_and(|a| *a == "Sign in" || a.starts_with("Sign in with"))
    {
        // The approved plugin's first answer needs a sign-in: the sheet
        // offers it at once. Cancelled, the notice keeps the same offer.
        dismiss_initial_sign_in(app);
    }
    app.press("label:Pods").unwrap();
    let wanted = format!(" {failure}");
    app.wait_until("AWS notice", Duration::from_secs(15), |s| {
        s.texts().iter().any(|t| t.ends_with(&wanted))
            && actions
                .iter()
                .all(|a| s.matches(&format!("label:{a}")).unwrap_or(false))
    })
    .unwrap();
    assert!(!authorized(fixture));
}

#[test]
fn eks_rejecting_expired_keys_offers_a_check_a_terminal_and_try_again() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let root = fixture.state.join("terminals");
    let _owner = crate::terminal::TEST_ROOT_OWNER
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *crate::terminal::TEST_ROOT.lock().unwrap() = Some(root.clone());
    let script = aws_cli(&fixture, "expired");
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "AWS profile p: EKS rejected the token.",
        &["Check AWS credentials", "Open Terminal for sign-in"],
    );
    assert_eq!(aws_calls(&fixture, "sts"), 0, "nothing runs on its own");
    app.press("label:Check AWS credentials").unwrap();
    app.wait_state(SHEET).unwrap();
    let command = format!(
        "{} sts get-caller-identity --output json --profile p --region eu-west-1",
        script.canonicalize().unwrap().display()
    );
    app.wait_until("check shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    app.press(&format!("{SHEET} >> text:Run credential check"))
        .unwrap();
    app.wait_state("text:Sign-in failed: AWS profile p: Credentials expired.")
        .unwrap();
    assert_eq!(aws_calls(&fixture, "sts"), 1);
    // The user renews the keys in a terminal on the profile, then tries again.
    app.press(&format!("{SHEET} >> text:Open Terminal"))
        .unwrap();
    app.wait_until("terminal launched", Duration::from_secs(10), |_| {
        crate::terminal::LAUNCHED.lock().unwrap().iter().any(|l| {
            l.args.last().is_some_and(|script| {
                std::path::Path::new(script).starts_with(&root)
                    && std::fs::read_to_string(script)
                        .unwrap_or_default()
                        .contains("KITHSCOPE_ENV_AWS_PROFILE='p'")
            })
        })
    })
    .unwrap();
    assert!(app.screen().matches(SHEET).unwrap(), "the sheet stays");
    // Try again checks again; once AWS accepts the renewed keys, the plugin
    // runs and the list loads.
    std::fs::write(fixture.state.join("aws-mode"), "ok").unwrap();
    app.press(&format!("{SHEET} >> text:Try again")).unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    assert_eq!(aws_calls(&fixture, "sts"), 2);
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
    *crate::terminal::TEST_ROOT.lock().unwrap() = None;
}

#[test]
fn a_check_aws_accepts_says_so_and_the_list_keeps_its_notice() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    aws_cli(&fixture, "accepted");
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "AWS profile p: EKS rejected the token.",
        &["Check AWS credentials"],
    );
    app.press("label:Check AWS credentials").unwrap();
    app.wait_state(SHEET).unwrap();
    app.wait_state(&format!("{SHEET} >> text:Run credential check"))
        .unwrap();
    app.press(&format!("{SHEET} >> text:Run credential check"))
        .unwrap();
    app.wait_state("text:AWS accepts profile p.").unwrap();
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("arn:aws:iam::111111111111:user/u"))
    );
    assert!(app.shows("Try again"));
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("Sign-in failed"))
    );
    let runs_before = runs(&fixture);
    // Try again runs the plugin; EKS still rejects its token.
    app.press(&format!("{SHEET} >> text:Try again")).unwrap();
    app.wait_until("plugin ran again", Duration::from_secs(10), |_| {
        runs(&fixture) > runs_before
    })
    .unwrap();
    assert!(!authorized(&fixture));
}

#[test]
fn missing_aws_credentials_offer_a_terminal_and_try_again() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    aws_cli(&fixture, "nocreds");
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "AWS profile p: No credentials.",
        &["Open Terminal for sign-in", "Try again"],
    );
    assert!(!app.screen().matches("label:Sign in with AWS").unwrap());
    std::fs::write(fixture.state.join("aws-mode"), "ok").unwrap();
    app.press("label:Try again").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
}

#[test]
fn an_mfa_role_takes_its_code_on_the_sheet() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    aws_cli(&fixture, "mfa");
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "AWS profile p: MFA required.",
        &["Enter MFA code"],
    );
    app.press("label:Enter MFA code").unwrap();
    app.wait_state(SHEET).unwrap();
    let prompt = "label:Enter MFA code for arn:aws:iam::111111111111:mfa/u:";
    app.wait_state(prompt).unwrap();
    app.type_text(prompt, "123456").unwrap();
    app.press("label:Send sign-in input").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
    assert!(
        !app.screen().texts().iter().any(|t| t.contains("123456")),
        "the code is never shown"
    );
}

#[test]
fn an_expired_aws_login_session_offers_aws_login() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let script = aws_cli(&fixture, "login");
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "AWS profile p: Login session expired.",
        &["Sign in with AWS"],
    );
    app.press("label:Sign in with AWS").unwrap();
    app.wait_state(SHEET).unwrap();
    let command = format!(
        "{} login --profile p --region eu-west-1",
        script.canonicalize().unwrap().display()
    );
    app.wait_until("command shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    assert_eq!(aws_calls(&fixture, "login"), 0);
    app.press(&format!("{SHEET} >> text:Run sign-in command"))
        .unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(aws_calls(&fixture, "login"), 1);
    assert!(authorized(&fixture));
}

/// Writes a fake provider plugin `bin/‹name›` (and any `extra` CLIs beside
/// it) and points the fixture's user at it.
fn provider_plugin(
    fixture: &Fixture,
    name: &str,
    body: &str,
    args: Value,
    extra: &[(&str, &str)],
) -> std::path::PathBuf {
    let bin = fixture.state.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (file, text) in std::iter::once((name, body)).chain(extra.iter().copied()) {
        let path = bin.join(file);
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"] = json!({"exec": {
        "apiVersion": "client.authentication.k8s.io/v1beta1",
        "command": bin.join(name),
        "args": args,
    }});
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    bin
}

fn credential_json() -> String {
    format!(
        "printf '%s' '{{\"apiVersion\":\"client.authentication.k8s.io/v1beta1\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"{TOKEN}\"}}}}'"
    )
}

#[test]
fn gke_without_a_gcloud_account_offers_gcloud_auth_login() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let signed = fixture.state.join("gcloud-signed-in");
    let runs = fixture.state.join("plugin-runs");
    let bin = provider_plugin(
        &fixture,
        "gke-gcloud-auth-plugin",
        &format!(
            "echo run >> '{runs}'\nif [ -f '{signed}' ]; then {credential}; exit 0; fi\necho 'failure while executing gcloud, with args [config config-helper --format=json]: exit status 1 (err: ERROR: (gcloud.config.config-helper) You do not currently have an active account selected.' >&2\nexit 1",
            runs = runs.display(),
            signed = signed.display(),
            credential = credential_json(),
        ),
        json!([]),
        &[(
            "gcloud",
            &format!(
                "echo \"$*\" >> '{calls}'\necho 'Your browser has been opened to visit:' >&2\necho '    https://accounts.google.com/o/oauth2/auth?x=1' >&2\n: > '{signed}'\necho 'You are now logged in as [u@example.com].' >&2",
                calls = fixture.state.join("gcloud-calls").display(),
                signed = signed.display(),
            ),
        )],
    );
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "Google Cloud: Not signed in.",
        &["Sign in with Google Cloud", "Try again"],
    );
    app.press("label:Sign in with Google Cloud").unwrap();
    app.wait_state(SHEET).unwrap();
    let command = format!(
        "{} auth login",
        bin.join("gcloud").canonicalize().unwrap().display()
    );
    app.wait_until("gcloud command shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    assert!(
        !fixture.state.join("gcloud-calls").exists(),
        "nothing runs before approval"
    );
    app.press(&format!("{SHEET} >> text:Run sign-in command"))
        .unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.state.join("gcloud-calls")).unwrap(),
        "auth login\n"
    );
    assert!(authorized(&fixture));
}

#[test]
fn an_azure_device_code_sign_in_shows_its_code_on_the_sheet() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let go = fixture.state.join("go");
    provider_plugin(
        &fixture,
        "kubelogin",
        &format!(
            "echo 'To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code AZ7Q4XWD to authenticate.' >&2\ncase \"$KUBERNETES_EXEC_INFO\" in *'\"interactive\":true'*) ;; *) exit 1;; esac\ni=0\nwhile [ ! -f '{go}' ]; do i=$((i+1)); [ $i -gt 600 ] && exit 1; sleep 0.05; done\n{credential}",
            go = go.display(),
            credential = credential_json(),
        ),
        json!([
            "get-token",
            "--server-id",
            "6dae42f8-4368-4678-94ff-3960e28e3630",
            "--login",
            "devicecode"
        ]),
        &[],
    );
    let mut app = crate::tsx::tests::start();
    provider_notice(&mut app, &fixture, "Azure: Sign-in required.", &["Sign in"]);
    assert!(
        !app.screen()
            .matches("label:Open Terminal for sign-in")
            .unwrap()
    );
    app.press("label:Sign in").unwrap();
    app.wait_state(SHEET).unwrap();
    app.wait_state("text:AZ7Q4XWD").unwrap();
    assert!(app.shows("https://microsoft.com/devicelogin"));
    std::fs::write(&go, "").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
}

#[test]
fn a_digitalocean_plugin_without_a_token_offers_a_terminal() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let signed = fixture.state.join("doctl-token");
    provider_plugin(
        &fixture,
        "doctl",
        &format!(
            "if [ -f '{signed}' ]; then {credential}; exit 0; fi\necho \"Error: Unable to initialize DigitalOcean API client: access token is required. (hint: run 'doctl auth init')\" >&2\nexit 1",
            signed = signed.display(),
            credential = credential_json(),
        ),
        json!([
            "kubernetes",
            "cluster",
            "kubeconfig",
            "exec-credential",
            "--version=v1beta1",
            "--context",
            "ops",
            "c1"
        ]),
        &[],
    );
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "DigitalOcean context ops: Not signed in.",
        &["Open Terminal for sign-in", "Try again"],
    );
    std::fs::write(&signed, "").unwrap();
    app.press("label:Try again").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert!(authorized(&fixture));
}

#[test]
fn an_expired_alibaba_cloudsso_sign_in_runs_aliyun_configure_with_typed_answers() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let signed = fixture.state.join("aliyun-signed-in");
    let bin = provider_plugin(
        &fixture,
        "ack-ram-tool",
        &format!(
            "if [ -f '{signed}' ]; then {credential}; exit 0; fi\necho 'error: get credentials: CloudSSO access token is expired, please re-login with command: aliyun configure --profile ops' >&2\nexit 1",
            signed = signed.display(),
            credential = credential_json(),
        ),
        json!([
            "credential-plugin",
            "get-credential",
            "--cluster-id",
            "c1",
            "--api-version",
            "v1beta1",
            "--profile-name",
            "ops"
        ]),
        &[(
            "aliyun",
            &format!(
                "echo \"$*\" >> '{calls}'\nprintf 'CloudSSO Sign In Url [https://signin.example/start]: '\nread url\necho 'SignIn url: https://signin.example/device'\necho 'User code: ALI-7Q4X'\ni=0\nwhile [ ! -f '{go}' ]; do i=$((i+1)); [ $i -gt 600 ] && exit 1; sleep 0.05; done\nprintf 'Please choose an account: '\nread account\n: > '{signed}'\necho 'Configure Done!!!'",
                calls = fixture.state.join("aliyun-calls").display(),
                go = fixture.state.join("go").display(),
                signed = signed.display(),
            ),
        )],
    );
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "Alibaba Cloud profile ops: CloudSSO sign-in expired.",
        &["Sign in with Alibaba Cloud", "Try again"],
    );
    app.press("label:Sign in with Alibaba Cloud").unwrap();
    app.wait_state(SHEET).unwrap();
    let command = format!(
        "{} configure --mode CloudSSO --profile ops",
        bin.join("aliyun").canonicalize().unwrap().display()
    );
    app.wait_until("aliyun command shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    app.press(&format!("{SHEET} >> text:Run sign-in command"))
        .unwrap();
    // aliyun asks for its sign-in URL: Send keeps the default.
    let prompt = "label:CloudSSO Sign In Url [https://signin.example/start]:";
    app.wait_state(prompt).unwrap();
    // The question shows as asked; its default is not a page to open.
    assert!(app.shows("CloudSSO Sign In Url [https://signin.example/start]:"));
    assert!(!app.screen().matches("label:Open sign-in link").unwrap());
    app.press("label:Send sign-in input").unwrap();
    // Then its device page and code, until the browser step is done.
    app.wait_state("text:ALI-7Q4X").unwrap();
    assert!(app.screen().matches("label:Copy code and open").unwrap());
    assert!(app.screen().matches("label:Sign-in input").unwrap());
    std::fs::write(fixture.state.join("go"), "").unwrap();
    // A question after it is the next step: the finished page leaves.
    app.wait_state("label:Please choose an account:").unwrap();
    assert!(!app.screen().matches("label:Copy code and open").unwrap());
    assert!(!app.shows("Waiting for the browser…"));
    app.press("label:Send sign-in input").unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.state.join("aliyun-calls")).unwrap(),
        "configure --mode CloudSSO --profile ops\n"
    );
    assert!(authorized(&fixture));
}

#[test]
fn an_expired_tencent_token_offers_tccli_auth_login() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    let signed = fixture.state.join("tccli-signed-in");
    let bin = provider_plugin(
        &fixture,
        "tke-cam-tool",
        &format!(
            "if [ -f '{signed}' ]; then {credential}; exit 0; fi\necho '[TencentCloudSDKException] code:AuthFailure.TokenFailure message:token failure requestId:r1' >&2\nexit 1",
            signed = signed.display(),
            credential = credential_json(),
        ),
        json!([
            "exec-cred",
            "token",
            "--cluster-id",
            "cls-8xk2m4qa",
            "--profile",
            "dev"
        ]),
        &[(
            "tccli",
            &format!(
                "echo \"$*\" >> '{calls}'\necho 'Your browser is open, please complete the login according to the prompts'\necho 'https://cloud.tencent.com/open/authorize?x=1'\n: > '{signed}'\necho 'Login succeed, credential has been written to /home/.tccli/dev.credential'",
                calls = fixture.state.join("tccli-calls").display(),
                signed = signed.display(),
            ),
        )],
    );
    let mut app = crate::tsx::tests::start();
    provider_notice(
        &mut app,
        &fixture,
        "Tencent Cloud profile dev: Sign-in expired.",
        &["Sign in with Tencent Cloud", "Try again"],
    );
    app.press("label:Sign in with Tencent Cloud").unwrap();
    app.wait_state(SHEET).unwrap();
    let command = format!(
        "{} auth login --profile dev",
        bin.join("tccli").canonicalize().unwrap().display()
    );
    app.wait_until("tccli command shown", Duration::from_secs(10), |s| {
        s.shows(&command)
    })
    .unwrap();
    app.press(&format!("{SHEET} >> text:Run sign-in command"))
        .unwrap();
    app.wait_for_gone(SHEET, Duration::from_secs(10)).unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.state.join("tccli-calls")).unwrap(),
        "auth login --profile dev\n"
    );
    assert!(authorized(&fixture));
}

#[test]
fn an_expired_client_certificate_refused_by_the_server_names_its_expiry() {
    use base64::Engine as _;
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    // The server refuses the certificate user (no bearer token) with 401.
    fixture.control("reject-tokens.json", &json!([""]));
    let mut params = rcgen::CertificateParams::new(vec!["owned".to_owned()]).unwrap();
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2025, 6, 30);
    let key = rcgen::KeyPair::generate().unwrap();
    let certificate = params.self_signed(&key).unwrap();
    let b64 = |text: String| base64::engine::general_purpose::STANDARD.encode(text);
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"] = json!({
        "client-certificate-data": b64(certificate.pem()),
        "client-key-data": b64(key.serialize_pem()),
    });
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.wait_until("certificate expiry shown", Duration::from_secs(15), |s| {
        s.texts()
            .iter()
            .any(|t| t.contains("Client certificate expired on 2025-06-30 00:00 UTC."))
    })
    .unwrap();
    assert!(!fixture.requests().is_empty(), "the server decided");
}

#[test]
fn a_sign_in_sheet_for_a_new_connection_offers_no_terminal() {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    aws_cli(&fixture, "nocreds");
    // An interactive plugin signs in on the sheet before connecting.
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(fixture.config()).unwrap()).unwrap();
    config["users"][0]["user"]["exec"]["interactiveMode"] = json!("Always");
    std::fs::write(fixture.config(), config.to_string()).unwrap();
    let mut app = crate::tsx::tests::start();
    allow_and_sign_in(&mut app, &fixture);
    app.wait_state("text:Sign-in failed: AWS profile p: No credentials.")
        .unwrap();
    // Try again comes once the sheet found no command to offer; Open
    // Terminal would open the connected context, not this one.
    app.wait_state(&format!("{SHEET} >> text:Try again"))
        .unwrap();
    assert!(
        !app.screen()
            .matches(&format!("{SHEET} >> text:Open Terminal"))
            .unwrap()
    );
}
