//! Native keyboard traversal authority for the current Iced page.
use super::*;
use crate::ui::focus::{PageExit, PageTravelStamp};
use iced::advanced::widget::Id;
use radiance_desktop::browser_bridge::{FocusDirection, FocusTravel};
use std::time::{Duration, Instant};

// The native peer already bounds its response to one second. Allow a small
// transport margin, but never leave a stale physical-key receipt armed.
const RECEIPT_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
struct Pending {
    stamp: PageTravelStamp,
    grant: FocusTravel,
    issued: Instant,
}

#[derive(Debug, PartialEq, Eq)]
enum Exit {
    Ignore,
    Move(PageTravelStamp),
    Recover,
}

#[derive(Default)]
pub(super) struct State {
    next: u64,
    scope: Option<PageTravelStamp>,
    pending: Option<Pending>,
    retired: Option<(u64, u64)>,
    completing: Option<(u64, PageExit)>,
}

impl State {
    /// New physical focus, window, host or viewport authority. Nothing from
    /// the previous lease can move or blur the new page.
    pub(super) fn clear(&mut self) {
        self.scope = None;
        self.pending = None;
        self.retired = None;
        if let Some((_, exit)) = self.completing.take() {
            exit.cancel();
        }
    }

    /// A later gesture retires direction authority, but a real native exit
    /// might already have revoked the seat. Traversal nonces within this
    /// lease are contiguous; retain their inclusive interval in constant
    /// space, solely for fail-closed recovery (never directional movement).
    pub(super) fn retire(&mut self) {
        if let Some(pending) = self.pending.take() {
            let nonce = pending.grant.nonce;
            self.retired = Some(match self.retired {
                Some((first, last)) if last.checked_add(1) == Some(nonce) => (first, nonce),
                // A new lease clears the interval and FocusEnter is never a
                // traversal grant. Do not accept a future unexpected gap.
                _ => (nonce, nonce),
            });
        }
        if let Some((_, exit)) = &self.completing {
            exit.cancel();
        }
    }

    pub(super) fn retain(&mut self, stamp: Option<PageTravelStamp>, focused: bool) {
        if !focused
            || stamp.is_none()
            || self
                .scope
                .zip(stamp)
                .is_some_and(|(old, new)| !old.same_lease(new))
        {
            self.clear();
        } else if self.scope.is_some() && self.scope != stamp {
            self.retire();
        }
        self.scope = stamp.filter(|_| focused);
    }

    pub(super) fn changes_focus_authority(input: &BrowserInput) -> bool {
        matches!(
            input,
            BrowserInput::Focus(_)
                | BrowserInput::InstallRawKeymap { .. }
                | BrowserInput::InstallKeymap { .. }
                | BrowserInput::RawKeyboardRevoked
        )
    }

    pub(super) fn intervening_input(input: &BrowserInput) -> bool {
        matches!(
            input,
            BrowserInput::Key { pressed: true, .. }
                | BrowserInput::RawKey { pressed: true, .. }
                | BrowserInput::Button { pressed: true, .. }
                | BrowserInput::InstallRawKeymap { .. }
                | BrowserInput::InstallKeymap { .. }
                | BrowserInput::RawKeyboardRevoked
                | BrowserInput::Focus(_)
        ) || matches!(
            input,
            BrowserInput::Ime { input: radiance_desktop::browser_bridge::ImeInput::Batch { preedit, commit, .. }, .. }
                if !preedit.is_empty() || commit.is_some()
        )
    }

    fn grant(&mut self, stamp: PageTravelStamp, direction: FocusDirection) -> Option<FocusTravel> {
        self.next = self.next.checked_add(1)?;
        if self.next == u64::MAX {
            return None;
        }
        Some(FocusTravel {
            nonce: self.next,
            tab: stamp.tab,
            frame: stamp.frame,
            direction,
        })
    }

    fn arm(&mut self, stamp: PageTravelStamp, direction: FocusDirection) -> Option<FocusTravel> {
        self.retain(Some(stamp), true);
        self.retire();
        let grant = self.grant(stamp, direction)?;
        self.pending = Some(Pending {
            stamp,
            grant,
            issued: Instant::now(),
        });
        Some(grant)
    }

