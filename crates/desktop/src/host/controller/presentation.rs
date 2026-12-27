//! Keep the displayed allocation alive until a replacement is ready.
use super::super::surface::{DisplayedFrame, Slot, StreamFrame};
#[cfg(feature = "browser-gpu")]
use super::FrameLease;
use super::{Msg, frame_transport::FrameTransportState};
use iced::{Task, widget::image::Handle};
use iced_runtime::image::{Allocation, Error, allocate};
use radiance_desktop::browser_bridge::BrowserFrame;
use radiance_desktop::browser_bridge::FrameTransportOffer;
use std::{sync::Arc, time::Instant};

#[derive(Default)]
pub(super) struct Presentation {
    displayed: Option<DisplayedFrame>,
    stream: bool,
    pending: Option<StreamFrame>,
    slot: Option<Arc<Slot>>,
    generation: u64,
    uploading: Option<u64>,
    queued: Option<Handle>,
    transport: FrameTransportState,
    #[cfg(feature = "browser-gpu")]
    queued_direct: Option<FrameLease>,
    #[cfg(feature = "browser-gpu")]
    direct_slots: Vec<Arc<Slot>>,
    #[cfg(feature = "browser-gpu")]
    probe_pending: bool,
    #[cfg(all(feature = "browser-gpu", feature = "clipboard-fixture"))]
    fixture_direct_remaining: Option<usize>,
    ticket: u64,
    revealed_at: Option<Instant>,
    desired: Option<[u32; 2]>,
    fresh_required: bool,
}

impl Presentation {
    #[cfg(test)]
    pub(super) fn install_test_frame(&mut self, allocation: Allocation) {
        self.displayed = Some(DisplayedFrame::Image(allocation));
        self.revealed_at = Some(Instant::now() - std::time::Duration::from_secs(1));
        self.fresh_required = false;
    }

    #[cfg(test)]
    pub(super) fn pending_ticket(&self) -> Option<u64> {
        self.uploading
    }

    pub(super) fn frame(&self) -> Option<&DisplayedFrame> {
        self.displayed.as_ref()
    }

    pub(super) fn matches_viewport(&self) -> bool {
        #[cfg(feature = "browser-gpu")]
        if self
            .displayed
            .as_ref()
            .and_then(DisplayedFrame::failed_direct_ticket)
            .is_some()
        {
            return false;
        }
        !self.fresh_required
            && self
                .displayed
                .as_ref()
                .is_some_and(|frame| self.matches_size(frame))
    }

    fn matches_size(&self, frame: &DisplayedFrame) -> bool {
        let size = frame.size();
        self.desired
            .is_none_or(|expected| expected == [size.width, size.height])
    }

    /// Retire only the exact current direct image. Repeated or delayed
    /// renderer-loss notifications must not invalidate a newer RGBA image.
    #[cfg(feature = "browser-gpu")]
    pub(super) fn retire_lost_direct(&mut self, ticket: u64) -> bool {
        if self
            .displayed
            .as_ref()
            .and_then(DisplayedFrame::direct_ticket)
            != Some(ticket)
        {
            return false;
        }
        self.displayed = None;
        self.revealed_at = None;
        self.require_fresh_frame();
        true
    }

    pub(super) fn streaming(enabled: bool) -> Self {
        Self {
            stream: enabled,
            ..Self::default()
        }
    }

    pub(super) fn pending_frame(&self) -> Option<&StreamFrame> {
        self.pending.as_ref()
    }

