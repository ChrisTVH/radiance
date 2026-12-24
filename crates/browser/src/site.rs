//! Schemeful site identity for first-party browser request context.
use reqwest::Url;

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
