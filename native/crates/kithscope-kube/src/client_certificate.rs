//! A kubeconfig client certificate's expiry. Managed clusters (ACK, TKE) and
//! local ones hand out certificate users; an expired one is answered with 401
//! and nothing else, so the expiry is read here, locally, to say so. Only the
//! certificate (public) is read, never the key.
use base64::Engine as _;
use chrono::{DateTime, NaiveDate, Utc};

/// The first certificate's `notAfter` in PEM `text`, if it parses.
#[cfg(test)]
fn pem_not_after(text: &[u8]) -> Option<DateTime<Utc>> {
    der_not_after(&first_der(text)?)
}

fn first_der(text: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(text).ok()?;
    let start = text.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = start + text[start..].find("-----END CERTIFICATE-----")?;
    let body: String = text[start..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// One DER element at the start of `input`: (tag, content, rest).
fn element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let length = if first < 0x80 {
        usize::from(first)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let (bytes, tail) = rest.split_at(count);
        rest = tail;
        bytes.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b))
    };
    (rest.len() >= length).then(|| (tag, &rest[..length], &rest[length..]))
}

/// `Certificate.tbsCertificate.validity.notAfter`.
#[cfg(test)]
fn der_not_after(der: &[u8]) -> Option<DateTime<Utc>> {
    let (validity, _) = validity_subject(der)?;
    not_after(validity)
}

fn validity_subject(der: &[u8]) -> Option<(&[u8], &[u8])> {
    const SEQUENCE: u8 = 0x30;
    let (SEQUENCE, certificate, _) = element(der)? else {
        return None;
    };
    let (SEQUENCE, tbs, _) = element(certificate)? else {
        return None;
    };
    let mut fields = tbs;
    // Optional explicit [0] version.
    if fields.first() == Some(&0xa0) {
        fields = element(fields)?.2;
    }
    // serialNumber, signature, issuer, then validity.
    for _ in 0..3 {
        fields = element(fields)?.2;
    }
    let (SEQUENCE, validity, rest) = element(fields)? else {
        return None;
    };
    Some((validity, rest))
}

fn not_after(validity: &[u8]) -> Option<DateTime<Utc>> {
    let (_, _, rest) = element(validity)?;
    let (tag, time, _) = element(rest)?;
    let time = std::str::from_utf8(time).ok()?;
    let digits = time.strip_suffix('Z')?;
    let (year, rest) = match tag {
        // UTCTime: YYMMDDHHMM[SS]Z, years 1950–2049.
        0x17 => {
            let yy: i32 = digits.get(..2)?.parse().ok()?;
            (if yy < 50 { 2000 + yy } else { 1900 + yy }, &digits[2..])
        }
        // GeneralizedTime: YYYYMMDDHHMMSSZ.
        0x18 => (digits.get(..4)?.parse().ok()?, &digits[4..]),
        _ => return None,
    };
    if !rest.bytes().all(|b| b.is_ascii_digit()) || !(rest.len() == 8 || rest.len() == 10) {
        return None;
    }
    let number = |range: std::ops::Range<usize>| rest.get(range)?.parse::<u32>().ok();
    let seconds = if rest.len() == 10 { number(8..10)? } else { 0 };
    NaiveDate::from_ymd_opt(year, number(0..2)?, number(2..4)?)?
        .and_hms_opt(number(4..6)?, number(6..8)?, seconds)
        .map(|time| time.and_utc())
}

/// A certificate-only user's client certificate expiry, from its inline data
/// or its (already resolved) file. Reads at most 256 KiB; never the key.
pub(crate) fn expiry(auth: &kube::config::AuthInfo) -> Option<DateTime<Utc>> {
    info(auth).map(|(at, _)| at)
}

