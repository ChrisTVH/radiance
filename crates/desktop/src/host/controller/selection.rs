//! Parent authorization for lazy selection reads. A native demand must match
//! the one physical input already delivered in the current surface grant.
use super::*;
use iced_runtime::core::clipboard::{Kind, PhysicalPress, PressKind, SelectionOffer};
use iced_runtime::{clipboard as native_clipboard, task::Handle};
use radiance_desktop::browser_bridge::{
    SELECTION_TEXT_LIMIT, SelectionKind, SelectionPressInput, SelectionTicket,
};
use std::time::{Duration, Instant};
const TIMEOUT: Duration = Duration::from_secs(3);

struct Grant {
    nonce: u64,
    kind: SelectionKind,
    offer: SelectionOffer,
    press: PhysicalPress,
    window: window::Id,
    generation: u64,
    epoch: u64,
    keyboard_token: Option<u64>,
    field_scope: u64,
    deadline: Instant,
    timer: Handle,
    ticket: Option<SelectionTicket>,
    read: Option<Handle>,
}
#[derive(Default)]
pub(super) struct SelectionBridge {
    next: u64,
    active_window: Option<window::Id>,
    // A grant from a previous host/window must never identify a new owner.
    primary_owner: Option<(u64, u64)>,
    primary_checkpoint: Option<(u64, window::Id)>,
    grant: Option<Grant>,
}
impl SelectionBridge {
    fn checkpoint_owner(
        &self,
        host: u64,
        window: Option<window::Id>,
        label: Option<u64>,
    ) -> Option<u64> {
        let (stored_host, owner) = self.primary_owner?;
        let (active_label, target) = self.primary_checkpoint?;
        (stored_host == host
            && window == Some(target)
            && self.active_window == window
            && label == Some(active_label))
        .then_some(owner)
    }
    fn stop(&mut self) -> Option<Grant> {
        let grant = self.grant.take()?;
        grant.timer.abort();
        if let Some(read) = &grant.read {
            read.abort();
        }
        Some(grant)
    }
}
impl Desktop {
    pub(super) fn primary_owner_changed(&mut self, revision: u64) -> Task<Msg> {
        self.selection_bridge.primary_owner = Some((self.gen_id, revision));
        self.new_primary_checkpoint(false)
    }
    fn new_primary_checkpoint(&mut self, retained: bool) -> Task<Msg> {
        self.selection_bridge.primary_checkpoint = None;
        let Some((host, _)) = self.selection_bridge.primary_owner else {
            return Task::none();
        };
        if host != self.gen_id {
            return Task::none();
        }
        let Some(window) = self.selection_bridge.active_window else {
            return Task::none();
        };
        let Some(checkpoint) = self.selection_bridge.next.checked_add(1) else {
            return Task::none();
        };
        self.selection_bridge.next = checkpoint;
        self.selection_bridge.primary_checkpoint = Some((checkpoint, window));
        native_clipboard::mark_primary_owner(window, checkpoint, retained)
    }
    fn selection_live(&self) -> bool {
        self.phase == Phase::Native
            && self.visible()
            && self.chrome.active_page()
            && !self.chrome.state.menu_open()
            && self.browser_focused
            && self.native_input_ready()
            && self.keymap_probe.raw_token.is_some()
            && self.resume_geometry.is_none()
            && self.transition.is_none()
            && self.presentation.matches_viewport()
            && !self.app.shutdown_requested
    }
    fn grant_live(&self, grant: &Grant) -> bool {
        self.selection_live()
            && self.gen_id == grant.generation
            && self.surface_epoch == grant.epoch
            && self.keymap_probe.raw_token == grant.keyboard_token
            && self.app.presentation_window() == Some(grant.window)
            && self.ime.as_ref().and_then(|ime| ime.selection_scope()) == Some(grant.field_scope)
            && Instant::now() < grant.deadline
    }
    pub(super) fn sync_selection_bridge(&mut self) -> Task<Msg> {
        let active = if matches!(self.phase, Phase::Booting | Phase::Native)
            && self.app.browser_enabled()
            && self.app.browser_panel != BrowserPanelMode::Hidden
            && !self.app.shutdown_requested
        {
            self.app.presentation_window()
        } else {
            None
        };
        let mut tasks = Vec::new();
        if self
            .selection_bridge
            .primary_owner
            .is_some_and(|(host, _)| host != self.gen_id)
        {
            self.selection_bridge.primary_owner = None;
            self.selection_bridge.primary_checkpoint = None;
        }
        if active != self.selection_bridge.active_window {
            if let Some(old) = self.selection_bridge.active_window {
                tasks.push(native_clipboard::bounded_active(old, false));
            }
            self.selection_bridge.active_window = active;
            let fence = self.new_primary_checkpoint(true);
            if let Some(window) = active {
                tasks.push(native_clipboard::bounded_active(window, true).chain(fence));
            }
        }
        if self
            .selection_bridge
            .grant
            .as_ref()
            .is_some_and(|grant| !self.grant_live(grant))
        {
            tasks.push(self.cancel_selection(true));
        }
        Task::batch(tasks)
    }
    pub(super) fn cancel_selection(&mut self, revoke_guest: bool) -> Task<Msg> {
        let Some(grant) = self.selection_bridge.stop() else {
            return Task::none();
        };
        // Abort closes the Iced oneshot receiver; the runtime drops the broker
        // read future, which cancels the actual pipe and timer.
        if grant.generation == self.gen_id && self.connection.is_some() {
            let _ = self.send(HostCommand::Input(BrowserInput::SelectionCancel {
                nonce: grant.nonce,
            }));
        }
        if revoke_guest {
            native_clipboard::revoke_bounded(grant.window)
        } else {
            Task::none()
        }
    }
    pub(super) fn selection_input(
        &mut self,
        input: BrowserInput,
        candidate: surface::SelectionCandidate,
    ) -> Task<Msg> {
        let kind = match candidate.offer.kind {
            Kind::Standard => SelectionKind::Standard,
            Kind::Primary => SelectionKind::Primary,
        };
        let press = match (&input, candidate.press.kind, kind) {
            (
                BrowserInput::RawKey {
                    code,
                    pressed: true,
                    identity,
                    sequence,
                    masks,
                },
                PressKind::Key(raw),
                SelectionKind::Standard,
            ) if *code == raw && *identity == candidate.press.identity => {
                SelectionPressInput::RawKey {
                    code: *code,
                    identity: *identity,
                    sequence: *sequence,
                    masks: *masks,
                }
            }
            (
                BrowserInput::Button {
                    button: 2,
                    pressed: true,
                },
                PressKind::Pointer(0x112),
                SelectionKind::Primary,
            ) => SelectionPressInput::MiddleButton {
                // A late acknowledgement cannot replace a newer private owner.
                // The private compositor checks this exact revision again at arm.
                supersedes: self.selection_bridge.checkpoint_owner(
                    self.gen_id,
                    self.app.presentation_window(),
                    candidate.primary_after_checkpoint,
                ),
            },
            _ => return self.surface(SurfaceEvent::Input(input)),
        };
        if !self.selection_live() {
            return self.surface(SurfaceEvent::Input(input));
        }
        // An unknown or secure field cannot authorize an asynchronous receipt.
        // In particular a first middle-click may focus a new field; forward
        // the original input normally rather than replaying it after focus.
        let Some(field_scope) = self.ime.as_ref().and_then(|ime| ime.selection_scope()) else {
            return self.surface(SurfaceEvent::Input(input));
        };
        let Some(window) = self.app.presentation_window() else {
            return self.surface(SurfaceEvent::Input(input));
        };
        let Some(nonce) = self.selection_bridge.next.checked_add(1) else {
            return self.surface(SurfaceEvent::Input(input));
        };
        self.selection_bridge.next = nonce;
        let cancelled = self.cancel_selection(false);
        let deadline = Instant::now() + TIMEOUT;
        let (timer, handle) = Task::perform(
            async move {
                tokio::time::sleep(TIMEOUT).await;
                nonce
            },
            Msg::SelectionDeadline,
        )
        .abortable();
        self.selection_bridge.grant = Some(Grant {
            nonce,
            kind,
            offer: candidate.offer,
            press: candidate.press,
            window,
            generation: self.gen_id,
            epoch: self.surface_epoch,
            keyboard_token: self.keymap_probe.raw_token,
            field_scope,
            deadline,
            timer: handle.abort_on_drop(),
            ticket: None,
            read: None,
        });
        // Bypass neither keymap nor geometry barriers: grant only when they
        // are already satisfied. Otherwise the original standalone input
        // followed the existing ordered path above.
        if !self.send(HostCommand::Input(BrowserInput::SelectionPress {
            nonce,
            scope: field_scope,
            kind,
            input: press,
        })) {
            return Task::batch([cancelled, self.transport_failure()]);
        }
        Task::batch([cancelled, timer])
    }
    pub(super) fn selection_demand(&mut self, ticket: SelectionTicket) -> Task<Msg> {
        let valid = self.selection_bridge.grant.as_ref().is_some_and(|grant| {
            self.grant_live(grant)
                && grant.nonce == ticket.nonce
                && grant.kind == ticket.kind
                && grant.field_scope == ticket.scope
                && grant.ticket.is_none()
                && ticket.valid()
        });
        if !valid {
            if !self.send(HostCommand::Input(BrowserInput::SelectionReply {
                ticket,
                text: None,
            })) {
                return self.transport_failure();
            }
            return Task::none();
        }
        let grant = self
            .selection_bridge
            .grant
            .as_mut()
            .expect("validated grant");
        grant.ticket = Some(ticket);
        let (task, handle) = native_clipboard::read_bounded(grant.window, grant.offer, grant.press)
            .map(move |text| Msg::SelectionReady(ticket, text))
            .abortable();
        grant.read = Some(handle.abort_on_drop());
        task
    }
    pub(super) fn selection_ready(
        &mut self,
        ticket: SelectionTicket,
        text: Option<String>,
    ) -> Task<Msg> {
        let valid = self
            .selection_bridge
            .grant
            .as_ref()
            .is_some_and(|grant| self.grant_live(grant) && grant.ticket == Some(ticket));
        if !valid {
            return Task::none();
        }
        self.selection_bridge.stop();
        let text = text.filter(|s| s.len() <= SELECTION_TEXT_LIMIT && !s.contains('\0'));
        if !self.send(HostCommand::Input(BrowserInput::SelectionReply {
            ticket,
            text,
        })) {
            return self.transport_failure();
        }
        Task::none()
    }
    pub(super) fn selection_deadline(&mut self, nonce: u64) -> Task<Msg> {
        if self
            .selection_bridge
            .grant
            .as_ref()
            .is_some_and(|grant| grant.nonce == nonce)
        {
            self.cancel_selection(false)
        } else {
            Task::none()
        }
    }
    pub(super) fn selection_finished(&mut self, nonce: u64) {
        if self
            .selection_bridge
            .grant
            .as_ref()
            .is_some_and(|grant| grant.nonce == nonce)
        {
            self.selection_bridge.stop();
        }
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;
    #[test]
    fn owner_checkpoint_is_specific_to_host_window_and_latest_label() {
        let window = window::Id::unique();
        let other = window::Id::unique();
        let mut bridge = SelectionBridge {
            active_window: Some(window),
            primary_owner: Some((4, 7)),
            primary_checkpoint: Some((12, window)),
            ..Default::default()
        };
        assert_eq!(bridge.checkpoint_owner(4, Some(window), Some(12)), Some(7));
        assert_eq!(bridge.checkpoint_owner(5, Some(window), Some(12)), None);
        assert_eq!(bridge.checkpoint_owner(4, Some(other), Some(12)), None);
        assert_eq!(bridge.checkpoint_owner(4, Some(window), Some(11)), None);
        bridge.active_window = None;
        assert_eq!(bridge.checkpoint_owner(4, Some(window), Some(12)), None);
    }
}
