//! Private catalog persistence and session leases.
use super::catalog::{ProfileCatalog, ProfileMode};
use radiance_platform::{
    browser_storage::{self, ProfileLease, ProfileStorage},
    fs as native_fs,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_RECORD: u64 = 65_536;
const RECORD: &str = "browser-profiles.sealed";
const READY: &str = ".browser-profiles.ready";
const LEGACY: &str = "browser-profiles.json";
const PURPOSE: &str = "browser-catalog-v1";

#[derive(Debug)]
pub enum SessionProfile {
    Ephemeral,
    Persistent(ProfileLease),
}

#[derive(Default, Serialize, Deserialize)]
struct StoredCatalog {
    #[serde(flatten)]
    catalog: ProfileCatalog,
    /// If present, deletion was authorized and must finish before the next edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_delete: Option<u64>,
}

pub struct ProfileStore {
    root: PathBuf,
}

impl ProfileStore {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
        }
    }

    fn path(&self) -> PathBuf {
        self.root.join(RECORD)
    }

    fn read_record(&self) -> io::Result<StoredCatalog> {
        self.check_root()?;
        browser_storage::reject_legacy(&self.root.join(LEGACY))?;
        let Some(bytes) = browser_storage::read_private_record(
            &self.path(),
            MAX_RECORD + browser_storage::OVERHEAD,
        )?
        else {
            if super::publication::exists(&self.root, READY)?
                || browser_storage::has_profile_allocations(&self.root)?
            {
                return Err(invalid());
            }
            return Ok(StoredCatalog::default());
        };
        let plaintext = browser_storage::open_record(PURPOSE, &bytes)?;
        Self::decode(&plaintext)
    }

    fn decode(bytes: &[u8]) -> io::Result<StoredCatalog> {
        let record: StoredCatalog = serde_json::from_slice(bytes).map_err(io::Error::other)?;
        if !record.catalog.valid()
            || record.pending_delete.is_some_and(|id| {
                id == 0 || id >= record.catalog.next_id || record.catalog.get(id).is_some()
            })
        {
            return Err(invalid());
        }
        Ok(record)
    }

    fn check_root(&self) -> io::Result<()> {
        let info = fs::symlink_metadata(&self.root)?;
        if !self.root.is_absolute() || !info.is_dir() || !native_fs::is_private(&info) {
            return Err(invalid());
        }
        Ok(())
    }

    fn lock(&self) -> io::Result<File> {
        self.check_root()?;
        browser_storage::lock_private_file(&self.root.join(".browser-profiles.lock"))
    }

    /// Read the already published catalog without replaying a pending
    /// deletion. A pin mutation already holds its own lock; attempting to
    /// replay a tombstone would require that same lock. The absent profile
    /// in the immutable catalog is sufficient to reject a stale pin.
    #[cfg(feature = "blocking")]
    pub(super) fn catalog_for_pins(&self) -> io::Result<ProfileCatalog> {
        Ok(self.read_record()?.catalog)
    }

    /// Freeze legacy writers and new persistent leases while a recovery
    /// operation inspects this generation. Do not replay a pending deletion:
    /// preserving the previous generation is part of the recovery contract.
    pub fn lock_for_recovery(&self) -> io::Result<File> {
        self.lock()
    }

    pub fn inspect_for_recovery(&self) -> io::Result<ProfileCatalog> {
        Ok(self.read_record()?.catalog)
    }

    pub fn load(&self) -> io::Result<ProfileCatalog> {
        let record = self.read_record()?;
        if record.pending_delete.is_none() {
            return Ok(record.catalog);
        }
        let _lock = self.lock()?;
        self.load_locked()
    }

    fn load_locked(&self) -> io::Result<ProfileCatalog> {
        let record = self.read_record()?;
        if let Some(id) = record.pending_delete {
            // A prior publication may have completed without its directory sync.
            native_fs::sync_directory(&self.root)?;
            #[cfg(feature = "blocking")]
            super::pinned::PinnedStore::new(&self.root)
                .prepare_profile_removal(id)?
                .finish()?;
            ProfileStorage::new(&self.root, id)
                .prepare_removal()?
                .finish()?;
            self.write(&record.catalog, None)?;
        }
        Ok(record.catalog)
    }

    /// Resolve the current mode and take the persistent lease while holding the
    /// catalog lock. A stale tab selection cannot recreate a deleted store.
    pub fn session(&self, id: Option<u64>) -> io::Result<SessionProfile> {
        let Some(id) = id else {
            return Ok(SessionProfile::Ephemeral);
        };
        let _lock = self.lock()?;
        let catalog = self.load_locked()?;
        let profile = catalog
            .get(id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown browser profile"))?;
        match profile.mode() {
            ProfileMode::Ephemeral => Ok(SessionProfile::Ephemeral),
            ProfileMode::Persistent => ProfileStorage::new(&self.root, id)
                .open()
                .map(SessionProfile::Persistent),
        }
    }

    /// Read only the requested persistent profile's chooser history. The
    /// exclusive vault lease denies concurrent reads from another live session.
    pub fn upload_selections(&self, id: u64) -> io::Result<Vec<super::UploadSelection>> {
        let _lock = self.lock()?;
        let catalog = self.load_locked()?;
        if catalog
            .get(id)
            .is_none_or(|p| p.mode() != ProfileMode::Persistent)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match ProfileStorage::new(&self.root, id).open_existing()? {
            Some(lease) => super::uploads::read(&lease.data),
            None => Ok(Vec::new()),
        }
    }

    /// Clear the selection records (not the local files) in the exact profile.
    pub fn clear_upload_selections(&self, id: u64) -> io::Result<()> {
        let _lock = self.lock()?;
        let catalog = self.load_locked()?;
        if catalog
            .get(id)
            .is_none_or(|p| p.mode() != ProfileMode::Persistent)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let Some(lease) = ProfileStorage::new(&self.root, id).open_existing()? {
            super::uploads::clear(&lease.data)?;
        }
        Ok(())
    }

    fn write(&self, catalog: &ProfileCatalog, pending_delete: Option<u64>) -> io::Result<()> {
        if !catalog.valid() {
            return Err(invalid());
        }
        let bytes = serde_json::to_vec(&StoredCatalog {
            catalog: catalog.clone(),
            pending_delete,
        })
        .map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid());
        }
        let previous = browser_storage::read_private_record(
            &self.path(),
            MAX_RECORD + browser_storage::OVERHEAD,
        )?;
        let data = browser_storage::seal_record(
            PURPOSE,
            previous.as_ref().map(|bytes| bytes.as_slice()),
            &bytes,
        )?;
        let mut temp = native_fs::PrivateStage::begin(&self.root, "browser-profiles")?;
        temp.write_all(&data)?;
        temp.publish(&self.path(), true)?;
        native_fs::sync_directory(&self.root)?;
        super::publication::record(&self.root, READY)
    }

    /// Initialize a fresh, unpublished navigation generation. Its ID range
    /// must be distinct from the retired catalog; never replace an old record.
    pub fn initialize_empty_generation(&self, next_id: u64) -> io::Result<ProfileCatalog> {
        let _lock = self.lock()?;
        if next_id <= 1
            || self.path().try_exists()?
            || self.read_record()?.catalog != ProfileCatalog::default()
        {
            return Err(invalid());
        }
        let mut catalog = ProfileCatalog::default();
        catalog.next_id = next_id;
        self.write(&catalog, None)?;
        Ok(catalog)
    }

    /// Serialize edits and reject a stale catalog from a second instance.
    pub fn replace(&self, previous: &ProfileCatalog, next: &ProfileCatalog) -> io::Result<()> {
        let _lock = self.lock()?;
        if self.load_locked()? != *previous {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "browser profile catalog changed",
            ));
        }
        // Profile deletion uses delete, which also removes its native data.
        if previous
            .profiles()
            .iter()
            .any(|profile| next.get(profile.id()).is_none())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "use profile deletion",
            ));
        }
        if next.next_id < previous.next_id {
            return Err(invalid());
        }
        self.write(next, None)
    }

    /// Publish the confirmed deletion before removing data. A crash leaves
    /// either the old catalog and data intact, or a replayable tombstone.
    pub fn delete(&self, previous: &ProfileCatalog, id: u64) -> io::Result<ProfileCatalog> {
        let _lock = self.lock()?;
        if self.load_locked()? != *previous {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "browser profile catalog changed",
            ));
        }
        let mut next = previous.clone();
        if !next.remove(id) {
            return Err(invalid());
        }
        let removal = ProfileStorage::new(&self.root, id).prepare_removal()?;
        #[cfg(feature = "blocking")]
        let pins = super::pinned::PinnedStore::new(&self.root).prepare_profile_removal(id)?;
        self.write(&next, Some(id))?;
        #[cfg(feature = "blocking")]
        pins.finish()?;
        removal.finish()?;
        self.write(&next, None)?;
        Ok(next)
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid browser profile catalog",
    )
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
