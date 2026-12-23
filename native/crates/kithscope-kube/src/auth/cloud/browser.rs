//! Native public clients. The browser is external, the listener is temporary
//! and IPv4 loopback-only, and tokens never enter NSH, logs or saved settings.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Client as Web, RequestBuilder, Url};
use tokio::{
    io::AsyncReadExt as _,
    net::{TcpListener, TcpStream},
};

const GOOGLE_SCOPE: &str = "openid https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/cloud-platform";
const ARM_SCOPE: &str = "https://management.azure.com/user_impersonation";
const AKS_SCOPE: &str = "6dae42f8-4368-4678-94ff-3960e28e3630/.default";
const USERINFO_SCOPE: &str = "openid profile email";
const DO_SCOPE: &str = "account:read kubernetes:read kubernetes:access_cluster";
const ARM: &str = "https://management.azure.com";
const DO_API: &str = "https://api.digitalocean.com/v2";
const GKE_API: &str = "https://container.googleapis.com/v1/projects";

fn failed() -> Error {
    err(
        ErrorKind::Authentication,
        "Cloud sign-in failed. Check the desktop client registration, consent and account.",
    )
}
fn cancelled() -> Error {
    err(ErrorKind::Cancelled, "Browser sign-in was cancelled.")
}
fn timed_out() -> Error {
    err(ErrorKind::Timeout, "Browser sign-in timed out. Try again.")
}
fn network() -> Error {
    err(
        ErrorKind::Offline,
        "The cloud service is unreachable. Check your network and try again.",
    )
}
fn random() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| failed())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

