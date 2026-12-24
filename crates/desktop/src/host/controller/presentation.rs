//! Keep the displayed allocation alive until a replacement is ready.
use super::super::surface::{DisplayedFrame, Slot, StreamFrame};
use super::Msg;
use iced::{Task, widget::image::Handle};
use iced_runtime::image::{Allocation, Error, allocate};
use radiance_desktop::browser_bridge::BrowserFrame;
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
        self.queued = Some(handle);
        self.upload_next()
    }

    fn upload_next(&mut self) -> Task<Msg> {
        if self.uploading.is_some() {
            return Task::none();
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
            self.pending = Some(StreamFrame::new(handle, slot, ticket));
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
            let handle = self.queued.take().unwrap_or_else(|| frame.handle().clone());
            return (
                allocate(handle).map(move |result| Msg::FrameAllocated(ticket, result)),
                false,
            );
        }
        self.finish(DisplayedFrame::Stream(frame))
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
