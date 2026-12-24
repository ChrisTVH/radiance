use super::RecoverablePartial;
use super::invalid;
use super::journal::sync_parent;
use radiance_platform::fs::{change_stamp, link_count, modified_stamp};
use std::fmt;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

/// The replacement representation did not match the durable prefix.
#[derive(Debug)]
pub struct SourceMismatch;

impl fmt::Display for SourceMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("new source prefix does not match the checkpoint")
    }
}

impl std::error::Error for SourceMismatch {}

impl RecoverablePartial {
    /// Verify every durable byte against a newly approved full representation.
    ///
    /// The caller must have checked the new response's total and validator.
    /// The journal changes only after equality, and the reader then points at
    /// the first remaining byte. A mismatch or cancelled read preserves the
    /// original source and all bytes on disk.
    pub fn verify_and_replace_source(
        &mut self,
        url: &str,
        etag: &str,
        reader: &mut impl Read,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        self.verify_and_replace_source_observed(url, etag, reader, stop, |_| {})
    }

    pub fn verify_and_replace_source_observed(
        &mut self,
        url: &str,
        etag: &str,
        reader: &mut impl Read,
        stop: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> io::Result<()> {
        let modified = (url == self.record.url && etag == self.record.etag)
            .then_some(self.record.remote_modified)
            .flatten();
        self.verify_and_replace_source_with_modified(url, etag, modified, reader, stop, progress)
    }

    /// Commit the verified representation and its optional timestamp together.
    pub fn verify_and_replace_source_with_modified(
        &mut self,
        url: &str,
        etag: &str,
        modified: Option<std::time::SystemTime>,
        reader: &mut impl Read,
        stop: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> io::Result<()> {
        let offset = self.offset();
        if self.record.publishing || self.written != offset {
            return Err(invalid(
                "source replacement requires an opened, incomplete checkpoint",
            ));
        }
        let mut next = (*self.record).clone();
        next.url = url.to_owned();
        next.etag = etag.to_owned();
        next.remote_modified = modified;
        next.validate()?;
        if self.protection.read_current(&self.journal)? != *self.record {
            return Err(invalid("journal changed while verifying source"));
        }
        let old = self.partial.file.metadata()?;
        let verified = (|| {
            self.partial.file.seek(SeekFrom::Start(0))?;
            let mut local = [0; 32 * 1024];
            let mut remote = [0; 32 * 1024];
            let mut remaining = offset;
            while remaining != 0 {
                let count = remaining.min(local.len() as u64) as usize;
                read_cancellable(&mut self.partial.file, &mut local[..count], stop)?;
                read_cancellable(reader, &mut remote[..count], stop)?;
                if local[..count] != remote[..count] {
                    return Err(io::Error::new(ErrorKind::InvalidData, SourceMismatch));
                }
                remaining -= count as u64;
                progress(offset - remaining);
            }
            check_verification_stop(stop)
        })();
        // Always restore the write cursor even if comparison stopped early.
        let seek = self.partial.file.seek(SeekFrom::Start(offset));
        verified?;
        seek?;
        let current = self.partial.file.metadata()?;
        if !self.record.identity.matches(&self.record.temporary)
            || link_count(&current) != 1
            || current.len() < offset
            || (old.len(), change_stamp(&old), modified_stamp(&old))
                != (
                    current.len(),
                    change_stamp(&current),
                    modified_stamp(&current),
                )
            || self.protection.read_current(&self.journal)? != *self.record
        {
            return Err(invalid("checkpoint changed while verifying source"));
        }
        check_verification_stop(stop)?;
        self.protection.write(&self.journal, &next, true)?;
        *self.record = next;
        sync_parent(&self.journal)
    }
}

fn check_verification_stop(stop: &AtomicBool) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            ErrorKind::ConnectionAborted,
            "transfer paused",
        ));
    }
    Ok(())
}

fn read_cancellable(
    reader: &mut impl Read,
    mut buffer: &mut [u8],
    stop: &AtomicBool,
) -> io::Result<()> {
    while !buffer.is_empty() {
        check_verification_stop(stop)?;
        match reader.read(buffer) {
            Ok(0) => {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "source ended before the checkpoint",
                ));
            }
            Ok(count) => buffer = &mut buffer[count..],
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
