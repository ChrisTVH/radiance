use super::{MAX_SETTING_BYTES, ProxyError, SystemProxy, bypass_list, host_name};
use std::{
    env,
    io::Read,
    net::Ipv6Addr,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const SETTINGS_TIMEOUT: Duration = Duration::from_secs(2);
const GNOME: &str = "org.gnome.system.proxy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Desktop {
    Gnome,
    Plasma,
}

pub(super) fn identify(desktop: Option<&str>) -> Option<Desktop> {
    desktop?
        .split(':')
        .find_map(|name| match name.trim().to_ascii_lowercase().as_str() {
            "gnome" | "gnome-classic" => Some(Desktop::Gnome),
            "kde" | "plasma" | "plasmawayland" | "plasmax11" => Some(Desktop::Plasma),
            _ => None,
        })
}

pub(super) fn discover(desktop: Desktop) -> Result<SystemProxy, ProxyError> {
    let deadline = Instant::now() + SETTINGS_TIMEOUT;
    match desktop {
        Desktop::Gnome => {
            gnome(|schema, key| read_helper(deadline, "/usr/bin/gsettings", &["get", schema, key]))
        }
        Desktop::Plasma => plasma(|key, default| {
            read_helper(
                deadline,
                "/usr/bin/kreadconfig6",
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    key,
                    "--default",
                    default,
                ],
            )
        }),
    }
}

fn read_helper(deadline: Instant, executable: &str, args: &[&str]) -> Result<String, ProxyError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining < Duration::from_millis(1) {
        return Err(ProxyError::Unavailable);
    }
    let mut command = Command::new("/usr/bin/timeout");
    command.env_clear().env("LC_ALL", "C.UTF-8");
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_CONFIG_DIRS",
        "XDG_DATA_HOME",
        "XDG_DATA_DIRS",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "DCONF_PROFILE",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    // Only fixed commands and setting names are passed. Helper stderr could
    // contain a configured value and must not reach Radiance's logs.
    let mut child = command
        .args([
            "--signal=KILL",
            &format!("{}.{:03}s", remaining.as_secs(), remaining.subsec_millis()),
            executable,
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ProxyError::Unavailable)?;
    let mut output = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(ProxyError::Unavailable)
        .and_then(|pipe| {
            pipe.take((MAX_SETTING_BYTES + 1) as u64)
                .read_to_end(&mut output)
                .map_err(|_| ProxyError::Unavailable)
        });
    // Wait for the timeout supervisor even on overlong output so it can
    // reap the settings helper or terminate it at the deadline.
    let status = child.wait().map_err(|_| ProxyError::Unavailable)?;
    if read.is_err() || output.len() > MAX_SETTING_BYTES || !status.success() {
        return Err(ProxyError::Unavailable);
    }
    let value = String::from_utf8(output).map_err(|_| ProxyError::InvalidConfiguration)?;
    let value = value.trim_end_matches(['\n', '\r']);
    if value.chars().any(char::is_control) {
        return Err(ProxyError::InvalidConfiguration);
    }
    Ok(value.to_owned())
}

fn quoted(text: &str) -> Result<&str, ProxyError> {
    let quote = text
        .chars()
        .next()
        .filter(|q| matches!(q, '\'' | '"'))
        .ok_or(ProxyError::InvalidConfiguration)?;
    let value = text
        .strip_prefix(quote)
        .and_then(|s| s.strip_suffix(quote))
        .ok_or(ProxyError::InvalidConfiguration)?;
    // Native host/key values need neither string escaping nor quotes.
    if value.contains(['\\', '\'', '"']) {
        return Err(ProxyError::UnsupportedConfiguration);
    }
    Ok(value)
}

fn gnome_bypass(text: &str) -> Result<Option<String>, ProxyError> {
    let text = text.strip_prefix("@as ").unwrap_or(text);
    let values = text
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or(ProxyError::InvalidConfiguration)?
        .trim();
    if values.is_empty() {
        return Ok(None);
    }
    let values = values
        .split(',')
        .map(|value| quoted(value.trim()))
        .collect::<Result<Vec<_>, _>>()?;
    if values.contains(&"*") {
        return Err(ProxyError::UnsupportedConfiguration);
    }
    // GSimpleProxyResolver matches the apex and subdomains for all three
    // spellings: example.test, .example.test, and *.example.test.
    bypass_list(
        values
            .into_iter()
            .map(|value| value.strip_prefix("*.").unwrap_or(value)),
    )
}

