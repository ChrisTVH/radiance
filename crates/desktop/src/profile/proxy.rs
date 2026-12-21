//! Persisted proxy policy. Authentication secrets live only in memory.

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) enum ProxySettings {
    #[default]
    Direct,
    System,
    Manual(ManualProxy),
    Advanced(AdvancedProxy),
    Pac(String),
    Unavailable,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct ManualProxy {
    pub endpoint: String,
    pub http: bool,
    pub https: bool,
    pub requires_auth: bool,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct AdvancedProxy {
    pub http: Option<ProxyEndpoint>,
    pub https: Option<ProxyEndpoint>,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct ProxyEndpoint {
    pub endpoint: String,
    pub requires_auth: bool,
}

impl ProxyEndpoint {
    pub(crate) fn new(endpoint: String, requires_auth: bool) -> Option<Self> {
        valid_endpoint(&endpoint).then_some(Self {
            endpoint,
            requires_auth,
        })
    }
}

impl AdvancedProxy {
    pub(crate) fn valid(&self) -> bool {
        (self.http.is_some() || self.https.is_some())
            && [&self.http, &self.https]
                .into_iter()
                .flatten()
                .all(|entry| valid_endpoint(&entry.endpoint))
    }
}

pub(crate) const MAX_PROXY_ENDPOINT_BYTES: usize = 2048;

impl ManualProxy {
    pub(crate) fn new(
        endpoint: String,
        http: bool,
        https: bool,
        requires_auth: bool,
    ) -> Option<Self> {
        let value = Self {
            endpoint,
            http,
            https,
            requires_auth,
        };
        value.valid().then_some(value)
    }

    fn valid(&self) -> bool {
        (self.http || self.https) && valid_endpoint(&self.endpoint)
    }
}

fn valid_endpoint(endpoint: &str) -> bool {
    endpoint.len() <= MAX_PROXY_ENDPOINT_BYTES
        && !endpoint.chars().any(char::is_control)
        && endpoint.split_once("://").is_some_and(|(scheme, _)| {
            ["http", "https", "socks5", "socks5h"]
                .iter()
                .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
        })
        && radiance_http::ProxyPolicy::manual(endpoint).is_ok()
}

pub(crate) fn valid_pac_url(url: &str) -> bool {
    radiance_http::validate_pac_url(url)
}

impl ProxySettings {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Manual(manual) => manual.valid(),
            Self::Advanced(advanced) => advanced.valid(),
            Self::Pac(url) => valid_pac_url(url),
            Self::Direct | Self::System | Self::Unavailable => true,
        }
    }
}
