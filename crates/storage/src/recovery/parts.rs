//! Independently durable physical extents and restart-safe final assembly.
use super::{
    RecoverablePartial, invalid,
    journal::{open_regular, parent, sync_parent},
    record::{MAX_PARTS, PartExtent, Record},
};
use crate::{file_identity::Identity, partial::PartialFile};
use radiance_platform::fs::{change_stamp, create_new_private, link_count, modified_stamp};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
static NEXT_PHYSICAL_PART: AtomicU64 = AtomicU64::new(0);
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StorageMode {
    #[default]
    Continuous,
    Parts,
}

fn regions(record: &Record) -> impl Iterator<Item = (u64, &PartExtent)> {
    let mut start = 0;
    record.parts.iter().flatten().map(move |part| {
        let base = start;
        start = part.end;
        (base, part)
    })
}

fn part_path(record: &Record, part: &PartExtent) -> Option<(PathBuf, Identity)> {
    part.file
        .as_ref()
        .map(|(name, id)| (record.temporary.with_file_name(name), *id))
}

fn validate_file(path: &Path, identity: Identity, file: &File, len: u64) -> io::Result<()> {
    let meta = file.metadata()?;
    if !identity.matches(path)
        || Identity::from_metadata(&meta) != identity
        || link_count(&meta) != 1
        || meta.len() < len
    {
        return Err(invalid("physical part changed"));
    }
    Ok(())
}

fn open_part(record: &Record, index: usize, writable: bool) -> io::Result<File> {
    let extent = &record.parts.as_ref().unwrap()[index];
    let (path, id) =
        part_path(record, extent).ok_or_else(|| invalid("physical part is missing"))?;
    let file = open_regular(&path, writable)?;
    validate_file(&path, id, &file, extent.committed)?;
    Ok(file)
}

/// Must be called while the anchor is exclusively locked.
pub(super) fn validate_parts(record: &Record, truncate: bool) -> io::Result<()> {
    if record.parts.is_none() {
        return Ok(());
    }
    let directory = parent(&record.temporary)?;
    if directory.canonicalize()? != directory {
        return Err(invalid("part directory changed"));
    }
    // Check all identities before truncating any uncommitted suffix.
    let mut files = Vec::new();
    for (index, (_, extent)) in regions(record).enumerate() {
        if extent.file.is_some() {
            let file = open_part(record, index, truncate)?;
            files.push((file, extent.committed));
        }
    }
    if truncate {
        for (file, committed) in files {
            if file.metadata()?.len() > committed {
                file.set_len(committed)?;
                file.sync_all()?;
            }
        }
    }
    Ok(())
}

