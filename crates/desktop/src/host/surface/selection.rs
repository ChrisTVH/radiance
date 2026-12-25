//! A physical paste/middle gesture grants metadata only. No Wayland text is
//! read from widget update, and context-menu opening is never authorization.
use super::{BrowserInput, Clipboard, Shell, SurfaceEvent, clipboard, keyboard};
use iced_runtime::core::clipboard::{BoundedBackend, PhysicalPress, PressKind, SelectionOffer};
use keyboard::{Key, Modifiers, key::Named};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClipboardGesture {
    Paste,
    ContextMenu,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Candidate {
    pub offer: SelectionOffer,
    pub press: PhysicalPress,
    pub primary_after_checkpoint: Option<u64>,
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

    /// Preserve the previous X11/other explicit-keyboard paste fallback only.
    /// It is not the bounded Wayland capability and never runs for a menu.
    pub(super) fn legacy_prepare(
        self,
        clipboard: &dyn Clipboard,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        if self != Self::Paste || clipboard.bounded_backend() == BoundedBackend::Wayland {
            return true;
        }
        let text = clipboard
            .read(clipboard::Kind::Standard)
            .unwrap_or_default();
        if text.len() > 256 * 1024 {
            return false;
        }
        shell.publish(SurfaceEvent::Input(BrowserInput::Clipboard(text)));
        true
    }
}

impl super::State {
    pub(super) fn selection_candidate(
        &self,
        clipboard: &dyn Clipboard,
        kind: clipboard::Kind,
        expected: PressKind,
    ) -> Option<Candidate> {
        if !self.raw_keyboard
            || !self.focused
            || clipboard.bounded_backend() != BoundedBackend::Wayland
        {
            return None;
        }
        let press = clipboard.physical_press()?;
        let snapshot = self.raw_snapshot.as_ref()?;
        let identity = [snapshot.seat, snapshot.focus, snapshot.map_epoch];
        if press.kind != expected
            || press.identity != identity
            || press.sequence != snapshot.sequence
            || self.raw_installed != Some(identity)
            || identity.contains(&0)
        {
            return None;
        }
        let metadata = clipboard.bounded_metadata()?;
        let offer = match kind {
            clipboard::Kind::Standard => metadata.standard,
            clipboard::Kind::Primary => metadata.primary,
        }?;
        if offer.kind != kind {
            return None;
        }
        Some(Candidate {
            offer,
            press,
            primary_after_checkpoint: metadata.primary_after_checkpoint,
        })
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
            (Key::Character("v".into()), command | Modifiers::ALT, None),
        ] {
            assert_eq!(ClipboardGesture::from_key(&key, modifiers), expected);
        }
    }
    #[test]
    fn candidate_requires_exact_causal_press_and_offer_without_reading() {
        use iced_runtime::core::clipboard::SelectionMetadata;
        use iced_runtime::core::keyboard::WaylandKeyboardSnapshot;
        struct Guest {
            press: PhysicalPress,
            offer: SelectionOffer,
        }
        impl Clipboard for Guest {
            fn read(&self, _: clipboard::Kind) -> Option<String> {
                panic!("metadata must not read text")
            }
            fn write(&mut self, _: clipboard::Kind, _: String) {}
            fn bounded_backend(&self) -> BoundedBackend {
                BoundedBackend::Wayland
            }
            fn physical_press(&self) -> Option<PhysicalPress> {
                Some(self.press)
            }
            fn bounded_metadata(&self) -> Option<SelectionMetadata> {
                Some(SelectionMetadata {
                    standard: Some(self.offer),
                    primary: None,
                    primary_after_checkpoint: None,
                    standard_supported: true,
                    primary_supported: true,
                })
            }
        }
        let state = super::super::State {
            raw_keyboard: true,
            focused: true,
            raw_installed: Some([1, 2, 3]),
            raw_snapshot: Some(WaylandKeyboardSnapshot {
                seat: 1,
                focus: 2,
                map_epoch: 3,
                sequence: 4,
                map: "fixture".into(),
                masks: [0; 4],
                repeat: [25, 200],
            }),
            ..Default::default()
        };
        let mut guest = Guest {
            press: PhysicalPress {
                identity: [1, 2, 3],
                sequence: 4,
                serial: 7,
                kind: PressKind::Key(47),
            },
            offer: SelectionOffer {
                window: 11,
                seat: 12,
                focus: 13,
                offer: 14,
                kind: clipboard::Kind::Standard,
            },
        };
        assert!(
            state
                .selection_candidate(&guest, clipboard::Kind::Standard, PressKind::Key(47))
                .is_some()
        );
        guest.press.sequence = 3;
        assert!(
            state
                .selection_candidate(&guest, clipboard::Kind::Standard, PressKind::Key(47))
                .is_none()
        );
        guest.press.sequence = 4;
        assert!(
            state
                .selection_candidate(&guest, clipboard::Kind::Primary, PressKind::Pointer(0x112))
                .is_none()
        );
    }
}
