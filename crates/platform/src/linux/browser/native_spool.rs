//! A download-specific encrypted staging vault, independent of browser
//! profile identity and lifetime. The caller owns this lease until the native
//! writer reports terminal status and publication/history are settled.
mod retirement;

use super::storage::lock_private_file;
use super::vault::{MountedVault, VaultActivity, begin_vault_lease, begin_vault_operation, retire};
use crate::fs as native;
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub const NATIVE_ROOT: &str = "native-downloads";
const BODY: &str = "body";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid native spool identity")
}

fn private_dir(path: &Path, create: bool) -> io::Result<()> {
    if create {
        native::create_private_directories(path)?;
    }
    let meta = fs::symlink_metadata(path)?;
    if !path.is_absolute() || !meta.is_dir() || !native::is_private(&meta) {
        return Err(invalid());
    }
    Ok(())
}

fn folder(root: &Path, id: u64) -> io::Result<PathBuf> {
    if id == 0 || root.canonicalize()? != root {
        return Err(invalid());
    }
    private_dir(root, false)?;
    let base = root.join(NATIVE_ROOT);
    private_dir(&base, true)?;
    Ok(base.join(id.to_string()))
}

/// Conservative preflight for the encrypted copy plus the final byte-only
/// stage. This cannot reserve disk space against other processes; a later
/// ENOSPC remains a terminal storage failure, never an HTTP retry.
pub fn native_spool_has_space(
    root: &Path,
    destination: &Path,
    total: u64,
    reserved: u64,
) -> io::Result<bool> {
    let parent = destination.parent().ok_or_else(invalid)?;
    let available = |path: &Path| -> io::Result<u64> {
        let stat = rustix::fs::statvfs(path)?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    };
    let encrypted = total.saturating_add(total / 32).saturating_add(1024 * 1024);
    let reserved = reserved.saturating_mul(2);
    if fs::metadata(root)?.dev() == fs::metadata(parent)?.dev() {
        Ok(available(root)? >= encrypted.saturating_add(total).saturating_add(reserved))
    } else {
        Ok(available(root)? >= encrypted.saturating_add(reserved)
            && available(parent)? >= total.saturating_add(reserved))
    }
}

/// Only the manager can allocate a new spool. The exact, opaque destination
/// is supplied to a native download after authorization; never use its URL
/// or suggested name to form a staging path.
pub struct NativeSpool {
    vault: Option<(MountedVault, VaultActivity)>,
    body: PathBuf,
    root: PathBuf,
    id: u64,
}

