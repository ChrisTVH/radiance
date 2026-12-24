mod editor;
mod projection;
mod queue;
pub(crate) mod time;
use super::*;
use crate::profile::scheduled::{self, Scheduled};
use schedule_time::Recurrence;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScheduledIssue {
    InvalidTime,
    Storage,
}

pub(super) fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// Reconcile admitted rows on restart without replaying a completed occurrence.
pub(super) fn reconcile_scheduled(
    items: &mut Vec<Scheduled>,
    entries: &[Entry],
    next_id: &mut u64,
) {
    let now = now_seconds();
    for index in (0..items.len()).rev() {
        let item = &items[index];
        if item.launched && entries.iter().any(|entry| entry.transfer.id().0 == item.id) {
            complete_job(items, index, next_id, now);
        }
    }
    items.sort_unstable_by_key(|job| (job.when, job.id));
}

fn complete_job(items: &mut Vec<Scheduled>, index: usize, next_id: &mut u64, now: u64) {
    let job = &mut items[index];
    if job.recurrence == Recurrence::Once {
        items.remove(index);
    } else if *next_id != u64::MAX
        && let Some(when) = schedule_time::next_occurrence(job.when, now, job.recurrence)
    {
        job.id = *next_id;
        job.when = when;
        job.launched = false;
        // A recurring URL may serve a different filename for its next edition.
        job.name_probe = None;
        *next_id += 1;
    }
    // An unresolvable recurrence remains visible as needing intervention.
}

#[cfg(test)]
#[path = "tests/editor.rs"]
mod editor_tests;
#[cfg(test)]
#[path = "tests/name_probe.rs"]
mod name_probe_tests;
#[cfg(test)]
#[path = "tests/projection.rs"]
mod projection_tests;
#[cfg(test)]
#[path = "tests/queue.rs"]
mod tests;
