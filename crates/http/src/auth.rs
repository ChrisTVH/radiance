use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use reqwest::{StatusCode, Url, blocking::Response, header};

const MAX_AUTH_HEADER_BYTES: usize = 16 * 1024;
const MAX_REALM_BYTES: usize = 512;
const MAX_BASIC_PARAMS: usize = 32;
const MAX_USERNAME_BYTES: usize = 512;
const MAX_PASSWORD_BYTES: usize = 4096;

/// One validated HTTPS Basic protection space. No URL query or fragment is retained.
#[derive(Clone, Eq, PartialEq)]
pub struct BasicChallenge {
    origin: String,
    directory: String,
    realm: String,
}

impl BasicChallenge {
    /// Validate scope metadata for an HTTPS request. Constructing it does not
    /// authorize sending credentials: each request still needs a server's
    /// fresh, matching 401 Basic challenge.
    pub fn from_https_request(url: &str, realm: &str) -> Option<Self> {
        Self::from_url(&crate::protocol::url::parse_url(url).ok()?, realm)
    }

    fn from_url(url: &Url, realm: &str) -> Option<Self> {
        if url.scheme() != "https" || !safe_request_path(url.path()) || !safe_realm(realm) {
            return None;
        }
        let directory_end = url.path().rfind('/')? + 1;
        Some(Self {
            origin: url.origin().ascii_serialization(),
            directory: url.path()[..directory_end].to_owned(),
            realm: realm.to_owned(),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    pub fn realm(&self) -> &str {
        &self.realm
    }

    /// Direct URL matching for finding a candidate, not permission to send it.
    pub fn matches_url(&self, url: &str) -> bool {
        crate::protocol::url::parse_url(url).is_ok_and(|url| self.includes(&url))
    }

    fn includes(&self, url: &Url) -> bool {
        url.scheme() == "https"
            && url.origin().ascii_serialization() == self.origin
            && safe_request_path(url.path())
            && url.path().starts_with(&self.directory)
    }
}

impl fmt::Debug for BasicChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BasicChallenge([redacted])")
    }
}

/// An in-memory candidate. Each request must first receive a fresh matching
/// Basic challenge before these credentials are sent.
#[derive(Clone)]
pub struct SiteCredentials {
    challenge: BasicChallenge,
    secret: Arc<Secret>,
    access: Option<Arc<AtomicU8>>,
}

struct Secret {
    username: String,
    password: String,
}

impl SiteCredentials {
    pub fn new(challenge: BasicChallenge, username: String, password: String) -> Option<Self> {
        if username.is_empty()
            || username.len() > MAX_USERNAME_BYTES
            || username.contains(':')
            || username.chars().any(char::is_control)
            || password.len() > MAX_PASSWORD_BYTES
            || password.chars().any(char::is_control)
        {
            return None;
        }
        Some(Self {
            challenge,
            secret: Arc::new(Secret { username, password }),
            access: None,
        })
    }

    pub fn challenge(&self) -> &BasicChallenge {
        &self.challenge
    }

    /// Track download access and credential acceptance only for this attempt.
    /// The original candidate and later attempts are not marked.
    pub fn for_attempt(&self) -> Self {
        Self {
            access: Some(Arc::new(AtomicU8::new(0))),
            ..self.clone()
        }
    }

    /// Whether a validated successful GET/range response was received.
    /// A public response proves access, not that the password was accepted.
    pub fn has_download_access(&self) -> bool {
        self.access_rank() >= 1
    }

    pub fn was_accepted(&self) -> bool {
        self.access_rank() >= 2
    }

    fn access_rank(&self) -> u8 {
        self.access
            .as_ref()
            .map_or(0, |rank| rank.load(Ordering::Acquire))
    }

    pub(crate) fn mark_download_access(&self, authenticated: bool) {
        if let Some(rank) = &self.access {
            rank.fetch_max(if authenticated { 2 } else { 1 }, Ordering::Release);
        }
    }