    fn take_exit(&mut self, stamp: Option<PageTravelStamp>, received: FocusTravel) -> Exit {
        self.take_exit_at(stamp, received, Instant::now())
    }

    fn take_exit_at(
        &mut self,
        stamp: Option<PageTravelStamp>,
        received: FocusTravel,
        now: Instant,
    ) -> Exit {
        let Some(current) = stamp else {
            self.clear();
            return Exit::Ignore;
        };
        if self.scope.is_none_or(|scope| !scope.same_lease(current)) {
            self.clear();
            return Exit::Ignore;
        }
        let pending = if self.pending.is_some_and(|p| received == p.grant) {
            self.pending.take()
        } else if received.tab == current.tab
            && received.frame == current.frame
            && self
                .retired
                .is_some_and(|(first, last)| (first..=last).contains(&received.nonce))
        {
            // Never apply the old direction, even if the layout is identical.
            // An old nonce can only revoke this exact current page lease.
            self.clear();
            return Exit::Recover;
        } else {
            return Exit::Ignore;
        };
        let Some(pending) = pending else {
            return Exit::Ignore;
        };
        if pending.stamp == current
            && now
                .checked_duration_since(pending.issued)
                .is_some_and(|age| age < RECEIPT_WINDOW)
        {
            self.retired = None;
            Exit::Move(pending.stamp)
        } else {
            self.clear();
            Exit::Recover
        }
    }

    fn complete(&mut self, nonce: u64, exit: PageExit) {
        if let Some((_, previous)) = self.completing.replace((nonce, exit)) {
            previous.cancel();
        }
    }

    fn finish(&mut self, nonce: u64) -> bool {
        if self
            .completing
            .as_ref()
            .is_none_or(|(current, _)| *current != nonce)
        {
            return false;
        }
        let Some((_, exit)) = self.completing.take() else {
            return false;
        };
        !exit.applied()
    }
}

impl Desktop {
    pub(super) fn travel_stamp(&self) -> Option<PageTravelStamp> {
        if !self.travel_window_focused
            || !self.visible()
            || self.app.shutdown_requested
            || self.phase != Phase::Native
            || !self.chrome_ready()
            || !self.chrome.active_page()
            || self.chrome.pending.is_some()
            || self.chrome.page_pending.is_some()
            || self.chrome.replacement_pending.is_some()
            || self.replacement_navigation.is_some()
            || self.chrome.snapshot.last_action_serial != self.chrome.last_sent_action
            || self.chrome.state.menu_open()
            || self.resume_geometry.is_some()
            || self.transition.is_some()
            || !self.presentation.matches_viewport()
            || self.connection.is_none()
            || matches!(self.frame_generation, 0 | u64::MAX)
        {
            return None;
        }
        Some(PageTravelStamp {
            host: self.gen_id,
            surface: self.surface_epoch,
            frame: self.frame_generation,
            viewport: self.viewport_seq,
            tab: self.chrome.snapshot.active?,
            chrome_revision: self.chrome.snapshot.revision,
            window: self.app.presentation_window()?,
        })
    }

    pub(super) fn arm_focus_traversal(
        &mut self,
        input: &BrowserInput,
        direction: FocusDirection,
    ) -> Option<FocusTravel> {
        let actual_tab = match input {
            BrowserInput::RawKey {
                code: 15,
                pressed: true,
                identity,
                ..
            } => self.acknowledged_ime_authority() == Some(*identity),
            BrowserInput::Key {
                code: 15,
                pressed: true,
            } => self.keymap_probe.raw_token.is_none(),
            _ => false,
        };
        if !self.browser_focused || !self.native_input_ready() || !actual_tab {
            return None;
        }
        let stamp = self.travel_stamp()?;
        self.travel.arm(stamp, direction)
    }