    pub(super) fn expect_generation(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.require_fresh_frame();
        }
    }

    pub(super) fn requires_fresh_frame(&self) -> bool {
        self.fresh_required
    }

    /// Retain the visible backdrop but never allow it to authorize input
    /// after a temporary cover. Native settings may change its contents
    /// even if its pixel dimensions are unchanged.
    pub(super) fn require_fresh_frame(&mut self) {
        self.suspend();
        self.fresh_required = true;
    }

    pub(super) fn revealed_at(&self) -> Option<Instant> {
        self.revealed_at
    }

    /// Drop pending uploads so a modal cannot replace the frozen backdrop.
    pub(super) fn suspend(&mut self) {
        self.uploading = None;
        self.queued = None;
        #[cfg(feature = "browser-gpu")]
        {
            self.queued_direct = None;
            self.direct_slots.clear();
        }
        #[cfg(feature = "browser-gpu")]
        if let Some(pending) = &self.pending {
            pending.cancel_direct();
        }
        self.pending = None;
        self.slot = None;
    }

    pub(super) fn clear(&mut self) {
        self.displayed = None;
        self.suspend();
        self.revealed_at = None;
        self.desired = None;
        self.fresh_required = false;
    }

    pub(super) fn expect_size(&mut self, size: [u32; 2]) {
        if self.desired != Some(size) {
            self.suspend();
            self.desired = Some(size);
        }
    }

    pub(super) fn submit(&mut self, frame: BrowserFrame) -> Task<Msg> {
        if self.generation != frame.generation
            || self
                .desired
                .is_some_and(|size| size != [frame.width, frame.height])
        {
            return Task::none();
        }
        // An unallocated large image can be missing for an entire GPU frame.
        // Allocate asynchronously, retaining one displayed and one latest queued
        // image while the renderer works. Never accumulate a video-sized queue.
        let handle = Handle::from_rgba(frame.width, frame.height, frame.rgba);
        #[cfg(feature = "browser-gpu")]
        {
            self.queued_direct = None;
        }
        self.queued = Some(handle);
        self.upload_next()
    }

    fn upload_next(&mut self) -> Task<Msg> {
        if self.uploading.is_some() {
            return Task::none();
        }
        #[cfg(feature = "browser-gpu")]
        if let Some(lease) = self.queued_direct.take() {
            self.ticket = self.ticket.wrapping_add(1);
            let ticket = self.ticket;
            self.uploading = Some(ticket);
            return Task::future(async move {
                let ready = tokio::task::spawn_blocking(move || {
                    radiance_gpu_context::wait_fence(
                        lease.ready_fd(),
                        std::time::Duration::from_secs(3),
                    )
                    .is_ok()
                    .then_some(lease)
                })
                .await
                .ok()
                .flatten();
                Msg::DirectReady(ticket, ready)
            });
        }
        let Some(handle) = self.queued.take() else {
            return Task::none();
        };
        self.ticket = self.ticket.wrapping_add(1);
        let ticket = self.ticket;
        self.uploading = Some(ticket);
        if self.stream {
            let slot = self
                .slot
                .get_or_insert_with(|| Arc::new(Slot::default()))
                .clone();
            let frame = StreamFrame::new(handle, slot, ticket);
            #[cfg(feature = "browser-gpu")]
            let frame = frame.enable_probe(self.probe_pending);
            self.pending = Some(frame);
            Task::none()
        } else {
            allocate(handle).map(move |result| Msg::FrameAllocated(ticket, result))
        }
    }

    pub(super) fn complete_stream(&mut self, ticket: u64, success: bool) -> (Task<Msg>, bool) {
        if self.uploading != Some(ticket) {
            return (Task::none(), false);
        }
        let Some(frame) = self.pending.take() else {
            return (Task::none(), false);
        };
        if !success {
            // Real renderer is software, or the rectangle exceeds the
            // device's texture limit. Keep the current image until the normal
            // allocation route has completed.
            self.stream = false;
            self.slot = None;
            let handle = self.queued.take().or_else(|| frame.handle().cloned());
            let Some(handle) = handle else {
                self.uploading = None;
                return (Task::none(), true);
            };
            return (
                allocate(handle).map(move |result| Msg::FrameAllocated(ticket, result)),
                false,
            );
        }
        self.finish(DisplayedFrame::Stream(frame))
    }

    pub(super) fn new_host(&mut self, gpu: bool) {
        self.transport = FrameTransportState::default();
        #[cfg(feature = "browser-gpu")]
        {
            self.probe_pending = gpu && self.stream;
            #[cfg(feature = "clipboard-fixture")]
            {
                self.fixture_direct_remaining =
                    std::env::var("RADIANCE_GPU_FIXTURE_FAIL_DIRECT_AFTER")
                        .ok()
                        .and_then(|value| value.parse::<usize>().ok())
                        .filter(|count| *count > 0);
            }
        }
        #[cfg(not(feature = "browser-gpu"))]
        let _ = gpu;
    }

    pub(super) fn transport_reply(&mut self, reply: FrameTransportOffer) -> Option<bool> {
        self.transport.reply(reply)
    }

    pub(super) fn transport_lost(&mut self, request: u64) -> bool {
        self.transport.lost(request)
    }

    #[cfg(feature = "browser-gpu")]
    pub(super) fn transport_disable(&mut self) -> Option<FrameTransportOffer> {
        self.probe_pending = false;
        self.transport.disable()
    }

    #[cfg(feature = "browser-gpu")]
    pub(super) fn probe_offer(&mut self) -> Option<FrameTransportOffer> {
        if !std::mem::take(&mut self.probe_pending) {
            return None;
        }
        let caps = self.pending.as_ref()?.take_caps()?;
        self.transport.offer(caps)
    }

    #[cfg(feature = "browser-gpu")]
    pub(super) fn submit_direct(&mut self, lease: FrameLease) -> Task<Msg> {
        let meta = lease.metadata();
        if meta.generation != self.generation
            || self
                .desired
                .is_some_and(|size| size != [meta.width, meta.height])
            || !self.transport.accepts(meta)
            || !self.stream
        {
            return Task::none();
        }
        self.queued = None;
        self.queued_direct = Some(lease);
        self.upload_next()
    }

    #[cfg(feature = "browser-gpu")]
    pub(super) fn direct_ready(
        &mut self,
        ticket: u64,
        ready: Option<FrameLease>,
    ) -> (Task<Msg>, bool) {
        if self.uploading != Some(ticket) || self.pending.is_some() {
            return (Task::none(), false);
        }
        let Some(lease) = ready else {
            self.uploading = None;
            return (Task::none(), true);
        };
        let meta = lease.metadata();
        if meta.generation != self.generation || !self.transport.accepts(meta) {
            self.uploading = None;
            return (self.upload_next(), false);
        }
        #[cfg(feature = "clipboard-fixture")]
        if self.fixture_direct_remaining == Some(0) {
            // Exercise live transport downgrade with a never-imported lease.
            eprintln!("Radiance GPU fixture: forcing direct downgrade");
            self.fixture_direct_remaining = None;
            self.uploading = None;
            return (Task::none(), true);
        }
        // A pending copy cannot overwrite a still displayed or frozen frame.
        let slot = self
            .direct_slots
            .iter()
            .find(|slot| Arc::strong_count(slot) == 1)
            .cloned()
            .or_else(|| {
                // One extra private texture can bridge the short interval
                // in which Iced still holds the previous frame's primitive.
                // This never expands the producer's two-buffer credit window.
                if self.direct_slots.len() >= 3 {
                    return None;
                }
                let slot = Arc::new(Slot::default());
                self.direct_slots.push(slot.clone());
                Some(slot)
            });
        let Some(slot) = slot else {
            self.uploading = None;
            return (Task::none(), true);
        };
        let (frame, completion) = StreamFrame::shared(lease, slot, ticket);
        self.pending = Some(frame);
        (
            Task::future(async move {
                let success = match completion.await {
                    Ok(Ok(work)) => tokio::task::spawn_blocking(move || work.wait())
                        .await
                        .unwrap_or(false),
                    _ => false,
                };
                Msg::DirectComplete(ticket, success)
            }),
            false,
        )
    }

    #[cfg(feature = "browser-gpu")]
    pub(super) fn direct_complete(
        &mut self,
        ticket: u64,
        success: bool,
    ) -> Option<(Task<Msg>, bool)> {
        if self.uploading != Some(ticket)
            || self.pending.as_ref().is_none_or(|frame| !frame.is_direct())
        {
            return None;
        }
        let frame = self.pending.take().expect("current direct frame");
        frame.finish_direct(success);
        if frame.status() != Some(true) {
            self.uploading = None;
            return Some((Task::none(), true));
        }
        #[cfg(feature = "clipboard-fixture")]
        if let Some(remaining) = &mut self.fixture_direct_remaining {
            *remaining = remaining.saturating_sub(1);
        }
        Some(self.finish(DisplayedFrame::Stream(frame)))
    }

    pub(super) fn complete(
        &mut self,
        ticket: u64,
        result: Result<Allocation, Error>,
    ) -> (Task<Msg>, bool) {
        if self.uploading != Some(ticket) || self.pending.is_some() {
            return (Task::none(), false);
        }
        match result {
            Ok(allocation) => self.finish(DisplayedFrame::Image(allocation)),
            Err(error) => {
                self.uploading = None;
                eprintln!("Radiance: browser frame allocation failed: {error:?}");
                let failed =
                    (self.displayed.is_none() || self.fresh_required) && self.queued.is_none();
                (self.upload_next(), failed)
            }
        }
    }

    fn finish(&mut self, frame: DisplayedFrame) -> (Task<Msg>, bool) {
        self.uploading = None;
        if self.displayed.is_none() {
            self.revealed_at = Some(Instant::now());
        }
        if self.matches_size(&frame) {
            self.fresh_required = false;
        }
        self.displayed = Some(frame);
        #[cfg(feature = "browser-gpu")]
        if self.direct_slots.len() > 2
            && let Some(index) = self
                .direct_slots
                .iter()
                .position(|slot| Arc::strong_count(slot) == 1)
        {
            self.direct_slots.remove(index);
        }
        (self.upload_next(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: u8) -> BrowserFrame {
        BrowserFrame {
            generation: 0,
            seq: 0,
            width: 1,
            height: 1,
            rgba: vec![value; 4],
        }
    }

    #[test]
    fn upload_is_bounded_and_only_latest_waiting_frame_is_kept() {
        let mut p = Presentation::default();
        let _ = p.submit(frame(1));
        let active = p.uploading;
        let _ = p.submit(frame(2));
        let queued = p.queued.as_ref().unwrap().id();
        let _ = p.submit(frame(3));
        assert_eq!(p.uploading, active);
        assert_ne!(p.queued.as_ref().unwrap().id(), queued);
        let (_, failed) = p.complete(active.unwrap(), Err(Error::Unsupported));
        assert!(!failed);
        assert_ne!(p.uploading, active);
        assert!(p.queued.is_none());
    }

    #[test]
    fn resized_viewport_rejects_old_frames_and_modal_suspends_allocation() {
        let mut p = Presentation::default();
        let _ = p.submit(frame(1));
        let old = p.uploading.unwrap();
        p.expect_size([2, 2]);
        let _ = p.submit(frame(2));
        assert!(p.uploading.is_none());
        let _ = p.submit(BrowserFrame {
            generation: 0,
            seq: 0,
            width: 2,
            height: 2,
            rgba: vec![3; 16],
        });
        let new = p.uploading.unwrap();
        assert_ne!(old, new);
        let _ = p.complete(old, Err(Error::Unsupported));
        assert_eq!(p.uploading, Some(new));
        p.suspend();
        assert!(p.uploading.is_none());
        let (_, failed) = p.complete(new, Err(Error::Unsupported));
        assert!(!failed);
    }

    #[test]
    fn stale_completion_cannot_reveal_a_new_or_hidden_pane() {
        let mut p = Presentation::default();
        let _ = p.submit(frame(1));
        let old = p.uploading.unwrap();
        p.clear();
        let _ = p.submit(frame(2));
        let new = p.uploading;
        let (_, failed) = p.complete(old, Err(Error::Unsupported));
        assert!(!failed);
        assert_eq!(p.uploading, new);
        assert!(p.frame().is_none());
        let (_, failed) = p.complete(new.unwrap(), Err(Error::Unsupported));
        assert!(failed);
        assert!(p.revealed_at().is_none());
    }
    #[test]
    fn stream_is_bounded_and_only_matching_generation_is_committed() {
        let mut p = Presentation::streaming(true);
        p.expect_generation(4);
        let _ = p.submit(frame(1));
        assert!(p.pending_frame().is_none());
        let fresh = |value| BrowserFrame {
            generation: 4,
            ..frame(value)
        };
        let _ = p.submit(fresh(2));
        let ticket = p.pending_frame().unwrap().ticket();
        let _ = p.submit(fresh(3));
        let _ = p.submit(fresh(4));
        assert!(p.frame().is_none());
        assert!(p.requires_fresh_frame());
        let _ = p.complete_stream(ticket, true);
        assert!(p.matches_viewport());
        assert_ne!(p.pending_frame().unwrap().ticket(), ticket);
        let old = p.frame().cloned().unwrap();
        let stale = p.pending_frame().unwrap().ticket();
        p.expect_generation(5);
        assert!(p.requires_fresh_frame());
        assert!(p.pending_frame().is_none());
        let _ = p.complete_stream(stale, true);
        assert_eq!(p.frame(), Some(&old));
        assert!(!p.matches_viewport());
    }

    #[cfg(feature = "browser-gpu")]
    #[test]
    fn delayed_direct_loss_cannot_retire_a_current_rgba_frame() {
        let mut p = Presentation::streaming(true);
        let _ = p.submit(frame(1));
        let ticket = p.pending_frame().unwrap().ticket();
        let _ = p.complete_stream(ticket, true);
        assert!(p.matches_viewport());
        let displayed = p.frame().cloned();
        assert!(!p.retire_lost_direct(ticket));
        assert_eq!(p.frame(), displayed.as_ref());
        assert!(p.matches_viewport());
    }

    #[test]
    fn stream_failure_preserves_normal_allocation_fallback() {
        let mut p = Presentation::streaming(true);
        let _ = p.submit(frame(1));
        let ticket = p.pending_frame().unwrap().ticket();
        let (_, failed) = p.complete_stream(ticket, false);
        assert!(!failed);
        assert!(!p.stream);
        assert!(p.pending_frame().is_none());
        assert_eq!(p.pending_ticket(), Some(ticket));
        let _ = p.submit(frame(2));
        assert!(p.pending_frame().is_none());
    }
}
