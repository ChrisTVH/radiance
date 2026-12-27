//! Two compositor-owned GBM credits; every publication is an independent lease.
use radiance_gpu_context::{
    CanvasFence, Export, ExportBuffer, ExportDevice, FenceStatus, sync_file_status,
};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTarget};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

type FrameId = (u64, u64);
const RELEASE_TIMEOUT: Duration = Duration::from_secs(3);
type Size = (u32, u32);

enum Slot<B, F> {
    Vacant,
    Free {
        size: Size,
        buffer: B,
    },
    InFlight {
        id: FrameId,
        size: Size,
        buffer: B,
        ready: F,
        deferred: Option<Instant>,
    },
    // A GPU write may have occurred before an export/transport error.
    // Keep the allocation until export-session teardown; never write it again.
    Retired {
        _buffer: B,
        _ready: Option<F>,
    },
}

struct Slots<B, F> {
    entries: [Slot<B, F>; 2],
    last: FrameId,
    disabled: bool,
}
impl<B, F> Default for Slots<B, F> {
    fn default() -> Self {
        Self {
            entries: std::array::from_fn(|_| Slot::Vacant),
            last: (0, 0),
            disabled: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::linux::browser::offscreen) enum Release {
    // A current transport may have ordinary RGBA credits as well.
    NotExported,
    Released,
    Deferred,
    // A matching ACK that cannot prove readiness is terminal for this session.
    RetireSession,
}

impl<B, F> Slots<B, F> {
    fn publish<P>(
        &mut self,
        id: FrameId,
        size: Size,
        allocate: impl FnOnce(Size) -> io::Result<B>,
        copy: impl FnOnce(&mut B) -> io::Result<(P, F)>,
    ) -> io::Result<Option<P>> {
        if self.disabled {
            return Err(io::Error::other("GPU export session disabled"));
        }
        // seq is globally monotonic even through viewport generations.
        if id.0 == 0 || id.1 <= self.last.1 || id.0 < self.last.0 {
            self.disable();
            return Err(io::Error::other("invalid GPU publication identity"));
        }
        // Prefer a dimension-matching free BO. If neither exists, replace
        // only a vacant/free entry; never touch an old in-flight dimension.
        let index = self
            .entries
            .iter()
            .position(|slot| matches!(slot,Slot::Free{size:old,..}if *old==size))
            .or_else(|| {
                self.entries
                    .iter()
                    .position(|slot| matches!(slot, Slot::Vacant | Slot::Free { .. }))
            });
        let Some(index) = index else { return Ok(None) };
        let old = std::mem::replace(&mut self.entries[index], Slot::Vacant);
        let mut buffer = match old {
            Slot::Free { size: old, buffer } if old == size => buffer,
            old => {
                // Release free old-size backing before allocating replacement.
                drop(old);
                match allocate(size) {
                    Ok(buffer) => buffer,
                    Err(error) => {
                        self.disable();
                        return Err(error);
                    }
                }
            }
        };
        self.last = id;
        match copy(&mut buffer) {
            Ok((publication, ready)) => {
                // Commit ownership before the descriptor can escape.
                self.entries[index] = Slot::InFlight {
                    id,
                    size,
                    buffer,
                    ready,
                    deferred: None,
                };
                Ok(Some(publication))
            }
            Err(error) => {
                self.entries[index] = Slot::Retired {
                    _buffer: buffer,
                    _ready: None,
                };
                self.disable();
                Err(error)
            }
        }
    }
    fn release(
        &mut self,
        id: FrameId,
        now: Instant,
        status: impl FnOnce(&F) -> io::Result<FenceStatus>,
    ) -> Release {
        let Some(index) = self
            .entries
            .iter()
            .position(|slot| matches!(slot,Slot::InFlight{id:held,..} if *held==id))
        else {
            return Release::NotExported;
        };
        let Slot::InFlight {
            ready, deferred, ..
        } = &mut self.entries[index]
        else {
            unreachable!()
        };
        // Exact duplicate ACKs do not query the fd again or extend the deadline.
        if deferred.is_some() {
            return Release::Deferred;
        }
        match status(ready) {
            Ok(FenceStatus::Signaled) => self.finish(index),
            Ok(FenceStatus::Active) => {
                *deferred = Some(now + RELEASE_TIMEOUT);
                Release::Deferred
            }
            Err(_) => {
                self.disable();
                Release::RetireSession
            }
        }
    }
    fn finish(&mut self, index: usize) -> Release {
        let Slot::InFlight { size, buffer, .. } =
            std::mem::replace(&mut self.entries[index], Slot::Vacant)
        else {
            unreachable!()
        };
        if !self.disabled {
            self.entries[index] = Slot::Free { size, buffer };
        }
        Release::Released
    }
    fn pending(&self) -> impl Iterator<Item = (FrameId, &F, Instant)> {
        self.entries.iter().filter_map(|slot| match slot {
            Slot::InFlight {
                id,
                ready,
                deferred: Some(deadline),
                ..
            } => Some((*id, ready, *deadline)),
            _ => None,
        })
    }
    fn complete(
        &mut self,
        id: FrameId,
        now: Instant,
        status: impl FnOnce(&F) -> io::Result<FenceStatus>,
    ) -> Release {
        let Some(index) = self.entries.iter().position(
            |slot| matches!(slot,Slot::InFlight { id:held,deferred:Some(_),.. } if *held==id),
        ) else {
            return Release::NotExported;
        };
        let Slot::InFlight {
            ready,
            deferred: Some(deadline),
            ..
        } = &self.entries[index]
        else {
            unreachable!()
        };
        // Only call for that exact poll-ready fd or timeout. A poll-ready
        // error, premature signal, or expired deadline is terminal.
        if now >= *deadline || !matches!(status(ready), Ok(FenceStatus::Signaled)) {
            self.disable();
            return Release::RetireSession;
        }
        self.finish(index)
    }
    fn abandon(&mut self, id: FrameId) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|slot| matches!(slot,Slot::InFlight{id:held,..}if *held==id))
        else {
            return false;
        };
        let Slot::InFlight { buffer, ready, .. } =
            std::mem::replace(&mut self.entries[index], Slot::Vacant)
        else {
            unreachable!()
        };
        // Consumer completion is uncertain. This releases only transport
        // credit; the BO and its fence remain retained until host teardown.
        // Late completion must never restore a reusable slot.
        self.entries[index] = Slot::Retired {
            _buffer: buffer,
            _ready: Some(ready),
        };
        self.disable();
        true
    }
    fn disable(&mut self) {
        self.disabled = true;
        for slot in &mut self.entries {
            if matches!(slot, Slot::Free { .. }) {
                *slot = Slot::Vacant;
            }
        }
    }
}

