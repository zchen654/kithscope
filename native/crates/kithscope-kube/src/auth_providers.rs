//! Cloud and SSO credential plugins: which provider a plugin belongs to, why
//! it failed (read from its withheld stderr), and the provider's own command
//! that recovers it. Only a classification leaves the helper's output.
use super::*;

/// The provider behind a kubeconfig `exec` plugin, by its executable's file
/// name and arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// `aws … eks get-token`
    Aws,
    /// Azure/kubelogin `get-token --server-id …`
    Azure,
    /// `gke-gcloud-auth-plugin`
    Google,
    /// `oci ce cluster generate-token`
    Oracle,
    /// `doctl kubernetes cluster kubeconfig exec-credential`
    DigitalOcean,
    /// `tsh kube credentials`
    Teleport,
    /// int128/kubelogin (`oidc-login get-token --oidc-issuer-url …`), Pinniped
    Oidc,
    /// `rancher token`
    Rancher,
    /// `ack-ram-tool credential-plugin get-credential|get-token` (ACK)
    Alibaba,
    /// `tke-cam-tool exec-cred token` (TKE CAM authentication)
    Tencent,
}
pub(crate) const PROVIDERS: [Provider; 10] = [
    Provider::Aws,
    Provider::Azure,
    Provider::Google,
    Provider::Oracle,
    Provider::DigitalOcean,
    Provider::Teleport,
    Provider::Oidc,
    Provider::Rancher,
    Provider::Alibaba,
    Provider::Tencent,
];
impl Provider {
    /// "AWS", "Google Cloud": as in "Sign in with Google Cloud".
    pub fn name(self) -> &'static str {
        match self {
            Self::Aws => "AWS",
            Self::Azure => "Azure",
            Self::Google => "Google Cloud",
            Self::Oracle => "OCI",
            Self::DigitalOcean => "DigitalOcean",
            Self::Teleport => "Teleport",
            Self::Oidc => "OIDC",
            Self::Rancher => "Rancher",
            Self::Alibaba => "Alibaba Cloud",
            Self::Tencent => "Tencent Cloud",
        }
    }
    /// The provider a plugin belongs to, if it is a known one.
    pub fn of(executable: &Path, arguments: &[String]) -> Option<Self> {
        let name = executable.file_name()?.to_str()?;
        let has = |word: &str| arguments.iter().any(|a| a == word);
        let flag = |word: &str| {
            arguments
                .iter()
                .any(|a| a == word || a.starts_with(&format!("{word}=")))
        };
        match name {
            "aws" if has("eks") && has("get-token") => Some(Self::Aws),
            "kubelogin" | "kubectl-oidc_login" if flag("--oidc-issuer-url") => Some(Self::Oidc),
            "kubectl" if has("oidc-login") => Some(Self::Oidc),
            "kubelogin" if has("get-token") => Some(Self::Azure),
            "gke-gcloud-auth-plugin" => Some(Self::Google),
            "oci" if has("ce") && has("generate-token") => Some(Self::Oracle),
            "doctl" if has("exec-credential") => Some(Self::DigitalOcean),
            "tsh" if has("kube") && has("credentials") => Some(Self::Teleport),
            "pinniped" if has("login") => Some(Self::Oidc),
            "rancher" if has("token") || has("get-token") => Some(Self::Rancher),
            "ack-ram-tool"
                if has("credential-plugin") && (has("get-credential") || has("get-token")) =>
            {
                Some(Self::Alibaba)
            }
            "tke-cam-tool" if has("exec-cred") => Some(Self::Tencent),
            _ => None,
        }
    }
    /// The account the plugin uses: the variable its CLI reads it from, the
    /// word that names it ("profile", "context") and its value, from the
    /// plugin's arguments or its configured environment.
    fn account(
        self,
        arguments: &[String],
        environment: &[(String, String)],
    ) -> Option<(&'static str, &'static str, String)> {
        let (variable, word, value) = match self {
            Self::Aws => (
                "AWS_PROFILE",
                "profile",
                aws_profile(arguments, environment),
            ),
            Self::Oracle => (
                "OCI_CLI_PROFILE",
                "profile",
                option_value(arguments, "--profile")
                    .or_else(|| configured(environment, "OCI_CLI_PROFILE")),
            ),
            Self::Alibaba => (
                "ALIBABA_CLOUD_PROFILE",
                "profile",
                option_value(arguments, "--profile-name")
                    .or_else(|| configured(environment, "ACK_RAM_TOOL_PROFILE_NAME"))
                    .or_else(|| configured(environment, "ALIBABA_CLOUD_PROFILE")),
            ),
            Self::Tencent => (
                "TCCLI_PROFILE",
                "profile",
                option_value(arguments, "--profile")
                    .or_else(|| configured(environment, "TCCLI_PROFILE")),
            ),
            Self::DigitalOcean => (
                "DIGITALOCEAN_CONTEXT",
                "context",
                option_value(arguments, "--context")
                    .or_else(|| configured(environment, "DIGITALOCEAN_CONTEXT")),
            ),
            _ => return None,
        };
        value.map(|value| (variable, word, value))
    }
    /// What names the account in messages: "profile dev" (AWS, OCI) or
    /// "context ops" (DigitalOcean).
    pub(crate) fn subject(
        self,
        arguments: &[String],
        environment: &[(String, String)],
    ) -> Option<String> {
        self.account(arguments, environment)
            .map(|(_, word, value)| format!("{word} {value}"))
    }
    /// What a terminal for this plugin sets so the provider's CLI there acts
    /// on the same account: its account variable (`AWS_PROFILE`, …), the
    /// configured config-file, home and region selectors, and an AWS plugin's
    /// `--region`. Never a key, secret or token.
    pub(crate) fn terminal_environment(
        self,
        arguments: &[String],
        environment: &[(String, String)],
    ) -> Vec<(String, String)> {
        let selectors: &[&str] = match self {
            Self::Aws => &[
                "AWS_CONFIG_FILE",
                "AWS_SHARED_CREDENTIALS_FILE",
                "AWS_REGION",
                "AWS_DEFAULT_REGION",
                "AWS_SDK_LOAD_CONFIG",
            ],
            Self::Azure => &["AZURE_CONFIG_DIR"],
            Self::Google => &[
                "CLOUDSDK_CONFIG",
                "CLOUDSDK_ACTIVE_CONFIG_NAME",
                "CLOUDSDK_CORE_PROJECT",
            ],
            Self::Oracle => &["OCI_CLI_CONFIG_FILE", "OCI_CLI_REGION"],
            Self::Alibaba => &["ALIBABA_CLOUD_REGION_ID"],
            Self::Tencent => &["TENCENTCLOUD_REGION"],
            Self::Teleport => &["TELEPORT_PROXY", "TELEPORT_HOME"],
            _ => &[],
        };
        let mut terminal: Vec<(String, String)> = selectors
            .iter()
            .filter_map(|name| {
                environment
                    .iter()
                    .rev()
                    .find(|(n, _)| n == name)
                    .filter(|(_, value)| {
                        !value.is_empty()
                            && value.len() <= 4096
                            && !value.chars().any(char::is_control)
                    })
                    .cloned()
            })
            .collect();
        if self == Self::Aws
            && !terminal.iter().any(|(n, _)| n == "AWS_REGION")
            && let Some(region) = option_value(arguments, "--region")
        {
            terminal.push(("AWS_REGION".into(), region));
        }
        if let Some((variable, _, value)) = self.account(arguments, environment) {
            terminal.insert(0, (variable.into(), value));
        }
        terminal
    }
}