    pub(super) fn focus_arrived(
        &mut self,
        stamp: PageTravelStamp,
        direction: FocusDirection,
    ) -> Task<Msg> {
        // The actual page widget has obtained Iced focus and reported the
        // existing physical focus grant first. Keep the entry behind the
        // keymap barrier. This command only requests native container focus;
        // the next actual user key performs document traversal.
        if !self.browser_focused || self.travel_stamp() != Some(stamp) {
            return Task::none();
        }
        self.travel.clear();
        let Some(grant) = self.travel.grant(stamp, direction) else {
            return Task::none();
        };
        self.ordered_input(HostCommand::FocusEnter(grant))
    }

    pub(super) fn focus_exited(&mut self, received: FocusTravel) -> Task<Msg> {
        let current = if self.browser_focused && self.native_input_ready() {
            self.travel_stamp()
        } else {
            None
        };
        let stamp = match self.travel.take_exit(current, received) {
            Exit::Ignore => return Task::none(),
            Exit::Recover => return self.revoke_page_input(),
            Exit::Move(stamp) => stamp,
        };
        // Iced revalidates a live, still-focused page witness when the widget
        // operation executes. A rejected or cancelled operation still leaves
        // the native seat revoked, so acknowledge completion and reset local
        // authority if no adjacent control was actually focused.
        let exit = PageExit::default();
        self.travel.complete(received.nonce, exit.clone());
        let task = ui::focus::leave_page(
            Id::new(super::surface::PAGE_FOCUS),
            stamp,
            received.direction == FocusDirection::Backward,
            exit,
        )
        .chain(Task::done(Msg::FocusTravelDone(received.nonce)));
        if self
            .accessibility
            .as_ref()
            .is_some_and(Accessibility::active)
        {
            task.chain(Task::done(Msg::Accessibility(
                accessibility::Update::Measure,
            )))
        } else {
            task
        }
    }

