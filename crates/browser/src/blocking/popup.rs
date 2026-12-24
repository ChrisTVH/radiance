//! Match popup subscriptions separately from native WebKit resource filters.
use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions, ParsedLine, parse_filter},
    request::Request,
};

/// The adblock-rust request types do not include popups. Translate only explicit
/// popup rules with supported network constraints into an isolated document
/// matcher; never apply these rules to ordinary page navigation.
pub struct PopupRules {
    engine: Engine,
}

impl PopupRules {
    pub(super) fn compile(filters: FilterSet) -> Self {
        Self {
            engine: Engine::new_with_filter_set(filters),
        }
    }

    pub fn blocks(&self, opener: &str, target: &str, method: &str) -> bool {
        if ![opener, target]
            .iter()
            .all(|url| url.starts_with("https://") || url.starts_with("http://"))
        {
            return false;
        }
        Request::new(target, opener, "document", method)
            .is_ok_and(|request| self.engine.check_network_request(&request).should_block())
    }
}

/// Reject unsupported modifiers rather than silently widening their scope.
/// Retain exceptions, party/domain conditions, importance and badfilter.
pub(super) fn translate(line: &str) -> Option<String> {
    let line = line.trim();
    if line.starts_with(['!', '[']) || line.contains("##") || line.contains("#@") {
        return None;
    }
    let (pattern, options) = line.rsplit_once('$')?;
    let mut popup = false;
    let mut translated = Vec::new();
    for option in options.split(',') {
        match option {
            "popup" if !popup => {
                popup = true;
                translated.push("document");
            }
            "third-party" | "~third-party" | "3p" | "~3p" | "first-party" | "~first-party"
            | "1p" | "~1p" | "match-case" | "important" | "badfilter" => {
                translated.push(option);
            }
            _ if ["domain=", "from=", "to=", "denyallow="]
                .iter()
                .any(|prefix| {
                    option
                        .strip_prefix(prefix)
                        .is_some_and(|value| !value.is_empty())
                }) =>
            {
                translated.push(option)
            }
            _ => return None,
        }
    }
    if !popup {
        return None;
    }
    let pattern = match pattern {
        "" => "*",
        "@@" => "@@*",
        _ => pattern,
    };
    let rule = format!("{pattern}${}", translated.join(","));
    matches!(
        parse_filter(&rule, false, ParseOptions::default()),
        Ok(ParsedLine::Network(_))
    )
    .then_some(rule)
}

#[cfg(test)]
mod tests {
    use crate::{BlockingRules, FilterLanguage};

    #[test]
    fn popup_rules_keep_document_requests_and_exceptions_separate() {
        let rules = BlockingRules::compile(["||assets.example^$image
$popup,third-party,domain=provider.test
@@||auth.example^$popup,domain=provider.test
||ignore.example^$popup
||ignore.example^$popup,badfilter
||unsupported.example^$popup,redirect=noop.js"])
        .unwrap();
        let popup = rules.popup_rules();
        assert!(popup.blocks("https://provider.test/file", "https://ad.example/", "GET"));
        assert!(!popup.blocks(
            "https://provider.test/file",
            "https://provider.test/next",
            "GET"
        ));
        assert!(!popup.blocks("https://provider.test/file", "https://auth.example/", "GET"));
        assert!(!popup.blocks("https://unrelated.test/", "https://ignore.example/", "GET"));
        assert!(!popup.blocks(
            "https://unrelated.test/",
            "https://unsupported.example/",
            "GET"
        ));
        assert!(!popup.blocks("https://unrelated.test/", "https://ad.example/", "GET"));
        let native = String::from_utf8_lossy(&rules.native_parts()[0]);
        assert!(!native.contains("auth.example"));
        assert!(!native.contains("provider.test"));
    }

    #[test]
    fn official_easylist_blocks_datanodes_third_party_popups() {
        let rules = BlockingRules::bundled(FilterLanguage::English).unwrap();
        let popup = rules.popup_rules();
        assert!(popup.blocks(
            "https://datanodes.to/file",
            "https://unrelated-ad.example/",
            "GET"
        ));
        assert!(!popup.blocks(
            "https://datanodes.to/file",
            "https://datanodes.to/continue",
            "GET"
        ));
    }
}
