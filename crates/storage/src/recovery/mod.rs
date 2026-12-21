use crate::confirmed::ConfirmedFile;
use crate::file_identity::{Identity, canonical_file_path};
use crate::partial::PartialFile;
use radiance_platform::fs::link_count;
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub(super) mod journal;
mod record;
mod verify;

#[cfg(test)]
mod tests;

use journal::{
    decode_record, journal_path, open_regular, parent, private_regular, read_record, sync_parent,
    write_record,
};
use record::Record;
pub use verify::SourceMismatch;

/// A completed journal or an exclusively locked partial positioned at its checkpoint.
#[derive(Debug)]
pub enum Recovery {
    Partial(RecoverablePartial),
    Published { destination: PathBuf, total: u64 },
}

/// A transfer whose partial file and private journal survive process exit.
///
/// The journal and destination directories must be trusted. The caller must
/// not expose the journal contents, which can include an authenticated URL.
pub struct RecoverablePartial {
    partial: PartialFile,
    journal: PathBuf,
    record: Box<Record>,
    written: u64,
}

impl fmt::Debug for RecoverablePartial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoverablePartial").finish_non_exhaustive()
    }
}

/// Discard a named checkpoint and its matching on-disk download data.
/// Only an explicit delete may authorize removal of a published download.
/// The journal and destination parents must be trusted.
pub fn discard_checkpoint(
    journal: &Path,
    expected_destination: &Path,
    allow_published: bool,
) -> io::Result<bool> {
    let published = if allow_published {
        PublishedRemoval::Allow
    } else {
        PublishedRemoval::Forbid
    };
    discard(journal, expected_destination, published)
}

/// Remove an abandoned, unpublished checkpoint only if neither the journal
/// nor the locked partial contains any download data. Never remove a final file.
pub fn discard_empty_checkpoint(journal: &Path, expected_destination: &Path) -> io::Result<bool> {
    discard(journal, expected_destination, PublishedRemoval::EmptyOnly)
}

/// Discard a checkpoint, requiring a matching confirmation snapshot if its
/// published download still exists. The journal and destination parents must be trusted.
pub fn discard_confirmed_checkpoint(
    journal: &Path,
    expected_destination: &Path,
    confirmed: Option<&ConfirmedFile>,
) -> io::Result<bool> {
    discard(
        journal,
        expected_destination,
        PublishedRemoval::Confirm(confirmed),
    )
}

enum PublishedRemoval<'a> {
    Allow,
    Forbid,
    EmptyOnly,
    Confirm(Option<&'a ConfirmedFile>),
}

