//! Resolve shortcuts from the outer window's logical keyboard events.
//!
//! The private compositor may still be synchronizing its XKB map. Browser
//! accelerators use the outer Iced key rather than relying on the child's
//! temporary physical-key interpretation.
use super::*;

fn key_name(key: &keyboard::Key) -> Option<&str> {
    use keyboard::key::Named;
    match key.as_ref() {
        keyboard::Key::Character(value) => Some(value),
        keyboard::Key::Named(name) => Some(match name {
            Named::Tab => "Tab",
            Named::PageUp => "PageUp",
            Named::PageDown => "PageDown",
            Named::ArrowLeft => "Left",
            Named::ArrowRight => "Right",
            Named::ArrowUp => "Up",
            Named::ArrowDown => "Down",
            Named::Home => "Home",
            Named::End => "End",
            Named::Insert => "Insert",
            Named::Delete => "Delete",
            Named::Backspace => "Backspace",
            Named::Enter => "Enter",
            Named::Escape => "Escape",
            Named::F1 => "F1",
            Named::F2 => "F2",
            Named::F3 => "F3",
            Named::F4 => "F4",
            Named::F5 => "F5",
            Named::F6 => "F6",
            Named::F7 => "F7",
            Named::F8 => "F8",
            Named::F9 => "F9",
            Named::F10 => "F10",
            Named::F11 => "F11",
            Named::F12 => "F12",
            _ => return None,
        }),
        _ => None,
    }
}

pub(in crate::host) fn resolve(
    bindings: &ShortcutSet,
    key: &keyboard::Key,
    modified_key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
) -> Option<ShortcutAction> {
    if modifiers.logo() {
        return None;
    }
    // Preserve exact configurable combinations first. On layouts where '+'
    // or '-' requires Shift, accept the produced symbol without treating
    // its Shift as an extra accelerator modifier.
    key_name(key)
        .and_then(|key| {
            bindings.action_for(modifiers.control(), modifiers.alt(), modifiers.shift(), key)
        })
        .or_else(|| {
            let symbol = key_name(modified_key)?;
            (modifiers.shift() && matches!(symbol, "+" | "-"))
                .then(|| bindings.action_for(modifiers.control(), modifiers.alt(), false, symbol))
                .flatten()
        })
}

