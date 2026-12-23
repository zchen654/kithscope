//! Faithful provider-shaped simulation only; no cloud program/account/endpoint.
//! Official shapes: AWS CLI eks/get-token, Azure kubelogin exec-plugin, and
//! GKE cluster-access-for-kubectl documentation (checked7Nov2026).
//! https://docs.aws.amazon.com/cli/latest/reference/eks/get-token.html
//! https://azure.github.io/kubelogin/concepts/exec-plugin.html
//! https://docs.cloud.google.com/kubernetes-engine/docs/how-to/cluster-access-for-kubectl
//! https://github.com/kubernetes/cloud-provider-gcp/blob/master/cmd/gke-gcloud-auth-plugin/cred.go
//! Expired below observes Kithscope's proactive refresh_at threshold. The owned
//! endpoint accepts generation-shaped opaque strings; it validates no JWT/STS.
use super::*;
use base64::Engine as _;
use http_body_util::{BodyExt, Full};
use hyper::{
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, io::Write as _, sync::Mutex};

pub(in crate::auth) struct TokenApi {
    pub(in crate::auth) endpoint: String,
    pub(in crate::auth) ca: String,
    pub(in crate::auth) status: Arc<AtomicUsize>,
    pub(in crate::auth) writes: Arc<AtomicUsize>,
    pub(in crate::auth) generations: Arc<Mutex<Vec<usize>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for TokenApi {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl TokenApi {
    pub(in crate::auth) async fn new(prefix: &str) -> Self {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        let issuer =
            rcgen::CertifiedIssuer::self_signed(params, rcgen::KeyPair::generate().unwrap())
                .unwrap();
        let mut leaf = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
        leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = leaf.signed_by(&key, &issuer).unwrap();
        let ca = issuer.pem();
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone(), issuer.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("https://{}", listener.local_addr().unwrap());
        let status = Arc::new(AtomicUsize::new(200));
        let selected = status.clone();
        let writes = Arc::new(AtomicUsize::new(0));
        let counted = writes.clone();
        let generations = Arc::new(Mutex::new(Vec::new()));
        let observed = generations.clone();
        let prefix = prefix.to_owned();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    Some(_)=connections.join_next(),if !connections.is_empty()=>{},
                    accepted=listener.accept(),if connections.len()<4=>{
                        let (socket,_)=accepted.unwrap();let acceptor=acceptor.clone();let status=selected.clone();let writes=counted.clone();let observed=observed.clone();let prefix=prefix.clone();
                        connections.spawn(async move {
                            let Ok(Ok(socket))=tokio::time::timeout(Duration::from_secs(5),acceptor.accept(socket)).await else{return};
                            let service=service_fn(move|request:http::Request<Incoming>|{
                                let status=status.clone();let writes=writes.clone();let observed=observed.clone();let prefix=prefix.clone();
                                async move {
                                    if request.method()==http::Method::PATCH {writes.fetch_add(1,Ordering::SeqCst);}
                                    let generation=request.headers().get(http::header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix(&format!("Bearer {prefix}-"))).and_then(|v|v.parse::<usize>().ok());
                                    let mut code=status.load(Ordering::SeqCst) as u16;
                                    if let Some(generation)=generation {let mut values=observed.lock().unwrap();if values.len()>=64 {code=429;} else {values.push(generation);}}
                                    else {code=401;}
                                    let body=if code==200 {json!({"apiVersion":"v1","kind":"NamespaceList","metadata":{"resourceVersion":"owned"},"items":[{"apiVersion":"v1","kind":"Namespace","metadata":{"name":"simulated-cloud","uid":"owned-namespace"}}]})}
                                        else {json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":if code==401{"Unauthorized"}else{"Forbidden"},"code":code})};
                                    let _=http_body_util::Limited::new(request.into_body(),16*1024).collect().await;
                                    Ok::<_,Infallible>(http::Response::builder().status(code).header(http::header::CONTENT_TYPE,"application/json").body(Full::new(Bytes::from(serde_json::to_vec(&body).unwrap()))).unwrap())
                                }
                            });
                            let _=http1::Builder::new().max_buf_size(64*1024).serve_connection(TokioIo::new(socket),service).await;
                        });
                    }
                }
            }
        });
        Self {
            endpoint,
            ca,
            status,
            writes,
            generations,
            task,
        }
    }
}
fn calls(fixture: &Fixture) -> usize {
    std::fs::read_to_string(fixture.0.join("cloud-count"))
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn simulated_managed_cloud_exec_shapes_use_verified_tls_shared_refresh_and_explicit_recovery()
{
    let shapes = [
        (
            "eks",
            "client.authentication.k8s.io/v1beta1",
            vec![
                "eks",
                "get-token",
                "--cluster-name",
                "owned-fixture",
                "--region",
                "ap-southeast-1",
                "--output",
                "json",
            ],
            "k8s-aws-v1.owned",
        ),
        (
            "aks",
            "client.authentication.k8s.io/v1beta1",
            vec![
                "get-token",
                "--environment",
                "AzurePublicCloud",
                "--server-id",
                "owned-server",
                "--client-id",
                "owned-client",
                "--tenant-id",
                "owned-tenant",
            ],
            "owned-aks-token",
        ),
        (
            "gke",
            "client.authentication.k8s.io/v1beta1",
            vec![],
            "owned-gke-token",
        ),
    ];
    for (provider, protocol, args, prefix) in shapes {
        let fixture = Fixture::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fixture.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut server = TokenApi::new(prefix).await;
        let helper=fixture.file("owned-cloud-helper",&format!(r#"#!/usr/bin/python3
import base64,datetime,hashlib,json,os,sys
from pathlib import Path
state=Path({state:?})
assert sys.argv[1:]=={args:?}
assert os.environ['KITHSCOPE_SIMULATED_PROVIDER']=={provider:?}
info=json.loads(os.environ['KUBERNETES_EXEC_INFO'])
assert info['apiVersion']=={protocol:?} and info['kind']=='ExecCredential'
assert info['spec']['interactive'] is False
cluster=info['spec']['cluster'];assert cluster['server']=={endpoint:?}
ca=base64.b64decode(cluster['certificate-authority-data']);assert b'BEGIN CERTIFICATE' in ca
counter=state/'cloud-count';n=int(counter.read_text())+1 if counter.exists() else 1;counter.write_text(str(n))
with (state/'cloud-audit.jsonl').open('a') as output:output.write(json.dumps(dict(provider={provider:?},protocol=info['apiVersion'],interactive=False,ca_sha256=hashlib.sha256(ca).hexdigest()))+'\n')
expiry=datetime.datetime.now(datetime.timezone.utc)+datetime.timedelta(seconds=1 if n==1 else 300)
print(json.dumps(dict(apiVersion=info['apiVersion'],kind='ExecCredential',status=dict(token={prefix:?}+'-'+str(n),expirationTimestamp=expiry.isoformat()))))
"#,state=fixture.0.to_str().unwrap(),endpoint=server.endpoint));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let config = json!({"apiVersion":"v1","kind":"Config","clusters":[{"name":"owned-cloud","cluster":{"server":server.endpoint,"certificate-authority-data":base64::engine::general_purpose::STANDARD.encode(server.ca.as_bytes())}}],"users":[{"name":"owned-cloud","user":{"exec":{"apiVersion":protocol,"command":helper,"args":args,"interactiveMode":"Never","provideClusterInfo":true,"env":[{"name":"KITHSCOPE_SIMULATED_PROVIDER","value":provider}]}}}],"contexts":[{"name":"chosen","context":{"cluster":"owned-cloud","user":"owned-cloud"}}],"current-context":"unselected"});
        let path = fixture.file("cloud-config", &config.to_string());
        assert_eq!(
            Connection::load(&path, "chosen", 1)
                .await
                .err()
                .unwrap()
                .kind,
            ErrorKind::UnsupportedAuth
        );
        assert!(!fixture.0.join("cloud-count").exists());
        let trust = inspect_auth(std::slice::from_ref(&path), "chosen")
            .await
            .unwrap()
            .unwrap()
            .approve();
        let selected =
            Connection::load_selected(std::slice::from_ref(&path), "chosen", 1, Some(trust))
                .await
                .unwrap();
        let auth = selected.authentication.unwrap();
        let connection = selected.connection;
        let (a, b) = tokio::join!(connection.namespaces(1), connection.namespaces(2));
        assert!(a.error.is_none() && b.error.is_none());
        assert_eq!(calls(&fixture), 1);
        tokio::time::timeout(Duration::from_secs(3), async {
            while auth.state().await != RenewalState::Expired {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let (a, b) = tokio::join!(connection.namespaces(3), connection.namespaces(4));
        assert!(a.error.is_none() && b.error.is_none());
        assert_eq!(calls(&fixture), 2);
        server.status.store(403, Ordering::SeqCst);
        assert_eq!(
            connection.namespaces(5).await.error.unwrap().kind,
            ErrorKind::Forbidden
        );
        assert_eq!(calls(&fixture), 2);
        server.status.store(401, Ordering::SeqCst);
        let request = || {
            http::Request::builder()
                .method("PATCH")
                .uri("/owned-write")
                .body(kube::client::Body::empty())
                .unwrap()
        };
        assert_eq!(
            connection.client.send(request()).await.unwrap().status(),
            401
        );
        assert_eq!(server.writes.load(Ordering::SeqCst), 1);
        assert!(connection.client.send(request()).await.is_err());
        assert_eq!(server.writes.load(Ordering::SeqCst), 1);
        assert_eq!(calls(&fixture), 2);
        server.status.store(200, Ordering::SeqCst);
        auth.renew().await.unwrap();
        assert_eq!(calls(&fixture), 3);
        assert_eq!(
            connection.client.send(request()).await.unwrap().status(),
            200
        );
        assert_eq!(server.writes.load(Ordering::SeqCst), 2);
        let wrong_ca = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])
            .unwrap()
            .cert
            .pem();
        let mut wrong = config.clone();
        wrong["clusters"][0]["cluster"]["certificate-authority-data"] =
            json!(base64::engine::general_purpose::STANDARD.encode(wrong_ca.as_bytes()));
        let wrong_path = fixture.file("wrong-ca-config", &wrong.to_string());
        let trust = inspect_auth(std::slice::from_ref(&wrong_path), "chosen")
            .await
            .unwrap()
            .unwrap()
            .approve();
        let rejected = Connection::load_selected(&[wrong_path], "chosen", 2, Some(trust))
            .await
            .unwrap();
        assert_eq!(
            rejected.connection.namespaces(6).await.error.unwrap().kind,
            ErrorKind::Tls
        );
        let audit = std::fs::read_to_string(fixture.0.join("cloud-audit.jsonl")).unwrap();
        for line in audit.lines() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(row["provider"], provider);
            assert_eq!(row["protocol"], protocol);
            assert_eq!(row["interactive"], false);
        }
        assert!(server.generations.lock().unwrap().contains(&3));
        let before = calls(&fixture);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&helper)
            .unwrap()
            .write_all(b"\n# changed owned helper\n")
            .unwrap();
        assert_eq!(
            auth.renew().await.err().unwrap().kind,
            ErrorKind::UnsupportedAuth
        );
        assert_eq!(calls(&fixture), before);
        let address = server.endpoint.strip_prefix("https://").unwrap().to_owned();
        let private_path = fixture.0.clone();
        drop(connection);
        drop(auth);
        drop(rejected);
        server.task.abort();
        let _ = (&mut server.task).await;
        drop(server);
        tokio::time::timeout(Duration::from_secs(3), async {
            while tokio::net::TcpStream::connect(&address).await.is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owned API listener must close");
        drop(fixture);
        assert!(
            !private_path.exists(),
            "owned helper/config/audit tree must be removed"
        );
        println!(
            "simulated provider={provider}: verified_tls=true proactive_refresh_shared=true explicit401recovery=true forbidden=true changed_helper_refused=true listener_closed=true private_tree_removed=true"
        );
    }
}
