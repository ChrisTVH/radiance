//! Bounded HTTP ranges, keeping one contiguous on-disk checkpoint.

mod prefix;

pub(crate) use prefix::PrefixRanges;

use super::{
    ConnectionControl, ConnectionPhase, ConnectionProgress, MAX_CONNECTIONS, MeteredResponse,
    TransferOptions, TransferUpdate, emit_quota_warning, is_quota_error,
    resume::{CHECKPOINT_BYTES, check_stop, checked_response, copy_checkpointed},
};
use radiance_http::{Error as HttpError, RangeClient};
use radiance_storage::RecoverablePartial;
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    sync::{atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(130);
const STARTING_CONNECTIONS: usize = 4;

struct Window {
    capacity: usize,
    ceiling: usize,
    successes: usize,
}

impl Window {
    fn new(ceiling: usize) -> Self {
        Self {
            capacity: ceiling.min(STARTING_CONNECTIONS),
            ceiling,
            successes: 0,
        }
    }

    fn bytes(&self) -> u64 {
        CHECKPOINT_BYTES * self.capacity as u64
    }

    fn completed(&mut self, available: usize) -> bool {
        let ceiling = self.ceiling.min(available);
        if self.capacity >= ceiling {
            return false;
        }
        self.successes += 1;
        if self.successes < self.capacity {
            return false;
        }
        self.capacity = (self.capacity * 2).min(ceiling);
        self.successes = 0;
        true
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Span {
    pub(super) start: u64,
    pub(super) end: u64,
}

impl Span {
    fn next(start: u64, limit: u64) -> Self {
        Self {
            start,
            end: limit.min(start.saturating_add(CHECKPOINT_BYTES)),
        }
    }

    pub(super) fn len(self) -> u64 {
        self.end - self.start
    }
}

enum RangeEvent {
    Sample(usize, Span, u64),
    Done(usize, Span, u64, io::Result<Vec<u8>>),
}

struct Telemetry {
    lanes: [Option<ConnectionProgress>; MAX_CONNECTIONS],
    received: u64,
}

impl Telemetry {
    fn report(
        &mut self,
        id: usize,
        span: Span,
        received: u64,
        phase: ConnectionPhase,
        notify: &mut impl FnMut(TransferUpdate<'_>),
    ) {
        let lane = &mut self.lanes[id];
        let last = lane.filter(|last| last.start == span.start && last.end == span.end);
        // Each span is assigned exactly once. Its samples contribute only the
        // increase over the previous sample, not another copy when saved.
        let delta = received - last.map_or(0, |last| last.received);
        let progress = ConnectionProgress {
            index: (id + 1) as u8,
            start: span.start,
            end: span.end,
            received,
            phase,
        };
        if *lane != Some(progress) {
            *lane = Some(progress);
            notify(TransferUpdate::ConnectionProgress(progress));
        }
        if delta != 0 {
            self.received += delta;
            notify(TransferUpdate::NetworkProgress(self.received));
        }
    }

    fn saved(&mut self, durable: u64, notify: &mut impl FnMut(TransferUpdate<'_>)) {
        for progress in self.lanes.iter_mut().flatten() {
            if progress.phase == ConnectionPhase::Buffered && progress.end <= durable {
                progress.phase = ConnectionPhase::Saved;
                notify(TransferUpdate::ConnectionProgress(*progress));
            }
        }
    }
}

pub(crate) fn copy_eligible(
    initial: MeteredResponse<'_>,
    mut part: RecoverablePartial,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    let total = part.total();
    let start = part.offset();
    // The first range is a single capability probe. Never open an idle
    // connection when fewer independent ranges remain than the ceiling.
    let remaining_ranges = (total - start).div_ceil(CHECKPOINT_BYTES).saturating_sub(1);
    let ceiling = remaining_ranges.min(u64::from(options.limit.get())) as usize;
    if ceiling < 2 || !options.connection.can_cover(total - start) {
        // A single stream can checkpoint precisely at the remaining quota,
        // including a prefix shorter than the first complete range.
        return copy_checkpointed(initial, part, stop, options, notify);
    }
    let mut window = Window::new(ceiling);
    let url = part.url().to_owned();
    let etag = part.etag().to_owned();
    let context = RangeContext {
        control: &options.connection,
        url: &url,
        etag: &etag,
        total,
        stop,
    };
    // Share one connection pool across the probe and all workers. Building a
    // blocking HTTP client per lane starts redundant runtimes even for an
    // origin that ultimately supports only the original stream.
    let client = match RangeClient::with_browser_context(
        &options.user_agent,
        options.credentials.as_ref(),
        &options.proxy,
        options.browser_context.as_ref(),
    ) {
        Ok(client) => client,
        Err(_) => return copy_checkpointed(initial, part, stop, options, notify),
    };

    notify(TransferUpdate::Progress {
        received: start,
        total: Some(total),
    });
    // Prove that an exact bounded range works before opening several requests.
    // Keep the original validated stream for origins that do not support this.
    let probe = Span::next(start, total);
    let first = context.fetch(&client, probe, |_| emit_quota_warning(options, notify));
    emit_quota_warning(options, notify);
    let first = match first {
        Ok(bytes) => bytes,
        Err(error) if admission_can_fall_back(&error, stop) => {
            return fallback_initial(initial, part, &[], error, stop, options, notify);
        }
        Err(error) => return Err(error),
    };
    // Keep the admitted connection until a full opening cohort succeeds.
    // Reserve its socket within the configured ceiling, and retain only the
    // contiguous committed bytes needed to align that same stream on fallback.
    let mut original = Some(initial);
    let opening_capacity = window.capacity.min(usize::from(options.limit.get()) - 1);
    check_stop(stop)?;
    notify(TransferUpdate::Connections(window.capacity as u8));
    let mut telemetry = Telemetry {
        received: start,
        lanes: [None; MAX_CONNECTIONS],
    };
    telemetry.report(0, probe, probe.len(), ConnectionPhase::Buffered, notify);
    let durable = commit(&mut part, probe, &first, total, notify)?;
    telemetry.saved(durable, notify);
    let mut original_prefix = vec![first];

    let parallel = thread::scope(|scope| -> io::Result<()> {
        let (results, received) = mpsc::channel();
        let mut workers = Vec::with_capacity(ceiling);
        for id in 0..ceiling {
            let client = &client;
            let (task, work) = mpsc::channel::<Span>();
            let results = results.clone();
            let context = &context;
            thread::Builder::new()
                .name("radiance-range".into())
                .spawn_scoped(scope, move || {
                    while let Ok(span) = work.recv() {
                        let mut received = 0;
                        let mut last_sample: Option<Instant> = None;
                        let result = context.fetch(client, span, |count| {
                            received = count;
                            if last_sample.is_none_or(|last| last.elapsed() >= SAMPLE_INTERVAL) {
                                let _ = results.send(RangeEvent::Sample(id, span, received));
                                last_sample = Some(Instant::now());
                            }
                        });
                        if results
                            .send(RangeEvent::Done(id, span, received, result))
                            .is_err()
                        {
                            break;
                        }
                    }
                })?;
            workers.push((false, task));
        }
        drop(results);
        let mut completed = BTreeMap::<u64, (Span, Vec<u8>)>::new();
        let mut written = probe.end;
        let mut planned = written;
        let mut failure = None;
        let mut opening_started = false;

        while written < total {
            if let Err(error) = check_stop(stop) {
                failure = Some(error);
            }
            let opening = original.is_some();
            if failure.is_none() && (!opening || !opening_started) {
                // Reassign a free client while there is room in the sliding
                // window. A slow early span cannot cause unbounded buffering.
                let limit = total.min(written.saturating_add(window.bytes()));
                let capacity = if opening {
                    opening_capacity
                } else {
                    window.capacity
                };
                for (id, (busy, task)) in workers.iter_mut().take(capacity).enumerate() {
                    if !*busy && planned < limit {
                        let span = Span::next(planned, limit);
                        task.send(span)
                            .map_err(|_| io::Error::other("range worker stopped"))?;
                        telemetry.report(id, span, 0, ConnectionPhase::Receiving, notify);
                        *busy = true;
                        planned = span.end;
                    }
                }
                opening_started = true;
            }
            let active = workers.iter().filter(|(busy, _)| *busy).count() as u8;
            if active == 0 {
                return Err(
                    failure.unwrap_or_else(|| io::Error::other("range window did not advance"))
                );
            }
            let (id, span, count, result) = match received
                .recv()
                .map_err(|_| io::Error::other("range workers stopped"))?
            {
                RangeEvent::Sample(id, span, count) => {
                    emit_quota_warning(options, notify);
                    telemetry.report(id, span, count, ConnectionPhase::Receiving, notify);
                    continue;
                }
                RangeEvent::Done(id, span, count, result) => (id, span, count, result),
            };
            workers[id].0 = false;
            emit_quota_warning(options, notify);
            match result {
                Ok(bytes) => {
                    telemetry.report(id, span, count, ConnectionPhase::Buffered, notify);
                    completed.insert(span.start, (span, bytes));
                    let queued = (total - planned).div_ceil(CHECKPOINT_BYTES);
                    let in_flight = workers.iter().filter(|(busy, _)| *busy).count();
                    let available = queued.min(ceiling as u64) as usize + in_flight;
                    if failure.is_none() && window.completed(available) {
                        notify(TransferUpdate::Connections(window.capacity as u8));
                    }
                }
                Err(error) => {
                    telemetry.report(id, span, count, ConnectionPhase::Failed, notify);
                    if failure
                        .as_ref()
                        .is_none_or(|previous| priority(&error) > priority(previous))
                    {
                        failure = Some(error);
                    }
                }
            }
            // If the user stopped while a range was in flight, keep only the
            // bytes already committed before that stop.
            if let Err(error) = check_stop(stop) {
                failure = Some(error);
                continue;
            }
            while let Some((span, bytes)) = completed.remove(&written) {
                check_stop(stop)?;
                let durable = commit(&mut part, span, &bytes, total, notify)?;
                telemetry.saved(durable, notify);
                written = span.end;
                if original.is_some() {
                    original_prefix.push(bytes);
                }
            }
            if original.is_some()
                && failure.is_none()
                && written == planned
                && workers.iter().all(|(busy, _)| !*busy)
            {
                // Every request in the first cohort completed with the
                // validated representation. Only now retire the original.
                drop(original.take());
                original_prefix.clear();
            }
        }
        Ok(())
    });
    if let Err(error) = parallel {
        if let Some(original) = original
            && admission_can_fall_back(&error, stop)
        {
            return fallback_initial(
                original,
                part,
                &original_prefix,
                error,
                stop,
                options,
                notify,
            );
        }
        return Err(error);
    }
    drop(original);
    check_stop(stop)?;
    super::resume::apply_remote_modified(&part, options)?;
    part.publish()?;
    telemetry.saved(total, notify);
    Ok(total)
}

/// A rejected extra request cannot revoke an already admitted response. No
/// fresh GET is made. Compare its prefix with committed range bytes before
/// consuming the remainder; never splice two inconsistent representations.
fn fallback_initial(
    mut initial: MeteredResponse<'_>,
    part: RecoverablePartial,
    prefix: &[Vec<u8>],
    reason: io::Error,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    let result = (|| {
        check_stop(stop)?;
        notify(TransferUpdate::Connections(1));
        let mut buffer = [0u8; 32 * 1024];
        for bytes in prefix {
            for expected in bytes.chunks(buffer.len()) {
                check_stop(stop)?;
                let actual = &mut buffer[..expected.len()];
                initial.read_exact(actual)?;
                emit_quota_warning(options, notify);
                if actual != expected {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        HttpError::RepresentationChanged,
                    ));
                }
            }
        }
        copy_checkpointed(initial, part, stop, options, notify)
    })();
    result.map_err(|failure| fallback_error(reason, failure, stop))
}

pub(super) fn throttled(error: &io::Error) -> bool {
    matches!(http_error(error), Some(HttpError::RetryLater(429)))
}

// Preserve a throttle if the retained stream also breaks, but never mask
// cancellation, data-integrity errors or a local storage/quota failure.
pub(super) fn fallback_error(
    reason: io::Error,
    failure: io::Error,
    stop: &AtomicBool,
) -> io::Error {
    if throttled(&reason)
        && check_stop(stop).is_ok()
        && !is_quota_error(&failure)
        && matches!(
            failure.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::TimedOut
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionRefused
                | io::ErrorKind::NetworkDown
                | io::ErrorKind::NetworkUnreachable
                | io::ErrorKind::HostUnreachable
                | io::ErrorKind::NotConnected
        )
    {
        reason
    } else {
        failure
    }
}

pub(super) fn admission_can_fall_back(error: &io::Error, stop: &AtomicBool) -> bool {
    check_stop(stop).is_ok()
        && !is_quota_error(error)
        && (matches!(http_error(error), Some(HttpError::RetryLater(429)))
            || probe_can_fall_back(error, stop))
}

pub(super) struct RangeContext<'a> {
    pub(super) url: &'a str,
    pub(super) etag: &'a str,
    pub(super) total: u64,
    pub(super) stop: &'a AtomicBool,
    pub(super) control: &'a ConnectionControl,
}

impl RangeContext<'_> {
    pub(super) fn fetch(
        &self,
        client: &RangeClient,
        span: Span,
        sample: impl FnMut(u64),
    ) -> io::Result<Vec<u8>> {
        check_stop(self.stop)?;
        self.control.check_quota()?;
        let response = checked_response(
            client
                .get_bounded(self.url, span.start, span.end - 1, self.etag, self.total)
                .map_err(|error| match error {
                    HttpError::UnexpectedStatus(200 | 416) => HttpError::RepresentationChanged,
                    other => other,
                }),
            self.stop,
        )?;
        let mut buffer = Vec::with_capacity(span.len() as usize);
        // Read through EOF; an overrun or any malformed range cannot be written.
        radiance_core::engine::copy_observed(
            MeteredResponse::new(response, self.stop, self.control),
            &mut buffer,
            Some(span.len()),
            sample,
        )?;
        Ok(buffer)
    }
}

fn commit(
    part: &mut RecoverablePartial,
    span: Span,
    bytes: &[u8],
    total: u64,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    part.write_all(bytes)?;
    let durable = part.checkpoint()?;
    notify(TransferUpdate::Progress {
        received: span.end,
        total: Some(total),
    });
    notify(TransferUpdate::Checkpoint { received: durable });
    Ok(durable)
}

fn http_error(error: &io::Error) -> Option<&HttpError> {
    error.get_ref()?.downcast_ref::<HttpError>()
}

pub(crate) fn can_fall_back(error: &io::Error) -> bool {
    matches!(
        http_error(error),
        Some(
            HttpError::UnexpectedStatus(200 | 400 | 405 | 416 | 501)
                | HttpError::RequestInterrupted
                | HttpError::TimedOut
                | HttpError::RepresentationChanged
                | HttpError::InvalidFraming
                | HttpError::UnsupportedEncoding
        )
    )
}

// No probe bytes have been committed yet. A failure while reading its body
// need not abort the already-open, validated stream. Do not turn a pause,
// authentication failure or rate limit into an implicit retry.
fn probe_can_fall_back(error: &io::Error, stop: &AtomicBool) -> bool {
    check_stop(stop).is_ok()
        && (can_fall_back(error)
            || (http_error(error).is_none()
                && matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::InvalidData
                )))
}

pub(super) fn priority(error: &io::Error) -> u8 {
    if is_quota_error(error) {
        // This is a user constraint, not a remote failure eligible for retry.
        return 5;
    }
    // A throttle or explicit denial in any parallel response must override a
    // simultaneous connection error that would otherwise trigger an auto-retry.
    match http_error(error) {
        Some(HttpError::RetryLater(_)) => 4,
        Some(HttpError::BasicAuthenticationRequired(_)) => 3,
        Some(HttpError::UnexpectedStatus(401 | 403 | 404 | 407 | 410)) => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConnectionLimit;

    #[test]
    fn advances_only_after_a_successful_batch_and_never_past_the_ceiling() {
        for limit in ConnectionLimit::OPTIONS {
            let ceiling = usize::from(limit.get());
            let mut window = Window::new(ceiling);
            assert_eq!(window.capacity, ceiling.min(4));
            let mut previous = window.capacity;
            for _ in 0..100 {
                let grew = window.completed(ceiling);
                assert_eq!(grew, window.capacity > previous);
                assert!(window.capacity <= ceiling);
                assert!(window.bytes() <= 64 * 1024 * 1024);
                previous = window.capacity;
            }
            assert_eq!(window.capacity, ceiling);
        }
    }
}