/// Why a provider's plugin could not sign in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// AWS SSO: `aws sso login`.
    SsoExpired,
    /// AWS `login_session`: `aws login`.
    LoginExpired,
    /// The provider's session expired: its own sign-in renews it.
    SignInExpired,
    NotSignedIn,
    /// The plugin itself waits for a browser or device sign-in, or a typed
    /// line, which only an interactive run can give.
    SignInRequired,
    /// A code (AWS `mfa_serial`) or an MFA / conditional access challenge.
    MfaRequired,
    NoCredentials,
    ProfileMissing,
    ProcessFailed,
    /// Keys or a secret the provider reports as expired.
    CredentialsExpired,
    /// Keys or a secret the provider does not accept.
    CredentialsInvalid,
    /// The provider CLI the plugin calls (`az`, `gcloud`) is not found.
    CliMissing,
    /// Google application default credentials.
    AppDefaultMissing,
    Tls,
    Unreachable,
    /// A token the plugin signed locally that the API answered with 401.
    Rejected,
}
pub(crate) const KINDS: [FailureKind; 16] = [
    FailureKind::SsoExpired,
    FailureKind::LoginExpired,
    FailureKind::SignInExpired,
    FailureKind::NotSignedIn,
    FailureKind::SignInRequired,
    FailureKind::MfaRequired,
    FailureKind::NoCredentials,
    FailureKind::ProfileMissing,
    FailureKind::ProcessFailed,
    FailureKind::CredentialsExpired,
    FailureKind::CredentialsInvalid,
    FailureKind::CliMissing,
    FailureKind::AppDefaultMissing,
    FailureKind::Tls,
    FailureKind::Unreachable,
    FailureKind::Rejected,
];

