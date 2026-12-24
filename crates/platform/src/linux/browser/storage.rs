//! Private persistent WebKit profile directories and process leases.

use super::vault::MountedVault;
pub use super::vault::{
    OVERHEAD, VaultActivity, begin_vault_operation, drain_pending_vaults, open_record,
    read_private_record, reject_legacy, seal_record, vaults_drained,
};
use crate::fs as native_fs;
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
    retirement: Option<(MountedVault, File, VaultActivity)>,
}

impl Drop for ProfileLease {
    fn drop(&mut self) {
        if let Some((vault, lock, activity)) = self.retirement.take() {
            super::vault::retire(vault, lock, activity);
        }
    }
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
        let activity = begin_vault_operation();
        let lock = self.lock()?;
        let vault = MountedVault::open(&self.folder())?;
        let data = vault.path().join("data");
        let cache = vault.path().join("cache");
        let cookies = data.join("cookies.sqlite");
        let lease = ProfileLease {
            data,
            cache,
            cookies,
            retirement: Some((vault, lock, activity)),
        };
        // Even errors during initialization must retire the mounted lease.
        private_directory(&lease.data, true)?;
        private_directory(&lease.cache, true)?;
        ensure_private_file(&lease.cookies)?;
        Ok(lease)
    }

    /// Hold the same lease as a live session while the caller commits a
    /// deletion decision and removes the directory. Reject unsafe paths first.
    pub fn prepare_removal(&self) -> io::Result<ProfileRemoval> {
        let lock = self.lock()?;
        match private_directory(&self.folder(), false) {
            Ok(()) => MountedVault::ensure_closed(&self.folder())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(ProfileRemoval {
            storage: self.clone(),
            _lock: lock,
        })
    }
}

/// A missing catalog must not reset profile IDs while an older vault (or
/// its session lock) still exists. Only examine names, never profile data.
pub fn has_profile_allocations(root: &Path) -> io::Result<bool> {
    private_directory(root, false)?;
    let base = root.join("browser-profiles");
    match private_directory(&base, false) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(base)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let id = name
            .strip_prefix(".session-")
            .and_then(|name| name.strip_suffix(".lock"))
            .unwrap_or(name);
        if id
            .parse::<u64>()
            .is_ok_and(|number| number > 0 && id == number.to_string())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Recover only stale mounts from an earlier process. An occupied profile
/// lock means another session is still alive and must not be disturbed. This
/// does not open the keyring or unlock any new vault.
pub fn recover_stale_vaults(root: &Path) -> io::Result<()> {
    private_directory(root, false)?;
    let base = root.join("browser-profiles");
    match private_directory(&base, false) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(&base)? {
        let entry = entry?;
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u64>().ok())
        else {
            continue;
        };
        if id == 0 || entry.file_name() != std::ffi::OsStr::new(&id.to_string()) {
            continue;
        }
        let storage = ProfileStorage::new(root, id);
        let folder = storage.folder();
        private_directory(&folder, false)?;
        if !folder.join("mount").try_exists()? {
            continue;
        }
        let _lock = match storage.lock() {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            Err(error) => return Err(error),
        };
        MountedVault::ensure_closed(&folder)?;
    }
    Ok(())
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
            Ok(()) => {
                MountedVault::ensure_closed(&folder)?;
                fs::remove_dir_all(folder)?;
            }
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
pub(crate) fn assert_isolated_keyring() {
    assert!(
        std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                "string:org.radiance.TestKeyring"
            ])
            .output()
            .is_ok_and(|output| output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
        "Use tools/utils/test-browser-vault.sh"
    );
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
    fn unencrypted_profile_files_are_rejected_without_opening_or_deleting_them() {
        let (_temp, root) = root();
        for name in ["data", "cache"] {
            let storage = ProfileStorage::new(&root, if name == "data" { 92 } else { 93 });
            let legacy = storage.folder().join(name);
            native_fs::create_private_directories(&legacy).unwrap();
            fs::write(legacy.join("sample"), b"legacy fixture").unwrap();
            assert_eq!(
                storage.open().unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
            assert_eq!(fs::read(legacy.join("sample")).unwrap(), b"legacy fixture");
            assert!(!storage.folder().join("ciphertext").exists());
            assert!(!storage.folder().join("key-id").exists());
        }
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn busy_native_handle_retains_profile_lock_until_vault_closes() {
        assert_isolated_keyring();
        let (_temp, root) = root();
        let storage = ProfileStorage::new(&root, 91);
        let lease = storage.open().unwrap();
        let data = lease.data.clone();
        let file = File::open(&lease.cookies).unwrap();
        drop(lease);
        assert!(data.exists(), "open handle must prevent ordinary unmount");
        assert!(
            storage.prepare_removal().is_err(),
            "pending retirement must retain lock"
        );
        drop(file);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let removal = loop {
            match storage.prepare_removal() {
                Ok(removal) => break removal,
                Err(error) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "vault did not retire: {error}"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        };
        assert!(!data.exists());
        removal.finish().unwrap();
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn separate_profile_leases_and_deletion_preserve_other_data() {
        assert_isolated_keyring();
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
    #[ignore = "requires isolated Secret Service fixture"]
    fn symlinked_profile_is_not_opened_or_removed() {
        assert_isolated_keyring();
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