fn discard(
    journal: &Path,
    expected_destination: &Path,
    policy: PublishedRemoval<'_>,
) -> io::Result<bool> {
    let journal = match journal_path(journal) {
        Ok(path) => path,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let manifest = match open_regular(&journal, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    manifest.try_lock()?;
    let manifest_identity = Identity::from_metadata(&manifest.metadata()?);
    let record = decode_record(&manifest)?;
    if journal == record.temporary
        || journal == record.destination
        || record
            .stage
            .as_ref()
            .is_some_and(|(path, _)| *path == journal)
        || canonical_file_path(expected_destination)? != record.destination
        || canonical_file_path(&record.destination)? != record.destination
    {
        return Err(invalid("checkpoint destination changed"));
    }

    let empty_only = matches!(policy, PublishedRemoval::EmptyOnly);
    if empty_only && (record.committed != 0 || record.publishing) {
        return Ok(false);
    }
    let has_publication = || match published(&record) {
        Ok(result) => Ok(result.is_some()),
        // A different file can occupy the intended name. A discard that was
        // only allowed to remove the partial must leave that file untouched.
        Err(error)
            if error.kind() == ErrorKind::AlreadyExists
                && matches!(
                    policy,
                    PublishedRemoval::Forbid | PublishedRemoval::EmptyOnly
                ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    };
    let published_file = has_publication()?;
    if published_file && empty_only {
        return Ok(false);
    }
    if published_file && matches!(policy, PublishedRemoval::Forbid) {
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "download is already published",
        ));
    }
    let transfer = if published_file {
        // Both names may still refer to the published inode after an
        // interrupted cleanup. Its mode can have changed after publication.
        Some(open_published_file(&record.destination, &record)?)
    } else {
        match open_regular(&record.temporary, false) {
            Ok(file) => Some(file),
            // A missing partial with no final file leaves only the locked journal.
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        }
    };
    if let Some(file) = &transfer {
        file.try_lock()?;
        let metadata = file.metadata()?;
        let identity = if published_file {
            record.stage.as_ref().map_or(record.identity, |(_, id)| *id)
        } else {
            record.identity
        };
        if Identity::from_metadata(&metadata) != identity {
            return Err(invalid("partial or published identity changed"));
        }
        if empty_only && metadata.len() != 0 {
            return Ok(false);
        }
    }
    if !manifest_identity.matches(&journal)
        || read_record(&journal)? != record
        || has_publication()? != published_file
    {
        return Err(io::Error::new(
            ErrorKind::WouldBlock,
            "checkpoint changed while discarding",
        ));
    }
    let remove_temporary = match fs::symlink_metadata(&record.temporary) {
        Ok(metadata)
            if transfer.is_some()
                && (private_regular(&metadata) || (published_file && metadata.is_file()))
                && Identity::from_metadata(&metadata) == record.identity =>
        {
            true
        }
        Ok(_) => return Err(invalid("partial changed while discarding")),
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if published_file && let PublishedRemoval::Confirm(confirmed) = policy {
        // The two names can be hard links. Verify before removing either one,
        // since unlinking the temporary name would change the inode's fingerprint.
        confirmed
            .ok_or_else(|| io::Error::other("file requires fresh confirmation"))?
            .verify_for_path(&record.destination)?;
    }
    if let Some((path, identity)) = &record.stage
        && identity.matches(path)
    {
        fs::remove_file(path)?;
    }
    if remove_temporary {
        fs::remove_file(&record.temporary)?;
    }
    if published_file {
        fs::remove_file(&record.destination)?;
    }
    // A previous discard may have unlinked the data but failed to sync its directory.
    sync_parent(&record.destination)?;
    if record.temporary.parent() != record.destination.parent()
        && record.temporary.parent().is_some_and(Path::is_dir)
    {
        sync_parent(&record.temporary)?;
    }
    fs::remove_file(&journal)?;
    sync_parent(&journal)?;
    Ok(true)
}

impl PartialFile {
    /// Atomically reserve a new journal in an existing private directory.
    /// Enroll before writing the body. The original URL is stored verbatim.
    pub fn enroll(
        mut self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
    ) -> io::Result<RecoverablePartial> {
        let journal = journal_path(journal)?;
        if journal == self.temporary || journal == self.destination {
            return Err(invalid("journal overlaps a transfer path"));
        }
        if self.file.metadata()?.len() != 0 {
            return Err(invalid("enrollment requires an empty partial"));
        }
        self.file.try_lock()?;
        let record = Record {
            temporary: self.temporary.clone(),
            destination: self.destination.clone(),
            url: url.to_owned(),
            etag: etag.to_owned(),
            total,
            committed: 0,
            identity: self.identity,
            publishing: false,
            remote_modified: None,
            stage: None,
        };
        record.validate()?;
        self.file.sync_all()?;
        sync_parent(&self.temporary)?;
        write_record(&journal, &record, false)?;
        // Once the directory entry exists, keep the file even if syncing the
        // directory fails; deleting it would invalidate the visible journal.
        self.keep = true;
        sync_parent(&journal)?;
        Ok(RecoverablePartial {
            partial: self,
            journal,
            record: Box::new(record),
            written: 0,
        })
    }
}

impl RecoverablePartial {
    pub fn open(journal: &Path) -> io::Result<Recovery> {
        let journal = journal_path(journal)?;
        let record = read_record(&journal)?;
        if journal == record.destination
            || journal == record.temporary
            || record
                .stage
                .as_ref()
                .is_some_and(|(path, _)| *path == journal)
        {
            return Err(invalid("journal overlaps a transfer path"));
        }
        let destination_parent = parent(&record.destination)?;
        if destination_parent.canonicalize()? != destination_parent {
            return Err(invalid("destination directory changed"));
        }
        if let Some(done) = reconcile_published(&record)? {
            return Ok(done);
        }
        let partial_parent = parent(&record.temporary)?;
        if partial_parent.canonicalize()? != partial_parent {
            return Err(invalid("partial directory changed"));
        }
        let file = match open_regular(&record.temporary, true) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return reconcile_published(&record)?
                    .ok_or_else(|| invalid("partial file is missing"));
            }
            Err(error) => return Err(error),
        };
        file.try_lock()?;
        if read_record(&journal)? != record {
            return Err(io::Error::new(
                ErrorKind::WouldBlock,
                "checkpoint changed while opening",
            ));
        }
        if let Some(done) = reconcile_published(&record)? {
            return Ok(done);
        }
        let metadata = file.metadata()?;
        if Identity::from_metadata(&metadata) != record.identity || link_count(&metadata) != 1 {
            return Err(invalid("partial identity changed"));
        }
        if metadata.len() < record.committed {
            return Err(invalid("partial is shorter than its checkpoint"));
        }
        if metadata.len() > record.committed {
            file.set_len(record.committed)?;
            file.sync_all()?;
        }
        // Older versions could persist a complete body before validating EOF.
        // Revalidate its last byte, but do not modify the file until it arrives.
        let written = if record.publishing {
            record.committed
        } else {
            record.committed.min(record.total.saturating_sub(1))
        };
        let mut file = file;
        file.seek(SeekFrom::Start(written))?;
        let partial = PartialFile {
            file,
            temporary: record.temporary.clone(),
            destination: record.destination.clone(),
            identity: record.identity,
            keep: true,
        };
        Ok(Recovery::Partial(Self {
            partial,
            journal,
            record: Box::new(record),
            written,
        }))
    }

    /// Indicates that all bytes were validated before a publication attempt.
    pub fn ready_to_publish(&self) -> bool {
        self.record.publishing
    }

    pub fn offset(&self) -> u64 {
        if self.record.publishing {
            self.record.committed
        } else {
            self.record
                .committed
                .min(self.record.total.saturating_sub(1))
        }
    }

    pub fn url(&self) -> &str {
        &self.record.url
    }

    pub fn etag(&self) -> &str {
        &self.record.etag
    }

    pub fn total(&self) -> u64 {
        self.record.total
    }

    pub fn destination(&self) -> &Path {
        &self.record.destination
    }

    /// Persist written bytes first, then replace the journal atomically.
    pub fn checkpoint(&mut self) -> io::Result<u64> {
        self.save(self.record.publishing)?;
        Ok(self.offset())
    }

    pub fn set_modified(&self, modified: std::time::SystemTime) -> io::Result<()> {
        self.partial.set_modified(modified)
    }

    pub fn remote_modified(&self) -> Option<std::time::SystemTime> {
        self.record.remote_modified
    }

    pub fn remember_remote_modified(
        &mut self,
        modified: Option<std::time::SystemTime>,
    ) -> io::Result<()> {
        if self.remote_modified() == modified {
            return Ok(());
        }
        if read_record(&self.journal)? != *self.record {
            return Err(invalid("journal changed while writing"));
        }
        let mut record = self.record.as_ref().clone();
        record.remote_modified = modified;
        write_record(&self.journal, &record, true)?;
        *self.record = record;
        sync_parent(&self.journal)
    }

    /// Publish only a complete partial and leave the journal for reconciliation.
    pub fn publish(mut self) -> io::Result<()> {
        if self.written != self.record.total {
            return Err(invalid("cannot publish an incomplete partial"));
        }
        self.save(true)?;
        let requires_copy = if self.record.stage.is_some() {
            true
        } else {
            match fs::hard_link(&self.record.temporary, &self.record.destination) {
                Ok(()) => false,
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => true,
                Err(error) => return Err(error),
            }
        };
        if requires_copy {
            if let Some((path, identity)) = &self.record.stage
                && identity.matches(path)
            {
                fs::remove_file(path)?;
            }
            let mut stage = PartialFile::create(&self.record.destination)?;
            sync_parent(&stage.temporary)?;
            let mut record = self.record.as_ref().clone();
            record.stage = Some((stage.temporary.clone(), stage.identity));
            write_record(&self.journal, &record, true)?;
            *self.record = record;
            stage.keep = true;
            sync_parent(&self.journal)?;
            // Register the exclusively created inode before starting the lengthy copy.
            // A crash while copying leaves a staging file that can be safely discarded.
            self.partial.copy_into_stage(&mut stage)?;
            fs::hard_link(&stage.temporary, &self.record.destination)?;
            sync_parent(&self.record.destination)?;
            stage.keep = false;
        }
        sync_parent(&self.record.destination)?;
        if self.record.identity.matches(&self.record.temporary) {
            let _ = fs::remove_file(&self.record.temporary);
        }
        Ok(())
    }

    fn save(&mut self, publishing: bool) -> io::Result<()> {
        if read_record(&self.journal)? != *self.record {
            return Err(invalid("journal changed while writing"));
        }
        let file = &self.partial.file;
        let metadata = file.metadata()?;
        let unverified_tail = !publishing
            && !self.record.publishing
            && self.record.committed == self.record.total
            && self.written == self.record.total.saturating_sub(1)
            && metadata.len() == self.record.total;
        if !self.record.identity.matches(&self.record.temporary)
            || (metadata.len() != self.written && !unverified_tail)
            || link_count(&metadata) != 1
        {
            return Err(invalid("partial changed while writing"));
        }
        if unverified_tail {
            return Ok(());
        }
        file.sync_all()?;
        let previous = (self.record.committed, self.record.publishing);
        self.record.committed = if publishing {
            self.written
        } else {
            // Leave at least one byte to verify via Range if the final EOF check
            // is interrupted. Only a validated publication may mark a full body.
            self.written.min(self.record.total.saturating_sub(1))
        };
        self.record.publishing = publishing;
        if let Err(error) = write_record(&self.journal, &self.record, true) {
            (self.record.committed, self.record.publishing) = previous;
            return Err(error);
        }
        sync_parent(&self.journal)
    }
}

