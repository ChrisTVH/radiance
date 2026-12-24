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
    cursor: mpsc::Receiver<String>,
}
impl Seat {
    pub(super) fn start(socket: &DisplaySocket, vulkan: bool) -> Self {
        let frame = Arc::new(Mutex::new(Frame::default()));
        let (ime_tx, ime) = mpsc::channel();
        let (clipboard_tx, clipboard) = mpsc::channel();
        let (cursor_tx, cursor) = mpsc::channel();
        let store = Arc::clone(&frame);
        let callback = move |event| match event {
            Event::Frame {
                width,
                height,
                rgba,
                ..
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
            Event::Cursor(name) => {
                let _ = cursor_tx.send(name);
            }
            Event::KeymapReady { .. } => {}
            Event::Failed(error) => panic!("private compositor: {error}"),
        };
        #[cfg(feature = "offscreen-gpu")]
        let start = if vulkan {
            Compositor::start_gpu
        } else {
            Compositor::start
        };
        #[cfg(not(feature = "offscreen-gpu"))]
        let start = {
            assert!(!vulkan, "Vulkan fixture needs the GPU compositor");
            Compositor::start
        };
        let compositor = start(socket.path(), SIZE, callback).unwrap();
        let seat = Seat {
            compositor,
            frame,
            ime,
            clipboard,
            cursor,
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
    pub(super) fn wait_text_cursor(&self, point: [f32; 2]) {
        self.cursor.try_iter().for_each(drop);
        self.compositor.input(Input::Pointer(Some(point)));
        let deadline = Instant::now() + WAIT;
        let mut observed = Vec::new();
        let mut offset = 0.;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self
                .cursor
                .recv_timeout(remaining.min(Duration::from_millis(100)))
            {
                Ok(name) if matches!(name.as_str(), "text" | "vertical-text" | "xterm") => return,
                Ok(name) => {
                    if observed.last() != Some(&name) {
                        observed.push(name);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {
                    // A motion sent during the inactive resume gate is dropped.
                    // Hover inside the field until a real cursor reaches the
                    // outer seat, without sending test clicks or keystrokes.
                    offset = if offset == 0. { 1. } else { 0. };
                    self.compositor
                        .input(Input::Pointer(Some([point[0] + offset, point[1]])));
                }
                Err(error) => {
                    self.capture("failure");
                    panic!(
                        "browser did not restore its interactive text cursor: {error}; observed {observed:?}"
                    );
                }
            }
        }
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
