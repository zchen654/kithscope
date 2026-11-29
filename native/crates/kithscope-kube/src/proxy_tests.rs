//! Real loopback proxy/TLS checks through the explicitly selected public loader.
use super::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct ProxyFixture {
    directory: PathBuf,
    child: Child,
    ready: Value,
}
impl ProxyFixture {
    async fn start() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "kithscope-owned-proxy-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let child = Command::new("python3")
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-api/proxy_fixture.py"))
            .arg(&directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut fixture = Self {
            directory,
            child,
            ready: Value::Null,
        };
        for _ in 0..200 {
            if let Ok(bytes) = std::fs::read(fixture.directory.join("ready.json")) {
                fixture.ready = serde_json::from_slice(&bytes).unwrap();
                return fixture;
            }
            assert!(
                fixture.child.try_wait().unwrap().is_none(),
                "proxy fixture exited"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("proxy fixture startup timed out");
    }
    async fn connection(&self, mode: &str, trusted_ca: bool) -> Connection {
        let scheme = if mode == "socks5" { "socks5" } else { "http" };
        let mut cluster = json!({"server":self.ready["endpoint"],"proxy-url":format!("{scheme}://127.0.0.1:{}",self.ready[mode].as_u64().unwrap())});
        if trusted_ca {
            cluster["certificate-authority"] = json!(self.directory.join("ca"));
        }
        let config = json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"owned","cluster":cluster}],"users":[{"name":"owned","user":{"token":"owned-proxy-token"}}],"contexts":[{"name":"explicit","context":{"cluster":"owned","user":"owned"}}],"current-context":"must-not-be-used"});
        let path = self.directory.join(format!("{mode}-{trusted_ca}.json"));
        std::fs::write(&path, config.to_string()).unwrap();
        Connection::load(&path, "explicit", 1).await.unwrap()
    }
    fn records(&self) -> Vec<Value> {
        std::fs::read_to_string(self.directory.join("requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}
impl Drop for ProxyFixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[tokio::test]
async fn selected_http_and_socks_proxies_preserve_verified_tls_and_api_credentials() {
    let fixture = ProxyFixture::start().await;
    for mode in ["http", "socks5"] {
        let connection = fixture.connection(mode, true).await;
        let result = connection.json_get("/api/v1/namespaces").await.unwrap();
        assert_eq!(result["metadata"]["resourceVersion"], "proxy-rv");
        let request = http::Request::get("/api/v1/namespaces")
            .body(Vec::new())
            .unwrap();
        let streamed: Value = bounded_request(connection.log_client.request(request))
            .await
            .unwrap();
        assert_eq!(streamed["metadata"]["resourceVersion"], "proxy-rv");
    }
    let records = fixture.records();
    assert_eq!(
        records
            .iter()
            .filter(|r| r["token"] == "Bearer owned-proxy-token")
            .count(),
        4
    );
    for mode in ["http", "socks5"] {
        assert!(records.iter().any(|r| r["proxy"] == mode));
    }
    assert!(
        records
            .iter()
            .filter(|r| !r["proxy"].is_null())
            .all(|r| !r.to_string().contains("owned-proxy-token"))
    );
}

#[tokio::test]
async fn selected_proxy_cannot_disable_tls_and_denial_is_not_a_permission_or_credential_leak() {
    let fixture = ProxyFixture::start().await;
    let connection = fixture.connection("http", false).await;
    let error = connection.json_get("/api/v1/namespaces").await.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Tls);
    let connection = fixture.connection("denied", true).await;
    let error = connection.json_get("/api/v1/namespaces").await.unwrap_err();
    assert!(![ErrorKind::Forbidden, ErrorKind::Authentication].contains(&error.kind));
    assert!(error.message.to_lowercase().contains("proxy"));
    assert!(!error.message.contains("owned-proxy-token"));
    assert!(!fixture.records().iter().any(|r| !r["api"].is_null()));
}

#[tokio::test]
async fn cancelling_a_stalled_proxy_request_returns_its_connection_permit() {
    let fixture = ProxyFixture::start().await;
    let connection = fixture.connection("stall", true).await;
    let available = connection.requests.available_permits();
    let worker = connection.clone();
    let task = tokio::spawn(async move { worker.json_get("/api/v1/namespaces").await });
    for _ in 0..100 {
        if connection.requests.available_permits() < available {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(connection.requests.available_permits() < available);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(connection.requests.available_permits(), available);
    assert!(!fixture.records().iter().any(|r| !r["api"].is_null()));
}
