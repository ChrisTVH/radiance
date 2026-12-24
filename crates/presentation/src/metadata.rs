//! Shared constraints for single-line identifiers shown in resource selectors.
const MAX_NAME_BYTES: usize = 128;

fn layout_control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{206f}' | '\u{feff}')
}

pub(crate) fn valid_name(value: &str) -> bool {
    // Joiners are used in ordinary names in several scripts, but are not names on their own.
    !value.is_empty()
        && value.len() <= MAX_NAME_BYTES
        && value.trim() == value
        && !value.chars().any(layout_control)
        && value
            .chars()
            .any(|c| !c.is_whitespace() && !matches!(c, '\u{200c}' | '\u{200d}'))
}

pub(crate) fn valid_separator(c: char) -> bool {
    !layout_control(c) && !c.is_alphanumeric() && !matches!(c, '\u{200c}' | '\u{200d}')
}
