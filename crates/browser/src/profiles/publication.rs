//! Durable evidence that an encrypted profile record has existed.
use radiance_platform::{browser_storage, fs as native_fs};
use std::{io, path::Path};

pub(super) fn exists(root: &Path, marker: &str) -> io::Result<bool> {
    Ok(browser_storage::read_private_record(&root.join(marker), 0)?.is_some())
}

/// Called under the writer lock, after the ciphertext and its containing
/// directory are synced. Existing sealed records need no migration.
pub(super) fn record(root: &Path, marker: &str) -> io::Result<()> {
    if !exists(root, marker)? {
        native_fs::create_new_private(&root.join(marker))?.sync_all()?;
    }
    native_fs::sync_directory(root)
}
