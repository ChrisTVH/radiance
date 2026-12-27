//! Ordered GTK events with bounded memory and a single socket writer.
use iced::futures::channel::oneshot;
use radiance_desktop::browser_bridge::HostEvent;
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
};

const CAPACITY: usize = 256;
const BYTE_BUDGET: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct EventSink(Arc<(Mutex<State>, Condvar)>);
struct State {
    events: VecDeque<HostEvent>,
    bytes: usize,
    frames: VecDeque<HostEvent>,
    #[cfg(test)]
    frame_audit: VecDeque<([u32; 2], bool)>,
    closed: bool,
    retiring: bool,
    retired: bool,
    drained: bool,
    finished_selection: u64,
    failure: Option<oneshot::Sender<()>>,
}
fn cost(event: &HostEvent) -> usize {
    match event {
        HostEvent::BrowserClipboard(s) | HostEvent::BrowserCursor(s) | HostEvent::Failed(s) => {
            s.len()
        }
        HostEvent::ChromeState(snapshot) => snapshot.byte_cost(),
        HostEvent::ChromeNotice(notice) => notice.as_ref().map_or(0, String::len),
        HostEvent::SourceReply(reply) => reply.document.as_ref().map_or(0, |doc| doc.token.len()),
        HostEvent::DownloadOffer(offer) => offer.byte_cost(),
        HostEvent::NativeDownloadOffer(offer) => offer.suggested.len() + offer.host.len(),
        HostEvent::DirectDownloadIntent(intent) => intent.byte_cost(),
        _ => 0,
    }
}

impl EventSink {
    pub(super) fn new() -> (Self, oneshot::Receiver<()>) {
        let (failure, rx) = oneshot::channel();
        (
            Self(Arc::new((
                Mutex::new(State {
                    events: VecDeque::new(),
                    bytes: 0,
                    frames: VecDeque::new(),
                    #[cfg(test)]
                    frame_audit: VecDeque::new(),
                    closed: false,
                    retiring: false,
                    retired: false,
                    drained: false,
                    finished_selection: 0,
                    failure: Some(failure),
                }),
                Condvar::new(),
            ))),
            rx,
        )
    }