impl NativeSpool {
    pub fn create(root: &Path, id: u64) -> io::Result<Self> {
        let _operation = begin_vault_operation();
        let folder = folder(root, id)?;
        let parent = folder.parent().ok_or_else(invalid)?;
        let lock = lock_private_file(&parent.join(format!(".session-{id}.lock")))?;
        // A prior allocation or interrupted admission is never silently reused.
        match fs::symlink_metadata(retirement::quarantine(root, id)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(invalid()),
        }
        let mut builder = fs::DirBuilder::new();
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700).create(&folder)?;
        native::sync_directory(parent)?;
        let vault = MountedVault::open_native(&folder, lock, &retirement::scope(root, id)?)?;
        let body = vault.path().join(BODY);
        let spool = Self {
            body,
            vault: Some((vault, begin_vault_lease())),
            root: root.to_owned(),
            id,
        };
        match fs::symlink_metadata(&spool.body) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(invalid()),
        }
        Ok(spool)
    }

    /// Reopen only a previously allocated native vault whose durable receipt
    /// has been authenticated by the caller; do not create a replacement.
    pub fn reopen(root: &Path, id: u64) -> io::Result<Self> {
        let _operation = begin_vault_operation();
        let folder = folder(root, id)?;
        private_dir(&folder, false)?;
        let parent = folder.parent().ok_or_else(invalid)?;
        let lock = lock_private_file(&parent.join(format!(".session-{id}.lock")))?;
        if !folder.join("ready-v1").is_file() || !folder.join("key-id").is_file() {
            return Err(invalid());
        }
        let vault = MountedVault::open(&folder, lock)?;
        let body = vault.path().join(BODY);
        Ok(Self {
            body,
            vault: Some((vault, begin_vault_lease())),
            root: root.to_owned(),
            id,
        })
    }

    pub fn path(&self) -> &Path {
        &self.body
    }

    /// Called only after the original native download has finished successfully
    /// (not merely after its failing/cancelled finished signal). WebKit may have
    /// created a regular file with default permissions; its private encrypted
    /// enclosing directory has protected it throughout transfer.
    pub fn seal(&self, total: u64) -> io::Result<File> {
        let path = &self.body;
        let parent = path.parent().ok_or_else(invalid)?;
        let before = fs::symlink_metadata(path)?;
        if !before.is_file()
            || before.nlink() != 1
            || before.len() != total
            || before.uid() != fs::symlink_metadata(parent)?.uid()
        {
            return Err(invalid());
        }
        // Opening through this owned private directory is safe even if a
        // stale pathname has been replaced: use NOFOLLOW and validate identity.
        let file = native::open_regular_readonly(path)?;
        if !native::same_file(&before, &file.metadata()?) {
            return Err(invalid());
        }
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.sync_all()?;
        let after = file.metadata()?;
        if !native::same_file(&before, &after)
            || !native::is_private(&after)
            || after.nlink() != 1
            || after.len() != total
            || !native::FileIdentity::from_metadata(&after).matches(path)
        {
            return Err(invalid());
        }
        native::sync_directory(parent)?;
        Ok(file)
    }

    /// Call after durable publication/history acknowledgement or a verified
    /// failed/cancelled native writer, never while its destination is live.
    pub fn discard_body(&self) -> io::Result<()> {
        let parent = self.body.parent().ok_or_else(invalid)?;
        let owner = fs::symlink_metadata(parent)?.uid();
        // WebKit can leave the intermediate sibling after cancellation.
        // Do not follow links, accept hard links or remove unrelated leaves.
        for path in [&self.body, &self.body.with_file_name("body.wkdownload")] {
            let meta = match fs::symlink_metadata(path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner {
                return Err(invalid());
            }
            let file = native::open_regular_readonly(path)?;
            if !native::same_file(&meta, &file.metadata()?)
                || !native::FileIdentity::from_metadata(&meta).matches(path)
            {
                return Err(invalid());
            }
            fs::remove_file(path)?;
        }
        native::sync_directory(parent)?;
        // Never claim an empty vault if a native or unknown leaf remains.
        if fs::read_dir(parent)?.next().is_some() {
            return Err(invalid());
        }
        retirement::mark_empty(parent.parent().ok_or_else(invalid)?)
    }

    /// Once the receipt has been durably acknowledged (or an explicitly
    /// cancelled response has no receipt), close and retire the empty vault.
    /// A busy mount/keyring leaves a replayable intent for later maintenance.
    pub fn finish_retired(self) -> io::Result<bool> {
        let root = self.root.clone();
        let id = self.id;
        drop(self);
        let result = retirement::retire_empty(&root, id, true);
        if matches!(result, Ok(true)) {
            retirement::retry_one(&root, id);
        }
        result
    }
}

impl Drop for NativeSpool {
    fn drop(&mut self) {
        if let Some((vault, activity)) = self.vault.take() {
            retire(vault, activity);
        }
    }
}

/// Confirmed deletion of an uninitialized and provably empty native spool.
/// This route never opens a vault or removes encrypted response data.
pub fn discard_empty_native_spool(root: &Path, id: u64) -> io::Result<bool> {
    retirement::discard_empty(root, id)
}

