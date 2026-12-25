use crate::runtime::Diagnostic;
use radiance_desktop::{ConnectionPhase, ConnectionProgress, MAX_CONNECTIONS};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(2);
const MIN_SAMPLE: Duration = Duration::from_millis(250);
const MAX_SAMPLES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LaneSample {
    pub progress: ConnectionProgress,
    pub previous_attempt: bool,
}

#[derive(Debug, Default)]
pub struct Telemetry {
    pub checkpoint: Option<u64>,
    pub diagnostic: Option<Diagnostic>,
    /// Evidence about the retained partial, independent of the last attempt's error.
    pub retained_without_validator: bool,
    pub restarted: bool,
    pub started: Option<Instant>,
    pub verification: Option<(u64, u64)>,
    pub segmented: bool,
    pub assembling: bool,
    pub connections: u8,
    previous_connections: u8,
    lanes: Vec<ConnectionProgress>,
    previous_lanes: [Option<ConnectionProgress>; MAX_CONNECTIONS],
    pub network_received: Option<u64>,
    samples: VecDeque<(Instant, u64)>,
}

impl Telemetry {
    pub fn restored(checkpoint: Option<u64>, diagnostic: Option<Diagnostic>) -> Self {
        Self {
            checkpoint,
            diagnostic,
            ..Self::default()
        }
    }

    pub fn restart(&mut self) {
        self.checkpoint = None;
        self.segmented = false;
        self.assembling = false;
        self.verification = None;
        self.samples.clear();
        self.network_received = None;
        self.lanes.clear();
        self.previous_lanes.fill(None);
        self.previous_connections = 0;
        self.restarted = true;
        self.retained_without_validator = false;
    }

    pub fn start_attempt(&mut self) {
        self.started = Some(Instant::now());
        self.assembling = false;
        self.verification = None;
        self.previous_connections = self.display_connections();
        self.connections = 0;
        self.diagnostic = None;
        for lane in self.lanes.drain(..) {
            self.previous_lanes[usize::from(lane.index - 1)] = Some(lane);
        }
        self.network_received = None;
        self.samples.clear();
    }

    /// Capacity is announced by the engine, not inferred from whichever
    /// lanes happen to have samples. Keep the last confirmed capacity while
    /// the next attempt negotiates, then accept its capacity even if smaller.
    pub(crate) fn set_connections(&mut self, active: u8) {
        if active == 1 && self.connections > 1 {
            // Failed opening cohort: switch from range telemetry back to
            // the single admitted stream's durable offset and speed samples.
            self.lanes.clear();
            self.previous_lanes.fill(None);
            self.previous_connections = 0;
            self.network_received = None;
            self.samples.clear();
        }
        self.connections = active;
    }

    pub(crate) fn display_connections(&self) -> u8 {
        if self.connections != 0 && usize::from(self.connections) <= MAX_CONNECTIONS {
            self.connections
        } else {
            self.previous_connections
        }
    }

    pub(crate) fn display_lanes(&self) -> [Option<LaneSample>; MAX_CONNECTIONS] {
        let mut shown = self.previous_lanes.map(|sample| {
            sample.map(|progress| LaneSample {
                progress,
                previous_attempt: true,
            })
        });
        for &progress in &self.lanes {
            shown[usize::from(progress.index - 1)] = Some(LaneSample {
                progress,
                previous_attempt: false,
            });
        }
        shown
    }

    pub fn note_lane(&mut self, next: ConnectionProgress) {
        if next.index == 0
            || usize::from(next.index) > MAX_CONNECTIONS
            || next.start >= next.end
            || next.received > next.end - next.start
        {
            return;
        }
        match self
            .lanes
            .binary_search_by_key(&next.index, |lane| lane.index)
        {
            Ok(index) => {
                let previous = self.lanes[index];
                if (next.start < previous.start
                    && !(self.segmented
                        && matches!(
                            previous.phase,
                            ConnectionPhase::Saved | ConnectionPhase::Failed
                        )))
                    || (next.start == previous.start
                        && (next.end != previous.end
                            || next.received < previous.received
                            || (matches!(
                                previous.phase,
                                ConnectionPhase::Saved | ConnectionPhase::Failed
                            ) && next.phase != previous.phase)
                            || (previous.phase == ConnectionPhase::Buffered
                                && next.phase == ConnectionPhase::Receiving)))
                {
                    return;
                }
                self.lanes[index] = next;
            }
            Err(index) => self.lanes.insert(index, next),
        }
    }

    pub fn note_network(&mut self, now: Instant, received: u64, total: Option<u64>) {
        if total.is_some_and(|total| received > total)
            || self
                .checkpoint
                .is_some_and(|checkpoint| received < checkpoint)
            || self.network_received.is_some_and(|old| received <= old)
        {
            return;
        }
        if self.network_received.is_none() {
            // Written-byte fallback samples are timestamped on the UI thread.
            // Start a fresh estimate on the producer's network timeline.
            self.samples.clear();
        }
        self.network_received = Some(received);
        self.sample(now, received);
    }

