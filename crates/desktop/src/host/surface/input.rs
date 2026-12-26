use super::{selection::ClipboardGesture, *};
use iced::touch;
use iced_runtime::core::clipboard::PressKind;

fn send(shell: &mut Shell<'_, SurfaceEvent>, event: BrowserInput) {
    shell.publish(SurfaceEvent::Input(event));
}
fn tab_direction(
    code: u32,
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    alt_graph: bool,
    composing: bool,
) -> Option<FocusDirection> {
    use keyboard::{Key, key::Named};
    if code != 15 || key != &Key::Named(Named::Tab) || alt_graph || composing {
        return None;
    }
    if modifiers.is_empty() {
        Some(FocusDirection::Forward)
    } else if modifiers == keyboard::Modifiers::SHIFT {
        Some(FocusDirection::Backward)
    } else {
        None
    }
}

fn point(p: Point, bounds: Rectangle, scale: f32) -> [f32; 2] {
    [(p.x - bounds.x) * scale, (p.y - bounds.y) * scale]
}
fn button_id(b: mouse::Button) -> u16 {
    match b {
        mouse::Button::Left => 1,
        mouse::Button::Middle => 2,
        mouse::Button::Right => 3,
        mouse::Button::Back => 8,
        mouse::Button::Forward => 9,
        mouse::Button::Other(n) => n,
    }
}
impl State {
    fn pointer(&mut self, p: Option<[f32; 2]>, shell: &mut Shell<'_, SurfaceEvent>) {
        if self.pointer != p {
            self.pointer = p;
            send(shell, BrowserInput::Pointer(p));
        }
    }
    fn key(&mut self, code: u32, pressed: bool, shell: &mut Shell<'_, SurfaceEvent>) {
        if pressed && !self.keys.contains(&code) {
            self.keys.push(code);
            send(shell, BrowserInput::Key { code, pressed });
        } else if !pressed && let Some(i) = self.keys.iter().position(|k| *k == code) {
            self.keys.swap_remove(i);
            send(shell, BrowserInput::Key { code, pressed });
        }
    }
    fn button(&mut self, button: u16, pressed: bool, shell: &mut Shell<'_, SurfaceEvent>) {
        if pressed && !self.buttons.contains(&button) {
            self.buttons.push(button);
            send(shell, BrowserInput::Button { button, pressed });
        } else if !pressed && let Some(i) = self.buttons.iter().position(|b| *b == button) {
            self.buttons.swap_remove(i);
            send(shell, BrowserInput::Button { button, pressed });
        }
    }
    pub(super) fn sync_focus(&mut self, shell: &mut Shell<'_, SurfaceEvent>) {
        if self.reported_focus == self.focused {
            return;
        }
        if !self.focused {
            self.ime.select(None, shell);
            if self.raw_keyboard {
                self.keys.clear();
                self.raw_installed = None;
            } else {
                for code in self.keys.drain(..) {
                    send(
                        shell,
                        BrowserInput::Key {
                            code,
                            pressed: false,
                        },
                    );
                }
            }
            self.alt_graph_keys.clear();
            for button in self.buttons.drain(..) {
                send(
                    shell,
                    BrowserInput::Button {
                        button,
                        pressed: false,
                    },
                );
            }
            self.finger = None;
        }
        shell.request_redraw();
        if self.focused && self.raw_keyboard && !self.raw_install(shell) {
            return;
        }
        self.reported_focus = self.focused;
        send(shell, BrowserInput::Focus(self.focused));
        if self.focused && !self.raw_keyboard {
            self.modifiers(self.outer_modifiers, true, shell);
        }
    }
    fn set_focus(&mut self, focus: bool, shell: &mut Shell<'_, SurfaceEvent>) {
        self.arrival.0 = None;
        if std::mem::take(&mut self.keyboard_focus) {
            shell.request_redraw();
        }
        self.focused = focus;
        self.sync_focus(shell);
    }
    fn modifiers(
        &mut self,
        mods: keyboard::Modifiers,
        press_missing: bool,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) {
        // A modifier may already be held when an explicit click moves focus here.
        for (active, left, right) in [
            (mods.control(), 29, 97),
            (mods.shift(), 42, 54),
            (mods.alt(), 56, 100),
            (mods.logo(), 125, 126),
        ] {
            if press_missing && active && !self.keys.contains(&left) && !self.keys.contains(&right)
            {
                self.key(left, true, shell);
            }
            if !active {
                // Wayland/Winit exposes AltGraph as a key, not the ALT
                // modifier bit (XKB Mod5 rather than Mod1). Keep its real
                // physical press even when a layout assigns it to another
                // modifier key, until release or loss of focus.
                for code in [left, right] {
                    if !self.alt_graph_keys.contains(&code) {
                        self.key(code, false, shell);
                    }
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn input(
        &mut self,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        viewport: Rectangle,
        scale: f32,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) {
        let hit = |p: Point| bounds.contains(p) && viewport.contains(p);
        let at = cursor
            .position()
            .filter(|p| hit(*p))
            .map(|p| point(p, bounds, scale));
        match event {
            Event::Window(window::Event::Unfocused) => {
                self.outer_modifiers = keyboard::Modifiers::empty();
                self.raw_snapshot = None;
                self.set_focus(false, shell);
                self.pointer(None, shell);
            }
            Event::Mouse(mouse::Event::CursorLeft) if self.buttons.is_empty() => {
                self.pointer(None, shell)
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let dragging = !self.buttons.is_empty() && self.finger.is_none();
                let over = hit(*position) && !cursor.is_levitating();
                self.pointer(
                    (over || dragging).then(|| point(*position, bounds, scale)),
                    shell,
                );
                if over || dragging {
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(b)) => {
                let newly_focused = at.is_some() && !self.focused;
                self.set_focus(at.is_some(), shell);
                if let Some(p) = at.filter(|_| self.focused) {
                    if newly_focused {
                        // A cancelled focus barrier may have discarded the
                        // previous pointer coordinate along with its click.
                        self.pointer = None;
                    }
                    self.pointer(Some(p), shell);
                    let candidate = (*b == mouse::Button::Middle)
                        .then(|| {
                            self.selection_candidate(
                                clipboard,
                                clipboard::Kind::Primary,
                                PressKind::Pointer(0x112),
                            )
                        })
                        .flatten();
                    let button = button_id(*b);
                    if let Some(candidate) = candidate {
                        if !self.buttons.contains(&button) {
                            self.buttons.push(button);
                            shell.publish(SurfaceEvent::SelectionInput {
                                input: BrowserInput::Button {
                                    button,
                                    pressed: true,
                                },
                                candidate,
                            });
                        }
                    } else {
                        self.button(button, true, shell);
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(b))
                if self.buttons.contains(&button_id(*b)) =>
            {
                // A release may be batched with the last drag motion. Deliver
                // its own position before lifting the native implicit grab.
                if let Some(p) = cursor.position() {
                    self.pointer(Some(point(p, bounds, scale)), shell);
                }
                self.button(button_id(*b), false, shell);
                self.pointer(at, shell);
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if at.is_some() => {
                self.pointer(at, shell);
                let (x, y, lines) = match *delta {
                    mouse::ScrollDelta::Lines { x, y } => (x, y, true),
                    mouse::ScrollDelta::Pixels { x, y } => (x * scale, y * scale, false),
                };
                send(shell, BrowserInput::Scroll { x, y, lines });
                shell.capture_event();
            }
            Event::Touch(touch::Event::FingerPressed { id, position }) if self.finger.is_none() => {
                let newly_focused = hit(*position) && !self.focused;
                self.set_focus(hit(*position), shell);
                if self.focused {
                    if newly_focused {
                        self.pointer = None;
                    }
                    self.finger = Some(*id);
                    self.pointer(Some(point(*position, bounds, scale)), shell);
                    self.button(1, true, shell);
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerMoved { id, position })
                if self.finger == Some(*id) =>
            {
                self.pointer(Some(point(*position, bounds, scale)), shell);
                shell.capture_event();
            }
            Event::Touch(
                touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
            ) if self.finger == Some(*id) => {
                self.button(1, false, shell);
                self.pointer(None, shell);
                self.finger = None;
                shell.capture_event();
            }
            // Winit sends consumed text through InputMethod, not through its
            // keyboard text payload. Never synthesize a second text event.
            Event::Keyboard(
                keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Process),
                    ..
                }
                | keyboard::Event::KeyReleased {
                    key: keyboard::Key::Named(keyboard::key::Named::Process),
                    ..
                },
            ) if self.focused && self.ime.selected() => {
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                modified_key,
                physical_key,
                modifiers,
                repeat,
                wayland_keyboard,
                ..
            }) if self.focused => {
                self.outer_modifiers = *modifiers;
                let Some(code) = keymap::evdev(*physical_key) else {
                    return;
                };
                // The private keyboard seat owns repeat; do not replay both.
                if !*repeat {
                    if matches!(
                        modified_key,
                        keyboard::Key::Named(keyboard::key::Named::AltGraph)
                    ) && !self.alt_graph_keys.contains(&code)
                    {
                        self.alt_graph_keys.push(code);
                    }
                    if !self.raw_keyboard && ![29, 97, 42, 54, 56, 100, 125, 126].contains(&code) {
                        self.modifiers(*modifiers, true, shell);
                    }
                    let mut candidate = None;
                    if self.alt_graph_keys.is_empty()
                        && let Some(gesture) = ClipboardGesture::from_key(modified_key, *modifiers)
                    {
                        if !gesture.legacy_prepare(clipboard, shell) {
                            shell.capture_event();
                            return;
                        }
                        if gesture == ClipboardGesture::Paste {
                            candidate = self.selection_candidate(
                                clipboard,
                                clipboard::Kind::Standard,
                                PressKind::Key(code),
                            );
                        }
                    }
                    let travel = tab_direction(
                        code,
                        modified_key,
                        *modifiers,
                        !self.alt_graph_keys.is_empty(),
                        self.ime.composing(),
                    );
                    if !self.raw_key_with_selection(
                        code,
                        true,
                        wayland_keyboard,
                        candidate,
                        travel,
                        shell,
                    ) {
                        if let Some(direction) = travel.filter(|_| !self.keys.contains(&code)) {
                            self.keys.push(code);
                            shell.publish(SurfaceEvent::TraversalInput {
                                input: BrowserInput::Key {
                                    code,
                                    pressed: true,
                                },
                                direction,
                            });
                        } else {
                            self.key(code, true, shell);
                        }
                    }
                }
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::KeyReleased {
                physical_key,
                wayland_keyboard,
                ..
            }) if self.focused => {
                if let Some(code) = keymap::evdev(*physical_key) {
                    if !self.raw_key(code, false, wayland_keyboard, shell) {
                        self.key(code, false, shell);
                    }
                    self.alt_graph_keys.retain(|key| *key != code);
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(mods)) => {
                self.outer_modifiers = *mods;
                if self.focused && !self.raw_keyboard {
                    self.modifiers(*mods, false, shell);
                }
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn traversal_intent_is_only_unmodified_or_shift_physical_tab() {
        use keyboard::{Key, Modifiers, key::Named};
        let tab = Key::Named(Named::Tab);
        assert_eq!(
            tab_direction(15, &tab, Modifiers::empty(), false, false),
            Some(FocusDirection::Forward)
        );
        assert_eq!(
            tab_direction(15, &tab, Modifiers::SHIFT, false, false),
            Some(FocusDirection::Backward)
        );
        for mods in [
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::LOGO,
            Modifiers::CTRL | Modifiers::SHIFT,
        ] {
            assert!(tab_direction(15, &tab, mods, false, false).is_none());
        }
        assert!(tab_direction(15, &tab, Modifiers::empty(), true, false).is_none());
        assert!(tab_direction(15, &tab, Modifiers::empty(), false, true).is_none());
        assert!(tab_direction(14, &tab, Modifiers::empty(), false, false).is_none());
        assert!(
            tab_direction(
                15,
                &Key::Named(Named::Enter),
                Modifiers::empty(),
                false,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn focus_loss_releases_held_inputs_once_before_blur() {
        let mut state = State::default();
        let mut events = vec![];
        let mut shell = Shell::new(&mut events);
        state.set_focus(true, &mut shell);
        state.key(29, true, &mut shell);
        state.key(29, true, &mut shell);
        state.button(1, true, &mut shell);
        state.set_focus(false, &mut shell);
        state.set_focus(false, &mut shell);
        let inputs: Vec<_> = events
            .into_iter()
            .filter_map(|e| {
                if let SurfaceEvent::Input(i) = e {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            inputs,
            [
                BrowserInput::Focus(true),
                BrowserInput::Key {
                    code: 29,
                    pressed: true
                },
                BrowserInput::Button {
                    button: 1,
                    pressed: true
                },
                BrowserInput::Key {
                    code: 29,
                    pressed: false
                },
                BrowserInput::Button {
                    button: 1,
                    pressed: false
                },
                BrowserInput::Focus(false)
            ]
        );
    }
    #[test]
    fn alt_graph_is_not_released_by_the_absent_alt_modifier_bit() {
        let mut state = State::default();
        let mut events = vec![];
        let mut shell = Shell::new(&mut events);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(400., 300.));
        state.set_focus(true, &mut shell);
        let press = |key, modified_key, physical_key| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                wayland_keyboard: None,
                key,
                modified_key,
                physical_key,
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
        };
        let graph = keyboard::Key::Named(keyboard::key::Named::AltGraph);
        let physical_graph = keyboard::key::Physical::Code(keyboard::key::Code::AltRight);
        let two = keyboard::key::Physical::Code(keyboard::key::Code::Digit2);
        for event in [
            press(graph.clone(), graph.clone(), physical_graph),
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::empty(),
            )),
            press(
                keyboard::Key::Character("2".into()),
                keyboard::Key::Character("@".into()),
                two,
            ),
            Event::Keyboard(keyboard::Event::KeyReleased {
                wayland_keyboard: None,
                key: keyboard::Key::Character("2".into()),
                modified_key: keyboard::Key::Character("@".into()),
                physical_key: two,
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
            }),
            Event::Keyboard(keyboard::Event::KeyReleased {
                wayland_keyboard: None,
                key: graph.clone(),
                modified_key: graph,
                physical_key: physical_graph,
                location: keyboard::Location::Right,
                modifiers: keyboard::Modifiers::empty(),
            }),
        ] {
            state.input(
                &event,
                bounds,
                mouse::Cursor::Unavailable,
                bounds,
                1.,
                &mut clipboard::Null,
                &mut shell,
            );
        }
        let keys: Vec<_> = events
            .into_iter()
            .filter_map(|event| match event {
                SurfaceEvent::Input(BrowserInput::Key { code, pressed }) => Some((code, pressed)),
                _ => None,
            })
            .collect();
        assert_eq!(keys, [(100, true), (3, true), (3, false), (100, false)]);
        assert!(state.keys.is_empty());
        assert!(state.alt_graph_keys.is_empty());
    }

    #[test]
    fn logical_insert_refreshes_clipboard_even_on_the_numeric_keypad() {
        struct TestClipboard;
        impl Clipboard for TestClipboard {
            fn read(&self, _: clipboard::Kind) -> Option<String> {
                Some("clipboard marker".into())
            }
            fn write(&mut self, _: clipboard::Kind, _: String) {}
        }
        let mut state = State::default();
        let mut messages = vec![];
        let mut shell = Shell::new(&mut messages);
        state.set_focus(true, &mut shell);
        let bounds = Rectangle::with_size(Size::new(400., 300.));
        let insert = keyboard::Key::Named(keyboard::key::Named::Insert);
        state.input(
            &Event::Keyboard(keyboard::Event::KeyPressed {
                wayland_keyboard: None,
                key: insert.clone(),
                modified_key: insert,
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Numpad0),
                location: keyboard::Location::Numpad,
                modifiers: keyboard::Modifiers::SHIFT,
                text: None,
                repeat: false,
            }),
            bounds,
            mouse::Cursor::Unavailable,
            bounds,
            1.,
            &mut TestClipboard,
            &mut shell,
        );
        assert!(matches!(
            &messages[messages.len() - 2..],
            [
                SurfaceEvent::Input(BrowserInput::Clipboard(text)),
                SurfaceEvent::Input(BrowserInput::Key { code: 82, pressed: true })
            ] if text == "clipboard marker"
        ));
    }

    #[test]
    fn shifted_keypad_digit_does_not_read_the_clipboard() {
        struct NoRead;
        impl Clipboard for NoRead {
            fn read(&self, _: clipboard::Kind) -> Option<String> {
                panic!("a keypad digit must not read the desktop clipboard");
            }
            fn write(&mut self, _: clipboard::Kind, _: String) {}
        }
        let mut state = State::default();
        let mut events = vec![];
        let mut shell = Shell::new(&mut events);
        state.set_focus(true, &mut shell);
        let bounds = Rectangle::with_size(Size::new(400., 300.));
        state.input(
            &Event::Keyboard(keyboard::Event::KeyPressed {
                wayland_keyboard: None,
                // Winit's key_without_modifiers is the first XKB level. The
                // event's effective key can be a digit on this same key.
                key: keyboard::Key::Named(keyboard::key::Named::Insert),
                modified_key: keyboard::Key::Character("0".into()),
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Numpad0),
                location: keyboard::Location::Numpad,
                modifiers: keyboard::Modifiers::SHIFT,
                text: Some("0".into()),
                repeat: false,
            }),
            bounds,
            mouse::Cursor::Unavailable,
            bounds,
            1.,
            &mut NoRead,
            &mut shell,
        );
        assert!(matches!(
            events.last(),
            Some(SurfaceEvent::Input(BrowserInput::Key {
                code: 82,
                pressed: true,
            }))
        ));
    }

    #[test]
    fn context_menu_does_not_read_clipboard_before_the_click() {
        struct TestClipboard;
        impl Clipboard for TestClipboard {
            fn read(&self, _: clipboard::Kind) -> Option<String> {
                panic!("context-menu opening must not read the clipboard")
            }
            fn write(&mut self, _: clipboard::Kind, _: String) {}
        }
        let mut state = State::default();
        let mut messages = vec![];
        let mut shell = Shell::new(&mut messages);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(400., 300.));
        state.input(
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
            bounds,
            mouse::Cursor::Available(Point::new(10., 10.)),
            bounds,
            1.,
            &mut TestClipboard,
            &mut shell,
        );
        let inputs: Vec<_> = messages
            .into_iter()
            .filter_map(|e| match e {
                SurfaceEvent::Input(i) => Some(i),
                _ => None,
            })
            .collect();
        assert_eq!(
            inputs,
            [
                BrowserInput::Focus(true),
                BrowserInput::Pointer(Some([10., 10.])),
                BrowserInput::Button {
                    button: 3,
                    pressed: true
                },
            ]
        );
    }
    #[test]
    fn modifier_held_before_click_precedes_the_first_button() {
        let mut state = State::default();
        let mut messages = vec![];
        let mut shell = Shell::new(&mut messages);
        let bounds = Rectangle::with_size(Size::new(400., 300.));
        for event in [
            Event::Keyboard(keyboard::Event::ModifiersChanged(keyboard::Modifiers::CTRL)),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        ] {
            state.input(
                &event,
                bounds,
                mouse::Cursor::Available(Point::new(10., 10.)),
                bounds,
                1.,
                &mut clipboard::Null,
                &mut shell,
            );
        }
        assert!(matches!(
            messages.as_slice(),
            [
                SurfaceEvent::Input(BrowserInput::Focus(true)),
                SurfaceEvent::Input(BrowserInput::Key {
                    code: 29,
                    pressed: true
                }),
                SurfaceEvent::Input(BrowserInput::Pointer(Some(_))),
                SurfaceEvent::Input(BrowserInput::Button {
                    button: 1,
                    pressed: true
                }),
            ]
        ));
    }
    #[test]
    fn offsets_are_relative_to_the_pane_in_os_units() {
        assert_eq!(
            point(
                Point::new(570., 60.),
                Rectangle {
                    x: 540.,
                    y: 20.,
                    width: 300.,
                    height: 200.
                },
                1.5
            ),
            [45., 60.]
        );
    }
}

#[cfg(test)]
#[path = "input/batched_pointer.rs"]
mod batched_pointer;
