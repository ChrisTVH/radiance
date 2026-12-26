//! Single-line browser labels are presentation only, never navigation authority.
use crate::browser_bridge::CHROME_TITLE_LIMIT;

pub fn safe_label(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars() {
        // Preserve international text without allowing the label to reorder
        // an adjacent hostname or the framing of other browser controls.
        if matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        let ch = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            if !ch.is_whitespace() {
                continue;
            }
            ' '
        } else {
            ch
        };
        if result.len() + ch.len_utf8() > CHROME_TITLE_LIMIT {
            while result.len() + '…'.len_utf8() > CHROME_TITLE_LIMIT {
                result.pop();
            }
            result.push('…');
            break;
        }
        result.push(ch);
    }
    result.trim().to_owned()
}

pub fn domain(uri: &str) -> Option<String> {
    radiance_browser::page_hostname(uri)
}

pub fn document_title(title: Option<&str>, uri: Option<&str>, blank: &str) -> String {
    let title = safe_label(title.unwrap_or_default());
    if !title.is_empty() {
        return title;
    }
    uri.and_then(domain)
        .map(|host| safe_label(&host))
        .unwrap_or_else(|| safe_label(blank))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_international_title_does_not_disguise_the_separate_host() {
        assert_eq!(
            document_title(Some("a\u{2029}b\u{202e}"), None, "New tab"),
            "a b"
        );
        let title = safe_label(&"界".repeat(600));
        assert!(title.ends_with('…') && title.len() <= CHROME_TITLE_LIMIT);
        assert_eq!(safe_label("語"), "語");
        let uri = Some("https://example.test/secret?q=private");
        assert_eq!(document_title(Some("  "), uri, "New tab"), "example.test");
        assert_eq!(
            document_title(None, Some("about:blank"), "New tab"),
            "New tab"
        );
        assert_eq!(
            domain("https://username:private@example.test/q").as_deref(),
            Some("example.test")
        );
        assert_eq!(domain("https://[::1]:80/a").as_deref(), Some("::1"));
    }
}
