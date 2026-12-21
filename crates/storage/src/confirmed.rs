use crate::file_identity::{Identity, canonical_file_path};
use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// A snapshot of an explicitly selected regular file. The parent directory
/// must be trusted, as with other path-based storage operations.
pub struct ConfirmedFile {
    path: PathBuf,
    file: File,
    captured: Fingerprint,
}

#[derive(Eq, PartialEq)]
struct Fingerprint {
    identity: Identity,
    changed: (i64, i64),
    modified: (i64, i64),
    size: u64,
}

impl Fingerprint {
    fn from(metadata: &Metadata) -> Self {
        Self {
            identity: Identity::from_metadata(metadata),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            size: metadata.len(),
        }
    }
}

impl ConfirmedFile {
    pub fn capture(path: &Path) -> io::Result<Option<Self>> {
        let path = match canonical_file_path(path) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let expected = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => Fingerprint::from(&metadata),
            Ok(_) => return Err(changed_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let file = File::open(&path)?;
        let target = Self {
            path,
            file,
            captured: expected,
        };
        target.verify()?;
        Ok(Some(target))
    }

    pub(super) fn matches_storage_signature(&self, signature: &str) -> io::Result<bool> {
        Ok(crate::unverified::signature(&self.file.metadata()?) == signature)
    }

    pub fn remove(self) -> io::Result<()> {
        self.file.try_lock()?;
        self.verify()?;
        fs::remove_file(&self.path)?;
        File::open(self.path.parent().expect("canonical file has a parent"))?.sync_all()
    }

    pub(super) fn verify_for_path(&self, path: &Path) -> io::Result<()> {
        if path != self.path {
            return Err(changed_file());
        }
        self.verify()
    }

    fn verify(&self) -> io::Result<()> {
        let metadata = fs::symlink_metadata(&self.path)?;
        if canonical_file_path(&self.path)? != self.path
            || !metadata.is_file()
            || Fingerprint::from(&metadata) != self.captured
            || Fingerprint::from(&self.file.metadata()?) != self.captured
        {
            return Err(changed_file());
        }
        Ok(())
    }
}

fn changed_file() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "confirmed file changed or is not a regular file",
    )
}
