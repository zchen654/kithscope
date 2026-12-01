//! Fresh approved lab only; root runs each ignored test serially. No transport
//! policy or request rewrite: the original accepted production clients are used.
use super::*;
#[path = "non_ui_gitops_tests.rs"]
mod gitops_live_tests;
#[path = "non_ui_prometheus_tests.rs"]
mod prometheus_live_tests;
#[path = "non_ui_session_live_tests.rs"]
mod session_live_tests;
use crate::dynamic::{
    DiscoverySnapshot, ResourceEngine, ResourceQuery, ResourceState, ResourceTarget, ResourceType,
    ValueAccess,
};
use crate::ecosystem::helm::{HelmExecutable, HelmOperation, HelmService};
use crate::operations::{Mutation, MutationOutcome, OperationPreview, RolloutState};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const PRIMARY: &str = "8221c5d1-9a58-48c5-98ad-1c7771b5cbae";
const SECONDARY: &str = "fb49c8be-4639-4540-a769-c5a3f217d9f1";
const OWNER: &str = "kithscope.test/owner";
const LAB: &str = "non-ui-20261107";
const HELM_SHA: &str = "b9fa0498b0eef0a2ff912c98fd6bbaba1b9e2c7a6e42063e406f1e4676272db9";
const IMAGE: &str = "docker.io/library/busybox@sha256:d82c2ab94640ded77cf76514ce6a84870761105058a4a9e51b05a8a79be97a6c";
static HARNESS: OnceLock<Arc<tokio::sync::Mutex<()>>> = OnceLock::new();

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}
fn private_file(path: &Path) -> File {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .expect("fresh private receipt/input required; no automatic recovery")
}
fn save(path: &Path, bytes: &[u8]) {
    let mut file = private_file(path);
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}
async fn harness(role: &str, command: &str, args: Vec<String>) -> Value {
    let serial = HARNESS
        .get_or_init(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
        .lock_owned()
        .await;
    let role = role.to_owned();
    let command = command.to_owned();
    file_work(&FILE_LOADS, move || {
        // Cancellation of the waiter cannot release this lock before the
        // trusted harness child finishes; external Python peer locking stays strict.
        let _serial = serial;
        let result = std::process::Command::new("python3")
            .arg(root().join("native/non-ui-lab/lab.py"))
            .arg(command)
            .args(["--role", &role])
            .args(args)
            .output()
            .map_err(|_| err(ErrorKind::Configuration, "Lab harness failed to start."))?;
        if !result.status.success() || result.stdout.len() > 64 * 1024 {
            return Err(err(
                ErrorKind::Configuration,
                "Lab guard/setup refused; preserve the receipt and inspect before another action.",
            ));
        }
        serde_json::from_slice(&result.stdout).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Lab harness identity was invalid.",
            )
        })
    })
    .await
    .unwrap()
}
fn check_identity(identity: &Value, role: &str, uuid: &str, config: &Path) {
    let context = if role == "primary" {
        "kind-kithscope-nonui-8221c5d1"
    } else {
        "kind-kithscope-nonui-fb49c8be"
    };
    assert_eq!(identity["role"], role);
    assert_eq!(identity["uuid"], uuid);
    assert_eq!(identity["context"], context);
    assert_eq!(identity["kubeconfig"], config.to_str().unwrap());
    let endpoint: http::Uri = identity["endpoint"].as_str().unwrap().parse().unwrap();
    assert_eq!(endpoint.scheme_str(), Some("https"));
    assert_eq!(endpoint.host(), Some("127.0.0.1"));
    assert!(endpoint.port_u16().is_some());
    assert!(matches!(endpoint.path(), "" | "/"));
    assert!(endpoint.query().is_none());
    assert!(!identity["kube_system_uid"].as_str().unwrap().is_empty());
}
#[test]
fn non_ui_lab_identity_rejects_other_lab_config_and_transport() {
    let config = Path::new("/owned/primary.kubeconfig");
    let good = json!({"role":"primary","uuid":PRIMARY,"context":"kind-kithscope-nonui-8221c5d1","kubeconfig":config.to_str().unwrap(),"endpoint":"https://127.0.0.1:6443","kube_system_uid":"original-system-uid"});
    check_identity(&good, "primary", PRIMARY, config);
    for (field, value) in [
        ("role", "secondary"),
        ("uuid", SECONDARY),
        ("context", "kind-kithscope-alpha-0e4fdba0"),
        ("kubeconfig", "/unselected/config"),
        ("endpoint", "https://foreign.invalid:6443"),
        ("endpoint", "http://127.0.0.1:6443"),
        ("endpoint", "https://127.0.0.1:6443/retarget"),
        ("kube_system_uid", ""),
    ] {
        let mut bad = good.clone();
        bad[field] = json!(value);
        assert!(
            std::panic::catch_unwind(|| check_identity(&bad, "primary", PRIMARY, config)).is_err()
        );
    }
}
struct Lab {
    role: &'static str,
    uuid: &'static str,
    namespace: &'static str,
    namespace_uid: String,
    original_namespaces: Vec<ResourceTarget>,
    identity: Value,
    connection: Connection,
    discovery: DiscoverySnapshot,
    receipt: File,
    directory: PathBuf,
}
impl Lab {
    async fn resume_existing(
        role: &'static str,
        namespace: &'static str,
        kind: &'static str,
        name: &'static str,
    ) -> (Self, ResourceTarget) {
        assert_eq!(std::env::var("KITHSCOPE_NON_UI_LAB").as_deref(), Ok(LAB));
        assert!(matches!(role, "primary" | "secondary"));
        let uuid = if role == "primary" {
            PRIMARY
        } else {
            SECONDARY
        };
        assert!(
            matches!(
                (role, namespace, kind, name),
                (
                    "primary" | "secondary",
                    "kithscope-nonui-isolation",
                    "ConfigMap",
                    "same-name"
                ) | (
                    "primary",
                    "kithscope-nonui-workflows",
                    "Deployment",
                    "fixture-deployment"
                )
            ),
            "only the two explicitly authorized observation paths are supported"
        );
        let state = root().join("native/artifacts/non-ui-lab-20261107");
        let original = state.join(format!("journey-{role}-{namespace}/receipt.jsonl"));
        let (_, bytes) = read_regular_bytes(&original, 64 * 1024, false).unwrap();
        let (namespace_uid, resource_uid) =
            original_fixture_uids(&bytes, uuid, namespace, kind, name);
        let config = state.join(format!("{role}.kubeconfig"));
        let identity = harness(role, "identity", vec![]).await;
        check_identity(&identity, role, uuid, &config);
        let connection = Connection::load(&config, identity["context"].as_str().unwrap(), 1)
            .await
            .unwrap();
        let endpoint: http::Uri = identity["endpoint"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            connection.context.as_ref(),
            identity["context"].as_str().unwrap()
        );
        assert_eq!(
            connection.endpoint.as_ref(),
            endpoint.authority().unwrap().as_str()
        );
        let discovery = connection.discover_resources(1).await;
        assert!(discovery.failures.is_empty());
        let directory = state.join(format!("journey-{role}-{namespace}-observation"));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&directory)
            .expect("one explicit fresh observation receipt required; no replay");
        let receipt = private_file(&directory.join("receipt.jsonl"));
        let mut lab = Self {
            role,
            uuid,
            namespace,
            namespace_uid,
            original_namespaces: Vec::new(),
            identity,
            connection,
            discovery,
            receipt,
            directory,
        };
        lab.guard().await;
        let resource = lab.resource(kind);
        let target = lab
            .connection
            .resolve_reference(&resource, Some(namespace), name, Some(&resource_uid), 1)
            .await
            .unwrap();
        let original = lab.get(&target).await;
        assert_eq!(original["metadata"]["labels"][OWNER], uuid);
        assert_eq!(original["metadata"]["labels"]["kithscope.test/lab"], LAB);
        assert_eq!(
            original["metadata"]["labels"]["kithscope.test/journey"],
            namespace
        );
        writeln!(lab.receipt,"{}",json!({"phase":"original-identities-verified","uuid":uuid,"namespace":namespace,"namespace_uid":lab.namespace_uid,"kind":kind,"name":name,"resource_uid":resource_uid})).unwrap();
        lab.receipt.sync_all().unwrap();
        (lab, target)
    }
    async fn start(role: &'static str, namespace: &'static str) -> Self {
        assert_eq!(
            std::env::var("KITHSCOPE_NON_UI_LAB").as_deref(),
            Ok(LAB),
            "explicit new-lab test selection required"
        );
        assert!(matches!(role, "primary" | "secondary"));
        let uuid = if role == "primary" {
            PRIMARY
        } else {
            SECONDARY
        };
        let state = root().join("native/artifacts/non-ui-lab-20261107");
        let config = state.join(format!("{role}.kubeconfig"));
        let identity = harness(role, "identity", vec![]).await;
        check_identity(&identity, role, uuid, &config);
        let connection = Connection::load(&config, identity["context"].as_str().unwrap(), 1)
            .await
            .unwrap();
        assert_eq!(
            connection.context.as_ref(),
            identity["context"].as_str().unwrap()
        );
        let endpoint: http::Uri = identity["endpoint"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            connection.endpoint.as_ref(),
            endpoint.authority().unwrap().as_str()
        );
        let discovery = connection.discover_resources(1).await;
        assert!(discovery.failures.is_empty(), "live discovery incomplete");
        let directory = state.join(format!("journey-{role}-{namespace}"));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&directory)
            .expect("fresh journey directory required; failure identity must not be reused");
        let mut receipt = private_file(&directory.join("receipt.jsonl"));
        writeln!(
            receipt,
            "{}",
            json!({"phase":"reserved","uuid":uuid,"namespace":namespace})
        )
        .unwrap();
        receipt.sync_all().unwrap();
        let api: Api<Namespace> = Api::all(connection.client.clone());
        assert!(
            bounded_request(api.get_opt(namespace))
                .await
                .unwrap()
                .is_none(),
            "namespace must be absent; no adoption"
        );
        let mut lab = Self {
            role,
            uuid,
            namespace,
            namespace_uid: String::new(),
            original_namespaces: Vec::new(),
            identity,
            connection,
            discovery,
            receipt,
            directory,
        };
        let ns=lab.create("Namespace",json!({"apiVersion":"v1","kind":"Namespace","metadata":{"name":namespace,"labels":lab.labels()}})).await;
        lab.namespace_uid = ns["metadata"]["uid"].as_str().unwrap().to_owned();
        lab.record("namespace-created", &ns);
        lab
    }
    fn labels(&self) -> Value {
        json!({OWNER:self.uuid,"kithscope.test/lab":LAB,"kithscope.test/journey":self.namespace})
    }
    fn resource(&self, kind: &str) -> ResourceType {
        self.discovery
            .resources
            .iter()
            .find(|r| r.kind == kind)
            .unwrap()
            .clone()
    }
    fn target(&self, kind: &str, object: &Value) -> ResourceTarget {
        ResourceTarget {
            stamp: self.connection.stamp(1),
            resource: self.resource(kind),
            namespace: object["metadata"]["namespace"].as_str().map(str::to_owned),
            name: object["metadata"]["name"].as_str().unwrap().into(),
            uid: object["metadata"]["uid"].as_str().unwrap().into(),
        }
    }
    fn record(&mut self, phase: &str, object: &Value) {
        writeln!(self.receipt,"{}",json!({"phase":phase,"kind":object["kind"],"name":object["metadata"]["name"],"uid":object["metadata"]["uid"]})).unwrap();
        self.receipt.sync_all().unwrap();
    }
    async fn guard(&self) {
        let current = harness(self.role, "identity", vec![]).await;
        assert_eq!(current, self.identity, "lab identity changed");
        assert!(self.original_namespaces.len() <= 2);
        for namespace in &self.original_namespaces {
            assert_eq!(namespace.resource.kind, "Namespace");
            assert!(namespace.namespace.is_none());
            let current = self.connection.resource_get(namespace).await.unwrap();
            assert_eq!(current["metadata"]["labels"][OWNER], self.uuid);
            assert_eq!(current["metadata"]["labels"]["kithscope.test/lab"], LAB);
        }
        if !self.namespace_uid.is_empty() {
            let api: Api<Namespace> = Api::all(self.connection.client.clone());
            let current = bounded_request(api.get(self.namespace)).await.unwrap();
            assert_eq!(
                current.metadata.uid.as_deref(),
                Some(self.namespace_uid.as_str())
            );
            assert_eq!(
                current
                    .metadata
                    .labels
                    .as_ref()
                    .unwrap()
                    .get(OWNER)
                    .map(String::as_str),
                Some(self.uuid)
            );
        }
    }
    async fn preview(&self, mutation: Mutation) -> OperationPreview {
        self.guard().await;
        self.connection.preview_mutation(mutation, 1).await.unwrap()
    }
    async fn apply(&mut self, preview: &OperationPreview) -> Value {
        self.guard().await;
        match self.connection.apply_mutation(preview).await.unwrap() {
            MutationOutcome::Accepted { object, .. } => {
                self.record("accepted", &object);
                object
            }
            MutationOutcome::Unknown { .. } => {
                panic!("unknown outcome; preserve journal, never replay")
            }
        }
    }
    async fn mutate(&mut self, mutation: Mutation) -> Value {
        let preview = self.preview(mutation).await;
        self.apply(&preview).await
    }
    async fn controller_mutate(&mut self, mutation: Mutation) -> Value {
        let target = match &mutation {
            Mutation::Scale { target, .. }
            | Mutation::Restart { target, .. }
            | Mutation::Rollback { target, .. }
            | Mutation::Suspend { target, .. }
            | Mutation::RunCronJob { target, .. } => target.clone(),
            _ => panic!("only explicitly reviewed controller actions use this test path"),
        };
        // The full lab guard precedes the logical operation. Avoid inserting
        // expensive discovery between production's fresh review and apply.
        self.guard().await;
        let preview = self
            .connection
            .preview_mutation(mutation.clone(), 1)
            .await
            .unwrap();
        let mut result = self.connection.apply_mutation(&preview).await;
        if matches!(&result,Err(error) if error.kind==ErrorKind::Conflict) {
            assert!(
                !preview.request_attempted(),
                "an attempted write must never be replayed by a test"
            );
            writeln!(self.receipt,"{}",json!({"phase":"explicit-controller-rereview","kind":target.resource.kind,"name":target.name,"uid":target.uid,"prior_request_attempted":false})).unwrap();
            self.receipt.sync_all().unwrap();
            self.guard().await;
            let current = self.connection.resource_get(&target).await.unwrap();
            assert_eq!(current["metadata"]["uid"], target.uid);
            // One explicit fresh review is authorized after the factual
            // unattempted conflict; the original preview is never reused.
            let fresh = self.connection.preview_mutation(mutation, 1).await.unwrap();
            result = self.connection.apply_mutation(&fresh).await;
        }
        match result.unwrap() {
            MutationOutcome::Accepted { object, .. } => {
                self.record("accepted", &object);
                object
            }
            MutationOutcome::Unknown { .. } => {
                panic!("unknown controller outcome; preserve journal, never replay")
            }
        }
    }
    async fn create(&mut self, kind: &str, object: Value) -> Value {
        let resource = self.resource(kind);
        let namespace = resource.namespaced.then(|| self.namespace.to_owned());
        self.mutate(Mutation::Create {
            resource,
            namespace,
            object,
        })
        .await
    }
    async fn get(&self, target: &ResourceTarget) -> Value {
        self.connection.resource_get(target).await.unwrap()
    }
    async fn wait(&self, target: &ResourceTarget, condition: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let value = self.get(target).await;
                if condition(&value) {
                    return value;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("bounded remote state condition did not become true")
    }
    async fn setup(&self, path: &Path) {
        self.guard().await;
        harness(
            self.role,
            "guarded-kubectl",
            vec![
                "--".into(),
                "create".into(),
                "-f".into(),
                path.to_string_lossy().into_owned(),
            ],
        )
        .await;
    }
}
fn image() -> String {
    let value =
        std::env::var("KITHSCOPE_NON_UI_IMAGE").expect("explicit pinned fixture image required");
    assert_eq!(
        value, IMAGE,
        "only the approved immutable ARM64 fixture is accepted"
    );
    value
}
fn configmap(lab: &Lab, name: &str, value: &str) -> Value {
    json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":name,"namespace":lab.namespace,"labels":lab.labels()},"data":{"value":value}})
}
fn pod_spec(command: Value) -> Value {
    json!({"restartPolicy":"Never","activeDeadlineSeconds":60,"terminationGracePeriodSeconds":1,"securityContext":{"runAsNonRoot":true,"runAsUser":65534,"runAsGroup":65534},"containers":[{"name":"fixture","image":image(),"imagePullPolicy":"Never","command":command,"resources":{"requests":{"cpu":"5m","memory":"8Mi"},"limits":{"cpu":"100m","memory":"32Mi"}},"securityContext":{"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,"capabilities":{"drop":["ALL"]},"seccompProfile":{"type":"RuntimeDefault"}}}]})
}

#[tokio::test]
#[ignore = "root-only fresh approved lab; production services, no transport augmentation"]
async fn non_ui_workflows_production_paths() {
    let _image = image();
    let mut lab = Lab::start("primary", "kithscope-nonui-workflows").await;
    let cm = lab.resource("ConfigMap");
    let create = lab
        .preview(Mutation::Create {
            resource: cm.clone(),
            namespace: Some(lab.namespace.into()),
            object: configmap(&lab, "fixture-crud", "one"),
        })
        .await;
    assert_eq!(
        lab.connection
            .resolve_reference(&cm, Some(lab.namespace), "fixture-crud", None, 1)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    let first = lab.apply(&create).await;
    let target = lab.target("ConfigMap", &first);
    lab.guard().await;
    assert!(lab.connection.apply_mutation(&create).await.is_err());
    let stale = lab
        .preview(Mutation::MergePatch {
            target: target.clone(),
            patch: json!({"data":{"value":"stale"}}),
        })
        .await;
    lab.mutate(Mutation::MergePatch {
        target: target.clone(),
        patch: json!({"data":{"value":"two"}}),
    })
    .await;
    lab.guard().await;
    assert_eq!(
        lab.connection
            .apply_mutation(&stale)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let mut replacement = lab
        .connection
        .resource_values(&target, ValueAccess::ExplicitValues)
        .await
        .unwrap();
    replacement["data"]["value"] = json!("three");
    lab.mutate(Mutation::Replace {
        target: target.clone(),
        object: replacement,
    })
    .await;
    let delete = lab
        .preview(Mutation::Delete {
            target: target.clone(),
            grace_seconds: None,
            foreground: false,
        })
        .await;
    assert_eq!(
        lab.get(&target).await["metadata"]["uid"],
        target.uid,
        "DELETE preview must retain the real object"
    );
    lab.apply(&delete).await;
    assert_eq!(
        lab.connection.resource_get(&target).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    // Explicit planned replacement, never retry/recovery of an uncertain create.
    let second = lab
        .create("ConfigMap", configmap(&lab, "fixture-crud", "replacement"))
        .await;
    assert_ne!(second["metadata"]["uid"], target.uid);
    assert_eq!(
        lab.connection.resource_get(&target).await.unwrap_err().kind,
        ErrorKind::Replaced
    );

    let mut template = pod_spec(json!(["sleep", "120"]));
    template["restartPolicy"] = json!("Always");
    template
        .as_object_mut()
        .unwrap()
        .remove("activeDeadlineSeconds");
    let deployment=lab.create("Deployment",json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"fixture-deployment","namespace":lab.namespace,"labels":lab.labels()},"spec":{"replicas":1,"revisionHistoryLimit":3,"selector":{"matchLabels":{"kithscope.test/workload":"deployment"}},"template":{"metadata":{"labels":{"kithscope.test/workload":"deployment"}},"spec":template}}})).await;
    let deployment = lab.target("Deployment", &deployment);
    lab.wait(&deployment, |v| {
        crate::operations::rollout_status(v).state == RolloutState::Complete
    })
    .await;
    let original = revision_targets(&lab.connection, &deployment).await;
    assert_eq!(original.len(), 1);
    let mut original_template = lab.get(&original[0]).await["spec"]["template"].clone();
    original_template["metadata"]["labels"]
        .as_object_mut()
        .unwrap()
        .remove("pod-template-hash");
    lab.controller_mutate(Mutation::Scale {
        target: deployment.clone(),
        replicas: 2,
    })
    .await;
    lab.wait(&deployment, |v| {
        crate::operations::rollout_status(v).state == RolloutState::Complete
            && v["status"]["readyReplicas"] == 2
    })
    .await;
    lab.controller_mutate(Mutation::Restart {
        target: deployment.clone(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    })
    .await;
    lab.wait(&deployment, |v| {
        crate::operations::rollout_status(v).state == RolloutState::Complete
    })
    .await;
    assert_ne!(
        lab.get(&deployment).await["spec"]["template"],
        original_template,
        "restart must change the original template before rollback"
    );
    assert!(revision_targets(&lab.connection, &deployment).await.len() >= 2);
    lab.controller_mutate(Mutation::Rollback {
        target: deployment.clone(),
        revision: Box::new(original[0].clone()),
    })
    .await;
    let restored = lab
        .wait(&deployment, |v| {
            crate::operations::rollout_status(v).state == RolloutState::Complete
                && v["spec"]["template"] == original_template
        })
        .await;
    assert_eq!(restored["spec"]["template"], original_template);
    prove_cronjob_completion(&mut lab).await;
}
async fn prove_cronjob_completion(lab: &mut Lab) {
    let cron=lab.create("CronJob",json!({"apiVersion":"batch/v1","kind":"CronJob","metadata":{"name":"fixture-cronjob","namespace":lab.namespace,"labels":lab.labels()},"spec":{"schedule":"0 0 1 1 *","suspend":true,"concurrencyPolicy":"Forbid","successfulJobsHistoryLimit":1,"failedJobsHistoryLimit":1,"jobTemplate":{"metadata":{"labels":lab.labels()},"spec":{"backoffLimit":0,"activeDeadlineSeconds":60,"template":{"metadata":{"labels":lab.labels()},"spec":pod_spec(json!(["sh","-c","printf 'NON_UI_JOB_COMPLETE\\n'"]))}}}}})).await;
    let cron = lab.target("CronJob", &cron);
    for suspended in [false, true] {
        lab.controller_mutate(Mutation::Suspend {
            target: cron.clone(),
            suspended,
        })
        .await;
        assert_eq!(lab.get(&cron).await["spec"]["suspend"], suspended);
    }
    let job = lab
        .controller_mutate(Mutation::RunCronJob {
            target: cron.clone(),
            job_name: "fixture-cronjob-now".into(),
        })
        .await;
    let job = lab.target("Job", &job);
    let completed = lab
        .wait(&job, |v| {
            v["status"]["succeeded"] == 1
                && v["status"]["conditions"]
                    .as_array()
                    .is_some_and(|conditions| {
                        conditions
                            .iter()
                            .any(|c| c["type"] == "Complete" && c["status"] == "True")
                    })
        })
        .await;
    assert!(
        completed["metadata"]["ownerReferences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["uid"] == cron.uid && r["controller"] == true)
    );
    let pods = lab
        .connection
        .resource_list(
            &lab.resource("Pod"),
            Some(lab.namespace),
            &ResourceQuery {
                labels: format!("{OWNER}={}", lab.uuid),
                ..Default::default()
            },
            1,
        )
        .await
        .unwrap();
    let owned: Vec<_> = pods
        .objects
        .iter()
        .filter(|pod| {
            pod["metadata"]["ownerReferences"]
                .as_array()
                .is_some_and(|owners| {
                    owners
                        .iter()
                        .any(|owner| owner["uid"] == job.uid && owner["controller"] == true)
                })
        })
        .collect();
    assert_eq!(owned.len(), 1, "run-now must own exactly one bounded Pod");
    assert_eq!(owned[0]["status"]["phase"], "Succeeded");
    assert!(
        owned[0]["status"]["containerStatuses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|container| container["name"] == "fixture"
                && container["state"]["terminated"]["exitCode"] == 0)
    );
    let pod = lab.target("Pod", owned[0]);
    lab.record("successful-cronjob-pod", owned[0]);
    let mut logs = lab.connection.logs(
        Target {
            stamp: pod.stamp,
            kind: Kind::Pods,
            namespace: lab.namespace.into(),
            name: pod.name,
            uid: pod.uid,
        },
        "fixture".into(),
        false,
    );
    let mut marker = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = logs.receiver.recv().await {
            match event {
                LogMessage::Line { text, truncated } => {
                    assert!(!truncated);
                    marker |= text.contains("NON_UI_JOB_COMPLETE");
                }
                LogMessage::Error(error) => panic!("owned Job logs failed: {:?}", error.kind),
                LogMessage::End => break,
                LogMessage::Connected | LogMessage::Finished | LogMessage::Exited => {}
                LogMessage::HistoryLimit => {
                    panic!("Live logs must not have a finite history limit")
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(
        marker,
        "actual completed Job Pod logs must contain the generated marker"
    );
    lab.record("workflows-complete", &completed);
}

#[tokio::test]
#[ignore = "root-only fresh approved lab; one narrow CRD and251tiny custom resources"]
async fn non_ui_dynamic_crd_pagination_watch() {
    let mut lab = Lab::start("primary", "kithscope-nonui-dynamic").await;
    let crds = lab.resource("CustomResourceDefinition");
    assert_eq!(
        lab.connection
            .resolve_reference(&crds, None, "widgets.nonui.kithscope.test", None, 1)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    let path = lab.directory.join("crd.json");
    save(&path,&serde_json::to_vec(&json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","metadata":{"name":"widgets.nonui.kithscope.test","labels":lab.labels()},"spec":{"group":"nonui.kithscope.test","scope":"Namespaced","names":{"plural":"widgets","singular":"widget","kind":"Widget"},"versions":[{"name":"v1","served":true,"storage":true,"schema":{"openAPIV3Schema":{"type":"object","properties":{"spec":{"type":"object","x-kubernetes-preserve-unknown-fields":true}}}}}]}})).unwrap());
    lab.setup(&path).await;
    let crd = lab
        .connection
        .resolve_reference(&crds, None, "widgets.nonui.kithscope.test", None, 1)
        .await
        .unwrap();
    let established = lab
        .wait(&crd, |v| {
            v["status"]["conditions"].as_array().is_some_and(|c| {
                c.iter()
                    .any(|c| c["type"] == "Established" && c["status"] == "True")
            })
        })
        .await;
    lab.record("crd-established", &established);
    lab.discovery = lab.connection.discover_resources(1).await;
    assert!(lab.discovery.failures.is_empty());
    let widget = lab.resource("Widget");
    assert_eq!(widget.group, "nonui.kithscope.test");
    assert_eq!(PAGE_SIZE, 250);
    let items:Vec<_>=(0..=PAGE_SIZE).map(|i|json!({"apiVersion":"nonui.kithscope.test/v1","kind":"Widget","metadata":{"name":format!("widget-{i:03}"),"namespace":lab.namespace,"labels":lab.labels()},"spec":{"value":i}})).collect();
    let path = lab.directory.join("widgets.json");
    save(
        &path,
        &serde_json::to_vec(&json!({"apiVersion":"v1","kind":"List","items":items})).unwrap(),
    );
    lab.setup(&path).await;
    let query = ResourceQuery {
        labels: format!("{OWNER}={}", lab.uuid),
        ..Default::default()
    };
    let list = lab
        .connection
        .resource_list(&widget, Some(lab.namespace), &query, 1)
        .await
        .unwrap();
    assert_eq!(list.objects.len(), PAGE_SIZE as usize + 1);
    assert!(!list.resource_version.is_empty());
    let parent = lab.target("Widget", &list.objects[0]);
    let child = lab.target("Widget", &list.objects[1]);
    let engine = ResourceEngine::new(lab.connection.clone());
    let mut subscription = engine
        .subscribe(widget, vec![lab.namespace.into()], query, 1)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let v = subscription.receiver.borrow_and_update().clone();
            if matches!(v.state, ResourceState::Ready) && v.objects.len() == PAGE_SIZE as usize + 1
            {
                break;
            }
            subscription.receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    lab.mutate(Mutation::MergePatch{target:child.clone(),patch:json!({"metadata":{"ownerReferences":[{"apiVersion":"nonui.kithscope.test/v1","kind":"Widget","name":parent.name,"uid":parent.uid,"controller":true}]},"spec":{"value":"watched-change"}})}).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let v = subscription.receiver.borrow_and_update().clone();
            if v.objects.iter().any(|v| {
                v["metadata"]["uid"] == child.uid && v["spec"]["value"] == "watched-change"
            }) {
                break;
            }
            subscription.receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let detail = lab.get(&child).await;
    assert_eq!(detail["spec"]["value"], "watched-change");
    let refs = lab
        .connection
        .resource_relationships(&child, &lab.discovery)
        .await
        .unwrap();
    assert!(!refs.incomplete);
    assert!(
        refs.references
            .iter()
            .any(|r| r.target.as_ref().is_some_and(|t| t.uid == parent.uid))
    );
    lab.record("dynamic-complete", &detail);
}

#[tokio::test]
#[ignore = "root-only fresh approved lab; selected Helm actual production lifecycle, no stronger test transport"]
async fn non_ui_selected_helm_production_lifecycle() {
    let mut lab = Lab::start("primary", "kithscope-nonui-helm").await;
    let executable = root().join(".tools/helm-backend-v3.22.1/helm");
    let trusted = HelmExecutable::trust(executable.clone(), HELM_SHA.into())
        .await
        .unwrap();
    let chart = lab.directory.join("chart");
    std::fs::create_dir(&chart).unwrap();
    std::fs::create_dir(chart.join("templates")).unwrap();
    save(
        &chart.join("Chart.yaml"),
        b"apiVersion: v2\nname: nonui-fixture\nversion: 1.0.0\n",
    );
    save(&chart.join("templates/configmap.yaml"),format!("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: helm-fixture\n  labels:\n    kithscope.test/owner: {}\n    kithscope.test/lab: {}\ndata:\n  value: '{{{{ .Values.value }}}}'\n",lab.uuid,LAB).as_bytes());
    lab.guard().await;
    let mut command = tokio::process::Command::new(executable);
    command
        .env_clear()
        .env("HOME", &lab.directory)
        .args(["package"])
        .arg(&chart)
        .arg("--destination")
        .arg(&lab.directory)
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(30), command.output())
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stdout.len() < 64 * 1024 && output.stderr.len() < 64 * 1024);
    let service = HelmService::new(lab.connection.clone(), trusted)
        .await
        .unwrap();
    let artifact = service
        .import_chart(lab.directory.join("nonui-fixture-1.0.0.tgz"))
        .await
        .unwrap();
    for (operation, expected) in [
        (
            HelmOperation::Install {
                chart: artifact.clone(),
                values: "value: one\n".into(),
            },
            "one",
        ),
        (
            HelmOperation::Upgrade {
                chart: artifact,
                values: "value: two\n".into(),
            },
            "two",
        ),
        (HelmOperation::Rollback { revision: 1 }, "one"),
    ] {
        lab.guard().await;
        let preview = service
            .prepare(lab.namespace, "nonui-fixture", operation)
            .await
            .unwrap();
        assert!(!preview.review.is_empty());
        lab.guard().await;
        preview.apply().await.unwrap();
        let target = lab
            .connection
            .resolve_reference(
                &lab.resource("ConfigMap"),
                Some(lab.namespace),
                "helm-fixture",
                None,
                1,
            )
            .await
            .unwrap();
        assert_eq!(
            lab.connection
                .resource_values(&target, ValueAccess::ExplicitValues)
                .await
                .unwrap()["data"]["value"],
            expected
        );
        assert_eq!(
            service
                .list(Some(lab.namespace))
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(
            service
                .details(lab.namespace, "nonui-fixture")
                .await
                .unwrap()
                .is_object()
        );
        assert!(
            !service
                .manifests(lab.namespace, "nonui-fixture", None)
                .await
                .unwrap()
                .is_empty()
        );
        let observed = lab.get(&target).await;
        lab.record("helm-revision-observed", &observed);
    }
    assert_eq!(
        service
            .history(lab.namespace, "nonui-fixture")
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let values: Value = serde_saphyr::from_str(
        &service
            .values(lab.namespace, "nonui-fixture", None)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(values["value"], "one");
    lab.guard().await;
    let preview = service
        .prepare(
            lab.namespace,
            "nonui-fixture",
            HelmOperation::Uninstall {
                keep_history: false,
            },
        )
        .await
        .unwrap();
    lab.guard().await;
    preview.apply().await.unwrap();
    assert!(
        service
            .list(Some(lab.namespace))
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        lab.connection
            .resolve_reference(
                &lab.resource("ConfigMap"),
                Some(lab.namespace),
                "helm-fixture",
                None,
                1
            )
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

#[tokio::test]
#[ignore = "root-only both new approved labs; actual independent transport/auth/watch/value isolation"]
async fn non_ui_two_cluster_isolation() {
    let mut left = Lab::start("primary", "kithscope-nonui-isolation").await;
    let mut right = Lab::start("secondary", "kithscope-nonui-isolation").await;
    let a = left
        .create("ConfigMap", configmap(&left, "same-name", "primary"))
        .await;
    let a = left.target("ConfigMap", &a);
    let b = right
        .create("ConfigMap", configmap(&right, "same-name", "secondary"))
        .await;
    let b = right.target("ConfigMap", &b);
    prove_two_cluster_isolation(&mut left, &mut right, a, b).await;
}
async fn prove_two_cluster_isolation(
    left: &mut Lab,
    right: &mut Lab,
    a: ResourceTarget,
    b: ResourceTarget,
) {
    assert_ne!(a.uid, b.uid);
    assert_ne!(a.stamp.connection, b.stamp.connection);
    let (left_values, right_values) = tokio::join!(
        left.connection
            .resource_values(&a, ValueAccess::ExplicitValues),
        right
            .connection
            .resource_values(&b, ValueAccess::ExplicitValues)
    );
    assert_ne!(
        left_values.unwrap()["data"]["value"],
        right_values.unwrap()["data"]["value"]
    );
    let retained = left.connection.clone();
    assert_eq!(
        retained.resource_get(&a).await.unwrap()["metadata"]["uid"],
        a.uid
    );
    left.guard().await;
    let source = left.identity["kubeconfig"].as_str().unwrap();
    let mut config: Value =
        serde_saphyr::from_str(&std::fs::read_to_string(source).unwrap()).unwrap();
    let user = config["users"][0]["user"].as_object_mut().unwrap();
    user.clear();
    user.insert(
        "token".into(),
        json!("kithscope-owned-deliberately-invalid-token"),
    );
    let bad_path = left.directory.join("invalid-token.kubeconfig");
    save(
        &bad_path,
        serde_saphyr::to_string(&config).unwrap().as_bytes(),
    );
    let bad = Connection::load(&bad_path, left.connection.context.as_ref(), 2)
        .await
        .unwrap();
    assert_eq!(bad.endpoint, left.connection.endpoint);
    assert_eq!(
        bad.resource_list(
            &left.resource("ConfigMap"),
            Some(left.namespace),
            &ResourceQuery::default(),
            1
        )
        .await
        .unwrap_err()
        .kind,
        ErrorKind::Authentication,
        "must observe actual rejected credentials, not infer denial"
    );
    // Each connection watches through its own engine; the rejected one cannot
    // stall or alter the other.
    let mut failed = ResourceEngine::new(bad)
        .subscribe(
            left.resource("ConfigMap"),
            vec![left.namespace.into()],
            Default::default(),
            7,
        )
        .unwrap();
    let mut peer = ResourceEngine::new(right.connection.clone())
        .subscribe(
            right.resource("ConfigMap"),
            vec![right.namespace.into()],
            Default::default(),
            7,
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let v = failed.receiver.borrow_and_update().clone();
            if matches!(v.state, ResourceState::Failed(ref e) if e.kind == ErrorKind::Authentication)
            {
                break;
            }
            failed.receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if matches!(
                peer.receiver.borrow_and_update().state,
                ResourceState::Ready
            ) {
                break;
            }
            peer.receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let before = right.get(&b).await;
    let before_version = before["metadata"]["resourceVersion"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        before["metadata"]["labels"]["kithscope.test/progress"].is_null(),
        "this source authorizes one new observed transition, never replay"
    );
    right.mutate(Mutation::MergePatch{target:b.clone(),patch:json!({"metadata":{"labels":{"kithscope.test/progress":"after-primary-auth-failure"}}})}).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let v = peer.receiver.borrow_and_update().clone();
            if v.objects.iter().any(|v| {
                v["metadata"]["uid"] == b.uid
                    && v["metadata"]["resourceVersion"] != before_version
                    && v["metadata"]["labels"]["kithscope.test/progress"]
                        == "after-primary-auth-failure"
            }) {
                break;
            }
            peer.receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        failed.receiver.borrow().state,
        ResourceState::Failed(_)
    ));
    assert_eq!(right.get(&b).await["metadata"]["uid"], b.uid);
    let observed = left.get(&a).await;
    left.record("retained-original-after-peer-failure", &observed);
    let observed = right.get(&b).await;
    right.record("independent-progress-complete", &observed);
}

/// The workload's UID-owned revision objects, newest first.
async fn revision_targets(
    connection: &Connection,
    workload: &ResourceTarget,
) -> Vec<ResourceTarget> {
    connection
        .rollout_revisions(workload)
        .await
        .unwrap()
        .into_iter()
        .map(|revision| revision.target)
        .collect()
}

fn original_fixture_uids(
    bytes: &[u8],
    uuid: &str,
    namespace: &str,
    kind: &str,
    name: &str,
) -> (String, String) {
    let records: Vec<Value> = std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(!records.is_empty() && records.len() < 32);
    assert_eq!(
        records[0],
        json!({"phase":"reserved","uuid":uuid,"namespace":namespace})
    );
    assert!(
        !records
            .iter()
            .any(|r| r["phase"] == "independent-progress-complete"
                || r["phase"] == "workflows-complete"),
        "completed journey must not be resumed"
    );
    let unique = |kind: &str, name: &str| {
        let values: BTreeSet<_> = records
            .iter()
            .filter(|r| r["kind"] == kind && r["name"] == name)
            .map(|r| {
                r["uid"]
                    .as_str()
                    .filter(|u| !u.is_empty())
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            values.len(),
            1,
            "original journal must retain exactly one UID; never adopt a replacement"
        );
        values.into_iter().next().unwrap()
    };
    (unique("Namespace", namespace), unique(kind, name))
}
#[test]
fn isolation_progress_uses_retained_projection_and_rejects_journal_replacement() {
    let object = crate::dynamic::redact(
        json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"labels":{"kithscope.test/progress":"after-primary-auth-failure"},"annotations":{"kithscope.test/progress":"hidden"}},"data":{"value":"private"}}),
    );
    assert_eq!(
        object["metadata"]["labels"]["kithscope.test/progress"],
        "after-primary-auth-failure"
    );
    assert!(object["metadata"]["annotations"].is_null());
    assert!(object["data"].is_null());
    let records = format!(
        "{}\n{}\n{}\n",
        json!({"phase":"reserved","uuid":PRIMARY,"namespace":"kithscope-nonui-isolation"}),
        json!({"kind":"Namespace","name":"kithscope-nonui-isolation","uid":"ns-original"}),
        json!({"kind":"ConfigMap","name":"same-name","uid":"cm-original"})
    );
    assert_eq!(
        original_fixture_uids(
            records.as_bytes(),
            PRIMARY,
            "kithscope-nonui-isolation",
            "ConfigMap",
            "same-name"
        ),
        ("ns-original".into(), "cm-original".into())
    );
    let replaced = records
        + &format!(
            "{}\n",
            json!({"kind":"ConfigMap","name":"same-name","uid":"replacement"})
        );
    assert!(
        std::panic::catch_unwind(|| original_fixture_uids(
            replaced.as_bytes(),
            PRIMARY,
            "kithscope-nonui-isolation",
            "ConfigMap",
            "same-name"
        ))
        .is_err()
    );
}
#[tokio::test]
#[ignore = "root-only explicit isolation observation using original journal UIDs; no creation/replay/adoption"]
async fn non_ui_two_cluster_isolation_original_uid_observation() {
    let (mut left, a) = Lab::resume_existing(
        "primary",
        "kithscope-nonui-isolation",
        "ConfigMap",
        "same-name",
    )
    .await;
    let (mut right, b) = Lab::resume_existing(
        "secondary",
        "kithscope-nonui-isolation",
        "ConfigMap",
        "same-name",
    )
    .await;
    prove_two_cluster_isolation(&mut left, &mut right, a, b).await;
}

#[tokio::test]
#[ignore = "root-only explicit original Deployment re-review after unattempted conflict; no workload recreation"]
async fn non_ui_workflows_original_uid_rereview() {
    let _image = image();
    let (mut lab, deployment) = Lab::resume_existing(
        "primary",
        "kithscope-nonui-workflows",
        "Deployment",
        "fixture-deployment",
    )
    .await;
    let current = lab.get(&deployment).await;
    assert_eq!(current["spec"]["replicas"], 2);
    assert!(
        current["spec"]["template"]["metadata"]["annotations"]["kubectl.kubernetes.io/restartedAt"]
            .is_string(),
        "the accepted original restart must remain observable"
    );
    for (kind, name) in [
        ("CronJob", "fixture-cronjob"),
        ("Job", "fixture-cronjob-now"),
    ] {
        assert_eq!(
            lab.connection
                .resolve_reference(&lab.resource(kind), Some(lab.namespace), name, None, 1)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::NotFound,
            "resume creates only previously uncreated CronJob/Job fixtures"
        );
    }
    let history = revision_targets(&lab.connection, &deployment).await;
    let mut originals = Vec::new();
    for revision in history {
        let object = lab.get(&revision).await;
        if object["metadata"]["annotations"]["deployment.kubernetes.io/revision"] == "1" {
            assert!(
                object["metadata"]["ownerReferences"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|o| o["uid"] == deployment.uid && o["controller"] == true)
            );
            originals.push((revision, object));
        }
    }
    assert_eq!(
        originals.len(),
        1,
        "one current revision1 owned by the journal's original Deployment is required"
    );
    let (revision, object) = originals.pop().unwrap();
    let mut original_template = object["spec"]["template"].clone();
    original_template["metadata"]["labels"]
        .as_object_mut()
        .unwrap()
        .remove("pod-template-hash");
    assert!(
        original_template["metadata"]["annotations"]["kubectl.kubernetes.io/restartedAt"].is_null()
    );
    lab.record("original-owned-revision-observed", &object);
    lab.controller_mutate(Mutation::Rollback {
        target: deployment.clone(),
        revision: Box::new(revision),
    })
    .await;
    let restored = lab
        .wait(&deployment, |v| {
            crate::operations::rollout_status(v).state == RolloutState::Complete
                && v["spec"]["template"] == original_template
        })
        .await;
    lab.record("original-template-restored", &restored);
    prove_cronjob_completion(&mut lab).await;
}

async fn terminal_image_case(
    lab: &mut Lab,
    pod: &ResourceTarget,
    name: &str,
    resize: bool,
) -> bool {
    use crate::sessions::{
        PodSessionTarget, TerminalEvent, TerminalInput, TerminalMode, TerminalRequest,
    };
    let mut command = String::from(
        "printf 'NON_UI_READ_READY\\n'\nread line\nprintf 'NON_UI_READ_DONE=%s\\n' \"$line\"\n",
    );
    if resize {
        command = String::from(
            "initial=$(stty size) || exit 41\nprintf 'NON_UI_STTY_INITIAL=%s\\n' \"$initial\"\n",
        ) + &command
            + r#"i=0
while [ "$i" -lt 50 ]; do
  size=$(stty size) || exit 43
  if [ "$size" = '37 101' ]; then printf 'NON_UI_STTY_CONFIRMED_37x101\n'; exit 0; fi
  sleep 0.1
  i=$((i + 1))
done
exit 44"#;
    }
    lab.guard().await;
    let mut terminal = lab.connection.terminal(TerminalRequest {
        target: PodSessionTarget {
            target: Target {
                stamp: pod.stamp.clone(),
                kind: Kind::Pods,
                namespace: lab.namespace.into(),
                name: pod.name.clone(),
                uid: pod.uid.clone(),
            },
            container: "fixture".into(),
        },
        mode: TerminalMode::Exec(vec!["sh".into(), "-c".into(), command]),
        tty: true,
        stdin: true,
    });
    let mut output = Vec::new();
    let mut connected = false;
    let mut sent = false;
    let mut exit_seen = false;
    let mut success = false;
    let mut code = None;
    let mut ended = false;
    let mut error = None;
    let timed_out = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = terminal.events.recv().await {
            match event {
                TerminalEvent::Connected => connected = true,
                TerminalEvent::Stdout(bytes) | TerminalEvent::Stderr(bytes) => {
                    assert!(
                        output.len() + bytes.len() <= 32 * 1024,
                        "owned terminal output exceeded its bound"
                    );
                    output.extend(bytes);
                    let text = String::from_utf8_lossy(&output);
                    if !sent && text.contains("NON_UI_READ_READY") {
                        if resize {
                            let initial = text
                                .lines()
                                .find_map(|l| l.strip_prefix("NON_UI_STTY_INITIAL="))
                                .expect("actual initial remote dimensions required");
                            assert_ne!(initial.trim(), "37 101");
                            if let Err(failure) = terminal
                                .send(TerminalInput::Resize {
                                    width: 101,
                                    height: 37,
                                })
                                .await
                            {
                                error = Some(failure.kind);
                                break;
                            }
                        }
                        if let Err(failure) = terminal
                            .send(TerminalInput::Bytes(b"nonui-terminal-probe\n".to_vec()))
                            .await
                        {
                            error = Some(failure.kind);
                            break;
                        }
                        sent = true;
                    }
                }
                TerminalEvent::Exit {
                    success: ok,
                    code: value,
                } => {
                    exit_seen = true;
                    success = ok;
                    code = value;
                }
                TerminalEvent::End => ended = true,
                TerminalEvent::Error(failure) => error = Some(failure.kind),
            }
        }
    })
    .await
    .is_err();
    drop(terminal);
    tokio::time::timeout(Duration::from_secs(5), async {
        while lab.connection.log_streams.available_permits() != 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("terminal session permits must return");
    let text = String::from_utf8_lossy(&output);
    let marker = text.contains("NON_UI_READ_DONE=nonui-terminal-probe");
    let resized = text.contains("NON_UI_STTY_CONFIRMED_37x101");
    let evidence = json!({"phase":"terminal-image-observation","case":name,"pod_uid":pod.uid,"connected":connected,"input_sent":sent,"stdout_bytes":output.len(),"marker":marker,"resize_observed":resized,"exit_seen":exit_seen,"success":success,"code":code,"end":ended,"error_kind":error.as_ref().map(|e|format!("{e:?}")),"timed_out":timed_out,"session_permits":lab.connection.log_streams.available_permits()});
    println!("{evidence}");
    writeln!(lab.receipt, "{evidence}").unwrap();
    lab.receipt.sync_all().unwrap();
    assert!(
        connected && sent && exit_seen && ended && error.is_none() && !timed_out,
        "each image must provide factual terminal connection, input and exit evidence"
    );
    success && marker && (!resize || resized)
}

#[tokio::test]
#[ignore = "root-only fresh approved lab; pinned old/modern image comparison and observed remote resize"]
async fn non_ui_terminal_image_comparison() {
    let _image = image();
    let mut lab = Lab::start("primary", "kithscope-nonui-terminal").await;
    let old_image = "registry.k8s.io/e2e-test-images/busybox@sha256:622efc76fcd6b24106375b23b87466d878329515cc622905e124cd62f5e53e29";
    let mut targets = Vec::new();
    for (name, image) in [("fixture-old", old_image), ("fixture-modern", IMAGE)] {
        let mut spec = pod_spec(json!(["sleep", "600"]));
        spec["containers"][0]["image"] = json!(image);
        spec["activeDeadlineSeconds"] = json!(600);
        let pod=lab.create("Pod",json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":name,"namespace":lab.namespace,"labels":lab.labels()},"spec":spec})).await;
        let pod = lab.target("Pod", &pod);
        lab.wait(&pod, |v| {
            v["status"]["phase"] == "Running"
                && v["status"]["containerStatuses"]
                    .as_array()
                    .is_some_and(|c| {
                        c.iter()
                            .any(|c| c["name"] == "fixture" && c["ready"] == true)
                    })
        })
        .await;
        targets.push(pod);
    }
    // The old result is recorded, not assumed to be139 or attributed to a cause.
    let _old_success = terminal_image_case(&mut lab, &targets[0], "old-tty-read", false).await;
    assert!(
        terminal_image_case(&mut lab, &targets[1], "modern-tty-read", false).await,
        "the approved modern image must process stdin and report successful exit"
    );
    assert!(
        terminal_image_case(&mut lab, &targets[1], "modern-tty-read-resize", true).await,
        "the remote process must observe101x37, process stdin and exit successfully"
    );
    // Leave both original Pod UIDs for root's independent kubectl PTY control.
}

#[tokio::test]
#[ignore = "root-only installed recorded metrics-server provider; real Available/Missing/Denied and labeled projection negatives"]
async fn non_ui_current_metrics_provider() {
    use crate::metrics::{MetricState, metric_matches_resource, workload_metrics};
    use k8s_openapi::api::core::v1::Node;
    use sha2::Digest;
    let mut lab = Lab::start("primary", "kithscope-nonui-metrics").await;
    let state = root().join("native/artifacts/non-ui-lab-20261107");
    let (_, bytes) = read_regular_bytes(
        &state.join("provider-01-metrics-server.json"),
        64 * 1024,
        false,
    )
    .unwrap();
    let ledger: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(ledger["stage"], "01-metrics-server");
    assert_eq!(ledger["status"], "installed");
    let manifest =
        std::fs::read(root().join("native/non-ui-lab/providers/rendered/01-metrics-server.yaml"))
            .unwrap();
    assert_eq!(
        ledger["manifest_sha256"],
        format!("{:x}", sha2::Sha256::digest(manifest))
    );
    let objects = ledger["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 9);
    let mut deployment = None;
    for object in objects {
        let resource = lab
            .discovery
            .resources
            .iter()
            .find(|r| r.kind == object["kind"] && r.api_version() == object["apiVersion"])
            .unwrap();
        let target = lab
            .connection
            .resolve_reference(
                resource,
                object["namespace"].as_str(),
                object["name"].as_str().unwrap(),
                Some(object["uid"].as_str().unwrap()),
                1,
            )
            .await
            .unwrap();
        let current = lab.connection.resource_get(&target).await.unwrap();
        assert_eq!(current["metadata"]["labels"][OWNER], PRIMARY);
        assert_eq!(current["metadata"]["labels"]["kithscope.test/lab"], LAB);
        if object["kind"] == "Deployment" {
            assert_eq!(target.name, "metrics-server");
            assert_eq!(target.namespace.as_deref(), Some("kube-system"));
            deployment = Some(target);
        }
        lab.record("provider-original-uid-verified", &current);
    }
    let system: Api<Namespace> = Api::all(lab.connection.client.clone());
    assert_eq!(
        bounded_request(system.get("kube-system"))
            .await
            .unwrap()
            .metadata
            .uid
            .as_deref(),
        lab.identity["kube_system_uid"].as_str()
    );
    let deployment = deployment.unwrap();
    let original = Target {
        stamp: deployment.stamp.clone(),
        kind: Kind::Deployments,
        namespace: "kube-system".into(),
        name: deployment.name.clone(),
        uid: deployment.uid.clone(),
    };
    let related = lab.connection.related_pods(&original).await.unwrap();
    assert!(!related.limited);
    let pod = related
        .items
        .into_iter()
        .find(|pod| {
            pod.status.as_ref().is_some_and(|s| {
                s.phase.as_deref() == Some("Running")
                    && s.conditions
                        .as_ref()
                        .is_some_and(|c| c.iter().any(|c| c.type_ == "Ready" && c.status == "True"))
            })
        })
        .expect("an original Deployment-owned Ready provider Pod is required");
    let nodes: Api<Node> = Api::all(lab.connection.client.clone());
    let nodes = bounded_request(nodes.list(&ListParams::default().limit(3)))
        .await
        .unwrap();
    assert_eq!(nodes.items.len(), 2);
    assert!(
        nodes
            .metadata
            .continue_
            .as_deref()
            .is_none_or(str::is_empty)
    );
    for node in &nodes.items {
        assert_eq!(
            node.metadata.uid.as_deref(),
            lab.identity["node_uids"][node.name_any()].as_str()
        );
    }
    let (node_metrics, pod_metrics) = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let node_metrics = lab.connection.metrics(true, None, 1, 120).await;
            let pod_metrics = lab
                .connection
                .metrics(false, Some("kube-system"), 1, 120)
                .await;
            let nodes_match = nodes.items.iter().all(|node| {
                node_metrics.resources.iter().any(|m| {
                    m.name == node.name_any()
                        && m.state == MetricState::Available
                        && metric_matches_resource(m, &node.metadata)
                })
            });
            let pod_matches = pod_metrics.resources.iter().any(|m| {
                m.name == pod.name_any()
                    && m.namespace.as_deref() == Some("kube-system")
                    && m.state == MetricState::Available
                    && metric_matches_resource(m, &pod.metadata)
            });
            if node_metrics.state == MetricState::Available
                && pod_metrics.state == MetricState::Available
                && nodes_match
                && pod_matches
            {
                break (node_metrics, pod_metrics);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("original-incarnation current metrics did not become available");
    let finite = |m: &crate::metrics::ResourceMetric| {
        assert_eq!(m.state, MetricState::Available);
        assert!(m.usage.cpu_cores.is_some_and(|v| v.is_finite() && v >= 0.));
        assert!(
            m.usage
                .memory_bytes
                .is_some_and(|v| v.is_finite() && v >= 0.)
        );
        assert!(
            m.timestamp
                .as_deref()
                .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_ok())
        );
        assert!(
            m.window
                .as_deref()
                .and_then(|v| v.strip_suffix('s'))
                .and_then(|v| v.parse::<f64>().ok())
                .is_some_and(|v| v.is_finite() && v > 0. && v <= 120.)
        );
    };
    for sample in &node_metrics.resources {
        finite(sample);
    }
    let sample = pod_metrics
        .resources
        .iter()
        .find(|m| m.name == pod.name_any())
        .unwrap();
    finite(sample);
    let usage = lab.connection.workload_usage(&deployment, 1).await.unwrap();
    assert_eq!(usage.metric_state, MetricState::Available);
    assert!(usage.aggregate.complete && usage.aggregate.observed_pods >= 1);
    let account=lab.create("ServiceAccount",json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"metrics-denied","namespace":lab.namespace,"labels":lab.labels()},"automountServiceAccountToken":false})).await;
    assert!(!account["metadata"]["uid"].as_str().unwrap().is_empty());
    lab.guard().await;
    let mut config: Value = serde_saphyr::from_str(
        &std::fs::read_to_string(lab.identity["kubeconfig"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    config["users"][0]["user"]["as"] = json!(format!(
        "system:serviceaccount:{}:metrics-denied",
        lab.namespace
    ));
    let path = lab.directory.join("metrics-denied.kubeconfig");
    save(&path, serde_saphyr::to_string(&config).unwrap().as_bytes());
    let denied = Connection::load(path, lab.connection.context.as_ref(), 2)
        .await
        .unwrap();
    assert_eq!(denied.endpoint, lab.connection.endpoint);
    for nodes in [false, true] {
        let snapshot = denied
            .metrics(
                nodes,
                if nodes { None } else { Some("kube-system") },
                1,
                120,
            )
            .await;
        assert_eq!(snapshot.state, MetricState::Denied);
        assert!(snapshot.resources.is_empty());
        assert_eq!(snapshot.error.unwrap().kind, ErrorKind::Forbidden);
    }
    let identity = harness("secondary", "identity", vec![]).await;
    let path = state.join("secondary.kubeconfig");
    check_identity(&identity, "secondary", SECONDARY, &path);
    let secondary = Connection::load(path, identity["context"].as_str().unwrap(), 1)
        .await
        .unwrap();
    let endpoint: http::Uri = identity["endpoint"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        secondary.endpoint.as_ref(),
        endpoint.authority().unwrap().as_str()
    );
    let missing = secondary.metrics(true, None, 1, 120).await;
    assert_eq!(missing.state, MetricState::Missing);
    assert!(missing.resources.is_empty());
    // Projection-only negatives derived from a real sample: no claim that the
    // provider emitted these stale/mismatched bytes in this live environment.
    let mut stale = sample.clone();
    stale.state = MetricState::Stale;
    let (projected, _) = workload_metrics(std::slice::from_ref(&pod), std::slice::from_ref(&stale));
    assert!(!projected.complete);
    assert!(projected.usage.cpu_cores.is_none() && projected.usage.memory_bytes.is_none());
    let mut wrong_uid = sample.clone();
    wrong_uid.uid = Some("synthetic-replacement-uid".into());
    assert!(!metric_matches_resource(&wrong_uid, &pod.metadata));
    let mut old_window = sample.clone();
    old_window.uid = None;
    old_window.timestamp = Some("2000-01-01T00:00:00Z".into());
    old_window.window = Some("30s".into());
    assert!(!metric_matches_resource(&old_window, &pod.metadata));
    let evidence = json!({"phase":"metrics-complete","provider_deployment_uid":deployment.uid,"provider_pod_uid":pod.uid(),"nodes":node_metrics.resources.len(),"available_pods":pod_metrics.resources.len(),"real_available":true,"real_secondary_missing":true,"real_owned_sa_impersonation_denied":true,"projection_only_stale_and_replacement":true});
    println!("{evidence}");
    writeln!(lab.receipt, "{evidence}").unwrap();
    lab.receipt.sync_all().unwrap();
}
