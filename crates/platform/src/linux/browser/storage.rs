//! Private persistent WebKit profile directories and process leases.

#[cfg(all(feature = "browser-storage", feature = "desktop"))]
pub use super::native_metadata::NativeMetadataBoundary;
#[cfg(all(feature = "browser-storage", feature = "desktop"))]
pub use super::native_spool::{
    NATIVE_ROOT, NativeSpool, discard_empty_native_spool, discard_empty_native_spool_after_receipt,
    native_spool_has_space, recover_stale_native_spools, valid_native_spool_path,
};
use super::vault::MountedVault;
#[cfg(feature = "desktop")]
pub use super::vault::check_record_key_presence;
pub use super::vault::{
    KeyringError, OVERHEAD, RecordCipher, VaultActivity, begin_vault_operation, check_keyring,
    drain_pending_vaults, open_record, quiesce_vaults_for_process_exit, read_private_record,
    reject_legacy, seal_record, vault_operations_idle, vaults_drained,
};
use crate::fs as native_fs;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Prepare a private, unpublished data directory. Refuse to replace any
/// existing generation; only the temporary directory created here can be
/// cleaned after an ordinary error or consent cancellation.
#[cfg(feature = "desktop")]
pub fn stage_generation<T>(
    destination: &Path,
    prepare: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    let base = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    private_directory(base, false)?;
    let stage = tempfile::Builder::new()
        .prefix(".radiance-browser-generation-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(base)?;
    let handle = native_fs::open_directory(stage.path())?;
    let identity = handle.metadata()?;
    let result = prepare(stage.path());
    if !fs::symlink_metadata(stage.path()).is_ok_and(|info| native_fs::same_file(&identity, &info))
    {
        // A removed or replaced name is no longer ours to clean up.
        let _ = stage.keep();
        return Err(io::ErrorKind::InvalidData.into());
    }
    let result = result?;
    native_fs::sync_directory_handle(&handle)?;
    renameat_with(CWD, stage.path(), CWD, destination, RenameFlags::NOREPLACE)?;
    let _ = stage.keep();
    Ok(result)
}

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
    retirement: Option<(MountedVault, VaultActivity)>,
}

