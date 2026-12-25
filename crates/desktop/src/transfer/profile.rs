//! Private profile location and durable download discovery.

use radiance_platform::{dirs, fs as native_fs};
use radiance_storage::{
    RecoverablePartial, Recovery as StorageRecovery, checkpoint_is_protected,
    checkpoint_requires_authentication, inspect_protected_checkpoint,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug)]
pub struct Profile(PathBuf);

pub struct RecoveredRow {
    pub id: u64,
    pub destination: PathBuf,
    pub received: u64,
    pub total: u64,
    pub completed: bool,
    pub segmented: bool,
    pub timestamp: Option<SystemTime>,
    /// Metadata from an encrypted or legacy browser checkpoint is discovery
    /// only until the worker authenticates it. Startup never opens the keyring.
    pub unverified: bool,
}

impl Profile {
    pub fn system() -> io::Result<Self> {
        let state = dirs::state_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no state directory"))?;
        Self::open(&state.join("radiance"))
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        native_fs::create_private_directories(path)?;
        let info = fs::symlink_metadata(path)?;
        if !info.is_dir() || !native_fs::is_private(&info) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "recovery directory is not private",
            ));
        }
        Ok(Self(path.canonicalize()?))
    }

    pub fn directory(&self) -> &Path {
        &self.0
    }

    pub fn journal(&self, id: u64) -> PathBuf {
        self.0.join(format!("{id}.resume"))
    }

    pub fn restart_source(&self, id: u64) -> io::Result<Option<(String, PathBuf)>> {
        let journal = self.journal(id);
        let recovery = if Self::protected_journal(&journal)? {
            RecoverablePartial::open_protected(&journal)?
        } else {
            RecoverablePartial::open_unprotected(&journal)?
        };
        Ok(Self::source(recovery))
    }

    pub fn restart_source_unprotected(&self, id: u64) -> io::Result<Option<(String, PathBuf)>> {
        Ok(Self::source(RecoverablePartial::open_unprotected(
            &self.journal(id),
        )?))
    }

    fn source(recovery: StorageRecovery) -> Option<(String, PathBuf)> {
        match recovery {
            StorageRecovery::Partial(part) => {
                Some((part.url().to_owned(), part.destination().to_owned()))
            }
            StorageRecovery::Published { .. } => None,
        }
    }

    pub fn protected_journal(journal: &Path) -> io::Result<bool> {
        checkpoint_is_protected(journal)
    }

    pub fn requires_protected_checkpoint(journal: &Path) -> io::Result<bool> {
        checkpoint_requires_authentication(journal)
    }

    pub fn protected_journals(&self) -> io::Result<Vec<u64>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let path = entry?.path();
            if let Some(id) = self.journal_id(&path)
                && Self::protected_journal(&path).unwrap_or(true)
            {
                ids.push(id);
            } else if let Some(id) = path
                .extension()
                .filter(|ext| *ext == "resume-protected")
                .and_then(|_| path.file_stem()?.to_str()?.parse::<u64>().ok())
                && path == self.journal(id).with_extension("resume-protected")
                && Self::requires_protected_checkpoint(&self.journal(id)).unwrap_or(true)
            {
                // A live marker with a missing journal still represents an
                // unverified transfer. A structurally retired marker with no
                // journal is not a recovery row; its proof is authenticated
                // before any operation that relies on the journal's absence.
                ids.push(id);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    fn journal_id(&self, path: &Path) -> Option<u64> {
        let id = path
            .extension()
            .filter(|ext| *ext == "resume")
            .and_then(|_| path.file_stem()?.to_str()?.parse::<u64>().ok())?;
        (path == self.journal(id)).then_some(id)
    }

    pub fn recover(&self) -> io::Result<Vec<RecoveredRow>> {
        let mut rows = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let path = entry.path();
            let Some(id) = self.journal_id(&path) else {
                continue;
            };
            let timestamp = entry.metadata().and_then(|info| info.modified()).ok();
            if Self::protected_journal(&path).unwrap_or(true) {
                if let Ok(Some(hint)) = inspect_protected_checkpoint(&path, true) {
                    rows.push(RecoveredRow {
                        id,
                        destination: hint.destination,
                        received: hint.received,
                        total: hint.total,
                        completed: false,
                        segmented: false,
                        timestamp,
                        unverified: true,
                    });
                }
                continue;
            }
            let (destination, received, total, completed, segmented) =
                match RecoverablePartial::open_unprotected(&path) {
                    Ok(StorageRecovery::Partial(part)) => (
                        part.destination().to_owned(),
                        part.durable_bytes(),
                        part.total(),
                        false,
                        part.is_segmented(),
                    ),
                    Ok(StorageRecovery::Published { destination, total }) => {
                        (destination, total, total, true, false)
                    }
                    // Leave invalid, missing, or actively locked files in place.
                    Err(_) => continue,
                };
            rows.push(RecoveredRow {
                id,
                destination,
                received,
                total,
                completed,
                segmented,
                timestamp,
                unverified: false,
            });
        }
        rows.sort_unstable_by_key(|row| row.id);
        Ok(rows)
    }
}