async fn read(request: RequestBuilder) -> Result<Vec<u8>, Error> {
    let mut response = request.send().await.map_err(|_| network())?;
    match response.status().as_u16() {
        200..=299 => {}
        403 => {
            return Err(err(
                ErrorKind::Forbidden,
                "Cloud access denied. Check the selected account and cluster permissions.",
            ));
        }
        404 => {
            return Err(err(
                ErrorKind::NotFound,
                "The selected cloud resource was not found.",
            ));
        }
        429 => {
            return Err(err(
                ErrorKind::RateLimited,
                "The provider rate limit was reached. Try again later.",
            ));
        }
        500..=599 => return Err(network()),
        _ => return Err(failed()),
    }
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err(err(
                ErrorKind::Capacity,
                "The cloud response exceeded 4 MiB.",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
fn endpoints(p: &Profile) -> Result<(String, String, &'static str), Error> {
    Ok(match p.provider {
        Cloud::Gke => (
            "https://accounts.google.com/o/oauth2/v2/auth".into(),
            "https://oauth2.googleapis.com/token".into(),
            "/",
        ),
        Cloud::Aks if uuid(&p.extra) => {
            let base = format!("https://login.microsoftonline.com/{}/oauth2/v2.0", p.extra);
            (
                format!("{base}/authorize"),
                format!("{base}/token"),
                "/callback/aks",
            )
        }
        Cloud::Doks => (
            "https://cloud.digitalocean.com/v1/oauth/authorize".into(),
            "https://cloud.digitalocean.com/v1/oauth/token".into(),
            "/callback/doks",
        ),
        _ => return Err(invalid()),
    })
}
fn authorize(p: &Profile, redirect: &str, state: &str, verifier: &str) -> Result<String, Error> {
    let mut url = Url::parse(&endpoints(p)?.0).map_err(|_| failed())?;
    let scope = match p.provider {
        Cloud::Gke => GOOGLE_SCOPE.to_owned(),
        Cloud::Aks => format!("{USERINFO_SCOPE} offline_access {ARM_SCOPE}"),
        Cloud::Doks => DO_SCOPE.to_owned(),
        _ => return Err(invalid()),
    };
    url.query_pairs_mut()
        .append_pair("client_id", &p.client_id)
        .append_pair("redirect_uri", redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", &scope)
        .append_pair("state", state)
        .append_pair("code_challenge", &challenge(verifier))
        .append_pair("code_challenge_method", "S256");
    if p.provider == Cloud::Gke {
        url.query_pairs_mut()
            .append_pair("access_type", "offline")
            .append_pair("prompt", "select_account consent");
    } else if p.provider == Cloud::Aks {
        url.query_pairs_mut()
            .append_pair("prompt", "select_account");
    }
    Ok(url.into())
}

// Malformed, cross-site and wrong-state requests do not consume this login.
fn callback(request: &str, host: &str, path: &str, state: &str) -> Option<Result<String, Error>> {
    let mut lines = request.split("\r\n");
    let mut first = lines.next()?.split(' ');
    if first.next()? != "GET" {
        return None;
    }
    let target = first.next()?;
    if first.next()? != "HTTP/1.1"
        || first.next().is_some()
        || target.split_once('?')?.0 != path
        || target.contains('#')
    {
        return None;
    }
    let mut matched = false;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (k, v) = line.split_once(':')?;
        if k.eq_ignore_ascii_case("host") {
            if matched || v.trim() != host {
                return None;
            }
            matched = true;
        }
    }
    if !matched {
        return None;
    }
    let url = Url::parse(&format!("http://{host}{target}")).ok()?;
    let mut verified = false;
    let mut code = None;
    let mut denied = false;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "state" if !verified && v == state => verified = true,
            "code" if code.is_none() && !v.is_empty() && v.len() <= 8192 => {
                code = Some(v.into_owned())
            }
            "error" if !denied => denied = true,
            "state" | "code" | "error" => return None,
            _ => (),
        }
    }
    if !verified || denied == code.is_some() {
        return None;
    }
    Some(code.ok_or_else(cancelled))
}

async fn receive(
    mut stream: TcpStream,
    host: &str,
    path: &str,
    state: &str,
) -> Option<Result<String, Error>> {
    let mut bytes = [0u8; 16384];
    let mut n = 0;
    while n < bytes.len() {
        let got = stream.read(&mut bytes[n..]).await.ok()?;
        if got == 0 {
            return None;
        }
        n += got;
        if bytes[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    if !bytes[..n].ends_with(b"\r\n\r\n") {
        return None;
    }
    let result = callback(std::str::from_utf8(&bytes[..n]).ok()?, host, path, state);
    let (status, body) = match &result {
        Some(Ok(_)) => ("200 OK", "Return to Kithscope to finish signing in."),
        Some(Err(_)) => ("200 OK", "Sign-in cancelled. You may close this tab."),
        None => ("400 Bad Request", "Invalid callback."),
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    result
}
async fn wait(listener: TcpListener, host: &str, path: &str, state: &str) -> Result<String, Error> {
    tokio::time::timeout(Duration::from_secs(180), async {
        for _ in 0..64 {
            let (stream, remote) = listener.accept().await.map_err(|_| failed())?;
            if remote.ip().is_loopback()
                && let Ok(Some(result)) =
                    tokio::time::timeout(Duration::from_secs(2), receive(stream, host, path, state))
                        .await
            {
                return result;
            }
        }
        Err(failed())
    })
    .await
    .map_err(|_| timed_out())?
}

#[derive(Clone)]
pub(super) struct Session {
    pub(super) account: String,
    pub(super) subject: String,
    tokens: Arc<Mutex<Tokens>>,
    web: Web,
}
struct Tokens {
    provider: Cloud,
    token_url: String,
    client_id: String,
    google_secret: Option<String>,
    access: String,
    refresh: Option<String>,
    until: Instant,
    audience: Audience,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Audience {
    Management,
    Kubernetes,
    User,
}
impl Audience {
    fn scope(self) -> &'static str {
        match self {
            Self::Management => ARM_SCOPE,
            Self::Kubernetes => AKS_SCOPE,
            Self::User => USERINFO_SCOPE,
        }
    }
}

impl Tokens {
    async fn exchange(
        &mut self,
        web: &Web,
        grant: &[(&str, &str)],
        audience: Audience,
    ) -> Result<(), Error> {
        let mut body = grant.to_vec();
        body.push(("client_id", &self.client_id));
        if self.provider == Cloud::Aks {
            let scope = match audience {
                Audience::User => "openid email profile offline_access",
                _ => audience.scope(),
            };
            body.push(("scope", scope));
        }
        if let Some(secret) = &self.google_secret {
            body.push(("client_secret", secret));
        }
        let data = object(&read(web.post(&self.token_url).form(&body)).await?)?;
        let access = field(&data, "access_token")?;
        if !field(&data, "token_type")?.eq_ignore_ascii_case("bearer")
            || access.len() > 65536
            || !access.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(failed());
        }
        let seconds = data["expires_in"]
            .as_u64()
            .or_else(|| data["expires_in"].as_str()?.parse().ok())
            .filter(|s| *s > 30)
            .ok_or_else(failed)?;
        self.access = access.to_owned();
        self.audience = audience;
        self.until = Instant::now() + Duration::from_secs(seconds.min(86400) - 30);
        if let Some(refresh) = data["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 65536)
        {
            self.refresh = Some(refresh.to_owned());
        }
        Ok(())
    }
    async fn token(
        &mut self,
        web: &Web,
        mut audience: Audience,
    ) -> Result<(String, Instant), Error> {
        if self.provider != Cloud::Aks {
            audience = Audience::Management;
        }
        if Instant::now() >= self.until || audience != self.audience {
            let refresh = self.refresh.clone().ok_or_else(|| {
                err(
                    ErrorKind::Authentication,
                    "The cloud session ended. Reconnect to sign in again.",
                )
            })?;
            self.exchange(
                web,
                &[("grant_type", "refresh_token"), ("refresh_token", &refresh)],
                audience,
            )
            .await?;
        }
        Ok((self.access.clone(), self.until))
    }
}

impl Session {
    async fn token(&self, audience: Audience) -> Result<(String, Instant), Error> {
        self.tokens.lock().await.token(&self.web, audience).await
    }
    async fn identity(&self, p: &Profile) -> Result<(String, String), Error> {
        let userinfo = match p.provider {
            Cloud::Gke => "https://openidconnect.googleapis.com/v1/userinfo",
            Cloud::Aks => "https://graph.microsoft.com/oidc/userinfo",
            Cloud::Doks => "https://api.digitalocean.com/v2/account",
            _ => return Err(invalid()),
        };
        let v = object(
            &read(
                self.web
                    .get(userinfo)
                    .bearer_auth(self.token(Audience::User).await?.0),
            )
            .await?,
        )?;
        let (v, subject) = if p.provider == Cloud::Doks {
            (&v["account"], field(&v["account"], "uuid")?)
        } else {
            (&v, field(&v, "sub")?)
        };
        let account = v["email"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(subject);
        if !displayable(account) || !displayable(subject) {
            return Err(failed());
        }
        Ok((
            account.into(),
            value_digest(&(p.provider, &p.client_id, subject)),
        ))
    }
    pub(super) async fn list(&self, p: &Profile) -> Result<Vec<u8>, Error> {
        let url = match p.provider {
            Cloud::Gke => format!("{GKE_API}/{}/locations/-/clusters", p.scope),
            Cloud::Aks => format!(
                "{ARM}/subscriptions/{}/providers/Microsoft.ContainerService/managedClusters?api-version=2025-01-01",
                p.scope
            ),
            Cloud::Doks => format!("{DO_API}/kubernetes/clusters?per_page={MAX_TARGETS}"),
            _ => return Err(invalid()),
        };
        read(
            self.web
                .get(url)
                .bearer_auth(self.token(Audience::Management).await?.0),
        )
        .await
    }
    pub(super) async fn describe(&self, p: &Profile, t: &Target) -> Result<Vec<u8>, Error> {
        let request=match p.provider {
            Cloud::Gke=>self.web.get(format!("{GKE_API}/{}/locations/{}/clusters/{}",p.scope,t.region,t.id)),
            Cloud::Aks=>self.web.post(format!("{ARM}/subscriptions/{}/resourceGroups/{}/providers/Microsoft.ContainerService/managedClusters/{}/listClusterUserCredential?api-version=2025-01-01&format=exec",p.scope,t.group,t.id)).body(""),
            Cloud::Doks=>self.web.get(format!("{DO_API}/kubernetes/clusters/{}/kubeconfig?type=token&expiry_seconds=3600",t.id)),
            _=>return Err(invalid()),
        };
        read(request.bearer_auth(self.token(Audience::Management).await?.0)).await
    }
    pub(super) async fn kubernetes_token(&self) -> Result<(String, Instant), Error> {
        self.token(Audience::Kubernetes).await
    }
}

// Google desktop registrations sometimes require their installed-app secret.
// Read a matching registration on the file lane only. Never ask JS to handle it.
async fn google_secret(id: &str) -> Result<Option<String>, Error> {
    let Some(path) = std::env::var_os("KITHSCOPE_GOOGLE_DESKTOP_CLIENT") else {
        return Ok(None);
    };
    let id = id.to_owned();
    file_work(&FILE_LOADS, move || {
        let (_, bytes) = read_regular_bytes(Path::new(&path), 64 * 1024, true)?;
        let registration = object(&bytes)?;
        let installed = &registration["installed"];
        if field(installed, "client_id")? != id {
            return Err(err(
                ErrorKind::Configuration,
                "The Google desktop registration does not match this client ID.",
            ));
        }
        Ok(installed["client_secret"].as_str().map(str::to_owned))
    })
    .await
}
pub(super) async fn sign_in(
    p: &mut Profile,
    open: oneshot::Sender<String>,
) -> Result<Session, Error> {
    let web = Web::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| network())?;
    let (_, token_url, path) = endpoints(p)?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| {
            err(
                ErrorKind::Offline,
                "Cannot open the local browser callback.",
            )
        })?;
    let host = listener.local_addr().map_err(|_| failed())?.to_string();
    let redirect = format!("http://{host}{path}");
    if p.provider == Cloud::Doks && p.client_id.is_empty() {
        let registration=object(&read(web.post("https://cloud.digitalocean.com/v1/oauth/register").json(&json!({
            "redirect_uris":[redirect],"token_endpoint_auth_method":"none",
            "grant_types":["authorization_code","refresh_token"],"response_types":["code"],"client_name":"Kithscope",
        }))).await?)?;
        p.client_id = field(&registration, "client_id")?.to_owned();
        p.validate()?;
    }
    let google_secret = if p.provider == Cloud::Gke {
        google_secret(&p.client_id).await?
    } else {
        None
    };
    let state = random()?;
    let verifier = random()?;
    open.send(authorize(p, &redirect, &state, &verifier)?)
        .map_err(|_| cancelled())?;
    let code = wait(listener, &host, path, &state).await?;
    let mut tokens = Tokens {
        provider: p.provider,
        token_url,
        client_id: p.client_id.clone(),
        google_secret,
        access: String::new(),
        refresh: None,
        until: Instant::now(),
        audience: Audience::Management,
    };
    let audience = if p.provider == Cloud::Aks {
        Audience::User
    } else {
        Audience::Management
    };
    tokens
        .exchange(
            &web,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &redirect),
                ("code_verifier", &verifier),
            ],
            audience,
        )
        .await?;
    let mut session = Session {
        account: String::new(),
        subject: String::new(),
        tokens: Arc::new(Mutex::new(tokens)),
        web,
    };
    (session.account, session.subject) = session.identity(p).await?;
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_urls_use_s256_and_only_the_registered_provider() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let p = Profile {
            provider: Cloud::Gke,
            method: Method::Browser,
            profile: "".into(),
            scope: "demo".into(),
            client_id: "app.apps.googleusercontent.com".into(),
            extra: "".into(),
            private: false,
        };
        let url = authorize(&p, "http://127.0.0.1:51234/", "test-state", verifier).unwrap();
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(!url.contains(verifier));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("userinfo.email"));
        assert_ne!(random().unwrap(), random().unwrap());
    }
    #[test]
    fn wrong_origin_duplicate_or_wrong_state_and_paths_are_rejected() {
        let host = "127.0.0.1:3456";
        let check = |path: &str, header: &str| {
            callback(
                &format!("GET {path} HTTP/1.1\r\nHost: {header}\r\n\r\n"),
                host,
                "/callback/doks",
                "nonce",
            )
        };
        let valid = "/callback/doks?code=ok&state=nonce";
        assert_eq!(check(valid, host).unwrap().unwrap(), "ok");
        assert!(check(valid, "evil.test").is_none());
        assert!(check(valid, "127.0.0.1:3456\r\nHost: other").is_none());
        for path in [
            "/?code=ok&state=nonce",
            "/callback/doks?code=ok&state=no",
            "/callback/doks?code=ok",
            "/callback/doks?code=x&code=y&state=nonce",
            "/callback/doks?state=nonce&code=x&state=nonce",
            "/callback/doks?code=x&state=nonce&error=bad",
        ] {
            assert!(check(path, host).is_none());
        }
        assert_eq!(
            check("/callback/doks?state=nonce&error=access_denied", host)
                .unwrap()
                .unwrap_err()
                .kind,
            ErrorKind::Cancelled
        );
    }
    #[tokio::test]
    async fn callback_is_one_shot_and_never_echoes_the_code() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task =
            tokio::spawn(async move { wait(listener, &address.to_string(), "/", "nonce").await });
        for state in ["bad", "nonce"] {
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream.write_all(format!("GET /?code=fixture-secret&state={state} HTTP/1.1\r\nHost: {address}\r\n\r\n").as_bytes()).await.unwrap();
            let mut result = String::new();
            stream.read_to_string(&mut result).await.unwrap();
            assert!(!result.contains("fixture-secret"));
            assert!(result.contains(if state == "bad" {
                "400 Bad Request"
            } else {
                "200 OK"
            }));
        }
        assert_eq!(task.await.unwrap().unwrap(), "fixture-secret");
        assert!(TcpStream::connect(address).await.is_err());
    }
    #[tokio::test(start_paused = true)]
    async fn callback_times_out_and_closes_the_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        assert_eq!(
            wait(listener, &address.to_string(), "/", "state")
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Timeout
        );
        assert!(TcpStream::connect(address).await.is_err());
    }
}
