//! Compile ABP-style subscriptions into WebKit's native content-blocking format.

use super::{
    cosmetic_exceptions::CosmeticExceptions,
    denyallow::DenyAllow,
    popup::{self, PopupRules},
    scriptlets::Scriptlets,
};
use adblock::{
    content_blocking::{CbRule, CbRuleEquivalent, CbType},
    filters::{cosmetic::CosmeticFilterMask, network::NetworkFilterMask},
    lists::{FilterSet, ParseOptions, ParsedLine, parse_filter},
};
use std::{
    error::Error,
    fmt,
    io::{self, Write},
    sync::Arc,
};

/// Check individual candidates without compiling the aggregate a second time.
pub(super) fn convertible_line(line: &str) -> bool {
    match parse_filter(line, true, ParseOptions::default()) {
        Ok(ParsedLine::Network(rule)) => {
            !rule.is_badfilter()
                && !rule.mask.intersects(NetworkFilterMask::FROM_ANY_METHODS)
                && CbRuleEquivalent::try_from(rule).is_ok()
        }
        Ok(ParsedLine::Cosmetic(rule)) => {
            !rule.mask.contains(CosmeticFilterMask::UNHIDE) && CbRule::try_from(rule).is_ok()
        }
        Err(_) => false,
    }
}

// WebKit's ContentExtensionParser.cpp accepts at most 150,000 rules per list.
const MAX_NATIVE_RULES: usize = 150_000;
const MAX_NATIVE_PARTS: usize = 16;
const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_INPUT_LINES: usize = 1_000_000;
const MAX_INPUT_SOURCES: usize = 128;
pub(super) const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_PHYSICAL_RULES: usize = 600_000;
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Native rules retain the converter's order so that exceptions follow blocking rules.
pub struct BlockingRules {
    parts: Vec<Vec<u8>>,
    converted: usize,
    native_rules: usize,
    popup: Arc<PopupRules>,
    scriptlet_source: Option<String>,
}

