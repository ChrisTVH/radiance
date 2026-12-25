use super::*;
use radiance_desktop::browser_bridge::{SelectionKind, SelectionPressInput, SelectionTicket};
use radiance_platform::offscreen::{
    RawKey, SelectionKind as NativeKind, SelectionPressInput as NativePress,
    SelectionTicket as NativeTicket,
};

fn native_ticket(ticket: SelectionTicket) -> NativeTicket {
    NativeTicket {
        nonce: ticket.nonce,
        scope: ticket.scope,
        kind: match ticket.kind {
            SelectionKind::Standard => NativeKind::Standard,
            SelectionKind::Primary => NativeKind::Primary,
        },
    }
}
impl Host {
    pub(super) fn selection_press(
        &self,
        nonce: u64,
        scope: u64,
        kind: SelectionKind,
        input: SelectionPressInput,
    ) {
        if nonce <= self.selection_last.get() {
            return;
        }
        self.selection_last.set(nonce);
        self.revoke_selection(None);
        let input = match input {
            SelectionPressInput::RawKey {
                code,
                identity,
                sequence,
                masks,
            } => NativePress::RawKey(RawKey {
                code,
                pressed: true,
                identity,
                sequence,
                masks,
            }),
            SelectionPressInput::MiddleButton { supersedes } => {
                NativePress::MiddleButton { supersedes }
            }
        };
        // Scope is the private compositor's reported field generation.
        // Its compositor also checks the scope at arm/receive/reply/write.
        // Any active tab/view navigation, disappearance or modal revokes it.
        if scope != 0 && self.panel.selection_ready() {
            let ticket = SelectionTicket { nonce, scope, kind };
            self.selection_ticket.set(Some(ticket));
            self.compositor.input(Input::SelectionPress {
                ticket: native_ticket(ticket),
                input,
            });
        } else {
            // Fail closed for the selection but retain the original press.
            self.compositor.input(match input {
                NativePress::RawKey(raw) => Input::RawKey(raw),
                NativePress::MiddleButton { .. } => Input::Button {
                    button: 2,
                    pressed: true,
                },
            });
            self.sink.emit(HostEvent::SelectionFinished { nonce });
        }
    }
    pub(super) fn selection_reply(&self, ticket: SelectionTicket, text: Option<String>) {
        if self.selection_ticket.get() == Some(ticket) && self.panel.selection_ready() {
            self.compositor.input(Input::SelectionReply {
                ticket: native_ticket(ticket),
                text,
            });
        } else {
            self.revoke_selection(Some(ticket.nonce));
        }
    }
    pub(super) fn revoke_selection(&self, nonce: Option<u64>) {
        if let Some(ticket) = self.selection_ticket.get()
            && nonce.is_none_or(|n| n == ticket.nonce)
        {
            self.selection_ticket.set(None);
            self.compositor.input(Input::SelectionCancel {
                nonce: ticket.nonce,
            });
            self.sink.emit(HostEvent::SelectionFinished {
                nonce: ticket.nonce,
            });
        }
    }
}
