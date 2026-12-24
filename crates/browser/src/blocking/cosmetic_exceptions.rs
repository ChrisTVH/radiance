//! Translate scoped cosmetic exceptions without creating new hiding rules.
use super::rules::BlockingError;
use adblock::{
    content_blocking::{CbRule, CbType},
    filters::cosmetic::{CosmeticFilter, CosmeticFilterMask},
};
use std::collections::{BTreeSet, HashMap, HashSet};

// Bound amplification when many matching rules share long domain exceptions.
const MAX_ASSOCIATIONS: usize = 500_000;
const MAX_ASSOCIATION_BYTES: usize = 32 * 1024 * 1024;
const MAX_DOMAIN_COMPARISONS: usize = 4_000_000;

struct Budget {
    associations: usize,
    bytes: usize,
    comparisons: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            associations: MAX_ASSOCIATIONS,
            bytes: MAX_ASSOCIATION_BYTES,
            comparisons: MAX_DOMAIN_COMPARISONS,
        }
    }
}

impl Budget {
    fn reserve(&mut self, count: usize, bytes: usize) -> Result<(), BlockingError> {
        self.associations = self
            .associations
            .checked_sub(count)
            .ok_or(BlockingError::Limit("cosmetic domain associations"))?;
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or(BlockingError::Limit("cosmetic domain and selector bytes"))?;
        Ok(())
    }

