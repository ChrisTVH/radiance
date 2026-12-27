//! Bound outstanding frame publications independently of viewport generations.
use std::io;

const MAX_OUTSTANDING: usize = 2;

#[derive(Default)]
pub(in super::super) struct FrameCredits {
    generation: u64,
    seq: u64,
    outstanding: [Option<(u64, u64)>; MAX_OUTSTANDING],
    pending: bool,
}

impl FrameCredits {
    /// Zero denotes local fixtures which consume frames directly, without IPC.
    pub(in super::super) fn advance(&mut self, generation: u64) -> bool {
        if generation <= self.generation {
            return false;
        }
        self.generation = generation;
        self.pending = true;
        true
    }

    pub(in super::super) fn release(&mut self, generation: u64, seq: u64) -> bool {
        for credit in &mut self.outstanding {
            if *credit == Some((generation, seq)) {
                *credit = None;
                return self.pending;
            }
        }
        false
    }

    pub(in super::super) fn mark_pending(&mut self) {
        self.pending = true;
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending
    }

    /// Reserve a credit before readback, leaving the latest canvas pending
    /// when there are no slots.
    pub(super) fn reserve(&mut self) -> io::Result<Option<(u64, u64)>> {
        let slot = if self.generation == 0 {
            None
        } else {
            match self.outstanding.iter_mut().find(|slot| slot.is_none()) {
                Some(slot) => Some(slot),
                None => return Ok(None),
            }
        };
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| io::Error::other("browser frame sequence exhausted"))?;
        let frame = (self.generation, self.seq);
        if let Some(slot) = slot {
            *slot = Some(frame);
        }
        self.pending = false;
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_slots_survive_generation_change_and_release_once() {
        let mut state = FrameCredits::default();
        assert!(state.advance(1));
        let first = state.reserve().unwrap().unwrap();
        let second = state.reserve().unwrap().unwrap();
        state.mark_pending();
        assert!(state.reserve().unwrap().is_none());
        assert!(state.advance(2));
        assert!(state.reserve().unwrap().is_none());
        assert!(state.release(first.0, first.1));
        let resumed = state.reserve().unwrap().unwrap();
        assert_eq!(resumed, (2, second.1 + 1));
        state.mark_pending();
        assert!(!state.release(first.0, first.1));
        assert!(!state.release(resumed.0 - 1, resumed.1));
        assert!(state.reserve().unwrap().is_none());
        assert!(state.release(second.0, second.1));
        assert!(state.reserve().unwrap().is_some());
        assert!(!state.is_pending());
        assert!(!state.advance(2));
        assert!(!state.advance(1));
    }

    #[test]
    fn local_consumers_require_no_release() {
        let mut state = FrameCredits::default();
        for seq in 1..=10 {
            state.mark_pending();
            assert_eq!(state.reserve().unwrap(), Some((0, seq)));
            assert!(!state.is_pending());
        }
    }
}