impl Drop for ProfileLease {
    fn drop(&mut self) {
        if let Some((vault, activity)) = self.retirement.take() {
            super::vault::retire(vault, activity);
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
        let _opening = begin_vault_operation();
        let lock = self.lock()?;
        self.open_locked(lock)
    }

    /// Inspect a previously allocated profile only. A history read must not
    /// create a new vault for a profile that has never browsed.
    pub fn open_existing(&self) -> io::Result<Option<ProfileLease>> {
        private_directory(&self.root, false)?;
        match private_directory(&self.base(), false) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        match private_directory(&self.folder(), false) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let _opening = begin_vault_operation();
        let lock = self.lock()?;
        match private_directory(&self.folder(), false) {
            Ok(()) => {
                let lease =
                    Self::lease_from_vault(MountedVault::open_existing(&self.folder(), lock)?);
                private_directory(&lease.data, false)?;
                Ok(Some(lease))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn open_locked(&self, lock: File) -> io::Result<ProfileLease> {
        let lease = Self::lease_from_vault(MountedVault::open(&self.folder(), lock)?);
        // Even errors during initialization must retire the mounted lease.
        private_directory(&lease.data, true)?;
        private_directory(&lease.cache, true)?;
        ensure_private_file(&lease.cookies)?;
        Ok(lease)
    }

    fn lease_from_vault(vault: MountedVault) -> ProfileLease {
        let data = vault.path().join("data");
        let cache = vault.path().join("cache");
        let cookies = data.join("cookies.sqlite");
        ProfileLease {
            data,
            cache,
            cookies,
            retirement: Some((vault, super::vault::begin_vault_lease())),
        }
    }

    /// Hold the same lease as a live session while the caller commits a
    /// deletion decision and removes the directory. Reject unsafe paths first.
    pub fn prepare_removal(&self) -> io::Result<ProfileRemoval> {
        let lock = self.lock()?;
        match private_directory(&self.folder(), false) {
            Ok(()) => MountedVault::ensure_closed(&self.folder(), &lock)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(ProfileRemoval {
            storage: self.clone(),
            lock,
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
    recover_stale_vaults_with_budget(root, std::time::Duration::from_secs(6))
}

/// After a confirmed helper exit, a WebKit child or system core dump may
/// briefly retain a file in a stale mount. Keep the same normal unmount and
/// per-profile lock checks, but allow the busy mount a bounded grace period.
pub fn recover_stale_vaults_after_exit(root: &Path) -> io::Result<()> {
    recover_stale_vaults_with_budget(root, std::time::Duration::from_secs(30))
}

fn recover_stale_vaults_with_budget(root: &Path, budget: std::time::Duration) -> io::Result<()> {
    private_directory(root, false)?;
    let base = root.join("browser-profiles");
    match private_directory(&base, false) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let mut first_error = None;
    let mut pending = Vec::new();
    for entry in fs::read_dir(&base)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                first_error.get_or_insert(error);
                continue;
            }
        };
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u64>().ok())
        else {
            continue;
        };
        if id != 0 && entry.file_name() == std::ffi::OsStr::new(&id.to_string()) {
            pending.push(id);
        }
    }
    pending.sort_unstable();
    let result = recover_profiles(pending, budget, |id| recover_profile(root, id));
    first_error.map_or(result, Err)
}

/// Only busy recognized mounts are retried. Never retry unsafe paths or
/// bypass another owner's lock, even after the failed helper has exited.
fn recover_profiles(
    mut pending: Vec<u64>,
    budget: std::time::Duration,
    mut recover: impl FnMut(u64) -> io::Result<bool>,
) -> io::Result<()> {
    use std::time::{Duration, Instant};
    let mut first_error = None;
    let start = Instant::now();
    let deadline = start + budget;
    let occupied_deadline = start + Duration::from_millis(500).min(budget);
    while !pending.is_empty() {
        let mut retry = Vec::new();
        for id in pending.drain(..) {
            match recover(id) {
                Ok(true) => {}
                // An occupied lock is not a recovery failure: the active
                // owner may be another instance of Radiance.
                Ok(false) if Instant::now() < occupied_deadline => retry.push(id),
                Ok(false) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    retry.push(id);
                }
                Err(error) => {
                    // A malformed or foreign mount must not prevent
                    // independent recognized vaults from being recovered.
                    first_error.get_or_insert(error);
                }
            }
        }
        pending = retry;
        if !pending.is_empty() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    first_error.map_or(Ok(()), Err)
}

// true: no recognized mount remains; false: its lock belongs to another
// owner. Always revalidate the mount and directory under the session lock.
fn recover_profile(root: &Path, id: u64) -> io::Result<bool> {
    let storage = ProfileStorage::new(root, id);
    let folder = storage.folder();
    match private_directory(&folder, false) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    }
    // Mountinfo is authoritative even for disconnected FUSE mountpoints,
    // which may return ENOTCONN to every filesystem metadata operation.
    if !MountedVault::is_mounted(&folder)? {
        return Ok(true);
    }
    let lock = match storage.lock() {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
        Err(error) => return Err(error),
    };
    match private_directory(&folder, false) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    }
    MountedVault::ensure_closed(&folder, &lock)?;
    Ok(true)
}

pub struct ProfileRemoval {
    storage: ProfileStorage,
    lock: File,
}

impl ProfileRemoval {
    /// Idempotent so the catalog can replay a durable deletion decision.
    pub fn finish(self) -> io::Result<()> {
        let folder = self.storage.folder();
        match private_directory(&folder, false) {
            Ok(()) => {
                MountedVault::ensure_closed(&folder, &self.lock)?;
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
fn open_private_lock(path: &Path) -> io::Result<File> {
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
    Ok(file)
}

pub fn lock_private_file(path: &Path) -> io::Result<File> {
    let file = open_private_lock(path)?;
    file.try_lock()?;
    Ok(file)
}

/// Hold a stable shared lease without blocking another process's UI.
pub fn lock_private_file_shared(path: &Path) -> io::Result<File> {
    let file = open_private_lock(path)?;
    file.try_lock_shared()?;
    Ok(file)
}

#[cfg(test)]
mod recovery_budget_tests {
    use super::*;
    use std::time::Duration;

    #[cfg(feature = "desktop")]
    #[test]
    fn generation_stage_cancellation_does_not_consume_names_or_replace_data() {
        let base = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()
            .unwrap();
        let published = base.path().join("generation");
        for _ in 0..33 {
            let result: io::Result<()> = stage_generation(&published, |stage| {
                fs::write(stage.join("synthetic"), b"unpublished")?;
                Err(io::ErrorKind::PermissionDenied.into())
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        assert_eq!(fs::read_dir(base.path()).unwrap().count(), 0);
        stage_generation(&published, |dir| fs::write(dir.join("marker"), b"original")).unwrap();
        assert_eq!(
            stage_generation(&published, |dir| fs::write(dir.join("marker"), b"new"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(published.join("marker")).unwrap(), b"original");
        assert_eq!(fs::read_dir(base.path()).unwrap().count(), 1);
    }

    #[test]
    fn retry_busy_mount_without_repeating_invalid_or_foreign_profiles() {
        let mut calls = Vec::new();
        let result = recover_profiles(vec![1, 2, 3], Duration::from_secs(1), |id| {
            calls.push(id);
            match id {
                1 if calls.iter().filter(|&&value| value == 1).count() == 1 => {
                    Err(io::Error::from(io::ErrorKind::WouldBlock))
                }
                2 => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
                _ => Ok(true),
            }
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(calls, [1, 2, 3, 1]);
        let mut calls = 0;
        let result = recover_profiles(vec![1], Duration::ZERO, |_| {
            calls += 1;
            Err(io::Error::from(io::ErrorKind::WouldBlock))
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(calls, 1);
    }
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
        "Use tools/bash/verification/test-browser-vault.sh"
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

    const ABANDONED_FIXTURE_ROOT: &str = "RADIANCE_ABANDONED_PROFILE_FIXTURE_ROOT";

    #[test]
    #[ignore = "private crash fixture launched by stale_recovery_preserves_active_and_foreign_profiles"]
    fn abandoned_profile_fixture() {
        let Some(root) = std::env::var_os(ABANDONED_FIXTURE_ROOT).map(PathBuf::from) else {
            return;
        };
        assert_isolated_keyring();
        assert!(root.starts_with(std::env::temp_dir()));
        assert_eq!(
            fs::read(root.join("recovery-fixture")).unwrap(),
            b"synthetic"
        );
        let storage = ProfileStorage::new(&root, 3);
        let lease = storage.open().unwrap();
        fs::write(lease.data.join("sample"), b"abandoned fixture").unwrap();
        // Model a process exit without invoking ProfileLease::drop. The
        // parent can recover the mount only after this test child exits.
        std::process::exit(0);
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture and FUSE"]
    fn stale_recovery_preserves_active_and_foreign_profiles() {
        use std::{process::Command, time::Duration};
        assert_isolated_keyring();
        let (_temp, root) = root();
        fs::write(root.join("recovery-fixture"), b"synthetic").unwrap();
        let active = ProfileStorage::new(&root, 2);
        let active_lease = active.open().unwrap();
        fs::write(active_lease.data.join("sample"), b"active profile").unwrap();
        let unrelated = root.join("unrelated");
        native_fs::create_private_directories(&unrelated).unwrap();
        fs::write(unrelated.join("keep"), b"untouched").unwrap();
        symlink(&unrelated, ProfileStorage::new(&root, 1).folder()).unwrap();

        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "linux::browser::storage::tests::abandoned_profile_fixture",
                "--ignored",
                "--nocapture",
            ])
            .env(ABANDONED_FIXTURE_ROOT, &root)
            .status()
            .unwrap();
        assert!(status.success());
        let abandoned = ProfileStorage::new(&root, 3);
        assert!(MountedVault::is_mounted(&abandoned.folder()).unwrap());
        let mount = abandoned.folder().join("mount");
        // Simulate a native child retaining a file briefly after its owner
        // exited. Only ordinary unmount is permitted, then retry.
        let busy = File::open(mount.join("data/sample")).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(busy);
        });
        assert!(
            recover_stale_vaults(&root).is_err(),
            "unsafe symlink must be reported"
        );
        release.join().unwrap();
        assert!(
            !MountedVault::is_mounted(&abandoned.folder()).unwrap(),
            "an earlier malformed profile must not prevent stale recovery"
        );
        assert!(MountedVault::is_mounted(&active.folder()).unwrap());
        assert_eq!(
            fs::read(active_lease.data.join("sample")).unwrap(),
            b"active profile"
        );
        assert_eq!(fs::read(unrelated.join("keep")).unwrap(), b"untouched");
        let reopened = abandoned.open().unwrap();
        assert_eq!(
            fs::read(reopened.data.join("sample")).unwrap(),
            b"abandoned fixture"
        );
        drop(reopened);
        drop(active_lease);
        drain_pending_vaults(Duration::from_secs(10)).unwrap();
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