impl Write for RecoverablePartial {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.record.publishing || bytes.len() as u64 > self.record.total - self.written {
            return Err(invalid("partial write exceeds its expected length"));
        }
        let count = self.partial.write(bytes)?;
        self.written += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.partial.flush()
    }
}

fn published(record: &Record) -> io::Result<Option<Recovery>> {
    match fs::symlink_metadata(&record.destination) {
        Ok(metadata)
            if record.publishing
                && metadata.is_file()
                && Identity::from_metadata(&metadata)
                    == record.stage.as_ref().map_or(record.identity, |(_, id)| *id)
                && metadata.len() == record.total =>
        {
            Ok(Some(Recovery::Published {
                destination: record.destination.clone(),
                total: record.total,
            }))
        }
        Ok(_) => Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "destination already exists",
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn reconcile_published(record: &Record) -> io::Result<Option<Recovery>> {
    let done = published(record)?;
    if done.is_some() {
        if let Some((path, identity)) = &record.stage
            && identity.matches(path)
        {
            sync_parent(&record.destination)?;
            let file = open_publication_inode(path, *identity, record.total)?;
            if file.try_lock().is_ok() && identity.matches(path) {
                let _ = fs::remove_file(path);
            }
        }
        match fs::symlink_metadata(&record.temporary) {
            Ok(metadata)
                if metadata.is_file() && Identity::from_metadata(&metadata) == record.identity =>
            {
                // The publisher may have exited after the link but before syncing.
                sync_parent(&record.destination)?;
                cleanup_published_partial(record);
            }
            // Normal publication removes the temporary name only after syncing.
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(done)
}

fn open_published_file(path: &Path, record: &Record) -> io::Result<fs::File> {
    let identity = if path == record.destination {
        record.stage.as_ref().map_or(record.identity, |(_, id)| *id)
    } else {
        record.identity
    };
    open_publication_inode(path, identity, record.total)
}

fn open_publication_inode(path: &Path, identity: Identity, total: u64) -> io::Result<fs::File> {
    let matches = |metadata: &fs::Metadata| {
        metadata.is_file()
            && Identity::from_metadata(metadata) == identity
            && metadata.len() == total
    };
    if !matches(&fs::symlink_metadata(path)?) {
        return Err(invalid("published file changed"));
    }
    let file = fs::File::open(path)?;
    if !matches(&file.metadata()?) {
        return Err(invalid("published file changed"));
    }
    Ok(file)
}

fn cleanup_published_partial(record: &Record) {
    let Ok(file) = open_published_file(&record.temporary, record) else {
        return;
    };
    // If another instance is still publishing, it owns cleanup.
    if file.try_lock().is_ok()
        && file
            .metadata()
            .is_ok_and(|meta| Identity::from_metadata(&meta) == record.identity)
        && record.identity.matches(&record.temporary)
    {
        let _ = fs::remove_file(&record.temporary);
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}
