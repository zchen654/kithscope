//! Preserve request-local 429 guidance before kube consumes the response body
//! and discards HTTP headers. This layer never retries or buffers successful logs.
use super::MAX_RESPONSE_BYTES;
use http_body_util::{BodyExt, Either, Limited};
use kube::client::{Body, DynBody};
use std::time::{Duration, SystemTime};
type TransportFuture =
    futures::future::BoxFuture<'static, Result<http::Response<Box<DynBody>>, tower::BoxError>>;
type NormalizedResponse = http::Response<Either<Box<DynBody>, Body>>;
pub(super) fn normalize(
    future: TransportFuture,
) -> futures::future::BoxFuture<'static, Result<NormalizedResponse, tower::BoxError>> {
    Box::pin(async move { response(future.await?).await })
}
fn sanitize_body_error<'a>(_: Box<dyn std::error::Error + Send + Sync + 'a>) -> std::io::Error {
    std::io::Error::other("API response body failed")
}
fn header_seconds(value: &http::HeaderValue) -> Option<u64> {
    let value = value.to_str().ok()?.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        // A syntactically valid huge integer must cap rather than overflow into
        // None and accidentally retry early. Leading zeros retain their value.
        return Some(
            value
                .bytes()
                .fold(0_u64, |n, d| {
                    n.saturating_mul(10).saturating_add(u64::from(d - b'0'))
                })
                .min(60),
        );
    }
    let delay = httpdate::parse_http_date(value)
        .ok()?
        .duration_since(SystemTime::now())
        .unwrap_or(Duration::ZERO);
    Some(
        delay
            .as_secs()
            .saturating_add(u64::from(delay.subsec_nanos() != 0))
            .min(60),
    )
}
pub(super) async fn response(
    response: http::Response<Box<DynBody>>,
) -> Result<NormalizedResponse, tower::BoxError> {
    let response = crate::compression::decode(response).await?;
    if response.status() != http::StatusCode::TOO_MANY_REQUESTS {
        return Ok(response.map(Either::Left));
    }
    let header = response
        .headers()
        .get(http::header::RETRY_AFTER)
        .and_then(header_seconds)
        .unwrap_or(0);
    let (mut parts, body) = response.into_parts();
    // Apply the finite body budget before collecting or parsing. In particular,
    // log-client error responses never use the successful-log streaming bypass.
    let bytes = tokio::time::timeout(
        Duration::from_secs(5),
        Limited::new(body.map_err(sanitize_body_error), MAX_RESPONSE_BYTES).collect(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .map(|collected| collected.to_bytes());
    // Once headers establish429, a failed or oversized body must not erase a
    // valid server delay and turn rate limiting into an earlier offline retry.
    let body = bytes
        .and_then(|bytes| serde_json::from_slice::<kube::core::Status>(&bytes).ok())
        .and_then(|status| status.details)
        .map_or(0, |details| u64::from(details.retry_after_seconds));
    let seconds = header.max(body).min(60);
    // Keep malformed/private server text out of kube's error/debug formatting;
    // only the request-specific bounded retry guidance is needed by the adapter.
    let normalized = serde_json::to_vec(
        &serde_json::json!({"kind":"Status","apiVersion":"v1","status":"Failure","code":429,"reason":"TooManyRequests","message":"The API server is rate limiting requests.","details":{"retryAfterSeconds":seconds}}),
    )?;
    parts.headers.remove(http::header::CONTENT_LENGTH);
    parts.headers.remove(http::header::TRANSFER_ENCODING);
    parts.headers.remove(http::header::CONTENT_ENCODING);
    parts.headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    parts
        .headers
        .insert(http::header::RETRY_AFTER, seconds.to_string().try_into()?);
    Ok(http::Response::from_parts(
        parts,
        Either::Right(Body::from(normalized)),
    ))
}
