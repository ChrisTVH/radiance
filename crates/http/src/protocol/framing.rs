use reqwest::header::{self, HeaderMap, HeaderName};

use crate::error::Error;

pub(crate) fn is_strong_etag(value: &str) -> bool {
    // An unusable validator must not fail an otherwise valid full transfer
    // when its checkpoint is serialized. Discard it instead.
    if value.len() > 64 * 1024 {
        return false;
    }
    // Use the portable ASCII subset of opaque-tag; never normalize the tag.
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .is_some_and(|opaque| {
            opaque
                .bytes()
                .all(|byte| byte == 0x21 || (0x23..=0x7e).contains(&byte))
        })
}

pub(crate) fn read_strong_etag(headers: &HeaderMap) -> Result<&str, Error> {
    single_header(headers, header::ETAG)?
        .filter(|tag| is_strong_etag(tag))
        .ok_or(Error::InvalidFraming)
}

pub(crate) fn validate_range(
    headers: &HeaderMap,
    expected_span: std::ops::RangeInclusive<u64>,
    strong_etag: &str,
    expected_total: u64,
    length: Option<u64>,
) -> Result<u64, Error> {
    if single_header(headers, header::CONTENT_TYPE)?.is_some_and(|content_type| {
        content_type.split(';').next().is_some_and(|media_type| {
            media_type
                .trim()
                .eq_ignore_ascii_case("multipart/byteranges")
        })
    }) {
        return Err(Error::InvalidFraming);
    }
    let raw = single_header(headers, header::CONTENT_RANGE)?.ok_or(Error::InvalidFraming)?;
    let (unit, span) = raw.split_once(' ').ok_or(Error::InvalidFraming)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return Err(Error::InvalidFraming);
    }
    let (range, total) = span.split_once('/').ok_or(Error::InvalidFraming)?;
    let (start, end) = range.split_once('-').ok_or(Error::InvalidFraming)?;
    let (start, end, total) = (decimal(start)?, decimal(end)?, decimal(total)?);
    if end < start || end >= total {
        return Err(Error::InvalidFraming);
    }
    let tag = read_strong_etag(headers)?;
    if tag != strong_etag || total != expected_total {
        return Err(Error::RepresentationChanged);
    }
    if (start..=end) != expected_span {
        return Err(Error::InvalidFraming);
    }
    let remaining = end - start + 1;
    if length.is_some_and(|length| length != remaining) {
        return Err(Error::InvalidFraming);
    }
    Ok(remaining)
}

fn decimal(value: &str) -> Result<u64, Error> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Error::InvalidFraming);
    }
    value.parse().map_err(|_| Error::InvalidFraming)
}

fn single_header(headers: &HeaderMap, name: HeaderName) -> Result<Option<&str>, Error> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value.to_str().map(Some).map_err(|_| Error::InvalidFraming),
        (Some(_), Some(_)) => Err(Error::InvalidFraming),
    }
}

// Inspect framing as exposed by reqwest; the HTTP parser may normalize framing
// before exposing headers (e.g. an ignored Content-Length with chunked framing).
pub(crate) fn body_length(headers: &HeaderMap) -> Result<Option<u64>, Error> {
    if headers.contains_key(header::CONTENT_RANGE) {
        return Err(Error::InvalidFraming);
    }
    identity_body_length(headers)
}

pub(crate) fn identity_body_length(headers: &HeaderMap) -> Result<Option<u64>, Error> {
    if single_header(headers, header::CONTENT_ENCODING)?
        .is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
    {
        return Err(Error::UnsupportedEncoding);
    }

    let length = single_header(headers, header::CONTENT_LENGTH)?;
    if let Some(encoding) = single_header(headers, header::TRANSFER_ENCODING)?
        && (length.is_some() || !encoding.eq_ignore_ascii_case("chunked"))
    {
        return Err(Error::InvalidFraming);
    }

    length.map(decimal).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn limits_resume_validators_to_the_journal_field_size() {
        let tag = |n: usize| format!("\"{}\"", "a".repeat(n - 2));
        assert!(is_strong_etag(&tag(64 * 1024)));
        assert!(!is_strong_etag(&tag(64 * 1024 + 1)));
    }

    #[test]
    fn rejects_duplicate_lengths_and_conflicting_transfer_encoding() {
        let mut headers = HeaderMap::new();
        headers.append(header::CONTENT_LENGTH, HeaderValue::from_static("7"));
        headers.append(header::CONTENT_LENGTH, HeaderValue::from_static("7"));
        assert_eq!(body_length(&headers), Err(Error::InvalidFraming));

        headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("7"));
        headers.insert(
            header::TRANSFER_ENCODING,
            HeaderValue::from_static("chunked"),
        );
        assert_eq!(body_length(&headers), Err(Error::InvalidFraming));
    }

    #[test]
    fn limits_lengths_to_decimal_u64() {
        let mut headers = HeaderMap::new();
        for value in ["", "+1", "1, 1", "18446744073709551616"] {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static(value));
            assert_eq!(body_length(&headers), Err(Error::InvalidFraming));
        }
    }
}
