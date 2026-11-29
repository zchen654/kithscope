//! Opt-in, real Service/runtime + explicit synthetic TLS API checks. No cluster,
//! native UI, default kubeconfig, process-global environment or host settings.
use crate::live::Service;
use kithscope_kube::Kind;
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    state: PathBuf,
    child: Option<Child>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            // This handle is the exact child spawned below, never a discovered PID.
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.state);
    }
}
impl Fixture {
    fn start() -> Self {
        Self::start_with_expired_certificate(false)
    }
    fn start_with_expired_certificate(expired: bool) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let state = root.join("native/artifacts").join(format!(
            "rate-limit-service-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&state).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut fixture = Self { state, child: None };
        fixture.child = Some(
            Command::new("python3")
                .arg(root.join("native/test-api/rate_limit_server.py"))
                .arg("--state-dir")
                .arg(&fixture.state)
                .args(if expired {
                    vec!["--expired-server-certificate"]
                } else {
                    Vec::new()
                })
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start only the owned loopback TLS fixture"),
        );
        let started = Instant::now();
        while !fixture.state.join("ready.json").exists() {
            assert!(
                fixture
                    .child
                    .as_mut()
                    .unwrap()
                    .try_wait()
                    .unwrap()
                    .is_none(),
                "synthetic TLS child exited before readiness"
            );
            assert!(
                started.elapsed() < Duration::from_secs(40),
                "synthetic TLS child readiness deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready = fixture.read("ready.json");
        assert_eq!(
            ready["pid"].as_u64(),
            Some(u64::from(fixture.child.as_ref().unwrap().id()))
        );
        assert_eq!(ready["synthetic"], true);
        assert!(
            ready["endpoint"]
                .as_str()
                .unwrap()
                .starts_with("https://127.0.0.1:")
        );
        assert_eq!(
            PathBuf::from(ready["config"].as_str().unwrap()),
            fixture.config()
        );
        fixture
    }
    fn config(&self) -> PathBuf {
        self.state.join("synthetic.kubeconfig")
    }
    fn read(&self, name: &str) -> Value {
        let bytes = fs::read(self.state.join(name)).unwrap();
        assert!(bytes.len() <= 64 * 1024, "bounded fixture evidence");
        serde_json::from_slice(&bytes).unwrap()
    }
    fn requests(&self, account: &str, namespace: &str) -> u64 {
        self.read("stats.json")["counters"][format!("{account}/{namespace}/pods/list")]["requests"]
            .as_u64()
            .unwrap_or(0)
    }
}
fn until(label: &str, limit: Duration, mut predicate: impl FnMut() -> bool) {
    let start = Instant::now();
    while !predicate() {
        assert!(
            start.elapsed() < limit,
            "{label}: bounded service condition did not become true"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn stale(service: &Service) -> bool {
    let view = service.view();
    view.status.starts_with("Stale ·")
        && view.status.contains("rate limiting")
        && view.rows.is_empty()
}
fn ready_uid(service: &Service, expected: &str, epoch: u64) -> bool {
    let view = service.view();
    view.epoch == epoch
        && view.status.starts_with("Live ·")
        && view.rows.len() == 1
        && view.rows[0].uid == expected
        && view.targets[0].stamp.epoch == epoch
}

#[test]
#[ignore = "Explicit synthetic HTTPS child, bounded wall-clock retry/cancellation check; no cluster or native UI"]
fn explicit_loopback_rate_limit_recovery_and_cancellation() {
    let fixture = Fixture::start();
    let service = Service::new();
    service.connect(fixture.config(), "old".into(), vec!["recovery".into()]);
    until(
        "initial header-only429 is visible",
        Duration::from_secs(6),
        || stale(&service),
    );
    assert_eq!(fixture.requests("old", "recovery"), 1);
    until(
        "two header-only429 responses recover",
        Duration::from_secs(17),
        || ready_uid(&service, "recovered-old", 1),
    );
    let evidence = fixture.read("stats.json");
    let attempts: Vec<_> = evidence["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| {
            // The Deployments list runs beside Pods; count the Pods list.
            event["account"] == "old"
                && event["namespace"] == "recovery"
                && event["watch"] == false
                && event["path"].as_str().is_some_and(|p| p.contains("/pods"))
        })
        .collect();
    assert_eq!(attempts.len(), 3);
    assert_eq!(
        attempts
            .iter()
            .map(|event| event["status"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![429, 429, 200]
    );
    let mut retry_gaps_ms = Vec::new();
    for pair in attempts.windows(2) {
        let delay = pair[1]["elapsed_seconds"].as_f64().unwrap()
            - pair[0]["elapsed_seconds"].as_f64().unwrap();
        retry_gaps_ms.push((delay * 1000.0).round() as u64);
        assert!(
            delay >= 4.95,
            "Retry-After5 header was ignored: synthetic request gap {delay:.3}s"
        );
        assert!(
            delay < 7.0,
            "bounded retry exceeded expected guidance+jitter margin"
        );
    }

    service.scope(Kind::Pods, vec!["throttle".into()]);
    until("scope429 enters backoff", Duration::from_secs(3), || {
        stale(&service)
    });
    assert_eq!(fixture.requests("old", "throttle"), 1);
    let throttled_generation = service.view().generation;
    service.scope(Kind::Pods, vec!["fresh".into()]);
    until(
        "new scope bypasses obsolete backoff",
        Duration::from_secs(3),
        || ready_uid(&service, "fresh-old", 1),
    );
    assert!(service.view().generation > throttled_generation);
    service.scope(Kind::Pods, vec!["throttle".into()]);
    until(
        "second scope429 enters backoff",
        Duration::from_secs(3),
        || stale(&service),
    );
    assert_eq!(fixture.requests("old", "throttle"), 2);
    service.connect(fixture.config(), "new".into(), vec!["fresh".into()]);
    until(
        "new connection bypasses obsolete backoff",
        Duration::from_secs(3),
        || ready_uid(&service, "fresh-new", 2),
    );
    assert_eq!(service.view().context, "new");
    service.scope(Kind::Pods, vec!["throttle".into()]);
    until(
        "new connection429 enters backoff",
        Duration::from_secs(3),
        || stale(&service),
    );
    assert_eq!(fixture.requests("new", "throttle"), 1);
    let start = Instant::now();
    drop(service);
    let shutdown_ms = start.elapsed().as_millis();
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "service teardown waited for retry backoff"
    );
    // Observe beyond the5s guidance plus maximum250ms jitter: cancelled scopes,
    // connection and service must never issue their pending retry requests.
    let observe = Instant::now();
    while observe.elapsed() < Duration::from_millis(5600) {
        assert_eq!(fixture.requests("old", "throttle"), 2);
        assert_eq!(fixture.requests("new", "throttle"), 1);
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!(
        "RATE_LIMIT_SERVICE repeated_header429_recovery=PASS retry_gaps_ms={retry_gaps_ms:?} scope_connection_shutdown_cancellation=PASS shutdown_ms={shutdown_ms} native_ui=NOT_TESTED"
    );
}

#[test]
#[ignore = "Explicit owned synthetic TLS child only; verifies actual rustls failures without native UI or cluster access"]
fn explicit_loopback_tls_and_authentication_errors() {
    use kithscope_kube::{Connection, ErrorKind};
    let fixture = Fixture::start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let connection = Connection::load(fixture.config(), "old", 1).await.unwrap();
        assert!(
            connection.namespaces(1).await.error.is_none(),
            "fixture CA is trusted by the real client"
        );
        let original: Value = serde_json::from_slice(&fs::read(fixture.config()).unwrap()).unwrap();
        for case in ["untrusted-ca", "wrong-hostname", "rejected-token"] {
            let mut config = original.clone();
            match case {
                "untrusted-ca" => {
                    config["clusters"][0]["cluster"]
                        .as_object_mut()
                        .unwrap()
                        .remove("certificate-authority-data");
                }
                "wrong-hostname" => {
                    config["clusters"][0]["cluster"]["tls-server-name"] = "wrong.invalid".into()
                }
                _ => config["users"][0]["user"]["token"] = "private-rejected-fixture-token".into(),
            }
            let path = fixture.state.join(format!("{case}.kubeconfig"));
            fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
            let connection = Connection::load(path, "old", 2).await.unwrap();
            let error = connection.namespaces(7).await.error.unwrap();
            assert_eq!(
                error.kind,
                if case == "rejected-token" {
                    ErrorKind::Authentication
                } else {
                    ErrorKind::Tls
                },
                "case {case}: {}",
                error.message
            );
            assert!(!error.message.contains("private-rejected-fixture-token"));
        }
    });
    drop(fixture);
    let expired = Fixture::start_with_expired_certificate(true);
    runtime.block_on(async {
        let connection = Connection::load(expired.config(), "old", 3).await.unwrap();
        let error = connection.namespaces(1).await.error.unwrap();
        assert_eq!(
            error.kind,
            ErrorKind::Tls,
            "expired leaf must be rejected by the actual TLS client: {}",
            error.message
        );
        assert!(error.message.contains("certificate validity"));
    });
    eprintln!(
        "SYNTHETIC_TLS trusted_ca=PASS untrusted_ca=REJECTED wrong_hostname=REJECTED expired_server_certificate=REJECTED rejected_token=AUTH helpers_executed=0 cluster_mutations=0 native_ui=NOT_TESTED"
    );
}
