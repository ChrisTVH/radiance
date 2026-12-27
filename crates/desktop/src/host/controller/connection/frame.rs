//! Frame ownership and credit return for a private browser connection.
use super::Outbox;
use radiance_desktop::browser_bridge::{BrowserFrame, DmabufFrame, HostCommand};
use std::sync::Arc;
#[cfg(any(feature = "browser-gpu", test))]
use {
    radiance_desktop::browser_bridge::DmabufMeta,
    std::os::fd::{AsFd, BorrowedFd},
};

/// Independently enforce the producer's two-credit contract at the receiver.
/// Sequence numbers are monotonic across viewport generations and transports.
#[derive(Default)]
pub(super) struct CreditLedger {
    last: u64,
    slots: [Option<(u64, u64)>; 2],
}

impl CreditLedger {
    pub(super) fn reserve(&mut self, generation: u64, seq: u64) -> bool {
        if generation == 0 {
            return true; // Legacy local RGBA fixture only.
        }
        if seq <= self.last {
            return false;
        }
        let Some(slot) = self.slots.iter_mut().find(|slot| slot.is_none()) else {
            return false;
        };
        *slot = Some((generation, seq));
        self.last = seq;
        true
    }

    fn release(&mut self, generation: u64, seq: u64) -> bool {
        let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| **slot == Some((generation, seq)))
        else {
            return false;
        };
        *slot = None;
        true
    }
}

pub(super) fn release_frame(outbox: &Outbox, generation: u64, seq: u64) -> bool {
    generation == 0
        || (outbox
            .frame_credits
            .lock()
            .expect("browser frame credits")
            .release(generation, seq)
            && outbox.send(HostCommand::FrameRelease { generation, seq }))
}

struct Credit {
    outbox: Arc<Outbox>,
    generation: u64,
    seq: u64,
}

impl Credit {
    fn release(self) {
        let _ = release_frame(&self.outbox, self.generation, self.seq);
    }

    #[cfg(any(feature = "browser-gpu", test))]
    fn abandon(self) {
        let known = self
            .outbox
            .frame_credits
            .lock()
            .expect("browser frame credits")
            .release(self.generation, self.seq);
        if !known
            || !self.outbox.send(HostCommand::AbandonGpuFrame {
                generation: self.generation,
                seq: self.seq,
            })
        {
            // A failed abandon cannot permit reuse. Retire the exact host.
            self.outbox.close();
        }
    }
}

/// A received GPU frame not yet used by any GPU operation. Ownership of the
/// two descriptors and the exact connection credit is non-cloneable.
pub(in crate::host) struct FrameLease {
    frame: Option<DmabufFrame>,
    credit: Option<Credit>,
}

impl FrameLease {
    pub(super) fn new(frame: DmabufFrame, outbox: Arc<Outbox>) -> Option<Self> {
        if !frame.meta.valid()
            || frame.fds.is_none()
            || !outbox
                .frame_credits
                .lock()
                .expect("browser frame credits")
                .reserve(frame.meta.generation, frame.meta.seq)
        {
            return None;
        }
        let credit = Credit {
            generation: frame.meta.generation,
            seq: frame.meta.seq,
            outbox,
        };
        Some(Self {
            frame: Some(frame),
            credit: Some(credit),
        })
    }

    #[cfg(any(feature = "browser-gpu", test))]
    pub(in crate::host) fn metadata(&self) -> DmabufMeta {
        self.frame.as_ref().expect("live frame lease").meta
    }

    /// Only the producer readiness fence is available before GPU ownership.
    /// Move the non-cloneable lease to a bounded wait worker if necessary.
    #[cfg(any(feature = "browser-gpu", test))]
    pub(in crate::host) fn ready_fd(&self) -> BorrowedFd<'_> {
        self.frame
            .as_ref()
            .expect("live frame lease")
            .fds
            .as_ref()
            .expect("validated frame descriptor pair")
            .ready
            .as_fd()
    }

    /// Drop a frame whose descriptors have never been exposed for GPU import.
    pub(in crate::host) fn drop_unimported(self) {}

    /// Transfer both descriptors and credit to the completion-gated state
    /// before exposing the frame to any potentially asynchronous GPU use.
    #[cfg(any(feature = "browser-gpu", test))]
    pub(in crate::host) fn begin_gpu_use(mut self) -> InFlightFrame {
        InFlightFrame {
            frame: self.frame.take(),
            credit: self.credit.take(),
        }
    }
}

impl Drop for FrameLease {
    fn drop(&mut self) {
        // Release this parent's descriptor references before returning credit.
        drop(self.frame.take());
        if let Some(credit) = self.credit.take() {
            credit.release();
        }
    }
}

/// An import or submission may now be using the producer's buffer. An
/// ordinary drop must never acknowledge such a frame for slot reuse.
#[cfg(any(feature = "browser-gpu", test))]
pub(in crate::host) struct InFlightFrame {
    frame: Option<DmabufFrame>,
    credit: Option<Credit>,
}

#[cfg(any(feature = "browser-gpu", test))]
impl InFlightFrame {
    pub(in crate::host) fn frame(&self) -> &DmabufFrame {
        self.frame.as_ref().expect("live GPU frame lease")
    }

