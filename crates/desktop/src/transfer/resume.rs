//! Single-stream recovery for a verified HTTP representation.

mod renewal;

use radiance_storage::{RecoverablePartial, Recovery as StorageRecovery};
use std::{
    cell::Cell,
    io,
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub use super::profile::{Profile, RecoveredRow};
use super::{
    ConnectionLimit, MeteredResponse, TransferOptions, TransferUpdate, emit_quota_warning,
    source_error,
};

pub const CHECKPOINT_BYTES: u64 = 2 * 1024 * 1024;

/// Start from the last durable offset. Invalid or changed ranged responses do not
/// touch the partial. Only a previously published file can complete without verification.
pub fn continue_transfer(
    journal: &Path,
    stop: &AtomicBool,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    continue_with_limit(journal, stop, ConnectionLimit::default(), notify)
}

pub fn continue_with_limit(
    journal: &Path,
    stop: &AtomicBool,
    limit: ConnectionLimit,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    continue_with_options(
        journal,
        stop,
        &TransferOptions {
            limit,
            ..TransferOptions::default()
        },
        notify,
    )
}

pub fn continue_with_options(
    journal: &Path,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    continue_from(journal, None, stop, options, notify)
}

/// Compare a newly approved URL with the checkpoint before resuming. Query-only
/// renewals can use bounded samples. A different origin or resource path
/// requires verifying the complete durable prefix, even with the same ETag.
pub fn continue_with_link(
    journal: &Path,
    url: &str,
    stop: &AtomicBool,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    continue_link_with_limit(journal, url, stop, ConnectionLimit::SINGLE, notify)
}

pub fn continue_link_with_limit(
    journal: &Path,
    url: &str,
    stop: &AtomicBool,
    limit: ConnectionLimit,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    continue_link_with_options(
        journal,
        url,
        stop,
        &TransferOptions {
            limit,
            ..TransferOptions::default()
        },
        notify,
    )
}

pub fn continue_link_with_options(
    journal: &Path,
    url: &str,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    continue_from(journal, Some(url), stop, options, notify)
}

fn continue_from(
    journal: &Path,
    replacement: Option<&str>,
    stop: &AtomicBool,
    options: &TransferOptions,
    mut notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    if options.single_attempt {
        return Err(io::Error::other("single-attempt transfer cannot resume"));
    }
    check_stop(stop)?;
    // Opening authenticates the whole checkpoint before touching its partial
    // or accepting a replacement URL. The protected mode also migrates
    // the old format while holding the existing recovery locks.
    let protected = options.protected_journal(journal)?;
    let recovery = if protected {
        RecoverablePartial::open_protected(journal).map_err(super::protection_failure)
    } else {
        RecoverablePartial::open(journal)
    }?;
    let mut part = match recovery {
        StorageRecovery::Published { destination, total } => {
            notify(TransferUpdate::Destination(&destination));
            notify(TransferUpdate::DurableOffset {
                received: total,
                total,
            });
            return Ok(total);
        }
        StorageRecovery::Partial(part) => part,
    };
    let offset = part.offset();
    let total = part.total();
    notify(TransferUpdate::Destination(part.destination()));
    if part.is_segmented() {
        notify(TransferUpdate::PhysicalParts);
    }
    notify(TransferUpdate::Recoverable);
    notify(TransferUpdate::DurableOffset {
        received: part.durable_bytes(),
        total,
    });
    if protected && replacement.is_none() {
        notify(TransferUpdate::AuthenticatedSource(part.url()));
    }
    check_stop(stop)?;
    if part.ready_to_publish() {
        apply_remote_modified(&part, options)?;
        if part.is_segmented() {
            notify(TransferUpdate::Assembling);
        }
        part.publish_cancellable(stop)?;
        return Ok(total);
    }
    // A credential candidate parked on an earlier URL must not follow a
    // checkpoint replaced while its lock was released. Never authenticate
    // against untrusted public recovery metadata or a stale source cache.
    let requested_url = replacement.unwrap_or(part.url());
    if options.credentials.is_some()
        && (options
            .credential_source
            .as_ref()
            .is_some_and(|source| !source.matches(requested_url))
            || (protected && options.credential_source.is_none()))
    {
        return Err(io::Error::other(super::CredentialSourceChanged));
    }
    options.connection.check_quota()?;
    if part.is_segmented() {
        return super::parts::resume(part, replacement, stop, options, &mut notify);
    }
    // An explicitly re-entered identical URL can use the same strong validator
    // as an ordinary resume. Never apply that shortcut to any other URL.
    if let Some(url) = replacement {
        if url == part.url() && offset > 0 {
            let ranged = checked_response(
                radiance_http::get_range_with_browser_context(
                    url,
                    offset,
                    part.etag(),
                    total,
                    &options.user_agent,
                    options.credentials.as_ref(),
                    &options.proxy,
                    options.browser_context.as_ref(),
                ),
                stop,
            );
            match ranged {
                Ok(response) => {
                    if let Some(modified) = response.last_modified() {
                        part.remember_remote_modified(Some(modified))?;
                    }
                    notify(TransferUpdate::VerifiedNewLink);
                    let response = MeteredResponse::new(response, stop, &options.connection);
                    return super::parallel::copy_eligible(
                        response,
                        part,
                        stop,
                        options,
                        &mut notify,
                    );
                }
                Err(error) if super::parallel::can_fall_back(&error) => {}
                Err(error) => return Err(error),
            }
        }
        if offset != 0
            && let Some(query) = radiance_http::RenewedQuery::between(part.url(), url)
            && let Some(response) =
                renewal::try_query(&mut part, url, query, stop, options, &mut notify)?
        {
            notify(TransferUpdate::VerifiedNewLink);
            return match response {
                renewal::Suffix::Ranged(stream) => {
                    super::parallel::copy_eligible(stream, part, stop, options, &mut notify)
                }
                renewal::Suffix::Sequential(stream) => {
                    copy_checkpointed(stream, part, stop, options, &mut notify)
                }
            };
        }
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
        let etag = response
            .strong_etag()
            .filter(|_| response.total() == Some(total))
            .ok_or_else(|| source_error(radiance_http::Error::RepresentationChanged))?
            .to_owned();
        let modified = response.last_modified();
        // Keep the admitted GET through prefix verification and suffix admission.
        // A provider may throttle extra ranges while this response is still usable.
        let mut verified = false;
        let remainder = (|| {
            let prefix = super::parallel::PrefixRanges::probe(
                url,
                &etag,
                total,
                offset,
                stop,
                options,
                &mut notify,
            );
            emit_quota_warning(options, &mut notify);
            let Some(mut prefix) = prefix? else {
                return Ok(None);
            };
            verify_replacement(
                &mut part,
                url,
                (&etag, modified),
                &mut prefix,
                stop,
                options,
                &mut notify,
            )?;
            verified = true;
            notify(TransferUpdate::VerifiedNewLink);
            options.connection.check_quota()?;
            checked_response(
                radiance_http::get_range_with_browser_context(
                    url,
                    offset,
                    &etag,
                    total,
                    &options.user_agent,
                    options.credentials.as_ref(),
                    &options.proxy,
                    options.browser_context.as_ref(),
                ),
                stop,
            )
            .map(Some)
        })();
        let throttle = match remainder {
            Ok(Some(remainder)) => {
                drop(response);
                if let Some(modified) = remainder.last_modified() {
                    part.remember_remote_modified(Some(modified))?;
                }
                let remainder = MeteredResponse::new(remainder, stop, &options.connection);
                return super::parallel::copy_eligible(remainder, part, stop, options, &mut notify);
            }
            Ok(None) => None,
            Err(error) if super::parallel::throttled(&error) => Some(error),
            Err(error) => return Err(error),
        };
        let result = (|| {
            let mut response = MeteredResponse::new(response, stop, &options.connection);
            // Compare the retained response itself, even if the earlier parallel
            // verifier succeeded: it must be safe to continue from this stream.
            verify_replacement(
                &mut part,
                url,
                (&etag, modified),
                &mut response,
                stop,
                options,
                &mut notify,
            )?;
            if !verified {
                notify(TransferUpdate::VerifiedNewLink);
            }
            copy_checkpointed(response, part, stop, options, &mut notify)
        })();
        return match throttle {
            Some(reason) => {
                result.map_err(|failure| super::parallel::fallback_error(reason, failure, stop))
            }
            None => result,
        };
    }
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
        if response.strong_etag() != Some(part.etag()) || response.total() != Some(total) {
            return Err(source_error(radiance_http::Error::RepresentationChanged));
        }
        response
    } else {
        checked_response(
            radiance_http::get_range_with_browser_context(
                part.url(),
                offset,
                part.etag(),
                total,
                &options.user_agent,
                options.credentials.as_ref(),
                &options.proxy,
                options.browser_context.as_ref(),
            )
            .map_err(|error| match error {
                radiance_http::Error::UnexpectedStatus(
                    200 | 300..=399 | 400 | 401 | 403 | 404 | 405 | 410 | 412 | 416 | 501,
                )
                | radiance_http::Error::UnsupportedEncoding
                | radiance_http::Error::InvalidFraming => {
                    radiance_http::Error::RepresentationChanged
                }
                other => other,
            }),
            stop,
        )?
    };
    if let Some(modified) = response.last_modified() {
        part.remember_remote_modified(Some(modified))?;
    }
    let response = MeteredResponse::new(response, stop, &options.connection);
    super::parallel::copy_eligible(response, part, stop, options, &mut notify)
}

