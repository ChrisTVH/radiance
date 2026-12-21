//! Unsaved routing fields and their session-only authentication drafts.

use super::{ProxyKind, ProxyMode, ProxySlot, authentication::AuthDraft};
use crate::{
    app::proxy::ProxySession,
    profile::proxy::{
        AdvancedProxy, MAX_PROXY_ENDPOINT_BYTES, ManualProxy, ProxyEndpoint, ProxySettings,
        valid_pac_url,
    },
};
use radiance_http::ProxyCredentials;

#[derive(Clone)]
pub(super) struct RouteDraft {
    original_endpoint: Option<String>,
    pub kind: ProxyKind,
    pub host: String,
    pub port: String,
    pub enabled: bool,
    pub requires_auth: bool,
    pub credentials: Option<ProxyCredentials>,
    pub active_credentials: Option<ProxyCredentials>,
}

impl Default for RouteDraft {
    fn default() -> Self {
        let kind = ProxyKind::default();
        Self {
            original_endpoint: None,
            kind,
            host: String::new(),
            port: kind.default_port().into(),
            enabled: false,
            requires_auth: false,
            credentials: None,
            active_credentials: None,
        }
    }
}

impl RouteDraft {
    fn load(endpoint: &str, requires_auth: bool) -> Self {
        let Some((scheme, address)) = endpoint.split_once("://") else {
            return Self::default();
        };
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "https" => ProxyKind::Https,
            "socks5" | "socks5h" => ProxyKind::Socks5,
            _ => ProxyKind::Http,
        };
        let address = address.strip_suffix('/').unwrap_or(address);
        let (host, port) = if address.ends_with(']') {
            (address, kind.default_port())
        } else {
            address
                .rsplit_once(':')
                .unwrap_or((address, kind.default_port()))
        };
        Self {
            original_endpoint: Some(endpoint.to_owned()),
            kind,
            host: host.into(),
            port: port.into(),
            enabled: true,
            requires_auth,
            ..Self::default()
        }
    }

    pub(super) fn endpoint(&self) -> Option<ProxyEndpoint> {
        // Session credentials are bound to the persisted endpoint. Editing
        // traffic or authentication alone must not silently change its spelling.
        if let Some(endpoint) = &self.original_endpoint {
            return ProxyEndpoint::new(endpoint.clone(), self.requires_auth);
        }
        if self.host.is_empty()
            || self.host.contains(['/', '@', '?', '#', '\\'])
            || self.port.is_empty()
            || !self.port.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let host = if self.host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("[{}]", self.host)
        } else if self.host.contains(':')
            && !(self.host.starts_with('[') && self.host.ends_with(']'))
        {
            return None;
        } else {
            self.host.clone()
        };
        ProxyEndpoint::new(
            format!("{}://{host}:{}", self.kind.scheme(), self.port),
            self.requires_auth,
        )
    }

    fn auth_ready(&self) -> bool {
        !self.requires_auth || self.credentials.is_some() || self.active_credentials.is_some()
    }

    pub(super) fn displayed_credentials(&self) -> Option<&ProxyCredentials> {
        if self.requires_auth {
            self.credentials
                .as_ref()
                .or(self.active_credentials.as_ref())
        } else {
            None
        }
    }

    fn clear_credentials(&mut self) {
        self.credentials = None;
        self.active_credentials = None;
    }
}

#[derive(Clone)]
pub(crate) struct ProxyDraft {
    pub(crate) mode: ProxyMode,
    pub(super) shared: RouteDraft,
    pub(super) http: RouteDraft,
    pub(super) https: RouteDraft,
    pub(super) shared_http: bool,
    pub(super) shared_https: bool,
    pub(super) pac_url: String,
    pub(crate) authentication: Option<(ProxySlot, AuthDraft)>,
}