/// A provider plugin's failure. It travels in the error message after
/// "‹Provider›[ ‹subject›]: " ("AWS profile dev: SSO session expired."), so a
/// request's own prefix keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderFailure {
    pub provider: Provider,
    pub kind: FailureKind,
}
impl ProviderFailure {
    pub fn new(provider: Provider, kind: FailureKind) -> Self {
        Self { provider, kind }
    }
    /// "SSO session expired."
    pub fn text(self) -> String {
        match self.kind {
            FailureKind::SsoExpired if self.provider == Provider::Alibaba => {
                "CloudSSO sign-in expired.".into()
            }
            FailureKind::SsoExpired => "SSO session expired.".into(),
            FailureKind::LoginExpired if self.provider == Provider::Alibaba => {
                "OAuth sign-in expired.".into()
            }
            FailureKind::LoginExpired => "Login session expired.".into(),
            FailureKind::SignInExpired => "Sign-in expired.".into(),
            FailureKind::NotSignedIn => "Not signed in.".into(),
            FailureKind::SignInRequired => "Sign-in required.".into(),
            FailureKind::MfaRequired => "MFA required.".into(),
            FailureKind::NoCredentials => "No credentials.".into(),
            FailureKind::ProfileMissing => "Not in the config.".into(),
            FailureKind::ProcessFailed => "credential_process failed.".into(),
            FailureKind::CredentialsExpired => "Credentials expired.".into(),
            FailureKind::CredentialsInvalid => "Credentials invalid.".into(),
            FailureKind::CliMissing => match self.provider {
                Provider::Azure => "az not found.".into(),
                Provider::Google => "gcloud not found.".into(),
                _ => "CLI not found.".into(),
            },
            FailureKind::AppDefaultMissing => "Application default credentials missing.".into(),
            FailureKind::Tls => "TLS verification failed.".into(),
            FailureKind::Unreachable => format!("Cannot reach {}.", self.provider.name()),
            FailureKind::Rejected => match self.provider {
                Provider::Aws => "EKS rejected the token.".into(),
                _ => "The cluster rejected the token.".into(),
            },
        }
    }
    /// "AWS profile dev: SSO session expired.", "Azure: Not signed in."
    pub fn message(self, subject: Option<&str>) -> String {
        match subject {
            Some(subject) => format!("{} {subject}: {}", self.provider.name(), self.text()),
            None => format!("{}: {}", self.provider.name(), self.text()),
        }
    }
    /// The provider failure an authentication error carries, if any.
    pub fn for_failure(error: &Error) -> Option<Self> {
        if error.kind != ErrorKind::Authentication {
            return None;
        }
        let message = error.message.as_str();
        let mut found: Option<(usize, Self)> = None;
        for provider in PROVIDERS {
            let label = provider.name();
            for (index, _) in message.match_indices(label) {
                // A word of its own, and never a subject's name ("AWS
                // profile OCI: …" is AWS's).
                let before = &message[..index];
                if !(index == 0 || before.ends_with(' '))
                    || before.ends_with(" profile ")
                    || before.ends_with(" context ")
                {
                    continue;
                }
                let rest = &message[index + label.len()..];
                let tail = if let Some(tail) = rest.strip_prefix(": ") {
                    tail
                } else if let Some(qualified) = rest.strip_prefix(' ') {
                    // " profile dev: …", " context ops: …"
                    let Some((subject, tail)) = qualified.split_once(": ") else {
                        continue;
                    };
                    let mut words = subject.split(' ');
                    let plain = matches!(words.next(), Some("profile" | "context"))
                        && words.next().is_some_and(|w| !w.is_empty())
                        && words.next().is_none();
                    if !plain {
                        continue;
                    }
                    tail
                } else {
                    continue;
                };
                let failure = KINDS
                    .iter()
                    .map(|kind| Self::new(provider, *kind))
                    .find(|failure| failure.text() == tail);
                // The first marker: what follows it is the message's own.
                if let Some(failure) = failure
                    && found.is_none_or(|(at, _)| index < at)
                {
                    found = Some((index, failure));
                }
            }
        }
        found.map(|(_, failure)| failure)
    }
    /// A failed plugin's classification from its error output.
    pub(crate) fn diagnose(executable: &Path, arguments: &[String], stderr: &str) -> Option<Self> {
        let provider = Provider::of(executable, arguments)?;
        classify(provider, stderr).map(|kind| Self::new(provider, kind))
    }
    /// A plugin stopped at its time limit while it waited for a sign-in (a
    /// device code, a browser, a typed line): only an interactive run can
    /// finish it.
    pub(crate) fn waiting(executable: &Path, arguments: &[String], stderr: &str) -> Option<Self> {
        let provider = Provider::of(executable, arguments)?;
        // `aws eks get-token` never waits for a person; a URL in output
        // that names another failure (an unreachable token endpoint) is not
        // a sign-in page.
        let waits = provider != Provider::Aws
            && match classify(provider, stderr) {
                Some(kind) => kind == FailureKind::SignInRequired,
                None => stderr.to_ascii_lowercase().contains("https://"),
            };
        waits.then(|| Self::new(provider, FailureKind::SignInRequired))
    }
    /// Whether the provider's own command recovers this failure for `helper`
    /// (see `command`). Reads nothing.
    pub fn has_command(self, helper: &ExecTrustRequest) -> bool {
        self.plan(helper).is_some()
    }
    /// The provider CLI command that recovers this failure for `helper`: a
    /// sign-in (`aws sso login`, `az login`, `gcloud auth login`, …) or the
    /// AWS credential check, with the plugin's profile and configured
    /// environment. `None` when only the user can fix it (keys, config) or
    /// the plugin itself takes the answer (an interactive run). Resolves and
    /// reads the CLI's executable (blocking file IO); runs nothing.
    pub fn command(self, helper: &ExecTrustRequest) -> Result<Option<ProviderCommand>, Error> {
        if Provider::of(&helper.executable, &helper.arguments) != Some(self.provider) {
            return Err(err(
                ErrorKind::UnsupportedAuth,
                "This credential plugin is not the provider's.",
            ));
        }
        let Some((cli, action, arguments)) = self.plan(helper) else {
            return Ok(None);
        };
        let (executable, environment) = match cli {
            Cli::Plugin => (helper.executable.clone(), helper.environment.clone()),
            // Another program than the one reviewed: only the provider's
            // own settings, never a variable that loads code into it
            // (`BASH_ENV`, `PYTHONPATH`, …).
            Cli::Named(name) => (
                sibling_or_resolved(&helper.executable, name)?,
                helper
                    .environment
                    .iter()
                    .filter(|(variable, _)| provider_setting(name, variable))
                    .cloned()
                    .collect(),
            ),
        };
        Ok(Some(ProviderCommand {
            provider: self.provider,
            action,
            subject: self
                .provider
                .subject(&helper.arguments, &helper.environment),
            // `aliyun configure` and `oci session authenticate` may ask.
            reads_input: matches!(self.provider, Provider::Alibaba | Provider::Oracle),
            binary_digest: executable_digest(&executable)?,
            executable,
            arguments,
            environment,
        }))
    }
    fn plan(self, helper: &ExecTrustRequest) -> Option<(Cli, ProviderAction, Vec<String>)> {
        let arguments = &helper.arguments;
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let sign_in = ProviderAction::SignIn;
        match (self.provider, self.kind) {
            (Provider::Aws, kind) => {
                let (action, mut command) = match kind {
                    FailureKind::SsoExpired => (sign_in, words(&["sso", "login"])),
                    FailureKind::LoginExpired => (sign_in, words(&["login"])),
                    FailureKind::Rejected => (
                        ProviderAction::Check,
                        words(&["sts", "get-caller-identity", "--output", "json"]),
                    ),
                    _ => return None,
                };
                // A named profile that cannot be passed on is no reason to
                // sign in to another (the default) one.
                match aws_profile(arguments, &helper.environment) {
                    Some(profile) => command.extend(["--profile".to_owned(), profile]),
                    None if names_aws_profile(arguments, &helper.environment) => return None,
                    None => {}
                }
                // The region the plugin signs for: `aws login` would ask.
                if kind != FailureKind::SsoExpired
                    && let Some(region) = option_value(arguments, "--region")
                {
                    command.extend(["--region".to_owned(), region]);
                }
                Some((Cli::Plugin, action, command))
            }
            // Only `--login azurecli` reads the Azure CLI's sign-in; the
            // other modes sign in by themselves on an interactive run.
            (
                Provider::Azure,
                FailureKind::NotSignedIn | FailureKind::SignInExpired | FailureKind::MfaRequired,
            ) if azure_login_mode(arguments, &helper.environment) == "azurecli" => {
                let mut command = words(&["login"]);
                if let Some(tenant) =
                    option_value(arguments, "--tenant-id").or_else(|| option_value(arguments, "-t"))
                {
                    command.extend(["--tenant".to_owned(), tenant]);
                }
                Some((Cli::Named("az"), sign_in, command))
            }
            // A plugin on application default credentials renews those, not
            // the gcloud user's.
            (
                Provider::Google,
                FailureKind::NotSignedIn
                | FailureKind::SignInExpired
                | FailureKind::AppDefaultMissing,
            ) => {
                let adc = self.kind == FailureKind::AppDefaultMissing
                    || arguments.iter().any(|a| {
                        a == "--use_application_default_credentials"
                            || a == "--use_application_default_credentials=true"
                    });
                let command = if adc {
                    words(&["auth", "application-default", "login"])
                } else {
                    words(&["auth", "login"])
                };
                Some((Cli::Named("gcloud"), sign_in, command))
            }
            (Provider::Oracle, FailureKind::SignInExpired) => {
                let mut command = words(&["session", "authenticate"]);
                if let Some(profile) = option_value(arguments, "--profile")
                    .or_else(|| configured(&helper.environment, "OCI_CLI_PROFILE"))
                {
                    command.extend(["--profile-name".to_owned(), profile]);
                }
                if let Some(region) = option_value(arguments, "--region")
                    .or_else(|| configured(&helper.environment, "OCI_CLI_REGION"))
                {
                    command.extend(["--region".to_owned(), region]);
                }
                Some((Cli::Plugin, sign_in, command))
            }
            // aliyun's own renewals; CloudSSO and OAuth ask for (defaulted)
            // values on the sheet.
            (Provider::Alibaba, kind) => {
                let mut command = match kind {
                    FailureKind::SsoExpired => words(&["configure", "--mode", "CloudSSO"]),
                    FailureKind::SignInExpired => words(&["configure", "sso", "login"]),
                    FailureKind::LoginExpired => words(&["configure", "--mode", "OAuth"]),
                    _ => return None,
                };
                if let Some(profile) = option_value(arguments, "--profile-name")
                    .or_else(|| configured(&helper.environment, "ACK_RAM_TOOL_PROFILE_NAME"))
                    .or_else(|| configured(&helper.environment, "ALIBABA_CLOUD_PROFILE"))
                {
                    command.extend(["--profile".to_owned(), profile]);
                }
                Some((Cli::Named("aliyun"), sign_in, command))
            }
            // A token profile is tccli's SSO; otherwise its OAuth web login.
            (Provider::Tencent, FailureKind::SignInExpired | FailureKind::NotSignedIn) => {
                let command = match option_value(arguments, "--token-profile") {
                    Some(token_profile) => {
                        vec![
                            "sso".into(),
                            "login".into(),
                            "--profile".into(),
                            token_profile,
                        ]
                    }
                    None => {
                        let mut command = words(&["auth", "login"]);
                        if let Some(profile) = option_value(arguments, "--profile") {
                            command.extend(["--profile".to_owned(), profile]);
                        }
                        command
                    }
                };
                Some((Cli::Named("tccli"), sign_in, command))
            }
            (Provider::Teleport, FailureKind::SignInExpired | FailureKind::NotSignedIn) => {
                let mut command = words(&["login"]);
                if let Some(proxy) = option_value(arguments, "--proxy") {
                    command.push(format!("--proxy={proxy}"));
                }
                Some((Cli::Plugin, sign_in, command))
            }
            _ => None,
        }
    }
    /// Failures only the user can fix (keys, config, an installation), in a
    /// terminal: those without a provider command or an interactive run.
    pub fn fixed_in_terminal(self, has_command: bool) -> bool {
        !has_command
            && !matches!(
                self.kind,
                FailureKind::SignInRequired | FailureKind::Unreachable
            )
            && !(self.provider == Provider::Aws && self.kind == FailureKind::MfaRequired)
    }
}

