//! Limited, locally implemented scriptlets. Subscription arguments are data,
//! never JavaScript source. Unsupported operations and scopes remain inert.
use super::rules::BlockingError;
use serde::Serialize;

const MAX_RULES: usize = 10_000;
const MAX_ARG: usize = 256;
const MAX_SOURCE: usize = 2 * 1024 * 1024;
const RUNTIME: &str = include_str!("click_layers.js");

#[derive(Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Operation {
    Listener { event: String, needle: String },
    All,
}

#[derive(Serialize)]
struct Rule {
    include: Vec<String>,
    exclude: Vec<String>,
    exception: bool,
    operation: Operation,
}

#[derive(Default)]
pub(super) struct Scriptlets(Vec<Rule>);

impl Scriptlets {
    pub(super) fn record(&mut self, line: &str) -> Result<(), BlockingError> {
        if let Some(rule) = parse(line) {
            if self.0.len() >= MAX_RULES {
                return Err(BlockingError::Limit("scriptlet rules"));
            }
            self.0.push(rule);
        }
        Ok(())
    }

    pub(super) fn source(self) -> Result<Option<String>, BlockingError> {
        if !self.0.iter().any(|r| !r.exception) {
            return Ok(None);
        }
        let data = serde_json::to_string(&self.0).map_err(BlockingError::Encoding)?;
        if data.len() > MAX_SOURCE {
            return Err(BlockingError::Limit("scriptlet source"));
        }
        Ok(Some(format!("({RUNTIME})({data});")))
    }
}

fn host(value: &str) -> Option<String> {
    let value = value.trim_end_matches('.');
    if value.len() > 253 || !value.contains('.') || !value.is_ascii() {
        return None;
    }
    value
        .split('.')
        .all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .then(|| value.to_ascii_lowercase())
}

fn literal(value: &str) -> Option<String> {
    (!value.is_empty()
        && value.len() <= MAX_ARG
        && !value.starts_with(['/', '!'])
        && !value.contains('\\')
        && !value.chars().any(char::is_control))
    .then(|| value.to_owned())
}

fn parse(line: &str) -> Option<Rule> {
    let line = line.trim();
    if line.starts_with(['!', '[']) {
        return None;
    }
    let (domains, invocation, exception) =
        if let Some((domains, invocation)) = line.split_once("#@#+js(") {
            (domains, invocation, true)
        } else {
            let (domains, invocation) = line.split_once("##+js(")?;
            (domains, invocation, false)
        };
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    if !domains.is_empty() {
        for raw in domains.split(',') {
            let raw = raw.trim();
            if let Some(raw) = raw.strip_prefix('~') {
                exclude.push(host(raw)?);
            } else {
                include.push(host(raw)?);
            }
        }
    }
    // Never enable rules globally or widen an unsupported domain scope.
    if include.is_empty() && !exception {
        return None;
    }
    let args = invocation
        .strip_suffix(')')?
        .split(',')
        .map(str::trim)
        .collect::<Vec<_>>();
    let operation = match args.as_slice() {
        [""] if exception => Operation::All,
        ["aeld" | "addEventListener-defuser", event, needle]
            if matches!(
                *event,
                "click"
                    | "mousedown"
                    | "mouseup"
                    | "pointerdown"
                    | "pointerup"
                    | "touchstart"
                    | "touchend"
            ) =>
        {
            Operation::Listener {
                event: (*event).into(),
                needle: literal(needle)?,
            }
        }
        _ => return None,
    };
    Some(Rule {
        include,
        exclude,
        exception,
        operation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BlockingRules;

    #[test]
    fn only_scoped_allowlisted_literal_operations_are_compiled() {
        let body = "||ads.example^\nprovider.test##+js(aeld, click, pop)\nprovider.test,~safe.provider.test##+js(aeld, click, appendChild)\nprovider.test#@#+js(addEventListener-defuser, click, pop)\nprovider.test##+js(acs, String.fromCharCode, atob)\nprovider.test##+js(ra, disabled, .downloadbtn)\nprovider.test##+js(aeld, click, /.*\\\\n/)\n##+js(aeld, click, global)\nprovider.*##+js(aeld, click, wildcard)";
        let compiled = BlockingRules::compile([body]).unwrap();
        let source = compiled.scriptlet_source().unwrap();
        assert!(source.contains(r#""needle":"pop""#));
        assert!(source.contains(r#""exception":true"#));
        assert!(source.contains(r#""exclude":["safe.provider.test"]"#));
        // Aborting an entire page script can disable legitimate initialization.
        assert!(!source.contains(r#""needle":"atob""#));
        for unwanted in ["downloadbtn", "wildcard", r#""needle":"global""#] {
            assert!(!source.contains(unwanted));
        }
        assert!(parse("provider.test##+js(aeld, click, /regex/)").is_none());
        assert!(parse("provider.test##+js(aeld, click, pop, elements, div)").is_none());
    }
}
