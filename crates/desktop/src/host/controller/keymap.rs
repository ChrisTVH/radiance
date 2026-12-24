//! Order the first focused input after the private seat installs its keymap.
use super::*;
use radiance_desktop::browser_bridge::ImeInput;
use radiance_platform::offscreen::KeymapBackend;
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
}

impl Probe {
    pub(super) fn cancel(&mut self) {
        self.wanted = None;
        self.installing = false;
        self.queued.clear();
        self.bytes = 0;
        self.failed = false;
        // The window callback may never run after a window closes. It has
        // not launched blocking work, so invalidate it immediately. Keep a
        // running OS probe until completion instead of spawning more of them.
        if self.querying_backend {
            self.active = None;
            self.querying_backend = false;
        }
    }

    fn enqueue(&mut self, command: HostCommand) -> bool {
        let bytes = match &command {
            HostCommand::Input(
                BrowserInput::Clipboard(text)
                | BrowserInput::Ime {
                    input: ImeInput::Preedit(text, _) | ImeInput::Commit(text),
                    ..
                },
            ) => text.len(),
            _ => 0,
        };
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

    fn start_keymap_probe(&mut self) -> Task<Msg> {
        if self.keymap_probe.active.is_some() {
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
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    radiance_platform::offscreen::system_keymap(backend)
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
        self.keymap_probe.cancel();
        if queued.is_empty() {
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
            self.browser_focused = false;
            self.focus_after_transition = false;
            self.ime = None;
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            if !self.send(HostCommand::Input(BrowserInput::Focus(false))) {
                return self.transport_failure();
            }
            return Task::none();
        }
        for command in queued {
            if !self.send(command) {
                return self.transport_failure();
            }
        }
        Task::none()
    }

    pub(super) fn native_input_ready(&self) -> bool {
        !self.keymap_probe.failed && self.keymap_probe.wanted.is_none()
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
        if !self.send(command) {
            return self.transport_failure();
        }
        Task::none()
    }

    fn keymap_failure(&mut self) -> Task<Msg> {
        self.keymap_probe.cancel();
        // Drop the captured input rather than replay it with an unknown
        // layout. Keep the existing helper/tabs alive and offer explicit retry.
        self.keymap_probe.failed = true;
        self.browser_focused = false;
        self.focus_after_transition = false;
        self.ime = None;
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
        if !self.send(HostCommand::Input(BrowserInput::Focus(false))) {
            return self.transport_failure();
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
