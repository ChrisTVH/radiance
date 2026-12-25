//! Reuse a bounded worker pool; one outstanding span per physical group.
//! A confirmed span is committed independently before its successor starts.

use super::*;
use crate::{ConnectionPhase, ConnectionProgress};
use std::{
    collections::VecDeque,
    ops::Range,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

enum Event {
    Sample(usize, Span, u64),
    Done(usize, Span, u64, io::Result<Vec<u8>>),
}

fn retain_failure(failure: &mut Option<(bool, io::Error)>, local: bool, error: io::Error) {
    if failure.as_ref().is_none_or(|(was_local, previous)| {
        // Preserve local commit/identity failures. For remote failures use
        // the same precedence as contiguous parallel transfers.
        (local, super::super::parallel::priority(&error))
            > (*was_local, super::super::parallel::priority(previous))
    }) {
        *failure = Some((local, error));
    }
}

pub(super) fn opening(
    client: &RangeClient,
    context: &RangeContext<'_>,
    spans: Vec<Span>,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<Vec<(Span, Vec<u8>)>> {
    let mut spans = spans.into_iter();
    let first = spans
        .next()
        .ok_or_else(|| io::Error::other("missing opening span"))?;
    let result = context.fetch(client, first, |_| emit_quota_warning(options, notify));
    emit_quota_warning(options, notify);
    let first = (first, result?);
    thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        for span in spans {
            let send = send.clone();
            thread::Builder::new()
                .name("radiance-parts-probe".into())
                .spawn_scoped(scope, move || {
                    let result =
                        catch_unwind(AssertUnwindSafe(|| context.fetch(client, span, |_| {})))
                            .unwrap_or_else(|_| {
                                check_stop(context.stop)
                                    .and_then(|()| context.control.check_quota())?;
                                Err(io::Error::other("physical part probe failed"))
                            });
                    let _ = send.send((span, result));
                })?;
        }
        drop(send);
        let mut ready = vec![first];
        let mut failure = None;
        for (span, result) in receive {
            emit_quota_warning(options, notify);
            match result {
                Ok(bytes) => ready.push((span, bytes)),
                Err(error) => retain_failure(&mut failure, false, error),
            }
        }
        check_stop(context.stop)?;
        failure.map_or(Ok(ready), |(_, error)| Err(error))
    })
}

struct Lane {
    work: mpsc::Sender<Span>,
    group: Option<Range<u64>>,
    received: u64,
}

impl Lane {
    fn assign(&mut self, group: Range<u64>) -> io::Result<()> {
        let span = Span {
            start: group.start,
            end: group.start.saturating_add(CHECKPOINT_BYTES).min(group.end),
        };
        self.work
            .send(span)
            .map_err(|_| io::Error::other("physical part worker unavailable"))?;
        self.group = Some(group);
        self.received = 0;
        Ok(())
    }
}

pub(super) fn complete(
    mut part: RecoverablePartial,
    client: &RangeClient,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    let url = part.url().to_owned();
    let tag = part.etag().to_owned();
    let total = part.total();
    let context = context(&url, &tag, total, stop, options);
    let mut remaining = part.missing_ranges();
    // Keep the longest groups moving first. Tie by start for reproducibility.
    remaining.sort_by_key(|group| (std::cmp::Reverse(group.end - group.start), group.start));
    let mut remaining = VecDeque::from(remaining);
    let workers = remaining.len().min(usize::from(options.limit.get()));
    let mut network = part.durable_bytes();
    if workers != 0 {
        thread::scope(|scope| -> io::Result<()> {
            let (send, receive) = mpsc::channel();
            let mut lanes = Vec::with_capacity(workers);
            let context = &context;
            for index in 0..workers {
                let send = send.clone();
                let (work, requests) = mpsc::channel();
                thread::Builder::new()
                    .name("radiance-part".into())
                    .spawn_scoped(scope, move || {
                        while let Ok(span) = requests.recv() {
                            let mut last = None::<Instant>;
                            let mut received = 0;
                            let bytes = catch_unwind(AssertUnwindSafe(|| {
                                context.fetch(client, span, |n| {
                                    received = n;
                                    if last.is_none_or(|when| {
                                        when.elapsed() >= Duration::from_millis(130)
                                    }) {
                                        let _ = send.send(Event::Sample(index, span, n));
                                        last = Some(Instant::now());
                                    }
                                })
                            }))
                            .unwrap_or_else(|_| {
                                check_stop(context.stop)
                                    .and_then(|()| context.control.check_quota())?;
                                Err(io::Error::other("physical part worker failed"))
                            });
                            if send
                                .send(Event::Done(index, span, received, bytes))
                                .is_err()
                            {
                                break;
                            }
                        }
                    })?;
                lanes.push(Lane {
                    work,
                    group: None,
                    received: 0,
                });
            }
            drop(send);
            check_stop(stop)?;
            options.connection.check_quota()?;
            let mut active = workers;
            for lane in &mut lanes {
                lane.assign(remaining.pop_front().unwrap())?;
            }
            notify(TransferUpdate::Connections(active as u8));
            let mut failure = None;
            while active != 0 {
                let event = receive
                    .recv()
                    .map_err(|_| io::Error::other("physical part workers stopped"))?;
                emit_quota_warning(options, notify);
                let (index, span, received, result) = match event {
                    Event::Sample(index, span, n) => (index, span, n, None),
                    Event::Done(index, span, n, result) => (index, span, n, Some(result)),
                };
                let lane = &mut lanes[index];
                network += received - lane.received;
                lane.received = received;
                notify(TransferUpdate::NetworkProgress(network));
                let phase = match &result {
                    None => ConnectionPhase::Receiving,
                    Some(Ok(_)) => ConnectionPhase::Buffered,
                    Some(Err(_)) => ConnectionPhase::Failed,
                };
                let progress = ConnectionProgress {
                    index: (index + 1) as u8,
                    start: span.start,
                    end: span.end,
                    received,
                    phase,
                };
                notify(TransferUpdate::ConnectionProgress(progress));
                let Some(result) = result else {
                    continue;
                };
                // A failed lane must not discard another lane's independently
                // verified bytes. Stop dispatch after any failure, drain work.
                match result {
                    Ok(bytes) => match save(&mut part, span, &bytes, notify) {
                        Ok(()) => notify(TransferUpdate::ConnectionProgress(ConnectionProgress {
                            phase: ConnectionPhase::Saved,
                            ..progress
                        })),
                        Err(error) => {
                            retain_failure(&mut failure, true, error);
                        }
                    },
                    Err(error) => {
                        retain_failure(&mut failure, false, error);
                    }
                }
                let group = lane.group.take().unwrap();
                let next = if span.end < group.end {
                    Some(span.end..group.end)
                } else {
                    remaining.pop_front()
                };
                if failure.is_none()
                    && let Err(error) =
                        check_stop(stop).and_then(|()| options.connection.check_quota())
                {
                    retain_failure(&mut failure, false, error);
                }
                if failure.is_none()
                    && let Some(group) = next
                {
                    match lane.assign(group) {
                        Ok(()) => continue,
                        Err(error) => {
                            retain_failure(&mut failure, true, error);
                        }
                    }
                }
                active -= 1;
            }
            // Channels close after draining; workers exit and scope joins.
            check_stop(stop)?;
            failure.map_or(Ok(()), |(_, error)| Err(error))
        })?;
    }
    publish(part, stop, options, notify)
}
