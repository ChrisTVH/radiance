use super::{Event, Notice};
use std::time::{Duration, Instant};

// Lane samples from different connections arrive independently. Publish them
// with a shared cadence so the history and details do not redraw per socket.
#[derive(Default)]
pub(crate) struct NoticeBatcher {
    pending: Vec<Notice>,
    last_sample_batch: Option<Instant>,
}

impl NoticeBatcher {
    pub(super) const INTERVAL: Duration = Duration::from_millis(125);
    const MAX_PENDING: usize = 256;

    pub fn push(&mut self, notice: Notice, now: Instant) -> Option<Vec<Notice>> {
        let sampled = is_visual_sample(&notice);
        // A prefix percentage is display-only. Retain the last sample of a
        // contiguous run for the same total, without crossing control notices.
        if let (
            Some(Notice::VerifyingPrefix {
                matched: old,
                total,
            }),
            Notice::VerifyingPrefix {
                matched,
                total: next_total,
            },
        ) = (self.pending.last_mut(), &notice)
            && total == next_total
            && *old <= *matched
        {
            *old = *matched;
        } else {
            self.pending.push(notice);
        }
        if !sampled
            || self.pending.len() >= Self::MAX_PENDING
            || self
                .last_sample_batch
                .is_none_or(|last| now.saturating_duration_since(last) >= Self::INTERVAL)
        {
            self.flush(now)
        } else {
            None
        }
    }

    pub fn flush(&mut self, now: Instant) -> Option<Vec<Notice>> {
        if self.pending.is_empty() {
            return None;
        }
        if self.pending.iter().any(is_visual_sample) {
            self.last_sample_batch = Some(now);
        }
        Some(std::mem::take(&mut self.pending))
    }
}

fn is_visual_sample(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::ConnectionProgress(_)
            | Notice::NetworkProgress { .. }
            | Notice::Checkpoint(_)
            | Notice::Event(Event::Progress { .. })
            | Notice::VerifyingPrefix { .. }
    )
}
