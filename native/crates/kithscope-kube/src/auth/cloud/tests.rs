use super::*;
use Cloud::*;

const SUB: &str = "fb09bfa2-f94a-4667-8493-80398164d5ef";
fn cli(provider: Cloud) -> Profile {
    let (profile, scope, extra) = match provider {
        Doks => ("lab", "", ""),
        Aks => ("", SUB, ""),
        Oke => ("lab", "us-phoenix-1", "ocid1.compartment.oc1..fixture"),
        Tke => ("lab", "ap-singapore", ""),
        Gke => ("lab", "project-lab", ""),
        _ => ("lab", "ap-southeast-1", ""),
    };
    Profile {
        provider,
        profile: profile.into(),
        scope: scope.into(),
        extra: extra.into(),
        method: Method::Cli,
        private: false,
        client_id: String::new(),
    }
}

#[test]
fn real_provider_shapes_and_scoped_commands() {
    for (provider, result, expected, command) in [
        (
            Eks,
            json!({"clusters":["test"]}),
            "test",
            "eks get-token --cluster-name test",
        ),
        (
            Gke,
            json!([{"name":"test","location":"us-central1"}]),
            "test",
            "container clusters describe test --location us-central1",
        ),
        (
            Aks,
            json!({"value":[{"name":"test","location":"eastus","id":format!("/subscriptions/{SUB}/resourceGroups/group/providers/Microsoft.ContainerService/managedClusters/test")}]}),
            "test",
            "--file - --format exec",
        ),
        (
            Tke,
            json!({"Response":{"TotalCount":9,"Clusters":[{"ClusterId":"cls-123","ClusterName":"test"}]}}),
            "cls-123",
            "--ClusterId cls-123 --IsExtranet true",
        ),
        (
            Ack,
            json!([{"name":"test","cluster_id":"c0123","region_id":"ap-southeast-1"},{"name":"another","cluster_id":"c0345","region_id":"cn-hangzhou"}]),
            "c0123",
            "/k8s/c0123/user_config --TemporaryDurationMinutes 60",
        ),
        (
            Oke,
            json!({"data":[{"name":"test","id":"ocid1.cluster.oc1..test"}]}),
            "ocid1.cluster.oc1..test",
            "--file - --token-version 2.0.0",
        ),
        (
            Doks,
            json!({"kubernetes_clusters":[{"name":"test","id":"abc-123","region":{"slug":"sgp1"}}]}),
            "abc-123",
            "kubeconfig show abc-123 --context lab",
        ),
    ] {
        let p = cli(provider);
        p.validate().unwrap();
        let (found, more) = targets(&p, &serde_json::to_vec(&result).unwrap()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(more, provider == Tke);
        assert_eq!(found[0].id, expected);
        let list = p.commands(None);
        assert_eq!(list.len(), 1);
        let commands = p.commands(Some(&found[0]));
        assert!(commands.iter().any(|args| args.join(" ").contains(command)));
        for args in commands.iter().chain(list.iter()) {
            let identity = if provider == Aks { SUB } else { "lab" };
            assert!(args.iter().any(|s| s == identity));
            assert!(!args.iter().any(|s| matches!(
                &**s,
                "--admin" | "update-kubeconfig" | "save" | "--overwrite-existing"
            )));
        }
    }
}

#[test]
fn invalid_or_unbounded_input_cannot_become_a_profile_or_command() {
    for unsafe_input in [
        "--help",
        "-file",
        "../../bad",
        "file://bad",
        "profile\narg",
        "@args",
        "..",
        "",
    ] {
        let mut p = cli(Tke);
        p.profile = unsafe_input.into();
        assert!(p.validate().is_err());
        let t = Target {
            id: unsafe_input.into(),
            name: "safe".into(),
            region: "".into(),
            group: "".into(),
        };
        assert!(t.validate(&cli(Eks)).is_err());
    }
    let malformed = json!({"clusters":["--profile","safe","../other"]});
    let (rows, more) = targets(&cli(Eks), &serde_json::to_vec(&malformed).unwrap()).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(more);
    let huge = json!({"clusters":vec!["test";MAX_TARGETS+1]});
    let (rows, more) = targets(&cli(Eks), &serde_json::to_vec(&huge).unwrap()).unwrap();
    assert_eq!(rows.len(), MAX_TARGETS);
    assert!(more);
    let mut v = serde_json::to_value(cli(Eks)).unwrap();
    v["accessKey"] = json!("private");
    assert!(serde_json::from_value::<Profile>(v).is_err());
}

#[test]
fn browser_requires_own_registrations_and_rejects_unavailable_providers() {
    for provider in [Eks, Aks, Gke, Tke, Ack, Oke, Doks] {
        let mut p = cli(provider);
        p.method = Method::Browser;
        p.profile.clear();
        assert_eq!(p.validate().is_ok(), provider == Doks);
        if provider == Aks {
            p.extra = SUB.into();
            p.client_id = SUB.into();
        }
        if provider == Gke {
            p.client_id = "test.apps.googleusercontent.com".into();
        }
        assert_eq!(p.validate().is_ok(), matches!(provider, Aks | Gke | Doks));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn selected_cli_only_runs_after_review_and_pins_its_bytes() {
    use super::super::tests::Fixture;
    let fixture = Fixture::new();
    let marker = fixture.0.join("run");
    let path = fixture.helper(&format!(
        r#"echo called > '{}'
test "$1" = tke && test "$2" = DescribeClusters && test "$4" = lab || exit 9
echo '{{"TotalCount":1,"Clusters":[{{"ClusterName":"selected","ClusterId":"cls-test"}}]}}'"#,
        marker.display()
    ));
    let tool = cli::Tool::at(path.clone(), Tke).unwrap();
    let plan = Plan {
        profile: cli(Tke),
        target: None,
        expected: None,
        login: Login::Cli(tool),
    };
    assert_eq!(plan.commands().len(), 1);
    assert!(!marker.exists());
    let found = plan.discover(oneshot::channel().0).await.unwrap();
    assert!(marker.exists());
    let plan = found.plan.select(found.targets[0].clone()).unwrap();
    assert!(plan.commands()[0].contains("DescribeClusterKubeconfig"));
    assert!(plan.commands()[0].contains("cls-test"));
    assert!(plan.exact("cls-other").is_err());
    std::fs::write(path, "#!/bin/sh\nexit 7\n").unwrap();
    let error = plan.connect(1, oneshot::channel().0).await.err().unwrap();
    assert_eq!(error.kind, ErrorKind::UnsupportedAuth);
}

#[cfg(unix)]
#[tokio::test]
async fn cli_discovery_to_tls_never_replays_or_persists_credentials() {
    use super::super::tests::{Fixture, cloud_simulation::TokenApi};
    use std::sync::atomic::Ordering;
    let api = TokenApi::new("owned").await;
    let fixture = Fixture::new();
    let endpoint = fixture.0.join("describe");
    let description = |server: &str| {
        json!({"cluster":{"name":"demo","endpoint":server,"certificateAuthority":{"data":STANDARD.encode(&api.ca)}}}).to_string()
    };
    std::fs::write(&endpoint, description(&api.endpoint)).unwrap();
    let script=fixture.helper(&format!(r#"test -z "$KUBECONFIG" || exit 8
case "$2" in
 list-clusters) echo '{{"clusters":["demo"]}}';;
 describe-cluster) cat '{}';;
 get-token) echo '{{"apiVersion":"client.authentication.k8s.io/v1beta1","kind":"ExecCredential","status":{{"token":"owned-1"}}}}';;
 *) exit 9;;
esac"#,endpoint.display()));
    let plan = Plan {
        profile: cli(Eks),
        target: None,
        expected: None,
        login: Login::Cli(cli::Tool::at(script, Eks).unwrap()),
    };
    let discovery = plan.clone().discover(oneshot::channel().0).await.unwrap();
    let connect = discovery.plan.select(discovery.targets[0].clone()).unwrap();
    let (saved, signed) = connect
        .clone()
        .connect(15, oneshot::channel().0)
        .await
        .unwrap();
    let c = signed.connection;
    assert_eq!(c.epoch, 15);
    assert!(c.shell.is_none());
    let record = serde_json::to_string(&saved).unwrap();
    assert!(
        !record.contains("owned-1") && !record.contains("CERTIFICATE") && !record.contains("exec")
    );
    assert_eq!(c.namespaces(0).await.names, ["simulated-cloud"]);
    api.status.store(401, Ordering::SeqCst);
    assert!(c.namespaces(1).await.error.is_some());
    assert!(c.namespaces(2).await.error.is_some());
    assert_eq!(api.generations.lock().unwrap().len(), 2);
    let mut reconnect = connect;
    reconnect.expected = Some(saved);
    std::fs::write(&endpoint, description("https://other.invalid")).unwrap();
    assert_eq!(
        reconnect
            .connect(16, oneshot::channel().0)
            .await
            .err()
            .unwrap()
            .kind,
        ErrorKind::Configuration
    );
}

#[cfg(unix)]
#[tokio::test]
async fn tke_and_ack_use_inline_client_certificates_and_ignore_no_plugin() {
    use super::super::tests::Fixture;
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "synthetic-cam");
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let ca = STANDARD.encode(cert.pem());
    let key = STANDARD.encode(key.serialize_pem());
    let mut data = json!({
        "apiVersion":"v1","kind":"Config",
        "clusters":[{"name":"cluster","cluster":{"certificate-authority-data":ca,"server":"https://example.invalid:6443"}}],
        "contexts":[{"name":"test","context":{"cluster":"cluster","user":"alias"}}],
        "users":[{"name":"alias","user":{"client-certificate-data":ca,"client-key-data":key}}]
    });
    let fixture = Fixture::new();
    let output = fixture.0.join("output");
    let script = fixture.helper(&format!("cat '{}'", output.display()));
    for (provider, id) in [(Tke, "cls-1234"), (Ack, "c0123")] {
        let plan = Plan {
            profile: cli(provider),
            target: None,
            expected: None,
            login: Login::Cli(cli::Tool::at(script.clone(), provider).unwrap()),
        }
        .exact(id)
        .unwrap();
        let payload = if provider == Tke {
            json!({"Kubeconfig":data.to_string()})
        } else {
            json!({"config":data.to_string()})
        };
        std::fs::write(&output, payload.to_string()).unwrap();
        let (saved, auth) = plan.connect(7, oneshot::channel().0).await.unwrap();
        assert_eq!(saved.certificate_name.as_deref(), Some("synthetic-cam"));
        assert!(saved.certificate_expires.is_some());
        assert_eq!(&*auth.connection.endpoint, "example.invalid:6443");
        assert!(!serde_json::to_string(&saved).unwrap().contains(&key));
    }
    for (kind, key, value) in [
        ("user", "exec", json!({"command":"must-not-run"})),
        ("user", "tokenFile", json!("/must-not-read")),
        ("cluster", "proxy-url", json!("http://example.invalid")),
        ("cluster", "insecure-skip-tls-verify", json!(true)),
        ("cluster", "server", json!("http://example.invalid")),
        ("cluster", "server", json!("https://fake@api.test")),
    ] {
        let root = if kind == "user" { "users" } else { "clusters" };
        let before = data[root][0][kind].clone();
        data[root][0][kind][key] = value;
        std::fs::write(&output, json!({"Kubeconfig":data.to_string()}).to_string()).unwrap();
        let plan = Plan {
            profile: cli(Tke),
            target: None,
            expected: None,
            login: Login::Cli(cli::Tool::at(script.clone(), Tke).unwrap()),
        }
        .exact("cls-1234")
        .unwrap();
        assert!(plan.connect(7, oneshot::channel().0).await.is_err());
        data[root][0][kind] = before;
    }
}
