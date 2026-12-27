//! Order the first focused input after the private seat installs its keymap.
use super::*;
use radiance_platform::browser_client::KeymapBackend;
use std::time::Duration;

const MAX_INPUTS: usize = 64;
const MAX_BYTES: usize = 512 * 1024;
const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Request {
    generation: u64,
    pub(super) token: u64,
    epoch: u64,
}

#[derive(Default)]
pub(super) struct Probe {
    next: u64,
    pub(super) active: Option<Request>,
    pub(super) wanted: Option<Request>,
    installing: bool,
    querying_backend: bool,
    queued: VecDeque<HostCommand>,
    bytes: usize,
    pub(super) failed: bool,
    pub(super) raw_token: Option<u64>,
    raw_identity: Option<[u64; 3]>,
}

impl Probe {
    pub(super) fn cancel(&mut self) {
        self.wanted = None;
        self.installing = false;
        self.queued.clear();
        self.bytes = 0;
        self.failed = false;
        self.raw_token = None;
        self.raw_identity = None;
        // The window callback may never run after a window closes. It has
        // not launched blocking work, so invalidate it immediately. Keep a
        // running OS probe until completion instead of spawning more of them.
        if self.querying_backend {
            self.active = None;
            self.querying_backend = false;
        }
    }

    fn enqueue(&mut self, command: HostCommand) -> bool {
        let bytes = connection::input_cost(&command);
        if matches!(
            (self.queued.back(), &command),
            (
                Some(HostCommand::Input(BrowserInput::Pointer(Some(_)))),
                HostCommand::Input(BrowserInput::Pointer(Some(_))),
            )
        ) {
            *self.queued.back_mut().expect("motion sample") = command;
            return true;
        }
        if self.queued.len() >= MAX_INPUTS || bytes > MAX_BYTES - self.bytes {
            return false;
        }
        self.bytes += bytes;
        self.queued.push_back(command);
        true
    }
}

/// Only physical inputs that can move or activate focus. No text, clipboard,
/// keymap payload, mouse motion, wheel or repeated render event is inspected.
fn native_focus_hint_input(
    command: &HostCommand,
    raw_identity: Option<[u64; 3]>,
    editing: bool,
) -> bool {
    fn navigation(code: u32, editing: bool) -> bool {
        // Linux evdev: Escape, Tab, Enter and keypad Enter can leave or
        // activate an editor; Space and movement keys are focus hints
        // only outside a known text editor. Both edges are coalesced.
        matches!(code, 1 | 15 | 28 | 96) || (!editing && matches!(code, 57 | 102..=109))
    }
    match command {
        HostCommand::Input(BrowserInput::RawKey { code, identity, .. }) => {
            raw_identity == Some(*identity) && navigation(*code, editing)
        }
        HostCommand::Input(BrowserInput::Key { code, .. }) => {
            raw_identity.is_none() && navigation(*code, editing)
        }
        HostCommand::Input(BrowserInput::Button { button: 1, .. }) => true,
        _ => false,
    }
}

impl Desktop {
    pub(super) fn refresh_keymap(&mut self) -> Task<Msg> {
        let Some(token) = self.keymap_probe.next.checked_add(1) else {
            return self.keymap_failure();
        };
        self.keymap_probe.next = token;
        let request = Request {
            generation: self.gen_id,
            token,
            epoch: self.surface_epoch,
        };
        self.keymap_probe.wanted = Some(request);
        self.keymap_probe.installing = false;
        self.keymap_probe.failed = false;
        Task::batch([
            self.start_keymap_probe(),
            Task::future(async move {
                tokio::time::sleep(DEADLINE).await;
                Msg::KeymapDeadline(request)
            }),
        ])
    }

    pub(super) fn install_raw_keyboard(
        &mut self,
        identity: [u64; 3],
        sequence: u64,
        map: String,
        masks: [u32; 4],
        repeat: [i32; 2],
    ) -> Task<Msg> {
        // A second live map cannot overtake queued input belonging to an
        // earlier map. Revoke instead of dropping any accepted transition.
        if self.keymap_probe.raw_token.is_some() && self.keymap_probe.wanted.is_some() {
            return self.keymap_failure();
        }
        self.keymap_probe.cancel();
        let Some(token) = self.keymap_probe.next.checked_add(1) else {
            return self.keymap_failure();
        };
        self.keymap_probe.next = token;
        let request = Request {
            generation: self.gen_id,
            token,
            epoch: self.surface_epoch,
        };
        self.keymap_probe.wanted = Some(request);
        self.keymap_probe.installing = true;
        self.keymap_probe.raw_token = Some(token);
        self.keymap_probe.raw_identity = Some(identity);
        self.ime = None;
        self.browser_focused = true;
        if !self.send(HostCommand::Input(BrowserInput::InstallRawKeymap {
            token,
            identity,
            sequence,
            map,
            masks,
            repeat,
        })) {
            return self.transport_failure();
        }
        Task::future(async move {
            tokio::time::sleep(DEADLINE).await;
            Msg::KeymapDeadline(request)
        })
    }

