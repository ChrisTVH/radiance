//! Select routing and session credentials before opening a transport client.

use crate::profile::proxy::{ProxyEndpoint, ProxySettings};
use radiance_http::{Error, ManualRoute, ProxyCredentials, ProxyPolicy};
use radiance_platform::proxy::{PacScript, pac_available};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

/// Credentials are scoped to the currently applied configuration and never
/// serialized with preferences or included in debug output.
#[derive(Clone, Default)]
pub(crate) struct ProxySession {
    pub(crate) shared: Option<ProxyCredentials>,
    pub(crate) http: Option<ProxyCredentials>,
    pub(crate) https: Option<ProxyCredentials>,
}

impl ProxySession {
    /// Editing one route must not evict another route's session credentials.
    /// Never retain them for a different proxy, slot or mode.
    pub(crate) fn retain_unchanged(
        &mut self,
        previous: &Self,
        old_settings: &ProxySettings,
        new_settings: &ProxySettings,
    ) {
        match (old_settings, new_settings) {
            (ProxySettings::Manual(old), ProxySettings::Manual(new))
                if old.requires_auth
                    && new.requires_auth
                    && old.endpoint == new.endpoint
                    && self.shared.is_none() =>
            {
                self.shared = previous.shared.clone();
            }
            (ProxySettings::Advanced(old), ProxySettings::Advanced(new)) => {
                for (old, new, previous, slot) in [
                    (&old.http, &new.http, &previous.http, &mut self.http),
                    (&old.https, &new.https, &previous.https, &mut self.https),
                ] {
                    if slot.is_none()
                        && old == new
                        && new.as_ref().is_some_and(|endpoint| endpoint.requires_auth)
                    {
                        *slot = previous.clone();
                    }
                }
            }
            _ => {}
        }
    }
}

fn system_policy() -> Result<ProxyPolicy, Error> {
    let routes = radiance_platform::proxy::system_proxy().map_err(|_| Error::ProxyConfiguration)?;
    ProxyPolicy::system(
        routes.http.as_deref(),
        routes.https.as_deref(),
        routes.no_proxy.as_deref(),
    )
}

fn route<'a>(
    endpoint: &'a ProxyEndpoint,
    credentials: &'a Option<ProxyCredentials>,
) -> ManualRoute<'a> {
    ManualRoute {
        endpoint: &endpoint.endpoint,
        credentials: credentials.as_ref().filter(|_| endpoint.requires_auth),
        requires_auth: endpoint.requires_auth,
    }
}

fn origin_only(destination: &str) -> Result<String, Error> {
    let (scheme, remainder) = destination
        .split_once("://")
        .ok_or(Error::ProxyConfiguration)?;
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    if !matches!(scheme, "http" | "https") || authority.is_empty() || authority.contains('@') {
        return Err(Error::ProxyConfiguration);
    }
    Ok(format!("{scheme}://{authority}/"))
}

fn automatic_policy(url: &str) -> Result<ProxyPolicy, Error> {
    if !radiance_http::validate_pac_url(url) || !pac_available() {
        return Err(Error::ProxyConfiguration);
    }
    const MAX_ORIGINS: usize = 16;
    let url = url.to_owned();
    let script = OnceLock::new();
    let routes = Mutex::new(HashMap::new());
    Ok(ProxyPolicy::automatic(move |destination| {
        let origin = origin_only(destination)?;
        let mut routes = routes.lock().map_err(|_| Error::ProxyConfiguration)?;
        if let Some(cached) = routes.get(&origin) {
            return Clone::clone(cached);
        }
        if routes.len() >= MAX_ORIGINS {
            return Err(Error::ProxyConfiguration);
        }
        let script = script
            .get_or_init(|| {
                let bytes = radiance_http::fetch_pac_script(&url)?;
                PacScript::new(&bytes).map_err(|_| Error::ProxyConfiguration)
            })
            .as_ref()
            .map_err(Clone::clone)?;
        // Keep the same resolved route for this origin across the attempt's
        // requests and ranges. Do not re-evaluate inside reqwest.
        let result = script
            .resolve(&origin)
            .map_err(|_| Error::ProxyConfiguration);
        routes.insert(origin, result.clone());
        result
    }))
}

/// Resolve an attempt's route on its worker, not on the UI thread. An
/// unavailable route must never cause the client to try a direct connection.
pub(super) fn resolve(settings: &ProxySettings, credentials: &ProxySession) -> ProxyPolicy {
    let result = match settings {
        ProxySettings::Direct => return ProxyPolicy::default(),
        ProxySettings::Unavailable => return ProxyPolicy::unavailable(),
        ProxySettings::System => system_policy(),
        ProxySettings::Manual(manual) => {
            let authentication = credentials.shared.as_ref().filter(|_| manual.requires_auth);
            if manual.requires_auth && authentication.is_none() {
                return ProxyPolicy::manual_credentials_required(manual.http, manual.https);
            }
            ProxyPolicy::manual_for(&manual.endpoint, manual.http, manual.https, authentication)
        }
        ProxySettings::Advanced(advanced) => ProxyPolicy::manual_routes(
            advanced
                .http
                .as_ref()
                .map(|endpoint| route(endpoint, &credentials.http)),
            advanced
                .https
                .as_ref()
                .map(|endpoint| route(endpoint, &credentials.https)),
        ),
        ProxySettings::Pac(url) => automatic_policy(url),
    };
    result.unwrap_or_else(|_| ProxyPolicy::unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pac_evaluator_receives_only_the_destination_origin() {
        assert_eq!(
            origin_only("https://[::1]:8443/private/file?token=dummy#anchor").unwrap(),
            "https://[::1]:8443/"
        );
        assert_eq!(
            origin_only("http://mirror.example/releases/private-name").unwrap(),
            "http://mirror.example/"
        );
        assert!(origin_only("https://user:dummy@mirror.example/").is_err());
        assert!(origin_only("file:///home/user/private").is_err());
    }
}