    pub(super) fn emit(&self, event: HostEvent) {
        let (lock, ready) = &*self.0;
        let mut state = lock.lock().expect("browser event queue");
        if state.closed {
            return;
        }
        // A view revocation may reach the outbox just before its compositor
        // terminal notification. Never revive/re-read a cancelled demand.
        match &event {
            // Only the newest private owner can ever be superseded; retained
            // notifications carry metadata only and never selection bytes.
            // A source invalidation subsumes previous revisions and replies
            // that have not yet been written. This avoids promoting a stale
            // anchor under load and bounds resize-driven queue work.
            HostEvent::SourceInvalidated(revision) => {
                state.events.retain(|entry| {
                    !matches!(
                        entry,
                        HostEvent::SourceInvalidated(old) if old <= revision
                    ) && !matches!(
                        entry,
                        HostEvent::SourceReply(reply) if reply.revision < *revision
                    )
                });
                state.bytes = state.events.iter().map(cost).sum();
            }
            HostEvent::PrimaryOwner { .. } => state
                .events
                .retain(|e| !matches!(e, HostEvent::PrimaryOwner { .. })),
            HostEvent::SelectionFinished { nonce } if *nonce <= state.finished_selection => return,
            HostEvent::SelectionFinished { nonce } => {
                state.finished_selection = *nonce;
                state.events.retain(|event| !matches!(event, HostEvent::SelectionDemand(ticket) if ticket.nonce <= *nonce));
                // SelectionDemand has zero payload cost.
            }
            HostEvent::SelectionDemand(ticket) if ticket.nonce <= state.finished_selection => {
                return;
            }
            _ => {}
        }
        // The two lifecycle acknowledgements have dedicated capacity, even
        // when input backpressure has invalidated the presentation session.
        match event {
            HostEvent::Retired if !state.retired => {
                state.retiring = true;
                state.frames.clear();
                // Old visual/clipboard updates no longer apply. Preserve the
                // transaction and the cause of retirement before acknowledging.
                state.events.retain(|event| {
                    matches!(
                        event,
                        HostEvent::DownloadOffer(..)
                            | HostEvent::NativeDownloadOffer(..)
                            | HostEvent::NativeDownloadProgress { .. }
                            | HostEvent::NativeDownloadFinished { .. }
                            | HostEvent::LastTabClosed
                            | HostEvent::Quit
                            | HostEvent::Close
                            | HostEvent::Failed(_)
                            | HostEvent::RendererFailed
                            | HostEvent::InventoryUnavailable
                            | HostEvent::WebProcessTerminated { .. }
                    )
                });
                state.bytes = state.events.iter().map(cost).sum();
                state.retired = true;
                state.events.push_back(event);
                ready.notify_one();
                return;
            }
            HostEvent::Drained if state.retired && !state.drained => {
                state.drained = true;
                state.events.push_back(event);
                ready.notify_one();
                return;
            }
            HostEvent::Retired | HostEvent::Drained => return,
            // A pending WebKit request may finish capture after its last tab closed.
            // Keep the offer available until Drained or the owner disconnects.
            HostEvent::DownloadOffer(..)
            | HostEvent::NativeDownloadProgress { .. }
            | HostEvent::NativeDownloadFinished { .. }
            | HostEvent::NativeDownloadOffer(..)
                if state.retired && !state.drained && state.failure.is_some() =>
            {
                if state.events.len() < CAPACITY
                    && state.bytes.saturating_add(cost(&event)) <= BYTE_BUDGET
                {
                    state.bytes += cost(&event);
                    state.events.push_back(event);
                    ready.notify_one();
                }
                return;
            }
            _ if state.retiring => return,
            HostEvent::BrowserFrame(_) | HostEvent::BrowserDmabufFrame(_) => {
                let generation = match &event {
                    HostEvent::BrowserFrame(frame) => frame.generation,
                    HostEvent::BrowserDmabufFrame(frame) => {
                        if !frame.meta.valid() || frame.fds.is_none() {
                            state.frames.clear();
                            state.retiring = true;
                            if let Some(failure) = state.failure.take() {
                                let _ = failure.send(());
                            }
                            ready.notify_all();
                            return;
                        }
                        frame.meta.generation
                    }
                    _ => unreachable!(),
                };
                #[cfg(test)]
                if let HostEvent::BrowserFrame(frame) = &event {
                    let w = frame.width as usize;
                    let h = frame.height as usize;
                    let opaque = w > 8
                        && h > 8
                        && [(w / 2, 3), (w / 2, h - 4), (3, h / 2), (w - 4, h / 2)]
                            .into_iter()
                            .all(|(x, y)| frame.rgba.get((y * w + x) * 4 + 3) == Some(&255));
                    if state.frame_audit.len() == 512 {
                        state.frame_audit.pop_front();
                    }
                    state
                        .frame_audit
                        .push_back(([frame.width, frame.height], opaque));
                }
                if generation == 0 {
                    // Direct fixtures without presentation credits retain latest only.
                    state.frames.clear();
                } else {
                    // The compositor is limited to two outstanding credited frames.
                    // Never drop one here: only the receiving owner returns credit.
                    state.frames.retain(
                        |event| !matches!(event, HostEvent::BrowserFrame(f) if f.generation == 0),
                    );
                    if state.frames.len() >= 2 {
                        // A credit invariant violation must not create an unbounded
                        // queue or consume a credit silently.
                        state.frames.clear();
                        state.retiring = true;
                        if let Some(failure) = state.failure.take() {
                            let _ = failure.send(());
                        }
                        ready.notify_all();
                        return;
                    }
                }
                state.frames.push_back(event);
                ready.notify_one();
                return;
            }
            _ => {}
        }
        // Replace adjacent caret samples only. Never discard an IME disable
        // or a secure-field transition, including changes between two inputs.
        if let HostEvent::NativeDownloadProgress { ticket, .. } = &event {
            state.events.retain(|entry| !matches!(entry, HostEvent::NativeDownloadProgress { ticket: old, .. } if old == ticket));
        }
        let replace = match (state.events.back(), &event) {
            (Some(HostEvent::ChromeState(_)), HostEvent::ChromeState(_))
            | (Some(HostEvent::ChromeNotice(_)), HostEvent::ChromeNotice(_))
            | (Some(HostEvent::BrowserCursor(_)), HostEvent::BrowserCursor(_)) => true,
            (Some(HostEvent::BrowserIme(Some(old))), HostEvent::BrowserIme(Some(new))) => {
                old.generation == new.generation
                    && old.secure == new.secure
                    && old.clipboard_scope == new.clipboard_scope
            }
            _ => false,
        };
        if replace {
            let sample = state.events.pop_back().expect("replaceable sample");
            state.bytes -= cost(&sample);
        }
        let bytes = state.bytes.saturating_add(cost(&event));
        if state.events.len() >= CAPACITY || bytes > BYTE_BUDGET {
            // An unresponsive peer cannot be allowed to stall GTK or silently
            // miss a button/key release. End this presentation session instead.
            state.events.clear();
            state.frames.clear();
            state.bytes = 0;
            state.retiring = true;
            if let Some(failure) = state.failure.take() {
                let _ = failure.send(());
            }
            // The writer waits for Retired, which GTK emits *after* hiding.
            // Do not signal EOF or resume the light window before that.
            ready.notify_all();
            return;
        }
        state.bytes = bytes;
        state.events.push_back(event);
        ready.notify_one();
    }
    pub(super) fn fail(&self, reason: &str) {
        self.fail_event(HostEvent::Failed(reason.into()));
    }