/// Export session bound to one producer renderer and verified consumer device.
/// Keep this object through teardown, even after disable, for outstanding BOs.
pub(in crate::linux::browser::offscreen) struct ExportPool {
    slots: Slots<ExportBuffer, OwnedFd>,
    device: ExportDevice,
}
impl ExportPool {
    pub(in crate::linux::browser::offscreen) fn new_seeded(
        device: ExportDevice,
        buffer: ExportBuffer,
    ) -> Self {
        let size = buffer.size();
        let mut slots = Slots::default();
        slots.entries[0] = Slot::Free { size, buffer };
        Self { slots, device }
    }
    /// Caller reserves the corresponding global frame credit first. On Err
    /// no descriptor escaped here; disable export and use RGBA only if the
    /// private canvas remains valid. If a later send is uncertain, retire
    /// the connection without reusing any in-flight slot.
    pub(in crate::linux::browser::offscreen) fn publish(
        &mut self,
        id: FrameId,
        size: Size,
        renderer: &mut GlesRenderer,
        source: &GlesTarget<'_>,
        draw: &CanvasFence,
    ) -> io::Result<Option<Export>> {
        let device = &self.device;
        self.slots.publish(
            id,
            size,
            |size| device.allocate(size.0, size.1),
            |buffer| {
                let publication = device.copy(renderer, source, buffer, draw)?;
                let ready = publication.fence.try_clone()?;
                Ok((publication, ready))
            },
        )
    }
    /// Invoke only for an authenticated transport ACK proving end of consumer
    /// GPU access. The retained producer fence independently verifies that
    /// the producer write itself completed. Do not release global credit on
    /// RetireSession. Wrong IDs never alter slots.
    pub(in crate::linux::browser::offscreen) fn release(
        &mut self,
        id: FrameId,
        now: Instant,
    ) -> Release {
        self.slots
            .release(id, now, |fd| sync_file_status(fd.as_fd()))
    }
    /// Borrow only fences for acknowledged-but-still-active producer writes.
    /// Extend existing compositor pollfds with these, and its deadline with
    /// the earliest pending deadline. No polling while there are no pending ACKs.
    pub(in crate::linux::browser::offscreen) fn pending(
        &self,
    ) -> impl Iterator<Item = (FrameId, &OwnedFd, Instant)> {
        self.slots.pending()
    }
    /// Call only for an exact pending fd reported ready by the reactor, or
    /// for its deadline expiry. Pass false on POLLERR/HUP/NVAL.
    pub(in crate::linux::browser::offscreen) fn complete(
        &mut self,
        id: FrameId,
        now: Instant,
        poll_ok: bool,
    ) -> Release {
        self.slots.complete(id, now, |fd| {
            if poll_ok {
                sync_file_status(fd.as_fd())
            } else {
                Err(io::Error::other("producer fence poll error"))
            }
        })
    }
    /// Permanently retire an exact GPU lease without waiting on either fence.
    /// True permits reclaiming only its global transport credit for RGBA,
    /// not recycling the allocation. Unknown and duplicate abandons are inert.
    pub(in crate::linux::browser::offscreen) fn abandon(&mut self, id: FrameId) -> bool {
        self.slots.abandon(id)
    }
    pub(in crate::linux::browser::offscreen) fn disable(&mut self) {
        self.slots.disable();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn publish(
        p: &mut Slots<u32, bool>,
        id: FrameId,
        size: Size,
        allocated: u32,
    ) -> io::Result<Option<u32>> {
        p.publish(id, size, |_| Ok(allocated), |buffer| Ok((*buffer, true)))
    }
    #[test]
    fn credits_survive_resize_and_wrong_release_never_reuses() {
        let mut p = Slots::default();
        assert_eq!(publish(&mut p, (1, 1), (10, 10), 11).unwrap(), Some(11));
        assert_eq!(publish(&mut p, (1, 2), (10, 10), 12).unwrap(), Some(12));
        assert_eq!(publish(&mut p, (2, 3), (20, 20), 13).unwrap(), None);
        assert_eq!(
            p.release((2, 1), Instant::now(), |_| panic!("wrong generation")),
            Release::NotExported
        );
        assert_eq!(
            p.release((1, 2), Instant::now(), |_| Ok(FenceStatus::Signaled)),
            Release::Released
        );
        assert_eq!(publish(&mut p, (2, 3), (20, 20), 13).unwrap(), Some(13));
        assert_eq!(
            p.release((1, 2), Instant::now(), |_| panic!("duplicate")),
            Release::NotExported
        );
        assert_eq!(publish(&mut p, (2, 4), (20, 20), 14).unwrap(), None);
        assert_eq!(
            p.release((1, 1), Instant::now(), |_| Ok(FenceStatus::Signaled)),
            Release::Released
        );
        assert_eq!(
            p.release((2, 3), Instant::now(), |_| Ok(FenceStatus::Signaled)),
            Release::Released
        );
        assert_eq!(publish(&mut p, (2, 4), (20, 20), 14).unwrap(), Some(13));
    }
    #[test]
    fn active_ready_fence_defers_exact_release_without_reuse() {
        let now = Instant::now();
        let mut p = Slots::default();
        publish(&mut p, (1, 1), (10, 10), 1).unwrap();
        publish(&mut p, (1, 2), (10, 10), 2).unwrap();
        assert_eq!(
            p.release((1, 1), now, |_| Ok(FenceStatus::Active)),
            Release::Deferred
        );
        assert_eq!(
            p.release((1, 1), now + Duration::from_secs(1), |_| panic!(
                "duplicate query"
            )),
            Release::Deferred
        );
        assert_eq!(
            p.pending()
                .map(|(id, _, deadline)| (id, deadline))
                .collect::<Vec<_>>(),
            vec![((1, 1), now + RELEASE_TIMEOUT)]
        );
        assert_eq!(publish(&mut p, (2, 3), (20, 20), 3).unwrap(), None);
        assert_eq!(
            p.complete((2, 1), now, |_| panic!("wrong generation")),
            Release::NotExported
        );
        assert_eq!(
            p.complete((1, 1), now + Duration::from_millis(20), |_| Ok(
                FenceStatus::Signaled
            )),
            Release::Released
        );
        assert!(p.pending().next().is_none());
        assert_eq!(publish(&mut p, (2, 3), (20, 20), 3).unwrap(), Some(3));
    }
    #[test]
    fn failed_or_expired_ready_fence_never_returns_a_credit() {
        let now = Instant::now();
        for (at, status) in [
            (now, Err(io::Error::other("bad sync-file"))),
            (now, Ok(FenceStatus::Active)),
            (now + RELEASE_TIMEOUT, Ok(FenceStatus::Signaled)),
        ] {
            let mut p = Slots::default();
            publish(&mut p, (1, 1), (10, 10), 1).unwrap();
            assert_eq!(
                p.release((1, 1), now, |_| Ok(FenceStatus::Active)),
                Release::Deferred
            );
            assert_eq!(p.complete((1, 1), at, |_| status), Release::RetireSession);
            assert!(publish(&mut p, (1, 2), (10, 10), 2).is_err());
            assert!(matches!(&p.entries[0], Slot::InFlight { id: (1, 1), .. }));
        }
    }
    #[test]
    fn copy_error_retires_allocation_and_prevents_retry() {
        let mut p = Slots::<u32, bool>::default();
        let result: io::Result<Option<()>> = p.publish(
            (1, 1),
            (10, 10),
            |_| Ok(1),
            |_| Err(io::Error::other("copy failed")),
        );
        assert!(result.is_err());
        assert!(matches!(p.entries[0], Slot::Retired { .. }));
        assert!(publish(&mut p, (1, 2), (10, 10), 2).is_err());
        assert_eq!(
            p.release((1, 1), Instant::now(), |_| panic!("no descriptor")),
            Release::NotExported
        );
    }
    #[test]
    fn duplicate_or_regressing_sequence_is_terminal() {
        for id in [(1, 1), (2, 1), (0, 2)] {
            let mut p = Slots::default();
            publish(&mut p, (1, 1), (10, 10), 1).unwrap();
            p.release((1, 1), Instant::now(), |_| Ok(FenceStatus::Signaled));
            assert!(publish(&mut p, id, (10, 10), 2).is_err());
        }
    }
    #[test]
    fn abandon_exact_slot_retains_buffer_fence_and_disables_export() {
        let now = Instant::now();
        let mut p = Slots::default();
        publish(&mut p, (1, 1), (10, 10), 11).unwrap();
        publish(&mut p, (2, 2), (20, 20), 12).unwrap();
        assert!(!p.abandon((2, 1)));
        assert!(!p.disabled);
        assert_eq!(
            p.release((1, 1), now, |_| Ok(FenceStatus::Active)),
            Release::Deferred
        );
        assert!(p.abandon((1, 1)));
        assert!(p.disabled);
        assert!(matches!(
            &p.entries[0],
            Slot::Retired {
                _buffer: 11,
                _ready: Some(true)
            }
        ));
        assert!(p.pending().next().is_none());
        assert!(!p.abandon((1, 1)));
        assert_eq!(
            p.release((1, 1), now, |_| panic!("late ready query")),
            Release::NotExported
        );
        assert_eq!(
            p.complete((1, 1), now, |_| panic!("retired ready query")),
            Release::NotExported
        );
        assert_eq!(
            p.release((2, 2), now, |_| Ok(FenceStatus::Signaled)),
            Release::Released
        );
        assert!(matches!(p.entries[1], Slot::Vacant));
        assert!(publish(&mut p, (2, 3), (20, 20), 13).is_err());
    }
    #[test]
    fn disabling_never_discards_leases() {
        let mut p = Slots::default();
        publish(&mut p, (4, 10), (10, 10), 1).unwrap();
        p.disable();
        assert!(publish(&mut p, (5, 11), (20, 20), 2).is_err());
        assert!(matches!(&p.entries[0], Slot::InFlight { id: (4, 10), .. }));
        assert_eq!(
            p.release((4, 10), Instant::now(), |_| Ok(FenceStatus::Signaled)),
            Release::Released
        );
        assert!(publish(&mut p, (5, 11), (20, 20), 2).is_err());
    }
}
