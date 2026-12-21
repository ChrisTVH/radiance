use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{
    Method, StatusCode, Url,
    blocking::{Client, ClientBuilder, RequestBuilder, Response as HttpResponse},
    header,
    redirect::Policy,
};

use crate::{
    auth::SiteCredentials,
    error::{Error, request_error, response_status},
    protocol::{
        filename::response_filename,
        framing::{
            body_length, identity_body_length, is_strong_etag, read_strong_etag, validate_range,
        },
        url::{MAX_REDIRECTS, parse_url, redirect_allowed},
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
    get_with_credentials(url, user_agent, None)
}

pub fn get_with_credentials(
    url: &str,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
) -> Result<Response, Error> {
    let url = parse_url(url)?;
    get_using(
        url,
        client_builder().user_agent(user_agent.0.clone()),
        credentials,
    )
}

/// Read a server-supplied filename using HEAD only. Background calls use
/// this anonymous entry point and never request credentials.
pub fn probe_filename(url: &str, user_agent: &UserAgent) -> Result<Option<String>, Error> {
    probe_filename_with_credentials(url, user_agent, None)
}

pub fn probe_filename_with_credentials(
    url: &str,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
) -> Result<Option<String>, Error> {
    const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
    probe_using(
        parse_url(url)?,
        client_builder()
            .connect_timeout(PROBE_TIMEOUT)
            .timeout(PROBE_TIMEOUT)
            .user_agent(user_agent.0.clone()),
        credentials,
    )
}

fn probe_using(
    url: Url,
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<Option<String>, Error> {
    let (response, _, _) = request_following(Method::HEAD, url, builder, credentials)?;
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

fn request_following(
    method: Method,
    url: Url,
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<(HttpResponse, bool, bool), Error> {
    let state = Arc::new(Mutex::new(RedirectState::default()));
    let policy_state = Arc::clone(&state);
    let client = builder
        .redirect(Policy::custom(move |attempt| {
            let Ok(mut state) = policy_state.lock() else {
                return attempt.error("redirect unavailable");
            };
            if state.hops >= MAX_REDIRECTS || !redirect_allowed(attempt.previous(), attempt.url()) {
                return attempt.error("redirect rejected");
            }
            state.hops += 1;
            if state.authenticated {
                // Stop this request before reqwest sends any headers. The
                // caller may start a fresh anonymous request to this target.
                state.anonymous_target = Some(attempt.url().clone());
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|_| Error::ClientSetup)?;
    let make_request = |url| {
        client
            .request(method.clone(), url)
            .header(header::ACCEPT_ENCODING, "identity")
    };
    let (response, authenticated) = send_with_basic(url, make_request, credentials, || {
        state
            .lock()
            .map_err(|_| Error::RequestFailed)?
            .authenticated = true;
        Ok(())
    })?;
    let target = {
        let mut state = state.lock().map_err(|_| Error::RequestFailed)?;
        state.authenticated = false;
        state.anonymous_target.take()
    };
    let (response, authenticated) = if let Some(target) = target {
        // A public CDN response does not prove the credential was accepted.
        // Do not carry Authorization or try any further Basic challenge here.
        drop(response);
        (make_request(target).send().map_err(request_error)?, false)
    } else {
        (response, authenticated)
    };
    let redirected = state.lock().map_err(|_| Error::RequestFailed)?.hops != 0;
    Ok((response, redirected, authenticated))
}

#[derive(Default)]
struct RedirectState {
    authenticated: bool,
    anonymous_target: Option<Url>,
    hops: usize,
}

fn send_with_basic(
    url: Url,
    request: impl Fn(Url) -> RequestBuilder,
    credentials: Option<&SiteCredentials>,
    before_retry: impl FnOnce() -> Result<(), Error>,
) -> Result<(HttpResponse, bool), Error> {
    let response = request(url).send().map_err(request_error)?;
    let Some((username, password)) = credentials.and_then(|value| value.matching(&response)) else {
        return Ok((response, false));
    };
    // The challenge may come from a permitted anonymous redirect. Retry only
    // that exact URL; the client's redirect policy never forwards credentials.
    let url = response.url().clone();
    drop(response);
    before_retry()?;
    request(url)
        .basic_auth(username, Some(password))
        .send()
        .map(|response| (response, true))
        .map_err(request_error)
}

fn get_using(
    url: Url,
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<Response, Error> {
    let (inner, redirected, authenticated) =
        request_following(Method::GET, url, builder, credentials)?;
    if inner.status() != StatusCode::OK {
        return Err(response_status(&inner));
    }
    let total = body_length(inner.headers())?;
    let filename = response_filename(inner.headers());
    let strong_etag = if redirected {
        None
    } else {
        read_strong_etag(inner.headers()).ok().map(str::to_owned)
    };
    if let Some(credentials) = credentials {
        credentials.mark_download_access(authenticated);
    }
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
    get_range_with_credentials(url, offset, strong_etag, expected_total, user_agent, None)
}

pub fn get_range_with_credentials(
    url: &str,
    offset: u64,
    strong_etag: &str,
    expected_total: u64,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
) -> Result<Response, Error> {
    let url = parse_url(url)?;
    if offset >= expected_total || !is_strong_etag(strong_etag) {
        return Err(Error::InvalidFraming);
    }
    RangeClient::with_credentials(user_agent, credentials)?.fetch(
        url,
        offset,
        None,
        strong_etag,
        expected_total,
    )
}

/// A reusable HTTP client for validated, non-redirecting range requests.
pub struct RangeClient {
    client: Client,
    credentials: Option<SiteCredentials>,
}

impl RangeClient {
    pub fn new() -> Result<Self, Error> {
        Self::with_user_agent(&UserAgent::default())
    }

    pub fn with_user_agent(user_agent: &UserAgent) -> Result<Self, Error> {
        Self::with_credentials(user_agent, None)
    }

    pub fn with_credentials(
        user_agent: &UserAgent,
        credentials: Option<&SiteCredentials>,
    ) -> Result<Self, Error> {
        range_client_using(
            client_builder().user_agent(user_agent.0.clone()),
            credentials,
        )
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
        let (inner, authenticated) = send_with_basic(
            url,
            |url| {
                self.client
                    .get(url)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .header(header::RANGE, &range)
                    .header(header::IF_RANGE, etag)
            },
            self.credentials.as_ref(),
            || Ok(()),
        )?;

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
        if let Some(credentials) = &self.credentials {
            credentials.mark_download_access(authenticated);
        }
        Ok(Response::range(
            inner,
            remaining,
            etag.to_owned(),
            length.is_some(),
        ))
    }
}

fn range_client_using(
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<RangeClient, Error> {
    let client = builder
        .redirect(Policy::none())
        .build()
        .map_err(|_| Error::ClientSetup)?;
    Ok(RangeClient {
        client,
        credentials: credentials.cloned(),
    })
}

#[cfg(test)]
mod tls_tests;