    pub(super) fn focus_travel_done(&mut self, nonce: u64) -> Task<Msg> {
        if self.travel.finish(nonce) && self.browser_focused {
            self.travel.clear();
            self.revoke_page_input()
        } else {
            Task::none()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_grants_reject_wrong_scope_and_replay() {
        let stamp = PageTravelStamp {
            host: 1,
            surface: 2,
            frame: 3,
            viewport: 4,
            tab: 5,
            chrome_revision: 6,
            window: window::Id::unique(),
        };
        let mut state = State::default();
        let first = state.arm(stamp, FocusDirection::Forward).unwrap();
        let second = state.arm(stamp, FocusDirection::Backward).unwrap();
        assert_ne!(first.nonce, second.nonce);
        assert_eq!(state.take_exit(Some(stamp), first), Exit::Recover);
        assert_eq!(state.take_exit(Some(stamp), first), Exit::Ignore);
        assert_eq!(state.take_exit(Some(stamp), second), Exit::Ignore);
        let second = state.arm(stamp, FocusDirection::Backward).unwrap();
        let resized = PageTravelStamp {
            viewport: 9,
            ..stamp
        };
        assert_eq!(state.take_exit(Some(resized), second), Exit::Ignore);
        assert_eq!(state.take_exit(Some(stamp), second), Exit::Ignore);
        let third = state.arm(stamp, FocusDirection::Forward).unwrap();
        assert_eq!(state.take_exit(Some(stamp), third), Exit::Move(stamp));
        assert_eq!(state.take_exit(Some(stamp), third), Exit::Ignore);
        let fourth = state.arm(stamp, FocusDirection::Forward).unwrap();
        state.retain(Some(stamp), false);
        assert_eq!(state.take_exit(Some(stamp), fourth), Exit::Ignore);
    }

    #[test]
    fn delayed_matching_receipt_expires_and_is_consumed_without_waiting() {
        let stamp = PageTravelStamp {
            host: 1,
            surface: 2,
            frame: 3,
            viewport: 4,
            tab: 5,
            chrome_revision: 6,
            window: window::Id::unique(),
        };
        let mut state = State::default();
        let grant = state.arm(stamp, FocusDirection::Forward).unwrap();
        let issued = state.pending.unwrap().issued;
        assert_eq!(
            state.take_exit_at(Some(stamp), grant, issued + RECEIPT_WINDOW),
            Exit::Recover
        );
        // Retrying the exact nonce even with an earlier timestamp cannot
        // recover the expired authority.
        assert_eq!(state.take_exit_at(Some(stamp), grant, issued), Exit::Ignore);
        let next = state.arm(stamp, FocusDirection::Backward).unwrap();
        let issued = state.pending.unwrap().issued;
        assert_eq!(
            state.take_exit_at(Some(stamp), next, issued + Duration::from_secs(1)),
            Exit::Move(stamp)
        );
    }

    #[test]
    fn retired_receipt_can_only_reset_current_lease_once() {
        let stamp = PageTravelStamp {
            host: 1,
            surface: 2,
            frame: 3,
            viewport: 4,
            tab: 5,
            chrome_revision: 6,
            window: window::Id::unique(),
        };
        let mut state = State::default();
        let grant = state.arm(stamp, FocusDirection::Forward).unwrap();
        state.retire();
        let current = PageTravelStamp {
            chrome_revision: 7,
            ..stamp
        };
        state.retain(Some(current), true);
        let _ = state.arm(current, FocusDirection::Backward).unwrap();
        assert_eq!(state.take_exit(Some(current), grant), Exit::Recover);
        assert_eq!(state.take_exit(Some(current), grant), Exit::Ignore);

        let grant = state.arm(current, FocusDirection::Forward).unwrap();
        state.retire();
        state.clear(); // actual new focus on the same page
        let next = state.arm(current, FocusDirection::Backward).unwrap();
        assert_eq!(state.take_exit(Some(current), grant), Exit::Ignore);
        assert_eq!(state.take_exit(Some(current), next), Exit::Move(current));

        let grant = state.arm(current, FocusDirection::Forward).unwrap();
        state.retire();
        let new_surface = PageTravelStamp {
            surface: 3,
            ..current
        };
        state.retain(Some(new_surface), true);
        assert_eq!(state.take_exit(Some(new_surface), grant), Exit::Ignore);
    }

    #[test]
    fn retired_interval_is_constant_space_and_failed_widget_exit_requires_recovery() {
        let stamp = PageTravelStamp {
            host: 1,
            surface: 2,
            frame: 3,
            viewport: 4,
            tab: 5,
            chrome_revision: 6,
            window: window::Id::unique(),
        };
        let mut state = State::default();
        // FocusEnter cannot be mistaken for an issued traversal nonce.
        let entry = state.grant(stamp, FocusDirection::Forward).unwrap();
        let first = state.arm(stamp, FocusDirection::Forward).unwrap();
        for _ in 0..256 {
            state.arm(stamp, FocusDirection::Backward).unwrap();
        }
        assert_eq!(state.retired, Some((first.nonce, first.nonce + 255)));
        assert_eq!(state.take_exit(Some(stamp), entry), Exit::Ignore);
        assert_eq!(
            state.take_exit(Some(stamp), FocusTravel { tab: 6, ..first }),
            Exit::Ignore
        );
        assert_eq!(
            state.take_exit(Some(stamp), FocusTravel { frame: 9, ..first }),
            Exit::Ignore
        );
        assert_eq!(state.take_exit(Some(stamp), first), Exit::Recover);
        assert_eq!(state.take_exit(Some(stamp), first), Exit::Ignore);

        let exit = PageExit::default();
        state.complete(50, exit.clone());
        assert!(!state.finish(49));
        assert!(state.finish(50)); // witness changed or operation was cancelled
        assert!(!state.finish(50));
        state.complete(51, PageExit::default());
        state.clear(); // new lease; no old completion can reset it
        assert!(!state.finish(51));
    }

    #[test]
    fn a_new_press_invalidates_previous_grant_but_tab_release_does_not() {
        assert!(State::intervening_input(&BrowserInput::Key {
            code: 15,
            pressed: true
        }));
        assert!(!State::intervening_input(&BrowserInput::Key {
            code: 15,
            pressed: false
        }));
        assert!(State::intervening_input(&BrowserInput::Button {
            button: 1,
            pressed: true
        }));
        assert!(State::intervening_input(&BrowserInput::Focus(false)));
        assert!(!State::intervening_input(&BrowserInput::Pointer(Some([
            1., 2.
        ]))));
    }
}
