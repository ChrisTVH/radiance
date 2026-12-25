//! One-shot, metadata-only external selection receipts. The original key or
//! button is dispatched once; the outer selection is requested only if a
//! focused private client actually opens the advertised text offer.
use super::*;
use smithay::{
    delegate_primary_selection,
    wayland::selection::primary_selection::{
        PrimarySelectionHandler, PrimarySelectionState, clear_primary_selection,
        set_primary_selection,
    },
};

#[derive(Clone, Copy, Debug)]
pub(in super::super) enum SelectionUserData {
    Legacy(u64),
    Lazy(SelectionTicket),
    #[cfg(feature = "clipboard-fixture")]
    Fixture(u64, SelectionKind),
}

#[derive(Default)]
pub(in super::super) struct LazySelection {
    surface: Option<WlSurface>,
    offer: Option<Offer>,
    // A private owner can outlive its surface focus. Never export it and
    // preserve it unless the parent proves a newer exterior advertisement.
    primary_revision: u64,
    local_primary: bool,
}
struct Offer {
    ticket: SelectionTicket,
    raw_identity: [u64; 3],
    deadline: Instant,
    consumed: bool,
    pending: Option<Outgoing>,
    outgoing: Option<Outgoing>,
}
impl Offer {
    fn field_live(&self, field: Option<u64>, now: Instant) -> bool {
        field == Some(self.ticket.scope) && now < self.deadline
    }
}
impl LazySelection {
    fn can_replace_primary(&self, supersedes: Option<u64>) -> bool {
        !self.local_primary
            || (self.primary_revision != u64::MAX && supersedes == Some(self.primary_revision))
    }
    pub(in super::super) fn deadline(&self) -> Option<Instant> {
        self.offer.as_ref().map(|o| o.deadline)
    }
    pub(in super::super) fn pollfds(&self) -> Vec<PollFd<'_>> {
        let Some(offer) = &self.offer else {
            return Vec::new();
        };
        offer
            .pending
            .iter()
            .map(|w| PollFd::new(&w.file, PollFlags::empty()))
            .chain(
                offer
                    .outgoing
                    .iter()
                    .map(|w| PollFd::new(&w.file, PollFlags::OUT)),
            )
            .collect()
    }
}
fn kind(target: SelectionTarget) -> SelectionKind {
    match target {
        SelectionTarget::Clipboard => SelectionKind::Standard,
        SelectionTarget::Primary => SelectionKind::Primary,
    }
}
impl State {
    pub(in super::super) fn lazy_focus(&mut self, surface: Option<&WlSurface>) {
        if self.lazy_selection.surface.as_ref() != surface {
            self.cancel_lazy(None, true);
            self.lazy_selection.surface = surface.cloned();
            // Focus is not a selection ownership transition.
        }
    }
    pub(in super::super) fn cancel_lazy(&mut self, nonce: Option<u64>, clear: bool) {
        if self
            .lazy_selection
            .offer
            .as_ref()
            .is_none_or(|offer| nonce.is_some_and(|n| n != offer.ticket.nonce))
        {
            return;
        }
        let offer = self.lazy_selection.offer.take().expect("matched offer");
        let ticket = offer.ticket;
        // Close private receipt before announcing its terminal state.
        drop(offer);
        if clear {
            match ticket.kind {
                SelectionKind::Standard => clear_data_device_selection(&self.handle, &self.seat),
                SelectionKind::Primary => clear_primary_selection(&self.handle, &self.seat),
            }
        }
        (self.callback)(Event::SelectionFinished {
            nonce: ticket.nonce,
        });
    }
    pub(in super::super) fn lazy_owner_changed(
        &mut self,
        target: SelectionTarget,
        has_source: bool,
    ) {
        if target == SelectionTarget::Primary {
            let lazy = &mut self.lazy_selection;
            lazy.local_primary = has_source;
            if has_source {
                // Saturation permanently disables supersession, never recycling
                // a revision for an outstanding checkpoint.
                lazy.primary_revision = lazy.primary_revision.saturating_add(1);
                if lazy.primary_revision != u64::MAX {
                    (self.callback)(Event::PrimaryOwner {
                        revision: lazy.primary_revision,
                    });
                }
            }
        }
        if self
            .lazy_selection
            .offer
            .as_ref()
            .is_some_and(|offer| offer.ticket.kind == kind(target))
        {
            // A client is replacing the server selection; do not clear that
            // new owner in response to its own ownership notification.
            self.cancel_lazy(None, false);
        }
    }
    pub(in super::super) fn arm_lazy(
        &mut self,
        ticket: SelectionTicket,
        pointer: bool,
        supersedes: Option<u64>,
    ) -> bool {
        if ticket.nonce == 0
            || ticket.scope == 0
            || !self.can_exchange_text()
            || self.selection_field() != Some(ticket.scope)
        {
            return false;
        }
        if ticket.kind == SelectionKind::Primary
            && !self.lazy_selection.can_replace_primary(supersedes)
        {
            return false;
        }
        let Some(raw) = self.raw_keyboard_state.as_ref() else {
            return false;
        };
        let raw_identity = raw.identity;
        let Some(surface) = self
            .lazy_selection
            .surface
            .as_ref()
            .filter(|s| Resource::is_alive(*s))
        else {
            return false;
        };
        let actual = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus());
        if actual.as_ref() != Some(surface) {
            return false;
        }
        if pointer
            && self
                .seat
                .get_pointer()
                .and_then(|p| p.current_focus())
                .as_ref()
                != Some(surface)
        {
            return false;
        }
        self.cancel_lazy(None, true);
        if ticket.kind == SelectionKind::Standard {
            self.clipboard.cancel();
            self.clipboard.offer = None;
        }
        if ticket.kind == SelectionKind::Primary {
            // Smithay server selection setters do not report new_selection.
            self.lazy_selection.local_primary = false;
        }
        self.lazy_selection.offer = Some(Offer {
            ticket,
            raw_identity,
            deadline: Instant::now() + TIMEOUT,
            consumed: false,
            pending: None,
            outgoing: None,
        });
        match ticket.kind {
            SelectionKind::Standard => set_data_device_selection(
                &self.handle,
                &self.seat,
                FORMATS.map(str::to_owned).to_vec(),
                SelectionUserData::Lazy(ticket),
            ),
            SelectionKind::Primary => set_primary_selection(
                &self.handle,
                &self.seat,
                FORMATS.map(str::to_owned).to_vec(),
                SelectionUserData::Lazy(ticket),
            ),
        }
        true
    }
    fn lazy_valid(&self, ticket: SelectionTicket) -> bool {
        let Some(offer) = self.lazy_selection.offer.as_ref() else {
            return false;
        };
        let actual = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus());
        self.can_exchange_text()
            && offer.ticket == ticket
            && offer.field_live(self.selection_field(), Instant::now())
            && self
                .lazy_selection
                .surface
                .as_ref()
                .is_some_and(Resource::is_alive)
            && actual == self.lazy_selection.surface
            && self
                .raw_keyboard_state
                .as_ref()
                .is_some_and(|raw| raw.identity == offer.raw_identity)
    }
    pub(in super::super) fn receive_lazy(
        &mut self,
        target: SelectionTarget,
        mime: &str,
        fd: OwnedFd,
        ticket: SelectionTicket,
    ) {
        if kind(target) != ticket.kind || !FORMATS.contains(&mime) || !self.lazy_valid(ticket) {
            return;
        }
        let Some(offer) = self.lazy_selection.offer.as_mut().filter(|o| !o.consumed) else {
            return;
        };
        let Some(mut pending) = Outgoing::new(fd, Arc::from(""), Instant::now()) else {
            return;
        };
        pending.expires = offer.deadline;
        offer.pending = Some(pending);
        offer.consumed = true;
        (self.callback)(Event::SelectionDemand(ticket));
    }
    pub(in super::super) fn reply_lazy(&mut self, ticket: SelectionTicket, text: Option<String>) {
        if !self.lazy_valid(ticket) {
            return;
        }
        let Some(offer) = self.lazy_selection.offer.as_mut() else {
            return;
        };
        let Some(mut write) = offer.pending.take() else {
            return;
        };
        if let Some(text) = text.filter(|s| s.len() <= TEXT_LIMIT && !s.contains('\0')) {
            write.bytes = Arc::from(text);
            offer.outgoing = Some(write);
        } else {
            self.cancel_lazy(Some(ticket.nonce), true);
        }
    }
    pub(in super::super) fn drive_lazy_selection(&mut self) {
        let Some(ticket) = self.lazy_selection.offer.as_ref().map(|o| o.ticket) else {
            return;
        };
        if !self.lazy_valid(ticket) {
            self.cancel_lazy(Some(ticket.nonce), true);
            return;
        }
        let Some(offer) = self.lazy_selection.offer.as_mut() else {
            return;
        };
        if let Some(pending) = &offer.pending {
            let mut fd = [PollFd::new(&pending.file, PollFlags::empty())];
            let closed = rustix::event::poll(
                &mut fd,
                Some(&rustix::event::Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                }),
            )
            .is_ok_and(|ready| ready > 0)
                && fd[0].revents().intersects(PollFlags::HUP | PollFlags::ERR);
            if closed {
                self.cancel_lazy(Some(ticket.nonce), true);
                return;
            }
        }
        if let Some(write) = &mut offer.outgoing
            && !write.pending(Instant::now())
        {
            self.cancel_lazy(Some(ticket.nonce), true);
        }
    }
}
impl PrimarySelectionHandler for State {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection
    }
}
delegate_primary_selection!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_current_private_primary_owner_can_be_superseded() {
        let mut lazy = LazySelection {
            local_primary: true,
            primary_revision: 7,
            ..Default::default()
        };
        assert!(!lazy.can_replace_primary(None));
        assert!(!lazy.can_replace_primary(Some(6)));
        assert!(lazy.can_replace_primary(Some(7)));
        lazy.primary_revision = 8;
        assert!(!lazy.can_replace_primary(Some(7)));
        lazy.primary_revision = u64::MAX;
        assert!(!lazy.can_replace_primary(Some(u64::MAX)));
        lazy.local_primary = false;
        assert!(lazy.can_replace_primary(None));
    }

    #[test]
    fn outstanding_receipt_cannot_survive_new_field_secure_or_timeout() {
        let now = Instant::now();
        let ticket = SelectionTicket {
            nonce: 1,
            scope: 42,
            kind: SelectionKind::Primary,
        };
        let offer = Offer {
            ticket,
            raw_identity: [1, 2, 3],
            deadline: now + TIMEOUT,
            consumed: true,
            pending: None,
            outgoing: None,
        };
        assert!(offer.field_live(Some(42), now));
        assert!(!offer.field_live(Some(43), now)); // Same WlSurface, new field.
        assert!(!offer.field_live(None, now)); // Disabled, secure or unknown.
        assert!(!offer.field_live(Some(42), offer.deadline));
    }
}