#[derive(Debug)]
pub enum BlockingError {
    Conversion,
    Empty,
    Partition,
    Limit(&'static str),
    Encoding(serde_json::Error),
}

impl fmt::Display for BlockingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conversion => f.write_str("Could not convert content-blocking rules"),
            Self::Empty => f.write_str("No compatible content-blocking rules were found"),
            Self::Partition => {
                f.write_str("Could not safely partition the native content-blocking rules")
            }
            Self::Limit(limit) => {
                write!(f, "Content-blocking compilation exceeded the {limit} limit")
            }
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
    /// Convert subscriptions together so badfilter and exceptions are considered globally.
    ///
    /// WebKit's content-blocking format cannot represent every ABP filter.
    /// The converted source count is exposed separately from the native-rule count.
    pub fn compile<'a>(lists: impl IntoIterator<Item = &'a str>) -> Result<Self, BlockingError> {
        // Conversion requires raw filter information, which the library only retains in debug mode.
        let mut filters = FilterSet::new(true);
        let mut popup_text = String::new();
        let mut exceptions = CosmeticExceptions::default();
        let mut scriptlets = Scriptlets::default();
        let mut denyallow = DenyAllow::default();
        let mut remaining_bytes = MAX_INPUT_BYTES;
        let mut remaining_lines = MAX_INPUT_LINES;
        for (index, list) in lists.into_iter().enumerate() {
            if index >= MAX_INPUT_SOURCES {
                return Err(BlockingError::Limit("input sources"));
            }
            remaining_bytes = remaining_bytes
                .checked_sub(list.len())
                .ok_or(BlockingError::Limit("input bytes"))?;
            let mut normal = String::with_capacity(list.len());
            for line in list.lines() {
                remaining_lines = remaining_lines
                    .checked_sub(1)
                    .ok_or(BlockingError::Limit("input lines"))?;
                if line.len() > MAX_LINE_BYTES {
                    return Err(BlockingError::Limit("input line bytes"));
                }
                if line.contains("denyallow=")
                    && line.rsplit_once('$').is_some_and(|(_, options)| {
                        options
                            .split(',')
                            .any(|option| option.starts_with("denyallow="))
                    })
                {
                    denyallow.record(line)?;
                    continue;
                }
                if line.contains("##+js(") || line.contains("#@#+js(") {
                    scriptlets.record(line)?;
                    // Never hand scriptlet expressions to the native converter.
                    continue;
                }
                if line.contains("popup")
                    && let Some(rule) = popup::translate(line)
                {
                    popup_text.push_str(&rule);
                    popup_text.push('\n');
                    continue;
                }
                // Both constructs require these literal markers. Consult the
                // parser flags, not substrings, before removing a rule.
                if line.contains("#@") || line.contains("method") {
                    match parse_filter(line, true, ParseOptions::default()) {
                        Ok(ParsedLine::Cosmetic(rule))
                            if rule.mask.contains(CosmeticFilterMask::UNHIDE) =>
                        {
                            exceptions.record(rule)?;
                            continue;
                        }
                        // The locked converter discards the HTTP method mask.
                        // Never turn a restricted block or allow into a global one.
                        Ok(ParsedLine::Network(rule))
                            if rule.mask.intersects(NetworkFilterMask::FROM_ANY_METHODS) =>
                        {
                            continue;
                        }
                        _ => {}
                    }
                }
                normal.push_str(line);
                normal.push('\n');
            }
            filters.add_filter_list(normal, ParseOptions::default());
        }
        let (mut rules, converted) = filters
            .into_content_blocking()
            .map_err(|()| BlockingError::Conversion)?;
        if rules.len() > MAX_PHYSICAL_RULES {
            return Err(BlockingError::Limit("converted rules"));
        }
        exceptions.apply(&mut rules)?;
        if rules.is_empty() || converted.is_empty() {
            return Err(BlockingError::Empty);
        }
        let mut parts = encode_parts(&rules, MAX_NATIVE_RULES)?;
        let (denyallow_rules, denyallow_converted) = denyallow.compile()?;
        let mut native_rules = rules.len();
        if !denyallow_rules.is_empty() {
            // Exceptions are already owned by the main list. Borrow them for
            // this partition rather than cloning its potentially large suffix.
            let exceptions = rules
                .iter()
                .filter(|rule| rule.action.typ == CbType::IgnorePreviousRules);
            let exception_count = exceptions.clone().count();
            let additional = denyallow_rules.len() + exception_count;
            let previous_physical = rules.len() + (parts.len() - 1) * exception_count;
            if parts.len() >= MAX_NATIVE_PARTS
                || additional > MAX_NATIVE_RULES
                || previous_physical + additional > MAX_PHYSICAL_RULES
            {
                return Err(BlockingError::Limit("native destination exclusions"));
            }
            let mut budget = MAX_OUTPUT_BYTES
                .checked_sub(parts.iter().map(Vec::len).sum())
                .ok_or(BlockingError::Limit("output bytes"))?;
            let partition = denyallow_rules.iter().chain(exceptions).collect::<Vec<_>>();
            parts.push(encode_json(&partition, &mut budget)?);
            native_rules += denyallow_rules.len();
        }
        let mut popup_filters = FilterSet::new(false);
        popup_filters.add_filter_list(popup_text, ParseOptions::default());
        Ok(Self {
            parts,
            converted: converted.len() + denyallow_converted,
            native_rules,
            popup: Arc::new(PopupRules::compile(popup_filters)),
            scriptlet_source: scriptlets.source()?,
        })
    }

    /// A complete group of JSON arrays; every part must be installed together.
    pub fn native_parts(&self) -> &[Vec<u8>] {
        &self.parts
    }

    pub fn scriptlet_source(&self) -> Option<&str> {
        self.scriptlet_source.as_deref()
    }

    pub fn popup_rules(&self) -> Arc<PopupRules> {
        self.popup.clone()
    }

    pub fn converted_count(&self) -> usize {
        self.converted
    }

    /// Aggregate native rules before repeating exception suffixes across parts.
    pub fn native_rule_count(&self) -> usize {
        self.native_rules
    }
}

// WebKit's ignore-previous-rules action only applies within its own list.
// Preserve the exact global exception suffix in every part, and refuse to
// partition an action sequence whose semantics cannot be represented this way.
fn encode_parts(rules: &[CbRule], cap: usize) -> Result<Vec<Vec<u8>>, BlockingError> {
    encode_with_limits(rules, cap, MAX_PHYSICAL_RULES, MAX_OUTPUT_BYTES)
}

