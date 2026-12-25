//! Sample each retained physical extent for query-only URL renewals.
//! A changed strong validator additionally requires the initial 3% of each
//! retained extent. This policy is heuristic, not complete byte equality.

use super::*;
use radiance_http::{RenewalBody, RenewedQuery, Response};
use std::{
    io::Read,
    ops::Range,
    time::{Duration, Instant},
};

pub(super) enum Outcome {
    Verified,
    Full(Box<Response>),
    Fallback,
}

const OVERLAP: u64 = 64 * 1024;

fn tail(extent: &Range<u64>) -> Range<u64> {
    extent.end.saturating_sub(OVERLAP).max(extent.start)..extent.end
}

fn head(extent: &Range<u64>) -> Range<u64> {
    let len = extent.end - extent.start;
    let count = len / 100 * 3 + (len % 100 * 3).div_ceil(100);
    extent.start..(extent.start + count).min(tail(extent).start)
}

pub(super) fn verify(
    part: &mut RecoverablePartial,
    url: &str,
    query: RenewedQuery,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<Outcome> {
    let witness = part.begin_parts_verification()?;
    let client = client(options)?;
    let extents = part.retained_ranges();
    let Some(first) = extents.first() else {
        return Ok(Outcome::Fallback);
    };
    let first_tail = tail(first);
    let request = |range, tag| -> io::Result<Option<RenewalBody>> {
        check_stop(stop)?;
        options.connection.check_quota()?;
        let response = query.sample(&client, range, tag, part.total());
        check_stop(stop)?;
        match response.map_err(source_error) {
            Ok(body) => Ok(Some(body)),
            Err(error) if super::super::parallel::can_fall_back(&error) => Ok(None),
            Err(error) => Err(error),
        }
    };
    let initial = match request(first_tail.clone(), None)? {
        Some(RenewalBody::Range(body)) => body,
        Some(RenewalBody::Full(body)) => return Ok(Outcome::Full(Box::new(body))),
        None => return Ok(Outcome::Fallback),
    };
    let tag = initial
        .strong_etag()
        .ok_or_else(|| source_error(HttpError::RepresentationChanged))?
        .to_owned();
    let modified = initial.last_modified();
    let changed = tag != part.etag();
    let mut ranges = Vec::with_capacity(extents.len() * 2);
    for (index, extent) in extents.iter().enumerate() {
        let (head, tail) = (head(extent), tail(extent));
        if changed && !head.is_empty() {
            ranges.push(head);
        }
        if index != 0 {
            ranges.push(tail);
        }
    }
    let total = first_tail.end - first_tail.start
        + ranges.iter().map(|span| span.end - span.start).sum::<u64>();
    notify(TransferUpdate::VerifyingPrefix { matched: 0, total });
    let mut matched = 0u64;
    let mut last = Instant::now();
    let mut compare = |range: Range<u64>, response| -> io::Result<()> {
        let mut local = part.open_retained_range(range)?;
        let mut remote = MeteredResponse::new(response, stop, &options.connection);
        let mut actual = [0; 32 * 1024];
        let mut expected = [0; 32 * 1024];
        let result = (|| {
            loop {
                check_stop(stop)?;
                let count = local.read(&mut expected)?;
                if count == 0 {
                    break;
                }
                remote.read_exact(&mut actual[..count])?;
                if actual[..count] != expected[..count] {
                    return Err(source_error(HttpError::RepresentationChanged));
                }
                matched += count as u64;
                emit_quota_warning(options, notify);
                if matched == total || last.elapsed() >= Duration::from_millis(150) {
                    notify(TransferUpdate::VerifyingPrefix { matched, total });
                    last = Instant::now();
                }
            }
            if remote.read(&mut [0])? != 0 {
                return Err(source_error(HttpError::InvalidFraming));
            }
            check_stop(stop)
        })();
        emit_quota_warning(options, notify);
        result
    };
    compare(first_tail, initial)?;
    for span in ranges {
        match request(span.clone(), Some(tag.as_str()))? {
            Some(RenewalBody::Range(response)) => compare(span, response)?,
            Some(RenewalBody::Full(response)) => return Ok(Outcome::Full(Box::new(response))),
            None => return Ok(Outcome::Fallback),
        }
    }
    check_stop(stop)?;
    part.replace_verified_source(url, &tag, modified, witness)?;
    Ok(Outcome::Verified)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn samples_do_not_overlap_and_use_64_bit_offsets() {
        for extent in [0..1, 1..65537, 7..70000, (1 << 32)..(1 << 33), 1..u64::MAX] {
            let (start, end) = (head(&extent), tail(&extent));
            assert_eq!(start.start, extent.start);
            assert_eq!(end.end, extent.end);
            assert!(start.end <= end.start);
            assert_eq!(
                end.end - end.start,
                (extent.end - extent.start).min(OVERLAP)
            );
        }
    }
}