fn verify_replacement(
    part: &mut RecoverablePartial,
    url: &str,
    (etag, modified): (&str, Option<std::time::SystemTime>),
    response: &mut impl Read,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<()> {
    let offset = part.offset();
    notify(TransferUpdate::VerifyingPrefix {
        matched: 0,
        total: offset,
    });
    let result = part.verify_and_replace_source_with_modified(
        url,
        etag,
        modified,
        &mut StopRead {
            input: response,
            stop,
        },
        stop,
        verification_progress(offset, options, notify),
    );
    emit_quota_warning(options, notify);
    result.map_err(verification_error)
}

fn verification_progress<'a>(
    total: u64,
    options: &'a TransferOptions,
    notify: &'a mut impl FnMut(TransferUpdate<'_>),
) -> impl FnMut(u64) + 'a {
    let mut last = Instant::now();
    move |matched| {
        emit_quota_warning(options, notify);
        if matched == total || last.elapsed() >= Duration::from_millis(150) {
            notify(TransferUpdate::VerifyingPrefix { matched, total });
            last = Instant::now();
        }
    }
}

fn verification_error(error: io::Error) -> io::Error {
    if error
        .get_ref()
        .is_some_and(|source| source.is::<radiance_storage::SourceMismatch>())
    {
        source_error(radiance_http::Error::RepresentationChanged)
    } else {
        error
    }
}

