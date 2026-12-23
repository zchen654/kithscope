//! Interactive cloud connections. Only a typed, non-secret recipe crosses the
//! persistence boundary. A plan binds the executable reviewed by the user, the
//! account, and the selected cluster. Neither provider output nor kubeconfig
//! commands are accepted as instructions.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::sync::{Mutex, oneshot};

mod browser;
mod cli;
mod credentials;
#[cfg(test)]
mod tests;

const MAX_TARGETS: usize = 200;
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const AKS_AUDIENCE: &str = "6dae42f8-4368-4678-94ff-3960e28e3630";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Cloud {
    Eks,
    Aks,
    Gke,
    Ack,
    Tke,
    Doks,
    Oke,
}
impl Cloud {
    pub fn code(self) -> &'static str {
        match self {
            Self::Eks => "EKS",
            Self::Aks => "AKS",
            Self::Gke => "GKE",
            Self::Ack => "ACK",
            Self::Tke => "TKE",
            Self::Doks => "DOKS",
            Self::Oke => "OKE",
        }
    }
    pub fn cli(self) -> &'static str {
        match self {
            Self::Eks => "aws",
            Self::Aks => "az",
            Self::Gke => "gcloud",
            Self::Ack => "aliyun",
            Self::Tke => "tccli",
            Self::Doks => "doctl",
            Self::Oke => "oci",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Cli,
    Browser,
}

/// Public selectors only. Never accept a password, access key, API URL,
/// executable, environment override or command line from the presentation layer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub provider: Cloud,
    pub method: Method,
    #[serde(default)]
    pub profile: String,
    /// Project, subscription ID or region.
    #[serde(default)]
    pub scope: String,
    /// OCI compartment ID or Microsoft tenant ID.
    #[serde(default)]
    pub extra: String,
    /// Public OAuth client ID.
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub private: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub region: String,
    pub group: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Saved {
    pub profile: Profile,
    pub target: Target,
    pub account: String,
    pub subject: String,
    pub server: String,
    pub pin: String,
    pub certificate_expires: Option<i64>,
    pub certificate_name: Option<String>,
}

