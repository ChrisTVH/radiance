use std::{fmt, net::IpAddr, sync::Arc};

use reqwest::{NoProxy, Proxy, Url, blocking::ClientBuilder};

use crate::Error;

/// Explicit proxy credentials, independent of origin authentication.
/// Passwords never form part of a Radiance endpoint or its diagnostics.
#[derive(Clone)]
pub struct ProxyCredentials(Arc<Secret>);

struct Secret {
    username: String,
    password: String,
}

impl ProxyCredentials {
    /// The account name, which the desktop may show in the route summary.
    pub fn username(&self) -> &str {
        &self.0.username
    }

    /// Copy secrets only to populate the private, masked credential editor.
    pub fn editable_fields(&self) -> (String, String) {
        (self.0.username.clone(), self.0.password.clone())
    }

    pub fn new(username: &str, password: &str) -> Result<Self, Error> {
        const MAX_BYTES: usize = u8::MAX as usize;
        let valid =
            |s: &str| !s.is_empty() && s.len() <= MAX_BYTES && !s.chars().any(char::is_control);
        if !valid(username) || username.contains(':') || !valid(password) {
            return Err(Error::ProxyConfiguration);
        }
        Ok(Self(Arc::new(Secret {
            username: username.into(),
            password: password.into(),
        })))
    }
}

impl fmt::Debug for ProxyCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProxyCredentials([redacted])")
    }
}

/// One manual route for the corresponding HTTP or HTTPS origin scheme.
pub struct ManualRoute<'a> {
    pub endpoint: &'a str,
    pub credentials: Option<&'a ProxyCredentials>,
    pub requires_auth: bool,
}

type Resolver = dyn Fn(&str) -> Result<Option<String>, Error> + Send + Sync;

/// Explicit HTTP transport routes. The default is direct; construction never
/// reads the process environment. Debug output never identifies an endpoint.
#[derive(Clone, Default)]
pub struct ProxyPolicy {
    routes: Vec<Proxy>,
    unavailable: bool,
    gate: ProxyGate,
    resolver: Option<Arc<Resolver>>,
}

#[derive(Clone, Copy, Default)]
struct ProxyGate {
    http: bool,
    https: bool,
}

impl ProxyGate {
    fn check(self, url: &Url) -> Result<(), Error> {
        if (self.http && url.scheme() == "http") || (self.https && url.scheme() == "https") {
            return Err(Error::MissingProxyCredentials);
        }
        Ok(())
    }
}

impl ProxyPolicy {
    /// Fail before networking when an explicitly requested configuration
    /// could not be resolved. Local work can still proceed without a client.
    pub fn unavailable() -> Self {
        Self {
            unavailable: true,
            ..Self::default()
        }
    }

    /// Remember which origin schemes require a password when none is available
    /// in this session. Unselected origin schemes remain explicitly direct.
    pub fn manual_credentials_required(http: bool, https: bool) -> Self {
        if !http && !https {
            return Self::unavailable();
        }
        Self {
            gate: ProxyGate { http, https },
            ..Self::default()
        }
    }

    /// Route both HTTP and HTTPS through an explicit endpoint, without bypasses.
    pub fn manual(endpoint: &str) -> Result<Self, Error> {
        Self::manual_for(endpoint, true, true, None)
    }

    /// Route explicitly selected origin schemes through one proxy.
    /// Unselected schemes remain direct; selected schemes never fall back.
    /// HTTP proxy and SOCKS5 authentication are not encrypted on the proxy hop
    /// unless the proxy connection itself uses HTTPS.
    pub fn manual_for(
        endpoint: &str,
        http: bool,
        https: bool,
        credentials: Option<&ProxyCredentials>,
    ) -> Result<Self, Error> {
        let route = || ManualRoute {
            endpoint,
            credentials,
            requires_auth: false,
        };
        Self::manual_routes(http.then(route), https.then(route))
    }

    /// Apply separate routes to HTTP and HTTPS origins. An absent route
    /// authorizes direct access for that scheme.
    pub fn manual_routes(
        http: Option<ManualRoute<'_>>,
        https: Option<ManualRoute<'_>>,
    ) -> Result<Self, Error> {
        if http.is_none() && https.is_none() {
            return Err(Error::ProxyConfiguration);
        }
        let mut policy = Self::default();
        for (secure, route) in [(false, http), (true, https)] {
            let Some(route) = route else { continue };
            let endpoint = parse_endpoint(route.endpoint)?;
            if route.requires_auth && route.credentials.is_none() {
                if secure {
                    policy.gate.https = true;
                } else {
                    policy.gate.http = true;
                }
                continue;
            }
            let proxy = if secure {
                Proxy::https(endpoint)
            } else {
                Proxy::http(endpoint)
            }
            .map_err(|_| Error::ProxyConfiguration)?;
            policy.routes.push(authenticate(proxy, route.credentials));
        }
        Ok(policy)
    }

    /// Resolve a route per request before the transport makes a connection.
    /// The resolver receives only the destination origin, never a download path or query.
    /// None is an explicit direct result; a resolver error never falls back.
    pub fn automatic(
        resolver: impl Fn(&str) -> Result<Option<String>, Error> + Send + Sync + 'static,
    ) -> Self {
        Self {
            resolver: Some(Arc::new(resolver)),
            ..Self::default()
        }
    }

    pub(crate) fn is_automatic(&self) -> bool {
        self.resolver.is_some()
    }

    pub(crate) fn check(&self, url: &Url) -> Result<(), Error> {
        if self.unavailable {
            return Err(Error::ProxyConfiguration);
        }
        self.gate.check(url)
    }

