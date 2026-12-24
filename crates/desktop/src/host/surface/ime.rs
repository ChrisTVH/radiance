//! Use the desktop's actual input method; the child paints preedit in its own
//! widget. No surrounding text is read from the browser or provided to the OS.
use super::*;
use iced::advanced::input_method::{Event as ImeEvent, InputMethod, Purpose};

// Leave room for the header and cursor fields of a Wayland string event.
const MAX_TEXT_BYTES: usize = 4000;

#[derive(Default)]
pub(super) struct Session {
    generation: Option<u64>,
    reset_frame: bool,
    requested: bool,
    opened: bool,
    fresh_activity: bool,
}

impl Session {
    pub(super) fn selected(&self) -> bool {
        self.generation.is_some()
    }

    pub(super) fn select(&mut self, next: Option<u64>, shell: &mut Shell<'_, SurfaceEvent>) {
        if self.generation == next {
            return;
        }
        if let Some(generation) = self.generation {
            emit(shell, generation, ImeInput::Closed);
        }
        self.generation = next;
        self.opened = false;
        self.requested = false;
        self.fresh_activity = false;
        // A commit has no window-side field identifier. Briefly disable the
        // host IME across a focus/field handoff, then wait for a fresh Opened.
        self.reset_frame = next.is_some();
        shell.request_redraw();
    }

    pub(super) fn update(
        &mut self,
        event: &Event,
        spec: Option<&ImeSpec>,
        bounds: Rectangle,
        scale: f32,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        if spec.is_some_and(|spec| spec.secure) {
            // Never open an external composition channel into a password/PIN.
            // Raw keyboard events still reach the private keyboard seat.
            if matches!(event, Event::InputMethod(_)) {
                shell.capture_event();
                return true;
            }
            return false;
        }
        let Some(spec) = spec.filter(|spec| Some(spec.generation) == self.generation) else {
            return false;
        };
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                if self.reset_frame {
                    self.reset_frame = false;
                    shell.request_redraw();
                } else {
                    shell.request_input_method(&method(spec, bounds, scale));
                    self.requested = true;
                }
                false
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                physical_key,
                repeat: false,
                ..
            }) if self.requested && self.opened && keymap::evdev(*physical_key).is_some() => {
                self.fresh_activity = true;
                false // The regular physical key is still delivered normally.
            }
            Event::InputMethod(event) => {
                if self.requested {
                    match event {
                        ImeEvent::Opened => {
                            self.opened = true;
                            self.fresh_activity = false;
                        }
                        ImeEvent::Closed => {
                            if self.opened {
                                emit(shell, spec.generation, ImeInput::Closed);
                            }
                            self.opened = false;
                            self.fresh_activity = false;
                        }
                        _ if self.opened => {
                            // Winit does not expose the compositor's done serial
                            // and may synthesize Opened. An old bare commit is
                            // not evidence that the new field was used. This
                            // reduces misdelivery but cannot prove provenance
                            // once there is fresh activity in a nonsecure field.
                            if matches!(event, ImeEvent::Preedit(text, _) if !text.is_empty() && valid(text))
                            {
                                self.fresh_activity = true;
                            }
                            if (self.fresh_activity || !matches!(event, ImeEvent::Commit(_)))
                                && let Some(input) = translate(event)
                            {
                                emit(shell, spec.generation, input);
                            }
                        }
                        _ => {}
                    }
                }
                shell.capture_event();
                true
            }
            _ => false,
        }
    }
}

