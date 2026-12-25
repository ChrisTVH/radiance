//! Replay the native editor shortcut against the validated clipboard snapshot.
use super::Action;
use iced::{
    advanced::{Clipboard, clipboard},
    keyboard,
};
pub(super) struct PasteClipboard(pub(super) String);

impl Clipboard for PasteClipboard {
    fn read(&self, kind: clipboard::Kind) -> Option<String> {
        matches!(kind, clipboard::Kind::Standard).then(|| self.0.clone())
    }
    fn write(&mut self, _: clipboard::Kind, _: String) {}
}

pub(super) fn shortcut_events(
    action: Action,
    restore: keyboard::Modifiers,
) -> impl Iterator<Item = keyboard::Event> {
    let modifiers = keyboard::Modifiers::COMMAND;
    let key = keyboard::Key::Character(action.key().into());
    let physical_key =
        keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
    let release = keyboard::Event::KeyReleased {
        wayland_keyboard: None,
        key: key.clone(),
        modified_key: key.clone(),
        physical_key,
        location: keyboard::Location::Standard,
        modifiers,
    };
    // A held Ctrl+V can leave a repeated-paste buffer in the editor.
    // A separate menu action must use this click's clipboard snapshot.
    let clear_paste = matches!(action, Action::Paste).then(|| release.clone());
    clear_paste.into_iter().chain([
        keyboard::Event::ModifiersChanged(modifiers),
        keyboard::Event::KeyPressed {
            wayland_keyboard: None,
            key: key.clone(),
            modified_key: key.clone(),
            physical_key,
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        },
        release,
        keyboard::Event::ModifiersChanged(restore),
    ])
}