    pub(crate) fn apply_for(
        &self,
        builder: ClientBuilder,
        target: &Url,
    ) -> Result<ClientBuilder, Error> {
        self.check(target)?;
        if let Some(resolver) = &self.resolver {
            let origin = format!("{}/", target.origin().ascii_serialization());
            return match resolver(&origin)? {
                Some(endpoint) => Self::manual(&endpoint)?.apply(builder),
                None => Ok(builder),
            };
        }
        self.apply(builder)
    }

    /// Apply already resolved system routes and an optional explicit bypass list.
    /// A scheme without a configured route is direct. Inline proxy credentials
    /// are not supported; credentials for the origin are handled separately.
    pub fn system(
        http: Option<&str>,
        https: Option<&str>,
        no_proxy: Option<&str>,
    ) -> Result<Self, Error> {
        let (bypass, bypass_all) = parse_bypass(no_proxy.unwrap_or_default())?;
        let bypass = NoProxy::from_string(&bypass);
        let mut routes = Vec::new();
        if let Some(http) = http {
            routes.push(
                Proxy::http(parse_endpoint(http)?)
                    .map_err(|_| Error::ProxyConfiguration)?
                    .no_proxy(bypass.clone()),
            );
        }
        if let Some(https) = https {
            routes.push(
                Proxy::https(parse_endpoint(https)?)
                    .map_err(|_| Error::ProxyConfiguration)?
                    .no_proxy(bypass),
            );
        }
        // The library's wildcard only covers domain names, not literal IPs.
        Ok(if bypass_all {
            Self::default()
        } else {
            Self {
                routes,
                ..Self::default()
            }
        })
    }

    pub(crate) fn apply(&self, mut builder: ClientBuilder) -> Result<ClientBuilder, Error> {
        if self.unavailable {
            return Err(Error::ProxyConfiguration);
        }
        for route in &self.routes {
            builder = builder.proxy(route.clone());
        }
        Ok(builder)
    }
}

impl fmt::Debug for ProxyPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProxyPolicy { .. }")
    }
}

fn authenticate(proxy: Proxy, credentials: Option<&ProxyCredentials>) -> Proxy {
    if let Some(ProxyCredentials(secret)) = credentials {
        // Reqwest's matcher decodes URL userinfo once for Basic and SOCKS.
        // Preserve literal percent signs; the URL setters encode other bytes.
        let username = secret.username.replace('%', "%25");
        let password = secret.password.replace('%', "%25");
        proxy.basic_auth(&username, &password)
    } else {
        proxy
    }
}

fn parse_endpoint(input: &str) -> Result<Url, Error> {
    let invalid = Error::ProxyConfiguration;
    if input.len() > 2048 {
        return Err(invalid);
    }
    let (scheme, authority) = input.split_once("://").ok_or(invalid.clone())?;
    let (scheme, default_port) = match scheme.to_ascii_lowercase().as_str() {
        "http" => ("http", 80),
        "https" => ("https", 443),
        // Keep destination DNS at the proxy for every SOCKS5 spelling.
        "socks" | "socks5" | "socks5h" => ("socks5h", 1080),
        _ => return Err(invalid),
    };
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.is_empty()
        || authority.contains(['@', '/', '\\', '?', '#'])
        || authority
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid);
    }
    let port = if authority.ends_with(']') {
        default_port
    } else if let Some((_, port)) = authority.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid);
        }
        port.parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or(invalid.clone())?
    } else {
        default_port
    };
    // Use the special URL host parser for canonical DNS/IP hosts (e.g. IDNA)
    // even for SOCKS. Reinsert the actual port after host normalization.
    let host_url = Url::parse(&format!("https://{authority}/")).map_err(|_| invalid.clone())?;
    let host = host_url
        .host_str()
        .filter(|h| h.starts_with('[') || !h.starts_with('.') && valid_bypass_host(h))
        .ok_or(invalid.clone())?;
    Url::parse(&format!("{scheme}://{host}:{port}/")).map_err(|_| invalid)
}

fn parse_bypass(input: &str) -> Result<(String, bool), Error> {
    if input.len() > 64 * 1024 || input.chars().any(char::is_control) {
        return Err(Error::ProxyConfiguration);
    }
    let mut entries = Vec::new();
    let mut all = false;
    for entry in input.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if entry == "*" {
            all = true;
            continue;
        }
        if let Some((address, mask)) = entry.split_once('/') {
            let ip = address
                .parse::<IpAddr>()
                .map_err(|_| Error::ProxyConfiguration)?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            if mask.is_empty()
                || !mask.bytes().all(|b| b.is_ascii_digit())
                || mask.parse::<u8>().map_or(true, |mask| mask > max)
            {
                return Err(Error::ProxyConfiguration);
            }
            entries.push(entry);
        } else if let Some(address) = entry.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if !matches!(address.parse::<IpAddr>(), Ok(IpAddr::V6(_))) {
                return Err(Error::ProxyConfiguration);
            }
            entries.push(address);
        } else if entry.parse::<IpAddr>().is_ok() || valid_bypass_host(entry) {
            entries.push(entry);
        } else {
            return Err(Error::ProxyConfiguration);
        }
    }
    Ok((entries.join(","), all))
}

fn valid_bypass_host(entry: &str) -> bool {
    let host = entry.strip_prefix('.').unwrap_or(entry);
    let host = host.strip_suffix('.').unwrap_or(host);
    host.split('.').all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}
