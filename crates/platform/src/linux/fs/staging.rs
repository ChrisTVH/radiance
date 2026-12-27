//! A single recoverable publication staging name per metadata family.
//! Older Radiance releases use different temporary names and cannot race
//! reuse of this reserved namespace. Never sweep a generic temporary name.
use super::{
    FileIdentity, create_new_private, is_private, link_count, owner_id, private_open_options,
};
use std::{
    fs::{self, File, Metadata},
    io::{self, Write},
    path::{Path, PathBuf},
};

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid private publication stage",
    )
}

fn valid(meta: &Metadata, owner: u32, links: u64) -> bool {
    meta.is_file() && is_private(meta) && owner_id(meta) == owner && link_count(meta) <= links
}

/// An exclusively leased, private staging file within an app-owned directory.
/// The caller still owns publication policy and directory synchronization.
pub struct PrivateStage {
    _lock: File,
    directory: PathBuf,
    lock_path: PathBuf,
    path: PathBuf,
    identity: FileIdentity,
    file: Option<File>,
}

impl PrivateStage {
    pub fn begin(directory: &Path, family: &str) -> io::Result<Self> {
        if family.is_empty()
            || family.len() > 64
            || !family
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(invalid());
        }
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || super::unix_mode(&metadata) & 0o022 != 0 {
            return Err(invalid());
        }
        let owner = owner_id(&metadata);
        let lock_path = directory.join(format!(".radiance-{family}-stage-v1.lock"));
        let lock = match private_open_options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let before = fs::symlink_metadata(&lock_path)?;
                if !valid(&before, owner, 1) || before.len() != 0 {
                    return Err(invalid());
                }
                let file = private_open_options()
                    .read(true)
                    .write(true)
                    .open(&lock_path)?;
                if !super::same_file(&before, &file.metadata()?) {
                    return Err(invalid());
                }
                file
            }
            Err(e) => return Err(e),
        };
        lock.lock()?;
        let meta = lock.metadata()?;
        if !valid(&meta, owner, 1)
            || meta.len() != 0
            || !FileIdentity::from_metadata(&meta).matches(&lock_path)
        {
            return Err(invalid());
        }
        let path = directory.join(format!(".radiance-{family}-stage-v1.tmp"));
        match fs::symlink_metadata(&path) {
            Ok(meta)
                if valid(&meta, owner, 2) && FileIdentity::from_metadata(&meta).matches(&path) =>
            {
                // A second link may be a completed non-replacing publication.
                // Unlink only the precisely reserved staging alias.
                fs::remove_file(&path)?;
            }
            Ok(_) => return Err(invalid()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let file = create_new_private(&path)?;
        let identity = FileIdentity::from_metadata(&file.metadata()?);
        Ok(Self {
            _lock: lock,
            directory: directory.to_owned(),
            lock_path,
            path,
            identity,
            file: Some(file),
        })
    }

    /// Sync the bytes and publish without following destination symlinks.
    /// The caller synchronizes the directory at the existing commit point.
    pub fn publish(mut self, destination: &Path, replace: bool) -> io::Result<File> {
        if destination.parent() != Some(self.directory.as_path())
            || destination == self.path
            || destination == self.lock_path
        {
            return Err(invalid());
        }
        let file = self.file.take().ok_or_else(invalid)?;
        file.sync_all()?;
        if !self.identity.matches(&self.path) {
            return Err(invalid());
        }
        if replace {
            fs::rename(&self.path, destination)?;
        } else {
            fs::hard_link(&self.path, destination)?;
            fs::remove_file(&self.path)?;
        }
        Ok(file)
    }
}

impl Write for PrivateStage {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.as_mut().ok_or_else(invalid)?.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().ok_or_else(invalid)?.flush()
    }
}

impl Drop for PrivateStage {
    fn drop(&mut self) {
        if self.identity.matches(&self.path) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn interrupted_stage_reuse_preserves_published_alias_and_foreign_files() {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let dir = root.path();
        let stage = dir.join(".radiance-test-stage-v1.tmp");
        let old = dir.join("old");
        create_new_private(&stage)
            .unwrap()
            .write_all(b"old")
            .unwrap();
        fs::hard_link(&stage, &old).unwrap();
        let new = dir.join("new");
        let mut writer = PrivateStage::begin(dir, "test").unwrap();
        writer.write_all(b"new").unwrap();
        writer.publish(&new, false).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"old");
        assert_eq!(fs::read(&new).unwrap(), b"new");
        assert!(!stage.exists());
        symlink(&old, &stage).unwrap();
        assert!(PrivateStage::begin(dir, "test").is_err());
        assert_eq!(fs::read(&old).unwrap(), b"old");
    }
}
