//! Nonredirecting range admission for a user-approved query renewal.

use super::{
    Error, RangeClient, Response, StatusCode, Url, full_response, parse_url, read_strong_etag,
};
use crate::protocol::framing::is_strong_etag;

pub enum RenewalBody {
    Range(Response),
    Full(Response),
}

/// A changed query on the same normalized HTTP origin and resource path.
/// This scopes the sampling policy; it does not prove byte equality.
pub struct RenewedQuery(Url);

impl RenewedQuery {
    pub fn between(old: &str, new: &str) -> Option<Self> {
        let (old, new) = (parse_url(old).ok()?, parse_url(new).ok()?);
        (old.origin() == new.origin() && old.path() == new.path() && old.query() != new.query())
            .then_some(Self(new))
    }

    /// Do not send the old URL's ETag. Learn the new representation's validator
    /// from the very response that will supply the overlap and remaining bytes.
    pub fn tail(&self, client: &RangeClient, start: u64, total: u64) -> Result<RenewalBody, Error> {
        self.fetch(client, start, None, None, total)
    }

    /// Reopen the overlap only with the validator of the preceding sample.
    pub fn pinned_tail(
        &self,
        client: &RangeClient,
        start: u64,
        etag: &str,
        total: u64,
    ) -> Result<RenewalBody, Error> {
        self.fetch(client, start, None, Some(etag), total)
    }

    /// Pin the initial sample to the representation of the admitted tail.
    pub fn prefix(
        &self,
        client: &RangeClient,
        length: u64,
        etag: &str,
        total: u64,
    ) -> Result<RenewalBody, Error> {
        let end = length.checked_sub(1).ok_or(Error::InvalidFraming)?;
        self.fetch(client, 0, Some(end), Some(etag), total)
    }

    /// Sample an exact retained extent, optionally pinned to the new
    /// validator learned from an earlier sample. Retain an admitted full 200.
    pub fn sample(
        &self,
        client: &RangeClient,
        range: std::ops::Range<u64>,
        expected: Option<&str>,
        total: u64,
    ) -> Result<RenewalBody, Error> {
        let end = range.end.checked_sub(1).ok_or(Error::InvalidFraming)?;
        self.fetch(client, range.start, Some(end), expected, total)
    }

    fn fetch(
        &self,
        client: &RangeClient,
        start: u64,
        end: Option<u64>,
        expected: Option<&str>,
        total: u64,
    ) -> Result<RenewalBody, Error> {
        request_body(client, self.0.clone(), start, end, expected, total)
    }
}

impl RangeClient {
    /// Bounded request for an exact recorded URL. Return an admitted full body
    /// instead of throwing it away on servers without range support.
    pub fn get_bounded_or_full(
        &self,
        url: &str,
        range: std::ops::Range<u64>,
        etag: &str,
        total: u64,
    ) -> Result<RenewalBody, Error> {
        let end = range.end.checked_sub(1).ok_or(Error::InvalidFraming)?;
        request_body(
            self,
            parse_url(url)?,
            range.start,
            Some(end),
            Some(etag),
            total,
        )
    }
}

fn request_body(
    client: &RangeClient,
    url: Url,
    start: u64,
    end: Option<u64>,
    expected: Option<&str>,
    total: u64,
) -> Result<RenewalBody, Error> {
    if start >= total
        || end.is_some_and(|e| e < start || e >= total)
        || expected.is_some_and(|tag| !is_strong_etag(tag))
    {
        return Err(Error::InvalidFraming);
    }
    let (inner, authenticated) = client.request(url, start, end, expected)?;
    if inner.status() == StatusCode::OK {
        return full_response(inner, false, client.credentials.as_ref(), authenticated)
            .map(RenewalBody::Full);
    }
    if inner.status() != StatusCode::PARTIAL_CONTENT {
        return Err(super::response_status(&inner));
    }
    let tag = match expected {
        Some(value) => value,
        None => read_strong_etag(inner.headers())?,
    }
    .to_owned();
    client
        .partial_response(inner, authenticated, start, end, &tag, total)
        .map(RenewalBody::Range)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renewal_is_limited_to_a_query_change_on_the_same_origin_and_path() {
        let old = "https://example.test:443/file?token=old";
        assert!(RenewedQuery::between(old, "https://EXAMPLE.test/file?token=new").is_some());
        for other in [
            "https://example.test/file?token=old#fragment",
            "https://example.test/other?token=new",
            "http://example.test/file?token=new",
            "https://example.test:444/file?token=new",
            "https://cdn.test/file?token=new",
            "https://user@example.test/file?token=new",
        ] {
            assert!(RenewedQuery::between(old, other).is_none());
        }
    }
}
