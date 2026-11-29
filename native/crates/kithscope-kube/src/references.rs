//! Selected credential/trust files only. Parsing/TLS remain kube-owned; token
//! files keep automatic refresh without kube's private unbounded file reader.
use super::*;
use base64::Engine;
use std::{path::PathBuf, time::Instant};

pub(super) const MAX_TOKEN_BYTES: usize = 64 * 1024;
const MAX_TRUST_BYTES: usize = 1024 * 1024;
const REFRESH: Duration = Duration::from_secs(50);
pub(super) fn hydrate(data: &mut Option<String>, file: &mut Option<String>) -> Result<(), Error> {
    if data.is_none()
        && let Some(path) = file.as_ref()
    {
        let (_, bytes) = read_regular_bytes(Path::new(path), MAX_TRUST_BYTES, true)?;
        *data = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    // Inline data wins even if invalid, exactly as in kube; do not fall back.
    *file = None;
    Ok(())
}
pub(super) fn prepare(
    config: &mut Kubeconfig,
    context: &str,
) -> Result<Option<Arc<RotatingToken>>, Error> {
    if config
        .contexts
        .iter()
        .filter(|entry| entry.name == context)
        .count()
        > 1
    {
        return Err(err(
            ErrorKind::Configuration,
            "The selected kubeconfig has duplicate context names. Remove the ambiguity before connecting.",
        ));
    }
    let selected = config
        .contexts
        .iter()
        .find(|c| c.name == context)
        .and_then(|c| c.context.clone())
        .ok_or_else(|| {
            err(
                ErrorKind::Configuration,
                "The selected context is absent from this kubeconfig.",
            )
        })?;
    if config
        .clusters
        .iter()
        .filter(|entry| entry.name == selected.cluster)
        .count()
        > 1
        || selected.user.as_ref().is_some_and(|name| {
            config
                .auth_infos
                .iter()
                .filter(|entry| &entry.name == name)
                .count()
                > 1
        })
    {
        return Err(err(
            ErrorKind::Configuration,
            "The selected context references duplicate cluster or user names. Remove the ambiguity before connecting.",
        ));
    }
    let user = selected
        .user
        .as_ref()
        .map(|name| {
            config
                .auth_infos
                .iter()
                .position(|u| &u.name == name)
                .ok_or_else(|| {
                    err(
                        ErrorKind::Configuration,
                        "The selected context references a missing user.",
                    )
                })
        })
        .transpose()?;
    if let Some(index) = user {
        let auth = config.auth_infos[index].auth_info.as_ref().ok_or_else(|| {
            err(
                ErrorKind::Configuration,
                "The selected context references a missing user.",
            )
        })?;
        if auth.exec.is_some() || auth.auth_provider.is_some() {
            return Err(err(
                ErrorKind::UnsupportedAuth,
                "This alpha does not execute credential helpers or auth-provider plugins. Use a dedicated kubeconfig with a client certificate or bearer token; no helper was executed.",
            ));
        }
    }
    let cluster = config
        .clusters
        .iter_mut()
        .find(|c| c.name == selected.cluster)
        .and_then(|c| c.cluster.as_mut())
        .ok_or_else(|| {
            err(
                ErrorKind::Configuration,
                "The selected context references a missing cluster.",
            )
        })?;
    hydrate(
        &mut cluster.certificate_authority_data,
        &mut cluster.certificate_authority,
    )?;
    let Some(index) = user else { return Ok(None) };
    let auth = config.auth_infos[index].auth_info.as_mut().unwrap();
    hydrate(
        &mut auth.client_certificate_data,
        &mut auth.client_certificate,
    )?;
    if auth.client_key_data.is_none()
        && let Some(path) = auth.client_key.as_ref()
    {
        let (_, bytes) = read_regular_bytes(Path::new(path), MAX_TRUST_BYTES, true)?;
        auth.client_key_data = Some(
            base64::engine::general_purpose::STANDARD
                .encode(bytes)
                .into(),
        );
    }
    auth.client_key = None;
    let path = auth.token_file.take();
    // Preserve kube's Basic > inline token > token-file precedence.
    if auth.username.is_some() && auth.password.is_some() || auth.token.is_some() {
        return Ok(None);
    }
    path.map(|path| RotatingToken::new(path.into()).map(Arc::new))
        .transpose()
}
struct TokenState {
    header: http::HeaderValue,
    refresh_at: Instant,
}
pub(super) struct RotatingToken {
    path: PathBuf,
    state: tokio::sync::Mutex<TokenState>,
}
impl RotatingToken {
    fn read(path: &Path) -> Result<http::HeaderValue, Error> {
        let (_, bytes) = read_regular_bytes(path, MAX_TOKEN_BYTES, true)?;
        let token = std::str::from_utf8(&bytes).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Token file must contain valid UTF-8 bearer credential text.",
            )
        })?;
        let mut header = http::HeaderValue::try_from(format!("Bearer {token}")).map_err(|_| {
            err(
                ErrorKind::Configuration,
                "Token file must contain a valid bearer credential without line breaks.",
            )
        })?;
        header.set_sensitive(true);
        Ok(header)
    }
    pub(super) fn new(path: PathBuf) -> Result<Self, Error> {
        let header = Self::read(&path)?;
        Ok(Self {
            path,
            state: tokio::sync::Mutex::new(TokenState {
                header,
                refresh_at: Instant::now() + REFRESH,
            }),
        })
    }
    pub(super) async fn header(&self) -> Result<http::HeaderValue, Error> {
        let mut state = self.state.lock().await;
        if Instant::now() >= state.refresh_at {
            let path = self.path.clone();
            let refreshed = file_work(&FILE_LOADS, move || Self::read(&path)).await;
            // Match kube's last-good behavior when a rotation cannot be read.
            // Validation failures also keep the last valid sensitive header.
            if let Ok(header) = refreshed {
                state.header = header;
            }
            state.refresh_at = Instant::now() + REFRESH;
        }
        Ok(state.header.clone())
    }
    #[cfg(test)]
    pub(super) async fn expire(&self) {
        self.state.lock().await.refresh_at = Instant::now();
    }
}
#[derive(Clone)]
pub(super) struct TokenAuth(pub Option<Arc<RotatingToken>>);
impl tower::filter::AsyncPredicate<http::Request<kube::client::Body>> for TokenAuth {
    type Request = http::Request<kube::client::Body>;
    type Future = futures::future::BoxFuture<'static, Result<Self::Request, tower::BoxError>>;
    fn check(&mut self, mut request: Self::Request) -> Self::Future {
        let token = self.0.clone();
        Box::pin(async move {
            if let Some(token) = token {
                request
                    .headers_mut()
                    .insert(http::header::AUTHORIZATION, token.header().await?);
            }
            Ok(request)
        })
    }
}
