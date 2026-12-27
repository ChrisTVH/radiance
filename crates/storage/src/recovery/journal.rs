use super::envelope::{ENVELOPE_LIMIT, RETIREMENT_LIMIT, retired_ciphertext};
use super::invalid;
#[cfg(test)]
use super::{envelope::Protection, record::Record};
use crate::file_identity::{Identity, file_name};
use radiance_platform::fs::{
    create_new_private, is_private, link_count, owner_id, private_open_options, sync_directory,
};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
const JOURNAL_STAGING: &str = ".radiance-journal-stage-v1";
const JOURNAL_STAGE_LOCK: &str = ".radiance-journal-stage-v1.lock";

pub(crate) fn journal_path(path: &Path) -> io::Result<PathBuf> {
    let filename = file_name(path).ok_or_else(|| invalid("missing journal filename"))?;
    let actual_parent = parent(path)?.canonicalize()?;
    let metadata = actual_parent.metadata()?;
    if !metadata.is_dir() || !is_private(&metadata) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "journal directory is not private",
        ));
    }
    Ok(actual_parent.join(filename))
}

pub(super) fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|part| !part.as_os_str().is_empty())
        .ok_or_else(|| invalid("missing parent directory"))
}

pub(crate) fn sync_parent(path: &Path) -> io::Result<()> {
    sync_directory(parent(path)?)
}

pub(super) fn private_regular(metadata: &Metadata) -> bool {
    metadata.is_file() && is_private(metadata)
}

pub(crate) fn open_regular(path: &Path, writable: bool) -> io::Result<File> {
    let expected = fs::symlink_metadata(path)?;
    if !private_regular(&expected) {
        return Err(invalid("recovery path is not a private regular file"));
    }
    let file = OpenOptions::new().read(true).write(writable).open(path)?;
    let actual = file.metadata()?;
    if !private_regular(&actual)
        || Identity::from_metadata(&expected) != Identity::from_metadata(&actual)
    {
        return Err(invalid("recovery path changed while opening"));
    }
    Ok(file)
}

