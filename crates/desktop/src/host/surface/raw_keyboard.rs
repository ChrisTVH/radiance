//! Focused Wayland state and causal key metadata. Never pair adjacent events.
use super::*;
use iced_runtime::core::keyboard::WaylandKeyboardSnapshot as Snapshot;
use std::sync::atomic::{AtomicU64, Ordering};

fn emit(shell: &mut Shell<'_, SurfaceEvent>, input: BrowserInput) {
    shell.publish(SurfaceEvent::Input(input));
}

fn identity(s: &Snapshot) -> [u64; 3] {
    [s.seat, s.focus, s.map_epoch]
}

// The wire order is independent of the backend's sparse sequence (Iced may
// consume keys). Even a new widget tree must not reuse an old grant sequence.
fn wire_sequence() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut current = NEXT.load(Ordering::Relaxed);
    loop {
        let Some(next) = current.checked_add(1) else {
            return 0;
        };
        match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(value) => return value,
            Err(value) => current = value,
        }
    }
}

impl State {
    pub(super) fn scoped_ime_authority(&self) -> Option<[u64; 3]> {
        if !self.focused || !self.reported_focus || !self.raw_keyboard {
            return None;
        }
        let id = identity(self.raw_snapshot.as_ref()?);
        (self.raw_installed == Some(id) && !id.contains(&0)).then_some(id)
    }

    pub(super) fn raw_revoke(&mut self, shell: &mut Shell<'_, SurfaceEvent>) {
        self.raw_snapshot = None;
        self.raw_installed = None;
        self.keys.clear();
        self.buttons.clear();
        self.alt_graph_keys.clear();
        self.finger = None;
        self.ime.select(None, shell);
        self.arrival.0 = None;
        if self.focused || self.reported_focus {
            self.focused = false;
            self.reported_focus = false;
            emit(shell, BrowserInput::RawKeyboardRevoked);
            shell.request_redraw();
        }
    }

    pub(super) fn raw_install(&mut self, shell: &mut Shell<'_, SurfaceEvent>) -> bool {
        let Some(snapshot) = self.raw_snapshot.as_ref() else {
            self.raw_revoke(shell);
            return false;
        };
        let id = identity(snapshot);
        let sequence = wire_sequence();
        if id.contains(&0) || sequence == 0 {
            self.raw_revoke(shell);
            return false;
        }
        // Controller replaces token 0 with a unique pending installation token.
        emit(
            shell,
            BrowserInput::InstallRawKeymap {
                token: 0,
                identity: id,
                sequence,
                map: snapshot.map.to_string(),
                masks: snapshot.masks,
                repeat: snapshot.repeat,
            },
        );
        self.raw_installed = Some(id);
        // A map replacement deliberately cancels old holds rather than
        // replaying them on a new map (including its GTK repeat source).
        self.keys.clear();
        self.alt_graph_keys.clear();
        true
    }

    /// Process actual state events independently of key dispatch. Key metadata
    /// can also repair an omitted state update before sending that same key.
    pub(super) fn raw_observe(
        &mut self,
        incoming: Option<&Snapshot>,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) {
        let first = !self.raw_keyboard;
        self.raw_keyboard = true;
        let Some(snapshot) = incoming else {
            self.raw_revoke(shell);
            return;
        };
        if self
            .raw_snapshot
            .as_ref()
            .is_some_and(|old| snapshot.sequence <= old.sequence)
        {
            self.raw_revoke(shell);
            return;
        }
        let previous = self.raw_snapshot.replace(snapshot.clone());
        if !self.focused || !self.reported_focus {
            return;
        }
        if first
            || self
                .raw_installed
                .is_none_or(|id| id[..2] != identity(snapshot)[..2])
        {
            // Never cross outer keyboard focus or seat incarnations within
            // one active pane grant. A new gesture is required.
            self.raw_revoke(shell);
            return;
        }
        if self.raw_installed != Some(identity(snapshot)) {
            self.raw_install(shell);
        } else if previous
            .as_ref()
            .is_none_or(|s| s.masks != snapshot.masks || s.repeat != snapshot.repeat)
        {
            emit(
                shell,
                BrowserInput::RawKeyboardState {
                    identity: identity(snapshot),
                    sequence: wire_sequence(),
                    masks: snapshot.masks,
                    repeat: snapshot.repeat,
                },
            );
        }
    }

    pub(super) fn cache_raw_while_hidden(&mut self, event: &Event) {
        match event {
            Event::Window(window::Event::Unfocused) => self.raw_snapshot = None,
            Event::Keyboard(keyboard::Event::WaylandKeyboardState(snapshot))
            | Event::Keyboard(
                keyboard::Event::KeyPressed {
                    wayland_keyboard: Some(snapshot),
                    repeat: false,
                    ..
                }
                | keyboard::Event::KeyReleased {
                    wayland_keyboard: Some(snapshot),
                    ..
                },
            ) => {
                self.raw_keyboard = true;
                self.raw_snapshot = snapshot.clone();
            }
            _ => {}
        }
    }

