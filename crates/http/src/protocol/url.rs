use reqwest::Url;

use crate::error::Error;

const MAX_REDIRECTS: usize = 8;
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

fn allowed_url(url: &Url) -> bool {
    url.as_str().len() <= MAX_SOURCE_BYTES
        && matches!(url.scheme(), "http" | "https")
        && url.has_host()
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
