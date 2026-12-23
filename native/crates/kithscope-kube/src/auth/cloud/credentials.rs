use super::*;

/// A minimal in-memory transport built only from allowed provider fields. No
/// paths, proxies, TLS flags, impersonation or commands enter kube's loader.
struct Transport {
    config: Config,
    endpoint: String,
    pin: String,
    expires: Option<DateTime<Utc>>,
    subject: Option<String>,
}

fn kube_data(bytes: &[u8]) -> Result<Value, Error> {
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(malformed());
    }
    let options = serde_saphyr::options! {
        budget:serde_saphyr::budget!{
            max_documents:1,max_depth:32,max_nodes:8192,max_events:16384,
            max_aliases:0,max_anchors:0,max_total_scalar_bytes:MAX_CONFIG_BYTES,max_merge_keys:0,
        },
        duplicate_keys:serde_saphyr::DuplicateKeyPolicy::Error,
        merge_keys:serde_saphyr::MergeKeyPolicy::Error,
    };
    serde_saphyr::from_str_with_options(&config_text(bytes)?, options).map_err(|_| malformed())
}
fn single<'a>(v: &'a Value, name: &str) -> Result<&'a Value, Error> {
    match v[name].as_array().map(Vec::as_slice) {
        Some([one]) => Ok(one),
        _ => Err(malformed()),
    }
}
fn inline(p: &Profile, bytes: &[u8]) -> Result<(String, String, Value), Error> {
    use Cloud::*;
    let v = kube_data(bytes)?;
    let cluster = single(&v, "clusters")?;
    let user = single(&v, "users")?;
    let context = &single(&v, "contexts")?["context"];
    if field(context, "cluster")? != field(cluster, "name")?
        || field(context, "user")? != field(user, "name")?
    {
        return Err(malformed());
    }
    let c = &cluster["cluster"];
    let u = &user["user"];
    if c["insecure-skip-tls-verify"].as_bool() == Some(true)
        || ["certificate-authority", "tls-server-name", "proxy-url"]
            .iter()
            .any(|k| c.get(k).is_some())
        || [
            "client-certificate",
            "client-key",
            "tokenFile",
            "token-file",
            "auth-provider",
            "username",
            "password",
            "as",
            "as-groups",
        ]
        .iter()
        .any(|k| u.get(k).is_some())
    {
        return Err(malformed());
    }
    let auth = match p.provider {
        Tke | Ack => {
            if u.get("exec").is_some() || u.get("token").is_some() {
                return Err(err(
                    ErrorKind::UnsupportedAuth,
                    "Choose a user certificate or import the provider’s kubeconfig for plugin review.",
                ));
            }
            json!({"client-certificate-data":field(u,"client-certificate-data")?,"client-key-data":field(u,"client-key-data")?})
        }
        Doks => {
            if u.get("exec").is_some() || u.get("token").is_none() {
                return Err(err(
                    ErrorKind::UnsupportedAuth,
                    "This cluster needs doctl SSO. Import its kubeconfig and review the plugin.",
                ));
            }
            let token = field(u, "token")?;
            check_token(token)?;
            json!({"token":token})
        }
        Aks => {
            // Native managed Entra only. Do not execute the returned command
            // or send an AKS token to a legacy Azure AD server application.
            let args = u.pointer("/exec/args").and_then(Value::as_array);
            if !args.is_some_and(|args| {
                args.windows(2)
                    .any(|pair| pair[0] == "--server-id" && pair[1] == AKS_AUDIENCE)
            }) {
                return Err(err(
                    ErrorKind::UnsupportedAuth,
                    "Choose a managed Entra AKS cluster in Azure public cloud, or import its kubeconfig.",
                ));
            }
            json!({})
        }
        Oke => json!({}),
        _ => return Err(invalid()),
    };
    Ok((
        field(c, "server")?.into(),
        field(c, "certificate-authority-data")?.into(),
        auth,
    ))
}

