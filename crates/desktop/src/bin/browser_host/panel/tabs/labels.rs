//! Keep page-controlled text single-line and bounded in browser chrome.
use radiance_browser::gtk::glib;

const MAX_LABEL_CHARS: usize = 512;

pub(super) fn safe_label(text: &str) -> String {
    let mut result = String::new();
    let mut count = 0;
    for ch in text.chars() {
        // Keep ordinary international text, but do not let a remote page use
        // directional controls or newlines to disguise the separate host row.
        if matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if count >= MAX_LABEL_CHARS {
            result.push('…');
            break;
        }
        if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            if ch.is_whitespace() {
                result.push(' ');
                count += 1;
            }
        } else {
            result.push(ch);
            count += 1;
        }
    }
    result.trim().to_owned()
}

pub(super) fn domain(uri: &str) -> Option<String> {
    let parsed = glib::Uri::parse(uri, glib::UriFlags::ENCODED).ok()?;
    if !matches!(parsed.scheme().as_str(), "http" | "https") {
        return None;
    }
    let host = safe_label(parsed.host()?.as_str());
    (!host.is_empty()).then_some(host)
}

pub(super) fn document_title(title: Option<&str>, uri: Option<&str>, blank: &str) -> String {
    let title = safe_label(title.unwrap_or_default());
    if !title.is_empty() {
        return title;
    }
    uri.and_then(domain).unwrap_or_else(|| blank.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_bounded_and_an_untitled_page_uses_only_its_own_host() {
        assert_eq!(
            document_title(Some("a\u{2029}b\u{202e}"), None, "New tab"),
            "a b"
        );
        assert_eq!(
            safe_label(&"界".repeat(600)).chars().count(),
            MAX_LABEL_CHARS + 1
        );
        let uri = Some("https://example.test/secret?q=private");
        assert_eq!(document_title(Some("  "), uri, "New tab"), "example.test");
        assert_eq!(
            document_title(None, Some("about:blank"), "New tab"),
            "New tab"
        );
    }
}
