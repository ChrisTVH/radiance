//! Private profile location and durable download discovery.

use radiance_platform::{dirs, fs as native_fs};
use radiance_storage::{RecoverablePartial, Recovery as StorageRecovery};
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
    pub timestamp: Option<SystemTime>,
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
        match RecoverablePartial::open(&self.journal(id))? {
            StorageRecovery::Partial(part) => {
                Ok(Some((part.url().to_owned(), part.destination().to_owned())))
            }
            StorageRecovery::Published { .. } => Ok(None),
        }
    }

    pub fn recover(&self) -> io::Result<Vec<RecoveredRow>> {
        let mut rows = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let path = entry.path();
            let Some(id) = path
                .extension()
                .filter(|ext| *ext == "resume")
                .and_then(|_| path.file_stem()?.to_str()?.parse::<u64>().ok())
            else {
                continue;
            };
            if path != self.journal(id) {
                continue;
            }
            let timestamp = entry.metadata().and_then(|info| info.modified()).ok();
            let (destination, received, total, completed) = match RecoverablePartial::open(&path) {
                Ok(StorageRecovery::Partial(part)) => (
                    part.destination().to_owned(),
                    part.offset(),
                    part.total(),
                    false,
                ),
                Ok(StorageRecovery::Published { destination, total }) => {
                    (destination, total, total, true)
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
                timestamp,
            });
        }
        rows.sort_unstable_by_key(|row| row.id);
        Ok(rows)
    }
}
