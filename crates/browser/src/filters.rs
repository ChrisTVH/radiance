//! Compile ABP-style subscriptions into WebKit's native content-blocking format.

use adblock::{
    content_blocking::{CbRule, CbRuleEquivalent},
    lists::{FilterSet, ParseOptions, ParsedLine, parse_filter},
};
use std::{error::Error, fmt};

use super::subscriptions::{FilterLanguage, SOURCES};

/// Check individual candidates without compiling the aggregate a second time.
pub(super) fn convertible_line(line: &str) -> bool {
    match parse_filter(line, true, ParseOptions::default()) {
        Ok(ParsedLine::Network(rule)) => {
            !rule.is_badfilter() && CbRuleEquivalent::try_from(rule).is_ok()
        }
        Ok(ParsedLine::Cosmetic(rule)) => CbRule::try_from(rule).is_ok(),
        Err(_) => false,
    }
}

/// Native rules retain the converter's order so that exceptions follow blocking rules.
pub struct BlockingRules {
    json: Vec<u8>,
    converted: usize,
    native_rules: usize,
}

#[derive(Debug)]
pub enum BlockingError {
    Conversion,
    Empty,
    Encoding(serde_json::Error),
}

impl fmt::Display for BlockingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conversion => f.write_str("Could not convert content-blocking rules"),
            Self::Empty => f.write_str("No compatible content-blocking rules were found"),
            Self::Encoding(error) => write!(f, "Could not encode content-blocking rules: {error}"),
        }
    }
}

impl Error for BlockingError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Encoding(error) => Some(error),
            _ => None,
        }
    }
}

impl BlockingRules {
    /// Offline defaults; no website or subscription request is made on startup.
    pub fn bundled(language: FilterLanguage) -> Result<Self, BlockingError> {
        Self::compile(
            SOURCES
                .iter()
                .filter(|source| source.enabled(language))
                .map(|source| source.bundled),
        )
    }

    /// Convert subscriptions together so badfilter and exceptions are considered globally.
    ///
    /// WebKit's content-blocking format cannot represent every ABP filter.
    /// The converted source count is exposed separately from the native-rule count.
    pub fn compile<'a>(lists: impl IntoIterator<Item = &'a str>) -> Result<Self, BlockingError> {
        // Conversion requires raw filter information, which the library only retains in debug mode.
        let mut filters = FilterSet::new(true);
        for list in lists {
            filters.add_filter_list(list.to_owned(), ParseOptions::default());
        }
        let (rules, converted) = filters
            .into_content_blocking()
            .map_err(|()| BlockingError::Conversion)?;
        if rules.is_empty() || converted.is_empty() {
            return Err(BlockingError::Empty);
        }
        let json = serde_json::to_vec(&rules).map_err(BlockingError::Encoding)?;
        Ok(Self {
            json,
            converted: converted.len(),
            native_rules: rules.len(),
        })
    }

    pub fn json(&self) -> &[u8] {
        &self.json
    }

    pub fn converted_count(&self) -> usize {
        self.converted
    }

    pub fn native_rule_count(&self) -> usize {
        self.native_rules
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_network_cosmetic_and_exception_rules_together() {
        let compiled = BlockingRules::compile([
            "||ads.example^\n##.ad-banner\n||disabled.example^",
            "@@||ads.example/allowed.js\n||disabled.example^$badfilter",
        ])
        .unwrap();
        let json: Vec<serde_json::Value> = serde_json::from_slice(compiled.json()).unwrap();
        assert_eq!(json.len(), compiled.native_rule_count());
        assert!(compiled.converted_count() >= 3);
        let kinds: Vec<_> = json.iter().map(|rule| &rule["action"]["type"]).collect();
        assert!(kinds.iter().any(|kind| **kind == "block"));
        assert!(kinds.iter().any(|kind| **kind == "css-display-none"));
        assert!(kinds.iter().any(|kind| **kind == "ignore-previous-rules"));
        assert!(!String::from_utf8_lossy(compiled.json()).contains("disabled"));
    }

    #[test]
    fn advanced_domain_rules_cannot_abort_conversion() {
        // The parser checks public suffixes in "to" options before the
        // content-blocking converter can decide if the rule is supported.
        let compiled = BlockingRules::compile(["||ads.example^\n||test.invalid^$to=com"]).unwrap();
        assert!(compiled.converted_count() >= 1);
    }

    #[test]
    fn empty_or_incompatible_lists_are_not_reported_as_protection() {
        assert!(matches!(
            BlockingRules::compile(["! no filters"]),
            Err(BlockingError::Empty)
        ));
    }

    #[test]
    fn bundled_subscriptions_generate_native_rules() {
        let english = BlockingRules::bundled(FilterLanguage::English).unwrap();
        let spanish = BlockingRules::bundled(FilterLanguage::Spanish).unwrap();
        assert!(english.converted_count() > 10_000);
        assert!(english.native_rule_count() > 10_000);
        assert!(spanish.converted_count() > english.converted_count());
    }
}