impl ProxyDraft {
    pub(in crate::ui::dialogs::settings) fn new(current: &ProxySettings) -> Self {
        let mode = match current {
            ProxySettings::Direct => ProxyMode::Direct,
            ProxySettings::System => ProxyMode::System,
            ProxySettings::Manual(_) | ProxySettings::Unavailable => ProxyMode::Manual,
            ProxySettings::Advanced(_) => ProxyMode::Advanced,
            ProxySettings::Pac(_) => ProxyMode::Pac,
        };
        let mut draft = Self {
            mode,
            shared: RouteDraft::default(),
            http: RouteDraft::default(),
            https: RouteDraft::default(),
            shared_http: true,
            shared_https: true,
            pac_url: String::new(),
            authentication: None,
        };
        match current {
            ProxySettings::Manual(manual) => {
                draft.shared = RouteDraft::load(&manual.endpoint, manual.requires_auth);
                draft.shared_http = manual.http;
                draft.shared_https = manual.https;
            }
            ProxySettings::Advanced(advanced) => {
                if let Some(route) = &advanced.http {
                    draft.http = RouteDraft::load(&route.endpoint, route.requires_auth);
                }
                if let Some(route) = &advanced.https {
                    draft.https = RouteDraft::load(&route.endpoint, route.requires_auth);
                }
            }
            ProxySettings::Pac(url) => draft.pac_url.clone_from(url),
            _ => {}
        }
        draft
    }

    pub(crate) fn reset(&mut self, settings: &ProxySettings, credentials: &ProxySession) {
        *self = Self::new(settings);
        self.set_active_credentials(credentials);
    }

    pub(crate) fn set_active_credentials(&mut self, credentials: &ProxySession) {
        self.shared
            .active_credentials
            .clone_from(&credentials.shared);
        self.http.active_credentials.clone_from(&credentials.http);
        self.https.active_credentials.clone_from(&credentials.https);
    }

    pub(crate) fn select(&mut self, mode: ProxyMode) {
        if self.mode != mode {
            for route in [&mut self.shared, &mut self.http, &mut self.https] {
                route.credentials = None;
            }
            self.authentication = None;
            self.mode = mode;
        }
    }

    fn route_mut(&mut self, slot: ProxySlot) -> Option<&mut RouteDraft> {
        match (self.mode, slot) {
            (ProxyMode::Manual, ProxySlot::Shared) => Some(&mut self.shared),
            (ProxyMode::Advanced, ProxySlot::Http) => Some(&mut self.http),
            (ProxyMode::Advanced, ProxySlot::Https) => Some(&mut self.https),
            _ => None,
        }
    }

    pub(crate) fn kind(&mut self, slot: ProxySlot, kind: ProxyKind) {
        if let Some(route) = self.route_mut(slot)
            && route.kind != kind
        {
            if route.port == route.kind.default_port() {
                route.port = kind.default_port().into();
            }
            route.kind = kind;
            route.original_endpoint = None;
            route.clear_credentials();
        }
    }

    pub(crate) fn host(&mut self, slot: ProxySlot, host: String) {
        if let Some(route) = self.route_mut(slot)
            && host.len() <= MAX_PROXY_ENDPOINT_BYTES
            && route.host != host
        {
            route.host = host;
            route.original_endpoint = None;
            route.clear_credentials();
        }
    }

    pub(crate) fn port(&mut self, slot: ProxySlot, port: String) {
        if let Some(route) = self.route_mut(slot)
            && port.len() <= 5
            && route.port != port
        {
            route.port = port;
            route.original_endpoint = None;
            route.clear_credentials();
        }
    }

    pub(crate) fn traffic(&mut self, https: bool, enabled: bool) {
        if self.mode == ProxyMode::Manual {
            if https {
                self.shared_https = enabled
            } else {
                self.shared_http = enabled
            }
        }
    }

    pub(crate) fn route_enabled(&mut self, slot: ProxySlot, enabled: bool) {
        if self.mode == ProxyMode::Advanced
            && let Some(route) = self.route_mut(slot)
        {
            route.enabled = enabled;
            if !enabled {
                route.clear_credentials();
            }
        }
    }

    pub(crate) fn pac_url(&mut self, url: String) {
        if self.mode == ProxyMode::Pac && url.len() <= MAX_PROXY_ENDPOINT_BYTES {
            self.pac_url = url;
        }
    }

    pub(crate) fn open_authentication(&mut self, slot: ProxySlot) -> bool {
        let Some(route) = self
            .route_mut(slot)
            .filter(|route| route.enabled || slot == ProxySlot::Shared)
        else {
            return false;
        };
        let fields = route
            .displayed_credentials()
            .map_or_else(AuthDraft::default, |credentials| {
                let (username, password) = credentials.editable_fields();
                AuthDraft { username, password }
            });
        self.authentication = Some((slot, fields));
        true
    }

