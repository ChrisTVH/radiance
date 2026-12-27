//! Explicit, non-destructive recovery from missing browser encryption keys.
use radiance_platform::{browser_storage, fs as native_fs};
#[cfg(all(feature = "browser", target_os = "linux"))]
use std::{collections::BTreeSet, io::Write};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const POINTER: &str = ".browser-generation-v1";
const READY: &str = ".browser-generation-v1.ready";
const LEASE: &str = ".browser-generation-v1.lock";
const PREFIX: &str = "browser-generation-";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid browser generation")
}

fn generation(base: &Path) -> io::Result<Option<u64>> {
    let ready = browser_storage::read_private_record(&base.join(READY), 0)?.is_some();
    let Some(bytes) = browser_storage::read_private_record(&base.join(POINTER), 20)? else {
        return if ready { Err(invalid()) } else { Ok(None) };
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
    let number: u64 = text.parse().map_err(|_| invalid())?;
    if number == 0 || number >= (1 << 21) || text != number.to_string() {
        return Err(invalid());
    }
    Ok(Some(number))
}

fn directory(base: &Path, generation: u64) -> PathBuf {
    base.join(format!("{PREFIX}{generation}"))
}

/// Only a durable, validated pointer activates a new private generation.
/// Old files and any incomplete, unpublished generation remain untouched.
pub(crate) fn active_root(base: &Path) -> io::Result<PathBuf> {
    let Some(number) = generation(base)? else {
        return Ok(base.to_owned());
    };
    let root = directory(base, number);
    let owner = fs::symlink_metadata(base)?;
    let data = fs::symlink_metadata(&root)?;
    if !owner.is_dir()
        || !data.is_dir()
        || !native_fs::is_private(&data)
        || native_fs::owner_id(&owner) != native_fs::owner_id(&data)
        || root.canonicalize()? != root
    {
        return Err(invalid());
    }
    Ok(root)
}

pub(crate) fn lease(base: &Path, expected: &Path) -> io::Result<File> {
    let guard = browser_storage::lock_private_file_shared(&base.join(LEASE))?;
    if active_root(base)? != expected {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(guard)
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn check_catalog(
    base: &Path,
    root: &Path,
) -> io::Result<radiance_browser::ProfileCatalog> {
    let catalog = radiance_browser::ProfileStore::new(root).load()?;
    radiance_browser::PinnedStore::new(root).load()?;
    super::sources::check_browser_bundle(base)?;
    Ok(catalog)
}

#[cfg(all(feature = "browser", target_os = "linux"))]
fn missing_key(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|source| source.downcast_ref::<browser_storage::KeyringError>())
        == Some(&browser_storage::KeyringError::KeyMissing)
}

/// No active generation or download file is deleted or moved. Prepare all
/// new encrypted state first, then switch a single private pointer atomically.
#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn reset(
    base: &Path,
    expected: &Path,
) -> io::Result<(PathBuf, radiance_browser::ProfileCatalog)> {
    let _guard = browser_storage::lock_private_file(&base.join(LEASE))?;
    let current = active_root(base)?;
    if current != expected {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    // Older managers take the catalog lock before constructing a new session,
    // and the pins lock before any edit. Freeze both prior to scanning leases.
    // The released generation and all its tombstones remain unchanged.
    let store = radiance_browser::ProfileStore::new(&current);
    let _catalog = store.lock_for_recovery()?;
    let _pins = browser_storage::lock_private_file(&current.join(".pinned-tabs.lock"))?;
    let require_missing_key = || -> io::Result<()> {
        browser_storage::check_keyring()?;
        let inspect = || -> io::Result<()> {
            store.inspect_for_recovery()?;
            radiance_browser::PinnedStore::new(&current).load()?;
            super::sources::authenticate_browser_bundle_locked(base)
        };
        match inspect() {
            Err(error) if missing_key(&error) => Ok(()),
            Err(error) => Err(error),
            Ok(()) => Err(io::ErrorKind::WouldBlock.into()),
        }
    };
    {
        let guard = native_fs::open_directory(base)?;
        guard.try_lock_shared()?;
        require_missing_key()?;
    }

    // The frozen catalog prevents any new leases. Check every old ID exactly
    // once, without retaining one file descriptor per historical profile.
    let mut ids = BTreeSet::new();
    let folders = current.join("browser-profiles");
    match fs::read_dir(&folders) {
        Ok(entries) => {
            let metadata = fs::symlink_metadata(&folders)?;
            if !metadata.is_dir() || !native_fs::is_private(&metadata) {
                return Err(invalid());
            }
            for entry in entries {
                let name = entry?.file_name();
                let Some(name) = name.to_str() else { continue };
                let id = name
                    .strip_prefix(".session-")
                    .and_then(|name| name.strip_suffix(".lock"))
                    .unwrap_or(name);
                if let Ok(number) = id.parse::<u64>()
                    && number != 0
                    && number.to_string() == id
                    && ids.insert(number)
                {
                    // Check the stable lock and close only genuinely stale
                    // mounts. Dropping the guard never deletes the vault.
                    browser_storage::ProfileStorage::new(&current, number).prepare_removal()?;
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let mut last = generation(base)?.unwrap_or(0);
    if let Some(highest) = ids.last() {
        last = last.max(highest >> 32);
    }
    // Older or interrupted releases may have left unpublished directories.
    // Do not delete or reuse them; find the next ID in one directory pass.
    for entry in fs::read_dir(base)? {
        let name = entry?.file_name();
        if let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(PREFIX))
            && let Ok(id) = suffix.parse::<u64>()
            && id < 1 << 21
            && suffix == id.to_string()
        {
            last = last.max(id);
        }
    }
    let next = last
        .checked_add(1)
        .filter(|n| *n < 1 << 21)
        .ok_or_else(invalid)?;
    let fresh = directory(base, next);
    // Preparing fresh credentials may prompt. Do not block unrelated download
    // state across user interaction. Only publish after checking the old keys
    // again under the same directory lock used by existing source writers.
    let (catalog, lock) = browser_storage::stage_generation(&fresh, |stage| {
        let catalog = radiance_browser::ProfileStore::new(stage)
            .initialize_empty_generation((next << 32) | 1)?;
        super::sources::initialize_browser_bundle(stage)?;
        let lock = native_fs::open_directory(base)?;
        lock.try_lock()?;
        require_missing_key()?;
        Ok((catalog, lock))
    })?;
    native_fs::sync_directory_handle(&lock)?;
    let mut stage = native_fs::PrivateStage::begin(base, "browser-generation")?;
    write!(stage, "{next}")?;
    stage.publish(&base.join(POINTER), true)?;
    native_fs::sync_directory_handle(&lock)?;
    if browser_storage::read_private_record(&base.join(READY), 0)?.is_none() {
        native_fs::create_new_private(&base.join(READY))?.sync_all()?;
        native_fs::sync_directory_handle(&lock)?;
    }
    Ok((fresh, catalog))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_or_unpublished_generation_never_falls_back() {
        let base = std::env::temp_dir().join(format!(
            "radiance-generation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        native_fs::create_private_directories(&base).unwrap();
        assert_eq!(active_root(&base).unwrap(), base);
        native_fs::create_private_directories(&directory(&base, 2)).unwrap();
        assert_eq!(active_root(&base).unwrap(), base);
        let mut marker = native_fs::create_new_private(&base.join(POINTER)).unwrap();
        use std::io::Write;
        marker.write_all(b"3").unwrap();
        assert!(active_root(&base).is_err());
        fs::write(base.join(POINTER), b"../foreign").unwrap();
        assert!(active_root(&base).is_err());
        fs::write(base.join(POINTER), b"2").unwrap();
        assert_eq!(active_root(&base).unwrap(), directory(&base, 2));
        native_fs::create_new_private(&base.join(READY)).unwrap();
        fs::remove_file(base.join(POINTER)).unwrap();
        assert!(active_root(&base).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