fn encode_with_limits(
    rules: &[CbRule],
    cap: usize,
    max_rules: usize,
    max_bytes: usize,
) -> Result<Vec<Vec<u8>>, BlockingError> {
    if rules.len() > max_rules {
        return Err(BlockingError::Limit("physical rules"));
    }
    let mut remaining = max_bytes;
    if rules.len() <= cap {
        return Ok(vec![encode_json(rules, &mut remaining)?]);
    }
    let split = rules
        .iter()
        .position(|rule| rule.action.typ == CbType::IgnorePreviousRules)
        .unwrap_or(rules.len());
    let (actions, exceptions) = rules.split_at(split);
    if actions.is_empty()
        || actions.iter().any(|rule| {
            !matches!(
                rule.action.typ,
                CbType::Block | CbType::CssDisplayNone | CbType::BlockCookies
            )
        })
        || exceptions
            .iter()
            .any(|rule| rule.action.typ != CbType::IgnorePreviousRules)
    {
        return Err(BlockingError::Partition);
    }
    let capacity = cap
        .checked_sub(exceptions.len())
        .filter(|&n| n > 0)
        .ok_or(BlockingError::Partition)?;
    let count = actions.len().div_ceil(capacity);
    if count > MAX_NATIVE_PARTS {
        return Err(BlockingError::Limit("native partitions"));
    }
    if rules
        .len()
        .saturating_add((count - 1).saturating_mul(exceptions.len()))
        > max_rules
    {
        return Err(BlockingError::Limit("physical rules"));
    }
    // Balance the arrays without rearranging or dropping any rule.
    let size = actions.len().div_ceil(count);
    actions
        .chunks(size)
        .map(|chunk| {
            let part: Vec<_> = chunk.iter().chain(exceptions).collect();
            encode_json(&part, &mut remaining)
        })
        .collect()
}

// adblock-rust stores resource types in a HashSet, whose serialization order
// changes between processes. Canonicalize only that unordered set; preserve
// the order of every rule and all native action semantics for persistent caches.
#[derive(serde::Serialize)]
struct CanonicalRule<'a> {
    action: &'a adblock::content_blocking::CbAction,
    trigger: CanonicalTrigger<'a>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "kebab-case")]
struct CanonicalTrigger<'a> {
    url_filter: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    url_filter_is_case_sensitive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_domain: Option<&'a Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unless_domain: Option<&'a Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource_type: Option<Vec<&'a adblock::content_blocking::CbResourceType>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    load_type: &'a Vec<adblock::content_blocking::CbLoadType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_top_url: Option<&'a Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unless_top_url: Option<&'a Vec<String>>,
}

impl<'a> From<&'a CbRule> for CanonicalRule<'a> {
    fn from(rule: &'a CbRule) -> Self {
        use adblock::content_blocking::CbResourceType;
        let trigger = &rule.trigger;
        Self {
            action: &rule.action,
            trigger: CanonicalTrigger {
                url_filter: &trigger.url_filter,
                url_filter_is_case_sensitive: trigger.url_filter_is_case_sensitive,
                if_domain: trigger.if_domain.as_ref(),
                unless_domain: trigger.unless_domain.as_ref(),
                resource_type: trigger.resource_type.as_ref().map(|types| {
                    let mut types = types.iter().collect::<Vec<_>>();
                    types.sort_by_key(|v| match v {
                        CbResourceType::Document => 0,
                        CbResourceType::Image => 1,
                        CbResourceType::StyleSheet => 2,
                        CbResourceType::Script => 3,
                        CbResourceType::Font => 4,
                        CbResourceType::Raw => 5,
                        CbResourceType::SvgDocument => 6,
                        CbResourceType::Media => 7,
                        CbResourceType::Popup => 8,
                    });
                    types
                }),
                load_type: &trigger.load_type,
                if_top_url: trigger.if_top_url.as_ref(),
                unless_top_url: trigger.unless_top_url.as_ref(),
            },
        }
    }
}

struct CanonicalRules<'a, T>(&'a [T]);

impl<T: std::borrow::Borrow<CbRule>> serde::Serialize for CanonicalRules<'_, T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for rule in self.0 {
            seq.serialize_element(&CanonicalRule::from(rule.borrow()))?;
        }
        seq.end()
    }
}

