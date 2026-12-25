//! Full verification fallback for replacements. Holes are not durable.

use super::*;
use std::{
    io::{Read, Seek, SeekFrom, Write},
    time::{Duration, Instant},
};

pub(super) fn continue_from(
    mut part: RecoverablePartial,
    url: &str,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    if let Some(query) = radiance_http::RenewedQuery::between(part.url(), url)
        && part.durable_bytes() > 0
    {
        let result = super::samples::verify(&mut part, url, query, stop, options, notify)?;
        match result {
            super::samples::Outcome::Verified => {
                notify(TransferUpdate::VerifiedNewLink);
                return super::continue_missing(part, stop, options, notify);
            }
            super::samples::Outcome::Full(response) => {
                return verify_full(part, url, *response, true, stop, options, notify);
            }
            super::samples::Outcome::Fallback => {}
        }
    }
    check_stop(stop)?;
    options.connection.check_quota()?;
    let response = checked_response(
        radiance_http::get_with_browser_context(
            url,
            &options.user_agent,
            options.credentials.as_ref(),
            &options.proxy,
            options.browser_context.as_ref(),
        ),
        stop,
    )?;
    verify_full(part, url, response, true, stop, options, notify)
}

pub(super) fn verify_full(
    mut part: RecoverablePartial,
    url: &str,
    response: radiance_http::Response,
    replacement: bool,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    let tag = response
        .strong_etag()
        .filter(|_| response.total() == Some(part.total()))
        .ok_or_else(|| source_error(HttpError::RepresentationChanged))?
        .to_owned();
    if !replacement && tag != part.etag() {
        return Err(source_error(HttpError::RepresentationChanged));
    }
    let modified = response.last_modified();
    let mut response = MeteredResponse::new(response, stop, &options.connection);

    let witness = part.begin_parts_verification()?;
    let durable = part.durable_bytes();
    let contiguous = part.offset() == durable;
    // Keep only holes that precede the final retained extent. The existing
    // locked journal stays untouched until all old extents match. The stage
    // is private and unlinked, so cancellation/crash cannot create a new
    // resumable or visible partial.
    let mut staged = if contiguous {
        None
    } else {
        Some(part.create_verification_stage()?)
    };
    let holes = part.missing_ranges();
    notify(TransferUpdate::VerifyingPrefix {
        matched: 0,
        total: durable,
    });
    let mut position = 0u64;
    let mut matched = 0u64;
    let mut last = Instant::now();
    let mut remote = [0; 32 * 1024];
    let mut local = [0; 32 * 1024];
    // One admitted full stream, no HEAD and no extra speculative range.
    // A read in a hole stages its bytes, but does not advance durable progress.
    for extent in part.retained_ranges() {
        let mut retained = part.open_retained_range(extent.clone())?;
        while position < extent.start {
            let n = (extent.start - position).min(remote.len() as u64) as usize;
            response.read_exact(&mut remote[..n])?;
            emit_quota_warning(options, notify);
            let stage = staged
                .as_mut()
                .ok_or_else(|| io::Error::other("unexpected missing extent"))?;
            stage.write_all(&remote[..n])?;
            position += n as u64;
        }
        while position < extent.end {
            let n = (extent.end - position).min(remote.len() as u64) as usize;
            retained.read_exact(&mut local[..n])?;
            response.read_exact(&mut remote[..n])?;
            emit_quota_warning(options, notify);
            if local[..n] != remote[..n] {
                return Err(source_error(HttpError::RepresentationChanged));
            }
            position += n as u64;
            matched += n as u64;
            if matched == durable || last.elapsed() >= Duration::from_millis(150) {
                notify(TransferUpdate::VerifyingPrefix {
                    matched,
                    total: durable,
                });
                last = Instant::now();
            }
        }
    }
    if position == part.total() && response.read(&mut [0])? != 0 {
        return Err(source_error(HttpError::InvalidFraming));
    }
    check_stop(stop)?;
    part.replace_verified_source(url, &tag, modified, witness)?;
    if replacement {
        notify(TransferUpdate::VerifiedNewLink);
    }
    if let Some(mut stage) = staged {
        stage.seek(SeekFrom::Start(0))?;
        let mut bytes = vec![0; CHECKPOINT_BYTES as usize];
        // Every stored chunk stays in its planned group. A stop/failure here
        // leaves already written chunks valid under the admitted identity.
        for gap in holes {
            let end = gap.end.min(position);
            let mut start = gap.start;
            while start < end {
                check_stop(stop)?;
                let next = start.saturating_add(CHECKPOINT_BYTES).min(end);
                let len = (next - start) as usize;
                stage.read_exact(&mut bytes[..len])?;
                save(&mut part, Span { start, end: next }, &bytes[..len], notify)?;
                start = next;
            }
        }
        drop(stage);
    }
    if part.offset() != position || part.durable_bytes() != position {
        return Err(io::Error::other(
            "verified holes did not form a contiguous checkpoint",
        ));
    }
    if position == part.total() {
        return publish(part, stop, options, notify);
    }
    // Continue on the same admitted body; no second full GET, not even for
    // a server that ignores ranges. Earlier independently saved data was
    // verified and never overwritten.
    copy_checkpointed(response, part, stop, options, notify)
}