    pub(crate) fn apply_authentication(&mut self, auth: bool) -> bool {
        let Some((slot, fields)) = &self.authentication else {
            return false;
        };
        let slot = *slot;
        let credentials = if auth {
            let Some(credentials) = fields.valid() else {
                return false;
            };
            Some(credentials)
        } else {
            None
        };
        let Some(route) = self.route_mut(slot) else {
            return false;
        };
        route.requires_auth = auth;
        route.credentials = credentials;
        self.authentication = None;
        true
    }

    pub(crate) fn candidate(&self) -> Option<(ProxySettings, ProxySession)> {
        let mut credentials = ProxySession::default();
        let settings = match self.mode {
            ProxyMode::Direct | ProxyMode::System => return None,
            ProxyMode::Manual if self.shared.auth_ready() => {
                let route = self.shared.endpoint()?;
                credentials.shared = self.shared.credentials.clone();
                ProxySettings::Manual(ManualProxy::new(
                    route.endpoint,
                    self.shared_http,
                    self.shared_https,
                    route.requires_auth,
                )?)
            }
            ProxyMode::Advanced => {
                fn endpoint(route: &RouteDraft) -> Option<Option<ProxyEndpoint>> {
                    if !route.enabled {
                        return Some(None);
                    }
                    if !route.auth_ready() {
                        return None;
                    }
                    Some(Some(route.endpoint()?))
                }
                let routes = AdvancedProxy {
                    http: endpoint(&self.http)?,
                    https: endpoint(&self.https)?,
                };
                if !routes.valid() {
                    return None;
                }
                credentials.http = self.http.credentials.clone();
                credentials.https = self.https.credentials.clone();
                ProxySettings::Advanced(routes)
            }
            ProxyMode::Pac if valid_pac_url(&self.pac_url) => {
                ProxySettings::Pac(self.pac_url.clone())
            }
            _ => return None,
        };
        Some((settings, credentials))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_route_uses_the_displayed_default_without_overriding_custom_ports() {
        let mut draft = ProxyDraft::new(&ProxySettings::Direct);
        draft.select(ProxyMode::Manual);
        let slot = ProxySlot::Shared;
        draft.host(slot, "proxy.test".into());
        assert_eq!(
            draft.shared.endpoint().unwrap().endpoint,
            "http://proxy.test:80"
        );
        draft.kind(slot, ProxyKind::Https);
        assert_eq!(
            draft.shared.endpoint().unwrap().endpoint,
            "https://proxy.test:443"
        );
        draft.port(slot, "3182".into());
        draft.kind(slot, ProxyKind::Http);
        assert_eq!(draft.shared.port, "3182");
    }

    #[test]
    fn non_endpoint_edits_preserve_the_identity_of_an_authenticated_route() {
        let raw = "socks5://proxy.test/";
        let current =
            ProxySettings::Manual(ManualProxy::new(raw.into(), true, true, true).unwrap());
        let mut draft = ProxyDraft::new(&current);
        draft.shared.active_credentials = Some(ProxyCredentials::new("test", "fixture").unwrap());
        draft.traffic(false, false);
        let oversized = "a".repeat(MAX_PROXY_ENDPOINT_BYTES + 1);
        draft.host(ProxySlot::Shared, oversized);
        draft.port(ProxySlot::Shared, "123456".into());
        let Some((ProxySettings::Manual(settings), _)) = draft.candidate() else {
            panic!("valid unchanged route");
        };
        assert_eq!(settings.endpoint, raw);
        assert!(!settings.http);
        assert_eq!(draft.shared.host, "proxy.test");
        assert_eq!(draft.shared.port, "1080");
        draft.host(ProxySlot::Shared, "other.test".into());
        assert!(draft.shared.active_credentials.is_none());
        assert!(draft.candidate().is_none());
        assert_ne!(draft.shared.endpoint().unwrap().endpoint, raw);
    }

    #[test]
    fn an_oversized_pac_edit_does_not_erase_the_previous_url() {
        let url = "https://proxy.test/config.pac";
        let mut draft = ProxyDraft::new(&ProxySettings::Pac(url.into()));
        draft.pac_url("a".repeat(MAX_PROXY_ENDPOINT_BYTES + 1));
        assert_eq!(draft.pac_url, url);
    }
}