fn gnome(
    mut read: impl FnMut(&str, &str) -> Result<String, ProxyError>,
) -> Result<SystemProxy, ProxyError> {
    match quoted(&read(GNOME, "mode")?)? {
        "none" => return Ok(SystemProxy::default()),
        "manual" => {}
        "auto" => return Err(ProxyError::UnsupportedConfiguration),
        _ => return Err(ProxyError::InvalidConfiguration),
    }
    let http = gnome_endpoint(&mut read, "org.gnome.system.proxy.http", "http")?;
    if http.is_some() {
        match read("org.gnome.system.proxy.http", "use-authentication")?.as_str() {
            "false" => {}
            "true" => return Err(ProxyError::UnsupportedConfiguration),
            _ => return Err(ProxyError::InvalidConfiguration),
        }
    }
    let https =
        gnome_endpoint(&mut read, "org.gnome.system.proxy.https", "http")?.or_else(|| http.clone());
    // Preserve the first choice of GNOME's SOCKS fallback, keep name
    // resolution with the proxy, and never fall back to a direct route.
    let socks = if http.is_none() || https.is_none() {
        gnome_endpoint(&mut read, "org.gnome.system.proxy.socks", "socks5h")?
    } else {
        None
    };
    let http = http.or_else(|| socks.clone());
    let https = https.or(socks);
    Ok(SystemProxy {
        http,
        https,
        no_proxy: gnome_bypass(&read(GNOME, "ignore-hosts")?)?,
    })
}

fn gnome_endpoint(
    read: &mut impl FnMut(&str, &str) -> Result<String, ProxyError>,
    schema: &str,
    scheme: &str,
) -> Result<Option<String>, ProxyError> {
    let value = read(schema, "host")?;
    let host = quoted(&value)?;
    if host.is_empty() {
        return Ok(None);
    }
    let raw = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let host = if let Ok(ip) = raw.parse::<Ipv6Addr>() {
        format!("[{ip}]")
    } else if host_name(host) {
        host.to_owned()
    } else {
        return Err(ProxyError::InvalidConfiguration);
    };
    let port = read(schema, "port")?;
    Ok(Some(format!("{scheme}://{host}:{}", valid_port(&port)?)))
}

fn valid_port(value: &str) -> Result<u16, ProxyError> {
    value
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(ProxyError::InvalidConfiguration)
}

fn plasma(
    mut read: impl FnMut(&str, &str) -> Result<String, ProxyError>,
) -> Result<SystemProxy, ProxyError> {
    match read("ProxyType", "0")?.as_str() {
        "0" => return Ok(SystemProxy::default()),
        "1" => {}
        "2" | "3" | "4" => return Err(ProxyError::UnsupportedConfiguration),
        _ => return Err(ProxyError::InvalidConfiguration),
    }
    match read("ReversedException", "false")?.as_str() {
        "false" | "0" => {}
        "true" | "1" => return Err(ProxyError::UnsupportedConfiguration),
        _ => return Err(ProxyError::InvalidConfiguration),
    }
    let http = kde_endpoint(&read("httpProxy", "")?)?;
    let https = kde_endpoint(&read("httpsProxy", "")?)?;
    // An additional SOCKS alternative cannot be faithfully represented by one
    // static route per scheme. Never silently fall back to direct access.
    if !read("socksProxy", "")?.trim().is_empty() {
        return Err(ProxyError::UnsupportedConfiguration);
    }
    let bypass = read("NoProxyFor", "")?;
    let bypass = bypass.split(|ch: char| ch == ',' || ch.is_ascii_whitespace());
    if bypass.clone().any(|entry| entry == "*") {
        return Err(ProxyError::UnsupportedConfiguration);
    }
    Ok(SystemProxy {
        http,
        https,
        no_proxy: bypass_list(bypass)?,
    })
}

