//! Import the desktop clipboard into the private seat only for an explicit
//! paste or context menu, and never use an older selection in its place.
use super::{BrowserInput, Clipboard, Shell, SurfaceEvent, clipboard, keyboard};
use keyboard::{Key, Modifiers, key::Named};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClipboardGesture {
    Paste,
    ContextMenu,
}

impl ClipboardGesture {
    pub(super) fn from_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        let shift = Modifiers::SHIFT;
        let command = Modifiers::COMMAND;
        match key.as_ref() {
            Key::Character(value)
                if value.eq_ignore_ascii_case("v")
                    && (modifiers == command || modifiers == (command | shift)) =>
            {
                Some(Self::Paste)
            }
            Key::Named(Named::Insert) if modifiers == shift => Some(Self::Paste),
            Key::Named(Named::ContextMenu) if modifiers.is_empty() => Some(Self::ContextMenu),
            Key::Named(Named::F10) if modifiers == shift => Some(Self::ContextMenu),
            _ => None,
        }
    }

    /// An oversized selection disables paste for this gesture. A context
    /// menu may still open, but it must see an empty private clipboard.
    pub(super) fn prepare(
        self,
        clipboard: &dyn Clipboard,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        let mut text = clipboard
            .read(clipboard::Kind::Standard)
            .unwrap_or_default();
        if text.len() > 256 * 1024 {
            if self == Self::Paste {
                return false;
            }
            text = String::new();
        }
        shell.publish(SurfaceEvent::Input(BrowserInput::Clipboard(text)));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_import_requires_an_exact_keyboard_gesture() {
        let shift = Modifiers::SHIFT;
        let command = Modifiers::COMMAND;
        for (key, modifiers, expected) in [
            (
                Key::Character("v".into()),
                command,
                Some(ClipboardGesture::Paste),
            ),
            (
                Key::Character("V".into()),
                command | shift,
                Some(ClipboardGesture::Paste),
            ),
            (
                Key::Named(Named::Insert),
                shift,
                Some(ClipboardGesture::Paste),
            ),
            (
                Key::Named(Named::F10),
                shift,
                Some(ClipboardGesture::ContextMenu),
            ),
            (
                Key::Named(Named::ContextMenu),
                Modifiers::empty(),
                Some(ClipboardGesture::ContextMenu),
            ),
            (Key::Named(Named::Insert), shift | Modifiers::ALT, None),
            (Key::Named(Named::F10), shift | command, None),
            (Key::Named(Named::ContextMenu), Modifiers::ALT, None),
            (Key::Character("v".into()), command | Modifiers::ALT, None),
        ] {
            assert_eq!(ClipboardGesture::from_key(&key, modifiers), expected);
        }
    }
}