fn method(spec: &ImeSpec, bounds: Rectangle, scale: f32) -> InputMethod<String> {
    let [x, y, w, h] = spec.cursor;
    let scale = safe_scale(scale);
    let shape = |offset: i32, length: i32, available: f32| {
        let available = available.max(1.);
        let length = (length.max(1) as f32 / scale).clamp(1., available);
        let offset = (offset as f32 / scale).clamp(0., available - length);
        (offset, length)
    };
    let (x, width) = shape(x, w, bounds.width);
    let (y, height) = shape(y, h, bounds.height);
    InputMethod::Enabled {
        cursor: Rectangle {
            x: bounds.x + x,
            y: bounds.y + y,
            width,
            height,
        },
        purpose: Purpose::Normal,
        preedit: None,
    }
}
fn emit(shell: &mut Shell<'_, SurfaceEvent>, generation: u64, input: ImeInput) {
    shell.publish(SurfaceEvent::Input(BrowserInput::Ime { generation, input }));
}
fn valid(text: &str) -> bool {
    text.len() <= MAX_TEXT_BYTES && !text.as_bytes().contains(&0)
}
fn translate(event: &ImeEvent) -> Option<ImeInput> {
    match event {
        ImeEvent::Preedit(text, selection) if valid(text) => {
            let range = selection
                .as_ref()
                .filter(|r| text.is_char_boundary(r.start) && text.is_char_boundary(r.end))
                .map(|r| (r.start, r.end));
            Some(ImeInput::Preedit(text.clone(), range))
        }
        ImeEvent::Commit(text) if valid(text) => Some(ImeInput::Commit(text.clone())),
        // Clear rather than leave a stale preedit visible for rejected input.
        ImeEvent::Preedit(..) | ImeEvent::Commit(_) => Some(ImeInput::Preedit(String::new(), None)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(generation: u64) -> ImeSpec {
        ImeSpec {
            cursor: [30, 60, 2, 30],
            secure: false,
            generation,
        }
    }
    #[test]
    fn candidate_geometry_includes_the_pane_origin_and_accessibility_scale() {
        let bounds = Rectangle {
            x: 400.,
            y: 25.,
            width: 300.,
            height: 500.,
        };
        assert_eq!(
            method(&spec(3), bounds, 1.5),
            InputMethod::Enabled {
                cursor: Rectangle {
                    x: 420.,
                    y: 65.,
                    width: 2. / 1.5,
                    height: 20.
                },
                purpose: Purpose::Normal,
                preedit: None
            }
        );
    }
    #[test]
    fn invalid_preedit_offsets_do_not_split_a_unicode_scalar() {
        assert_eq!(
            translate(&ImeEvent::Preedit("é".into(), Some(1..2))),
            Some(ImeInput::Preedit("é".into(), None))
        );
        assert_eq!(
            translate(&ImeEvent::Preedit("é".into(), Some(0..2))),
            Some(ImeInput::Preedit("é".into(), Some((0, 2))))
        );
        assert_eq!(
            translate(&ImeEvent::Commit("a\0b".into())),
            Some(ImeInput::Preedit(String::new(), None))
        );
    }
    #[test]
    fn synthetic_opened_and_empty_preedit_do_not_authorize_a_bare_commit_after_handoff() {
        let mut s = Session::default();
        let mut output = vec![];
        let mut shell = Shell::new(&mut output);
        let bounds = Rectangle::with_size(Size::new(300., 200.));
        let redraw = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        let open = Event::InputMethod(ImeEvent::Opened);
        let commit = Event::InputMethod(ImeEvent::Commit("語".into()));
        let empty = Event::InputMethod(ImeEvent::Preedit(String::new(), None));
        let preedit = Event::InputMethod(ImeEvent::Preedit("t".into(), Some(1..1)));
        s.select(Some(1), &mut shell);
        for ev in [&redraw, &redraw, &open, &preedit, &commit] {
            s.update(ev, Some(&spec(1)), bounds, 1., &mut shell);
        }
        s.select(Some(2), &mut shell);
        for ev in [
            &commit, &redraw, &redraw, &commit, &open, &empty, &commit, &preedit, &commit,
        ] {
            s.update(ev, Some(&spec(2)), bounds, 1., &mut shell);
        }
        s.select(None, &mut shell);
        let inputs: Vec<_> = output
            .into_iter()
            .filter_map(|x| {
                if let SurfaceEvent::Input(BrowserInput::Ime { generation, input }) = x {
                    Some((generation, input))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            inputs,
            [
                (1, ImeInput::Preedit("t".into(), Some((1, 1)))),
                (1, ImeInput::Commit("語".into())),
                (1, ImeInput::Closed),
                (2, ImeInput::Preedit(String::new(), None)),
                (2, ImeInput::Preedit("t".into(), Some((1, 1)))),
                (2, ImeInput::Commit("語".into())),
                (2, ImeInput::Closed)
            ]
        );
    }
    #[test]
    fn secure_fields_never_request_external_ime_or_forward_any_commits() {
        let mut s = Session::default();
        let secure = ImeSpec {
            secure: true,
            ..spec(1)
        };
        let bounds = Rectangle::with_size(Size::new(400., 300.));
        let mut output = vec![];
        let mut shell = Shell::new(&mut output);
        for event in [
            Event::Window(window::Event::RedrawRequested(std::time::Instant::now())),
            Event::InputMethod(ImeEvent::Opened),
            Event::InputMethod(ImeEvent::Preedit("a".into(), None)),
            Event::InputMethod(ImeEvent::Commit("b".into())),
        ] {
            s.update(&event, Some(&secure), bounds, 1., &mut shell);
        }
        assert!(!shell.input_method().is_enabled());
        assert!(output.is_empty());
    }
    #[test]
    fn physical_key_after_open_allows_a_nonsecure_commit_without_preedit() {
        let mut s = Session::default();
        let bounds = Rectangle::with_size(Size::new(400., 300.));
        let mut output = vec![];
        let mut shell = Shell::new(&mut output);
        s.select(Some(1), &mut shell);
        let redraw = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        let key = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character("a".into()),
            modified_key: keyboard::Key::Character("a".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyA),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        for event in [
            redraw.clone(),
            redraw,
            Event::InputMethod(ImeEvent::Opened),
            key,
            Event::InputMethod(ImeEvent::Commit("α".into())),
        ] {
            s.update(&event, Some(&spec(1)), bounds, 1., &mut shell);
        }
        assert!(
            matches!(output.as_slice(),[SurfaceEvent::Input(BrowserInput::Ime {generation:1,input:ImeInput::Commit(text)})] if text=="α")
        );
    }
}