pub(super) fn read_bytes(file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(ENVELOPE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > ENVELOPE_LIMIT {
        return Err(invalid("recovery journal is too large"));
    }
    Ok(bytes)
}

#[cfg(test)]
pub(super) fn read_record(path: &Path) -> io::Result<Record> {
    Protection::load(path, &open_regular(path, false)?, false).map(|(record, _)| record)
}

#[cfg(test)]
pub(super) fn write_record(path: &Path, record: &Record, replace: bool) -> io::Result<()> {
    Protection::Plain.write(path, record, replace)
}

pub(super) enum MarkerState {
    Absent,
    Active(Identity),
    Retired {
        identity: Identity,
        ciphertext: Vec<u8>,
    },
}

pub(super) fn marker_state(path: &Path) -> io::Result<MarkerState> {
    let marker = path.with_extension("resume-protected");
    let file = match open_regular(&marker, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(MarkerState::Absent),
        Err(error) => return Err(error),
    };
    let mut metadata = file.metadata()?;
    if link_count(&metadata) == 2 {
        // A non-replacing publication can survive a process crash between
        // link and unlink. Reap only the reserved staging name, then verify
        // the same opened marker exactly as before.
        compact_journal_staging(parent(&marker)?)?;
        metadata = file.metadata()?;
    }
    let identity = Identity::from_metadata(&metadata);
    if link_count(&metadata) != 1 || metadata.len() > RETIREMENT_LIMIT as u64 {
        return Err(invalid("invalid checkpoint protection marker"));
    }
    let mut bytes = Vec::new();
    (&file)
        .take(RETIREMENT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if !identity.matches(&marker) || bytes.len() as u64 != metadata.len() {
        return Err(invalid("checkpoint protection marker changed"));
    }
    if bytes.is_empty() {
        Ok(MarkerState::Active(identity))
    } else {
        let ciphertext = retired_ciphertext(&bytes)?.to_vec();
        Ok(MarkerState::Retired {
            identity,
            ciphertext,
        })
    }
}

pub(super) fn protected_marker(path: &Path) -> io::Result<bool> {
    Ok(!matches!(marker_state(path)?, MarkerState::Absent))
}

/// Only an authenticated or freshly sealed journal calls this function. The
/// retained retirement guard is reactivated after durable enrollment; it is
/// never removed merely because a journal is missing.
pub(super) fn mark_protected(path: &Path) -> io::Result<()> {
    let marker = path.with_extension("resume-protected");
    match marker_state(path)? {
        MarkerState::Absent => match create_new_private(&marker) {
            Ok(file) => file.sync_all()?,
            Err(error)
                if error.kind() == ErrorKind::AlreadyExists
                    && matches!(marker_state(path)?, MarkerState::Active(_)) => {}
            Err(error) => return Err(error),
        },
        MarkerState::Active(_) => {}
        MarkerState::Retired { identity, .. } => {
            if !identity.matches(&marker) {
                return Err(invalid("checkpoint protection marker changed"));
            }
            write_private(&marker, &[], true)?;
        }
    }
    sync_parent(&marker)
}

/// Publish a sealed retirement proof while the authenticated manifest is
/// still present and locked. Only the discard path calls this after all
/// matching data removals have been durably synchronized.
pub(super) fn mark_retired(path: &Path, retirement: &[u8]) -> io::Result<()> {
    retired_ciphertext(retirement)?;
    let marker = path.with_extension("resume-protected");
    let replace = match marker_state(path)? {
        MarkerState::Absent => false,
        MarkerState::Active(identity) | MarkerState::Retired { identity, .. } => {
            if !identity.matches(&marker) {
                return Err(invalid("checkpoint protection marker changed"));
            }
            true
        }
    };
    write_private(&marker, retirement, replace)?;
    sync_parent(&marker)
}

/// Browser provenance markers are durable before enrollment, including older
/// downloads whose checkpoint still uses the plaintext format.
pub(super) fn legacy_browser_marker(path: &Path) -> io::Result<bool> {
    if path.extension().is_none_or(|ext| ext != "resume")
        || path
            .file_stem()
            .and_then(|id| id.to_str())
            .and_then(|id| id.parse::<u64>().ok())
            .is_none()
    {
        return Ok(false);
    }
    for suffix in ["browser-source", "browser-origin"] {
        let marker = path.with_extension(suffix);
        match open_regular(&marker, false) {
            Ok(file) if suffix != "browser-source" || file.metadata()?.len() == 0 => {
                return Ok(true);
            }
            Ok(_) => return Err(invalid("invalid browser provenance marker")),
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// All writers of this staging namespace serialize on its stable lock. Old
/// binaries use other temporary names, so none of their files are reaped.
fn staging_lock(directory: &Path, wait: bool) -> io::Result<File> {
    let path = directory.join(JOURNAL_STAGE_LOCK);
    let directory_metadata = fs::symlink_metadata(directory)?;
    if !directory_metadata.is_dir() || !is_private(&directory_metadata) {
        return Err(invalid("journal staging directory is not private"));
    }
    let valid = |metadata: &Metadata| {
        private_regular(metadata)
            && metadata.len() == 0
            && link_count(metadata) == 1
            && owner_id(metadata) == owner_id(&directory_metadata)
    };
    let file = match private_open_options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            let before = fs::symlink_metadata(&path)?;
            if !valid(&before) {
                return Err(invalid("invalid journal staging lock"));
            }
            let file = private_open_options().read(true).write(true).open(&path)?;
            if Identity::from_metadata(&before) != Identity::from_metadata(&file.metadata()?) {
                return Err(invalid("journal staging lock changed"));
            }
            file
        }
        Err(error) => return Err(error),
    };
    if wait {
        file.lock()?;
    } else {
        file.try_lock()?;
    }
    let metadata = file.metadata()?;
    if !valid(&metadata) || !Identity::from_metadata(&metadata).matches(&path) {
        return Err(invalid("journal staging lock changed"));
    }
    Ok(file)
}

/// Only the caller holding the staging lock can retire this reserved name.
fn remove_staging(directory: &Path) -> io::Result<bool> {
    let temporary = directory.join(JOURNAL_STAGING);
    match fs::symlink_metadata(&temporary) {
        Ok(metadata)
            if private_regular(&metadata)
                && owner_id(&metadata) == owner_id(&fs::symlink_metadata(directory)?)
                && (1..=2).contains(&link_count(&metadata))
                && Identity::from_metadata(&metadata).matches(&temporary) =>
        {
            // The extra link can be left by a successful non-replacing
            // publication. Unlink only the reserved name, never its target.
            fs::remove_file(&temporary)?;
            Ok(true)
        }
        Ok(_) => Err(invalid("unexpected journal staging entry")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Resolve a crash between the durable staging write and removal of its
/// publication alias. Never wait on another writer during discovery, and
/// never erase a legacy or unrecognized staging file.
pub(crate) fn compact_journal_staging(directory: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(directory.join(JOURNAL_STAGING)) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    let _lock = staging_lock(directory, false)?;
    let changed = remove_staging(directory)?;
    if changed {
        sync_directory(directory)?;
    }
    Ok(changed)
}

pub(crate) fn write_private(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let directory = parent(path)?;
    let temporary = directory.join(JOURNAL_STAGING);
    if path == temporary || path == directory.join(JOURNAL_STAGE_LOCK) {
        return Err(invalid("reserved journal staging path"));
    }
    let _lock = staging_lock(directory, true)?;
    remove_staging(directory)?;
    let mut file = create_new_private(&temporary)?;
    let identity = Identity::from_metadata(&file.metadata()?);
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        if !identity.matches(&temporary) {
            return Err(invalid("journal staging path changed"));
        }
        if replace {
            fs::rename(&temporary, path)
        } else {
            fs::hard_link(&temporary, path)
        }
    })();
    if identity.matches(&temporary) {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod staging_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn interrupted_stage_is_reused_without_removing_committed_or_foreign_names() {
        let root = std::env::temp_dir().join(format!(
            "radiance-journal-stage-test-{}",
            std::process::id()
        ));
        radiance_platform::fs::create_private_directories(&root).unwrap();
        let stage = root.join(JOURNAL_STAGING);
        let published = root.join("published");
        let path = root.join("new");
        let mut abandoned = create_new_private(&stage).unwrap();
        abandoned.write_all(b"published").unwrap();
        abandoned.sync_all().unwrap();
        fs::hard_link(&stage, &published).unwrap();
        drop(abandoned);
        let old = root.join(".radiance-journal-123-0000000000000001.tmp");
        fs::write(&old, b"legacy").unwrap();
        write_private(&path, b"new", false).unwrap();
        assert_eq!(fs::read(&published).unwrap(), b"published");
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&old).unwrap(), b"legacy");
        assert!(!stage.exists());

        // No replacing publication is allowed to follow a foreign stage.
        symlink(&published, &stage).unwrap();
        assert!(write_private(&path, b"wrong", true).is_err());
        assert_eq!(fs::read(&published).unwrap(), b"published");
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert!(fs::symlink_metadata(&stage).unwrap().is_symlink());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_publication_alias_is_repaired_before_marker_read() {
        let root = std::env::temp_dir().join(format!(
            "radiance-journal-stage-recovery-{}",
            std::process::id()
        ));
        radiance_platform::fs::create_private_directories(&root).unwrap();
        let stage = root.join(JOURNAL_STAGING);
        let journal = root.join("4.resume");
        let marker = journal.with_extension("resume-protected");
        let file = create_new_private(&stage).unwrap();
        file.sync_all().unwrap();
        fs::hard_link(&stage, &marker).unwrap();
        drop(file);

        let writer = staging_lock(&root, true).unwrap();
        assert!(marker_state(&journal).is_err());
        assert!(stage.exists());
        assert_eq!(link_count(&fs::metadata(&marker).unwrap()), 2);
        drop(writer);
        assert!(matches!(
            marker_state(&journal).unwrap(),
            MarkerState::Active(_)
        ));
        assert!(!stage.exists());
        assert_eq!(link_count(&fs::metadata(&marker).unwrap()), 1);
        assert!(!compact_journal_staging(&root).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}
