use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use reqwest::{
    StatusCode, Url,
    blocking::{Client, ClientBuilder},
    header,
    redirect::Policy,
};

use crate::{
    error::{Error, request_error, response_status},
    protocol::{
        filename::response_filename,
        framing::{
            body_length, identity_body_length, is_strong_etag, read_strong_etag, validate_range,
        },
        url::{parse_url, redirect_allowed},
    },
    response::Response,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Artifact version, or `dev` for an unversioned development build.
pub const BUILD_VERSION: &str = env!("RADIANCE_EMBEDDED_VERSION");

/// HTTP identification used when no custom value is configured.
pub const DEFAULT_USER_AGENT: &str = concat!("Radiance/", env!("RADIANCE_EMBEDDED_VERSION"));
pub const MAX_USER_AGENT_BYTES: usize = 512;

/// A validated User-Agent. No other request headers can be set through it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserAgent(header::HeaderValue);

impl Default for UserAgent {
    fn default() -> Self {
        Self(header::HeaderValue::from_static(DEFAULT_USER_AGENT))
    }
}

impl UserAgent {
    /// Empty or space-only input selects the default. Reject control characters,
    /// non-ASCII text and overlong values before trimming surrounding spaces.
    pub fn parse(input: &str) -> Option<Self> {
        if input.len() > MAX_USER_AGENT_BYTES
            || !input.bytes().all(|byte| (b' '..=b'~').contains(&byte))
        {
            return None;
        }
        let input = input.trim();
        if input.is_empty() {
            Some(Self::default())
        } else {
            header::HeaderValue::from_str(input).ok().map(Self)
        }
    }
}

/// Open a full transfer. Ranged retrieval is not implicit: a partial response
/// is always rejected here.
pub fn get(url: &str) -> Result<Response, Error> {
    get_with_user_agent(url, &UserAgent::default())
}

pub fn get_with_user_agent(url: &str, user_agent: &UserAgent) -> Result<Response, Error> {
    let url = parse_url(url)?;
    get_using(url, client_builder().user_agent(user_agent.0.clone()))
}

/// Read a server-supplied filename using HEAD only. A response without a valid
/// Content-Disposition filename has no hint; no transfer is started.
pub fn probe_filename(url: &str, user_agent: &UserAgent) -> Result<Option<String>, Error> {
    const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
    let url = parse_url(url)?;
    let client = client_builder()
        .connect_timeout(PROBE_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .user_agent(user_agent.0.clone())
        .redirect(Policy::custom(|attempt| {
            if redirect_allowed(attempt.previous(), attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("redirect rejected")
            }
        }))
        .build()
        .map_err(|_| Error::ClientSetup)?;
    let response = client
        .head(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .map_err(request_error)?;
    if response.status() != StatusCode::OK {
        return Err(response_status(&response));
    }
    Ok(response_filename(response.headers()))
}

fn client_builder() -> ClientBuilder {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(IO_TIMEOUT)
        .no_proxy()
        .referer(false)
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
}

fn get_using(url: Url, builder: ClientBuilder) -> Result<Response, Error> {
    let redirected = Arc::new(AtomicBool::new(false));
    let saw_redirect = Arc::clone(&redirected);
    let client = builder
        .redirect(Policy::custom(move |attempt| {
            if redirect_allowed(attempt.previous(), attempt.url()) {
                saw_redirect.store(true, Ordering::Relaxed);
                attempt.follow()
            } else {
                attempt.error("redirect rejected")
            }
        }))
        .build()
        .map_err(|_| Error::ClientSetup)?;
    let inner = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .map_err(request_error)?;

    if inner.status() != StatusCode::OK {
        return Err(response_status(&inner));
    }
    let total = body_length(inner.headers())?;
    let filename = response_filename(inner.headers());
    let strong_etag = if redirected.load(Ordering::Relaxed) {
        None
    } else {
        read_strong_etag(inner.headers()).ok().map(str::to_owned)
    };
    Ok(Response::full(inner, total, filename, strong_etag))
}

/// Fetch the exact remainder of the same identity-coded representation.
/// The validator and total must come from a full response at this exact URL.
pub fn get_range(
    url: &str,
    offset: u64,
    strong_etag: &str,
    expected_total: u64,
) -> Result<Response, Error> {
    get_range_with_user_agent(
        url,
        offset,
        strong_etag,
        expected_total,
        &UserAgent::default(),
    )
}

pub fn get_range_with_user_agent(
    url: &str,
    offset: u64,
    strong_etag: &str,
    expected_total: u64,
    user_agent: &UserAgent,
) -> Result<Response, Error> {
    let url = parse_url(url)?;
    if offset >= expected_total || !is_strong_etag(strong_etag) {
        return Err(Error::InvalidFraming);
    }
    RangeClient::with_user_agent(user_agent)?.fetch(url, offset, None, strong_etag, expected_total)
}

/// A reusable HTTP client for validated, non-redirecting range requests.
pub struct RangeClient(Client);

impl RangeClient {
    pub fn new() -> Result<Self, Error> {
        Self::with_user_agent(&UserAgent::default())
    }

    pub fn with_user_agent(user_agent: &UserAgent) -> Result<Self, Error> {
        client_builder()
            .user_agent(user_agent.0.clone())
            .redirect(Policy::none())
            .build()
            .map(Self)
            .map_err(|_| Error::ClientSetup)
    }

    /// Fetch one inclusive span from a representation already validated at this URL.
    pub fn get_bounded(
        &self,
        url: &str,
        start: u64,
        end: u64,
        etag: &str,
        total: u64,
    ) -> Result<Response, Error> {
        let url = parse_url(url)?;
        if start > end || end >= total || !is_strong_etag(etag) {
            return Err(Error::InvalidFraming);
        }
        self.fetch(url, start, Some(end), etag, total)
    }

    fn fetch(
        &self,
        url: Url,
        start: u64,
        end: Option<u64>,
        etag: &str,
        total: u64,
    ) -> Result<Response, Error> {
        let range = match end {
            Some(end) => format!("bytes={start}-{end}"),
            None => format!("bytes={start}-"),
        };
        let inner = self
            .0
            .get(url)
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::RANGE, range)
            .header(header::IF_RANGE, etag)
            .send()
            .map_err(request_error)?;

        if inner.status() != StatusCode::PARTIAL_CONTENT {
            return Err(response_status(&inner));
        }
        let length = identity_body_length(inner.headers())?;
        let remaining = validate_range(
            inner.headers(),
            start..=end.unwrap_or(total - 1),
            etag,
            total,
            length,
        )?;
        Ok(Response::range(
            inner,
            remaining,
            etag.to_owned(),
            length.is_some(),
        ))
    }
}

#[cfg(test)]
mod tls_tests;