// Stream into a bounded buffer instead of allocating an arbitrarily large
// JSON array and discovering its size afterwards. The budget is shared by
// every partition, including its repeated network exceptions.
fn encode_json<T: std::borrow::Borrow<CbRule>>(
    value: &[T],
    remaining: &mut usize,
) -> Result<Vec<u8>, BlockingError> {
    struct BoundedWriter {
        bytes: Vec<u8>,
        remaining: usize,
        exceeded: bool,
    }
    impl Write for BoundedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let Some(remaining) = self.remaining.checked_sub(buf.len()) else {
                self.exceeded = true;
                return Err(io::Error::other("content-blocking output byte limit"));
            };
            self.bytes.extend_from_slice(buf);
            self.remaining = remaining;
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = BoundedWriter {
        bytes: Vec::new(),
        remaining: *remaining,
        exceeded: false,
    };
    if let Err(error) = serde_json::to_writer(&mut writer, &CanonicalRules(value)) {
        return Err(if writer.exceeded {
            BlockingError::Limit("output bytes")
        } else {
            BlockingError::Encoding(error)
        });
    }
    *remaining = writer.remaining;
    Ok(writer.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FilterLanguage;

    #[test]
    fn literal_denyallow_in_url_is_not_a_modifier() {
        let rules = BlockingRules::compile(["||cdn.test/path/denyallow=value$image"]).unwrap();
        assert!(String::from_utf8_lossy(&rules.native_parts()[0]).contains("denyallow=value"));
    }

    #[test]
    fn identical_filter_content_has_stable_native_bytes() {
        let lists = [
            "||ads.test^$image,script,stylesheet,font,media\n@@||ads.test/allowed$script,image\n##.panel",
        ];
        let first = BlockingRules::compile(lists).unwrap();
        for _ in 0..10 {
            assert_eq!(
                BlockingRules::compile(lists).unwrap().native_parts(),
                first.native_parts()
            );
        }
    }

    #[test]
    fn compiles_network_cosmetic_and_exception_rules_together() {
        let compiled = BlockingRules::compile([
            "||ads.example^\n##.ad-banner\n||disabled.example^",
            "@@||ads.example/allowed.js\n||disabled.example^$badfilter",
        ])
        .unwrap();
        let json: Vec<serde_json::Value> =
            serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        assert_eq!(json.len(), compiled.native_rule_count());
        assert!(compiled.converted_count() >= 3);
        let kinds: Vec<_> = json.iter().map(|rule| &rule["action"]["type"]).collect();
        assert!(kinds.iter().any(|kind| **kind == "block"));
        assert!(kinds.iter().any(|kind| **kind == "css-display-none"));
        assert!(kinds.iter().any(|kind| **kind == "ignore-previous-rules"));
        assert!(!String::from_utf8_lossy(&compiled.native_parts()[0]).contains("disabled"));
    }

    #[test]
    fn orphan_cosmetic_exception_never_hides_unrelated_content() {
        let compiled =
            BlockingRules::compile(["||ads.example^\nexception.example#@#[class^=\"css-\"]"])
                .unwrap();
        assert!(!convertible_line("exception.example#@#[class^=\"css-\"]"));
        let rules: Vec<CbRule> = serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        assert!(rules.iter().all(|r| r.action.typ != CbType::CssDisplayNone));
        assert!(rules.iter().any(|r| r.action.typ == CbType::Block));
    }

    #[test]
    fn matching_cosmetic_exceptions_only_modify_their_selector_and_domain() {
        let compiled = BlockingRules::compile([
            "##.banner\n~already.example##.promo\nfirst.example,second.example##.scoped\n##.untouched\n||ads.example^",
            "one.example,two.example#@#.banner\nthree.example#@#.banner\nfirst.example#@#.scoped\nexcept.example#@#.promo\n@@||ads.example/allow",
        ]).unwrap();
        let rules: Vec<CbRule> = serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        let find = |selector| {
            rules
                .iter()
                .find(|r| r.action.selector.as_deref() == Some(selector))
                .unwrap()
        };
        assert_eq!(
            find(".banner").trigger.unless_domain.as_deref().unwrap(),
            ["*one.example", "*three.example", "*two.example"]
        );
        assert_eq!(
            find(".promo").trigger.unless_domain.as_deref().unwrap(),
            ["*already.example", "*except.example"]
        );
        assert_eq!(
            find(".scoped").trigger.if_domain.as_deref().unwrap(),
            ["*second.example"]
        );
        assert!(find(".untouched").trigger.unless_domain.is_none());
        assert_eq!(
            rules
                .iter()
                .filter(|r| r.action.typ == CbType::Block)
                .count(),
            1
        );
        assert!(
            rules
                .iter()
                .any(|r| r.action.typ == CbType::IgnorePreviousRules)
        );
    }

    #[test]
    fn unsupported_cosmetic_exception_never_creates_a_new_hide() {
        let compiled = BlockingRules::compile([
            "##.keep\n##.complex\n##.negated\n||ads.example^",
            "example.*#@#.complex\n~except.example#@#.negated\nexample.*#@#.never-hidden",
        ])
        .unwrap();
        let rules: Vec<CbRule> = serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        let selectors: Vec<_> = rules
            .iter()
            .filter_map(|r| r.action.selector.as_deref())
            .collect();
        // The parser rejects a syntactically invalid double negation; it
        // does not become an exception or a new global hiding rule.
        assert_eq!(selectors, [".keep", ".negated"]);
    }

    #[test]
    fn method_scoped_network_rules_do_not_widen_blocks_or_exceptions() {
        let rules = BlockingRules::compile([
            "||ordinary.example^\n||blocked-post.example^$method=POST\n@@||allowed-get.example^$method=GET\n||except-head.example^$method=~HEAD\n||method-in-url.example/path-method=POST",
        ]).unwrap();
        let json = String::from_utf8_lossy(&rules.native_parts()[0]);
        assert!(json.contains("ordinary") && json.contains("method-in-url"));
        assert!(
            !json.contains("blocked-post")
                && !json.contains("allowed-get")
                && !json.contains("except-head")
        );
        assert!(!convertible_line("||blocked-post.example^$method=POST"));
        assert!(!convertible_line("@@||allowed-get.example^$method=GET"));
        assert!(convertible_line("||method-in-url.example/path-method=POST"));
    }

    #[test]
    fn cosmetic_domains_include_subdomains_and_duplicate_scope_is_not_expanded_twice() {
        let compiled = BlockingRules::compile([
            "parent.example,notparent.example##.scoped\n~excluded.example##.generic\n##.duplicate\n##.duplicate\nparent.example##.unmatched",
            "child.parent.example#@#.scoped\nexcept.example#@#.duplicate\nexcept.example#@#.duplicate",
        ]).unwrap();
        let rules: Vec<CbRule> = serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        let select = |name| {
            rules
                .iter()
                .find(|r| r.action.selector.as_deref() == Some(name))
                .unwrap()
        };
        assert_eq!(
            select(".scoped").trigger.if_domain.as_deref().unwrap(),
            ["*notparent.example"]
        );
        assert_eq!(
            select(".generic").trigger.unless_domain.as_deref().unwrap(),
            ["*excluded.example"]
        );
        assert_eq!(
            select(".unmatched").trigger.if_domain.as_deref().unwrap(),
            ["*parent.example"]
        );
        assert_eq!(
            select(".duplicate")
                .trigger
                .unless_domain
                .as_deref()
                .unwrap(),
            ["*except.example"]
        );
        assert_eq!(
            rules
                .iter()
                .filter(|r| r.action.selector.as_deref() == Some(".duplicate"))
                .count(),
            1
        );
    }

    #[test]
    fn physical_output_limits_include_all_partitions_and_duplicate_exceptions() {
        let compiled = BlockingRules::compile([
            "||first.example^\n||second.example^\n||third.example^\n@@||first.example/allow",
        ])
        .unwrap();
        let rules: Vec<CbRule> = serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        assert!(matches!(
            encode_with_limits(&rules, 3, rules.len(), usize::MAX),
            Err(BlockingError::Limit("physical rules"))
        ));
        assert!(matches!(
            encode_with_limits(&rules, MAX_NATIVE_RULES, usize::MAX, 16),
            Err(BlockingError::Limit("output bytes"))
        ));
        assert!(matches!(
            BlockingRules::compile(["a".repeat(MAX_LINE_BYTES + 1).as_str()]),
            Err(BlockingError::Limit("input line bytes"))
        ));
    }

    #[test]
    fn partition_preserves_every_action_and_global_exception_suffix() {
        let compiled = BlockingRules::compile([
            "||first.example^\n||second.example^\n||third.example^\n##.banner\n@@||first.example/allow\n@@||third.example/allow",
        ]).unwrap();
        let original: Vec<CbRule> = serde_json::from_slice(&compiled.native_parts()[0]).unwrap();
        let split = original
            .iter()
            .position(|r| r.action.typ == CbType::IgnorePreviousRules)
            .unwrap();
        let suffix = &original[split..];
        let cap = suffix.len() + 2;
        let parts = encode_parts(&original, cap).unwrap();
        assert!(parts.len() > 1);
        let mut actions = Vec::new();
        for part in parts {
            let part: Vec<CbRule> = serde_json::from_slice(&part).unwrap();
            assert!(part.len() <= cap && part.ends_with(suffix));
            actions.extend_from_slice(&part[..part.len() - suffix.len()]);
        }
        assert_eq!(actions, original[..split]);
        let mut interleaved = original.clone();
        interleaved.swap(0, split);
        assert!(matches!(
            encode_parts(&interleaved, cap),
            Err(BlockingError::Partition)
        ));
        assert!(matches!(
            encode_parts(&original, suffix.len()),
            Err(BlockingError::Partition)
        ));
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