/// Confirm absence-only cleanup of a completed native download. The
/// callback receives only this download's exact receipt path, and must
/// authenticate/retire that receipt under its own publication lock without
/// deleting any data. It is invoked only after proving the closed spool empty
/// under the session lease. Both phases keep that lease; failure leaves
/// the empty spool replayable and a nonempty spool cannot retire its receipt.
pub fn discard_empty_native_spool_after_receipt(
    root: &Path,
    id: u64,
    retire_receipt: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<bool> {
    retirement::discard_empty_after_receipt(root, id, retire_receipt)
}

/// Recover only verified native vault mounts left by a vanished manager.
pub fn recover_stale_native_spools(root: &Path) -> io::Result<()> {
    let base = root.join(NATIVE_ROOT);
    match private_dir(&base, false) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let mut first_error = None;
    let mut retirement_batch = 0;
    for item in fs::read_dir(&base)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        let quarantined = name.starts_with(".retired-");
        let numeric = name.strip_prefix(".retired-").unwrap_or(name);
        let Some(id) = numeric
            .parse::<u64>()
            .ok()
            .filter(|id| *id != 0 && id.to_string() == numeric)
        else {
            continue;
        };
        if quarantined {
            if !item.path().join("native-key-scope-v1").exists() {
                let _ = retirement::retire_empty(root, id, false);
                retirement_batch += 1;
            }
            if retirement_batch >= 16 {
                retirement_batch = 0;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            continue;
        }
        let result = (|| {
            let folder = folder(root, id)?;
            private_dir(&folder, false)?;
            if !MountedVault::is_mounted(&folder)? {
                return Ok(());
            }
            let lock = match lock_private_file(&base.join(format!(".session-{id}.lock"))) {
                Ok(lock) => lock,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(error),
            };
            MountedVault::ensure_closed(&folder, &lock)
        })();
        if let Err(error) = result {
            first_error.get_or_insert(error);
        } else {
            // The normal stale-mount recovery is independent. Do not prompt
            // for a key on startup and do not sweep known-live allocations.
            let candidate = item.path().join("retire-empty-v1");
            let hidden = root.join(format!("{id}.hidden"));
            if candidate.exists() || hidden.exists() {
                let _ = retirement::retire_empty(root, id, false);
                retirement_batch += 1;
            }
        }
        if retirement_batch >= 16 {
            // Continue the same directory iterator rather than starving
            // later entries behind occupied or permanently ambiguous ones.
            retirement_batch = 0;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// A host accepts only an opaque path of the manager's native vault shape.
/// It never accepts a user-selected output path, or a path under profile data.
fn native_path_shape(root: &Path, id: u64, path: &Path) -> bool {
    id != 0
        && path
            == root
                .join(NATIVE_ROOT)
                .join(id.to_string())
                .join("mount")
                .join(BODY)
}

pub fn valid_native_spool_path(root: &Path, id: u64, path: &Path) -> bool {
    native_path_shape(root, id, path)
        && path.parent().is_some_and(|parent| {
            fs::symlink_metadata(parent)
                .is_ok_and(|meta| meta.is_dir() && native::is_private(&meta))
                && parent
                    .parent()
                    .is_some_and(|folder| MountedVault::is_mounted(folder).unwrap_or(false))
        })
        && matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        && matches!(fs::symlink_metadata(path.with_file_name("body.wkdownload")), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires isolated Secret Service fixture and FUSE"]
    fn real_native_spool_retires_with_closed_mount_and_scoped_key() {
        use crate::linux::browser::storage::assert_isolated_keyring;
        assert_isolated_keyring();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private");
        native::create_private_directories(&path).unwrap();
        let root = path.canonicalize().unwrap();
        let id = 31;
        let spool = NativeSpool::create(&root, id).unwrap();
        fs::write(spool.path(), b"synthetic native response").unwrap();
        spool.seal(25).unwrap();
        let folder = root.join(NATIVE_ROOT).join(id.to_string());
        assert!(folder.join("native-key-scope-v1").is_file());
        spool.discard_body().unwrap();
        assert!(spool.finish_retired().unwrap());
        assert!(!folder.exists());
        assert!(!retirement::quarantine(&root, id).exists());
        assert!(
            root.join(NATIVE_ROOT)
                .join(format!(".session-{id}.lock"))
                .is_file()
        );
    }

    #[test]
    fn native_path_authority_binds_download_and_opaque_leaf() {
        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join(NATIVE_ROOT).join("8").join("mount");
        native::create_private_directories(&sub).unwrap();
        assert!(native_path_shape(root.path(), 8, &sub.join(BODY)));
        assert!(!valid_native_spool_path(root.path(), 8, &sub.join(BODY)));
        assert!(!valid_native_spool_path(root.path(), 7, &sub.join(BODY)));
        assert!(!valid_native_spool_path(
            root.path(),
            8,
            &sub.join("named.bin")
        ));
        assert!(!valid_native_spool_path(
            root.path(),
            8,
            &root.path().join("user.bin")
        ));
    }
}