    /// Observe before shortcut/IME routing, without forwarding consumed keys.
    pub(super) fn raw_observe_event(&mut self, event: &Event, shell: &mut Shell<'_, SurfaceEvent>) {
        match event {
            Event::Keyboard(keyboard::Event::WaylandKeyboardState(snapshot)) => {
                self.raw_observe(snapshot.as_ref(), shell)
            }
            Event::Keyboard(
                keyboard::Event::KeyPressed {
                    wayland_keyboard: Some(snapshot),
                    repeat: false,
                    ..
                }
                | keyboard::Event::KeyReleased {
                    wayland_keyboard: Some(snapshot),
                    ..
                },
            ) => self.raw_observe(snapshot.as_ref(), shell),
            _ => {}
        }
    }

    pub(super) fn raw_key(
        &mut self,
        code: u32,
        pressed: bool,
        snapshot: &Option<Option<Snapshot>>,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        self.raw_key_with_selection(code, pressed, snapshot, None, None, shell)
    }

    pub(super) fn raw_key_with_selection(
        &mut self,
        code: u32,
        pressed: bool,
        snapshot: &Option<Option<Snapshot>>,
        candidate: Option<SelectionCandidate>,
        travel: Option<FocusDirection>,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        if !self.raw_keyboard {
            return false;
        }
        let Some(Some(snapshot)) = snapshot else {
            self.raw_revoke(shell);
            return true;
        };
        if self.raw_installed != Some(identity(snapshot))
            || self
                .raw_snapshot
                .as_ref()
                .is_none_or(|s| s.sequence != snapshot.sequence)
        {
            self.raw_revoke(shell);
            return true;
        }
        let owned = self.keys.contains(&code);
        if owned == pressed {
            return true;
        }
        if pressed {
            self.keys.push(code);
        } else {
            self.keys.retain(|k| *k != code);
        }
        let input = BrowserInput::RawKey {
            code,
            pressed,
            identity: identity(snapshot),
            sequence: wire_sequence(),
            masks: snapshot.masks,
        };
        if let Some(candidate) = candidate.filter(|_| pressed) {
            shell.publish(SurfaceEvent::SelectionInput { input, candidate });
        } else if let Some(direction) = travel.filter(|_| pressed) {
            shell.publish(SurfaceEvent::TraversalInput { input, direction });
        } else {
            emit(shell, input);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(sequence: u64, map_epoch: u64, masks: [u32; 4]) -> Snapshot {
        Snapshot {
            seat: 1,
            focus: 2,
            map_epoch,
            sequence,
            map: "fake-map".into(),
            masks,
            repeat: [25, 200],
        }
    }
    #[test]
    fn state_updates_without_key_and_map_replacement_cancels_owned_holds() {
        let mut state = State::default();
        let mut events = Vec::new();
        let mut shell = Shell::new(&mut events);
        let s = snapshot(1, 3, [0; 4]);
        state.raw_observe(Some(&s), &mut shell);
        state.focused = true;
        state.sync_focus(&mut shell);
        let s = snapshot(2, 3, [0, 0, 2, 1]);
        state.raw_observe(Some(&s), &mut shell);
        assert!(state.raw_key(39, true, &Some(Some(s)), &mut shell));
        let s = snapshot(3, 4, [0; 4]);
        state.raw_observe(Some(&s), &mut shell);
        assert!(state.keys.is_empty());
        assert!(state.raw_key(39, false, &Some(Some(s)), &mut shell));
        assert!(matches!(
            events.as_slice(),
            [
                SurfaceEvent::Input(BrowserInput::InstallRawKeymap { .. }),
                SurfaceEvent::Input(BrowserInput::Focus(true)),
                SurfaceEvent::Input(BrowserInput::RawKeyboardState {
                    masks: [0, 0, 2, 1],
                    ..
                }),
                SurfaceEvent::Input(BrowserInput::RawKey { pressed: true, .. }),
                SurfaceEvent::Input(BrowserInput::InstallRawKeymap { .. }),
            ]
        ));
    }
    #[test]
    fn inherited_release_and_missing_snapshot_cannot_reach_private_seat() {
        let mut state = State::default();
        let mut events = vec![];
        let mut shell = Shell::new(&mut events);
        let s = snapshot(1, 3, [1, 0, 0, 0]);
        state.raw_observe(Some(&s), &mut shell);
        state.focused = true;
        state.sync_focus(&mut shell);
        let s = snapshot(2, 3, [1, 0, 0, 0]);
        state.raw_observe(Some(&s), &mut shell);
        assert!(state.raw_key(42, false, &Some(Some(s)), &mut shell));
        assert!(state.raw_key(39, true, &Some(None), &mut shell));
        assert!(matches!(
            events.as_slice(),
            [
                SurfaceEvent::Input(BrowserInput::InstallRawKeymap { .. }),
                SurfaceEvent::Input(BrowserInput::Focus(true)),
                SurfaceEvent::Input(BrowserInput::RawKeyboardRevoked),
            ]
        ));
        assert!(!state.focused);
    }
}
