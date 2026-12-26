//! A conservative content policy for the real active visible web document.
//! A semantic role, state and rendered clip are authoritative inputs from the
//! trusted source broker, not untrusted page claims about the active view.
//! This rule deliberately does not attempt to identify every possible secret
//! in arbitrary user-visible natural language. The local assistive client
//! must be authorized to access the *visible* document content.
const MAX_NAME_BYTES: usize = 1024;
const MAX_TEXT_BYTES: usize = 8192;
const MAX_TEXT_CHARS: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Eligibility {
    pub role: u32,
    pub state_showing: bool,
    pub state_visible: bool,
    pub editable: bool,
    pub some_bounds_painted: bool,
    pub entire_bounds_painted: bool,
    pub protected_ancestor: bool,
    pub protected_or_hidden_descendant: bool,
}

pub fn protected_role(role: u32) -> bool {
    // ComboBox, DateEditor, PasswordText, spin/terminal, autocomplete,
    // editbar, Entry. These may expose entered or selected values via Name
    // or aggregate text; do not assume their accessible text is a public label.
    matches!(role, 11 | 12 | 40 | 52 | 60 | 76 | 77 | 79)
}

impl Eligibility {
    fn active_visible_nonsecret(self) -> bool {
        self.state_showing
            && self.state_visible
            && self.some_bounds_painted
            && !self.editable
            && !self.protected_ancestor
            && !protected_role(self.role)
            && self.role > 0
            && self.role <= 129
    }
    pub fn name_allowed(self) -> bool {
        self.active_visible_nonsecret()
    }
    pub fn text_allowed(self) -> bool {
        self.active_visible_nonsecret()
            && self.entire_bounds_painted
            && !self.protected_or_hidden_descendant
            && matches!(self.role, 29 | 61 | 73 | 83 | 88 | 116)
    }
    pub fn click_allowed(self) -> bool {
        // Only explicit native single click/press/activate on a control/link.
        // Action-time focus, current authority, native state/ancestry/geometry,
        // and exact source action index/name validation remain mandatory.
        self.active_visible_nonsecret()
            && matches!(
                self.role,
                7 | 8 | 31 | 32 | 35 | 37 | 43 | 44 | 45 | 62 | 88 | 91
            )
    }
}

fn contains_private_uri_or_credential_syntax(text: &str) -> bool {
    // Conservative rejection of an entire accessible string, not substring
    // modification or offset corruption. No arbitrary URI parsing, logging,
    // source metadata, or claim this recognizes arbitrary secrets.
    let low = text.to_ascii_lowercase();
    low.contains("://")
        || low.contains("mailto:")
        || low.contains("file:")
        || low.contains("blob:")
        || low.contains("data:")
        || low.contains("javascript:")
        || low.contains("urn:")
        || low.contains("authorization:")
        || low.contains("bearer ")
        || low.contains("access_token=")
        || low.contains("refresh_token=")
        || low.contains("token=")
        || low.contains("signature=")
        || low.contains("password=")
        || low.contains("api_key=")
        || low.contains("apikey=")
        || low.contains("x-amz-signature=")
        || low.contains("sessionid=")
}

fn approved_string(text: &str, bytes: usize, allow_newlines: bool) -> bool {
    text.len() <= bytes
        && !contains_private_uri_or_credential_syntax(text)
        && !text
            .chars()
            .any(|c| c.is_control() && !(allow_newlines && matches!(c, '\n' | '\t' | '\r')))
}

/// Return the exact native accessible name only when active visible scope
/// and known-sensitive role/state checks permit it. Hidden or protected nodes
/// must not even issue a Name query; call name_allowed before RPC.
pub fn visible_name(eligible: Eligibility, native: &str) -> Option<&str> {
    (eligible.name_allowed() && approved_string(native, MAX_NAME_BYTES, false)).then_some(native)
}

/// A short whole native text read may be admitted only after actual source
/// range extents and the entire visible safe subtree were independently
/// verified. Keeping the entire short grant blocks reading a forbidden URI
/// one character at a time. Grant remains in memory for the current node
/// revision only; never persist it, print it, or expose it in Debug.
pub fn visible_text(eligible: Eligibility, native: &str, native_count: i32) -> Option<&str> {
    let chars = native.chars().count();
    (eligible.text_allowed()
        && chars <= MAX_TEXT_CHARS
        && i32::try_from(chars).ok() == Some(native_count)
        && approved_string(native, MAX_TEXT_BYTES, true))
    .then_some(native)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shown(role: u32) -> Eligibility {
        Eligibility {
            role,
            state_showing: true,
            state_visible: true,
            editable: false,
            some_bounds_painted: true,
            entire_bounds_painted: true,
            protected_ancestor: false,
            protected_or_hidden_descendant: false,
        }
    }
    #[test]
    fn visible_names_only_and_no_uri_or_value_syntax() {
        assert_eq!(visible_name(shown(43), "Descargar"), Some("Descargar"));
        for role in [40, 79, 60, 11, 52] {
            assert!(visible_name(shown(role), "protected field").is_none());
        }
        assert!(
            visible_name(
                Eligibility {
                    editable: true,
                    ..shown(29)
                },
                "hidden"
            )
            .is_none()
        );
        assert!(
            visible_name(
                Eligibility {
                    some_bounds_painted: false,
                    entire_bounds_painted: false,
                    ..shown(29)
                },
                "clipped"
            )
            .is_none()
        );
        let clipped = Eligibility {
            entire_bounds_painted: false,
            ..shown(43)
        };
        assert_eq!(
            visible_name(clipped, "Visible clipped control"),
            Some("Visible clipped control")
        );
        assert!(clipped.click_allowed());
        assert!(
            visible_text(
                Eligibility {
                    entire_bounds_painted: false,
                    ..shown(73)
                },
                "partial",
                7
            )
            .is_none()
        );
        for text in [
            "https://host/path?token=secret",
            "password=secret",
            "Bearer secret",
            "file:///private",
        ] {
            assert!(visible_name(shown(43), text).is_none());
        }
    }
    #[test]
    fn short_whole_text_classified_before_substring_grants() {
        assert_eq!(visible_text(shown(73), "á界🦀", 3), Some("á界🦀"));
        assert!(visible_text(shown(73), "á界🦀", 4).is_none());
        assert!(visible_text(shown(73), "Visit https://host/?token=private", 33).is_none());
        assert!(
            visible_text(
                Eligibility {
                    protected_or_hidden_descendant: true,
                    ..shown(73)
                },
                "hello",
                5
            )
            .is_none()
        );
        assert!(
            visible_text(
                Eligibility {
                    protected_ancestor: true,
                    ..shown(29)
                },
                "hello",
                5
            )
            .is_none()
        );
        assert!(visible_text(shown(95), "document-wide aggregate", 23).is_none());
    }
}
