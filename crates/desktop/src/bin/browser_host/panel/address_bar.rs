//! A presentation-only URL preview over the native, unmodified address entry.
use radiance_browser::gtk::{self, glib, pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Display only a validated HTTP(S) authority; preserve all other URI bytes.
/// Insecure HTTP, credentials and unusual authorities must never be disguised.
fn preview(uri: &str) -> Option<(&str, usize)> {
    use glib::{Uri, UriFlags};
    let (scheme, rest) = uri.split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || !authority.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
        || uri.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    let parsed = Uri::parse(uri, UriFlags::ENCODED).ok()?;
    let host = parsed.host()?;
    if host.is_empty() {
        return None;
    }
    if !secure {
        return Some((uri, scheme.len() + 3 + authority.len()));
    }

    // Only omit the ordinary leading www label, not other subdomains.
    let skip = if host
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
        && host[4..].contains('.')
        && authority
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
    {
        4
    } else {
        0
    };
    Some((&rest[skip..], authority.len() - skip))
}

#[derive(Default)]
struct State {
    owner: Cell<Option<u64>>,
    uri: RefCell<String>,
    focused: Cell<bool>,
    muted: Cell<[u8; 3]>,
}

pub(super) struct AddressBar {
    pub entry: gtk::Entry,
    pub widget: gtk::Overlay,
    label: gtk::Label,
    state: Rc<State>,
}

impl AddressBar {
    pub fn new() -> Self {
        let entry = gtk::Entry::builder()
            .hexpand(true)
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        entry.set_widget_name("radiance-browser-address");
        entry.add_css_class("browser-address");

        // The entry always retains the real URI for editing, clipboard,
        // accessibility, keyboard shortcuts and submission. The preview is
        // non-interactive and does not contribute to minimum width.
        let label = gtk::Label::new(None);
        label.set_widget_name("radiance-browser-address-preview");
        label.add_css_class("browser-address-preview");
        label.set_direction(gtk::TextDirection::Ltr);
        label.set_xalign(0.);
        label.set_halign(gtk::Align::Fill);
        label.set_valign(gtk::Align::Center);
        label.set_single_line_mode(true);
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_can_target(false);
        label.set_accessible_role(gtk::AccessibleRole::Presentation);
        label.set_visible(false);

        let widget = gtk::Overlay::new();
        widget.set_hexpand(true);
        widget.set_child(Some(&entry));
        widget.add_overlay(&label);
        widget.set_measure_overlay(&label, false);
        widget.set_clip_overlay(&label, true);

        let state = Rc::new(State::default());
        let focus = gtk::EventControllerFocus::new();
        let weak_entry = entry.downgrade();
        let weak_label = label.downgrade();
        let current = state.clone();
        focus.connect_enter(move |_| {
            current.focused.set(true);
            if let (Some(entry), Some(label)) = (weak_entry.upgrade(), weak_label.upgrade()) {
                Self::render(&entry, &label, &current);
            }
        });
        let weak_entry = entry.downgrade();
        let weak_label = label.downgrade();
        let current = state.clone();
        focus.connect_leave(move |_| {
            current.focused.set(false);
            if let (Some(entry), Some(label)) = (weak_entry.upgrade(), weak_label.upgrade()) {
                // Preserve unfinished edits, including when a native menu
                // temporarily takes focus. Only the loaded URI gets a preview.
                if entry.text().as_str() == current.uri.borrow().as_str() {
                    entry.set_position(0);
                }
                Self::render(&entry, &label, &current);
            }
        });
        entry.add_controller(focus);
        let weak_label = label.downgrade();
        let current = state.clone();
        entry.connect_changed(move |entry| {
            if !current.focused.get()
                && let Some(label) = weak_label.upgrade()
            {
                Self::render(entry, &label, &current);
            }
        });
        Self {
            entry,
            widget,
            label,
            state,
        }
    }

    pub fn set_uri(&self, owner: Option<u64>, uri: &str) {
        let changed =
            self.state.owner.replace(owner) != owner || self.state.uri.borrow().as_str() != uri;
        if changed {
            self.state.uri.replace(uri.to_owned());
            if self.entry.text().as_str() != uri {
                self.entry.set_text(uri);
            }
            if !self.state.focused.get() {
                self.entry.set_position(0);
            }
        }
        Self::render(&self.entry, &self.label, &self.state);
    }

    pub fn set_muted(&self, color: [u8; 3]) {
        self.state.muted.set(color);
        Self::render(&self.entry, &self.label, &self.state);
    }

    fn render(entry: &gtk::Entry, label: &gtk::Label, state: &State) {
        let uri = state.uri.borrow();
        if !state.focused.get()
            && entry.text().as_str() == uri.as_str()
            && let Some((display, authority_end)) = preview(&uri)
        {
            let attrs = pango::AttrList::new();
            if authority_end < display.len() {
                let [r, g, b] = state
                    .muted
                    .get()
                    .map(|component| u16::from(component) * 257);
                let mut attr = pango::AttrColor::new_foreground(r, g, b);
                attr.set_start_index(authority_end as u32);
                attrs.insert(attr);
            }
            label.set_text(display);
            label.set_attributes(Some(&attrs));
            entry.add_css_class("address-preview-active");
            label.set_visible(true);
        } else {
            entry.remove_css_class("address-preview-active");
            label.set_visible(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::preview;

    #[test]
    fn formats_https_without_altering_path_or_authority() {
        for (uri, displayed, authority) in [
            (
                "https://www.startpage.com/sp/search?query=Minecraft",
                "startpage.com/sp/search?query=Minecraft",
                "startpage.com",
            ),
            (
                "HTTPS://WWW.Example.test:8443/a%2Fb?sig=%2B#é",
                "Example.test:8443/a%2Fb?sig=%2B#é",
                "Example.test:8443",
            ),
            (
                "https://secure.example.test/path",
                "secure.example.test/path",
                "secure.example.test",
            ),
            ("https://[::1]:8443/", "[::1]:8443/", "[::1]:8443"),
            ("https://localhost/", "localhost/", "localhost"),
            (
                "http://www.example.test/file",
                "http://www.example.test/file",
                "http://www.example.test",
            ),
        ] {
            let (display, end) = preview(uri).unwrap();
            assert_eq!(display, displayed);
            assert_eq!(&display[..end], authority);
        }
    }

    #[test]
    fn ambiguous_or_non_web_addresses_remain_verbatim() {
        for url in [
            "https://trusted.example@attacker.test/path",
            "https://user:pass@example.test/",
            "https://example.test\\@attacker.test/",
            "https://exa%6dple.test/",
            "https://例子.test/",
            "https://example.test/\u{202e}txt",
            "https://example.test/\n",
            "https:///path",
            "about:blank",
            "file:///tmp/file",
            "",
        ] {
            assert_eq!(preview(url), None, "{url:?}");
        }
    }
}
