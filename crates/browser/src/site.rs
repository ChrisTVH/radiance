//! Browser page host display and schemeful first-party site identity.
use reqwest::Url;

/// Host-only display value, not a navigation or request authorization check.
/// Userinfo, port, path, query and fragment are never part of the result.
pub fn page_hostname(input: &str) -> Option<String> {
    if input.len() > 64 * 1024 || input.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    // IPv6 brackets delimit a URL authority, not the hostname itself.
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    (!host.is_empty() && host.len() <= 254).then(|| host.to_owned())
}

/// Two HTTP(S) URLs belong to the same site when their schemes and
/// registrable domains match. The already-embedded Public Suffix List
/// distinguishes private hosting tenants as well as ICANN domains.
pub fn same_site(left: &str, right: &str) -> bool {
    fn valid(value: &str) -> Option<Url> {
        if value.len() > 64 * 1024 || value.bytes().any(|b| b.is_ascii_control()) {
            return None;
        }
        let url = Url::parse(value).ok()?;
        (matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url
                .host_str()
                .is_some_and(|host| !host.trim_end_matches('.').is_empty()))
        .then_some(url)
    }

    let Some((left, right)) = valid(left).zip(valid(right)) else {
        return false;
    };
    if left.scheme() != right.scheme() {
        return false;
    }
    let left_host = left.host_str().unwrap();
    let right_host = right.host_str().unwrap();
    // A DNS root dot may resolve to the same address, but the browser origins
    // differ. Do not infer first-party cookie context across that boundary.
    if left_host.ends_with('.') != right_host.ends_with('.') {
        return false;
    }
    let left_host = left_host.strip_suffix('.').unwrap_or(left_host);
    let right_host = right_host.strip_suffix('.').unwrap_or(right_host);
    if left_host.contains("..")
        || right_host.contains("..")
        || left_host.ends_with('.')
        || right_host.ends_with('.')
    {
        return false;
    }
    if left_host == right_host {
        return true;
    }
    // Different IP addresses and unresolved local names are not a shared
    // site. The resolver is used only for canonical DNS domain hosts.
    let is_ip = |host: &str| {
        host.trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok()
    };
    if is_ip(left_host) || is_ip(right_host) {
        return false;
    }
    let domain = |host: &str| {
        let parsed = adblock::url_parser::parse_url(&format!("https://{host}/"))?;
        (parsed.hostname() == host && !parsed.domain().is_empty())
            .then(|| parsed.domain().to_owned())
    };
    domain(left_host)
        .zip(domain(right_host))
        .is_some_and(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_host_never_includes_userinfo_or_request_data() {
        assert_eq!(
            page_hostname("https://name:secret@fixture.test:8443/a?token=x#foo").as_deref(),
            Some("fixture.test")
        );
        assert_eq!(
            page_hostname("https://[::1]:8080/?x").as_deref(),
            Some("::1")
        );
        assert_eq!(
            page_hostname("https://bücher.example/x").as_deref(),
            Some("xn--bcher-kva.example")
        );
        assert_eq!(page_hostname("file:///private/file"), None);
        assert_eq!(page_hostname("https://prefix\nsuffix.test"), None);
    }

    #[test]
    fn root_dot_is_preserved_in_site_identity() {
        assert!(!same_site(
            "https://cdn.example.test./a",
            "https://example.test/b"
        ));
        assert!(same_site(
            "https://cdn.example.test./a",
            "https://example.test./b"
        ));
        assert!(!same_site(
            "https://example.test../a",
            "https://example.test../b"
        ));
    }
}