impl Saved {
    pub fn key(&self) -> String {
        format!(
            "cloud:{}",
            value_digest(&(
                &self.profile,
                &self.target.id,
                &self.target.region,
                &self.target.group,
                &self.subject
            ))
        )
    }
    pub fn validate(&self) -> Result<(), Error> {
        self.profile.validate()?;
        self.target.validate(&self.profile)?;
        if self.pin.len() != 64
            || !self.pin.bytes().all(|b| b.is_ascii_hexdigit())
            || self.server.is_empty()
            || self.server.len() > 300
            || self.server.contains('@')
            || self.server.parse::<http::uri::Authority>().is_err()
            || !displayable(&self.account)
            || self.profile.method == Method::Cli
                && (!self.subject.is_empty() || self.account != self.profile.profile)
            || self.profile.method == Method::Browser
                && (self.subject.len() != 64
                    || !self.subject.bytes().all(|b| b.is_ascii_hexdigit()))
            || self
                .certificate_name
                .as_ref()
                .is_some_and(|s| !displayable(s))
            || self.profile.method == Method::Browser
                && (self.account.is_empty() || self.profile.client_id.is_empty())
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn invalid() -> Error {
    err(
        ErrorKind::Validation,
        "Check the cloud account, region and cluster identifiers.",
    )
}
fn malformed() -> Error {
    err(
        ErrorKind::Configuration,
        "The provider returned incomplete or unsupported cluster details. Check the selected account and endpoint.",
    )
}
fn displayable(value: &str) -> bool {
    value.len() <= 320
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with(['-', '.', '@'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-@".contains(&b))
}
fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn label(s: &str) -> bool {
    displayable(s)
        && !s.trim().is_empty()
        && s.trim() == s
        && !s.starts_with(['-', '@'])
        && !s.contains(['/', '\\'])
}
impl Profile {
    pub fn validate(&self) -> Result<(), Error> {
        use Cloud::*;
        let browser = self.method == Method::Browser;
        if self.provider == Doks && !self.scope.is_empty()
            || self.provider != Doks && !identifier(&self.scope)
            || self.provider == Aks && !uuid(&self.scope)
            || self.private && !matches!(self.provider, Tke | Ack | Oke | Gke)
        {
            return Err(invalid());
        }
        let extra_ok = match self.provider {
            Aks if browser => uuid(&self.extra),
            Oke => identifier(&self.extra) && self.extra.starts_with("ocid1."),
            _ => self.extra.is_empty(),
        };
        if !extra_ok {
            return Err(invalid());
        }
        if browser {
            let ok = match self.provider {
                Gke => {
                    identifier(&self.client_id)
                        && self.client_id.ends_with(".apps.googleusercontent.com")
                }
                Aks => uuid(&self.client_id),
                Doks => self.client_id.is_empty() || identifier(&self.client_id),
                _ => false,
            };
            if !ok || !self.profile.is_empty() {
                return Err(err(
                    ErrorKind::Validation,
                    "Enter a registered public desktop client ID for this provider.",
                ));
            }
        } else {
            let valid = match self.provider {
                Aks => self.profile.is_empty(),
                Eks | Oke => label(&self.profile),
                _ => identifier(&self.profile),
            };
            if !valid || !self.client_id.is_empty() {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

impl Target {
    fn validate(&self, p: &Profile) -> Result<(), Error> {
        if !identifier(&self.id)
            || !label(&self.name)
            || (!self.region.is_empty() && !identifier(&self.region))
            || (!self.group.is_empty() && !identifier(&self.group))
            || (p.provider == Cloud::Aks && self.group.is_empty())
            || (p.provider == Cloud::Gke && self.region.is_empty())
            || (p.provider != Cloud::Aks && !self.group.is_empty())
            || (p.provider == Cloud::Tke && !self.id.starts_with("cls-"))
            || (p.provider == Cloud::Oke && !self.id.starts_with("ocid1.cluster."))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// A review is single-purpose. A credential review can never execute discovery
/// or a different target. Session state is Rust-only and dies on disconnect.
#[derive(Clone)]
pub struct Plan {
    profile: Profile,
    target: Option<Target>,
    expected: Option<Saved>,
    login: Login,
}

#[derive(Clone)]
enum Login {
    Cli(cli::Tool),
    Browser(Option<browser::Session>),
}

pub struct Discovery {
    pub targets: Vec<Target>,
    pub truncated: bool,
    pub plan: Plan,
}

impl Plan {
    pub async fn review(profile: Profile) -> Result<Self, Error> {
        profile.validate()?;
        let login = match profile.method {
            Method::Cli => Login::Cli(cli::Tool::inspect(profile.provider).await?),
            Method::Browser => Login::Browser(None),
        };
        Ok(Self {
            profile,
            target: None,
            expected: None,
            login,
        })
    }
    pub async fn reconnect(saved: Saved) -> Result<Self, Error> {
        saved.validate()?;
        let mut plan = Self::review(saved.profile.clone())
            .await?
            .select(saved.target.clone())?;
        plan.expected = Some(saved);
        Ok(plan)
    }
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }
    pub fn account(&self) -> &str {
        match &self.login {
            Login::Browser(Some(session)) => &session.account,
            Login::Browser(None) => self.expected.as_ref().map_or("", |s| &s.account),
            Login::Cli(_) => &self.profile.profile,
        }
    }
    pub fn select(&self, target: Target) -> Result<Self, Error> {
        if self.target.is_some() {
            return Err(invalid());
        }
        target.validate(&self.profile)?;
        Ok(Self {
            target: Some(target),
            ..self.clone()
        })
    }
    pub fn exact(&self, id: &str) -> Result<Self, Error> {
        if !matches!(
            self.profile.provider,
            Cloud::Eks | Cloud::Tke | Cloud::Ack | Cloud::Oke | Cloud::Doks
        ) {
            return Err(invalid());
        }
        self.select(Target {
            id: id.into(),
            name: id.into(),
            region: self.profile.scope.clone(),
            group: String::new(),
        })
    }
    /// Remember only the reviewed cluster commands, never discovery. Bind
    /// the exact argv, executable, cloud target and saved transport pin.
    pub fn binding(&self, saved: &Saved) -> Option<ApprovalBinding> {
        let Login::Cli(tool) = &self.login else {
            return None;
        };
        if self.profile != saved.profile || self.target.as_ref() != Some(&saved.target) {
            return None;
        }
        let arguments_sha256 = value_digest(&self.profile.commands(self.target.as_ref()));
        let source = saved.key();
        let fingerprint = value_digest(&(
            "cloud-credentials-v1",
            &source,
            &saved.server,
            &saved.pin,
            &saved.certificate_name,
            &tool.path,
            &tool.digest,
            &arguments_sha256,
        ));
        Some(ApprovalBinding {
            executable: tool.path.clone(),
            executable_sha256: tool.digest.clone(),
            arguments_sha256,
            environment_names: vec![],
            environment_sha256: value_digest(&()),
            protocol: String::new(),
            source,
            fingerprint,
        })
    }
    pub fn executable(&self) -> Option<&Path> {
        match &self.login {
            Login::Cli(tool) => Some(&tool.path),
            _ => None,
        }
    }
    pub fn commands(&self) -> Vec<String> {
        if self.profile.method == Method::Browser {
            return Vec::new();
        }
        self.profile
            .commands(self.target.as_ref())
            .into_iter()
            .map(|args| {
                std::iter::once(self.profile.provider.cli().to_string())
                    .chain(args.into_iter().map(|arg| {
                        if arg
                            .chars()
                            .any(|v| v.is_whitespace() || "'\"$&;|<>\\()".contains(v))
                        {
                            format!("{arg:?}")
                        } else {
                            arg
                        }
                    }))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }
    async fn sign_in(&mut self, open: oneshot::Sender<String>) -> Result<(), Error> {
        if let Login::Browser(None) = self.login {
            let session = browser::sign_in(&mut self.profile, open).await?;
            if self
                .expected
                .as_ref()
                .is_some_and(|s| s.subject != session.subject)
            {
                return Err(err(
                    ErrorKind::Authentication,
                    "A different cloud account signed in. Use the saved account or add a new connection.",
                ));
            }
            self.login = Login::Browser(Some(session));
        }
        Ok(())
    }
    /// Sends a single, Rust-generated provider URL to the native system browser.
    /// No authorization URL, callback, or token is sent to JavaScript.
    pub async fn discover(mut self, open: oneshot::Sender<String>) -> Result<Discovery, Error> {
        if self.target.is_some() {
            return Err(invalid());
        }
        self.sign_in(open).await?;
        let bytes = match &self.login {
            Login::Cli(tool) => tool.run(&self.profile.commands(None)[0]).await?,
            Login::Browser(Some(session)) => session.list(&self.profile).await?,
            _ => return Err(invalid()),
        };
        let (targets, truncated) = targets(&self.profile, &bytes)?;
        Ok(Discovery {
            plan: self,
            targets,
            truncated,
        })
    }
}

fn field<'a>(v: &'a Value, name: &str) -> Result<&'a str, Error> {
    v.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(malformed)
}
fn object(bytes: &[u8]) -> Result<Value, Error> {
    if bytes.len() > MAX_RESPONSE {
        return Err(err(
            ErrorKind::Capacity,
            "The cloud response exceeded 4 MiB.",
        ));
    }
    serde_json::from_slice(bytes).map_err(|_| malformed())
}
fn targets(profile: &Profile, bytes: &[u8]) -> Result<(Vec<Target>, bool), Error> {
    use Cloud::*;
    let raw = object(bytes)?;
    let v = raw.get("Response").unwrap_or(&raw);
    let collection = match profile.provider {
        Tke => &v["Clusters"],
        Eks => &v["clusters"],
        Ack => v.get("clusters").unwrap_or(v),
        Oke => &v["data"],
        Doks => v.get("kubernetes_clusters").unwrap_or(v),
        Aks => v.get("value").unwrap_or(v),
        Gke => v.get("clusters").unwrap_or(v),
    };
    if profile.provider == Gke
        && v.is_object()
        && !v["error"].is_object()
        && v.get("clusters").is_none()
    {
        return Ok((vec![], v.get("missingZones").is_some()));
    }
    let rows = collection.as_array().ok_or_else(malformed)?;
    let mut truncated = rows.len() > MAX_TARGETS
        || v["TotalCount"]
            .as_u64()
            .is_some_and(|n| n > rows.len() as u64)
        || v["nextLink"].is_string()
        || v["nextToken"].is_string()
        || v.pointer("/links/pages/next").is_some()
        || v["missingZones"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
    let mut items = vec![];
    for row in rows {
        let (id, name, region, group) = match profile.provider {
            Eks => {
                let name = row.as_str().ok_or_else(malformed)?;
                (name, name, profile.scope.as_str(), "")
            }
            Tke => (
                field(row, "ClusterId")?,
                field(row, "ClusterName")?,
                &*profile.scope,
                "",
            ),
            Ack => {
                let region = field(row, "region_id")?;
                if region != profile.scope {
                    continue;
                }
                (field(row, "cluster_id")?, field(row, "name")?, region, "")
            }
            Oke => (field(row, "id")?, field(row, "name")?, &*profile.scope, ""),
            Doks => (
                field(row, "id")?,
                field(row, "name")?,
                row.pointer("/region/slug")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                "",
            ),
            Gke => {
                let name = field(row, "name")?;
                (
                    name,
                    name,
                    field(row, "location").or_else(|_| field(row, "zone"))?,
                    "",
                )
            }
            Aks => {
                let name = field(row, "name")?;
                let path = field(row, "id")?.split('/').collect::<Vec<_>>();
                if path.len() != 9
                    || !path[1].eq_ignore_ascii_case("subscriptions")
                    || !path[2].eq_ignore_ascii_case(&profile.scope)
                    || !path[3].eq_ignore_ascii_case("resourceGroups")
                    || path[8] != name
                {
                    return Err(malformed());
                }
                (name, name, field(row, "location")?, path[4])
            }
        };
        let t = Target {
            id: id.into(),
            name: name.into(),
            region: region.into(),
            group: group.into(),
        };
        if items.len() == MAX_TARGETS || t.validate(profile).is_err() {
            truncated = true;
            continue;
        }
        items.push(t);
    }
    Ok((items, truncated))
}