/// Which executable a provider command runs.
enum Cli {
    /// The plugin's own executable (`aws`, `oci`, `tsh`).
    Plugin,
    /// Another CLI the plugin calls (`az`, `gcloud`).
    Named(&'static str),
}

/// `name` beside the plugin (gcloud installs its plugin in its own `bin`),
/// else on the PATH and the usual install locations.
fn sibling_or_resolved(plugin: &Path, name: &str) -> Result<PathBuf, Error> {
    if let Some(sibling) = plugin.parent().map(|dir| dir.join(name))
        && let Ok(found) = resolve_executable(&sibling.to_string_lossy())
    {
        return Ok(found);
    }
    resolve_executable(name).map_err(|_| {
        err(
            ErrorKind::UnsupportedAuth,
            &format!("{name} was not found. Install it, then try again."),
        )
    })
}

/// Azure/kubelogin's `--login`/`-l` mode, else `AAD_LOGIN_METHOD`; devicecode
/// by default.
fn azure_login_mode(arguments: &[String], environment: &[(String, String)]) -> String {
    option_value(arguments, "--login")
        .or_else(|| option_value(arguments, "-l"))
        .or_else(|| configured(environment, "AAD_LOGIN_METHOD"))
        .unwrap_or_else(|| "devicecode".to_owned())
        .to_ascii_lowercase()
}

/// The plugin's configured environment value for `name`, if plain.
fn configured(environment: &[(String, String)], name: &str) -> Option<String> {
    environment
        .iter()
        .rev()
        .find(|(n, _)| n == name)
        .map(|(_, value)| value.clone())
        .filter(|v| plain_value(v))
}

/// Classifies a provider plugin's (or provider command's) error output.
pub(crate) fn classify(provider: Provider, output: &str) -> Option<FailureKind> {
    use FailureKind::*;
    let output = output.to_ascii_lowercase();
    let any = |patterns: &[&str]| patterns.iter().any(|p| output.contains(p));
    let specific = match provider {
        // Most specific first: "Unable to locate credentials" also suggests
        // "aws login", and an expired SSO token reads "token has expired".
        Provider::Aws => {
            if any(&["enter mfa code"]) {
                Some(MfaRequired)
            } else if any(&["unable to locate credentials"]) {
                Some(NoCredentials)
            } else if output.contains("profile") && output.contains("could not be found") {
                Some(ProfileMissing)
            } else if any(&["custom-process", "credential_process"]) {
                Some(ProcessFailed)
            } else if any(&[
                "token has expired",
                "sso session",
                "aws sso login",
                "error loading sso token",
            ]) {
                Some(SsoExpired)
            } else if any(&["reauthenticate"]) && any(&["aws login"]) {
                Some(LoginExpired)
            } else if any(&["expiredtoken", "included in the request is expired"]) {
                Some(CredentialsExpired)
            } else if any(&[
                "invalidclienttokenid",
                "signaturedoesnotmatch",
                "included in the request is invalid",
            ]) {
                Some(CredentialsInvalid)
            } else {
                None
            }
        }
        // Azure/kubelogin with azidentity and the Azure CLI's messages.
        Provider::Azure => {
            if any(&["executable not found on path"]) {
                Some(CliMissing)
            } else if any(&[
                "aadsts50076",
                "aadsts50079",
                "aadsts53003",
                "requires multifactor authentication",
            ]) {
                Some(MfaRequired)
            } else if any(&["aadsts7000222"]) {
                Some(CredentialsExpired)
            } else if any(&["aadsts7000215", "aadsts50126", "aadsts700016"]) {
                Some(CredentialsInvalid)
            } else if any(&[
                "aadsts700082",
                "aadsts70043",
                "aadsts50173",
                "aadsts70008",
                "can't find token from msal cache",
                "to re-authenticate, please run",
            ]) {
                Some(SignInExpired)
            } else if any(&["please run 'az login'"]) {
                Some(NotSignedIn)
            } else if any(&["to sign in, use a web browser", "devicelogin"]) {
                Some(SignInRequired)
            } else {
                None
            }
        }
        // gke-gcloud-auth-plugin passes gcloud's error through.
        Provider::Google => {
            if any(&["you do not currently have an active account selected"]) {
                Some(NotSignedIn)
            } else if any(&[
                "reauthentication failed",
                "problem refreshing your current auth tokens",
                "invalid_grant",
            ]) {
                Some(SignInExpired)
            } else if any(&[
                "could not automatically determine credentials",
                "default credentials were not found",
                "cannot construct google default token source",
            ]) {
                Some(AppDefaultMissing)
            } else if any(&["executable file not found"]) && any(&["gcloud"]) {
                Some(CliMissing)
            } else {
                None
            }
        }
        Provider::Oracle => {
            if any(&["could not find config file"]) {
                Some(NoCredentials)
            } else if output.contains("profile") && output.contains("not found") {
                Some(ProfileMissing)
            } else if (output.contains("session") || output.contains("security token"))
                && output.contains("expired")
            {
                Some(SignInExpired)
            } else if any(&["notauthenticated"]) {
                Some(CredentialsInvalid)
            } else {
                None
            }
        }
        Provider::DigitalOcean => {
            if any(&["access token is required", "doctl auth init"]) {
                Some(NotSignedIn)
            } else if any(&["unable to authenticate you"]) {
                Some(CredentialsInvalid)
            } else {
                None
            }
        }
        Provider::Teleport => {
            if any(&[
                "cannot relogin in non-interactive session",
                "having problems with relogin",
                "expired certificate",
                "cert has expired",
                "tsh login",
            ]) {
                Some(SignInExpired)
            } else {
                None
            }
        }
        // ack-ram-tool passes the aliyun CLI library's own messages through.
        Provider::Alibaba => {
            if any(&[
                "cloudsso access token is expired",
                "cloudsso sign in url or account id or access config is empty",
                "create sts from cloudsso failed",
            ]) {
                Some(SsoExpired)
            } else if any(&["is not logged in or has expired"]) {
                Some(SignInExpired)
            } else if any(&[
                "refresh token is empty",
                "failed to refresh token",
                "configure --mode oauth",
            ]) {
                Some(LoginExpired)
            } else if any(&[
                "not found any configs for credentials",
                "no credential found",
            ]) {
                Some(NoCredentials)
            } else if any(&["unknown profile", "is not configure yet"]) {
                Some(ProfileMissing)
            } else if any(&["run external program to get credentials"]) {
                Some(ProcessFailed)
            } else if any(&["invalidsecuritytoken.expired", "securitytokenexpired"]) {
                Some(CredentialsExpired)
            } else if any(&[
                "invalid sts_token",
                "invalid access_key_id",
                "invaild access_key_secret",
                "invalidaccesskeyid",
                "signaturedoesnotmatch",
                "invalidsecuritytoken",
            ]) {
                Some(CredentialsInvalid)
            } else {
                None
            }
        }
        // tke-cam-tool and tccli report Tencent Cloud API error codes.
        Provider::Tencent => {
            if any(&[
                "tccli configure",
                "secretid is invalid",
                "nocredentialserror",
            ]) {
                Some(NoCredentials)
            } else if any(&["authfailure.tokenfailure", "authfailure.signatureexpire"]) {
                Some(SignInExpired)
            } else if any(&[
                "authfailure.secretidnotfound",
                "authfailure.signaturefailure",
                "authfailure.invalidsecretid",
                "authfailure.invalidauthorization",
            ]) {
                Some(CredentialsInvalid)
            } else {
                None
            }
        }
        Provider::Oidc | Provider::Rancher => {
            if any(&[
                "please visit the following url",
                "could not open the browser",
                "no username given on input",
                "timed out waiting for the auth token",
                "enter code:",
            ]) {
                Some(SignInRequired)
            } else {
                None
            }
        }
    };
    specific.or_else(|| {
        if any(&[
            "ssl validation failed",
            "certificate verify failed",
            "x509: certificate signed by unknown authority",
        ]) {
            Some(Tls)
        } else if any(&[
            "could not connect to the endpoint url",
            "connect timeout on endpoint url",
            "read timeout on endpoint url",
            "no such host",
            "failed to resolve",
            "name or service not known",
            "max retries exceeded",
            "connection refused",
            "i/o timeout",
        ]) {
            Some(Unreachable)
        } else {
            None
        }
    })
}

/// A `--name value` or `--name=value` argument that cannot split into others.
pub(crate) fn option_value(arguments: &[String], name: &str) -> Option<String> {
    let mut value = None;
    let mut next = false;
    let joined = format!("{name}=");
    for argument in arguments {
        if std::mem::take(&mut next) {
            value = Some(argument.clone());
        } else if argument == name {
            next = true;
        } else if let Some(v) = argument.strip_prefix(&joined) {
            value = Some(v.to_owned());
        }
    }
    value.filter(|v| plain_value(v))
}
/// A value passed on to a provider command and shown in it: a name, id,
/// region or URL, with nothing a shell or a reader would take differently
/// (`;`, `$(…)`, quotes, bidirectional overrides), and no leading `@` that
/// `az` reads as a file.
fn plain_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with(['-', '@'])
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@:/+=,%~".contains(c))
}
/// The plugin names an AWS profile, usable or not.
fn names_aws_profile(arguments: &[String], environment: &[(String, String)]) -> bool {
    arguments
        .iter()
        .any(|a| a == "--profile" || a.starts_with("--profile="))
        || environment.iter().any(|(name, _)| name == "AWS_PROFILE")
}
/// A configured variable the provider's CLI reads for itself.
fn provider_setting(cli: &str, variable: &str) -> bool {
    let prefixes: &[&str] = match cli {
        "az" => &["AZURE_"],
        "gcloud" => &["CLOUDSDK_"],
        "aliyun" => &["ALIBABA_CLOUD_", "ALIYUN_"],
        "tccli" => &["TENCENTCLOUD_"],
        _ => &[],
    };
    prefixes.iter().any(|prefix| variable.starts_with(prefix))
        || matches!(
            variable.to_ascii_uppercase().as_str(),
            "HTTPS_PROXY" | "HTTP_PROXY" | "NO_PROXY"
        )
}
/// The AWS plugin's `--profile` argument, else its configured `AWS_PROFILE`.
pub(crate) fn aws_profile(
    arguments: &[String],
    environment: &[(String, String)],
) -> Option<String> {
    if arguments
        .iter()
        .any(|a| a == "--profile" || a.starts_with("--profile="))
    {
        return option_value(arguments, "--profile");
    }
    configured(environment, "AWS_PROFILE")
}

/// Runs, or checks, a provider session for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderAction {
    /// The provider's sign-in: then the plugin runs again.
    SignIn,
    /// `aws sts get-caller-identity`: whether AWS accepts the credentials.
    Check,
}
