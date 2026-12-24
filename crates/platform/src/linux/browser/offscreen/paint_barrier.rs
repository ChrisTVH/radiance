//! A painted GTK layout precedes a forced xdg configure on the same
//! Wayland connection. Its ACK and subsequent root commit order the paint
//! without blocking either event loop.
use smithay::utils::Serial;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

enum Stage<R> {
    Paint,
    Root,
    Ack { root: R, serial: Serial },
    Commit { root: R },
}

pub(super) struct PaintBarrier<R> {
    request: Option<(u64, Stage<R>)>,
    deadline: Option<Instant>,
}

impl<R: Eq> Default for PaintBarrier<R> {
    fn default() -> Self {
        Self {
            request: None,
            deadline: None,
        }
    }
}

impl<R: Eq> PaintBarrier<R> {
    pub(super) fn start(&mut self, generation: u64, visible: bool, now: Instant) {
        self.request = Some((generation, Stage::Paint));
        self.deadline = visible.then_some(now + TIMEOUT);
    }

    pub(super) fn cancel(&mut self) {
        self.request = None;
        self.deadline = None;
    }

    pub(super) fn visibility(&mut self, visible: bool, now: Instant) {
        if !visible {
            self.deadline = None;
        } else if self.request.is_some() && self.deadline.is_none() {
            self.deadline = Some(now + TIMEOUT);
        }
    }

    pub(super) fn blocked(&self) -> bool {
        self.request.is_some()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }

    pub(super) fn painted(&mut self, generation: u64) {
        if let Some((current, stage)) = &mut self.request
            && *current == generation
            && matches!(stage, Stage::Paint)
        {
            *stage = Stage::Root;
        }
    }

    pub(super) fn needs_root(&self) -> bool {
        matches!(self.request, Some((_, Stage::Root)))
    }

    pub(super) fn fence(&mut self, root: R, serial: Serial) {
        if let Some((_, stage @ Stage::Root)) = &mut self.request {
            *stage = Stage::Ack { root, serial };
        }
    }

    pub(super) fn ack(&mut self, root: &R, serial: Serial) {
        let Some((_, stage)) = &mut self.request else {
            return;
        };
        if matches!(stage, Stage::Ack { root: expected, serial: fence }
            if expected == root && serial.is_no_older_than(fence))
        {
            let Stage::Ack { root, .. } = std::mem::replace(stage, Stage::Paint) else {
                unreachable!()
            };
            *stage = Stage::Commit { root };
        }
    }

    pub(super) fn commit(&mut self, root: &R) {
        if matches!(&self.request, Some((_, Stage::Commit { root: expected })) if expected == root)
        {
            self.cancel();
        }
    }

    pub(super) fn destroyed(&mut self, root: &R) {
        // A replacement toplevel requires a fresh paint, not the old root's
        // ACK. A still-visible request remains subject to the watchdog.
        if let Some((_, stage)) = &mut self.request
            && matches!(stage, Stage::Ack { root: expected, .. } | Stage::Commit { root: expected } if expected == root)
        {
            *stage = Stage::Paint;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_serial_generation_and_commit_are_required_in_order() {
        let now = Instant::now();
        let mut fence = PaintBarrier::default();
        fence.start(3, true, now);
        fence.painted(2);
        assert!(!fence.needs_root());
        fence.painted(3);
        assert!(fence.needs_root());
        fence.fence(7, Serial::from(u32::MAX - 1));
        fence.commit(&7);
        fence.ack(&9, Serial::from(u32::MAX));
        fence.commit(&9);
        fence.ack(&7, Serial::from(u32::MAX - 2));
        fence.commit(&7);
        assert!(fence.blocked());
        // GTK may coalesce configure events and ACK a later serial, including wrap.
        fence.ack(&7, Serial::from(1));
        fence.commit(&9);
        assert!(fence.blocked());
        fence.commit(&7);
        assert!(!fence.blocked());
        assert!(fence.deadline().is_none());
    }

    #[test]
    fn teardown_coalesced_generations_and_hidden_watchdog() {
        let now = Instant::now();
        let mut fence = PaintBarrier::default();
        fence.start(1, true, now);
        fence.painted(1);
        fence.fence(5, Serial::from(10));
        fence.ack(&5, Serial::from(10));
        fence.destroyed(&5);
        fence.commit(&5);
        assert!(fence.blocked());
        assert!(!fence.needs_root());
        fence.visibility(false, now + TIMEOUT);
        assert!(!fence.expired(now + TIMEOUT * 3));
        fence.start(2, false, now + TIMEOUT);
        fence.painted(1);
        assert!(!fence.needs_root());
        fence.visibility(true, now + TIMEOUT * 3);
        assert!(!fence.expired(now + TIMEOUT * 3));
        assert!(fence.expired(now + TIMEOUT * 4));
        fence.painted(2);
        fence.fence(6, Serial::from(11));
        fence.ack(&5, Serial::from(10));
        fence.commit(&5);
        assert!(fence.blocked());
        fence.ack(&6, Serial::from(11));
        fence.commit(&6);
        assert!(!fence.blocked());
        fence.start(3, true, now);
        fence.cancel();
        assert!(!fence.expired(now + TIMEOUT));
    }
}
