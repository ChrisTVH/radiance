use super::envelope::{ENVELOPE_LIMIT, RETIREMENT_LIMIT, retired_ciphertext};
use super::invalid;
#[cfg(test)]
use super::{envelope::Protection, record::Record};
use crate::file_identity::{Identity, file_name};
use radiance_platform::fs::{create_new_private, is_private, link_count, sync_directory};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_JOURNAL: AtomicU64 = AtomicU64::new(0);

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
    let metadata = file.metadata()?;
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

pub(crate) fn write_private(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let directory = parent(path)?;
    for _ in 0..128 {
        let serial = NEXT_JOURNAL.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".radiance-journal-{}-{serial:016x}.tmp",
            std::process::id()
        ));
        if temporary == path {
            continue;
        }
        let mut file = match create_new_private(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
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
        return result;
    }
    Err(io::Error::other(
        "could not allocate a journal staging file",
    ))
}