    pub fn display_received(&self, written: u64, active: bool) -> u64 {
        let written = written.max(self.checkpoint.unwrap_or(0));
        if active {
            written.max(self.network_received.unwrap_or(0))
        } else {
            written
        }
    }

    pub fn sample(&mut self, now: Instant, received: u64) {
        if self.samples.back().is_some_and(|&(last, bytes)| {
            now.saturating_duration_since(last) > WINDOW || received < bytes
        }) {
            self.samples.clear();
        }
        if self.samples.back().is_some_and(|&(last, _)| now <= last) {
            return;
        }
        self.samples.push_back((now, received));
        while self.samples.len() > MAX_SAMPLES
            || self
                .samples
                .front()
                .is_some_and(|&(first, _)| now.saturating_duration_since(first) > WINDOW)
        {
            self.samples.pop_front();
        }
    }

    pub fn speed(&self, now: Instant) -> Option<u64> {
        let &(start, first) = self.samples.front()?;
        let &(end, last) = self.samples.back()?;
        if now.saturating_duration_since(end) >= WINDOW {
            return None;
        }
        let elapsed = end.checked_duration_since(start)?;
        let delta = last.checked_sub(first)?;
        if elapsed < MIN_SAMPLE || delta == 0 {
            return None;
        }
        u64::try_from(u128::from(delta) * 1_000_000_000 / elapsed.as_nanos())
            .ok()
            .filter(|&value| value > 0)
    }

    pub(crate) fn speed_expires_at(&self, now: Instant) -> Option<Instant> {
        self.speed(now)?;
        self.samples.back()?.0.checked_add(WINDOW)
    }

