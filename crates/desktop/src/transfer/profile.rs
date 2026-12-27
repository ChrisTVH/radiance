//! Private profile location and durable download discovery.

use radiance_platform::{dirs, fs as native_fs};
use radiance_storage::{
    RecoverablePartial, Recovery as StorageRecovery, checkpoint_is_protected,
    checkpoint_requires_authentication, inspect_protected_checkpoint,
};
use std::{
    fs::{self, File},
    io,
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

    /// A malformed or inaccessible marker is not proof that a row is visible.
    pub fn hidden_marker(&self, id: u64) -> io::Result<bool> {
        let path = self.0.join(format!("{id}.hidden"));
        match fs::symlink_metadata(path) {
            Ok(metadata)
                if metadata.is_file()
                    && native_fs::is_private(&metadata)
                    && native_fs::link_count(&metadata) == 1
                    && metadata.len() == 0
                    && native_fs::owner_id(&metadata)
                        == native_fs::owner_id(&fs::symlink_metadata(&self.0)?) =>
            {
                Ok(true)
            }
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid history marker",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The same stable inode coordinates discovery, history publication and
    /// retirement. Never unlink it, including when all rows have been removed.
    pub fn history_lock(&self) -> io::Result<File> {
        let path = self.0.join(".history-stage-v1.lock");
        let file = match native_fs::private_open_options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let before = fs::symlink_metadata(&path)?;
                if !before.is_file()
                    || !native_fs::is_private(&before)
                    || native_fs::link_count(&before) != 1
                    || before.len() != 0
                    || native_fs::owner_id(&before)
                        != native_fs::owner_id(&fs::symlink_metadata(&self.0)?)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid history lock",
                    ));
                }
                let file = native_fs::private_open_options()
                    .read(true)
                    .write(true)
                    .open(&path)?;
                if !native_fs::same_file(&before, &file.metadata()?) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "history lock changed",
                    ));
                }
                file
            }
            Err(error) => return Err(error),
        };
        Ok(file)
    }

    /// These writers all held the profile directory's exclusive lock in
    /// version 26.12.90 as well. No other legacy staging family is eligible.
    pub fn is_coordinated_staging(path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        [
            ".source-",
            ".browser-ready-",
            ".browser-sources-",
            ".scheduled-downloads-",
            ".site-rules-",
        ]
        .into_iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .and_then(|suffix| suffix.split_once('-'))
        .is_some_and(|(pid, serial)| {
            pid.parse::<u32>()
                .is_ok_and(|value| value != 0 && value.to_string() == pid)
                && serial
                    .parse::<u64>()
                    .is_ok_and(|value| value.to_string() == serial)
        })
    }

    /// Reap only a bounded set of already discovered temporary names when
    /// every cooperating writer (including the prior release) is excluded.
    pub fn compact_coordinated_staging(&self, paths: &[PathBuf]) -> io::Result<()> {
        let directory = native_fs::open_directory(&self.0)?;
        directory.try_lock()?;
        let owner = native_fs::owner_id(&directory.metadata()?);
        let mut changed = false;
        for path in paths.iter().take(16) {
            if path.parent() != Some(self.0.as_path()) || !Self::is_coordinated_staging(path) {
                continue;
            }
            if let Ok(metadata) = fs::symlink_metadata(path)
                && metadata.is_file()
                && native_fs::is_private(&metadata)
                && native_fs::link_count(&metadata) == 1
                && native_fs::owner_id(&metadata) == owner
                && fs::remove_file(path).is_ok()
            {
                changed = true;
            }
        }
        if changed {
            native_fs::sync_directory_handle(&directory)?;
        }
        Ok(())
    }

    fn require_visible(&self, id: u64) -> io::Result<()> {
        match self.hidden_marker(id)? {
            false => Ok(()),
            true => Err(io::Error::new(io::ErrorKind::NotFound, "history is hidden")),
        }
    }

    pub fn restart_source(&self, id: u64) -> io::Result<Option<(String, PathBuf)>> {
        self.require_visible(id)?;
        let journal = self.journal(id);
        let recovery = if Self::protected_journal(&journal)? {
            RecoverablePartial::open_protected(&journal)?
        } else {
            RecoverablePartial::open_unprotected(&journal)?
        };
        Ok(Self::source(recovery))
    }

    pub fn restart_source_unprotected(&self, id: u64) -> io::Result<Option<(String, PathBuf)>> {
        self.require_visible(id)?;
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
                && matches!(self.hidden_marker(id), Ok(false))
                && Self::protected_journal(&path).unwrap_or(true)
            {
                ids.push(id);
            } else if let Some(id) = path
                .extension()
                .filter(|ext| *ext == "resume-protected")
                .and_then(|_| path.file_stem()?.to_str()?.parse::<u64>().ok())
                && path == self.journal(id).with_extension("resume-protected")
                && matches!(self.hidden_marker(id), Ok(false))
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
            if !matches!(self.hidden_marker(id), Ok(false)) {
                continue;
            }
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
            // Opening an ordinary journal can reconcile/truncate its partial.
            // Serialize that operation with new history retirements, but do
            // not make startup wait behind an unrelated history publication.
            let Ok(lock) = self.history_lock() else {
                continue;
            };
            if lock.try_lock_shared().is_err() || !matches!(self.hidden_marker(id), Ok(false)) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_storage::PartialFile;
    use std::io::Write;

    #[test]
    fn legacy_staging_cleanup_requires_the_writer_lock_and_exact_private_names() {
        let root =
            std::env::temp_dir().join(format!("radiance-discovery-staging-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = root.join(".source-123-4");
        let legacy_history = root.join(".history-123-4");
        let unknown = root.join(".source-123-04");
        let link = root.join(".browser-ready-123-5");
        for file in [&path, &legacy_history, &unknown] {
            native_fs::create_new_private(file).unwrap();
        }
        std::os::unix::fs::symlink(&legacy_history, &link).unwrap();
        let paths = [
            path.clone(),
            legacy_history.clone(),
            unknown.clone(),
            link.clone(),
        ];
        let writer = native_fs::open_directory(&root).unwrap();
        writer.lock().unwrap();
        assert!(profile.compact_coordinated_staging(&paths).is_err());
        assert!(path.exists());
        drop(writer);
        profile.compact_coordinated_staging(&paths).unwrap();
        assert!(!path.exists());
        assert!(legacy_history.exists());
        assert!(unknown.exists());
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hidden_or_uncertain_rows_are_excluded_before_recovery_mutates_the_partial() {
        let root =
            std::env::temp_dir().join(format!("radiance-discovery-hidden-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        for (id, malformed) in [(123, false), (124, true)] {
            let mut partial = PartialFile::create(&root.join(format!("download-{id}")))
                .unwrap()
                .enroll(
                    &profile.journal(id),
                    "https://example.test/file",
                    "\"test\"",
                    10,
                )
                .unwrap();
            partial.write_all(b"abc").unwrap();
            partial.checkpoint().unwrap();
            partial.write_all(b"tail").unwrap();
            drop(partial);
            let marker = root.join(format!("{id}.hidden"));
            let mut marker_file = native_fs::create_new_private(&marker).unwrap();
            if malformed {
                marker_file.write_all(b"unknown").unwrap();
            }
            marker_file.sync_all().unwrap();
        }
        let before = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "part")
            })
            .map(|entry| (entry.path(), fs::read(entry.path()).unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(before.len(), 2);
        assert!(before.iter().all(|(_, bytes)| bytes == b"abctail"));
        assert!(profile.recover().unwrap().is_empty());
        assert!(profile.protected_journals().unwrap().is_empty());
        assert!(profile.restart_source_unprotected(123).is_err());
        assert!(profile.restart_source_unprotected(124).is_err());
        for (path, bytes) in before {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
