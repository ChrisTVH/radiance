use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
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
    proxy::ProxyPolicy,
    response::Response,
};

mod browser_context;
mod renewal;
pub use browser_context::BrowserRequestContext;
pub use renewal::{RenewalBody, RenewedQuery};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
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
    get_with_proxy(url, user_agent, credentials, &ProxyPolicy::default())
}

pub fn get_with_proxy(
    url: &str,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
) -> Result<Response, Error> {
    get_with_browser_context(url, user_agent, credentials, proxy, None)
}

pub fn get_with_browser_context(
    url: &str,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
    browser: Option<&BrowserRequestContext>,
) -> Result<Response, Error> {
    let url = parse_url(url)?;
    get_using(
        url,
        || client_builder().user_agent(user_agent.0.clone()),
        credentials,
        proxy,
        browser,
    )
}

/// Issue one independent GET. No redirects, authentication challenge retry,
/// browser credentials, automatic protocol retry or metadata request.
pub fn get_once(url: &str, user_agent: &UserAgent, proxy: &ProxyPolicy) -> Result<Response, Error> {
    let url = parse_url(url)?;
    proxy.check(&url)?;
    let client = proxy
        .apply_for(
            client_builder()
                .user_agent(user_agent.0.clone())
                .retry(reqwest::retry::never())
                .redirect(Policy::none()),
            &url,
        )?
        .build()
        .map_err(|_| Error::ClientSetup)?;
    let inner = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .map_err(request_error)?;
    if inner.status() != StatusCode::OK {
        // A one-shot request cannot enter the credential challenge flow.
        return Err(if inner.status() == StatusCode::UNAUTHORIZED {
            Error::UnexpectedStatus(401)
        } else {
            response_status(&inner)
        });
    }
    let total = body_length(inner.headers())?;
    let filename = response_filename(inner.headers());
    // A validator describes bytes, not permission to request them again.
    Ok(Response::full(inner, total, filename, None))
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
    probe_filename_with_proxy(url, user_agent, credentials, &ProxyPolicy::default())
}

pub fn probe_filename_with_proxy(
    url: &str,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
) -> Result<Option<String>, Error> {
    probe_using(
        parse_url(url)?,
        || {
            client_builder()
                .connect_timeout(PROBE_TIMEOUT)
                .timeout(PROBE_TIMEOUT)
                .user_agent(user_agent.0.clone())
        },
        credentials,
        proxy,
    )
}

fn probe_using(
    url: Url,
    builder: impl FnMut() -> ClientBuilder,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
) -> Result<Option<String>, Error> {
    let (response, _, _) = request_following(
        Method::HEAD,
        url,
        builder,
        credentials,
        proxy,
        Some(Instant::now() + PROBE_TIMEOUT),
        None,
    )?;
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
    mut builder: impl FnMut() -> ClientBuilder,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
    deadline: Option<Instant>,
    browser: Option<&BrowserRequestContext>,
) -> Result<(HttpResponse, bool, bool), Error> {
    let state = Arc::new(Mutex::new(RedirectState::default()));
    let mut client = None;
    let mut target = url;
    let mut credentials = credentials;
    loop {
        remaining(deadline)?;
        proxy.check(&target)?;
        if client.is_none() || proxy.is_automatic() {
            client = Some(
                proxy
                    .apply_for(builder(), &target)?
                    .redirect(redirect_policy(Arc::clone(&state)))
                    .build()
                    .map_err(|_| Error::ClientSetup)?,
            );
        }
        let current = client.as_ref().ok_or(Error::ClientSetup)?;
        let make_request = |url: Url| {
            let request = current
                .request(method.clone(), url.clone())
                .header(header::ACCEPT_ENCODING, "identity");
            // Never add browser headers to a redirect hop, even back to the original URL.
            if let Some(browser) = browser.filter(|_| state.lock().is_ok_and(|s| s.hops == 0)) {
                browser.apply(&url, request)
            } else {
                request
            }
        };
        let (response, authenticated) =
            send_with_basic(target, make_request, credentials, deadline)?;
        let (next, redirected) = {
            let mut state = state.lock().map_err(|_| Error::RequestFailed)?;
            (state.target.take(), state.hops != 0)
        };
        let Some(next) = next else {
            return Ok((response, redirected, authenticated));
        };
        if authenticated {
            // Once an authenticated request redirects, continue anonymously.
            // A public CDN response does not prove that the secret worked.
            credentials = None;
        }
        target = next;
    }
}

