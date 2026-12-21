use reqwest::Url;

use crate::error::Error;

pub(crate) const MAX_REDIRECTS: usize = 8;
/// Maximum source URL size accepted for transfers and private recovery records.
const MAX_SOURCE_BYTES: usize = 64 * 1024;

pub(crate) fn parse_url(input: &str) -> Result<Url, Error> {
    // URL parsing silently strips some control characters; reject the
    // original spelling before it can point at a different resource.
    if input.len() > MAX_SOURCE_BYTES || input.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(Error::InvalidUrl);
    }
    let url = Url::parse(input).map_err(|_| Error::InvalidUrl)?;
    allowed_url(&url).then_some(url).ok_or(Error::InvalidUrl)
}

// URL parsing already normalizes HTTP domain names (including IDNA), IPv4
// and IPv6 literals. The DNS root marker is not a server by itself.
fn normalized_host(url: &Url) -> Option<&str> {
    url.host_str()
        .map(|host| host.trim_end_matches('.'))
        .filter(|host| !host.is_empty())
}

/// Canonical host for per-server download limits, independent of scheme or port.
pub fn server_key(input: &str) -> Option<String> {
    normalized_host(&parse_url(input).ok()?).map(str::to_owned)
}

fn allowed_url(url: &Url) -> bool {
    url.as_str().len() <= MAX_SOURCE_BYTES
        && matches!(url.scheme(), "http" | "https")
        && normalized_host(url).is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn redirect_allowed(previous: &[Url], next: &Url) -> bool {
    previous.len() <= MAX_REDIRECTS
        && allowed_url(next)
        && !previous
            .last()
            .is_some_and(|last| last.scheme() == "https" && next.scheme() != "https")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_server_key_is_stable_across_url_spellings() {
        for (left, right) in [
            ("http://Example.Test.:8080/a", "https://example.test/b"),
            (
                "https://bücher.example/one",
                "http://xn--bcher-kva.example:81/two",
            ),
            ("http://127.0.0.1:80/", "https://127.0.0.1/"),
            ("https://[0:0:0:0:0:0:0:1]:42/", "http://[::1]/"),
        ] {
            let key = server_key(left).expect("a nonempty host");
            assert!(!key.is_empty());
            assert_eq!(Some(key), server_key(right));
        }
        assert_ne!(server_key("https://a.test"), server_key("https://b.test"));
        for input in ["https://./file", "http://...:8080/file"] {
            assert_eq!(parse_url(input), Err(Error::InvalidUrl));
            assert_eq!(server_key(input), None);
        }
    }

    #[test]
    fn rejects_unsavable_sources_before_requesting_them() {
        for ch in ['\n', '\r', '\t', '\0'] {
            let input = format!("https://example.test/one{ch}two");
            assert_eq!(parse_url(&input), Err(Error::InvalidUrl));
        }
        let prefix = "https://example.test/";
        let limit = format!("{prefix}{}", "a".repeat(MAX_SOURCE_BYTES - prefix.len()));
        assert!(parse_url(&limit).is_ok());
        assert_eq!(parse_url(&format!("{limit}a")), Err(Error::InvalidUrl));
    }

    #[test]
    fn restricts_redirect_schemes_credentials_and_chain_length() {
        let secure = Url::parse("https://example.test/fixture").unwrap();
        let plain = Url::parse("http://example.test/fixture").unwrap();
        let credential = Url::parse("https://alice:private@example.test/fixture").unwrap();
        assert!(redirect_allowed(std::slice::from_ref(&plain), &secure));
        assert!(!redirect_allowed(std::slice::from_ref(&secure), &plain));
        assert!(!redirect_allowed(
            std::slice::from_ref(&secure),
            &credential
        ));
        assert!(!redirect_allowed(
            &vec![secure.clone(); MAX_REDIRECTS + 1],
            &secure
        ));
    }
}
