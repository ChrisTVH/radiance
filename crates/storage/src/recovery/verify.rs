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

/// Byte windows for comparing a query-renewed source. Unread bytes between
/// disjoint windows are not verified. Only the durable prefix is sampled.
pub struct RenewalSample {
    tail_start: u64,
    head_len: u64,
}

impl RenewalSample {
    pub fn new(offset: u64, changed_validator: bool) -> Self {
        let tail_start = offset.saturating_sub(64 * 1024);
        // ceil(offset * 3 / 100), without overflowing even at u64::MAX.
        let head_len = if changed_validator {
            ((offset / 100) * 3 + ((offset % 100) * 3).div_ceil(100)).min(tail_start)
        } else {
            0
        };
        Self {
            tail_start,
            head_len,
        }
    }

    pub fn tail_start(&self) -> u64 {
        self.tail_start
    }
    pub fn head_len(&self) -> u64 {
        self.head_len
    }
}

struct Verification<'a> {
    part: &'a mut RecoverablePartial,
    old: std::fs::Metadata,
    next: super::record::Record,
    matched: u64,
}

/// Holds the original checkpoint lock and file metadata between the two
/// samples. Dropping it without finishing cannot change the saved identity.
pub struct SampledRenewal<'a> {
    verification: Verification<'a>,
    sample: RenewalSample,
}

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
        progress: impl FnMut(u64),
    ) -> io::Result<()> {
        let offset = self.offset();
        let mut verification = self.begin_verification(url, etag, modified)?;
        verification.compare(0, offset, reader, stop, progress)?;
        verification.commit(stop)
    }

    /// Compare the bounded initial sample when the new strong validator differs.
    /// The caller must bind all ranges to the same new validator and exact total.
    pub fn begin_sampled_renewal(
        &mut self,
        url: &str,
        etag: &str,
        head: Option<&mut dyn Read>,
        stop: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> io::Result<SampledRenewal<'_>> {
        let sample = RenewalSample::new(self.offset(), etag != self.record.etag);
        if self.offset() == 0 || head.is_some() != (sample.head_len != 0) {
            return Err(invalid("incorrect renewal sample"));
        }
        let mut verification = self.begin_verification(url, etag, None)?;
        if let Some(head) = head {
            verification.compare(0, sample.head_len, head, stop, progress)?;
            check_verification_stop(stop)?;
            if head.read(&mut [0])? != 0 {
                return Err(invalid("renewal sample exceeded its length"));
            }
        }
        Ok(SampledRenewal {
            verification,
            sample,
        })
    }

    fn begin_verification(
        &mut self,
        url: &str,
        etag: &str,
        modified: Option<std::time::SystemTime>,
    ) -> io::Result<Verification<'_>> {
        let offset = self.offset();
        if self.is_segmented() || self.record.publishing || self.written != offset {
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
        Ok(Verification {
            part: self,
            old,
            next,
            matched: 0,
        })
    }
}

impl SampledRenewal<'_> {
    /// Compare the final overlap and commit only if both windows matched and the
    /// original file and journal are unchanged. Continue using this same reader.
    pub fn finish(
        mut self,
        tail: &mut impl Read,
        modified: Option<std::time::SystemTime>,
        stop: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> io::Result<()> {
        let start = self.sample.tail_start;
        let length = self.verification.part.offset() - start;
        self.verification
            .compare(start, length, tail, stop, progress)?;
        self.verification.next.remote_modified = modified;
        self.verification.next.validate()?;
        self.verification.commit(stop)
    }
}

impl Verification<'_> {
    fn compare(
        &mut self,
        start: u64,
        length: u64,
        reader: &mut dyn Read,
        stop: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> io::Result<()> {
        let offset = self.part.offset();
        let file = &mut self.part.partial.file;
        let result = (|| {
            file.seek(SeekFrom::Start(start))?;
            compare_bytes(file, reader, length, stop, |count| {
                self.matched += count;
                progress(self.matched);
            })
        })();
        let seek = file.seek(SeekFrom::Start(offset));
        result?;
        seek?;
        check_verification_stop(stop)
    }

    fn commit(self, stop: &AtomicBool) -> io::Result<()> {
        let Self {
            part, old, next, ..
        } = self;
        let offset = part.offset();
        let current = part.partial.file.metadata()?;
        if !part.record.identity.matches(&part.record.temporary)
            || link_count(&current) != 1
            || current.len() < offset
            || (old.len(), change_stamp(&old), modified_stamp(&old))
                != (
                    current.len(),
                    change_stamp(&current),
                    modified_stamp(&current),
                )
            || part.protection.read_current(&part.journal)? != *part.record
        {
            return Err(invalid("checkpoint changed while verifying source"));
        }
        check_verification_stop(stop)?;
        part.protection.write(&part.journal, &next, true)?;
        *part.record = next;
        sync_parent(&part.journal)
    }
}

fn compare_bytes(
    local_file: &mut impl Read,
    reader: &mut dyn Read,
    mut remaining: u64,
    stop: &AtomicBool,
    mut advance: impl FnMut(u64),
) -> io::Result<()> {
    let mut local = [0; 32 * 1024];
    let mut remote = [0; 32 * 1024];
    while remaining != 0 {
        let count = remaining.min(local.len() as u64) as usize;
        read_cancellable(local_file, &mut local[..count], stop)?;
        read_cancellable(reader, &mut remote[..count], stop)?;
        if local[..count] != remote[..count] {
            return Err(io::Error::new(ErrorKind::InvalidData, SourceMismatch));
        }
        remaining -= count as u64;
        advance(count as u64);
    }
    Ok(())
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
    reader: &mut (impl Read + ?Sized),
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

#[cfg(test)]
mod sample_tests {
    use super::*;
    #[test]
    fn windows_use_durable_64_bit_offsets_without_overlap_or_overflow() {
        for offset in [
            0,
            1,
            2,
            65535,
            65536,
            65537,
            70000,
            (1 << 32) + 7,
            4_700_000_000,
            u64::MAX,
        ] {
            for changed in [false, true] {
                let sample = RenewalSample::new(offset, changed);
                let expected = if changed {
                    ((offset as u128) * 3).div_ceil(100) as u64
                } else {
                    0
                };
                assert_eq!(sample.tail_start(), offset.saturating_sub(65536));
                assert_eq!(sample.head_len(), expected.min(sample.tail_start()));
                assert!(sample.head_len() <= sample.tail_start());
            }
        }
    }
}
