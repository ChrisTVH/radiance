//! Compile a conservative subset of destination-exclusion script rules.
//! A separate native partition keeps the allow exceptions from accidentally
//! cancelling unrelated network or cosmetic blocks.
use super::rules::BlockingError;
use adblock::{
    content_blocking::{CbAction, CbResourceType, CbRule, CbTrigger, CbType},
    request::Request,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Ord, PartialOrd, Eq, PartialEq)]
struct Rule {
    sources: Vec<String>,
    allowed: Vec<String>,
}

#[derive(Default)]
pub(super) struct DenyAllow {
    blocks: BTreeSet<Rule>,
    disabled: BTreeSet<Rule>,
}

fn domains(raw: &str) -> Option<Vec<String>> {
    let mut result = Vec::new();
    for name in raw.split('|') {
        let name = name.to_ascii_lowercase();
        if !name.contains('.')
            || name.len() > 253
            || !name.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
        result.push(name);
    }
    if result.len() > 128 {
        return None;
    }
    result.sort();
    result.dedup();
    Some(result)
}

fn parse(line: &str) -> Option<(Rule, bool)> {
    let (pattern, options) = line.trim().split_once('$')?;
    if !matches!(pattern, "" | "*") {
        return None;
    }
    let (mut script, mut third, mut disabled) = (false, false, false);
    let (mut sources, mut allowed) = (None, None);
    for option in options.split(',') {
        match option {
            "script" if !script => script = true,
            "3p" | "third-party" if !third => third = true,
            "badfilter" if !disabled => disabled = true,
            _ if sources.is_none()
                && (option.starts_with("domain=") || option.starts_with("from=")) =>
            {
                sources = domains(option.split_once('=')?.1);
                sources.as_ref()?;
            }
            _ if allowed.is_none() && option.starts_with("denyallow=") => {
                allowed = domains(option.strip_prefix("denyallow=")?);
                allowed.as_ref()?;
            }
            _ => return None,
        }
    }
    (script && third).then_some((
        Rule {
            sources: sources?,
            allowed: allowed?,
        },
        disabled,
    ))
}

// Count the source/destination cross-product before any native allocation.
const MAX_SCOPED_ACTIONS: usize = 8192;

// WebKit's third-party definition is origin-based. Explicitly preserve
// same-site subdomains according to the adblock engine's public suffix rules.
fn same_site_base(source: &str) -> String {
    let from = format!("https://{source}/");
    let mut base = source;
    while let Some((_, parent)) = base.split_once('.') {
        if !parent.contains('.')
            || !Request::new(&format!("https://{parent}/"), &from, "script", "GET")
                .is_ok_and(|r| !r.is_third_party)
        {
            break;
        }
        base = parent;
    }
    base.to_owned()
}

fn scoped(source: &str, url_filter: String, typ: CbType) -> CbRule {
    CbRule {
        action: CbAction {
            typ,
            selector: None,
        },
        trigger: CbTrigger {
            url_filter,
            resource_type: Some([CbResourceType::Script].into_iter().collect()),
            if_domain: Some(vec![format!("*{source}")]),
            ..Default::default()
        },
    }
}

fn destination(host: &str) -> String {
    format!(
        r"^https?://([a-z0-9-]+\.)*{}(:[0-9]+)?/",
        host.replace('.', r"\.")
    )
}

impl DenyAllow {
    pub(super) fn record(&mut self, line: &str) -> Result<(), BlockingError> {
        if let Some((rule, disabled)) = parse(line) {
            if self.blocks.len() + self.disabled.len() >= 2048 {
                return Err(BlockingError::Limit("destination exclusion rules"));
            }
            if disabled {
                self.disabled.insert(rule);
            } else {
                self.blocks.insert(rule);
            }
        }
        Ok(())
    }

    pub(super) fn compile(self) -> Result<(Vec<CbRule>, usize), BlockingError> {
        let mut by_source = BTreeMap::<&str, Option<&[String]>>::new();
        let mut remaining = MAX_SCOPED_ACTIONS;
        for rule in self.blocks.difference(&self.disabled) {
            remaining = remaining
                .checked_sub(rule.sources.len() * (rule.allowed.len() + 2))
                .ok_or(BlockingError::Limit("destination exclusion actions"))?;
            for source in &rule.sources {
                by_source
                    .entry(source)
                    .and_modify(|scope| *scope = None)
                    .or_insert(Some(&rule.allowed));
            }
        }
        // Mark overlapping scopes by looking up label ancestors instead of
        // comparing every source against all others. Neither side is safe.
        let mut overlapping = BTreeSet::new();
        for &source in by_source.keys() {
            let mut current = source;
            while let Some((_, parent)) = current.split_once('.') {
                if by_source.contains_key(parent) {
                    overlapping.insert(source);
                    overlapping.insert(parent);
                }
                current = parent;
            }
        }
        let mut actions = Vec::new();
        let mut allows = Vec::new();
        let mut converted = 0;
        for (source, allowed) in by_source {
            let Some(allowed) = allowed else { continue };
            if overlapping.contains(source) {
                continue;
            }
            actions.push(scoped(source, "^https?://".into(), CbType::Block));
            let mut destinations = allowed.to_vec();
            destinations.push(same_site_base(source));
            destinations.sort();
            destinations.dedup();
            for host in destinations {
                allows.push(scoped(
                    source,
                    destination(&host),
                    CbType::IgnorePreviousRules,
                ));
            }
            converted += 1;
        }
        actions.extend(allows);
        Ok((actions, converted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_expansion_is_bounded_before_native_allocation() {
        let domains = (0..100)
            .map(|i| format!("domain-{i}.test"))
            .collect::<Vec<_>>()
            .join("|");
        let mut rules = DenyAllow::default();
        rules
            .record(&format!("*$3p,script,domain={domains},denyallow={domains}"))
            .unwrap();
        assert!(matches!(rules.compile(), Err(BlockingError::Limit(_))));
    }

    #[test]
    fn overlapping_sources_are_omitted_without_losing_unrelated_scopes() {
        let mut rules = DenyAllow::default();
        rules
            .record("*$3p,script,domain=one.test|deep.one.test|other.test,denyallow=cdn.test")
            .unwrap();
        let (native, count) = rules.compile().unwrap();
        assert_eq!(count, 1);
        assert!(
            native
                .iter()
                .all(|r| r.trigger.if_domain.as_deref().unwrap() == ["*other.test"])
        );
    }

    #[test]
    fn scoped_script_exclusion_preserves_allowlist_and_other_rules() {
        let mut rules = DenyAllow::default();
        rules
            .record("*$script,3p,denyallow=cdn.test|auth.test,domain=files.example")
            .unwrap();
        rules
            .record("*$script,3p,denyallow=cdn.test,domain=other.example")
            .unwrap();
        rules
            .record("*$script,3p,denyallow=cdn.test,domain=other.example,badfilter")
            .unwrap();
        rules
            .record("*$script,3p,denyallow=cdn.test,domain=files.*")
            .unwrap();
        let (rules, count) = rules.compile().unwrap();
        assert_eq!(count, 1);
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].action.typ, CbType::Block);
        assert!(
            rules[1..]
                .iter()
                .all(|r| r.action.typ == CbType::IgnorePreviousRules)
        );
        assert!(
            rules
                .iter()
                .all(|r| r.trigger.if_domain == Some(vec!["*files.example".into()]))
        );
        assert!(
            rules[1..]
                .iter()
                .any(|r| r.trigger.url_filter == destination("files.example"))
        );
        assert!(
            rules[1..]
                .iter()
                .any(|r| r.trigger.url_filter == destination("cdn.test"))
        );
    }
}
