use reqwest::header::{self, HeaderMap};

use crate::error::Error;

use super::url::parse_url;

/// Suggest a single local file name from the last URL path segment.
/// Query parameters and fragments do not participate in naming.
pub fn suggested_filename(url: &str) -> Result<String, Error> {
    let url = parse_url(url)?;
    Ok(url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .and_then(decode_filename)
        .unwrap_or_else(|| "download".to_owned()))
}

fn decode_filename(segment: &str) -> Option<String> {
    // A percent-encoded byte occupies at most three bytes of input.
    if segment.len() > 3 * 255 {
        return None;
    }
    let mut bytes = segment.bytes();
    let mut decoded = Vec::with_capacity(segment.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = (bytes.next()? as char).to_digit(16)? as u8;
            let low = (bytes.next()? as char).to_digit(16)? as u8;
            decoded.push(high << 4 | low);
        } else {
            decoded.push(byte);
        }
    }
    safe_filename(String::from_utf8(decoded).ok()?)
}

fn safe_filename(name: String) -> Option<String> {
    if name.is_empty()
        || name.trim() != name
        || name.starts_with('.')
        || name.len() > 255
        || matches!(name.as_str(), "~" | "|")
        || name.chars().any(|ch| {
            ch.is_control()
                || matches!(ch, '/' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(name)
}

pub(crate) fn response_filename(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(header::CONTENT_DISPOSITION).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    // Some servers send a quoted UTF-8 filename instead of filename*.
    // Accept valid UTF-8 only and apply the same single-component checks.
    disposition_filename(std::str::from_utf8(first.as_bytes()).ok()?)
}

// Honor the UTF-8 extended parameter first; malformed hints never fail a transfer.
fn disposition_filename(header: &str) -> Option<String> {
    let (kind, mut input) = header.split_once(';')?;
    if !is_token(kind.trim()) {
        return None;
    }
    let (mut regular, mut extended) = (None, None);
    loop {
        let (key, rest) = input.split_once('=')?;
        let key = key.trim();
        if !is_token(key) {
            return None;
        }
        let rest = rest.trim_start();
        let (value, tail, quoted) = if let Some(rest) = rest.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = rest.char_indices();
            let end = loop {
                match chars.next()? {
                    (index, '"') => break index + 1,
                    (_, '\\') => {
                        let (_, escaped) = chars.next()?;
                        if escaped != '"' && escaped != '\\' {
                            value.push('\\');
                        }
                        value.push(escaped);
                    }
                    (_, ch) => value.push(ch),
                }
            };
            (value, rest[end..].trim_start(), true)
        } else {
            let end = rest.find(';').unwrap_or(rest.len());
            let value = rest[..end].trim_end();
            if !is_token(value) {
                return None;
            }
            (value.to_owned(), &rest[end..], false)
        };
        if key.eq_ignore_ascii_case("filename") {
            if regular.replace(value).is_some() {
                return None;
            }
        } else if key.eq_ignore_ascii_case("filename*")
            && (quoted || extended.replace(value).is_some())
        {
            return None;
        }
        if tail.is_empty() {
            break;
        }
        input = tail.strip_prefix(';')?;
    }
    extended
        .and_then(|value| {
            let (charset, next) = value.split_once('\'')?;
            let (_, encoded) = next.split_once('\'')?;
            charset.eq_ignore_ascii_case("utf-8").then_some(())?;
            decode_filename(encoded)
        })
        .or_else(|| regular.and_then(safe_filename))
}

fn is_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn disposition_names_prefer_utf8_and_reject_unsafe_or_ambiguous_hints() {
        assert_eq!(
            disposition_filename(
                "attachment; filename=\"other.zip\"; FILENAME*=UTF-8'es'caf%C3%A9.zip"
            ),
            Some("café.zip".into())
        );
        assert_eq!(
            disposition_filename("attachment; filename=\"part; 1.zip\""),
            Some("part; 1.zip".into())
        );
        for header in [
            "attachment; filename=\"../outside.zip\"",
            "attachment; filename=\"folder\\outside.zip\"",
            "attachment; filename*=UTF-8''..%2Foutside.zip",
            "attachment; filename=.profile",
            "attachment; filename=first; filename=second",
            "attachment; filename=\"unclosed",
        ] {
            assert_eq!(disposition_filename(header), None, "{header}");
        }
    }

    #[test]
    fn accepts_a_single_valid_utf8_disposition_and_ignores_duplicates() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_bytes("attachment; filename=\"café.zip\"".as_bytes()).unwrap(),
        );
        assert_eq!(response_filename(&headers).as_deref(), Some("café.zip"));
        headers.append(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=other"),
        );
        assert_eq!(response_filename(&headers), None);
    }

    #[test]
    fn derives_safe_names_without_query_strings() {
        assert_eq!(
            suggested_filename("https://example.test/dir/caf%C3%A9%20+1.zip?token=private#skip"),
            Ok("café +1.zip".to_owned())
        );
        for path in [
            "",
            "dir/",
            "one%2Ftwo",
            "one%5ctwo",
            "%00file",
            "%2e%2e",
            "%FF",
        ] {
            assert_eq!(
                suggested_filename(&format!("https://example.test/{path}")),
                Ok("download".to_owned())
            );
        }
        for url in [
            "ftp://example.test/file",
            "https://a:pass@example.test/file",
            "not a URL",
        ] {
            assert_eq!(suggested_filename(url), Err(Error::InvalidUrl));
        }
    }
}
