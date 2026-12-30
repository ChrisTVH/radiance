//! Retire only a proven-empty native vault; keep the session lock inode.
use super::{NATIVE_ROOT, folder, invalid, private_dir};
use crate::fs as native;
use crate::linux::browser::{
    storage::lock_private_file,
    vault::{MountedVault, NATIVE_KEY_SCOPE, delete_scoped, read_private_record},
};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::{self, Metadata},
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const INTENT: &str = "retire-empty-v1";
const INTENT_STAGE: &str = ".retire-empty-v1.stage";
const MAGIC: &[u8; 8] = b"RADNSRT1";
const KEY_ID: &str = "key-id";
const MARKER_LEN: u64 = 40;
const CONTROL: &[&str] = &["key-id", "ready-v1", NATIVE_KEY_SCOPE, INTENT, INTENT_STAGE];
const CIPHER_CONTROL: &[&str] = &["gocryptfs.conf", "gocryptfs.diriv"];

pub(super) fn scope(root: &Path, id: u64) -> io::Result<String> {
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() || !native::is_private(&meta) {
        return Err(invalid());
    }
    Ok(format!(
        "native-spool-v1:{:016x}:{:016x}:{id}",
        meta.dev(),
        meta.ino()
    ))
}

pub(super) fn quarantine(root: &Path, id: u64) -> PathBuf {
    root.join(NATIVE_ROOT).join(format!(".retired-{id}"))
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn regular(meta: &Metadata, owner: u32) -> bool {
    meta.is_file() && native::is_private(meta) && meta.nlink() == 1 && meta.uid() == owner
}

fn cipher_control(name: &str, meta: &Metadata, owner: u32) -> bool {
    match name {
        "gocryptfs.conf" => regular(meta, owner) && meta.len() <= 64 * 1024,
        // gocryptfs deliberately creates its 16-byte IV with mode 0444.
        // The enclosing ciphertext directory is private and the IV is
        // public format metadata, not an encrypted response.
        "gocryptfs.diriv" => {
            meta.is_file()
                && meta.uid() == owner
                && meta.nlink() == 1
                && meta.len() == 16
                && native::unix_mode(meta) & 0o022 == 0
        }
        _ => false,
    }
}

fn has_entries(path: &Path) -> io::Result<bool> {
    match fs::read_dir(path) {
        Ok(mut entries) => entries.next().transpose().map(|entry| entry.is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn key_id(folder: &Path) -> io::Result<[u8; 16]> {
    let bytes = read_private_record(&folder.join(KEY_ID), 16)?.ok_or_else(invalid)?;
    bytes.as_slice().try_into().map_err(|_| invalid())
}

fn evidence(folder: &Path, id: [u8; 16]) -> io::Result<[u8; MARKER_LEN as usize]> {
    let meta = fs::symlink_metadata(folder)?;
    if !meta.is_dir() || !native::is_private(&meta) {
        return Err(invalid());
    }
    let mut out = [0; MARKER_LEN as usize];
    out[..8].copy_from_slice(MAGIC);
    out[8..24].copy_from_slice(&id);
    out[24..32].copy_from_slice(&meta.dev().to_le_bytes());
    out[32..40].copy_from_slice(&meta.ino().to_le_bytes());
    Ok(out)
}

fn read_intent(folder: &Path) -> io::Result<Option<[u8; 16]>> {
    let Some(data) = read_private_record(&folder.join(INTENT), MARKER_LEN)? else {
        return Ok(None);
    };
    let id: [u8; 16] = data
        .get(8..24)
        .ok_or_else(invalid)?
        .try_into()
        .map_err(|_| invalid())?;
    if data.as_slice() != evidence(folder, id)? {
        return Err(invalid());
    }
    if exists(&folder.join(KEY_ID))? && key_id(folder)? != id {
        return Err(invalid());
    }
    Ok(Some(id))
}

/// Called under the live session lease after the native writer is terminal
/// and the known body leaves have been removed and synced. No plaintext
/// is retained in the intent.
pub(super) fn mark_empty(folder: &Path) -> io::Result<()> {
    let id = if exists(&folder.join(KEY_ID))? {
        key_id(folder)?
    } else {
        // Only an uninitialized directory with no encrypted content can
        // lack a reserved identity. No scoped key can have been created.
        if has_entries(&folder.join("ciphertext"))? {
            return Err(invalid());
        }
        [0; 16]
    };
    let path = folder.join(INTENT);
    if let Some(previous) = read_intent(folder)? {
        return if id == previous {
            Ok(())
        } else {
            Err(invalid())
        };
    }
    let stage = folder.join(INTENT_STAGE);
    let owner = fs::symlink_metadata(folder)?.uid();
    remove_leaf(&stage, owner)?;
    let mut file = native::create_new_private(&stage)?;
    file.write_all(&evidence(folder, id)?)?;
    file.sync_all()?;
    if !native::FileIdentity::from_metadata(&file.metadata()?).matches(&stage) {
        return Err(invalid());
    }
    renameat_with(CWD, &stage, CWD, &path, RenameFlags::NOREPLACE)?;
    native::sync_directory(folder)
}

/// These are gocryptfs control leaves, not encrypted payload. Validate the
/// closed mount and never remove a tree recursively or follow unknown files.
/// In quarantine, a subset is allowed after interruption of exact removals.
fn verify_empty(folder: &Path, partial: bool) -> io::Result<()> {
    private_dir(folder, false)?;
    if MountedVault::is_mounted(folder)? {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "native spool mounted",
        ));
    }
    let owner = fs::symlink_metadata(folder)?.uid();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let meta = fs::symlink_metadata(entry.path())?;
        if name == "mount" || name == "ciphertext" {
            if !meta.is_dir() || !native::is_private(&meta) || meta.uid() != owner {
                return Err(invalid());
            }
            for child in fs::read_dir(entry.path())? {
                let child = child?;
                let child_meta = fs::symlink_metadata(child.path())?;
                if name != "ciphertext"
                    || !child
                        .file_name()
                        .to_str()
                        .is_some_and(|n| cipher_control(n, &child_meta, owner))
                {
                    return Err(invalid());
                }
            }
        } else if !name.to_str().is_some_and(|n| CONTROL.contains(&n)) || !regular(&meta, owner) {
            return Err(invalid());
        }
    }
    if !partial {
        if exists(&folder.join(KEY_ID))? {
            key_id(folder)?;
        } else if has_entries(&folder.join("ciphertext"))? {
            return Err(invalid());
        }
    }
    Ok(())
}

fn hidden_and_unreferenced(root: &Path, id: u64) -> io::Result<bool> {
    let marker = root.join(format!("{id}.hidden"));
    let meta = match fs::symlink_metadata(marker) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !regular(&meta, fs::symlink_metadata(root)?.uid()) || meta.len() != 0 {
        return Ok(false);
    }
    for suffix in [
        "history",
        "resume",
        "resume-protected",
        "source",
        "original-source",
        "browser-source",
        "browser-origin",
        "retained",
        "unverified",
    ] {
        if exists(&root.join(format!("{id}.{suffix}")))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn remove_leaf(path: &Path, owner: u32) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let valid = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            if CIPHER_CONTROL.contains(&name) {
                cipher_control(name, &meta, owner)
            } else {
                regular(&meta, owner)
            }
        });
    if !valid || !native::FileIdentity::from_metadata(&meta).matches(path) {
        return Err(invalid());
    }
    fs::remove_file(path)
}