    pub fn estimates(
        &self,
        now: Instant,
        received: u64,
        total: Option<u64>,
    ) -> (Option<u64>, Option<Duration>) {
        let Some(speed) = self.speed(now) else {
            return (None, None);
        };
        let time = total
            .and_then(|total| total.checked_sub(received))
            .filter(|&left| left > 0)
            .map(|left| Duration::from_secs(left.div_ceil(speed)));
        (Some(speed), time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falling_back_to_admitted_stream_rebases_parallel_telemetry() {
        let mut telemetry = Telemetry::default();
        telemetry.set_connections(4);
        telemetry.checkpoint = Some(10);
        telemetry.note_lane(ConnectionProgress {
            index: 2,
            start: 10,
            end: 20,
            received: 5,
            phase: ConnectionPhase::Receiving,
        });
        telemetry.note_network(Instant::now(), 15, Some(100));
        assert_eq!(telemetry.display_received(10, true), 15);
        telemetry.set_connections(1);
        assert_eq!(telemetry.display_connections(), 1);
        assert!(telemetry.display_lanes().iter().all(Option::is_none));
        assert_eq!(telemetry.display_received(10, true), 10);
        assert_eq!(telemetry.checkpoint, Some(10));
        assert!(telemetry.network_received.is_none());
    }

    #[test]
    fn reused_lanes_ignore_stale_samples_and_reset_on_a_new_attempt() {
        let mut telemetry = Telemetry::default();
        let lane = ConnectionProgress {
            index: 2,
            start: 20,
            end: 40,
            received: 12,
            phase: ConnectionPhase::Receiving,
        };
        telemetry.note_lane(lane);
        telemetry.note_lane(ConnectionProgress {
            index: 1,
            start: 0,
            end: 20,
            received: 20,
            phase: ConnectionPhase::Saved,
        });
        telemetry.note_lane(ConnectionProgress {
            start: 40,
            end: 60,
            received: 0,
            ..lane
        });
        telemetry.note_lane(ConnectionProgress {
            received: 20,
            phase: ConnectionPhase::Buffered,
            ..lane
        });
        assert_eq!(
            telemetry
                .lanes
                .iter()
                .map(|lane| lane.index)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(telemetry.lanes[1].start, 40);
        assert_eq!(telemetry.lanes[1].received, 0);
        telemetry.connections = 4;
        assert_eq!(telemetry.display_connections(), 4);
        telemetry.start_attempt();
        assert_eq!(telemetry.display_connections(), 4);
        telemetry.connections = 2;
        assert_eq!(telemetry.display_connections(), 2);
        assert!(telemetry.lanes.is_empty());
        let shown = telemetry.display_lanes();
        assert!(shown[0].unwrap().previous_attempt && shown[1].unwrap().previous_attempt);
        assert!(shown[2].is_none() && shown[3].is_none());
        // A replacement starts collecting fresh telemetry at the durable offset,
        // which can be earlier than a range in the abandoned attempt.
        telemetry.note_lane(lane);
        let shown = telemetry.display_lanes();
        assert_eq!(
            shown[1],
            Some(LaneSample {
                progress: lane,
                previous_attempt: false
            })
        );
        assert!(shown[0].unwrap().previous_attempt);
        telemetry.restart();
        assert!(
            telemetry
                .display_lanes()
                .into_iter()
                .all(|slot| slot.is_none())
        );
    }

    #[test]
    fn restored_progress_does_not_invent_connection_samples() {
        let mut telemetry = Telemetry::restored(Some(12), None);
        telemetry.note_lane(ConnectionProgress {
            index: MAX_CONNECTIONS as u8 + 1,
            start: 0,
            end: 5,
            received: 3,
            phase: ConnectionPhase::Receiving,
        });
        assert_eq!(telemetry.display_connections(), 0);
        assert!(
            telemetry
                .display_lanes()
                .into_iter()
                .all(|slot| slot.is_none())
        );
        assert_eq!(telemetry.checkpoint, Some(12));
    }

    #[test]
    fn admitted_capacity_can_reduce_and_keeps_last_samples_during_negotiation() {
        let mut telemetry = Telemetry::default();
        telemetry.start_attempt();
        assert_eq!(telemetry.display_connections(), 0);
        for count in [1, 2, 3, 4, 5, 6, 8, 16, 24, MAX_CONNECTIONS as u8] {
            telemetry.connections = count;
            assert_eq!(telemetry.display_connections(), count);
        }
        telemetry.note_lane(ConnectionProgress {
            index: MAX_CONNECTIONS as u8,
            start: 200,
            end: 240,
            received: 21,
            phase: ConnectionPhase::Receiving,
        });
        telemetry.start_attempt();
        assert_eq!(telemetry.display_connections(), MAX_CONNECTIONS as u8);
        let last = telemetry.display_lanes()[MAX_CONNECTIONS - 1].unwrap();
        assert!(last.previous_attempt);
        assert_eq!(last.progress.received, 21);
        telemetry.connections = 1;
        assert_eq!(telemetry.display_connections(), 1);
    }

    #[test]
    fn buffered_network_progress_only_counts_while_receiving() {
        let now = Instant::now();
        let mut telemetry = Telemetry::restored(Some(10), None);
        telemetry.note_network(now, 17, Some(25));
        telemetry.note_network(now + Duration::from_millis(10), 12, Some(25));
        telemetry.note_network(now + Duration::from_millis(20), 26, Some(25));
        assert_eq!(telemetry.display_received(12, true), 17);
        assert_eq!(telemetry.display_received(12, false), 12);
        telemetry.start_attempt();
        assert_eq!(telemetry.display_received(10, true), 10);
    }

    #[test]
    fn producer_samples_replace_the_written_byte_estimate() {
        let start = Instant::now();
        let second = start + Duration::from_millis(500);
        let delivery = start + Duration::from_secs(1);
        let mut metrics = Telemetry::restored(Some(10), None);
        metrics.sample(delivery, 10);

        metrics.note_network(start, 14, Some(25));
        metrics.note_network(second, 18, Some(25));
        assert_eq!(metrics.speed(delivery), Some(8));
        assert_eq!(metrics.speed_expires_at(delivery), Some(second + WINDOW));
        assert_eq!(metrics.speed_expires_at(second + WINDOW), None);
        assert_eq!(metrics.checkpoint, Some(10));
    }

    #[test]
    fn a_new_attempt_drops_the_old_warning_but_preserves_the_checkpoint() {
        let mut telemetry = Telemetry::restored(Some(123), Some(Diagnostic::ConnectionInterrupted));
        telemetry.start_attempt();
        assert_eq!(telemetry.diagnostic, None);
        assert_eq!(telemetry.checkpoint, Some(123));
    }

    #[test]
    fn estimates_speed_from_bytes_in_this_attempt_only() {
        let start = Instant::now();
        let mut metrics = Telemetry {
            checkpoint: Some(30_000),
            ..Telemetry::default()
        };
        metrics.sample(start, 30_000);
        metrics.sample(start + Duration::from_millis(100), 30_100);
        assert_eq!(metrics.speed(start + Duration::from_millis(100)), None);
        let after = start + Duration::from_secs(1);
        metrics.sample(after, 31_000);
        assert_eq!(
            metrics.estimates(after, 31_000, Some(32_001)),
            (Some(1_000), Some(Duration::from_secs(2)))
        );
        assert_eq!(metrics.estimates(after, 31_000, None), (Some(1_000), None));
        assert_eq!(
            metrics.estimates(after + WINDOW, 31_000, Some(32_001)),
            (None, None)
        );
        metrics.start_attempt();
        metrics.sample(after + WINDOW, 30_200);
        assert_eq!(metrics.speed(after + WINDOW), None);
        assert_eq!(metrics.checkpoint, Some(30_000));
    }

    #[test]
    fn long_stalls_and_rebases_do_not_inflate_speed() {
        let start = Instant::now();
        let mut metrics = Telemetry::default();
        metrics.sample(start, 100);
        metrics.sample(start + Duration::from_secs(3), 150);
        assert_eq!(metrics.speed(start + Duration::from_secs(3)), None);
        metrics.sample(start + Duration::from_secs(4), 200);
        assert_eq!(metrics.speed(start + Duration::from_secs(4)), Some(50));
        metrics.sample(start + Duration::from_secs(5), 120);
        assert_eq!(metrics.speed(start + Duration::from_secs(5)), None);
    }
}
