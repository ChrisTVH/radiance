//! Drive the outer native seat; commands move through the same paths as user input.
use super::{WAIT, frame::Frame};
use radiance_platform::offscreen::{
    Compositor, DisplaySocket, Event, ImeInput, ImeSpec, Input, RawKey, RawKeyboardState,
};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
#[cfg(feature = "input-fixture")]
mod topology;
pub(super) struct Seat {
    compositor: Compositor,
    frame: Arc<Mutex<Frame>>,
    ime: mpsc::Receiver<Option<ImeSpec>>,
    clipboard: mpsc::Receiver<String>,
    cursor: mpsc::Receiver<String>,
    replica: RefCell<Option<Replica>>,
    #[cfg(feature = "clipboard-fixture")]
    reads: Arc<[std::sync::atomic::AtomicUsize; 2]>,
}
// The test seat may model authoritative compositor masks without a physical
// modifier transition. This is not an installed compositor or global hook.
struct Replica {
    state: RawKeyboardState,
    ctrl: u32,
    shift: u32,
}
impl Replica {
    fn next(&mut self) -> RawKeyboardState {
        self.state.sequence += 1;
        self.state
    }
}

impl Seat {
    pub(super) fn start(socket: &DisplaySocket, vulkan: bool, size: [u32; 2]) -> Self {
        let frame = Arc::new(Mutex::new(Frame::default()));
        let (ime_tx, ime) = mpsc::channel();
        let (clipboard_tx, clipboard) = mpsc::channel();
        let (cursor_tx, cursor) = mpsc::channel();
        let store = Arc::clone(&frame);
        #[cfg(feature = "clipboard-fixture")]
        let reads = Arc::new([
            std::sync::atomic::AtomicUsize::new(0),
            std::sync::atomic::AtomicUsize::new(0),
        ]);
        #[cfg(feature = "clipboard-fixture")]
        let counts = Arc::clone(&reads);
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
            Event::PrimaryOwner { .. }
            | Event::SelectionDemand(_)
            | Event::SelectionFinished { .. } => {}
            #[cfg(feature = "clipboard-fixture")]
            Event::FixtureSelectionRead(kind) => {
                let index = match kind {
                    radiance_platform::offscreen::SelectionKind::Standard => 0,
                    radiance_platform::offscreen::SelectionKind::Primary => 1,
                };
                counts[index].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Event::DmabufFrame { .. }
            | Event::FrameTransportReady { .. }
            | Event::FrameTransportLost { .. } => {
                panic!("unexpected direct transport without negotiation")
            }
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
        let compositor = start(socket.path(), size, callback).unwrap();
        let seat = Seat {
            compositor,
            frame,
            ime,
            clipboard,
            cursor,
            replica: RefCell::new(None),
            #[cfg(feature = "clipboard-fixture")]
            reads,
        };
        seat.layout("es", "");
        seat.compositor.input(Input::Focus(true));
        seat
    }
    pub(super) fn layout(&self, layouts: &str, options: &str) {
        use smithay::input::keyboard::xkb;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(
            &context,
            "",
            "pc105",
            layouts,
            "",
            Some(options.to_owned()),
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("synthetic keymap");
        // The same compositor queue orders the replacement before the next
        // physical press. The Iced history field is the outer-seat control.
        self.compositor
            .input(Input::Keymap(map.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)));
    }
    pub(super) fn replica_layout(&self, layouts: &str, repeat: [i32; 2]) {
        use smithay::input::keyboard::xkb;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(
            &context,
            "",
            "pc105",
            layouts,
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let ctrl = 1u32.checked_shl(map.mod_get_index("Control")).unwrap();
        let shift = 1u32.checked_shl(map.mod_get_index("Shift")).unwrap();
        let mut replica = self.replica.borrow_mut();
        let (epoch, sequence) = replica
            .as_ref()
            .map_or((1, 1), |r| (r.state.identity[2] + 1, r.state.sequence + 1));
        let state = RawKeyboardState {
            identity: [1, 1, epoch],
            sequence,
            masks: [0; 4],
            repeat,
        };
        self.compositor.input(Input::InstallRawKeymap {
            token: epoch,
            state,
            map: map.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1),
        });
        *replica = Some(Replica { state, ctrl, shift });
    }
    pub(super) fn replica_group(&self, group: u32) {
        let mut replica = self.replica.borrow_mut();
        let r = replica.as_mut().unwrap();
        r.state.masks[3] = group;
        self.compositor.input(Input::RawKeyboardState(r.next()));
    }
    pub(super) fn replica_rate(&self, repeat: [i32; 2]) {
        let mut replica = self.replica.borrow_mut();
        let r = replica.as_mut().unwrap();
        r.state.repeat = repeat;
        self.compositor.input(Input::RawKeyboardState(r.next()));
    }
    pub(super) fn transition(&self, code: u32, pressed: bool) {
        let mut replica = self.replica.borrow_mut();
        if let Some(r) = replica.as_mut() {
            let state = r.next();
            self.compositor.input(Input::RawKey(RawKey {
                code,
                pressed,
                identity: state.identity,
                sequence: state.sequence,
                masks: state.masks,
            }));
            let mask = match code {
                29 => r.ctrl,
                42 => r.shift,
                _ => 0,
            };
            if mask != 0 {
                if pressed {
                    r.state.masks[0] |= mask;
                } else {
                    r.state.masks[0] &= !mask;
                }
                self.compositor.input(Input::RawKeyboardState(r.next()));
            }
        } else {
            self.compositor.input(Input::Key { code, pressed });
        }
    }
    #[cfg(feature = "input-fixture")]
    pub(super) fn second_keyboard(&self, enabled: bool) {
        self.ime.try_iter().for_each(drop);
        self.compositor.input(Input::TestSecondKeyboard(enabled));
    }
    #[cfg(feature = "input-fixture")]
    pub(super) fn wait_ime_disabled(&self) {
        let deadline = Instant::now() + WAIT;
        loop {
            if self
                .ime
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("IME disabled after revoke")
                .is_none()
            {
                return;
            }
        }
    }
    #[cfg(feature = "ime-fixture")]
    pub(super) fn fixture_ime(&self, mode: radiance_platform::offscreen::FixtureIme) {
        self.compositor.input(Input::FixtureIme(mode));
    }
    #[cfg(any(feature = "ime-fixture", feature = "clipboard-fixture"))]
    pub(super) fn await_new_ime_generation(&self, previous: u64) -> u64 {
        self.await_new_ime_spec(previous).generation
    }
    #[cfg(any(feature = "ime-fixture", feature = "clipboard-fixture"))]
    pub(super) fn await_new_ime_spec(&self, previous: u64) -> ImeSpec {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(spec) = self
                .ime
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("expected new nonsecure outer field generation")
                && !spec.secure
                && spec.generation != previous
            {
                return spec;
            }
        }
    }
    #[cfg(feature = "clipboard-fixture")]
    pub(super) fn caret_change(&self, previous: &ImeSpec) -> ImeSpec {
        self.caret_change_after("text edit", previous)
    }

