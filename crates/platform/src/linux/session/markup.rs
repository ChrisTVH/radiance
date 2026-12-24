//! Plain-text encoding for freedesktop fields that accept XML-like markup.

pub(super) fn text(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            character => result.push(character),
        }
    }
    result
}
