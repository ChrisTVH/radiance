//! Runtime for resumable physical parts. Independently confirmed extents are
//! never treated as a byte offset for a new request.

mod replacement;
mod samples;
mod scheduler;

use super::{
    MeteredResponse, TransferOptions, TransferUpdate, emit_quota_warning,
    parallel::{RangeContext, Span, admission_can_fall_back, fallback_error},
    resume::{
        CHECKPOINT_BYTES, apply_remote_modified, check_stop, checked_response, copy_checkpointed,
    },
    source_error,
};
use radiance_http::{Error as HttpError, RangeClient, RenewalBody};
use radiance_storage::RecoverablePartial;
use std::{io, sync::atomic::AtomicBool};

pub(super) fn start(
    initial: MeteredResponse<'_>,
    mut part: RecoverablePartial,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    // Retain the full response until an independent exact span is confirmed.
    // Sites refusing ranges, tiny jobs, and restricted quota use one stream,
    // but preserve the chosen physical layout.
    let groups = part.missing_ranges();
    if options.limit.get() == 1
        || groups.len() < 2
        || !options
            .connection
            .can_cover(part.total() - part.durable_bytes())
    {
        return copy_checkpointed(initial, part, stop, options, notify);
    }
    let client = match client(options) {
        Ok(value) => value,
        Err(_) => return copy_checkpointed(initial, part, stop, options, notify),
    };
    let url = part.url().to_owned();
    let tag = part.etag().to_owned();
    let context = context(&url, &tag, part.total(), stop, options);
    // The original admitted body occupies one connection. Verify an entire
    // opening cohort before committing anything, so a rejected opening can
    // fall back without splicing data or issuing another full request.
    let count = usize::from(options.limit.get()) - 1;
    let spans = next_spans(&part, count);
    notify(TransferUpdate::Connections((spans.len() + 1) as u8));
    let result = scheduler::opening(&client, &context, spans, options, notify);
    let cohort = match result {
        Ok(bytes) => bytes,
        Err(reason) if admission_can_fall_back(&reason, stop) => {
            return copy_checkpointed(initial, part, stop, options, notify)
                .map_err(|failure| fallback_error(reason, failure, stop));
        }
        Err(error) => return Err(error),
    };
    drop(initial);
    for (span, bytes) in cohort {
        save(&mut part, span, &bytes, notify)?;
    }
    scheduler::complete(part, &client, stop, options, notify)
}

pub(super) fn resume(
    mut part: RecoverablePartial,
    replacement: Option<&str>,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    if let Some(url) = replacement {
        return replacement::continue_from(part, url, stop, options, notify);
    }
    // A contiguous segmented job can keep using the same original single
    // stream path. Noncontiguous jobs must never pass an aggregate byte count
    // as a Range start or overwrite a previously confirmed physical part.
    if part.offset() == part.durable_bytes() {
        let offset = part.offset();
        let response = if offset == 0 {
            let response = checked_response(
                radiance_http::get_with_browser_context(
                    part.url(),
                    &options.user_agent,
                    options.credentials.as_ref(),
                    &options.proxy,
                    options.browser_context.as_ref(),
                ),
                stop,
            )?;
            if response.strong_etag() != Some(part.etag()) || response.total() != Some(part.total())
            {
                return Err(source_error(HttpError::RepresentationChanged));
            }
            response
        } else {
            checked_response(
                radiance_http::get_range_with_browser_context(
                    part.url(),
                    offset,
                    part.etag(),
                    part.total(),
                    &options.user_agent,
                    options.credentials.as_ref(),
                    &options.proxy,
                    options.browser_context.as_ref(),
                )
                .map_err(|error| match error {
                    HttpError::UnexpectedStatus(
                        200 | 300..=399 | 400 | 401 | 403 | 404 | 405 | 410 | 412 | 416 | 501,
                    )
                    | HttpError::InvalidFraming
                    | HttpError::UnsupportedEncoding => HttpError::RepresentationChanged,
                    other => other,
                }),
                stop,
            )?
        };
        if let Some(modified) = response.last_modified() {
            part.remember_remote_modified(Some(modified))?;
        }
        return start(
            MeteredResponse::new(response, stop, &options.connection),
            part,
            stop,
            options,
            notify,
        );
    }
    continue_missing(part, stop, options, notify)
}

/// Admission of the first missing extent for an existing physical job. A
/// declined Range may have returned a usable full body; never discard it
/// merely to make another request.
fn continue_missing(
    mut part: RecoverablePartial,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    let client = client(options)?;
    // Probe the smallest span first so an expensive initial lane does not
    // delay parallelism. Other gaps enter the rolling scheduler.
    let Some(span) = next_spans(&part, usize::MAX)
        .into_iter()
        .min_by_key(|span| (span.len(), span.start))
    else {
        return publish(part, stop, options, notify);
    };
    let url = part.url().to_owned();
    check_stop(stop)?;
    options.connection.check_quota()?;
    let response =
        client.get_bounded_or_full(&url, span.start..span.end, part.etag(), part.total());
    check_stop(stop)?;
    let result = response
        .map_err(|error| match error {
            HttpError::UnexpectedStatus(416) => HttpError::RepresentationChanged,
            other => other,
        })
        .map_err(source_error)?;
    match result {
        RenewalBody::Full(response) => {
            replacement::verify_full(part, &url, response, false, stop, options, notify)
        }
        RenewalBody::Range(response) => {
            notify(TransferUpdate::Connections(1));
            let mut bytes = Vec::with_capacity(span.len() as usize);
            let result = radiance_core::engine::copy_observed(
                MeteredResponse::new(response, stop, &options.connection),
                &mut bytes,
                Some(span.len()),
                |_| emit_quota_warning(options, notify),
            );
            emit_quota_warning(options, notify);
            result?;
            save(&mut part, span, &bytes, notify)?;
            scheduler::complete(part, &client, stop, options, notify)
        }
    }
}

fn client(options: &TransferOptions) -> io::Result<RangeClient> {
    RangeClient::with_browser_context(
        &options.user_agent,
        options.credentials.as_ref(),
        &options.proxy,
        options.browser_context.as_ref(),
    )
    .map_err(source_error)
}

fn context<'a>(
    url: &'a str,
    tag: &'a str,
    total: u64,
    stop: &'a AtomicBool,
    options: &'a TransferOptions,
) -> RangeContext<'a> {
    RangeContext {
        url,
        etag: tag,
        total,
        stop,
        control: &options.connection,
    }
}

fn next_spans(part: &RecoverablePartial, limit: usize) -> Vec<Span> {
    part.missing_ranges()
        .into_iter()
        .take(limit)
        .map(|range| Span {
            start: range.start,
            end: range.start.saturating_add(CHECKPOINT_BYTES).min(range.end),
        })
        .collect()
}

fn save(
    part: &mut RecoverablePartial,
    span: Span,
    bytes: &[u8],
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<()> {
    let received = part.write_verified_span(span.start, bytes)?;
    notify(TransferUpdate::Progress {
        received,
        total: Some(part.total()),
    });
    notify(TransferUpdate::Checkpoint { received });
    Ok(())
}

fn publish(
    part: RecoverablePartial,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    check_stop(stop)?;
    let total = part.total();
    apply_remote_modified(&part, options)?;
    notify(TransferUpdate::Assembling);
    part.publish_cancellable(stop)?;
    Ok(total)
}
