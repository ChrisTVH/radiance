use crate::confirmed::ConfirmedFile;
use crate::file_identity::{Identity, canonical_file_path};
use crate::partial::PartialFile;
use radiance_platform::fs::link_count;
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

mod envelope;
pub(super) mod journal;
mod parts;
mod record;
pub use parts::{PartsVerification, StorageMode};
mod verify;

#[cfg(test)]
mod tests;

use envelope::Protection;
pub use envelope::{
    RecoveryHint, checkpoint_is_protected, checkpoint_requires_authentication,
    inspect_protected_checkpoint,
};
use journal::{journal_path, open_regular, parent, private_regular, sync_parent};
use record::Record;
pub use verify::{RenewalSample, SampledRenewal, SourceMismatch};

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
    protection: Protection,
    written: u64,
    // Preserve remote mtime only when the caller requested it for assembly.
    publish_modified: std::cell::Cell<Option<std::time::SystemTime>>,
}

/// A fresh checkpoint credential reserved before a previous checkpoint may
/// be discarded by an explicitly requested restart.
pub struct PreparedCheckpoint {
    journal: PathBuf,
    protection: Protection,
}

impl PreparedCheckpoint {
    pub fn new(journal: &Path) -> io::Result<Self> {
        let journal = journal_path(journal)?;
        let protection = Protection::create(&journal)?;
        Ok(Self {
            journal,
            protection,
        })
    }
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

/// Discard a completed checkpoint with a matching confirmation snapshot.
/// With no snapshot, retire only a completed record whose destination and
/// every recorded data path are absent; never unlink those paths.
/// The journal and destination parents must be trusted.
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

/// Delete only a currently published, authenticated protected transfer. This
/// strict route requires a sealed journal, or explicit migration of a legacy
/// browser checkpoint after verifying the confirmed publication. Incomplete,
/// missing and ordinary plaintext checkpoints never grant deletion authority.
pub fn discard_confirmed_protected_publication(
    journal: &Path,
    expected_destination: &Path,
    confirmed: &ConfirmedFile,
) -> io::Result<bool> {
    discard(
        journal,
        expected_destination,
        PublishedRemoval::ProtectedPublication(Some(confirmed)),
    )
}

/// Retire a completed protected checkpoint whose download and all associated
/// data are already absent. Unlike a confirmed file deletion, this operation
/// never unlinks destination or partial paths, including if they reappear.
pub fn discard_missing_protected_publication(
    journal: &Path,
    expected_destination: &Path,
) -> io::Result<bool> {
    discard(
        journal,
        expected_destination,
        PublishedRemoval::ProtectedPublication(None),
    )
}

enum PublishedRemoval<'a> {
    Allow,
    Forbid,
    EmptyOnly,
    Confirm(Option<&'a ConfirmedFile>),
    ProtectedPublication(Option<&'a ConfirmedFile>),
}

/// Authenticate an existing protected checkpoint, explicitly migrating a
/// legacy record under its locks without truncating or recovering its partial.
/// Returns false only when the journal itself does not exist.
pub fn authenticate_protected_checkpoint(journal: &Path) -> io::Result<bool> {
    let journal = journal_path(journal)?;
    let manifest = match open_regular(&journal, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            envelope::check_absent_checkpoint(&journal)?;
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    manifest.try_lock()?;
    let manifest_identity = Identity::from_metadata(&manifest.metadata()?);
    let (record, protection) = Protection::load(&journal, &manifest, true)?;
    if protection.is_protected() {
        if !manifest_identity.matches(&journal) || protection.read_current(&journal)? != record {
            return Err(invalid("protected checkpoint changed while authenticating"));
        }
        journal::mark_protected(&journal)?;
        return Ok(true);
    }

    // Plaintext is permitted here only for explicit migration and never
    // after a durable protected marker. Validate the same path and ownership
    // constraints as regular recovery before replacing the journal.
    if record.overlaps(&journal)
        || parent(&record.destination)?.canonicalize()? != parent(&record.destination)?
    {
        return Err(invalid("checkpoint path changed while migrating"));
    }
    let completed = published(&record)?.is_some();
    let transfer = if completed {
        match fs::symlink_metadata(&record.temporary) {
            Ok(_) => {
                if parent(&record.temporary)?.canonicalize()? != parent(&record.temporary)? {
                    return Err(invalid("partial directory changed while migrating"));
                }
                open_publication_inode(&record.temporary, record.identity, record.anchor_len())?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                open_published_file(&record.destination, &record)?
            }
            Err(error) => return Err(error),
        }
    } else {
        if parent(&record.temporary)?.canonicalize()? != parent(&record.temporary)? {
            return Err(invalid("partial directory changed while migrating"));
        }
        open_regular(&record.temporary, false)?
    };
    transfer.try_lock()?;
    let metadata = transfer.metadata()?;
    if completed {
        let identity = Identity::from_metadata(&metadata);
        if metadata.len()
            != if identity == record.identity {
                record.anchor_len()
            } else {
                record.total
            }
            || (identity != record.identity
                && identity != record.stage.as_ref().map_or(record.identity, |(_, id)| *id))
        {
            return Err(invalid("published checkpoint changed while migrating"));
        }
    } else if !record.identity.matches(&record.temporary)
        || Identity::from_metadata(&metadata) != record.identity
        || link_count(&metadata) != 1
        || metadata.len() < record.anchor_len()
    {
        return Err(invalid("partial checkpoint changed while migrating"));
    }
    if !completed {
        parts::validate_parts(&record, false)?;
    }
    let unchanged = || -> io::Result<bool> {
        if !manifest_identity.matches(&journal) || journal::protected_marker(&journal)? {
            return Ok(false);
        }
        let current = journal::read_bytes(&open_regular(&journal, false)?)?;
        Ok(!envelope::is_sealed(&current)
            && Record::decode(&current)? == record
            && published(&record)?.is_some() == completed)
    };
    if !unchanged()? {
        return Err(invalid("checkpoint changed while migrating"));
    }
    let sealed = Protection::create(&journal)?;
    if !unchanged()? {
        return Err(invalid("checkpoint changed while migrating"));
    }
    sealed.write(&journal, &record, true)?;
    // Establish the marker only after the protected record is durable. A
    // crash between these steps leaves a recognizable encrypted envelope.
    sync_parent(&journal)?;
    journal::mark_protected(&journal)?;
    Ok(true)
}

fn discard(
    journal: &Path,
    expected_destination: &Path,
    policy: PublishedRemoval<'_>,
) -> io::Result<bool> {
    let protected_publication = matches!(policy, PublishedRemoval::ProtectedPublication(_));
    let missing_publication = matches!(
        policy,
        PublishedRemoval::Confirm(None) | PublishedRemoval::ProtectedPublication(None)
    );
    let journal = match journal_path(journal) {
        Ok(path) => path,
        Err(error) if protected_publication => return Err(error),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let manifest = match open_regular(&journal, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if missing_publication
                && matches!(
                    journal::marker_state(&journal)?,
                    journal::MarkerState::Retired { .. }
                )
            {
                // A prior successful retirement may have been followed by a
                // failed history/source cleanup. Authenticate the proof again.
                require_absent(expected_destination)?;
                envelope::check_absent_checkpoint(&journal)?;
                return Ok(true);
            }
            if protected_publication {
                return Err(invalid("protected checkpoint is missing"));
            }
            envelope::check_absent_checkpoint(&journal)?;
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    manifest.try_lock()?;
    let manifest_identity = Identity::from_metadata(&manifest.metadata()?);
    let (record, protection) = Protection::load(&journal, &manifest, protected_publication)?;
    let migrate_publication = protected_publication && !protection.is_protected();
    if migrate_publication && !journal::legacy_browser_marker(&journal)? {
        return Err(invalid(
            "checkpoint requires authenticated protected publication",
        ));
    }
    let matches_destination = |path: &Path| match canonical_file_path(path) {
        Ok(actual) => Ok(actual == record.destination),
        Err(error) if missing_publication && error.kind() == ErrorKind::NotFound => {
            // A deleted parent is also absence, but no longer establishes
            // canonical equivalence for a different spelling.
            Ok(path == record.destination)
        }
        Err(error) => Err(error),
    };
    if record.overlaps(&journal)
        || !matches_destination(expected_destination)?
        || !matches_destination(&record.destination)?
    {
        return Err(invalid("checkpoint destination changed"));
    }

    let empty_only = matches!(policy, PublishedRemoval::EmptyOnly);
    if empty_only && (record.durable() != 0 || record.publishing) {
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
    if missing_publication {
        require_missing_publication(&record)?;
    } else if !published_file
        && (protected_publication || matches!(policy, PublishedRemoval::Confirm(Some(_))))
    {
        return Err(invalid("checkpoint is not published"));
    }
    if published_file && empty_only {
        return Ok(false);
    }
    if published_file && matches!(policy, PublishedRemoval::Forbid) {
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "download is already published",
        ));
    }
    let transfer = if missing_publication {
        None
    } else if published_file {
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
    let validate_manifest = || -> io::Result<()> {
        let unchanged = if migrate_publication {
            // Explicit legacy migration is the sole route that may read this
            // plaintext record. The durable protection marker forbids downgrade.
            let current = journal::read_bytes(&open_regular(&journal, false)?)?;
            journal::legacy_browser_marker(&journal)?
                && !journal::protected_marker(&journal)?
                && !envelope::is_sealed(&current)
                && Record::decode(&current)? == record
        } else {
            protection.read_current(&journal)? == record
        };
        if !manifest_identity.matches(&journal)
            || !unchanged
            || has_publication()? != published_file
        {
            return Err(io::Error::new(
                ErrorKind::WouldBlock,
                "checkpoint changed while discarding",
            ));
        }
        Ok(())
    };
    validate_manifest()?;
    if empty_only && parts::has_physical_bytes(&record)? {
        return Ok(false);
    }
    let check_temporary = || -> io::Result<bool> {
        match fs::symlink_metadata(&record.temporary) {
            Ok(metadata)
                if transfer.is_some()
                    && (private_regular(&metadata) || (published_file && metadata.is_file()))
                    && Identity::from_metadata(&metadata) == record.identity =>
            {
                if protected_publication
                    && parent(&record.temporary)?.canonicalize()? != parent(&record.temporary)?
                {
                    return Err(invalid("partial directory changed while discarding"));
                }
                Ok(true)
            }
            Ok(_) => Err(invalid("partial changed while discarding")),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    };
    let remove_temporary = check_temporary()?;
    let _temporary_lock = if protected_publication && remove_temporary && record.stage.is_some() {
        // A cross-filesystem publication has a separate source inode. Do not
        // remove its remaining alias while another publisher still owns it.
        let file = open_publication_inode(&record.temporary, record.identity, record.anchor_len())?;
        file.try_lock()?;
        Some(file)
    } else {
        None
    };
    let validate_confirmation = || -> io::Result<()> {
        if published_file
            && matches!(
                policy,
                PublishedRemoval::Confirm(_) | PublishedRemoval::ProtectedPublication(_)
            )
        {
            // The two names can be hard links. Verify before removing either one,
            // since unlinking the temporary name would change the inode's fingerprint.
            let confirmed = match policy {
                PublishedRemoval::Confirm(confirmed) => confirmed,
                PublishedRemoval::ProtectedPublication(confirmed) => confirmed,
                _ => unreachable!("confirmation policy checked"),
            };
            confirmed
                .ok_or_else(|| io::Error::other("file requires fresh confirmation"))?
                .verify_for_path(&record.destination)?;
        }
        Ok(())
    };
    validate_confirmation()?;
    let (migrated_manifest, migrated_protection) = if migrate_publication {
        // The explicit delete authorizes migration only after confirming the
        // exact completed file or verifying all download data is absent.
        // Keep the old manifest and any existing data locked
        // while obtaining the key and publishing the new sealed journal.
        let sealed = Protection::create(&journal)?;
        validate_manifest()?;
        validate_confirmation()?;
        if missing_publication {
            require_missing_publication(&record)?;
        }
        if check_temporary()? != remove_temporary {
            return Err(invalid("partial changed while migrating"));
        }
        sealed.write(&journal, &record, true)?;
        sync_parent(&journal)?;
        // Atomic replacement creates a new inode. Lock and authenticate it
        // before deletion; a racing opener can only make us stop and retry.
        let migrated = open_regular(&journal, false)?;
        migrated.try_lock()?;
        let identity = Identity::from_metadata(&migrated.metadata()?);
        if !identity.matches(&journal) || sealed.read_current(&journal)? != record {
            return Err(invalid("protected checkpoint changed while migrating"));
        }
        journal::mark_protected(&journal)?;
        if !identity.matches(&journal) || sealed.read_current(&journal)? != record {
            return Err(invalid("protected checkpoint changed while discarding"));
        }
        (Some(migrated), Some(sealed))
    } else {
        if protected_publication {
            // Repair the seal-before-marker crash prefix before any unlink.
            journal::mark_protected(&journal)?;
            validate_manifest()?;
        }
        (None, None)
    };
    if missing_publication {
        require_missing_publication(&record)?;
    } else if protected_publication {
        if check_temporary()? != remove_temporary || !has_publication()? {
            return Err(invalid("published checkpoint changed while discarding"));
        }
        validate_confirmation()?;
    }
    // Acquire the authenticated retirement proof without another wallet
    // request and before unlinking any data. A failed encryption leaves all
    // existing files intact.
    let live_protection = migrated_protection.as_ref().unwrap_or(&protection);
    let live_manifest = migrated_manifest.as_ref().unwrap_or(&manifest);
    let live_identity = Identity::from_metadata(&live_manifest.metadata()?);
    let retirement = live_protection.retirement_marker()?;
    if missing_publication {
        // The caller confirmed a missing file, not any future occupant of
        // these paths. Never run data-unlink operations on this route.
        require_missing_publication(&record)?;
        // Make the externally removed names durable where their directories
        // still exist. A deleted directory cannot be synced by this route.
        for path in [&record.destination, &record.temporary] {
            match sync_parent(path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        require_missing_publication(&record)?;
    } else {
        parts::cleanup_parts(&record, true)?;
        parts::cleanup_parts(&record, false)?;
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
    }
    if let Some(retirement) = retirement {
        // Data deletion is durable. Retire the marker *before* unlinking
        // the still-authenticated and locked manifest: a new enrollment
        // cannot race this transition. A crash here still requires
        // authentication while the sealed manifest exists.
        if !live_identity.matches(&journal) || live_protection.read_current(&journal)? != record {
            return Err(invalid("protected checkpoint changed while retiring"));
        }
        journal::mark_retired(&journal, &retirement)?;
        if !live_identity.matches(&journal) {
            return Err(invalid("protected checkpoint changed while retiring"));
        }
    }
    fs::remove_file(&journal)?;
    sync_parent(&journal)?;
    Ok(true)
}

fn require_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(invalid("download data still exists")),
    }
}

fn require_missing_publication(record: &Record) -> io::Result<()> {
    if !record.publishing {
        return Err(invalid("checkpoint was not completed"));
    }
    require_absent(&record.destination)?;
    require_absent(&record.temporary)?;
    if let Some((path, _)) = &record.stage {
        require_absent(path)?;
    }
    for part in record.parts.iter().flatten().skip(1) {
        if let Some((name, _)) = &part.file {
            require_absent(&record.temporary.with_file_name(name))?;
        }
    }
    Ok(())
}

enum EnrollmentProtection {
    Plain,
    Protected,
    Prepared(PreparedCheckpoint),
}

/// Read only the enrolled storage policy. This does not open, truncate, or
/// recover transfer data, so an explicit restart may discard an incomplete or
/// damaged previous transfer under the usual independent discard policy.
/// The journal lock and identity guard the metadata snapshot; discard still
/// acquires the transfer lock before removing any owned files.
pub fn inspect_storage_mode(
    journal: &Path,
    expected_destination: &Path,
    require_protected: bool,
) -> io::Result<Option<StorageMode>> {
    let journal = journal_path(journal)?;
    let manifest = match open_regular(&journal, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            envelope::check_absent_checkpoint(&journal)?;
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    manifest.try_lock()?;
    let identity = Identity::from_metadata(&manifest.metadata()?);
    let (record, protection) = if require_protected {
        let (record, protection) = Protection::load(&journal, &manifest, false)?;
        if !protection.is_protected() {
            return Err(invalid("checkpoint requires protected recovery"));
        }
        (record, protection)
    } else {
        Protection::load_plain(&journal, &manifest)?
    };
    if record.overlaps(&journal)
        || canonical_file_path(expected_destination)? != record.destination
        || !identity.matches(&journal)
        || protection.read_current(&journal)? != record
    {
        return Err(invalid("checkpoint changed while inspecting storage mode"));
    }
    Ok(Some(if record.parts.is_some() {
        StorageMode::Parts
    } else {
        StorageMode::Continuous
    }))
}

impl PartialFile {
    /// Atomically reserve a new journal in an existing private directory.
    /// Enroll before writing the body. The original URL is stored verbatim.
    pub fn enroll(
        self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
    ) -> io::Result<RecoverablePartial> {
        self.enroll_with_mode(journal, url, etag, total, StorageMode::Continuous)
    }

    pub fn enroll_with_mode(
        self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
        mode: StorageMode,
    ) -> io::Result<RecoverablePartial> {
        self.enroll_mode(journal, url, etag, total, mode, EnrollmentProtection::Plain)
    }

    /// Enroll a browser-originated transfer without writing a plaintext journal.
    pub fn enroll_protected(
        self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
    ) -> io::Result<RecoverablePartial> {
        self.enroll_protected_with_mode(journal, url, etag, total, StorageMode::Continuous)
    }

    pub fn enroll_protected_with_mode(
        self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
        mode: StorageMode,
    ) -> io::Result<RecoverablePartial> {
        self.enroll_mode(
            journal,
            url,
            etag,
            total,
            mode,
            EnrollmentProtection::Protected,
        )
    }

    pub fn enroll_prepared(
        self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
        prepared: PreparedCheckpoint,
    ) -> io::Result<RecoverablePartial> {
        self.enroll_prepared_with_mode(journal, url, etag, total, prepared, StorageMode::Continuous)
    }

    pub fn enroll_prepared_with_mode(
        self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
        prepared: PreparedCheckpoint,
        mode: StorageMode,
    ) -> io::Result<RecoverablePartial> {
        self.enroll_mode(
            journal,
            url,
            etag,
            total,
            mode,
            EnrollmentProtection::Prepared(prepared),
        )
    }

    fn enroll_mode(
        mut self,
        journal: &Path,
        url: &str,
        etag: &str,
        total: u64,
        mode: StorageMode,
        requested: EnrollmentProtection,
    ) -> io::Result<RecoverablePartial> {
        let journal = journal_path(journal)?;
        if journal == self.temporary || journal == self.destination {
            return Err(invalid("journal overlaps a transfer path"));
        }
        if self.file.metadata()?.len() != 0 {
            return Err(invalid("enrollment requires an empty partial"));
        }
        self.file.try_lock()?;
        let mut record = Record {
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
            parts: None,
        };
        if mode == StorageMode::Parts {
            record.parts = Some(parts::plan_parts(&record)?);
        }
        record.validate()?;
        match fs::symlink_metadata(&journal) {
            Ok(_) => {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "checkpoint already exists",
                ));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let protection = match requested {
            EnrollmentProtection::Prepared(prepared) => {
                if prepared.journal != journal {
                    return Err(invalid("prepared checkpoint location changed"));
                }
                prepared.protection
            }
            EnrollmentProtection::Protected => Protection::create(&journal)?,
            EnrollmentProtection::Plain => Protection::Plain,
        };
        self.file.sync_all()?;
        sync_parent(&self.temporary)?;
        protection.write(&journal, &record, false)?;
        // Once the directory entry exists, keep the file even if syncing the
        // directory fails; deleting it would invalidate the visible journal.
        self.keep = true;
        sync_parent(&journal)?;
        if protection.is_protected() {
            journal::mark_protected(&journal)?;
        }
        Ok(RecoverablePartial {
            partial: self,
            journal,
            record: Box::new(record),
            protection,
            written: 0,
            publish_modified: Default::default(),
        })
    }
}

impl RecoverablePartial {
    pub fn open(journal: &Path) -> io::Result<Recovery> {
        Self::open_mode(journal, true, false)
    }

    /// Open only an ordinary unencrypted checkpoint. Never query the keyring,
    /// even if a protected journal replaces it between discovery and opening.
    pub fn open_unprotected(journal: &Path) -> io::Result<Recovery> {
        Self::open_mode(journal, false, false)
    }

    fn open_mode(
        journal: &Path,
        allow_protected: bool,
        require_protected: bool,
    ) -> io::Result<Recovery> {
        let journal = journal_path(journal)?;
        let manifest = open_regular(&journal, false)?;
        let (record, protection) = if allow_protected {
            Protection::load(&journal, &manifest, false)?
        } else {
            Protection::load_plain(&journal, &manifest)?
        };
        if require_protected && !protection.is_protected() {
            return Err(invalid("checkpoint requires protected recovery"));
        }
        if record.overlaps(&journal) {
            return Err(invalid("journal overlaps a transfer path"));
        }
        let destination_parent = parent(&record.destination)?;
        if destination_parent.canonicalize()? != destination_parent {
            return Err(invalid("destination directory changed"));
        }
        if protection.is_protected() {
            // Marker reactivation must serialize with retirement on this
            // manifest inode. Do not reactivate a journal being discarded.
            manifest.try_lock()?;
            let manifest_identity = Identity::from_metadata(&manifest.metadata()?);
            if !manifest_identity.matches(&journal) || protection.read_current(&journal)? != record
            {
                return Err(invalid("protected checkpoint changed while opening"));
            }
            journal::mark_protected(&journal)?;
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
        if protection.read_current(&journal)? != record {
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
        if metadata.len() < record.anchor_len() {
            return Err(invalid("partial is shorter than its checkpoint"));
        }
        if record.parts.is_some() {
            parts::validate_parts(&record, true)?;
        } else if metadata.len() > record.committed {
            file.set_len(record.committed)?;
            file.sync_all()?;
        }
        // Older versions could persist a complete body before validating EOF.
        // Revalidate its last byte, but do not modify the file until it arrives.
        let written = if record.publishing || record.parts.is_some() {
            record.committed
        } else {
            record.committed.min(record.total.saturating_sub(1))
        };
        let mut file = file;
        file.seek(SeekFrom::Start(written.min(record.anchor_len())))?;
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
            protection,
            written,
            publish_modified: Default::default(),
        }))
    }

    /// Explicitly migrate an existing plaintext browser checkpoint before
    /// allowing ordinary authenticated recovery. A missing key never causes
    /// fallback to a plaintext record.
    pub fn open_protected(journal: &Path) -> io::Result<Recovery> {
        let journal = journal_path(journal)?;
        let bytes = journal::read_bytes(&open_regular(&journal, false)?)?;
        if !envelope::is_sealed(&bytes) {
            authenticate_protected_checkpoint(&journal)?;
        }
        Self::open_mode(&journal, true, true)
    }

    /// Indicates that all bytes were validated before a publication attempt.
    pub fn ready_to_publish(&self) -> bool {
        self.record.publishing
    }

    pub fn offset(&self) -> u64 {
        if self.record.publishing || self.is_segmented() {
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
        Ok(self.durable_bytes())
    }

    pub fn set_modified(&self, modified: std::time::SystemTime) -> io::Result<()> {
        if self.is_segmented() {
            self.publish_modified.set(Some(modified));
            return Ok(());
        }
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
        if self.protection.read_current(&self.journal)? != *self.record {
            return Err(invalid("journal changed while writing"));
        }
        let mut record = self.record.as_ref().clone();
        record.remote_modified = modified;
        self.protection.write(&self.journal, &record, true)?;
        *self.record = record;
        sync_parent(&self.journal)
    }

    /// Stop long physical assembly without discarding validated pieces.
    /// Cancellation after the final link cannot revoke publication.
    pub fn publish_cancellable(self, stop: &std::sync::atomic::AtomicBool) -> io::Result<()> {
        if self.is_segmented() {
            return self.publish_parts(Some(stop));
        }
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(io::Error::new(
                ErrorKind::ConnectionAborted,
                "transfer paused",
            ));
        }
        self.publish()
    }

    /// Publish only a complete partial and leave the journal for reconciliation.
    pub fn publish(mut self) -> io::Result<()> {
        if self.is_segmented() {
            return self.publish_parts(None);
        }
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
            self.protection.write(&self.journal, &record, true)?;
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
        if self.is_segmented() {
            return self.save_parts(publishing);
        }
        if self.protection.read_current(&self.journal)? != *self.record {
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
        if let Err(error) = self.protection.write(&self.journal, &self.record, true) {
            (self.record.committed, self.record.publishing) = previous;
            return Err(error);
        }
        sync_parent(&self.journal)
    }
}

impl Write for RecoverablePartial {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.is_segmented() {
            return self.write_parts(bytes);
        }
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
                && (record.parts.is_none() || record.stage.is_some())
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
    let total = if path == record.temporary {
        record.anchor_len()
    } else {
        record.total
    };
    open_publication_inode(path, identity, total)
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
        && parts::cleanup_parts(record, false).is_ok()
    {
        let _ = fs::remove_file(&record.temporary);
        let _ = sync_parent(&record.temporary);
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}
