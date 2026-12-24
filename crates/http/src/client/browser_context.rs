//! Ephemeral browser headers, confined to the exact observed download URL.
use super::{UserAgent, parse_url};
use reqwest::{Url, blocking::RequestBuilder, header};
use std::fmt;

#[derive(Clone)]
pub struct BrowserRequestContext {
    url: Url,
    agent: Option<UserAgent>,
    referer: Option<header::HeaderValue>,
    cookie: Option<header::HeaderValue>,
}

impl BrowserRequestContext {
    pub fn new(
        url: &str,
        agent: Option<&str>,
        referer: Option<&str>,
        cookie: Option<&str>,
    ) -> Option<Self> {
        let mut url = parse_url(url).ok()?;
        url.set_fragment(None);
        let referer = referer.and_then(|raw| {
            let mut parsed = parse_url(raw).ok()?;
            parsed.set_fragment(None);
            if parsed.scheme() == "https" && url.scheme() == "http" {
                return None;
            }
            header::HeaderValue::from_str(parsed.as_str())
                .ok()
                .map(|mut h| {
                    h.set_sensitive(true);
                    h
                })
        });
        let cookie = cookie
            .filter(|s| !s.is_empty() && s.len() <= 16 * 1024 && s.is_ascii())
            .and_then(|s| header::HeaderValue::from_str(s).ok())
            .map(|mut h| {
                h.set_sensitive(true);
                h
            });
        Some(Self {
            url,
            agent: agent.and_then(UserAgent::parse),
            referer,
            cookie,
        })
    }
    pub fn same_origin(a: &str, b: &str) -> bool {
        parse_url(a)
            .ok()
            .zip(parse_url(b).ok())
            .is_some_and(|(a, b)| a.origin() == b.origin())
    }
    pub fn matches(&self, url: &str) -> bool {
        parse_url(url).is_ok_and(|mut target| {
            target.set_fragment(None);
            target == self.url
        })
    }
    pub(super) fn apply(&self, url: &Url, mut request: RequestBuilder) -> RequestBuilder {
        if self.matches(url.as_str()) {
            if let Some(agent) = &self.agent {
                request = request.header(header::USER_AGENT, agent.0.clone());
            }
            if let Some(referer) = &self.referer {
                request = request.header(header::REFERER, referer.clone());
            }
            if let Some(cookie) = &self.cookie {
                request = request.header(header::COOKIE, cookie.clone());
            }
        }
        request
    }
}
impl fmt::Debug for BrowserRequestContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BrowserRequestContext([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_is_confined_to_one_url_and_never_exposes_secrets() {
        let ctx = BrowserRequestContext::new(
            "https://example.test/a?q=one",
            Some("TestBrowser"),
            Some("https://example.test/"),
            Some("sid=secret"),
        )
        .unwrap();
        assert!(ctx.matches("https://example.test/a?q=one#ignored"));
        for other in [
            "https://example.test/a?q=two",
            "https://example.test/b",
            "https://example.test:444/a?q=one",
            "http://example.test/a?q=one",
            "https://other.test/a?q=one",
        ] {
            assert!(!ctx.matches(other));
        }
        assert!(!format!("{ctx:?}").contains("secret"));
    }
}
