use super::{Event, Input, server::State};
use smithay::{
    backend::input::{Axis, AxisSource, ButtonState, KeyState},
    desktop::WindowSurfaceType,
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::FilterResult,
        pointer::{AxisFrame, ButtonEvent, CursorImageStatus, MotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, SERIAL_COUNTER},
};
const MIDDLE_BUTTON: u32 = 0x112;

fn button_code(b: u16) -> Option<u32> {
    Some(match b {
        1 => 0x110,
        2 => MIDDLE_BUTTON,
        3 => 0x111,
        8 => 0x113,
        9 => 0x114,
        _ => return None,
    })
}
impl State {
    pub(super) fn time(&self) -> u32 {
        self.clock.now().as_millis()
    }
    fn motion(&mut self, point: Option<[f32; 2]>) {
        let Some(ptr) = self.seat.get_pointer() else {
            return;
        };
        self.pointer = point.filter(|p| p.iter().all(|v| v.is_finite()));
        let pos = self
            .pointer
            .map(|[x, y]| Point::<f64, Logical>::from((x as f64, y as f64)))
            .unwrap_or_else(|| ptr.current_location());
        let target = self.pointer.and_then(|_| {
            self.windows.iter().rev().find_map(|win| {
                let off = win.geometry().loc;
                win.surface_under(pos + off.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, loc)| (s, (loc - off).to_f64()))
            })
        });
        ptr.motion(
            self,
            target,
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time: self.time(),
            },
        );
        ptr.frame(self);
    }
    fn button(&mut self, code: u32, pressed: bool) {
        let Some(ptr) = self.seat.get_pointer() else {
            return;
        };
        let changed = if pressed {
            self.buttons.insert(code)
        } else {
            self.buttons.remove(&code)
        };
        if changed {
            ptr.button(
                self,
                &ButtonEvent {
                    button: code,
                    state: if pressed {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    },
                    serial: SERIAL_COUNTER.next_serial(),
                    time: self.time(),
                },
            );
            ptr.frame(self);
        }
    }
    pub(super) fn focus(&mut self, focus: bool) {
        let focus = focus && self.visible && (!self.raw_mode || self.raw_keyboard_state.is_some());
        if focus == self.focused {
            if !focus {
                self.raw_keyboard_state = None;
                self.raw_token = None;
            }
            return;
        }
        self.focused = focus;
        if !focus {
            self.release_keyboard();
            self.raw_keyboard_state = None;
            self.raw_token = None;
            for b in self.buttons.clone() {
                self.button(b, false);
            }
            if let Some(p) = self.seat.get_pointer() {
                p.unset_grab(self, SERIAL_COUNTER.next_serial(), self.time());
            }
            self.motion(None);
            self.ime_focus(None);
            self.selection_focus(None);
        }
        self.configure_windows();
        self.focus_toplevel();
    }
    pub(super) fn install_keymap(&mut self, map: String) -> bool {
        if map.is_empty() || map.len() > 512 * 1024 || map.contains('\0') {
            return false;
        }
        if self.keymap.as_ref() == Some(&map) {
            return true;
        }
        let Some(k) = self.seat.get_keyboard() else {
            return false;
        };
        for key in k.pressed_keys() {
            k.input::<(), _>(
                self,
                key,
                KeyState::Released,
                SERIAL_COUNTER.next_serial(),
                self.time(),
                |_, _, _| FilterResult::Forward,
            );
        }
        if k.set_keymap_from_string(self, map.clone()).is_err() {
            return false;
        }
        self.keymap = Some(map);
        true
    }

    pub(super) fn input(&mut self, input: Input) {
        let input = match input {
            Input::Keymap(map) => {
                if !self.raw_mode {
                    self.install_keymap(map);
                }
                return;
            }
            Input::InstallKeymap { token, map } => {
                let success = token != 0 && !self.raw_mode && self.install_keymap(map);
                (self.callback)(Event::KeymapReady { token, success });
                return;
            }
            Input::InstallRawKeymap { token, state, map } => {
                let success = self.visible && self.install_raw_keymap(token, map, state);
                (self.callback)(Event::KeymapReady { token, success });
                if success {
                    self.ime_republish();
                }
                return;
            }
            #[cfg(feature = "input-fixture")]
            Input::TestSecondKeyboard(enabled) => {
                // This command is only present in the isolated prototype fixture
                // API; no browser IPC variant or global input permissions.
                if enabled {
                    if self.test_seat.is_none() {
                        self.test_seat = Some(
                            self.seats
                                .new_wl_seat(&self.handle, "Synthetic second keyboard"),
                        );
                    }
                    if let Some(seat) = &mut self.test_seat {
                        seat.add_keyboard(Default::default(), 400, 25)
                            .expect("synthetic keyboard");
                    }
                } else if let Some(seat) = &mut self.test_seat {
                    seat.remove_keyboard();
                }
                return;
            }
            #[cfg(feature = "input-fixture")]
            Input::FixtureTopology(command) => {
                self.fixture_topology(command);
                return;
            }
            Input::SelectionPress { ticket, input } => {
                let armed = self.visible
                    && match input {
                        super::SelectionPressInput::RawKey(raw) => {
                            let selection = (ticket.kind == super::SelectionKind::Standard
                                && raw.pressed)
                                .then_some(ticket);
                            self.focused && self.raw_key_with_selection(raw, selection)
                        }
                        super::SelectionPressInput::MiddleButton { supersedes } => {
                            self.cancel_lazy(None, true);
                            let code = MIDDLE_BUTTON;
                            if self.pointer.is_some()
                                && (!self.raw_mode || self.focused)
                                && !self.buttons.contains(&code)
                            {
                                let armed = self.focused
                                    && ticket.kind == super::SelectionKind::Primary
                                    && self.arm_lazy(ticket, true, supersedes);
                                if !self.raw_mode {
                                    self.focus(true);
                                }
                                // Deliver the physical press even if the selection was declined.
                                self.button(code, true);
                                armed
                            } else {
                                false
                            }
                        }
                    };
                if !armed {
                    (self.callback)(Event::SelectionFinished {
                        nonce: ticket.nonce,
                    });
                }
                return;
            }
            Input::SelectionCancel { nonce } => {
                self.cancel_lazy((nonce != 0).then_some(nonce), true);
                return;
            }
            Input::RawKeyboardRevoked => {
                self.revoke_raw_keyboard();
                return;
            }
            input => input,
        };
        if !self.visible {
            return;
        }
        match input {
            Input::Focus(f) => self.focus(f),
            Input::Pointer(p) => self.motion(p),
            Input::Button { button, pressed } => {
                if pressed {
                    self.cancel_lazy(None, true);
                }
                if let Some(code) = button_code(button) {
                    if pressed && self.pointer.is_some() && !self.raw_mode {
                        self.focus(true);
                    }
                    if !pressed || (self.pointer.is_some() && (!self.raw_mode || self.focused)) {
                        self.button(code, pressed);
                    }
                }
            }
            Input::SelectionReply { ticket, text } => self.reply_lazy(ticket, text),
            Input::RawKeyboardState(state) if self.focused => self.raw_keyboard_update(state),
            Input::RawKey(raw) if self.focused => self.raw_key(raw),
            Input::Key { code, pressed } if self.focused && !self.raw_mode && code < 768 => {
                if let Some(k) = self.seat.get_keyboard() {
                    let key = (code + 8).into();
                    if k.pressed_keys().contains(&key) != pressed {
                        k.input::<(), _>(
                            self,
                            key,
                            if pressed {
                                KeyState::Pressed
                            } else {
                                KeyState::Released
                            },
                            SERIAL_COUNTER.next_serial(),
                            self.time(),
                            |_, _, _| FilterResult::Forward,
                        );
                    }
                }
            }
            Input::Scroll { x, y, lines } if self.pointer.is_some() => {
                if let Some(ptr) = self.seat.get_pointer() {
                    let mut frame = AxisFrame::new(self.time()).source(if lines {
                        AxisSource::Wheel
                    } else {
                        AxisSource::Continuous
                    });
                    for (axis, delta) in [(Axis::Horizontal, x), (Axis::Vertical, y)] {
                        if delta.is_finite() && delta != 0. {
                            let delta = -f64::from(delta);
                            frame = frame.value(axis, delta * if lines { 10. } else { 1. });
                            if lines {
                                frame = frame.v120(axis, (delta * 120.).round() as i32);
                            }
                        }
                    }
                    ptr.axis(self, frame);
                    ptr.frame(self);
                }
            }
            Input::Ime { generation, input } => self.ime_edit(generation, input),
            #[cfg(feature = "ime-fixture")]
            Input::FixtureIme(mode) => self.fixture_ime(mode),
            Input::Clipboard(text) => self.set_clipboard(text),
            #[cfg(feature = "clipboard-fixture")]
            Input::FixtureSelection {
                kind,
                text,
                withhold,
            } => self.fixture_selection(kind, text, withhold),
            #[cfg(feature = "clipboard-fixture")]
            Input::FixtureReleaseSelection => self.fixture_release_selection(),
            _ => {}
        }
    }
}
impl SeatHandler for State {
    type PointerFocus = WlSurface;
    type KeyboardFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn focus_changed(&mut self, seat: &Seat<Self>, surface: Option<&WlSurface>) {
        if seat != &self.seat {
            return;
        }
        self.ime_focus(surface);
        self.selection_focus(surface);
    }
    fn cursor_image(&mut self, _: &Seat<Self>, image: CursorImageStatus) {
        let name = match image {
            CursorImageStatus::Hidden => "none",
            CursorImageStatus::Named(c) => c.name(),
            CursorImageStatus::Surface(_) => "default",
        };
        (self.callback)(Event::Cursor(name.to_owned()));
    }
}
smithay::delegate_seat!(State);
