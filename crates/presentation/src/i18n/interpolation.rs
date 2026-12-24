//! Named substitutions for localized phrases. Inserted data remains literal.

/// Replace named placeholders once, without interpreting inserted values as
/// templates. Unknown placeholders remain visible instead of losing content.
pub fn render(template: &str, arguments: &[(&str, &str)]) -> String {
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        result.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find('}') else { break };
        let key = &rest[1..close];
        if let Some((_, value)) = arguments.iter().find(|(name, _)| *name == key) {
            result.push_str(value);
        } else {
            result.push_str(&rest[..=close]);
        }
        rest = &rest[close + 1..];
    }
    result.push_str(rest);
    result
}

/// Extract valid named placeholders for schema validation.
pub(super) fn placeholders(template: &str) -> std::collections::BTreeSet<&str> {
    let mut names = std::collections::BTreeSet::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('}') else { break };
        let key = &rest[..close];
        if key
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            names.insert(key);
        }
        rest = &rest[close + 1..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_can_be_reordered_and_are_never_reinterpreted() {
        assert_eq!(
            render(
                "{second}: {first}, {second}",
                &[("first", "{second}"), ("second", "2")]
            ),
            "2: {second}, 2"
        );
        assert_eq!(
            render("A {missing} B {unfinished", &[]),
            "A {missing} B {unfinished"
        );
        assert_eq!(render("English • 日本語", &[]), "English • 日本語");
    }
}