    pub(crate) fn matching(&self, response: &Response) -> Option<(&str, &str)> {
        let observed = challenge(response)?;
        (observed.realm == self.challenge.realm && self.challenge.includes(response.url()))
            .then_some((&self.secret.username, &self.secret.password))
    }
}

impl fmt::Debug for SiteCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SiteCredentials([redacted])")
    }
}

pub(crate) fn challenge(response: &Response) -> Option<BasicChallenge> {
    if response.status() != StatusCode::UNAUTHORIZED {
        return None;
    }
    let values = response.headers().get_all(header::WWW_AUTHENTICATE);
    let realm = basic_realm(values.iter().map(header::HeaderValue::as_bytes))?;
    BasicChallenge::from_url(response.url(), &realm)
}

// Credentials do not use path scopes with ambiguous separator or decoding
// semantics. Percent-encoded ordinary characters (e.g. spaces) remain usable.
fn safe_request_path(path: &str) -> bool {
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        let decoded = if byte == b'%' {
            let Some(high) = bytes
                .next()
                .and_then(|digit| char::from(digit).to_digit(16))
            else {
                return false;
            };
            let Some(low) = bytes
                .next()
                .and_then(|digit| char::from(digit).to_digit(16))
            else {
                return false;
            };
            let value = (high << 4 | low) as u8;
            if value == b'/' {
                return false;
            }
            value
        } else {
            byte
        };
        if decoded.is_ascii_control() || matches!(decoded, b'\\' | b'%' | b';') {
            return false;
        }
    }
    true
}

fn safe_realm(realm: &str) -> bool {
    // Keep the received UTF-8 spelling for exact scope comparisons. The
    // label must not contain line breaks or change surrounding text direction.
    realm.len() <= MAX_REALM_BYTES
        && !realm.chars().any(|ch| {
            ch.is_control()
                || matches!(
                    ch,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
}

fn auth_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte)
}

fn leading_token(input: &str) -> (&str, &str) {
    let end = input
        .bytes()
        .position(|byte| !auth_token(byte))
        .unwrap_or(input.len());
    input.split_at(end)
}

fn basic_realm<'a>(fields: impl IntoIterator<Item = &'a [u8]>) -> Option<String> {
    let mut remaining = MAX_AUTH_HEADER_BYTES;
    let mut found = false;
    let mut in_basic = false;
    let mut realm = None;
    let mut keys = Vec::new();
    for field in fields {
        remaining = remaining.checked_sub(field.len().max(1))?;
        let field = std::str::from_utf8(field).ok()?;
        for part in comma_parts(field)? {
            let part = part.trim_matches([' ', '\t']);
            if part.is_empty() {
                continue;
            }
            let (token, trailing) = leading_token(part);
            let rest = trailing.trim_start_matches([' ', '\t']);
            if token.is_empty() {
                return None;
            }
            if let Some(value) = rest.strip_prefix('=') {
                if in_basic {
                    read_param(token, value, &mut keys, &mut realm)?;
                }
            } else {
                in_basic = token.eq_ignore_ascii_case("Basic") && trailing.len() > rest.len();
                if in_basic {
                    if found {
                        return None;
                    }
                    found = true;
                    let (key, value) = leading_token(rest);
                    read_param(
                        key,
                        value.trim_start_matches([' ', '\t']).strip_prefix('=')?,
                        &mut keys,
                        &mut realm,
                    )?;
                }
            }
        }
    }
    realm
}

