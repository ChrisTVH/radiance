//! Keep the displayed allocation alive until a replacement is ready.
use super::Msg;
use iced::{Task, widget::image::Handle};
use iced_runtime::image::{Allocation, Error, allocate};
use radiance_desktop::browser_bridge::BrowserFrame;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Presentation {
    displayed: Option<Allocation>,
    uploading: Option<u64>,
    queued: Option<Handle>,
    ticket: u64,
    revealed_at: Option<Instant>,
    desired: Option<[u32; 2]>,
}

impl Presentation {
    #[cfg(test)]
    pub(super) fn install_test_frame(&mut self, allocation: Allocation) {
        self.displayed = Some(allocation);
        self.revealed_at = Some(Instant::now() - std::time::Duration::from_secs(1));
    }

    #[cfg(test)]
    pub(super) fn pending_ticket(&self) -> Option<u64> {
        self.uploading
    }

    pub(super) fn frame(&self) -> Option<&Allocation> {
        self.displayed.as_ref()
    }

    pub(super) fn matches_viewport(&self) -> bool {
        self.displayed.as_ref().is_some_and(|frame| {
            let size = frame.size();
            self.desired
                .is_none_or(|expected| expected == [size.width, size.height])
        })
    }

    pub(super) fn revealed_at(&self) -> Option<Instant> {
        self.revealed_at
    }

    /// Drop pending uploads so a modal cannot replace the frozen backdrop.
    pub(super) fn suspend(&mut self) {
        self.uploading = None;
        self.queued = None;
    }

    pub(super) fn clear(&mut self) {
        self.displayed = None;
        self.suspend();
        self.revealed_at = None;
        self.desired = None;
    }

    pub(super) fn expect_size(&mut self, size: [u32; 2]) {
        if self.desired != Some(size) {
            self.suspend();
            self.desired = Some(size);
        }
    }

    pub(super) fn submit(&mut self, frame: BrowserFrame) -> Task<Msg> {
        if self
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
        allocate(handle).map(move |result| Msg::FrameAllocated(ticket, result))
    }

    pub(super) fn complete(
        &mut self,
        ticket: u64,
        result: Result<Allocation, Error>,
    ) -> (Task<Msg>, bool) {
        if self.uploading != Some(ticket) {
            return (Task::none(), false);
        }
        self.uploading = None;
        match result {
            Ok(allocation) => {
                if self.displayed.is_none() {
                    self.revealed_at = Some(Instant::now());
                }
                self.displayed = Some(allocation);
            }
            Err(error) => eprintln!("Radiance: browser frame allocation failed: {error:?}"),
        }
        let failed = self.displayed.is_none() && self.queued.is_none();
        (self.upload_next(), failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: u8) -> BrowserFrame {
        BrowserFrame {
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
}