    pub(super) fn inventory_failed(&self) {
        self.fail_event(HostEvent::InventoryUnavailable);
    }

    pub(super) fn renderer_failed(&self) {
        self.fail_event(HostEvent::RendererFailed);
    }

    fn fail_event(&self, event: HostEvent) {
        self.emit(event);
        let (lock, _) = &*self.0;
        let mut state = lock.lock().expect("browser event queue");
        state.frames.clear();
        state.retiring = true;
        if let Some(failure) = state.failure.take() {
            let _ = failure.send(());
        }
    }

    #[cfg(test)]
    pub(super) fn chrome_state(&self) -> Option<radiance_desktop::browser_bridge::ChromeSnapshot> {
        self.0
            .0
            .lock()
            .expect("browser events")
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                HostEvent::ChromeState(state) => Some(state.clone()),
                _ => None,
            })
    }

    #[cfg(test)]
    pub(super) fn web_process_exit(
        &self,
        tab: u64,
    ) -> Option<radiance_desktop::browser_bridge::WebProcessExit> {
        self.0
            .0
            .lock()
            .expect("browser events")
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                HostEvent::WebProcessTerminated { tab: id, reason } if *id == tab => Some(*reason),
                _ => None,
            })
    }

    #[cfg(test)]
    pub(super) fn chrome_notice(&self) -> Option<String> {
        self.0
            .0
            .lock()
            .expect("browser events")
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                HostEvent::ChromeNotice(notice) => Some(notice.clone()),
                _ => None,
            })
            .flatten()
    }

    #[cfg(test)]
    pub(super) fn replacement_rejected_before_ack(&self, serial: u64) -> bool {
        let (lock, _) = &*self.0;
        let queue = lock.lock().expect("browser events");
        let rejected = queue.events.iter().position(|event| {
            matches!(event, HostEvent::ChromeReplacementRejected { serial: rejected } if *rejected == serial)
        });
        let acknowledged = queue.events.iter().position(|event| {
            matches!(event, HostEvent::ChromeState(state) if state.last_action_serial >= serial)
        });
        matches!((rejected, acknowledged), (Some(rejected), Some(acknowledged)) if rejected < acknowledged)
    }

    #[cfg(test)]
    pub(super) fn ime_generation(&self) -> Option<u64> {
        let (lock, _) = &*self.0;
        lock.lock()
            .expect("browser events")
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                HostEvent::BrowserIme(spec) => Some(spec.as_ref().map(|s| s.generation)),
                _ => None,
            })
            .flatten()
    }

    #[cfg(test)]
    pub(super) fn direct_download_intents(
        &self,
    ) -> Vec<radiance_desktop::browser_bridge::DirectDownloadIntent> {
        let (lock, _) = &*self.0;
        lock.lock()
            .expect("browser events")
            .events
            .iter()
            .filter_map(|e| match e {
                HostEvent::DirectDownloadIntent(intent) => Some(intent.clone()),
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn offered_download(
        &self,
    ) -> Option<radiance_desktop::browser_bridge::DownloadOffer> {
        let (lock, _) = &*self.0;
        lock.lock()
            .expect("browser events")
            .events
            .iter()
            .find_map(|e| match e {
                HostEvent::DownloadOffer(offer) => Some(offer.clone()),
                _ => None,
            })
    }
    #[cfg(test)]
    pub(super) fn offered_download_count(&self) -> usize {
        let (lock, _) = &*self.0;
        lock.lock()
            .expect("browser events")
            .events
            .iter()
            .filter(|event| matches!(event, HostEvent::DownloadOffer(_)))
            .count()
    }
    #[cfg(test)]
    pub(super) fn shortcut_events(&self) -> (bool, bool) {
        let state = self.0.0.lock().expect("browser events");
        (
            state
                .events
                .iter()
                .any(|event| matches!(event, HostEvent::ExpandToggle)),
            state
                .events
                .iter()
                .any(|event| matches!(event, HostEvent::LastTabClosed)),
        )
    }

    #[cfg(test)]
    pub(super) fn manage_profiles_requested(&self) -> bool {
        self.0
            .0
            .lock()
            .unwrap()
            .events
            .iter()
            .any(|e| matches!(e, HostEvent::ManageProfiles))
    }

    #[cfg(test)]
    pub(super) fn offered_upload(&self) -> Option<(u64, bool)> {
        self.0
            .0
            .lock()
            .expect("browser events")
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                HostEvent::ChooseUpload { id, multiple } => Some((*id, *multiple)),
                _ => None,
            })
    }

    #[cfg(test)]
    pub(super) fn upload_cancelled(&self, id: u64) -> bool {
        self.0
            .0
            .lock()
            .expect("browser events")
            .events
            .iter()
            .any(|event| matches!(event, HostEvent::CancelUpload(cancelled) if *cancelled == id))
    }

    #[cfg(test)]
    pub(super) fn drained(&self) -> bool {
        self.0.0.lock().expect("browser events").drained
    }
    #[cfg(test)]
    pub(super) fn take_frame_audit(&self) -> Vec<([u32; 2], bool)> {
        self.0
            .0
            .lock()
            .expect("browser events")
            .frame_audit
            .drain(..)
            .collect()
    }
    #[cfg(test)]
    pub(super) fn take_frame(&self) -> Option<radiance_desktop::browser_bridge::BrowserFrame> {
        let (lock, _) = &*self.0;
        match lock.lock().expect("browser events").frames.pop_front() {
            Some(HostEvent::BrowserFrame(f)) => Some(f),
            _ => None,
        }
    }
    pub(super) fn next(&self) -> Option<HostEvent> {
        let (lock, ready) = &*self.0;
        let state = lock.lock().expect("browser event queue");
        let mut state = ready
            .wait_while(state, |s| {
                s.events.is_empty() && s.frames.is_empty() && !s.closed
            })
            .expect("browser event queue");
        let Some(event) = state.events.pop_front() else {
            return state.frames.pop_front();
        };
        state.bytes -= cost(&event);
        Some(event)
    }
    pub(super) fn finish(&self) {
        let (lock, ready) = &*self.0;
        lock.lock().expect("browser event queue").closed = true;
        ready.notify_all();
    }
    pub(super) fn abort(&self) {
        let (lock, ready) = &*self.0;
        let mut state = lock.lock().expect("browser event queue");
        state.closed = true;
        state.frames.clear();
        state.events.clear();
        state.bytes = 0;
        if let Some(failure) = state.failure.take() {
            let _ = failure.send(());
        }
        ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coalesces_frames_and_prioritizes_controls_and_retirement() {
        let (sink, _) = EventSink::new();
        let frame = |v| {
            HostEvent::BrowserFrame(radiance_desktop::browser_bridge::BrowserFrame {
                generation: 0,
                seq: 0,
                width: 1,
                height: 1,
                rgba: vec![v; 4],
            })
        };
        sink.emit(frame(1));
        sink.emit(frame(2));
        sink.emit(HostEvent::ExpandToggle);
        assert!(matches!(sink.next(), Some(HostEvent::ExpandToggle)));
        assert!(matches!(sink.next(),Some(HostEvent::BrowserFrame(f)) if f.rgba==vec![2;4]));
        sink.emit(frame(3));
        sink.emit(HostEvent::Retired);
        sink.emit(HostEvent::DownloadOffer(
            radiance_desktop::browser_bridge::DownloadOffer {
                url: "https://example.test/file".into(),
                suggested: "file".into(),
                origin: None,
                user_agent: None,
                referer: None,
                cookie: None,
            },
        ));
        sink.emit(HostEvent::Drained);
        sink.finish();
        assert!(matches!(sink.next(), Some(HostEvent::Retired)));
        assert!(matches!(sink.next(), Some(HostEvent::DownloadOffer(_))));
        assert!(matches!(sink.next(), Some(HostEvent::Drained)));
        assert!(sink.next().is_none());
    }
    #[test]
    fn retains_both_credited_frames_until_exported_with_control_priority() {
        let (sink, _) = EventSink::new();
        for seq in [1, 2] {
            sink.emit(HostEvent::BrowserFrame(
                radiance_desktop::browser_bridge::BrowserFrame {
                    generation: 1,
                    seq,
                    width: 1,
                    height: 1,
                    rgba: vec![seq as u8; 4],
                },
            ));
        }
        sink.emit(HostEvent::ExpandToggle);
        assert!(matches!(sink.next(), Some(HostEvent::ExpandToggle)));
        for seq in [1, 2] {
            assert!(matches!(sink.next(), Some(HostEvent::BrowserFrame(f)) if f.seq == seq));
        }
        sink.finish();
        assert!(sink.next().is_none());
    }

    #[test]
    fn coalesces_caret_updates_but_preserves_secure_and_disabled_transitions() {
        let (sink, _) = EventSink::new();
        let sample = |x, generation, secure| {
            HostEvent::BrowserIme(Some(radiance_desktop::browser_bridge::ImeSpec {
                cursor: [x, 3, 1, 16],
                generation,
                secure,
                clipboard_scope: (!secure).then_some(generation),
            }))
        };
        sink.emit(sample(1, 11, false));
        sink.emit(sample(2, 11, false));
        sink.emit(sample(2, 12, false));
        sink.emit(sample(3, 12, true));
        sink.emit(HostEvent::BrowserIme(None));
        sink.emit(sample(4, 13, true));
        sink.finish();
        for expected in [
            Some((2, 11, false)),
            Some((2, 12, false)),
            Some((3, 12, true)),
            None,
            Some((4, 13, true)),
        ] {
            let Some(HostEvent::BrowserIme(spec)) = sink.next() else {
                panic!("missing IME state")
            };
            assert_eq!(
                spec.map(|s| (s.cursor[0], s.generation, s.secure)),
                expected
            );
        }
        assert!(sink.next().is_none());
    }
    #[test]
    fn preserves_clipboard_scope_revocation_without_resetting_ime() {
        let (sink, _) = EventSink::new();
        let sample = |clipboard_scope| {
            HostEvent::BrowserIme(Some(radiance_desktop::browser_bridge::ImeSpec {
                cursor: [1, 2, 3, 4],
                generation: 90,
                secure: false,
                clipboard_scope,
            }))
        };
        sink.emit(sample(Some(12)));
        sink.emit(sample(None)); // A native popup owns the focus.
        sink.emit(sample(Some(13))); // Same IME generation, new clipboard grant.
        sink.finish();
        for expected in [Some(12), None, Some(13)] {
            let Some(HostEvent::BrowserIme(Some(spec))) = sink.next() else {
                panic!("missing clipboard scope transition");
            };
            assert_eq!(spec.generation, 90);
            assert_eq!(spec.clipboard_scope, expected);
        }
        assert!(sink.next().is_none());
    }
    #[test]
    fn a_stalled_peer_disconnects_instead_of_skipping_critical_events() {
        let (sink, mut failure) = EventSink::new();
        for _ in 0..=CAPACITY {
            sink.emit(HostEvent::ExpandToggle);
        }
        assert_eq!(failure.try_recv(), Ok(Some(())));
        sink.emit(HostEvent::Hide);
        sink.emit(HostEvent::Retired);
        assert!(matches!(sink.next(), Some(HostEvent::Retired)));
        // A native transfer may run for hours before Drained.
        sink.emit(HostEvent::BrowserCursor("default".into()));
        sink.emit(HostEvent::Retired);
        sink.emit(HostEvent::Drained);
        sink.finish();
        assert!(matches!(sink.next(), Some(HostEvent::Drained)));
        assert!(sink.next().is_none());
    }
}