    fn start_keymap_probe(&mut self) -> Task<Msg> {
        if self.keymap_probe.active.is_some() || self.keymap_probe.raw_token.is_some() {
            return Task::none();
        }
        let Some(request) = self.keymap_probe.wanted else {
            return Task::none();
        };
        let Some(window_id) = self.app.presentation_window() else {
            return self.keymap_failure();
        };
        self.keymap_probe.active = Some(request);
        self.keymap_probe.querying_backend = true;
        use iced_runtime::window::raw_window_handle::RawDisplayHandle;
        iced_runtime::window::run(window_id, |w| match w.display_handle().ok()?.as_raw() {
            RawDisplayHandle::Wayland(_) => Some(KeymapBackend::Wayland),
            RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_) => Some(KeymapBackend::X11),
            _ => None,
        })
        .map(move |backend| Msg::KeymapBackend(request, backend))
    }

    pub(super) fn complete_keymap_backend(
        &mut self,
        request: Request,
        backend: Option<KeymapBackend>,
    ) -> Task<Msg> {
        if self.keymap_probe.active != Some(request) || !self.keymap_probe.querying_backend {
            return Task::none();
        }
        self.keymap_probe.querying_backend = false;
        if self.keymap_probe.wanted != Some(request) {
            self.keymap_probe.active = None;
            return self.start_keymap_probe();
        }
        let Some(backend) = backend else {
            self.keymap_probe.active = None;
            return self.keymap_failure();
        };
        if matches!(backend, KeymapBackend::Wayland) {
            self.keymap_probe.active = None;
            if self.browser_focused {
                // Focus on Wayland requires an authoritative grant from the
                // actual Winit keyboard, not a secondary connection.
                return self.keymap_failure();
            }
            self.keymap_probe.cancel();
            return Task::none();
        }
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    radiance_platform::browser_client::system_keymap(backend)
                })
                .await
                .ok()
                .flatten()
            },
            move |map| Msg::Keymap(request, map),
        )
    }

    pub(super) fn complete_keymap(&mut self, request: Request, map: Option<String>) -> Task<Msg> {
        if self.keymap_probe.active != Some(request) {
            return Task::none();
        }
        self.keymap_probe.active = None;
        self.keymap_probe.querying_backend = false;
        if self.keymap_probe.wanted != Some(request) {
            return self.start_keymap_probe();
        }
        if self.gen_id != request.generation
            || !matches!(self.phase, Phase::Booting | Phase::Native)
        {
            self.keymap_probe.cancel();
            return Task::none();
        }
        let Some(map) = map else {
            return self.keymap_failure();
        };
        self.keymap_probe.installing = true;
        if !self.send(HostCommand::Input(BrowserInput::InstallKeymap {
            token: request.token,
            map,
        })) {
            return self.transport_failure();
        }
        Task::none()
    }

    pub(super) fn acknowledge_keymap(&mut self, token: u64, success: bool) -> Task<Msg> {
        if !success && self.keymap_probe.raw_token == Some(token) {
            return self.keymap_failure();
        }
        let Some(request) = self.keymap_probe.wanted.filter(|request| {
            self.keymap_probe.installing
                && request.token == token
                && request.generation == self.gen_id
        }) else {
            return Task::none();
        };
        if !success {
            return self.keymap_failure();
        }
        let queued = std::mem::take(&mut self.keymap_probe.queued);
        let raw_token = self.keymap_probe.raw_token;
        let raw_identity = self.keymap_probe.raw_identity;
        self.keymap_probe.cancel();
        self.keymap_probe.raw_token = raw_token;
        self.keymap_probe.raw_identity = raw_identity;
        if queued.is_empty() && raw_token.is_none() {
            return Task::none();
        }
        // The private keyboard keymap precedes these commands on its Wayland
        // connection. Never replay a click, clipboard or key from another
        // focus, hidden pane, or previously measured geometry.
        if request.epoch != self.surface_epoch
            || self.phase != Phase::Native
            || !self.visible()
            || !self.browser_focused
            || self.resume_geometry.is_some()
            || self.transition.is_some()
            || !self.presentation.matches_viewport()
        {
            // A stale local focus cannot become interactive just because an
            // unrelated installation completed. Reset both sides' focus.
            self.keymap_probe.cancel();
            self.browser_focused = false;
            self.focus_after_transition = false;
            self.ime = None;
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            if !self.send(HostCommand::Input(BrowserInput::Focus(false))) {
                return self.transport_failure();
            }
            return Task::none();
        }
        let mut focus_hint = false;
        let mut page_zoom = false;
        for command in queued {
            page_zoom |= matches!(&command, HostCommand::PageZoom { .. });
            focus_hint |= native_focus_hint_input(
                &command,
                self.keymap_probe.raw_identity,
                self.ime.is_some(),
            );
            if !self.send(command) {
                return self.transport_failure();
            }
        }
        // Commands have now been dispatched in their original order after
        // the current map ACK; this is a hint, not a native input ACK.
        if focus_hint {
            self.notify_source_focus_input();
        }
        if page_zoom {
            self.new_frame_generation(true)
        } else {
            Task::none()
        }
    }

    pub(super) fn native_input_ready(&self) -> bool {
        !self.keymap_probe.failed && self.keymap_probe.wanted.is_none()
    }

    /// A scoped editor may open only under an acknowledged replica grant.
    pub(super) fn acknowledged_ime_authority(&self) -> Option<[u64; 3]> {
        if !self.browser_focused
            || !self.native_input_ready()
            || self.keymap_probe.raw_token.is_none()
        {
            return None;
        }
        self.keymap_probe.raw_identity
    }

    pub(super) fn keymap_deadline(&mut self, request: Request) -> Task<Msg> {
        if self.keymap_probe.wanted == Some(request) {
            self.keymap_failure()
        } else {
            Task::none()
        }
    }

    pub(super) fn ordered_input(&mut self, command: HostCommand) -> Task<Msg> {
        if self.keymap_probe.failed {
            return Task::none();
        }
        // Keep harmless hover/scroll while the boot probe runs. Once the
        // browser receives a local focus intent, all subsequent commands
        // are ordered with that click, including clipboard and IME input.
        if self.browser_focused && self.keymap_probe.wanted.is_some() {
            if !self.keymap_probe.enqueue(command) {
                return self.keymap_failure();
            }
            return Task::none();
        }
        let page_zoom = matches!(&command, HostCommand::PageZoom { .. });
        let focus_hint = self.browser_focused
            && self.native_input_ready()
            && native_focus_hint_input(
                &command,
                self.keymap_probe.raw_identity,
                self.ime.is_some(),
            );
        if !self.send(command) {
            return self.transport_failure();
        }
        // Send first. The source worker independently checks actual native
        // focus after a bounded coalesced delay; this never replays input.
        if focus_hint {
            self.notify_source_focus_input();
        }
        // The helper will paint the new document bounds before this frame
        // generation can restore authority. Send only after actual dispatch,
        // never ahead of a shortcut waiting for the acknowledged keymap.
        if page_zoom {
            self.new_frame_generation(true)
        } else {
            Task::none()
        }
    }

    pub(super) fn keymap_failure(&mut self) -> Task<Msg> {
        let raw = self.keymap_probe.raw_token.is_some();
        self.keymap_probe.cancel();
        // Drop the captured input rather than replay it with an unknown
        // layout. Keep the existing helper/tabs alive and offer explicit retry.
        self.keymap_probe.failed = true;
        self.browser_focused = false;
        self.focus_after_transition = false;
        self.ime = None;
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
        if !self.send(HostCommand::Input(if raw {
            BrowserInput::RawKeyboardRevoked
        } else {
            BrowserInput::Focus(false)
        })) {
            return self.transport_failure();
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::browser_bridge::ImeInput;

    #[test]
    fn focus_hints_are_only_current_physical_navigation_or_primary_click() {
        let identity = [1, 2, 3];
        let raw = |code, pressed| {
            HostCommand::Input(BrowserInput::RawKey {
                code,
                pressed,
                identity,
                sequence: 7,
                masks: [0; 4],
            })
        };
        let legacy = |code, pressed| HostCommand::Input(BrowserInput::Key { code, pressed });
        for code in [1, 15, 28, 57, 96, 102, 103, 104, 105, 106, 107, 108, 109] {
            for pressed in [true, false] {
                assert!(native_focus_hint_input(
                    &raw(code, pressed),
                    Some(identity),
                    false
                ));
                assert!(native_focus_hint_input(&legacy(code, pressed), None, false));
                assert!(!native_focus_hint_input(
                    &raw(code, pressed),
                    Some([1, 2, 4]),
                    false
                ));
                assert!(!native_focus_hint_input(
                    &legacy(code, pressed),
                    Some(identity),
                    false
                ));
            }
        }
        for code in [57, 102, 103, 104, 105, 106, 107, 108, 109] {
            assert!(!native_focus_hint_input(
                &raw(code, true),
                Some(identity),
                true
            ));
        }
        assert!(native_focus_hint_input(
            &raw(15, true),
            Some(identity),
            true
        ));
        for code in [2, 16, 30, 42, 54, 56, 110] {
            assert!(!native_focus_hint_input(
                &raw(code, true),
                Some(identity),
                false
            ));
            assert!(!native_focus_hint_input(&legacy(code, false), None, false));
        }
        for pressed in [true, false] {
            let left = HostCommand::Input(BrowserInput::Button { button: 1, pressed });
            assert!(native_focus_hint_input(&left, Some(identity), false));
            let right = HostCommand::Input(BrowserInput::Button { button: 3, pressed });
            assert!(!native_focus_hint_input(&right, Some(identity), false));
        }
        assert!(!native_focus_hint_input(
            &HostCommand::Input(BrowserInput::Pointer(Some([5., 5.]))),
            Some(identity),
            false
        ));
        assert!(!native_focus_hint_input(
            &HostCommand::Input(BrowserInput::Focus(true)),
            Some(identity),
            false
        ));
    }

    #[test]
    fn delayed_input_is_bounded_and_keeps_button_and_key_order() {
        let mut probe = Probe::default();
        for command in [
            HostCommand::Input(BrowserInput::Focus(true)),
            HostCommand::Input(BrowserInput::Pointer(Some([1., 1.]))),
            HostCommand::Input(BrowserInput::Pointer(Some([3., 4.]))),
            HostCommand::Input(BrowserInput::Button {
                button: 1,
                pressed: true,
            }),
            HostCommand::Input(BrowserInput::Button {
                button: 1,
                pressed: false,
            }),
            HostCommand::Input(BrowserInput::Key {
                code: 39,
                pressed: true,
            }),
            HostCommand::Input(BrowserInput::Key {
                code: 39,
                pressed: false,
            }),
        ] {
            assert!(probe.enqueue(command));
        }
        assert!(matches!(
            probe.queued.make_contiguous(),
            [
                HostCommand::Input(BrowserInput::Focus(true)),
                HostCommand::Input(BrowserInput::Pointer(Some([3., 4.]))),
                HostCommand::Input(BrowserInput::Button { pressed: true, .. }),
                HostCommand::Input(BrowserInput::Button { pressed: false, .. }),
                HostCommand::Input(BrowserInput::Key {
                    code: 39,
                    pressed: true
                }),
                HostCommand::Input(BrowserInput::Key {
                    code: 39,
                    pressed: false
                }),
            ]
        ));
        assert!(probe.enqueue(HostCommand::Input(BrowserInput::Clipboard(
            "x".repeat(MAX_BYTES)
        ))));
        assert!(!probe.enqueue(HostCommand::Input(BrowserInput::Clipboard("x".into()))));
        while probe.queued.len() < MAX_INPUTS {
            assert!(probe.enqueue(HostCommand::Input(BrowserInput::Key {
                code: 39,
                pressed: true
            })));
        }
        assert!(!probe.enqueue(HostCommand::Input(BrowserInput::Key {
            code: 39,
            pressed: false
        })));
        probe.cancel();
        assert!(probe.queued.is_empty());
        assert_eq!(probe.bytes, 0);
    }
    #[test]
    fn scoped_batch_counts_both_payloads_toward_pending_budget() {
        let mut probe = Probe::default();
        assert!(probe.enqueue(HostCommand::Input(BrowserInput::Clipboard(
            "a".repeat(MAX_BYTES - 8)
        ))));
        let batch = BrowserInput::Ime {
            generation: 7,
            input: ImeInput::Batch {
                authority: [1, 2, 3],
                preedit: "abcd".into(),
                selection: None,
                commit: Some("αβ".into()),
            },
        };
        assert!(probe.enqueue(HostCommand::Input(batch.clone())));
        assert_eq!(probe.bytes, MAX_BYTES);
        assert!(!probe.enqueue(HostCommand::Input(batch)));
    }
}