fn remove_empty_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Must run off the UI thread. Both locks are stable (session then receipt);
/// old Radiance releases cannot replace the inode while maintenance runs.
/// The numeric directory is atomically quarantined before removing leaves.
/// Startup may move an empty scoped vault but never opens the keyring.
pub(super) fn retire_empty(root: &Path, id: u64, allow_keyring: bool) -> io::Result<bool> {
    retire_empty_inner(root, id, allow_keyring, allow_keyring, false)
}

/// Called only after confirmation of deletion of an incomplete native
/// history entry. Prove the vault is empty without mounting it; a locked
/// keyring or a still-recoverable body must not authorize its removal.
pub(super) fn discard_empty(root: &Path, id: u64) -> io::Result<bool> {
    let result = retire_empty_inner(root, id, false, false, true)?;
    // The user-authorized empty container may be quarantined even when its
    // scoped key must await a native background operation.
    if result {
        return Ok(true);
    }
    Ok(!exists(&folder(root, id)?)? && exists(&quarantine(root, id))?)
}

/// Explicit missing-file deletion is a two-part retirement. The stable
/// session lease covers the empty-vault preflight, receipt transaction and
/// quarantine; the callback acquires and authenticates the exact receipt
/// under its own publication lock. Never invoke it over unverified payload.
pub(super) fn discard_empty_after_receipt(
    root: &Path,
    id: u64,
    retire_receipt: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<bool> {
    let original = folder(root, id)?;
    let parent = original.parent().ok_or_else(invalid)?;
    let retired = quarantine(root, id);
    let receipt = root.join(format!("{id}.native-publication"));
    let _session = lock_private_file(&parent.join(format!(".session-{id}.lock")))?;
    let evidence = preflight_empty(root, id, &original, &retired)?;

    // Storage owns receipt authentication and its stable publication lock.
    // Do not hold that lock across the call (the same lock is non-reentrant).
    // The session lease prevents a legitimate native publisher from
    // recreating or modifying the spool while the callback runs.
    retire_receipt(&receipt)?;

    // Re-acquire the publication lock using the existing session-then-receipt
    // ordering. A receipt that remains or reappears forbids quarantine.
    let _publication = lock_private_file(&root.join(format!("{id}.native-publication-lock")))?;
    if exists(&receipt)? {
        return Ok(false);
    }
    if preflight_empty(root, id, &original, &retired)? != evidence {
        return Err(invalid());
    }
    let result = retire_empty_locked(root, id, &original, &retired, false, false, true)?;
    // An exact empty vault may be quarantined while scoped key removal is
    // intentionally deferred. The receipt has already been retired above.
    Ok(result || (!exists(&original)? && exists(&retired)?))
}

/// Validate both possible directory names under the same session lease.
/// Do not create an intent, mount the vault, remove data or query a keyring
/// before receipt authentication.
fn preflight_empty(
    root: &Path,
    id: u64,
    original: &Path,
    retired: &Path,
) -> io::Result<Option<(bool, native::FileIdentity)>> {
    let original_exists = exists(original)?;
    let retired_exists = exists(retired)?;
    if original_exists && retired_exists {
        return Err(invalid());
    }
    let (path, partial) = match (original_exists, retired_exists) {
        (true, false) => (original, false),
        (false, true) => (retired, true),
        (false, false) => return Ok(None),
        _ => unreachable!("dual paths rejected above"),
    };
    let metadata = fs::symlink_metadata(path)?;
    let identity = native::FileIdentity::from_metadata(&metadata);
    verify_empty(path, partial)?;
    let owner = metadata.uid();
    if owner != fs::symlink_metadata(original.parent().ok_or_else(invalid)?)?.uid() {
        return Err(invalid());
    }
    let intent = read_intent(path)?;
    if partial && intent.is_none() && has_entries(path)? {
        return Err(invalid());
    }
    if let Some(recorded) = read_private_record(&path.join(NATIVE_KEY_SCOPE), 256)?
        && recorded.as_slice() != scope(root, id)?.as_bytes()
    {
        return Err(invalid());
    }
    // FileIdentity::matches is intentionally restricted to regular files.
    // A spool is a private directory; compare its exact no-follow identity.
    let current = fs::symlink_metadata(path)?;
    if !current.is_dir()
        || !native::is_private(&current)
        || current.uid() != owner
        || native::FileIdentity::from_metadata(&current) != identity
    {
        return Err(invalid());
    }
    Ok(Some((partial, identity)))
}

fn retire_empty_inner(
    root: &Path,
    id: u64,
    allow_keyring: bool,
    interactive: bool,
    explicit: bool,
) -> io::Result<bool> {
    let original = folder(root, id)?;
    let parent = original.parent().ok_or_else(invalid)?;
    let retired = quarantine(root, id);
    let _session = lock_private_file(&parent.join(format!(".session-{id}.lock")))?;
    let _publication = lock_private_file(&root.join(format!("{id}.native-publication-lock")))?;
    if exists(&root.join(format!("{id}.native-publication")))? {
        return Ok(false);
    }
    retire_empty_locked(
        root,
        id,
        &original,
        &retired,
        allow_keyring,
        interactive,
        explicit,
    )
}

/// Caller holds both stable locks and has verified absence of the receipt.
fn retire_empty_locked(
    root: &Path,
    id: u64,
    original: &Path,
    retired: &Path,
    allow_keyring: bool,
    interactive: bool,
    explicit: bool,
) -> io::Result<bool> {
    let parent = original.parent().ok_or_else(invalid)?;
    if exists(original)? {
        private_dir(original, false)?;
        if fs::symlink_metadata(original)?.uid() != fs::symlink_metadata(parent)?.uid() {
            return Err(invalid());
        }
        if exists(retired)? {
            return Err(invalid());
        }
        if read_intent(original)?.is_none() {
            if !explicit && !hidden_and_unreferenced(root, id)? {
                return Ok(false);
            }
            // A legacy exclusion is not authority to delete the body.
            // Proceed only if the unmounted vault is structurally empty.
            verify_empty(original, false)?;
            mark_empty(original)?;
        }
        verify_empty(original, false)?;
        renameat_with(CWD, original, CWD, retired, RenameFlags::NOREPLACE)?;
        native::sync_directory(parent)?;
    }
    if !exists(retired)? {
        return Ok(true);
    }
    verify_empty(retired, true)?;
    let owner = fs::symlink_metadata(retired)?.uid();
    if owner != fs::symlink_metadata(parent)?.uid() {
        return Err(invalid());
    }
    let Some(id_bytes) = read_intent(retired)? else {
        // The intent is the last leaf removed; only the empty directory
        // itself can remain after an interrupted cleanup.
        if fs::read_dir(retired)?.next().is_none() {
            remove_empty_dir(retired)?;
            native::sync_directory(parent)?;
            return Ok(true);
        }
        return Err(invalid());
    };

    // No payload remains. Retire native-only credentials by exact attributes,
    // not by the generic label used by older profiles and encrypted records.
    if let Some(recorded) = read_private_record(&retired.join(NATIVE_KEY_SCOPE), 256)? {
        let expected = scope(root, id)?;
        if recorded.as_slice() != expected.as_bytes() {
            return Err(invalid());
        }
        if id_bytes != [0; 16] {
            if !allow_keyring {
                return Ok(false);
            }
            delete_scoped(id_bytes, expected, interactive)?;
        }
        remove_leaf(&retired.join(NATIVE_KEY_SCOPE), owner)?;
        native::sync_directory(retired)?;
    }

    let cipher = retired.join("ciphertext");
    if exists(&cipher)? {
        for name in CIPHER_CONTROL {
            remove_leaf(&cipher.join(name), owner)?;
        }
        native::sync_directory(&cipher)?;
        remove_empty_dir(&cipher)?;
    }
    remove_empty_dir(&retired.join("mount"))?;
    for name in ["ready-v1", KEY_ID, INTENT_STAGE] {
        remove_leaf(&retired.join(name), owner)?;
    }
    native::sync_directory(retired)?;
    remove_leaf(&retired.join(INTENT), owner)?;
    native::sync_directory(retired)?;
    remove_empty_dir(retired)?;
    native::sync_directory(parent)?;
    Ok(true)
}

/// Retry at most one previous scoped retirement during an authorized native
/// cleanup. Startup never opens Secret Service; later native use gives it
/// another opportunity without enumerating the user's keys.
pub(super) fn retry_one(root: &Path, except: u64) {
    let base = root.join(NATIVE_ROOT);
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|name| name.strip_prefix(".retired-"))
        else {
            continue;
        };
        let Some(id) = number
            .parse::<u64>()
            .ok()
            .filter(|id| *id != 0 && *id != except && id.to_string() == number)
        else {
            continue;
        };
        if entry.path().join(NATIVE_KEY_SCOPE).is_file() {
            candidates.push(id);
        }
    }
    candidates.sort_unstable();
    if candidates.is_empty() {
        return;
    }
    // Rotate from the current download identity; try other candidates on
    // contention or malformed metadata instead of permanently retrying one.
    let offset = (except % candidates.len() as u64) as usize;
    let rotated = candidates[offset..].iter().chain(&candidates[..offset]);
    for id in rotated.take(4) {
        if matches!(retire_empty_inner(root, *id, true, false, false), Ok(true)) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    use std::os::unix::fs::PermissionsExt as _;

    fn fixture(root: &Path, id: u64) -> PathBuf {
        let path = folder(root, id).unwrap();
        native::create_private_directories(&path.join("mount")).unwrap();
        native::create_private_directories(&path.join("ciphertext")).unwrap();
        for name in [
            "key-id",
            "ready-v1",
            "ciphertext/gocryptfs.conf",
            "ciphertext/gocryptfs.diriv",
        ] {
            let mut file = native::create_new_private(&path.join(name)).unwrap();
            file.write_all(if name == KEY_ID || name.ends_with("diriv") {
                &[7; 16]
            } else {
                b"control"
            })
            .unwrap();
            if name.ends_with("diriv") {
                file.set_permissions(fs::Permissions::from_mode(0o444))
                    .unwrap();
            }
        }
        path
    }

    #[test]
    fn retired_vault_keeps_global_locks_and_replays_only_empty_control_leaves() {
        let root = root();
        let root = root.path();
        let path = fixture(root, 11);
        mark_empty(&path).unwrap();
        let receipt = root.join("11.native-publication");
        native::create_new_private(&receipt).unwrap();
        assert!(!retire_empty(root, 11, false).unwrap());
        assert!(path.exists());
        fs::remove_file(receipt).unwrap();
        assert!(retire_empty(root, 11, false).unwrap());
        assert!(!path.exists());
        assert!(root.join("native-downloads/.session-11.lock").exists());
        assert!(root.join("11.native-publication-lock").exists());
        assert!(retire_empty(root, 11, false).unwrap());
    }

    #[test]
    fn completed_missing_receipt_retires_empty_spool_under_same_session_lease() {
        let directory = root();
        let root = directory.path();
        let id = 14;
        let path = fixture(root, id);
        mark_empty(&path).unwrap();
        let receipt = root.join("14.native-publication");
        native::create_new_private(&receipt)
            .unwrap()
            .write_all(b"synthetic authenticated receipt")
            .unwrap();
        assert!(
            !discard_empty(root, id).unwrap(),
            "old retirement rejects a live receipt"
        );

        // Simulate receipt authentication then a crash/failure just after
        // removal, before quarantine. Both transaction phases share the
        // session lock; the receipt callback owns its separate lock.
        let interrupted = discard_empty_after_receipt(root, id, |actual| {
            assert_eq!(actual, receipt);
            let session = root.join("native-downloads/.session-14.lock");
            assert!(lock_private_file(&session).is_err());
            let _receipt = lock_private_file(&root.join("14.native-publication-lock"))?;
            assert_eq!(fs::read(actual)?, b"synthetic authenticated receipt");
            fs::remove_file(actual)?;
            Err(io::Error::other("synthetic interrupted retirement"))
        });
        assert!(interrupted.is_err());
        assert!(!receipt.exists());
        assert!(path.join(INTENT).exists());
        assert!(
            discard_empty_after_receipt(root, id, |actual| {
                assert_eq!(actual, receipt);
                assert!(!actual.exists());
                Ok(())
            })
            .unwrap()
        );
        assert!(!path.exists());
        assert!(!quarantine(root, id).exists());
        assert!(root.join("native-downloads/.session-14.lock").exists());
        assert!(root.join("14.native-publication-lock").exists());
    }

    #[test]
    fn receipt_transaction_does_not_run_over_nonempty_or_busy_spool() {
        let directory = root();
        let root = directory.path();
        let id = 15;
        let path = fixture(root, id);
        mark_empty(&path).unwrap();
        let receipt = root.join("15.native-publication");
        native::create_new_private(&receipt)
            .unwrap()
            .write_all(b"receipt")
            .unwrap();
        let payload = path.join("ciphertext/body");
        native::create_new_private(&payload)
            .unwrap()
            .write_all(b"keep")
            .unwrap();
        assert!(
            discard_empty_after_receipt(root, id, |_| {
                panic!("receipt transaction cannot precede empty-spool proof")
            })
            .is_err()
        );
        assert_eq!(fs::read(&receipt).unwrap(), b"receipt");
        assert_eq!(fs::read(&payload).unwrap(), b"keep");
        fs::remove_file(&payload).unwrap();

        let busy = lock_private_file(&root.join("native-downloads/.session-15.lock")).unwrap();
        assert!(
            discard_empty_after_receipt(root, id, |_| {
                panic!("receipt transaction cannot run while a session is active")
            })
            .is_err()
        );
        drop(busy);
        assert!(
            discard_empty_after_receipt(root, id, |_| {
                Err(io::Error::other("synthetic authentication failure"))
            })
            .is_err()
        );
        assert_eq!(fs::read(&receipt).unwrap(), b"receipt");
        assert!(path.exists());
        // A callback's successful return is not proof that the receipt
        // disappeared. Re-check it under the publication lock.
        assert!(!discard_empty_after_receipt(root, id, |_| Ok(())).unwrap());
        assert!(path.exists());

        assert!(
            discard_empty_after_receipt(root, id, |actual| {
                let _receipt = lock_private_file(&root.join("15.native-publication-lock"))?;
                fs::remove_file(actual)
            })
            .unwrap()
        );
        assert!(!receipt.exists());
        assert!(!path.exists());
    }

    #[test]
    fn old_hidden_spool_is_not_authority_over_payload_or_foreign_entries() {
        let root = root();
        let root = root.path();
        let path = fixture(root, 12);
        native::create_new_private(&root.join("12.hidden")).unwrap();
        let payload = path.join("ciphertext/unknown");
        native::create_new_private(&payload)
            .unwrap()
            .write_all(b"keep")
            .unwrap();
        assert!(retire_empty(root, 12, false).is_err());
        assert_eq!(fs::read(&payload).unwrap(), b"keep");
        fs::remove_file(payload).unwrap();
        assert!(retire_empty(root, 12, false).unwrap());
        assert!(root.join("12.hidden").exists());
    }

    #[test]
    fn scoped_key_is_deferred_without_keyring_and_quarantine_survives() {
        let root = root();
        let root = root.path();
        let path = fixture(root, 13);
        native::create_new_private(&path.join(NATIVE_KEY_SCOPE))
            .unwrap()
            .write_all(scope(root, 13).unwrap().as_bytes())
            .unwrap();
        mark_empty(&path).unwrap();
        assert!(!retire_empty(root, 13, false).unwrap());
        let retired = quarantine(root, 13);
        assert!(!path.exists());
        assert!(retired.join(INTENT).exists());
        assert!(retired.join(KEY_ID).exists());
        assert!(!retire_empty(root, 13, false).unwrap());
    }
}
