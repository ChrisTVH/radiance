//! Private persistent WebKit profile directories and process leases.

use super::fs as native_fs;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileStorage {
    root: PathBuf,
    id: u64,
}

#[derive(Debug)]
pub struct ProfileLease {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub cookies: PathBuf,
    _lock: File,
}

impl ProfileStorage {
    pub fn new(root: &Path, id: u64) -> Self {
        Self {
            root: root.to_owned(),
            id,
        }
    }

    fn base(&self) -> PathBuf {
        self.root.join("browser-profiles")
    }

    fn folder(&self) -> PathBuf {
        self.base().join(self.id.to_string())
    }

    fn lock(&self) -> io::Result<File> {
        private_directory(&self.root, false)?;
        private_directory(&self.base(), true)?;
        lock_private_file(&self.base().join(format!(".session-{}.lock", self.id)))
    }

    /// A persistent profile is owned by one live native session. Any tabs
    /// using that profile should reuse its session, not open a second one.
    pub fn open(&self) -> io::Result<ProfileLease> {
        let lock = self.lock()?;
        let folder = self.folder();
        private_directory(&folder, true)?;
        let data = folder.join("data");
        let cache = folder.join("cache");
        private_directory(&data, true)?;
        private_directory(&cache, true)?;
        let cookies = data.join("cookies.sqlite");
        ensure_private_file(&cookies)?;
        Ok(ProfileLease {
            data,
            cache,
            cookies,
            _lock: lock,
        })
    }

    /// Hold the same lease as a live session while the caller commits a
    /// deletion decision and removes the directory. Reject unsafe paths first.
    pub fn prepare_removal(&self) -> io::Result<ProfileRemoval> {
        let lock = self.lock()?;
        match private_directory(&self.folder(), false) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(ProfileRemoval {
            storage: self.clone(),
            _lock: lock,
        })
    }
}

pub struct ProfileRemoval {
    storage: ProfileStorage,
    _lock: File,
}

impl ProfileRemoval {
    /// Idempotent so the catalog can replay a durable deletion decision.
    pub fn finish(self) -> io::Result<()> {
        let folder = self.storage.folder();
        match private_directory(&folder, false) {
            Ok(()) => fs::remove_dir_all(folder)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        native_fs::sync_directory(&self.storage.base())
    }
}

fn private_directory(path: &Path, create: bool) -> io::Result<()> {
    if create {
        native_fs::create_private_directories(path)?;
    }
    let info = fs::symlink_metadata(path)?;
    if !path.is_absolute() || !info.is_dir() || !native_fs::is_private(&info) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "browser directory is not private",
        ));
    }
    Ok(())
}

fn ensure_private_file(path: &Path) -> io::Result<()> {
    match native_fs::create_new_private(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let info = fs::symlink_metadata(path)?;
            if info.is_file() && native_fs::is_private(&info) && native_fs::link_count(&info) == 1 {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "browser file is not private",
                ))
            }
        }
        Err(error) => Err(error),
    }
}

/// Open a private file under an application-owned directory and keep an
/// exclusive process lock without truncating existing contents.
pub fn lock_private_file(path: &Path) -> io::Result<File> {
    ensure_private_file(path)?;
    let before = fs::symlink_metadata(path)?;
    let file = native_fs::private_open_options()
        .read(true)
        .write(true)
        .open(path)?;
    let after = file.metadata()?;
    if !after.is_file() || !native_fs::is_private(&after) || !native_fs::same_file(&before, &after)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "browser lock changed",
        ));
    }
    file.try_lock()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private");
        native_fs::create_private_directories(&path).unwrap();
        (temp, path)
    }

    #[test]
    fn separate_profile_leases_and_deletion_preserve_other_data() {
        let (_temp, root) = root();
        let first = ProfileStorage::new(&root, 1);
        let second = ProfileStorage::new(&root, 2);
        let lease = first.open().unwrap();
        let other = second.open().unwrap();
        assert_ne!(lease.data, other.data);
        fs::write(lease.data.join("sample"), b"first").unwrap();
        fs::write(other.data.join("sample"), b"second").unwrap();
        assert!(first.open().is_err());
        assert!(first.prepare_removal().is_err());
        drop(lease);
        first.prepare_removal().unwrap().finish().unwrap();
        assert!(!first.folder().exists());
        assert_eq!(fs::read(other.data.join("sample")).unwrap(), b"second");
        drop(other);
    }

    #[test]
    fn symlinked_profile_is_not_opened_or_removed() {
        let (_temp, root) = root();
        let storage = ProfileStorage::new(&root, 1);
        let lease = storage.open().unwrap();
        drop(lease);
        fs::remove_dir_all(storage.folder()).unwrap();
        let target = root.join("unrelated");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"untouched").unwrap();
        symlink(&target, storage.folder()).unwrap();
        assert!(storage.open().is_err());
        assert!(storage.prepare_removal().is_err());
        assert_eq!(fs::read(target.join("keep")).unwrap(), b"untouched");
    }
}