pub(super) fn copy_checkpointed(
    response: MeteredResponse<'_>,
    mut part: RecoverablePartial,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    let offset = part.offset();
    let total = part.total();
    notify(TransferUpdate::Connections(1));
    notify(TransferUpdate::Progress {
        received: offset,
        total: Some(total),
    });
    let checkpoint = Cell::new(None);
    let mut writer = CheckpointWriter {
        file: &mut part,
        pending: 0,
        checkpoint: &checkpoint,
    };
    let mut last: Option<Instant> = None;
    let result = radiance_core::engine::copy_observed(
        response,
        &mut writer,
        Some(total - offset),
        |received| {
            emit_quota_warning(options, notify);
            let committed = checkpoint.take();
            if committed.is_some()
                || last.is_none_or(|sample| sample.elapsed() >= Duration::from_millis(150))
            {
                notify(TransferUpdate::Progress {
                    received: offset + received,
                    total: Some(total),
                });
                last = Some(Instant::now());
            }
            if let Some(received) = committed {
                notify(TransferUpdate::Checkpoint { received });
            }
        },
    );
    emit_quota_warning(options, notify);
    // A short write can be followed by an error before the copy observer runs.
    if let Some(received) = checkpoint.take() {
        notify(TransferUpdate::Checkpoint { received });
    }
    // Persist bytes already written even when the next read fails or the user pauses.
    let received = part.checkpoint()?;
    notify(TransferUpdate::Checkpoint { received });
    result?;
    check_stop(stop)?;
    apply_remote_modified(&part, options)?;
    if part.is_segmented() {
        notify(TransferUpdate::Assembling);
    }
    part.publish_cancellable(stop)?;
    Ok(total)
}

pub(super) fn apply_remote_modified(
    part: &RecoverablePartial,
    options: &TransferOptions,
) -> io::Result<()> {
    if options.preserve_remote_modified
        && let Some(modified) = part.remote_modified()
    {
        part.set_modified(modified)?;
    }
    Ok(())
}

struct CheckpointWriter<'a> {
    file: &'a mut RecoverablePartial,
    pending: u64,
    checkpoint: &'a Cell<Option<u64>>,
}

impl Write for CheckpointWriter<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.file.write(buffer)?;
        self.pending += written as u64;
        if self.pending >= CHECKPOINT_BYTES {
            let received = self.file.checkpoint()?;
            self.pending = 0;
            self.checkpoint.set(Some(received));
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub(crate) fn checked_response(
    response: Result<radiance_http::Response, radiance_http::Error>,
    stop: &AtomicBool,
) -> io::Result<radiance_http::Response> {
    // The request is blocking. A stop requested while it was in flight takes
    // effect before interpreting its status or writing any response bytes.
    check_stop(stop)?;
    response.map_err(source_error)
}

pub(crate) fn check_stop(stop: &AtomicBool) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "transfer paused",
        ))
    } else {
        Ok(())
    }
}

pub(crate) struct StopRead<'a, R> {
    pub input: R,
    pub stop: &'a AtomicBool,
}

impl<R: Read> Read for StopRead<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_stop(self.stop)?;
        let read = self.input.read(buffer);
        if read.is_err() {
            // If the user stopped while the read was blocked, report that
            // choice rather than whatever transport error unblocked the read.
            check_stop(self.stop)?;
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_requested_during_a_request_overrides_its_transport_error() {
        let stop = AtomicBool::new(true);
        assert_eq!(
            checked_response(Err(radiance_http::Error::UnexpectedStatus(403)), &stop)
                .unwrap_err()
                .kind(),
            io::ErrorKind::ConnectionAborted,
        );
    }

    #[test]
    fn cancelled_input_is_not_read() {
        let stop = AtomicBool::new(true);
        let mut reader = StopRead {
            input: &b"a"[..],
            stop: &stop,
        };
        assert_eq!(
            reader.read(&mut [0; 1]).unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert_eq!(reader.input, b"a");
    }
}
