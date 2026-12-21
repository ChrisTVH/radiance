//! Decode one PAC routing decision without falling back to a later directive.

use super::{MAX_SETTING_BYTES, ProxyError, host_name};
use std::net::{Ipv4Addr, Ipv6Addr};

/// On a successful evaluator exit, parse its single PAC result line.
pub(super) fn parse_output(output: &str) -> Result<Option<String>, ProxyError> {
    let invalid = ProxyError::InvalidConfiguration;
    let line = output.strip_suffix('\n').unwrap_or(output);
    if output.len() > MAX_SETTING_BYTES || line.chars().any(char::is_control) {
        return Err(invalid);
    }
    let first = line.split(';').next().unwrap_or_default().trim_matches(' ');
    if first == "DIRECT" {
        return Ok(None);
    }
    let mut fields = first.split_ascii_whitespace();
    let kind = fields.next().ok_or(invalid)?;
    let authority = fields.next().ok_or(invalid)?;
    if fields.next().is_some() {
        return Err(invalid);
    }
    let scheme = match kind {
        "PROXY" | "HTTP" => "http",
        "HTTPS" => "https",
        "SOCKS5" | "SOCKS" => "socks5h",
        "DIRECT" => return Err(invalid),
        _ => return Err(ProxyError::UnsupportedConfiguration),
    };

    let (host, port) = authority.rsplit_once(':').ok_or(invalid)?;
    let port = port
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| port.parse::<u16>().ok())
        .flatten()
        .filter(|port| *port != 0)
        .ok_or(invalid)?;
    let host = if let Some(address) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        let address = address.parse::<Ipv6Addr>().map_err(|_| invalid)?;
        format!("[{address}]")
    } else if let Ok(address) = host.parse::<Ipv4Addr>() {
        address.to_string()
    } else if host_name(host) && !ambiguous_ip(host) {
        host.to_ascii_lowercase()
    } else {
        return Err(invalid);
    };
    Ok(Some(format!("{scheme}://{host}:{port}")))
}

fn ambiguous_ip(host: &str) -> bool {
    // Avoid alternate IPv4 number formats that a URL parser could reinterpret
    // as a different spelling of a numeric address.
    let last = host
        .trim_end_matches('.')
        .rsplit('.')
        .next()
        .unwrap_or_default();
    last.bytes().all(|b| b.is_ascii_digit())
        || last.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("0x"))
            && last[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_requires_the_exact_first_directive() {
        assert_eq!(parse_output("DIRECT\n"), Ok(None));
        assert_eq!(
            parse_output("  DIRECT ; PROXY proxy.example:80  "),
            Ok(None)
        );
        for output in [
            "DIRECT proxy.example:80",
            "DIRECTLY",
            "direct",
            "; DIRECT",
            "",
        ] {
            assert!(parse_output(output).is_err());
        }
    }

    #[test]
    fn accepts_proxy_schemes_dns_and_literal_addresses() {
        for (output, route) in [
            ("PROXY localhost:8080\n", "http://localhost:8080"),
            ("HTTP 127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("HTTPS Proxy.Example:443", "https://proxy.example:443"),
            ("SOCKS [2001:0db8::5]:1080", "socks5h://[2001:db8::5]:1080"),
            ("SOCKS5 [::1]:1080", "socks5h://[::1]:1080"),
        ] {
            assert_eq!(parse_output(output), Ok(Some(route.into())));
        }
    }

    #[test]
    fn first_route_wins_and_malformed_first_route_never_bypasses() {
        assert_eq!(
            parse_output("PROXY a.example:8080; SOCKS5 b.example:1080; DIRECT\n"),
            Ok(Some("http://a.example:8080".into())),
        );
        assert_eq!(
            parse_output("SOCKS4 proxy.example:1080; DIRECT"),
            Err(ProxyError::UnsupportedConfiguration)
        );
        for first in [
            "PROXY",
            "PROXY proxy.example",
            "PROXY proxy.example:",
            "PROXY proxy.example:0",
            "PROXY proxy.example:65536",
            "PROXY proxy.example:+80",
            "PROXY proxy.example:80:90",
            "PROXY 2001:db8::5:1080",
            "PROXY [proxy.example]:1080",
            "PROXY [fe80::1%eth0]:1080",
            "PROXY user@proxy.example:80",
            "PROXY proxy.example:80/path",
            "PROXY proxy.example:80#x",
            "PROXY http://proxy.example:80",
            "PROXY proxy.example:80 trailing",
            "PROXY 127.1:80",
            "PROXY 0x7f000001:80",
        ] {
            assert_eq!(
                parse_output(&format!("{first}; DIRECT")),
                Err(ProxyError::InvalidConfiguration)
            );
        }
    }

    #[test]
    fn rejects_extra_lines_control_characters_and_unbounded_output() {
        for output in [
            "DIRECT\nDIRECT\n",
            "DIRECT\r\n",
            "DIRECT\0",
            "PROXY\tproxy.example:80",
        ] {
            assert_eq!(parse_output(output), Err(ProxyError::InvalidConfiguration));
        }
        let output = format!("DIRECT;{}", " ".repeat(MAX_SETTING_BYTES));
        assert_eq!(parse_output(&output), Err(ProxyError::InvalidConfiguration));
    }
}