    #[cfg(feature = "clipboard-fixture")]
    pub(super) fn caret_change_after(&self, label: &str, previous: &ImeSpec) -> ImeSpec {
        let deadline = Instant::now() + WAIT;
        // Keep bounded, non-content protocol diagnostics on failure. A newer
        // generation, disable, or unchanged rectangle still fails as before.
        let mut recent = std::collections::VecDeque::new();
        loop {
            match self
                .ime
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Some(spec))
                    if !spec.secure
                        && spec.generation == previous.generation
                        && spec.cursor[..2] != previous.cursor[..2] =>
                {
                    return spec;
                }
                Ok(spec) => {
                    if recent.len() == 8 {
                        recent.pop_front();
                    }
                    recent.push_back(spec.map(|s| (s.generation, s.cursor, s.secure)));
                }
                Err(error) => {
                    self.capture("failure");
                    panic!(
                        "caret did not move after {label}: {error}; prior generation={}, cursor={:?}, observed={recent:?}",
                        previous.generation, previous.cursor
                    );
                }
            }
        }
    }
    #[cfg(feature = "clipboard-fixture")]
    pub(super) fn latest_field(&self, mut previous: ImeSpec) -> ImeSpec {
        for spec in self.ime.try_iter().flatten() {
            if !spec.secure {
                previous = spec;
            }
        }
        previous
    }
    pub(super) fn compose(&self, generation: u64, input: ImeInput) {
        self.compositor.input(Input::Ime { generation, input });
    }
    pub(super) fn move_pointer(&self, point: [f32; 2]) {
        self.compositor.input(Input::Pointer(Some(point)));
    }
    pub(super) fn click(&self, point: [f32; 2]) {
        self.compositor.input(Input::Pointer(Some(point)));
        for pressed in [true, false] {
            self.compositor.input(Input::Button { button: 1, pressed });
        }
    }
    pub(super) fn drag(&self, from: [f32; 2], to: [f32; 2]) {
        self.move_pointer(from);
        self.compositor.input(Input::Button {
            button: 1,
            pressed: true,
        });
        self.move_pointer(to);
        self.compositor.input(Input::Button {
            button: 1,
            pressed: false,
        });
    }
    pub(super) fn key(&self, code: u32) {
        for pressed in [true, false] {
            self.transition(code, pressed);
        }
    }
    pub(super) fn chord(&self, modifiers: &[u32], code: u32) {
        for &code in modifiers {
            self.transition(code, true);
        }
        self.key(code);
        for &code in modifiers.iter().rev() {
            self.transition(code, false);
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
        self.wait_native_cursor(point, &["text", "vertical-text", "xterm"]);
    }
    #[cfg(feature = "clipboard-fixture")]
    pub(super) fn wait_link_cursor(&self, point: [f32; 2]) {
        self.wait_native_cursor(point, &["pointer", "hand", "hand1", "hand2"]);
    }
    fn wait_native_cursor(&self, point: [f32; 2], expected: &[&str]) {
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
                Ok(name) if expected.contains(&name.as_str()) => return,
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
                        "browser did not restore expected cursor {expected:?}: {error}; observed {observed:?}"
                    );
                }
            }
        }
    }
    pub(super) fn focus_field(&self, point: [f32; 2]) -> u64 {
        self.focused_field_spec(point).generation
    }
    pub(super) fn focused_field_spec(&self, point: [f32; 2]) -> ImeSpec {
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
                return spec;
            }
        }
    }
    /// Sibling Iced text fields share a Wayland text-input instance and
    /// moving between them need not reset the protocol generation. Require
    /// an actual disable/enable boundary before requesting a fresh spec.
    pub(super) fn blur_then_focus(&self, blur: [f32; 2], point: [f32; 2]) -> u64 {
        self.ime.try_iter().for_each(drop);
        self.click(blur);
        let deadline = Instant::now() + WAIT;
        loop {
            if self
                .ime
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("click outside text controls disables outer IME")
                .is_none()
            {
                break;
            }
        }
        self.focus_field(point)
    }
    /// A resize of an Iced widget may keep the active Wayland text-input
    /// instance. Consume explicit updates without assuming a reset; reject
    /// a final disabled or secure state. The caller must prove the supplied
    /// generation with a real composition and exact read-back.
    pub(super) fn current_ime_generation(&self, previous: u64) -> u64 {
        self.ime
            .try_iter()
            .last()
            .map_or(Some(previous), |spec| {
                spec.filter(|s| !s.secure).map(|s| s.generation)
            })
            .expect("text field still owns IME")
    }
    pub(super) fn resize_shortcut(&self, label: &str) -> u64 {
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
                Ok(Some(spec)) if disabled && !spec.secure => return spec.generation,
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

#[cfg(feature = "clipboard-fixture")]
impl Seat {
    pub(super) fn seed_selection(
        &self,
        kind: radiance_platform::offscreen::SelectionKind,
        text: &str,
    ) {
        self.seed_selection_mode(kind, text, false);
    }
    pub(super) fn seed_held_selection(
        &self,
        kind: radiance_platform::offscreen::SelectionKind,
        text: &str,
    ) {
        self.seed_selection_mode(kind, text, true);
    }
    pub(super) fn release_held_selection(&self) {
        self.compositor.input(Input::FixtureReleaseSelection);
    }
    fn seed_selection_mode(
        &self,
        kind: radiance_platform::offscreen::SelectionKind,
        text: &str,
        withhold: bool,
    ) {
        self.compositor.input(Input::FixtureSelection {
            kind,
            text: text.into(),
            withhold,
        });
        // Explicit synthetic fixture setup: allow Wayland metadata dispatch,
        // not a production paste delay.
        thread::sleep(Duration::from_millis(300));
    }
    pub(super) fn reads(&self) -> [usize; 2] {
        self.reads
            .each_ref()
            .map(|n| n.load(std::sync::atomic::Ordering::Relaxed))
    }
    pub(super) fn wait_reads(&self, expected: [usize; 2]) {
        let deadline = Instant::now() + WAIT;
        while self.reads() != expected {
            assert!(
                Instant::now() < deadline,
                "selection reads: {:?}, expected {expected:?}",
                self.reads()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    pub(super) fn button_at(&self, button: u16, point: [f32; 2]) {
        self.compositor.input(Input::Pointer(Some(point)));
        for pressed in [true, false] {
            self.compositor.input(Input::Button { button, pressed });
        }
    }
}