fn redirect_policy(policy_state: Arc<Mutex<RedirectState>>) -> Policy {
    Policy::custom(move |attempt| {
        let Ok(mut state) = policy_state.lock() else {
            return attempt.error("redirect unavailable");
        };
        if state.hops >= MAX_REDIRECTS || !redirect_allowed(attempt.previous(), attempt.url()) {
            return attempt.error("redirect rejected");
        }
        state.hops += 1;
        // Recompute routing and Proxy-Authorization on each fresh request.
        state.target = Some(attempt.url().clone());
        attempt.stop()
    })
}

#[derive(Default)]
struct RedirectState {
    target: Option<Url>,
    hops: usize,
}

fn send_with_basic(
    url: Url,
    request: impl Fn(Url) -> RequestBuilder,
    credentials: Option<&SiteCredentials>,
    deadline: Option<Instant>,
) -> Result<(HttpResponse, bool), Error> {
    let send = |request: RequestBuilder| {
        let request = match remaining(deadline)? {
            Some(timeout) => request.timeout(timeout),
            None => request,
        };
        request.send().map_err(request_error)
    };
    let response = send(request(url))?;
    let Some((username, password)) = credentials.and_then(|value| value.matching(&response)) else {
        return Ok((response, false));
    };
    // The challenge may come from a permitted anonymous redirect. Retry only
    // that exact URL; redirect hops are always issued as fresh requests.
    let url = response.url().clone();
    drop(response);
    send(request(url).basic_auth(username, Some(password))).map(|response| (response, true))
}

// Keep HEAD probes within one budget across redirects and authentication retries.
// Full transfers retain their read-idle timeout and have no total duration cap.
fn remaining(deadline: Option<Instant>) -> Result<Option<Duration>, Error> {
    deadline
        .map(|limit| {
            limit
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .ok_or(Error::TimedOut)
        })
        .transpose()
}

fn get_using(
    url: Url,
    builder: impl FnMut() -> ClientBuilder,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
    browser: Option<&BrowserRequestContext>,
) -> Result<Response, Error> {
    let (inner, redirected, authenticated) =
        request_following(Method::GET, url, builder, credentials, proxy, None, browser)?;
    full_response(inner, redirected, credentials, authenticated)
}

fn full_response(
    inner: HttpResponse,
    redirected: bool,
    credentials: Option<&SiteCredentials>,
    authenticated: bool,
) -> Result<Response, Error> {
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
    get_range_with_proxy(
        url,
        offset,
        strong_etag,
        expected_total,
        user_agent,
        credentials,
        &ProxyPolicy::default(),
    )
}

