//! Query-only source renewal. Verify sampled bytes under the checkpoint lock;
//! never transfer site credentials or validators to a redirect.

use super::{
    MeteredResponse, TransferOptions, TransferUpdate, check_stop, source_error, verification_error,
    verification_progress, verify_replacement,
};
use crate::transfer::{emit_quota_warning, parallel::can_fall_back};
use radiance_http::{RangeClient, RenewalBody, RenewedQuery};
use radiance_storage::{RecoverablePartial, RenewalSample};
use std::{
    io::{self, Read},
    sync::atomic::AtomicBool,
};

pub(super) enum Suffix<'a> {
    Ranged(MeteredResponse<'a>),
    Sequential(MeteredResponse<'a>),
}

pub(super) fn try_query<'a>(
    part: &mut RecoverablePartial,
    url: &str,
    query: RenewedQuery,
    stop: &'a AtomicBool,
    options: &'a TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<Option<Suffix<'a>>> {
    let offset = part.offset();
    let total = part.total();
    let start = RenewalSample::new(offset, false).tail_start();
    let client = RangeClient::with_browser_context(
        &options.user_agent,
        options.credentials.as_ref(),
        &options.proxy,
        options.browser_context.as_ref(),
    )
    .map_err(source_error)?;
    let Some(body) = admit(stop, options, || query.tail(&client, start, total))? else {
        return Ok(None);
    };
    let tail = match body {
        RenewalBody::Full(response) => {
            return verify_full(part, url, response, stop, options, notify)
                .map(|body| Some(Suffix::Sequential(body)));
        }
        RenewalBody::Range(response) => response,
    };
    let tag = tail
        .strong_etag()
        .ok_or_else(|| source_error(radiance_http::Error::RepresentationChanged))?
        .to_owned();
    let head_len = RenewalSample::new(offset, tag != part.etag()).head_len();
    let mut tail = Some(tail);
    let mut head = if head_len == 0 {
        None
    } else {
        // A single-stream provider may reject concurrent requests. The first
        // response supplied headers only; close it before opening the sample.
        drop(tail.take());
        match admit(stop, options, || {
            query.prefix(&client, head_len, &tag, total)
        })? {
            Some(RenewalBody::Range(response)) => {
                Some(MeteredResponse::new(response, stop, &options.connection))
            }
            Some(RenewalBody::Full(response)) => {
                return verify_full(part, url, response, stop, options, notify)
                    .map(|body| Some(Suffix::Sequential(body)));
            }
            None => return Ok(None),
        }
    };
    let sample_total = head_len + (offset - start);
    notify(TransferUpdate::VerifyingPrefix {
        matched: 0,
        total: sample_total,
    });
    let checked = part.begin_sampled_renewal(
        url,
        &tag,
        head.as_mut().map(|input| input as &mut dyn Read),
        stop,
        verification_progress(sample_total, options, notify),
    );
    drop(head);
    emit_quota_warning(options, notify);
    let checked = checked.map_err(verification_error)?;
    let response = match tail {
        Some(response) => response,
        None => match admit(stop, options, || {
            query.pinned_tail(&client, start, &tag, total)
        })? {
            Some(RenewalBody::Range(response)) => response,
            Some(RenewalBody::Full(response)) => {
                return verify_full(part, url, response, stop, options, notify)
                    .map(|body| Some(Suffix::Sequential(body)));
            }
            None => return Ok(None),
        },
    };
    let modified = response.last_modified();
    let mut response = MeteredResponse::new(response, stop, &options.connection);
    let checked = checked.finish(
        &mut response,
        modified,
        stop,
        verification_progress(sample_total, options, notify),
    );
    emit_quota_warning(options, notify);
    checked.map_err(verification_error)?;
    Ok(Some(Suffix::Ranged(response)))
}

// A declined range can fall back to the existing whole-prefix path;
// a throttle, authentication error, quota or cancellation cannot.
fn admit(
    stop: &AtomicBool,
    options: &TransferOptions,
    request: impl FnOnce() -> Result<RenewalBody, radiance_http::Error>,
) -> io::Result<Option<RenewalBody>> {
    check_stop(stop)?;
    options.connection.check_quota()?;
    let result = request();
    check_stop(stop)?;
    match result.map_err(source_error) {
        Ok(response) => Ok(Some(response)),
        Err(error) if can_fall_back(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn verify_full<'a>(
    part: &mut RecoverablePartial,
    url: &str,
    response: radiance_http::Response,
    stop: &'a AtomicBool,
    options: &'a TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<MeteredResponse<'a>> {
    let tag = response
        .strong_etag()
        .filter(|_| response.total() == Some(part.total()))
        .ok_or_else(|| source_error(radiance_http::Error::RepresentationChanged))?
        .to_owned();
    let modified = response.last_modified();
    let mut response = MeteredResponse::new(response, stop, &options.connection);
    verify_replacement(
        part,
        url,
        (&tag, modified),
        &mut response,
        stop,
        options,
        notify,
    )?;
    Ok(response)
}