    /// Call only after a positive completion signal proves all GPU reads
    /// finished and the import has been retired.
    pub(in crate::host) fn complete(mut self) {
        drop(self.frame.take());
        if let Some(credit) = self.credit.take() {
            credit.release();
        }
    }

    /// Call only when import was rejected before any asynchronous GPU work or
    /// retained native import. No submitted operation may use the descriptors.
    pub(in crate::host) fn drop_unimported(self) {
        self.complete();
    }
}

#[cfg(any(feature = "browser-gpu", test))]
impl Drop for InFlightFrame {
    fn drop(&mut self) {
        drop(self.frame.take());
        if let Some(credit) = self.credit.take() {
            // Never return a reusable slot on uncertain completion. Notify
            // the producer to retain/retire this allocation permanently and
            // downgrade transport; on IPC failure retire the host instead.
            credit.abandon();
        }
    }
}

pub(in super::super) enum ReceivedFrame {
    Rgba(BrowserFrame),
    Dmabuf(FrameLease),
}

impl ReceivedFrame {
    pub(super) fn discard(self, outbox: &Outbox) {
        match self {
            Self::Rgba(frame) => {
                let _ = release_frame(outbox, frame.generation, frame.seq);
            }
            Self::Dmabuf(lease) => lease.drop_unimported(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::browser_bridge::DmabufFds;
    use std::fs::File;

    fn frame(seq: u64) -> DmabufFrame {
        DmabufFrame {
            meta: DmabufMeta {
                generation: 4,
                seq,
                width: 64,
                height: 64,
                device_id: 1,
                modifier: 0,
                stride: 256,
                offset: 0,
            },
            fds: Some(DmabufFds {
                plane: File::open("/dev/null").unwrap().into(),
                ready: File::open("/dev/null").unwrap().into(),
            }),
        }
    }

    fn released(outbox: &Outbox, seq: u64) {
        let mut q = outbox.queue.lock().unwrap();
        assert!(matches!(
            q.items.pop_front(),
            Some(HostCommand::FrameRelease { generation: 4, seq: value }) if value == seq
        ));
        assert!(q.items.is_empty());
    }

    #[test]
    fn unimported_drop_and_completed_gpu_each_return_exact_credit_once() {
        let outbox = Arc::new(Outbox::default());
        let lease = FrameLease::new(frame(1), outbox.clone()).unwrap();
        assert_eq!(lease.metadata().seq, 1);
        assert!(lease.ready_fd().try_clone_to_owned().is_ok());
        lease.drop_unimported();
        released(&outbox, 1);

        let lease = FrameLease::new(frame(2), outbox.clone())
            .unwrap()
            .begin_gpu_use();
        assert_eq!(lease.frame().meta.seq, 2);
        assert!(outbox.queue.lock().unwrap().items.is_empty());
        lease.complete();
        released(&outbox, 2);

        let lease = FrameLease::new(frame(3), outbox.clone())
            .unwrap()
            .begin_gpu_use();
        lease.drop_unimported(); // deliberately rejected before import
        released(&outbox, 3);
    }

    #[test]
    fn receiver_rejects_replayed_or_third_credit_until_exact_release() {
        let outbox = Arc::new(Outbox::default());
        let first = FrameLease::new(frame(1), outbox.clone()).unwrap();
        let second = FrameLease::new(frame(2), outbox.clone()).unwrap();
        assert!(FrameLease::new(frame(2), outbox.clone()).is_none());
        assert!(FrameLease::new(frame(3), outbox.clone()).is_none());
        first.drop_unimported();
        released(&outbox, 1);
        let third = FrameLease::new(frame(3), outbox.clone()).unwrap();
        assert!(FrameLease::new(frame(1), outbox.clone()).is_none());
        second.drop_unimported();
        released(&outbox, 2);
        third.drop_unimported();
        released(&outbox, 3);
    }

    #[test]
    fn uncertain_gpu_drop_abandons_exact_slot_without_reusable_ack() {
        let first = Arc::new(Outbox::default());
        let second = Arc::new(Outbox::default());
        let lease = FrameLease::new(frame(1), first.clone())
            .unwrap()
            .begin_gpu_use();
        drop(lease);
        let mut q = first.queue.lock().unwrap();
        assert!(!q.closed);
        assert!(matches!(
            q.items.pop_front(),
            Some(HostCommand::AbandonGpuFrame {
                generation: 4,
                seq: 1
            })
        ));
        assert!(q.items.is_empty());
        drop(q);
        assert!(!second.queue.lock().unwrap().closed);
        FrameLease::new(frame(1), second.clone())
            .unwrap()
            .drop_unimported();
        released(&second, 1);
    }

    #[test]
    fn replacing_unimported_gpu_frame_releases_without_touching_new_lease() {
        let outbox = Arc::new(Outbox::default());
        let mut slot = Some(ReceivedFrame::Dmabuf(
            FrameLease::new(frame(7), outbox.clone()).unwrap(),
        ));
        let old = slot.replace(ReceivedFrame::Dmabuf(
            FrameLease::new(frame(8), outbox.clone()).unwrap(),
        ));
        old.unwrap().discard(&outbox);
        released(&outbox, 7);
        drop(slot);
        released(&outbox, 8);
    }
}