impl State {
    pub(super) fn shortcut(
        &self,
        event: &Event,
        shortcuts: &ShortcutSet,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        if !self.focused || !self.alt_graph_keys.is_empty() {
            return false;
        }
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            repeat,
            ..
        }) = event
        else {
            return false;
        };
        let Some(action) = resolve(shortcuts, key, modified_key, *modifiers) else {
            return false;
        };
        // Consume repetitions without repeating tab closures or opening a
        // series of tabs. The trigger key is never sent to the WebView.
        if !repeat {
            shell.publish(SurfaceEvent::Shortcut(action));
        }
        shell.capture_event();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyboard::{
        Key, Modifiers,
        key::{Code, Named, Physical},
    };
    fn press(key: Key, physical_key: Physical, modifiers: Modifiers, repeat: bool) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            wayland_keyboard: None,
            modified_key: key.clone(),
            key,
            physical_key,
            modifiers,
            location: keyboard::Location::Standard,
            text: None,
            repeat,
        })
    }
    #[test]
    fn logical_shortcuts_are_scoped_and_do_not_repeat() {
        let mut state = State::default();
        let bindings = ShortcutSet::default();
        let key = press(
            Key::Character("t".into()),
            Physical::Code(Code::KeyT),
            Modifiers::CTRL,
            false,
        );
        let held = press(
            Key::Character("t".into()),
            Physical::Code(Code::KeyT),
            Modifiers::CTRL,
            true,
        );
        let mut events = vec![];
        let mut shell = Shell::new(&mut events);
        assert!(!state.shortcut(&key, &bindings, &mut shell));
        state.focused = true;
        assert!(state.shortcut(&key, &bindings, &mut shell));
        assert!(state.shortcut(&held, &bindings, &mut shell));
        state.alt_graph_keys.push(100);
        assert!(!state.shortcut(&key, &bindings, &mut shell));
        assert!(matches!(
            events.as_slice(),
            [SurfaceEvent::Shortcut(ShortcutAction::NewTab)]
        ));
    }
    #[test]
    fn defaults_aliases_custom_chords_and_editing_are_distinct() {
        let defaults = ShortcutSet::default();
        assert_eq!(
            resolve(
                &defaults,
                &Key::Named(Named::Tab),
                &Key::Named(Named::Tab),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            Some(ShortcutAction::PreviousTab)
        );
        assert_eq!(
            resolve(
                &defaults,
                &Key::Named(Named::F5),
                &Key::Named(Named::F5),
                Modifiers::empty()
            ),
            Some(ShortcutAction::Reload)
        );
        assert_eq!(
            resolve(
                &defaults,
                &Key::Named(Named::ArrowLeft),
                &Key::Named(Named::ArrowLeft),
                Modifiers::ALT
            ),
            Some(ShortcutAction::Back)
        );
        for key in ["q", "v", "c", "a"] {
            assert_eq!(
                resolve(
                    &defaults,
                    &Key::Character(key.into()),
                    &Key::Character(key.into()),
                    Modifiers::CTRL
                ),
                None
            );
        }
        let mut draft = defaults.draft();
        draft[ShortcutAction::NewTab.index()] = "Ctrl+Shift+J".into();
        let custom = ShortcutSet::from_draft(&draft).unwrap();
        assert_eq!(
            resolve(
                &custom,
                &Key::Character("t".into()),
                &Key::Character("t".into()),
                Modifiers::CTRL
            ),
            None
        );
        assert_eq!(
            resolve(
                &custom,
                &Key::Character("j".into()),
                &Key::Character("j".into()),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            Some(ShortcutAction::NewTab)
        );
    }
    #[test]
    fn page_zoom_resolves_literal_plus_and_shifted_layouts_without_stealing_altgr() {
        let set = ShortcutSet::default();
        let resolve_key = |base: &str, modified: &str, modifiers| {
            resolve(
                &set,
                &Key::Character(base.into()),
                &Key::Character(modified.into()),
                modifiers,
            )
        };
        assert_eq!(
            resolve_key("+", "+", Modifiers::CTRL),
            Some(ShortcutAction::ZoomIn)
        );
        assert_eq!(
            resolve_key("=", "+", Modifiers::CTRL | Modifiers::SHIFT),
            Some(ShortcutAction::ZoomIn)
        );
        assert_eq!(
            resolve_key("=", "=", Modifiers::CTRL),
            Some(ShortcutAction::ZoomIn)
        );
        assert_eq!(
            resolve_key("-", "-", Modifiers::CTRL),
            Some(ShortcutAction::ZoomOut)
        );
        assert_eq!(
            resolve_key("0", "0", Modifiers::CTRL),
            Some(ShortcutAction::ZoomReset)
        );
        assert_eq!(
            resolve_key("+", "+", Modifiers::CTRL | Modifiers::ALT),
            None
        );
        assert_eq!(resolve_key("+", "+", Modifiers::empty()), None);
        let mut custom = set.draft();
        custom[ShortcutAction::ZoomIn.index()].clear();
        custom[ShortcutAction::ZoomOut.index()] = "Ctrl+Shift+=".into();
        let set = ShortcutSet::from_draft(custom).unwrap();
        assert_eq!(
            resolve(
                &set,
                &Key::Character("=".into()),
                &Key::Character("+".into()),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            Some(ShortcutAction::ZoomOut)
        );
        assert_eq!(
            resolve(
                &set,
                &Key::Character("+".into()),
                &Key::Character("+".into()),
                Modifiers::CTRL
            ),
            None
        );
    }
}