    fn compare(&mut self, count: usize) -> Result<(), BlockingError> {
        self.comparisons = self
            .comparisons
            .checked_sub(count)
            .ok_or(BlockingError::Limit("cosmetic domain comparisons"))?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct CosmeticExceptions {
    scopes: HashMap<String, Scope>,
    budget: Budget,
}

#[derive(Default)]
struct Scope {
    domains: BTreeSet<String>,
    all: bool,
}

impl CosmeticExceptions {
    pub(super) fn record(&mut self, rule: CosmeticFilter) -> Result<(), BlockingError> {
        if rule.action.is_some() || rule.mask.contains(CosmeticFilterMask::SCRIPT_INJECT) {
            return Ok(());
        }
        let Some(selector) = rule.plain_css_selector() else {
            return Ok(());
        };
        if !self.scopes.contains_key(selector) {
            self.budget.reserve(1, selector.len())?;
            self.scopes.insert(selector.to_owned(), Scope::default());
        }
        let scope = self.scopes.get_mut(selector).expect("scope inserted above");
        if scope.all {
            return Ok(());
        }
        // Unsupported entity or negative-domain exceptions might apply to
        // ordinary pages. Conservatively omit only their matching selector.
        if rule.entities.is_some() || rule.not_entities.is_some() || rule.not_hostnames.is_some() {
            scope.all = true;
            return Ok(());
        }
        match CbRule::try_from(rule) {
            Ok(converted) => match converted.trigger.unless_domain {
                Some(domains) => {
                    for mut domain in domains {
                        domain.make_ascii_lowercase();
                        if !scope.domains.contains(&domain) {
                            self.budget.reserve(1, domain.len())?;
                            scope.domains.insert(domain);
                        }
                    }
                }
                None => scope.all = true,
            },
            Err(_) => scope.all = true,
        }
        Ok(())
    }

    pub(super) fn apply(&mut self, rules: &mut Vec<CbRule>) -> Result<(), BlockingError> {
        for rule in rules
            .iter_mut()
            .filter(|rule| rule.action.typ == CbType::CssDisplayNone)
        {
            // The converter emits bare cosmetic hostnames. ABP hostnames also
            // cover their subdomains; WebKit requires an explicit leading '*'.
            for domains in [&mut rule.trigger.if_domain, &mut rule.trigger.unless_domain]
                .into_iter()
                .flatten()
            {
                normalize_domains(domains, &mut self.budget)?;
            }
        }
        // A duplicate CSS rule with the same selector and scope has the same
        // effect. Deduplicate before duplicating any exception domains; keys
        // borrow the rules so no duplicate domain/selector strings are cloned.
        let mut seen = HashSet::new();
        let unique: Vec<bool> = rules
            .iter()
            .map(|rule| {
                let trigger = &rule.trigger;
                if rule.action.typ != CbType::CssDisplayNone
                    || trigger.url_filter != ".*"
                    || trigger.url_filter_is_case_sensitive.is_some()
                    || trigger.resource_type.is_some()
                    || !trigger.load_type.is_empty()
                    || trigger.if_top_url.is_some()
                    || trigger.unless_top_url.is_some()
                {
                    return true;
                }
                seen.insert((
                    rule.action.selector.as_deref(),
                    trigger.if_domain.as_deref(),
                    trigger.unless_domain.as_deref(),
                ))
            })
            .collect();
        drop(seen);
        let mut unique = unique.into_iter();
        rules.retain(|_| unique.next().unwrap_or(true));
        let mut result = Ok(());
        rules.retain_mut(|rule| {
            if result.is_err() {
                return false;
            }
            match self.retain_rule(rule) {
                Ok(retain) => retain,
                Err(error) => {
                    result = Err(error);
                    false
                }
            }
        });
        result
    }

    /// Apply only to hiding rules with the exact same selector.
    fn retain_rule(&mut self, rule: &mut CbRule) -> Result<bool, BlockingError> {
        if rule.action.typ != CbType::CssDisplayNone {
            return Ok(true);
        }
        let Some(scope) = rule
            .action
            .selector
            .as_ref()
            .and_then(|s| self.scopes.get(s))
        else {
            return Ok(true);
        };
        if scope.all {
            return Ok(false);
        }
        if let Some(domains) = &mut rule.trigger.if_domain {
            self.budget
                .compare(domains.len().saturating_mul(scope.domains.len()))?;
            // A native if-domain and unless-domain cannot coexist. If a
            // narrower exempt subtree overlaps a wildcard target, omit that
            // target conservatively rather than hiding exempt content.
            domains.retain(|domain| {
                let host = domain.trim_start_matches('*');
                !scope
                    .domains
                    .iter()
                    .any(|exception| covers(exception, host) || covers(host, exception))
            });
            return Ok(!domains.is_empty());
        }
        if rule.trigger.if_top_url.is_some() || rule.trigger.unless_top_url.is_some() {
            return Ok(false);
        }
        let excluded = rule.trigger.unless_domain.get_or_insert_with(Vec::new);
        // The normalized original prefix is sorted. Use binary searches,
        // charge the expansion before cloning any new strings, then sort once.
        let original = excluded.len();
        let contains = |domains: &[String], domain: &str| {
            domains
                .binary_search_by(|item| item.trim_start_matches('*').cmp(domain))
                .is_ok()
        };
        let mut count = 0usize;
        let mut bytes = 0usize;
        self.budget.compare(scope.domains.len())?;
        for domain in &scope.domains {
            if !contains(excluded, domain) {
                count = count.saturating_add(1);
                bytes = bytes.saturating_add(domain.len().saturating_add(1));
            }
        }
        self.budget.reserve(count, bytes)?;
        for domain in &scope.domains {
            if !contains(&excluded[..original], domain) {
                excluded.push(format!("*{domain}"));
            }
        }
        excluded.sort_unstable();
        Ok(true)
    }
}

fn normalize_domains(domains: &mut Vec<String>, budget: &mut Budget) -> Result<(), BlockingError> {
    for domain in domains.iter_mut() {
        domain.make_ascii_lowercase();
        if domain.starts_with('*') {
            domain.remove(0);
        }
    }
    domains.sort_unstable();
    domains.dedup();
    let bytes = domains.iter().fold(0usize, |total, domain| {
        total.saturating_add(domain.len().saturating_add(1))
    });
    budget.reserve(domains.len(), bytes)?;
    for domain in domains.iter_mut() {
        domain.insert(0, '*');
    }
    Ok(())
}

fn covers(parent: &str, host: &str) -> bool {
    host == parent
        || host
            .strip_suffix(parent)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_overlap_is_label_aware() {
        assert!(covers("example.com", "example.com"));
        assert!(covers("example.com", "a.example.com"));
        assert!(!covers("example.com", "notexample.com"));
        assert!(!covers("example.com", "example.com.other"));
    }

    #[test]
    fn exception_expansion_is_bounded_before_cloning() {
        let mut exceptions = CosmeticExceptions::default();
        exceptions.budget.associations = 3;
        exceptions.scopes.insert(
            ".banner".into(),
            Scope {
                domains: ["one.example", "two.example"]
                    .map(str::to_owned)
                    .into_iter()
                    .collect(),
                all: false,
            },
        );
        let mut rule: CbRule = serde_json::from_str(r#"{"action":{"type":"css-display-none","selector":".banner"},"trigger":{"url-filter":".*"}}"#).unwrap();
        assert!(exceptions.retain_rule(&mut rule).unwrap());
        let mut another: CbRule = serde_json::from_str(r#"{"action":{"type":"css-display-none","selector":".banner"},"trigger":{"url-filter":".*"}}"#).unwrap();
        assert!(matches!(
            exceptions.retain_rule(&mut another),
            Err(BlockingError::Limit(_))
        ));
        assert!(another.trigger.unless_domain.as_ref().unwrap().is_empty());
    }
}
