//! Linux proxy configuration and isolated automatic resolver integration.

mod desktop;
mod pac;
mod pac_runner;

pub use pac_runner::{PacScript, pac_available};

use std::{
    collections::HashMap,
    env,
    error::Error,
    ffi::{OsStr, OsString},
    fmt,
    net::IpAddr,
};

const MAX_SETTING_BYTES: usize = 16 * 1024;

#[derive(Default, PartialEq, Eq)]
pub struct SystemProxy {
    pub http: Option<String>,
    pub https: Option<String>,
    pub no_proxy: Option<String>,
}

impl fmt::Debug for SystemProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemProxy")
            .field("http_configured", &self.http.is_some())
            .field("https_configured", &self.https.is_some())
            .field("bypass_configured", &self.no_proxy.is_some())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyError {
    Unavailable,
    InvalidConfiguration,
    UnsupportedConfiguration,
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "system proxy settings unavailable",
            Self::InvalidConfiguration => "invalid system proxy configuration",
            Self::UnsupportedConfiguration => "unsupported system proxy configuration",
        })
    }
}

impl Error for ProxyError {}

/// Discover the current static route. This may block; call it on a worker.
/// Native modes that the static route cannot represent return an error.
pub fn system_proxy() -> Result<SystemProxy, ProxyError> {
    let settings = [
        "http_proxy",
        "HTTP_PROXY",
        "https_proxy",
        "HTTPS_PROXY",
        "all_proxy",
        "ALL_PROXY",
        "no_proxy",
        "NO_PROXY",
        "REQUEST_METHOD",
        "XDG_CURRENT_DESKTOP",
        "DESKTOP_SESSION",
    ]
    .into_iter()
    .filter_map(|key| env::var_os(key).map(|value| (OsString::from(key), value)))
    .collect();
    resolve(&settings, desktop::discover)
}

fn resolve(
    settings: &HashMap<OsString, OsString>,
    native: impl FnOnce(desktop::Desktop) -> Result<SystemProxy, ProxyError>,
) -> Result<SystemProxy, ProxyError> {
    let get = |key: &str| settings.get(OsStr::new(key));
    let read = |lower: &str, upper: Option<&str>| {
        get(lower)
            .or_else(|| upper.and_then(get))
            .map(|value| {
                value
                    .to_str()
                    .filter(|value| {
                        value.len() <= MAX_SETTING_BYTES && !value.chars().any(char::is_control)
                    })
                    .ok_or(ProxyError::InvalidConfiguration)
            })
            .transpose()
    };
    let http = read(
        "http_proxy",
        (!settings.contains_key(OsStr::new("REQUEST_METHOD"))).then_some("HTTP_PROXY"),
    )?;
    let https = read("https_proxy", Some("HTTPS_PROXY"))?;
    let all = if http.is_none_or(str::is_empty) || https.is_none_or(str::is_empty) {
        read("all_proxy", Some("ALL_PROXY"))?
    } else {
        None
    };
    let no_proxy = read("no_proxy", Some("NO_PROXY"))?;
    let effective = |specific: Option<&str>| {
        specific
            .filter(|s| !s.is_empty())
            .or(all.filter(|s| !s.is_empty()))
            .map(str::to_owned)
    };
    let mut proxy = SystemProxy {
        http: effective(http),
        https: effective(https),
        no_proxy: None,
    };
    if proxy.http.is_none() && proxy.https.is_none() {
        let session = get("XDG_CURRENT_DESKTOP").or_else(|| get("DESKTOP_SESSION"));
        let backend =
            desktop::identify(session.and_then(|s| s.to_str())).ok_or(ProxyError::Unavailable)?;
        proxy = native(backend)?;
    }
    if let Some(bypass) = no_proxy {
        proxy.no_proxy = bypass_list(bypass.split(','))?;
    }
    Ok(proxy)
}

