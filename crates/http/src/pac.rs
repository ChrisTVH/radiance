//! Retrieve one explicitly configured PAC script without evaluating it.

use std::{io::Read, time::Duration};

use reqwest::{Url, blocking::Client, header, redirect::Policy};

use crate::{Error, protocol::framing::body_length};

const MAX_URL_BYTES: usize = 4096;
const MAX_SCRIPT_BYTES: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(4);

fn script_url(value: &str) -> Result<Url, Error> {
    if value.len() > MAX_URL_BYTES || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::ProxyConfiguration);
    }
    let (scheme, tail) = value.split_once("://").ok_or(Error::ProxyConfiguration)?;
    let authority = tail.split(['/', '?', '#']).next().unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("https") || authority.is_empty() || authority.contains('@') {
        return Err(Error::ProxyConfiguration);
    }
    let parsed = Url::parse(value).map_err(|_| Error::ProxyConfiguration)?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || parsed.port() == Some(0)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || value.contains('\\')
    {
        return Err(Error::ProxyConfiguration);
    }
    Ok(parsed)
}

pub fn validate_pac_url(value: &str) -> bool {
    script_url(value).is_ok()
}

/// Fetch the configured HTTPS script to bootstrap the chosen proxy policy.
/// This request never carries credentials or follows a redirect. A failed
/// fetch is not a routing decision and must not permit a direct download.
pub fn fetch_pac_script(value: &str) -> Result<Vec<u8>, Error> {
    let url = script_url(value)?;
    let response = Client::builder()
        .timeout(TIMEOUT)
        .connect_timeout(TIMEOUT)
        .no_proxy()
        .redirect(Policy::none())
        .referer(false)
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .build()
        .and_then(|client| {
            client
                .get(url)
                // Enforce the same deadline across every read, not only idle reads.
                .timeout(TIMEOUT)
                .header(header::ACCEPT_ENCODING, "identity")
                .send()
        })
        .map_err(|_| Error::ProxyConfiguration)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Error::ProxyConfiguration);
    }
    validate_script_headers(response.headers())?;
    read_script(response)
}

fn validate_script_headers(headers: &header::HeaderMap) -> Result<(), Error> {
    let length = body_length(headers).map_err(|_| Error::ProxyConfiguration)?;
    if length.is_some_and(|size| size > MAX_SCRIPT_BYTES as u64) {
        return Err(Error::ProxyConfiguration);
    }
    Ok(())
}

fn read_script(reader: impl Read) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_SCRIPT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::ProxyConfiguration)?;
    if bytes.is_empty()
        || bytes.len() > MAX_SCRIPT_BYTES
        || bytes.contains(&0)
        || std::str::from_utf8(&bytes).is_err()
    {
        return Err(Error::ProxyConfiguration);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pac_urls_must_use_https_without_embedded_secrets_or_fragments() {
        for malformed in [
            "http://proxy.example/proxy.pac",
            "file:///home/user/proxy.pac",
            "https://@proxy.example/",
            "https://name:dummy@proxy.example/",
            "https://proxy.example:0/",
            "https://proxy.example/proxy.pac?token=dummy",
            "https://proxy.example/proxy.pac#fragment",
            "https://proxy.example\\proxy.pac",
        ] {
            assert!(!validate_pac_url(malformed));
        }
        assert!(validate_pac_url("https://proxy.example:8443/proxy.pac"));
    }

    #[test]
    fn script_headers_use_the_same_identity_framing_as_downloads() {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::CONTENT_ENCODING,
            header::HeaderValue::from_static("Identity"),
        );
        assert!(validate_script_headers(&headers).is_ok());
        headers.append(
            header::CONTENT_ENCODING,
            header::HeaderValue::from_static("gzip"),
        );
        assert_eq!(
            validate_script_headers(&headers),
            Err(Error::ProxyConfiguration)
        );
    }

    #[test]
    fn pac_script_is_nonempty_and_size_bounded() {
        let script = b"function FindProxyForURL(url, host) { return 'DIRECT'; }";
        assert_eq!(read_script(script.as_slice()).unwrap(), script);
        assert!(read_script([].as_slice()).is_err());
        assert!(read_script([0, 0xff].as_slice()).is_err());
        assert!(read_script(std::io::repeat(b'a').take((MAX_SCRIPT_BYTES + 2) as u64)).is_err());
    }
}