pub fn get_range_with_proxy(
    url: &str,
    offset: u64,
    strong_etag: &str,
    expected_total: u64,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
) -> Result<Response, Error> {
    get_range_with_browser_context(
        url,
        offset,
        strong_etag,
        expected_total,
        user_agent,
        credentials,
        proxy,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn get_range_with_browser_context(
    url: &str,
    offset: u64,
    strong_etag: &str,
    expected_total: u64,
    user_agent: &UserAgent,
    credentials: Option<&SiteCredentials>,
    proxy: &ProxyPolicy,
    browser: Option<&BrowserRequestContext>,
) -> Result<Response, Error> {
    let url = parse_url(url)?;
    if offset >= expected_total || !is_strong_etag(strong_etag) {
        return Err(Error::InvalidFraming);
    }
    RangeClient::with_browser_context(user_agent, credentials, proxy, browser)?.fetch(
        url,
        offset,
        None,
        strong_etag,
        expected_total,
    )
}

/// A reusable HTTP client for validated, non-redirecting range requests.
pub struct RangeClient {
    transport: RangeTransport,
    credentials: Option<SiteCredentials>,
    proxy: ProxyPolicy,
    browser: Option<BrowserRequestContext>,
}

enum RangeTransport {
    Reusable(Client),
    Automatic(UserAgent),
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
        Self::with_proxy(user_agent, credentials, &ProxyPolicy::default())
    }

    pub fn with_proxy(
        user_agent: &UserAgent,
        credentials: Option<&SiteCredentials>,
        proxy: &ProxyPolicy,
    ) -> Result<Self, Error> {
        Self::with_browser_context(user_agent, credentials, proxy, None)
    }

    pub fn with_browser_context(
        user_agent: &UserAgent,
        credentials: Option<&SiteCredentials>,
        proxy: &ProxyPolicy,
        browser: Option<&BrowserRequestContext>,
    ) -> Result<Self, Error> {
        let transport = if proxy.is_automatic() {
            RangeTransport::Automatic(user_agent.clone())
        } else {
            RangeTransport::Reusable(build_range_client(
                proxy
                    .apply(client_builder())?
                    .user_agent(user_agent.0.clone()),
            )?)
        };
        Ok(Self {
            transport,
            credentials: credentials.cloned(),
            proxy: proxy.clone(),
            browser: browser.cloned(),
        })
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
        let (inner, authenticated) = self.request(url, start, end, Some(etag))?;
        self.partial_response(inner, authenticated, start, end, etag, total)
    }

    fn request(
        &self,
        url: Url,
        start: u64,
        end: Option<u64>,
        etag: Option<&str>,
    ) -> Result<(HttpResponse, bool), Error> {
        self.proxy.check(&url)?;
        let resolved;
        let client = match &self.transport {
            RangeTransport::Reusable(client) => client,
            RangeTransport::Automatic(user_agent) => {
                resolved = build_range_client(
                    self.proxy
                        .apply_for(client_builder().user_agent(user_agent.0.clone()), &url)?,
                )?;
                &resolved
            }
        };
        let range = match end {
            Some(end) => format!("bytes={start}-{end}"),
            None => format!("bytes={start}-"),
        };
        send_with_basic(
            url,
            |url| {
                let request = client
                    .get(url.clone())
                    .header(header::ACCEPT_ENCODING, "identity")
                    .header(header::RANGE, &range);
                let request = match etag {
                    Some(value) => request.header(header::IF_RANGE, value),
                    None => request,
                };
                if let Some(browser) = &self.browser {
                    browser.apply(&url, request)
                } else {
                    request
                }
            },
            self.credentials.as_ref(),
            None,
        )
    }

    fn partial_response(
        &self,
        inner: HttpResponse,
        authenticated: bool,
        start: u64,
        end: Option<u64>,
        etag: &str,
        total: u64,
    ) -> Result<Response, Error> {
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

fn build_range_client(builder: ClientBuilder) -> Result<Client, Error> {
    builder
        .redirect(Policy::none())
        .build()
        .map_err(|_| Error::ClientSetup)
}

#[cfg(test)]
mod tls_tests;

#[cfg(test)]
mod deadline_tests {
    use super::*;

    #[test]
    fn expired_probe_budget_stops_before_route_resolution_or_network_io() {
        let url = Url::parse("https://example.test/file").unwrap();
        let proxy = ProxyPolicy::automatic(|_| panic!("an expired probe must not resolve a route"));
        let result = request_following(
            Method::HEAD,
            url,
            client_builder,
            None,
            &proxy,
            Some(Instant::now()),
            None,
        );
        assert_eq!(result.unwrap_err(), Error::TimedOut);
        assert_eq!(remaining(None).unwrap(), None);
    }
}