fn details(p: &Profile, t: &Target, bytes: &[u8]) -> Result<(String, String, Value), Error> {
    use Cloud::*;
    match p.provider {
        Eks => {
            let v = object(bytes)?;
            let c = &v["cluster"];
            if field(c, "name")? != t.id {
                return Err(malformed());
            }
            Ok((
                field(c, "endpoint")?.into(),
                field(&c["certificateAuthority"], "data")?.into(),
                json!({}),
            ))
        }
        Gke => {
            let v = object(bytes)?;
            if field(&v, "name")? != t.id
                || field(&v, "location").or_else(|_| field(&v, "zone"))? != t.region
            {
                return Err(malformed());
            }
            let host = if p.private {
                field(&v["privateClusterConfig"], "privateEndpoint")?
            } else {
                field(&v, "endpoint")?
            };
            Ok((
                format!("https://{host}"),
                field(&v["masterAuth"], "clusterCaCertificate")?.into(),
                json!({}),
            ))
        }
        Tke => {
            let v = object(bytes)?;
            let data = field(v.get("Response").unwrap_or(&v), "Kubeconfig")?;
            inline(p, data.as_bytes())
        }
        Ack => {
            let v = object(bytes)?;
            inline(
                p,
                field(&v, "config")
                    .or_else(|_| field(&v, "Config"))?
                    .as_bytes(),
            )
        }
        Aks if p.method == Method::Browser => {
            let v = object(bytes)?;
            let encoded = field(single(&v, "kubeconfigs")?, "value")?;
            inline(p, &STANDARD.decode(encoded).map_err(|_| malformed())?)
        }
        _ => inline(p, bytes),
    }
}
fn transport(p: &Profile, t: &Target, bytes: &[u8]) -> Result<Transport, Error> {
    let (server, ca, auth) = details(p, t, bytes)?;
    let uri = server.parse::<http::Uri>().map_err(|_| malformed())?;
    if uri.scheme() != Some(&http::uri::Scheme::HTTPS)
        || uri.host().is_none()
        || uri.path() != "/"
        || uri.query().is_some()
        || server.contains(['@', '#', '\\'])
        || server.len() > 320
    {
        return Err(malformed());
    }
    let trust = STANDARD.decode(ca.trim()).map_err(|_| malformed())?;
    if trust.len() > 256 * 1024 || !trust.starts_with(b"-----BEGIN CERTIFICATE-----") {
        return Err(malformed());
    }
    let pin = hex(&Sha256::digest(&trust));
    let config = json!({
        "apiVersion":"v1","kind":"Config","current-context":"selected",
        "clusters":[{"name":"cloud","cluster":{"server":server,"certificate-authority-data":ca}}],
        "contexts":[{"name":"selected","context":{"cluster":"cloud","user":"cloud"}}],
        "users":[{"name":"cloud","user":auth}]
    });
    let selected = Selected {
        id: "cloud".into(),
        kubeconfig: serde_json::from_value(config).map_err(|_| malformed())?,
    };
    let prepared = prepare_selected(selected, "selected", None)?;
    let config = prepared.config;
    if config.root_cert.as_ref().is_none_or(|ca| ca.is_empty()) {
        return Err(malformed());
    }
    let info = crate::client_certificate::info(&config.auth_info);
    if matches!(p.provider, Cloud::Tke | Cloud::Ack) && info.is_none() {
        return Err(malformed());
    }
    Ok(Transport {
        config,
        pin,
        endpoint: prepared.endpoint,
        expires: prepared.certificate_expires,
        subject: info.and_then(|(_, cn)| cn),
    })
}

fn check_token(token: &str) -> Result<(), Error> {
    if token.is_empty()
        || token.len() > MAX_HELPER_OUTPUT
        || !token.bytes().all(|b| b.is_ascii_graphic())
    {
        Err(err(
            ErrorKind::Authentication,
            "The provider returned an invalid bearer token.",
        ))
    } else {
        Ok(())
    }
}

fn deadline(expiration: DateTime<Utc>) -> Result<Instant, Error> {
    let remaining = expiration
        .signed_duration_since(Utc::now())
        .to_std()
        .map_err(|_| {
            err(
                ErrorKind::Authentication,
                "The provider credential has expired. Sign in again.",
            )
        })?;
    if remaining < Duration::from_secs(2) {
        return Err(err(
            ErrorKind::Authentication,
            "The provider credential is expiring. Sign in again.",
        ));
    }
    Instant::now()
        .checked_add(remaining.saturating_sub(Duration::from_secs(60).min(remaining / 10)))
        .ok_or_else(malformed)
}

fn token_config(base: &Config, token: &str, until: Instant) -> Result<(Config, Instant), Error> {
    check_token(token)?;
    let mut config = base.clone();
    config.auth_info.token = Some(token.to_string().into());
    Ok((config, until))
}

fn cli_token(provider: Cloud, base: &Config, bytes: &[u8]) -> Result<(Config, Instant), Error> {
    use Cloud::*;
    if bytes.len() > MAX_HELPER_OUTPUT {
        return Err(malformed());
    }
    match provider {
        Eks | Oke => {
            let v = object(bytes)?;
            let protocol = field(&v, "apiVersion")?;
            if !matches!(
                protocol,
                "client.authentication.k8s.io/v1" | "client.authentication.k8s.io/v1beta1"
            ) || v.pointer("/status/token").is_none()
                || v.pointer("/status/clientKeyData").is_some()
            {
                return Err(malformed());
            }
            let (config, at) = parse_credential(base, protocol, bytes)?;
            Ok((
                config,
                at.min(Instant::now() + Duration::from_secs(14 * 60)),
            ))
        }
        Gke => token_config(
            base,
            std::str::from_utf8(bytes).map_err(|_| malformed())?.trim(),
            Instant::now() + Duration::from_secs(5 * 60),
        ),
        Aks => {
            let v = object(bytes)?;
            let at = v["expires_on"]
                .as_i64()
                .or_else(|| v["expires_on"].as_str()?.parse().ok())
                .and_then(|s| DateTime::from_timestamp(s, 0))
                .ok_or_else(|| {
                    err(
                        ErrorKind::Authentication,
                        "Use an Azure CLI version that returns expires_on.",
                    )
                })?;
            token_config(base, field(&v, "accessToken")?, deadline(at)?)
        }
        _ => Err(invalid()),
    }
}

