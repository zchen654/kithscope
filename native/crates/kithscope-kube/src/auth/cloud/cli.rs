//! Only these templates may be reviewed and executed. Never use a shell, a
//! provider-supplied exec block, an ambient kubeconfig or a CLI's "save" mode.
use super::*;

impl Profile {
    pub(super) fn commands(&self, target: Option<&Target>) -> Vec<Vec<String>> {
        use Cloud::*;
        let p = self.profile.as_str();
        let s = self.scope.as_str();
        let mut plan = Vec::new();
        let mut add =
            |args: &[&str]| plan.push(args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        match (self.provider, target) {
            (Eks, None) => add(&[
                "eks",
                "list-clusters",
                "--profile",
                p,
                "--region",
                s,
                "--output",
                "json",
            ]),
            (Eks, Some(t)) => {
                add(&[
                    "eks",
                    "describe-cluster",
                    "--name",
                    &t.id,
                    "--profile",
                    p,
                    "--region",
                    s,
                    "--output",
                    "json",
                ]);
                add(&[
                    "eks",
                    "get-token",
                    "--cluster-name",
                    &t.id,
                    "--profile",
                    p,
                    "--region",
                    s,
                    "--output",
                    "json",
                ]);
            }
            (Aks, None) => add(&["aks", "list", "--subscription", s, "--output", "json"]),
            (Aks, Some(t)) => {
                add(&[
                    "aks",
                    "get-credentials",
                    "--name",
                    &t.id,
                    "--resource-group",
                    &t.group,
                    "--subscription",
                    s,
                    "--file",
                    "-",
                    "--format",
                    "exec",
                ]);
                add(&[
                    "account",
                    "get-access-token",
                    "--subscription",
                    s,
                    "--resource",
                    AKS_AUDIENCE,
                    "--output",
                    "json",
                ]);
            }
            (Gke, None) => add(&[
                "container",
                "clusters",
                "list",
                "--project",
                s,
                "--configuration",
                p,
                "--format=json",
            ]),
            (Gke, Some(t)) => {
                add(&[
                    "container",
                    "clusters",
                    "describe",
                    &t.id,
                    "--location",
                    &t.region,
                    "--project",
                    s,
                    "--configuration",
                    p,
                    "--format=json",
                ]);
                add(&["auth", "print-access-token", "--configuration", p]);
            }
            (Tke, None) => add(&[
                "tke",
                "DescribeClusters",
                "--profile",
                p,
                "--region",
                s,
                "--Limit",
                "100",
                "--Offset",
                "0",
                "--output",
                "json",
            ]),
            (Tke, Some(t)) => add(&[
                "tke",
                "DescribeClusterKubeconfig",
                "--profile",
                p,
                "--region",
                s,
                "--ClusterId",
                &t.id,
                "--IsExtranet",
                if self.private { "false" } else { "true" },
                "--output",
                "json",
            ]),
            (Ack, None) => add(&["cs", "GET", "/clusters", "--profile", p, "--region", s]),
            (Ack, Some(t)) => add(&[
                "cs",
                "GET",
                &format!("/k8s/{}/user_config", t.id),
                "--TemporaryDurationMinutes",
                "60",
                "--PrivateIpAddress",
                if self.private { "true" } else { "false" },
                "--profile",
                p,
                "--region",
                s,
            ]),
            (Oke, None) => add(&[
                "ce",
                "cluster",
                "list",
                "--compartment-id",
                &self.extra,
                "--all",
                "--profile",
                p,
                "--region",
                s,
                "--output",
                "json",
            ]),
            (Oke, Some(t)) => {
                add(&[
                    "ce",
                    "cluster",
                    "create-kubeconfig",
                    "--cluster-id",
                    &t.id,
                    "--file",
                    "-",
                    "--token-version",
                    "2.0.0",
                    "--kube-endpoint",
                    if self.private {
                        "PRIVATE_ENDPOINT"
                    } else {
                        "PUBLIC_ENDPOINT"
                    },
                    "--profile",
                    p,
                    "--region",
                    s,
                ]);
                add(&[
                    "ce",
                    "cluster",
                    "generate-token",
                    "--cluster-id",
                    &t.id,
                    "--profile",
                    p,
                    "--region",
                    s,
                ]);
            }
            (Doks, None) => add(&[
                "kubernetes",
                "cluster",
                "list",
                "--context",
                p,
                "--output",
                "json",
            ]),
            (Doks, Some(t)) => add(&[
                "kubernetes",
                "cluster",
                "kubeconfig",
                "show",
                &t.id,
                "--context",
                p,
                "--type",
                "token",
                "--expiry-seconds",
                "3600",
            ]),
        }
        plan
    }
}

#[derive(Clone)]
pub(super) struct Tool {
    pub(super) path: PathBuf,
    pub(super) digest: String,
    provider: Cloud,
}
impl Tool {
    pub(super) async fn inspect(provider: Cloud) -> Result<Self, Error> {
        file_work(&FILE_LOADS,move ||{
            let path=resolve_executable(provider.cli()).map_err(|_|err(ErrorKind::Configuration,&format!("{} is unavailable. Install it or choose a kubeconfig with embedded credentials.",provider.cli())))?;
            Self::at(path,provider)
        }).await
    }
    pub(super) fn at(path: PathBuf, provider: Cloud) -> Result<Self, Error> {
        let digest = hex(&executable_digest(&path)?);
        Ok(Self {
            path,
            digest,
            provider,
        })
    }
    pub(super) async fn run(&self, args: &[String]) -> Result<Vec<u8>, Error> {
        let _permit = tokio::time::timeout(HELPER_TIMEOUT, HELPER_RUNS.acquire())
            .await
            .map_err(|_| err(ErrorKind::Capacity, "Cloud commands are busy. Try again."))?
            .map_err(|_| err(ErrorKind::Cancelled, "Cloud command cancelled."))?;
        let tool = self.clone();
        let image = file_work(&FILE_LOADS, move || {
            crate::verified_executable::VerifiedExecutable::stage(
                &tool.path,
                &tool.digest,
                MAX_EXECUTABLE_BYTES,
                ErrorKind::UnsupportedAuth,
            )
        })
        .await?;
        let mut cmd = tokio::process::Command::new(&image.path);
        if let Some(path) = std::env::var_os("PATH")
            && let Ok(path) =
                std::env::join_paths(std::env::split_paths(&path).chain(helper_directories()))
        {
            cmd.env("PATH", path);
        }
        // Keep the named profile authoritative. Do not give a provider
        // command the workspace's Kubernetes credentials or any login UI.
        for key in [
            "KUBECONFIG",
            "KUBERNETES_EXEC_INFO",
            "KITHSCOPE_GOOGLE_DESKTOP_CLIENT",
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_SECURITY_TOKEN",
            "AWS_WEB_IDENTITY_TOKEN_FILE",
            "AWS_ROLE_ARN",
            "DIGITALOCEAN_ACCESS_TOKEN",
            "DIGITALOCEAN_TOKEN",
            "TENCENTCLOUD_SECRET_ID",
            "TENCENTCLOUD_SECRET_KEY",
            "TENCENTCLOUD_TOKEN",
            "CLOUDSDK_AUTH_ACCESS_TOKEN",
            "CLOUDSDK_AUTH_ACCESS_TOKEN_FILE",
            "CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE",
            "CLOUDSDK_CORE_ACCOUNT",
            "ALIBABA_CLOUD_ACCESS_KEY_ID",
            "ALIBABA_CLOUD_ACCESS_KEY_SECRET",
            "ALIBABA_CLOUD_SECURITY_TOKEN",
        ] {
            cmd.env_remove(key);
        }
        cmd.args(args)
            .env("AWS_PAGER", "")
            .env("AWS_CLI_AUTO_PROMPT", "off")
            .env("CLOUDSDK_CORE_DISABLE_PROMPTS", "1")
            .env("AZURE_CORE_ONLY_SHOW_ERRORS", "true")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let fail = || {
            err(
                ErrorKind::Authentication,
                &format!(
                    "{} failed. Check the selected profile, sign-in and cluster permissions.",
                    self.provider.cli()
                ),
            )
        };
        let mut child = cmd.spawn().map_err(|_| fail())?;
        let _group = ProcessGroup(child.id());
        let stdout = child.stdout.take().ok_or_else(fail)?;
        tokio::time::timeout(HELPER_TIMEOUT, async {
            let bytes = bounded_read(stdout, MAX_RESPONSE).await?;
            let status = child.wait().await.map_err(|_| fail())?;
            if !status.success() || bytes.is_empty() {
                return Err(fail());
            }
            Ok(bytes)
        })
        .await
        .map_err(|_| {
            err(
                ErrorKind::Timeout,
                "The cloud command timed out. Check the account and network.",
            )
        })?
    }
}
