//! Gzip for ordinary API reads. Listed objects carry managedFields and
//! annotations, so gzip makes them about a tenth on the wire (333 ReplicaSets:
//! 2.07 MB to 185 KB). Watches, logs, upgraded sockets and proxied services are
//! never asked to compress, and a decoded body keeps the same response budget.
use crate::MAX_RESPONSE_BYTES;
use http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, UPGRADE};
use http_body_util::{BodyExt, Limited};
use kube::client::{Body, DynBody};
use std::io::Read;

/// Asks for gzip on a plain read.
pub(crate) fn request(mut request: http::Request<Body>) -> http::Request<Body> {
    if eligible(&request) {
        request
            .headers_mut()
            .insert(ACCEPT_ENCODING, http::HeaderValue::from_static("gzip"));
    }
    request
}

fn eligible<B>(request: &http::Request<B>) -> bool {
    let path = request.uri().path();
    request.method() == http::Method::GET
        && !request.headers().contains_key(UPGRADE)
        && !request.headers().contains_key(ACCEPT_ENCODING)
        && !["/log", "/exec", "/attach", "/portforward"]
            .iter()
            .any(|end| path.ends_with(end))
        && !path.contains("/proxy")
        && request.uri().query().is_none_or(|query| {
            !query
                .split('&')
                .any(|pair| matches!(pair, "watch=true" | "watch=1" | "follow=true" | "follow=1"))
        })
}

/// Decodes a gzip response before kube reads it, within the response budget.
pub(crate) fn decode(
    response: http::Response<Box<DynBody>>,
) -> futures::future::BoxFuture<'static, Result<http::Response<Box<DynBody>>, tower::BoxError>> {
    Box::pin(async move {
        let gzip = response
            .headers()
            .get(CONTENT_ENCODING)
            .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"gzip"));
        if !gzip {
            return Ok(response);
        }
        let (mut parts, body) = response.into_parts();
        // As in `retry`: a concrete body error keeps the future's Send check simple.
        let body = body.map_err(sanitize);
        let compressed = match Limited::new(body, MAX_RESPONSE_BYTES).collect().await {
            Ok(collected) => collected.to_bytes(),
            Err(error) => return Err(body_failed(error)),
        };
        let decoded = match inflate(&compressed) {
            Ok(decoded) => decoded,
            Err(error) => return Err(Box::new(error) as tower::BoxError),
        };
        parts.headers.remove(CONTENT_ENCODING);
        parts.headers.remove(CONTENT_LENGTH);
        Ok(http::Response::from_parts(parts, boxed(decoded)))
    })
}

fn sanitize<'a>(_: Box<dyn std::error::Error + Send + Sync + 'a>) -> std::io::Error {
    std::io::Error::other("API response body failed")
}

fn body_failed<'a>(_: Box<dyn std::error::Error + Send + Sync + 'a>) -> tower::BoxError {
    Box::new(std::io::Error::other("API response body failed"))
}

fn boxed(bytes: Vec<u8>) -> Box<DynBody> {
    fn error(e: kube::Error) -> tower::BoxError {
        Box::new(e)
    }
    Box::new(Body::from(bytes).map_err(error as fn(_) -> _))
}

fn inflate(compressed: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(compressed)
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut decoded)?;
    if decoded.len() > MAX_RESPONSE_BYTES {
        return Err(std::io::Error::other(
            "API response exceeds the response budget",
        ));
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn get(uri: &str) -> http::Request<Body> {
        http::Request::get(uri).body(Body::empty()).unwrap()
    }
    fn asks(request: http::Request<Body>) -> bool {
        super::request(request)
            .headers()
            .get(ACCEPT_ENCODING)
            .is_some()
    }
    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn only_plain_reads_ask_for_gzip() {
        assert!(asks(get("/apis/apps/v1/replicasets?limit=250")));
        assert!(asks(get("/api/v1/namespaces/a/pods/p")));
        for uri in [
            "/api/v1/pods?watch=true&resourceVersion=1",
            "/api/v1/namespaces/a/pods/p/log?follow=true",
            "/api/v1/namespaces/a/pods/p/log",
            "/api/v1/namespaces/a/pods/p/exec?command=sh",
            "/api/v1/namespaces/a/pods/p/portforward?ports=80",
            "/api/v1/namespaces/a/services/s:80/proxy/metrics",
        ] {
            assert!(!asks(get(uri)), "{uri}");
        }
        let post = http::Request::post("/api/v1/namespaces")
            .body(Body::empty())
            .unwrap();
        assert!(!asks(post));
    }

    #[tokio::test]
    async fn a_gzip_body_is_decoded_and_plain_bodies_pass_through() {
        let json = br#"{"kind":"List","items":[]}"#;
        let response = http::Response::builder()
            .header(CONTENT_ENCODING, "gzip")
            .header(CONTENT_LENGTH, "99")
            .body(boxed(gzip(json)))
            .unwrap();
        let decoded = decode(response).await.unwrap();
        assert!(decoded.headers().get(CONTENT_ENCODING).is_none());
        assert!(decoded.headers().get(CONTENT_LENGTH).is_none());
        let body = decoded.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], json);

        let plain = http::Response::builder()
            .body(boxed(json.to_vec()))
            .unwrap();
        let body = decode(plain)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(&body[..], json);
    }

    #[test]
    fn a_decoded_body_keeps_the_response_budget() {
        // Zeros compress to a tiny body that would decode past the budget.
        let bomb = gzip(&vec![0u8; MAX_RESPONSE_BYTES + 1]);
        assert!(bomb.len() < 1024 * 1024);
        assert!(inflate(&bomb).is_err());
        assert!(inflate(b"not gzip").is_err());
    }
}