fn host_name(value: &str) -> bool {
    let host = value.strip_suffix('.').unwrap_or(value);
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

fn bypass_list<'a>(
    values: impl IntoIterator<Item = &'a str>,
) -> Result<Option<String>, ProxyError> {
    let mut result = Vec::new();
    for value in values.into_iter().map(str::trim).filter(|v| !v.is_empty()) {
        if let Ok(ip) = value.parse::<IpAddr>() {
            result.push(ip.to_string());
        } else if let Some(ip) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            result.push(
                ip.parse::<std::net::Ipv6Addr>()
                    .map_err(|_| ProxyError::InvalidConfiguration)?
                    .to_string(),
            );
        } else if let Some((address, prefix)) = value.split_once('/') {
            let ip: IpAddr = address
                .parse()
                .map_err(|_| ProxyError::UnsupportedConfiguration)?;
            let prefix: u8 = prefix
                .parse()
                .map_err(|_| ProxyError::InvalidConfiguration)?;
            if prefix > if ip.is_ipv4() { 32 } else { 128 } {
                return Err(ProxyError::InvalidConfiguration);
            }
            result.push(format!("{ip}/{prefix}"));
        } else if value == "*" || host_name(value.strip_prefix('.').unwrap_or(value)) {
            result.push(value.to_owned());
        } else {
            return Err(ProxyError::UnsupportedConfiguration);
        }
    }
    Ok((!result.is_empty()).then(|| result.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(entries: &[(&str, &str)]) -> HashMap<OsString, OsString> {
        entries.iter().map(|&(k, v)| (k.into(), v.into())).collect()
    }

    #[test]
    fn lower_case_and_scheme_specific_values_take_precedence() {
        let settings = env(&[
            ("http_proxy", "http://proxy.example:8000"),
            ("HTTP_PROXY", "http://unused.example:8000"),
            ("ALL_PROXY", "http://fallback.example:8000"),
            ("no_proxy", "127.0.0.0/8, [::1], .example.test"),
        ]);
        let proxy = resolve(&settings, |_| unreachable!()).unwrap();
        assert_eq!(proxy.http.as_deref(), Some("http://proxy.example:8000"));
        assert_eq!(proxy.https.as_deref(), Some("http://fallback.example:8000"));
        assert_eq!(
            proxy.no_proxy.as_deref(),
            Some("127.0.0.0/8,::1,.example.test")
        );
        assert!(!format!("{proxy:?}").contains(".example"));
    }

    #[test]
    fn no_proxy_alone_does_not_suppress_the_native_route() {
        let settings = env(&[("no_proxy", "*"), ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]);
        let proxy = resolve(&settings, |backend| {
            assert_eq!(backend, desktop::Desktop::Gnome);
            Ok(SystemProxy {
                http: Some("http://native.example:80".into()),
                ..Default::default()
            })
        })
        .unwrap();
        assert_eq!(proxy.http.as_deref(), Some("http://native.example:80"));
        assert_eq!(proxy.no_proxy.as_deref(), Some("*"));
    }

    #[test]
    fn cgi_http_header_cannot_override_proxy_policy() {
        let settings = env(&[
            ("REQUEST_METHOD", "GET"),
            ("HTTP_PROXY", "http://discard.example:80"),
        ]);
        assert_eq!(
            resolve(&settings, |_| unreachable!()),
            Err(ProxyError::Unavailable)
        );
        let mut explicit = settings;
        explicit.insert("http_proxy".into(), "http://admin.example:80".into());
        assert_eq!(
            resolve(&explicit, |_| unreachable!())
                .unwrap()
                .http
                .as_deref(),
            Some("http://admin.example:80")
        );
    }

    #[test]
    fn rejects_unrepresentable_bypass_rules() {
        for value in [
            "*.example.test",
            "example.test:8000",
            "<local>",
            "example.test/path",
        ] {
            assert_eq!(
                bypass_list([value]),
                Err(ProxyError::UnsupportedConfiguration)
            );
        }
    }
}
