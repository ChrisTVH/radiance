//! Drive the outer native seat; commands move through the same paths as user input.
use super::{SIZE, WAIT, frame::Frame};
use radiance_platform::offscreen::{Compositor, DisplaySocket, Event, ImeInput, ImeSpec, Input};
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
pub(super) struct Seat {
    compositor: Compositor,
    frame: Arc<Mutex<Frame>>,
    ime: mpsc::Receiver<Option<ImeSpec>>,
    clipboard: mpsc::Receiver<String>,
}
impl Seat {
    pub(super) fn start(socket: &DisplaySocket) -> Self {
        let frame = Arc::new(Mutex::new(Frame::default()));
        let (ime_tx, ime) = mpsc::channel();
        let (clipboard_tx, clipboard) = mpsc::channel();
        let store = Arc::clone(&frame);
        let compositor = Compositor::start(socket.path(), SIZE, move |event| match event {
            Event::Frame {
                width,
                height,
                rgba,
            } => {
                *store.lock().unwrap() = Frame {
                    width,
                    height,
                    rgba,
                };
            }
            Event::Ime(spec) => {
                let _ = ime_tx.send(spec);
            }
            Event::Clipboard(text) => {
                let _ = clipboard_tx.send(text);
            }
            Event::Failed(error) => panic!("private compositor: {error}"),
            _ => (),
        })
        .unwrap();
        let seat = Seat {
            compositor,
            frame,
            ime,
            clipboard,
        };
        use smithay::input::keyboard::xkb;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(
            &context,
            "",
            "pc105",
            "es",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        seat.compositor
            .input(Input::Keymap(map.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)));
        seat.compositor.input(Input::Focus(true));
        seat
    }
    pub(super) fn click(&self, point: [f32; 2]) {
        self.compositor.input(Input::Pointer(Some(point)));
        for pressed in [true, false] {
            self.compositor.input(Input::Button { button: 1, pressed });
        }
    }
    pub(super) fn key(&self, code: u32) {
        for pressed in [true, false] {
            self.compositor.input(Input::Key { code, pressed });
        }
    }
    pub(super) fn chord(&self, modifiers: &[u32], code: u32) {
        for &code in modifiers {
            self.compositor.input(Input::Key {
                code,
                pressed: true,
            });
        }
        self.key(code);
        for &code in modifiers.iter().rev() {
            self.compositor.input(Input::Key {
                code,
                pressed: false,
            });
        }
    }
    pub(super) fn shortcut(&self, code: u32) {
        self.chord(&[29], code);
    }
    pub(super) fn wait<T>(&self, label: &str, read: impl Fn(&Frame) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            {
                let frame = self.frame.lock().unwrap();
                if let Some(value) = read(&frame) {
                    return value;
                }
                if Instant::now() >= deadline {
                    frame.capture("failure");
                    panic!("timed out waiting for {label}");
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
    pub(super) fn capture(&self, name: &str) {
        self.frame.lock().unwrap().capture(name);
    }
    pub(super) fn focus_field(&self, point: [f32; 2]) -> u64 {
        self.ime.try_iter().for_each(drop);
        self.click(point);
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(spec) = self
                .ime
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("real Iced window enables outer IME after click")
                && !spec.secure
            {
                return spec.generation;
            }
        }
    }
    pub(super) fn resize_shortcut(&self, label: &str) {
        self.ime.try_iter().for_each(drop);
        self.key(87); // F11
        let deadline = Instant::now() + WAIT;
        let mut disabled = false;
        loop {
            match self
                .ime
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(None) => disabled = true,
                Ok(Some(spec)) if disabled && !spec.secure => return,
                Ok(Some(_)) => {}
                Err(error) => {
                    self.capture("failure");
                    panic!("IME focus was not restored after {label}: {error}");
                }
            }
        }
    }
    pub(super) fn paste(&self, value: &str) {
        self.compositor.input(Input::Clipboard(value.into()));
        // Allow the system clipboard offer to be dispatched before Iced may
        // synchronously read it for its Ctrl+V event.
        thread::sleep(Duration::from_millis(300));
        self.shortcut(47);
        // GTK and WebKit request the selection asynchronously. The next
        // copy must not overtake the paste on the independent native seats.
        thread::sleep(Duration::from_millis(300));
    }
    pub(super) fn copy(&self, expected: &str) {
        self.clipboard.try_iter().for_each(drop);
        self.shortcut(30);
        self.shortcut(46);
        let text = self
            .clipboard
            .recv_timeout(WAIT)
            .expect("clipboard from real Iced application");
        assert_eq!(text, expected);
    }
    pub(super) fn edit(&self, generation: u64) {
        self.key(30);
        // The host probes the actual outer seat's Spanish keymap.
        self.key(39);
        self.compositor.input(Input::Key {
            code: 100,
            pressed: true,
        });
        self.key(3);
        self.compositor.input(Input::Key {
            code: 100,
            pressed: false,
        });
        // Select and read back the first physical keys before the IME sends its
        // separate events. Never retry or delay the initial Spanish keystrokes:
        // a fallback US keymap on the first interactive frame must fail here.
        self.copy("añ@");
        self.compositor.input(Input::Ime {
            generation,
            input: ImeInput::Preedit("東京".into(), Some((0, "東京".len()))),
        });
        self.compositor.input(Input::Ime {
            generation,
            input: ImeInput::Commit("東京".into()),
        });
        self.paste("é");
        self.copy("東京é");
    }
}