fn kde_endpoint(value: &str) -> Result<Option<String>, ProxyError> {
    // KIO accepts both a URL and its historic `URL PORT` spelling.
    let mut parts = value.split_ascii_whitespace();
    let Some(endpoint) = parts.next() else {
        return Ok(None);
    };
    let (scheme, _) = endpoint
        .split_once("://")
        .ok_or(ProxyError::InvalidConfiguration)?;
    if !matches!(scheme, "http" | "https") {
        return Err(ProxyError::UnsupportedConfiguration);
    }
    let endpoint = if let Some(port) = parts.next() {
        if parts.next().is_some() {
            return Err(ProxyError::InvalidConfiguration);
        }
        format!("{endpoint}:{}", valid_port(port)?)
    } else {
        endpoint.to_owned()
    };
    Ok(Some(endpoint))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gnome_fixture(schema: &str, key: &str) -> Result<String, ProxyError> {
        Ok(match (schema, key) {
            (GNOME, "mode") => "'manual'",
            (GNOME, "ignore-hosts") => "['*.example.test', '::1', '10.0.0.0/8']",
            ("org.gnome.system.proxy.http", "host") => "'2001:db8::5'",
            ("org.gnome.system.proxy.http", "port") => "8080",
            ("org.gnome.system.proxy.http", "use-authentication") => "false",
            ("org.gnome.system.proxy.https", "host") => "''",
            _ => unreachable!(),
        }
        .to_owned())
    }

    #[test]
    fn reads_gnome_manual_routes_and_https_fallback() {
        assert_eq!(
            gnome(gnome_fixture),
            Ok(SystemProxy {
                http: Some("http://[2001:db8::5]:8080".into()),
                https: Some("http://[2001:db8::5]:8080".into()),
                no_proxy: Some("example.test,::1,10.0.0.0/8".into()),
            })
        );
        let proxy = gnome(|schema, key| match (schema, key) {
            ("org.gnome.system.proxy.https", "host") => Ok("'other.example'".into()),
            ("org.gnome.system.proxy.https", "port") => Ok("3128".into()),
            _ => gnome_fixture(schema, key),
        })
        .unwrap();
        assert_eq!(proxy.https.as_deref(), Some("http://other.example:3128"));
    }

    #[test]
    fn keeps_gnome_socks_fallback_remote() {
        let proxy = gnome(|schema, key| {
            Ok(match (schema, key) {
                (GNOME, "mode") => "'manual'",
                (GNOME, "ignore-hosts") => "@as []",
                ("org.gnome.system.proxy.http", "host") => "''",
                ("org.gnome.system.proxy.https", "host") => "'web.example'",
                ("org.gnome.system.proxy.https", "port") => "3128",
                ("org.gnome.system.proxy.socks", "host") => "'socks.example'",
                ("org.gnome.system.proxy.socks", "port") => "1080",
                _ => unreachable!(),
            }
            .into())
        })
        .unwrap();
        assert_eq!(proxy.http.as_deref(), Some("socks5h://socks.example:1080"));
        assert_eq!(proxy.https.as_deref(), Some("http://web.example:3128"));
    }

    #[test]
    fn rejects_gnome_pac_and_auth_without_reading_passwords() {
        assert_eq!(
            gnome(|_, key| {
                assert_eq!(key, "mode");
                Ok("'auto'".into())
            }),
            Err(ProxyError::UnsupportedConfiguration)
        );
        assert_eq!(
            gnome(|schema, key| {
                if key == "use-authentication" {
                    Ok("true".into())
                } else {
                    gnome_fixture(schema, key)
                }
            }),
            Err(ProxyError::UnsupportedConfiguration)
        );
        assert_eq!(gnome_bypass("@as []"), Ok(None));
        assert_eq!(
            gnome_bypass("['*']"),
            Err(ProxyError::UnsupportedConfiguration)
        );
    }

    #[test]
    fn reads_plasma_manual_routes_or_an_explicit_direct_mode() {
        assert_eq!(
            plasma(|_, default| Ok(default.to_owned())),
            Ok(SystemProxy::default())
        );
        let proxy = plasma(|key, default| {
            Ok(match key {
                "ProxyType" => "1",
                "httpProxy" => "http://proxy.example 8080",
                "httpsProxy" => "http://secure.example:8090",
                "NoProxyFor" => "localhost,127.0.0.1 ::1",
                _ => default,
            }
            .to_owned())
        })
        .unwrap();
        assert_eq!(proxy.http.as_deref(), Some("http://proxy.example:8080"));
        assert_eq!(proxy.https.as_deref(), Some("http://secure.example:8090"));
        assert_eq!(proxy.no_proxy.as_deref(), Some("localhost,127.0.0.1,::1"));
    }

    #[test]
    fn rejects_plasma_dynamic_configuration_and_reversed_bypass() {
        for mode in ["2", "3", "4"] {
            assert_eq!(
                plasma(|key, _| {
                    assert_eq!(key, "ProxyType");
                    Ok(mode.into())
                }),
                Err(ProxyError::UnsupportedConfiguration)
            );
        }
        assert_eq!(
            plasma(|key, _| match key {
                "ProxyType" => Ok("1".into()),
                "ReversedException" => Ok("true".into()),
                _ => unreachable!(),
            }),
            Err(ProxyError::UnsupportedConfiguration)
        );
    }

    #[test]
    fn helper_reads_success_and_times_out() {
        assert_eq!(
            read_helper(
                Instant::now() + SETTINGS_TIMEOUT,
                "/usr/bin/printf",
                &["static"]
            ),
            Ok("static".into())
        );
        assert_eq!(
            read_helper(
                Instant::now() + Duration::from_millis(30),
                "/usr/bin/sleep",
                &["30"]
            ),
            Err(ProxyError::Unavailable)
        );
    }
}