impl Plan {
    async fn fetch(&self) -> Result<Transport, Error> {
        let p = &self.profile;
        let target = self.target.as_ref().ok_or_else(invalid)?;
        let bytes = match &self.login {
            Login::Cli(tool) => tool.run(&p.commands(Some(target))[0]).await?,
            Login::Browser(Some(session)) => session.describe(p, target).await?,
            _ => return Err(invalid()),
        };
        let (p, t) = (p.clone(), target.clone());
        let result = file_work(&FILE_LOADS, move || transport(&p, &t, &bytes)).await?;
        if let Some(previous) = &self.expected
            && (result.endpoint != previous.server
                || result.pin != previous.pin
                || previous.certificate_name.is_some()
                    && result.subject != previous.certificate_name)
        {
            return Err(err(
                ErrorKind::Configuration,
                "The cloud endpoint, CA or certificate identity changed. Review a new connection.",
            ));
        }
        Ok(result)
    }
    /// Start only after positive approval of this target's credential review.
    pub async fn connect(
        mut self,
        epoch: u64,
        open: oneshot::Sender<String>,
    ) -> Result<(Saved, AuthenticatedConnection), Error> {
        if self.target.is_none() {
            return Err(invalid());
        }
        self.sign_in(open).await?;
        let initial = self.fetch().await?;
        let saved = Saved {
            target: self.target.clone().ok_or_else(invalid)?,
            profile: self.profile.clone(),
            account: self.account().to_owned(),
            subject: match &self.login {
                Login::Browser(Some(session)) => session.subject.clone(),
                _ => String::new(),
            },
            server: initial.endpoint.clone(),
            pin: initial.pin.clone(),
            certificate_expires: initial.expires.map(|d| d.timestamp()),
            certificate_name: initial.subject.clone(),
        };
        saved.validate()?;
        self.expected = Some(saved.clone());
        let mut base = initial.config.clone();
        base.auth_info = Default::default();
        let source = Arc::new(CloudSource {
            plan: self,
            base,
            initial: Mutex::new(Some(initial)),
            state: Mutex::new(ExecState::empty()),
        });
        source.refresh(true, None).await?;
        let auth = connected(
            saved.key().into(),
            &saved.target.name,
            saved.server.clone(),
            None,
            epoch,
            (source.client(false), source.client(true)),
            None,
        );
        Ok((saved, auth))
    }
}

struct CloudSource {
    plan: Plan,
    base: Config,
    initial: Mutex<Option<Transport>>,
    state: Mutex<ExecState>,
}
impl Renewing for CloudSource {
    fn config(&self) -> &Config {
        &self.base
    }
    fn state(&self) -> &Mutex<ExecState> {
        &self.state
    }
    fn rejected(&self) -> Option<Error> {
        Some(err(
            ErrorKind::Authentication,
            "Kubernetes rejected the cloud credentials. Reconnect to sign in again.",
        ))
    }
    async fn acquire(&self, _: Option<InteractionIo>) -> Result<(Config, Instant), Error> {
        let p = &self.plan.profile;
        let initial = self.initial.lock().await.take();
        if matches!(p.provider, Cloud::Tke | Cloud::Ack | Cloud::Doks) {
            let issued = match initial {
                Some(first) => first,
                None => self.plan.fetch().await?,
            };
            let at = match issued.expires {
                Some(date) => deadline(date)?,
                None if p.provider == Cloud::Doks => Instant::now() + Duration::from_secs(55 * 60),
                _ => return Err(malformed()),
            };
            return Ok((issued.config, at));
        }
        match &self.plan.login {
            Login::Cli(tool) => {
                let commands = p.commands(self.plan.target.as_ref());
                let token = tool.run(commands.get(1).ok_or_else(invalid)?).await?;
                cli_token(p.provider, &self.base, &token)
            }
            Login::Browser(Some(session)) => {
                let (token, at) = session.kubernetes_token().await?;
                token_config(&self.base, &token, at)
            }
            _ => Err(invalid()),
        }
    }
}