fn read_param<'a>(
    key: &'a str,
    value: &str,
    keys: &mut Vec<&'a str>,
    realm: &mut Option<String>,
) -> Option<()> {
    if key.is_empty()
        || keys.len() == MAX_BASIC_PARAMS
        || keys.iter().any(|seen| seen.eq_ignore_ascii_case(key))
    {
        return None;
    }
    let value = value.trim_start_matches([' ', '\t']);
    let mut result = String::new();
    if let Some(quoted) = value.strip_prefix('"') {
        let quoted = quoted.strip_suffix('"')?;
        let mut chars = quoted.chars();
        while let Some(ch) = chars.next() {
            let ch = match ch {
                '\\' => chars.next()?,
                '"' => return None,
                other => other,
            };
            if ch.is_control() && ch != '\t' {
                return None;
            }
            result.push(ch);
        }
    } else if !value.is_empty() && value.bytes().all(auth_token) {
        result.push_str(value);
    } else {
        return None;
    }
    keys.push(key);
    if key.eq_ignore_ascii_case("realm") {
        safe_realm(&result).then_some(())?;
        *realm = Some(result);
    }
    Some(())
}

fn comma_parts(field: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, byte) in field.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else {
            match byte {
                b'\\' if quoted => escaped = true,
                b'"' => quoted = !quoted,
                b',' if !quoted => {
                    parts.push(&field[start..index]);
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    if !quoted && !escaped {
        parts.push(&field[start..]);
        Some(parts)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_an_explicit_unambiguous_basic_realm() {
        let parse = |value: &str| basic_realm([value.as_bytes()]);
        assert_eq!(
            parse(r#"Basic realm="Books, Vol. 1", charset="UTF-8""#).as_deref(),
            Some("Books, Vol. 1")
        );
        assert_eq!(
            parse(r#"Bearer realm="token", bAsIc realm="Catalog", Digest realm="digest""#)
                .as_deref(),
            Some("Catalog")
        );
        assert_eq!(
            parse(r#"Basic charset=UTF-8, realm=Catalog"#).as_deref(),
            Some("Catalog")
        );
        assert_eq!(
            parse(r#"Basic realm="A \"quote\"""#).as_deref(),
            Some("A \"quote\"")
        );
        assert_eq!(
            parse(r#"Basic realm="Biblioteca privada · Edición", charset="UTF-8""#).as_deref(),
            Some("Biblioteca privada · Edición")
        );
        let fields = [
            b"Digest realm=Books, nonce=123".as_slice(),
            b"Basic realm=Catalog",
        ];
        assert_eq!(basic_realm(fields).as_deref(), Some("Catalog"));
        for value in [
            r#"Digest realm="Basic", nonce=123"#,
            r#"Bearer realm="Basic realm=Catalog""#,
            r#"Basic charset=UTF-8"#,
            r#"Basic realm="One", Basic realm="Two""#,
            r#"Basic realm="One", realm="Two""#,
            r#"Basic realm=Library, charset="UTF-8", Charset="UTF-8""#,
            r#"Basic realm=Library, charset=UTF 8"#,
            "Basic realm=\"One\u{2028}Two\"",
        ] {
            assert_eq!(parse(value), None, "{value}");
        }
    }

    #[test]
    fn scopes_candidates_to_origin_port_directory_and_segments() {
        assert!(BasicChallenge::from_https_request("http://books.example", "Library").is_none());
        assert!(
            BasicChallenge::from_https_request("https://books.example", "Library\nHidden")
                .is_none()
        );
        let challenge = BasicChallenge::from_https_request(
            "https://books.example:8443/books/catalog?version=1",
            "Library",
        )
        .unwrap();
        assert!(challenge.matches_url("https://books.example:8443/books/a.pdf?version=2"));
        assert!(challenge.matches_url("https://BOOKS.example:8443/books/a/b.pdf"));
        for url in [
            "http://books.example:8443/books/a.pdf",
            "https://books.example/books/a.pdf",
            "https://files.example:8443/books/a.pdf",
            "https://books.example:8443/bookshelf/a.pdf",
        ] {
            assert!(!challenge.matches_url(url));
        }
        let value =
            SiteCredentials::new(challenge, "test reader".into(), "test pass".into()).unwrap();
        assert_eq!(format!("{value:?}"), "SiteCredentials([redacted])");
    }
}