/// Inspect matching owned extras before any discard. Missing paths are
/// recoverable after an interrupted cleanup. Never follow aliases/symlinks.
pub(super) fn cleanup_parts(record: &Record, validate_only: bool) -> io::Result<()> {
    let Some(parts) = &record.parts else {
        return Ok(());
    };
    let dir = parent(&record.temporary)?;
    match dir.canonicalize() {
        Ok(path) if path == dir => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        _ => return Err(invalid("part directory changed while cleaning")),
    }
    let mut files = Vec::new();
    for part in parts.iter().skip(1) {
        let Some((path, id)) = part_path(record, part) else {
            continue;
        };
        match open_regular(&path, false) {
            Ok(file) => {
                validate_file(&path, id, &file, 0)?;
                files.push((path, id, file));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    if !validate_only {
        for (path, id, _file) in files {
            if !id.matches(&path) {
                return Err(invalid("part replaced during cleanup"));
            }
            fs::remove_file(path)?;
        }
        sync_parent(&record.temporary)?;
    }
    Ok(())
}

/// Snapshot binds a caller's complete remote comparison to the same local
/// inodes, lengths, modification stamps and authenticated checkpoint.
pub struct PartsVerification {
    record: Record,
    files: Vec<PartStamp>,
}

#[derive(PartialEq, Eq)]
struct PartStamp {
    identity: Identity,
    length: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

fn stamps(record: &Record) -> io::Result<Vec<PartStamp>> {
    let mut result = Vec::new();
    for (index, (_, extent)) in regions(record).enumerate() {
        if extent.file.is_some() {
            let file = open_part(record, index, false)?;
            let metadata = file.metadata()?;
            if metadata.len() != extent.committed {
                return Err(invalid("physical extent changed while verifying"));
            }
            result.push(PartStamp {
                identity: Identity::from_metadata(&metadata),
                length: metadata.len(),
                changed: change_stamp(&metadata),
                modified: modified_stamp(&metadata),
            });
        }
    }
    Ok(result)
}

pub(super) fn has_physical_bytes(record: &Record) -> io::Result<bool> {
    for (index, (_, extent)) in regions(record).enumerate() {
        if extent.file.is_some() {
            match open_part(record, index, false) {
                Ok(file) if file.metadata()?.len() != 0 => return Ok(true),
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound && extent.committed == 0 => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(false)
}

/// Partition the original representation before enrolling its durable mode.
/// Only the first anchor inode exists until a physical group receives bytes.
pub(super) fn plan_parts(record: &Record) -> io::Result<Vec<PartExtent>> {
    const QUANTUM: u64 = 2 * 1024 * 1024;
    let chunks = record.total.div_ceil(QUANTUM).max(1);
    let size = chunks.div_ceil(MAX_PARTS as u64).saturating_mul(QUANTUM);
    let name = record
        .temporary
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("invalid physical anchor name"))?
        .to_owned();
    let mut end = record.total.min(size);
    let mut extents = vec![PartExtent {
        end,
        committed: 0,
        file: Some((name, record.identity)),
    }];
    while end < record.total {
        end = end.saturating_add(size).min(record.total);
        extents.push(PartExtent {
            end,
            committed: 0,
            file: None,
        });
    }
    Ok(extents)
}

impl RecoverablePartial {
    pub fn storage_mode(&self) -> StorageMode {
        if self.is_segmented() {
            StorageMode::Parts
        } else {
            StorageMode::Continuous
        }
    }

    pub fn is_segmented(&self) -> bool {
        self.record.parts.is_some()
    }

    pub fn durable_bytes(&self) -> u64 {
        self.record.durable()
    }

    pub fn retained_ranges(&self) -> Vec<Range<u64>> {
        if !self.is_segmented() {
            return (self.offset() > 0)
                .then(|| 0..self.offset())
                .into_iter()
                .collect();
        }
        regions(&self.record)
            .filter(|(_, p)| p.committed > 0)
            .map(|(start, p)| start..start + p.committed)
            .collect()
    }

    /// Missing suffix of each planned physical file (exclusive end).
    pub fn missing_ranges(&self) -> Vec<Range<u64>> {
        if !self.is_segmented() {
            return (self.offset() < self.total())
                .then(|| self.offset()..self.total())
                .into_iter()
                .collect();
        }
        regions(&self.record)
            .filter(|(start, p)| start + p.committed < p.end)
            .map(|(start, p)| start + p.committed..p.end)
            .collect()
    }

    fn replace_record(&mut self, next: Record) -> io::Result<()> {
        next.validate()?;
        if next.overlaps(&self.journal)
            || self.protection.read_current(&self.journal)? != *self.record
            || !self.record.identity.matches(&self.record.temporary)
        {
            return Err(invalid("physical checkpoint changed"));
        }
        self.protection.write(&self.journal, &next, true)?;
        *self.record = next;
        sync_parent(&self.journal)
    }

    fn locate(&self, offset: u64) -> io::Result<(usize, u64, u64)> {
        regions(&self.record)
            .enumerate()
            .find_map(|(i, (start, p))| {
                (offset >= start && offset < p.end).then_some((i, start, p.end))
            })
            .ok_or_else(|| invalid("physical part offset out of range"))
    }

    // Create the private inode and durably enroll it before any bytes are
    // written. A crash before enrollment may leave only an empty orphan.
    fn ensure_part(&mut self, index: usize) -> io::Result<()> {
        if self.record.parts.as_ref().unwrap()[index].file.is_some() {
            return Ok(());
        }
        let directory = parent(&self.record.temporary)?;
        if directory.canonicalize()? != directory {
            return Err(invalid("physical part directory changed"));
        }
        // Names are anchored to the owning job. A fresh nonce avoids adopting
        // an empty orphan created just before an interrupted journal update.
        let anchor = self
            .record
            .temporary
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("invalid physical anchor name"))?;
        let mut created = None;
        for _ in 0..128 {
            let serial = NEXT_PHYSICAL_PART.fetch_add(1, Ordering::Relaxed);
            let name = format!("{anchor}.s{index:02}-{}-{serial:016x}", std::process::id());
            let temporary = directory.join(name);
            if self.record.overlaps(&temporary) || temporary == self.journal {
                continue;
            }
            match create_new_private(&temporary) {
                Ok(file) => {
                    let identity = Identity::from_metadata(&file.metadata()?);
                    created = Some(PartialFile {
                        file,
                        temporary,
                        destination: self.record.destination.clone(),
                        identity,
                        keep: false,
                    });
                    break;
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        let mut file =
            created.ok_or_else(|| io::Error::other("could not allocate physical part"))?;
        file.file.sync_all()?;
        sync_parent(&file.temporary)?;
        let name = file
            .temporary
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid("invalid physical part name"))?
            .to_owned();
        let mut next = (*self.record).clone();
        next.parts.as_mut().unwrap()[index].file = Some((name, file.identity));
        let result = self.replace_record(next);
        if self.record.parts.as_ref().unwrap()[index].file.is_some() {
            file.keep = true;
        }
        result
    }

    fn write_part(&mut self, start: u64, bytes: &[u8]) -> io::Result<usize> {
        let (index, base, end) = self.locate(start)?;
        self.ensure_part(index)?;
        let mut file = open_part(&self.record, index, true)?;
        if file.metadata()?.len() != start - base {
            return Err(invalid("physical write is not an append"));
        }
        file.seek(SeekFrom::Start(start - base))?;
        let count = bytes
            .len()
            .min((end - start).try_into().unwrap_or(usize::MAX));
        file.write(&bytes[..count])
    }

    /// Sequential fallback may only extend a checkpoint without retained holes.
    pub(super) fn write_parts(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.record.publishing
            || self.record.durable() != self.record.committed
            || bytes.len() as u64 > self.total() - self.written
        {
            return Err(invalid("invalid sequential physical part write"));
        }
        let count = self.write_part(self.written, bytes)?;
        self.written += count as u64;
        Ok(count)
    }

    pub(super) fn save_parts(&mut self, publishing: bool) -> io::Result<()> {
        if self.record.publishing {
            // All data has already been verified and is ready to assemble.
            return Ok(());
        }
        if self.record.durable() != self.record.committed
            || (publishing && self.written != self.total())
        {
            return Err(invalid("incomplete or noncontiguous sequential checkpoint"));
        }
        let checkpoint = if publishing {
            self.written
        } else {
            self.written.min(self.total().saturating_sub(1))
        };
        let mut next = (*self.record).clone();
        let mut base = 0;
        for (index, part) in next.parts.as_mut().unwrap().iter_mut().enumerate() {
            let committed = checkpoint.saturating_sub(base).min(part.end - base);
            if committed > part.committed
                || (self.written > checkpoint && self.written > base && checkpoint <= part.end)
            {
                let file = open_part(&self.record, index, false)?;
                let expected = self.written.saturating_sub(base).min(part.end - base);
                if file.metadata()?.len() != expected {
                    return Err(invalid("physical checkpoint length changed"));
                }
                file.sync_all()?;
            }
            part.committed = committed;
            base = part.end;
        }
        next.committed = checkpoint;
        next.publishing = publishing;
        self.replace_record(next)
    }

    /// Persist exactly a caller-validated bounded response. Never overwrite a
    /// retained byte or admit a span starting beyond its group's saved prefix.
    /// The caller must finish framing/identity validation before calling.
    pub fn write_verified_span(&mut self, start: u64, bytes: &[u8]) -> io::Result<u64> {
        if !self.is_segmented()
            || self.record.publishing
            || self.written != self.record.committed
            || bytes.is_empty()
        {
            return Err(invalid("invalid verified part write"));
        }
        let (index, base, end) = self.locate(start)?;
        let extent = &self.record.parts.as_ref().unwrap()[index];
        if start != base + extent.committed || bytes.len() as u64 > end - start {
            return Err(invalid("verified range does not extend its physical part"));
        }
        self.ensure_part(index)?;
        let mut file = open_part(&self.record, index, true)?;
        if file.metadata()?.len() != start - base {
            return Err(invalid("physical file length changed"));
        }
        file.seek(SeekFrom::Start(start - base))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        let mut next = (*self.record).clone();
        next.parts.as_mut().unwrap()[index].committed += bytes.len() as u64;
        next.committed = next.prefix();
        next.publishing = next.durable() == next.total;
        let result = self.replace_record(next);
        self.written = self.record.committed;
        result?;
        Ok(self.durable_bytes())
    }

    /// Read only bytes already retained durably; crossing unsaved gaps fails.
    pub fn read_retained_at(&self, mut start: u64, mut bytes: &mut [u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if !self.is_segmented() {
            if bytes.len() as u64 > self.offset().saturating_sub(start) {
                return Err(invalid("read exceeds durable prefix"));
            }
            let mut file = open_regular(&self.record.temporary, false)?;
            validate_file(
                &self.record.temporary,
                self.record.identity,
                &file,
                self.offset(),
            )?;
            file.seek(SeekFrom::Start(start))?;
            return file.read_exact(bytes);
        }
        while !bytes.is_empty() {
            let (index, base, _) = self.locate(start)?;
            let saved = self.record.parts.as_ref().unwrap()[index].committed;
            let count = bytes.len().min(
                (base + saved)
                    .saturating_sub(start)
                    .try_into()
                    .unwrap_or(usize::MAX),
            );
            if count == 0 {
                return Err(invalid("read crosses an unsaved physical extent"));
            }
            let mut file = open_part(&self.record, index, false)?;
            file.seek(SeekFrom::Start(start - base))?;
            file.read_exact(&mut bytes[..count])?;
            start += count as u64;
            bytes = &mut bytes[count..];
        }
        Ok(())
    }

    /// Private, unlinked scratch space for provisional holes while a full
    /// remote response is compared. The journal and retained pieces are not
    /// changed. Closing the descriptor (including on crash) frees its bytes.
    pub fn create_verification_stage(&self) -> io::Result<File> {
        if !self.is_segmented()
            || self.record.publishing
            || self.protection.read_current(&self.journal)? != *self.record
        {
            return Err(invalid("invalid provisional physical comparison"));
        }
        let directory = parent(&self.record.temporary)?;
        if directory.canonicalize()? != directory {
            return Err(invalid("physical stage directory changed"));
        }
        let stage = PartialFile::create_in(&self.record.destination, Some(directory))?;
        let file = open_regular(&stage.temporary, true)?;
        validate_file(&stage.temporary, stage.identity, &file, 0)?;
        if file.metadata()?.len() != 0
            || self.record.overlaps(&stage.temporary)
            || self.journal == stage.temporary
        {
            return Err(invalid("invalid provisional stage identity"));
        }
        fs::remove_file(&stage.temporary)?;
        sync_parent(&stage.temporary)?;
        Ok(file)
    }

    /// Open a bounded retained extent. The caller may stream comparisons
    /// without reopening a file per buffer.
    pub fn open_retained_range(&self, range: Range<u64>) -> io::Result<io::Take<File>> {
        if range.start >= range.end {
            return Err(invalid("empty retained range"));
        }
        let (index, base, _) = self.locate(range.start)?;
        if range.end > base + self.record.parts.as_ref().unwrap()[index].committed {
            return Err(invalid("range exceeds physical retained extent"));
        }
        let mut file = open_part(&self.record, index, false)?;
        file.seek(SeekFrom::Start(range.start - base))?;
        Ok(file.take(range.end - range.start))
    }

    pub fn begin_parts_verification(&self) -> io::Result<PartsVerification> {
        if !self.is_segmented()
            || self.record.publishing
            || self.written != self.record.committed
            || self.protection.read_current(&self.journal)? != *self.record
        {
            return Err(invalid("invalid physical source replacement"));
        }
        Ok(PartsVerification {
            record: (*self.record).clone(),
            files: stamps(&self.record)?,
        })
    }

    /// Commit replacement identity only after the caller has compared every
    /// retained extent with the new representation and verified response framing.
    pub fn replace_verified_source(
        &mut self,
        url: &str,
        etag: &str,
        modified: Option<SystemTime>,
        witness: PartsVerification,
    ) -> io::Result<()> {
        if !self.is_segmented() || self.record.publishing || self.written != self.record.committed {
            return Err(invalid("invalid physical source replacement"));
        }
        if witness.record != *self.record || witness.files != stamps(&self.record)? {
            return Err(invalid(
                "physical checkpoint changed while verifying source",
            ));
        }
        let mut next = (*self.record).clone();
        next.url = url.to_owned();
        next.etag = etag.to_owned();
        next.remote_modified = modified;
        self.replace_record(next)
    }

    pub(super) fn publish_parts(mut self, stop: Option<&AtomicBool>) -> io::Result<()> {
        let check_stop = || {
            if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
                Err(io::Error::new(
                    ErrorKind::ConnectionAborted,
                    "transfer paused",
                ))
            } else {
                Ok(())
            }
        };
        if !self.record.publishing {
            self.save_parts(true)?;
        }
        if self.record.durable() != self.total() {
            return Err(invalid("physical parts incomplete"));
        }
        check_stop()?;
        let source_stamps = stamps(&self.record)?;
        // Even on the same filesystem use a separate, registered assembly
        // inode. Never modify or erase the source parts before publication.
        if let Some((path, id)) = &self.record.stage {
            if parent(path)?.canonicalize()? != parent(path)? {
                return Err(invalid("assembly directory changed"));
            }
            match fs::symlink_metadata(path) {
                Ok(meta)
                    if meta.is_file()
                        && Identity::from_metadata(&meta) == *id
                        && link_count(&meta) == 1 =>
                {
                    let stale = open_regular(path, false)?;
                    stale.try_lock()?;
                    validate_file(path, *id, &stale, 0)?;
                    fs::remove_file(path)?;
                }
                Ok(_) => return Err(invalid("assembly stage changed")),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let mut stage = PartialFile::create(&self.record.destination)?;
        stage.file.try_lock()?;
        sync_parent(&stage.temporary)?;
        let mut next = (*self.record).clone();
        next.stage = Some((stage.temporary.clone(), stage.identity));
        let registered = self.replace_record(next);
        if self
            .record
            .stage
            .as_ref()
            .is_some_and(|(p, _)| *p == stage.temporary)
        {
            stage.keep = true;
        }
        registered?;
        let mut buffer = vec![0; 256 * 1024];
        for (index, (base, extent)) in regions(&self.record).enumerate() {
            let length = extent.end - base;
            if length == 0 {
                continue;
            }
            let mut file = open_part(&self.record, index, false)?;
            if file.metadata()?.len() != length {
                return Err(invalid("physical part length changed before assembly"));
            }
            let mut remaining = length;
            while remaining > 0 {
                check_stop()?;
                let count = remaining.min(buffer.len() as u64) as usize;
                file.read_exact(&mut buffer[..count])?;
                stage.write_all(&buffer[..count])?;
                remaining -= count as u64;
            }
            if file.metadata()?.len() != length {
                return Err(invalid("physical part length changed during assembly"));
            }
        }
        if let Some(modified) = self.publish_modified.get() {
            stage.set_modified(modified)?;
        }
        stage.file.sync_all()?;
        if source_stamps != stamps(&self.record)?
            || self.protection.read_current(&self.journal)? != *self.record
        {
            return Err(invalid("physical sources changed during assembly"));
        }
        if !stage.identity.matches(&stage.temporary)
            || stage.file.metadata()?.len() != self.total()
            || link_count(&stage.file.metadata()?) != 1
        {
            return Err(invalid("assembled file changed"));
        }
        check_stop()?;
        fs::hard_link(&stage.temporary, &self.record.destination)?;
        sync_parent(&self.record.destination)?;
        // Publication is durable. Best-effort cleanup can be retried on open.
        if cleanup_parts(&self.record, false).is_ok()
            && self.record.identity.matches(&self.record.temporary)
        {
            let _ = fs::remove_file(&self.record.temporary);
            let _ = sync_parent(&self.record.temporary);
        }
        stage.keep = false;
        Ok(())
    }
}