// Display metadata only. A certificate subject is distinct from both the
// kubeconfig user alias and the server's authenticated username.
fn common_name(subject: &[u8]) -> Option<String> {
    let (0x30, mut sets, _) = element(subject)? else {
        return None;
    };
    while !sets.is_empty() {
        let (0x31, mut pairs, rest) = element(sets)? else {
            return None;
        };
        sets = rest;
        while !pairs.is_empty() {
            let (0x30, pair, rest) = element(pairs)? else {
                return None;
            };
            pairs = rest;
            let (0x06, oid, value) = element(pair)? else {
                return None;
            };
            if oid == [0x55, 0x04, 0x03] {
                let (0x0c | 0x13 | 0x16, bytes, []) = element(value)? else {
                    return None;
                };
                let text = std::str::from_utf8(bytes).ok()?;
                return (!text.is_empty()
                    && text.len() <= 256
                    && !text.chars().any(char::is_control))
                .then(|| text.to_owned());
            }
        }
    }
    None
}

pub(crate) fn info(auth: &kube::config::AuthInfo) -> Option<(DateTime<Utc>, Option<String>)> {
    // A token, a password or a plugin still authenticates past the
    // certificate's expiry: only a certificate-only user depends on it.
    if auth.token.is_some()
        || auth.token_file.is_some()
        || auth.username.is_some()
        || auth.password.is_some()
        || auth.auth_provider.is_some()
        || auth.exec.is_some()
    {
        return None;
    }
    let pem = match (&auth.client_certificate_data, &auth.client_certificate) {
        (Some(data), _) => base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .ok()?,
        // A regular file only: never a FIFO or device that blocks discovery.
        (None, Some(path)) => {
            crate::read_regular_bytes(path.as_ref(), 256 * 1024, true)
                .ok()?
                .1
        }
        (None, None) => return None,
    };
    let der = first_der(&pem)?;
    let (validity, subject) = validity_subject(&der)?;
    Some((not_after(validity)?, common_name(subject)))
}

/// "Client certificate expired on 2026-11-19 08:42 UTC."
pub(crate) fn expired_message(not_after: DateTime<Utc>) -> String {
    format!(
        "Client certificate expired on {}.",
        not_after.format("%Y-%m-%d %H:%M UTC")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn certificate(not_after: (i32, u8, u8)) -> String {
        let mut params = rcgen::CertificateParams::new(vec!["owned".to_owned()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(not_after.0, not_after.1, not_after.2);
        let key = rcgen::KeyPair::generate().unwrap();
        params.self_signed(&key).unwrap().pem()
    }

    #[test]
    fn the_expiry_is_read_from_utc_and_generalized_times() {
        // rcgen writes UTCTime before 2050 and GeneralizedTime from 2050.
        for (date, expected) in [
            ((2026, 11, 19), "2026-11-19 00:00 UTC"),
            ((2049, 12, 31), "2049-12-31 00:00 UTC"),
            ((2051, 3, 4), "2051-03-04 00:00 UTC"),
        ] {
            let not_after = pem_not_after(certificate(date).as_bytes()).unwrap();
            assert_eq!(not_after.format("%Y-%m-%d %H:%M UTC").to_string(), expected);
        }
        assert_eq!(
            expired_message(pem_not_after(certificate((2026, 11, 19)).as_bytes()).unwrap()),
            "Client certificate expired on 2026-11-19 00:00 UTC."
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_certificate_path_is_not_read() {
        let dir = std::env::temp_dir().join(format!("kithscope-cert-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("client.crt");
        let _ = std::fs::remove_file(&fifo);
        let path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let auth = kube::config::AuthInfo {
            client_certificate: Some(fifo.display().to_string()),
            ..Default::default()
        };
        // Returns at once (no writer would ever unblock a plain open).
        assert!(expiry(&auth).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn malformed_certificates_have_no_expiry() {
        let pem = certificate((2030, 1, 1));
        assert!(pem_not_after(b"").is_none());
        assert!(
            pem_not_after(b"-----BEGIN CERTIFICATE-----\n!!\n-----END CERTIFICATE-----").is_none()
        );
        // Truncated DER at every length never panics.
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap();
        for length in 0..der.len() {
            let _ = der_not_after(&der[..length]);
        }
        assert!(der_not_after(&der).is_some());
        // A length that claims more than there is.
        assert!(der_not_after(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_none());
    }
}
