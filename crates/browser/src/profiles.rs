//! Named browser profiles and their private catalog, independent of the UI.

use radiance_platform::{
    browser_storage::{self, ProfileLease, ProfileStorage},
    fs as native_fs,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MAX_RECORD: u64 = 65_536;
const RECORD: &str = "browser-profiles.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMode {
    #[default]
    Ephemeral,
    Persistent,
}

impl ProfileMode {
    pub const ALL: [Self; 2] = [Self::Ephemeral, Self::Persistent];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileColor {
    #[default]
    Blue,
    Green,
    Orange,
    Purple,
    Red,
    Gray,
}

impl ProfileColor {
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Green,
        Self::Orange,
        Self::Purple,
        Self::Red,
        Self::Gray,
    ];
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Self::Blue => [139, 176, 192],
            Self::Green => [133, 216, 178],
            Self::Orange => [231, 173, 136],
            Self::Purple => [182, 151, 229],
            Self::Red => [245, 145, 141],
            Self::Gray => [154, 145, 152],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    id: u64,
    name: String,
    mode: ProfileMode,
    color: ProfileColor,
}

impl Profile {
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn mode(&self) -> ProfileMode {
        self.mode
    }
    pub fn color(&self) -> ProfileColor {
        self.color
    }
    pub fn draft(&self) -> ProfileDraft {
        ProfileDraft {
            name: self.name.clone(),
            mode: self.mode,
            color: self.color,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDraft {
    pub name: String,
    pub mode: ProfileMode,
    pub color: ProfileColor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCatalog {
    version: u8,
    next_id: u64,
    default: Option<u64>,
    profiles: Vec<Profile>,
}

impl Default for ProfileCatalog {
    fn default() -> Self {
        Self {
            version: 1,
            next_id: 1,
            default: None,
            profiles: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum SessionProfile {
    Ephemeral,
    Persistent(ProfileLease),
}

impl ProfileCatalog {
    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }
    pub fn default_id(&self) -> Option<u64> {
        self.default
    }
    pub fn get(&self, id: u64) -> Option<&Profile> {
        self.profiles.iter().find(|entry| entry.id == id)
    }

    pub fn set_default(&mut self, id: Option<u64>) -> bool {
        if id.is_some_and(|id| self.get(id).is_none()) {
            return false;
        }
        self.default = id;
        true
    }

    pub fn valid_draft(&self, id: Option<u64>, draft: &ProfileDraft) -> bool {
        let name = draft.name.trim();
        let folded = name.to_lowercase();
        valid_name(name)
            && self
                .profiles
                .iter()
                .all(|profile| Some(profile.id) == id || profile.name.to_lowercase() != folded)
    }

    pub fn upsert(&mut self, id: Option<u64>, draft: ProfileDraft) -> Option<u64> {
        if !self.valid_draft(id, &draft) {
            return None;
        }
        let name = draft.name.trim().to_owned();
        match id {
            Some(id) => {
                let profile = self.profiles.iter_mut().find(|profile| profile.id == id)?;
                profile.name = name;
                profile.mode = draft.mode;
                profile.color = draft.color;
                Some(id)
            }
            None => {
                let id = self.next_id;
                self.next_id = self.next_id.checked_add(1)?;
                self.profiles.push(Profile {
                    id,
                    name,
                    mode: draft.mode,
                    color: draft.color,
                });
                Some(id)
            }
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let Some(index) = self.profiles.iter().position(|profile| profile.id == id) else {
            return false;
        };
        self.profiles.remove(index);
        if self.default == Some(id) {
            self.default = None;
        }
        true
    }

    fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        self.version == 1
            && self.next_id > 0
            && self.profiles.iter().all(|profile| {
                profile.id > 0
                    && profile.id < self.next_id
                    && ids.insert(profile.id)
                    && valid_name(&profile.name)
                    && profile.name == profile.name.trim()
                    && names.insert(profile.name.to_lowercase())
            })
            && self.default.is_none_or(|id| ids.contains(&id))
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 96 && !name.chars().any(char::is_control)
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
        let path = self.path();
        let before = match fs::symlink_metadata(&path) {
            Ok(info) => info,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(StoredCatalog::default());
            }
            Err(error) => return Err(error),
        };
        let valid = |info: &fs::Metadata| {
            info.is_file()
                && native_fs::is_private(info)
                && native_fs::link_count(info) == 1
                && info.len() <= MAX_RECORD
        };
        if !valid(&before) {
            return Err(invalid());
        }
        let file = File::open(path)?;
        let after = file.metadata()?;
        if !valid(&after) || !native_fs::same_file(&before, &after) {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid());
        }
        let record: StoredCatalog = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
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
        match profile.mode {
            ProfileMode::Ephemeral => Ok(SessionProfile::Ephemeral),
            ProfileMode::Persistent => ProfileStorage::new(&self.root, id)
                .open()
                .map(SessionProfile::Persistent),
        }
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
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(self.path()).map_err(|error| error.error)?;
        native_fs::sync_directory(&self.root)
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
        self.write(&next, Some(id))?;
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
mod tests {
    use super::*;

    fn draft(name: &str, mode: ProfileMode) -> ProfileDraft {
        ProfileDraft {
            name: name.into(),
            mode,
            color: ProfileColor::Blue,
        }
    }

    #[test]
    fn profile_identity_survives_edits_and_deleted_ids_are_not_reused() {
        let mut catalog = ProfileCatalog::default();
        let first = catalog
            .upsert(None, draft("Games", ProfileMode::Persistent))
            .unwrap();
        let second = catalog
            .upsert(None, draft("Work", ProfileMode::Ephemeral))
            .unwrap();
        assert!(
            catalog
                .upsert(None, draft(" games ", ProfileMode::Ephemeral))
                .is_none()
        );
        assert!(
            catalog
                .upsert(Some(first), draft("Personal", ProfileMode::Ephemeral))
                .is_some()
        );
        assert_eq!(catalog.get(first).unwrap().name(), "Personal");
        assert!(catalog.set_default(Some(first)));
        assert!(catalog.remove(first));
        assert_eq!(catalog.default_id(), None);
        assert!(
            catalog
                .upsert(None, draft("New", ProfileMode::Persistent))
                .unwrap()
                > second
        );
    }

    #[test]
    fn persistent_storage_is_selected_only_for_the_chosen_mode() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        native_fs::create_private_directories(&root).unwrap();
        let store = ProfileStore::new(&root);
        let mut catalog = ProfileCatalog::default();
        let first = catalog
            .upsert(None, draft("Games", ProfileMode::Persistent))
            .unwrap();
        let second = catalog
            .upsert(None, draft("Work", ProfileMode::Ephemeral))
            .unwrap();
        store.replace(&ProfileCatalog::default(), &catalog).unwrap();
        assert!(matches!(
            store.session(None).unwrap(),
            SessionProfile::Ephemeral
        ));
        assert!(matches!(
            store.session(Some(second)).unwrap(),
            SessionProfile::Ephemeral
        ));
        assert!(!root.join("browser-profiles").exists());
        let held = store.session(Some(first)).unwrap();
        assert!(matches!(held, SessionProfile::Persistent(_)));
        assert!(store.delete(&catalog, first).is_err());
        drop(held);
        store.delete(&catalog, first).unwrap();
        assert!(store.session(Some(first)).is_err());
        assert!(store.session(Some(999)).is_err());
    }

    #[test]
    fn opening_the_store_completes_a_committed_deletion_after_interruption() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        native_fs::create_private_directories(&root).unwrap();
        let store = ProfileStore::new(&root);
        let mut catalog = ProfileCatalog::default();
        let id = catalog
            .upsert(None, draft("Games", ProfileMode::Persistent))
            .unwrap();
        store.replace(&ProfileCatalog::default(), &catalog).unwrap();
        let SessionProfile::Persistent(lease) = store.session(Some(id)).unwrap() else {
            unreachable!()
        };
        let data = lease.data.clone();
        fs::write(data.join("sample"), b"fixture").unwrap();
        drop(lease);
        catalog.remove(id);
        store.write(&catalog, Some(id)).unwrap();
        assert!(data.exists());
        assert_eq!(store.load().unwrap(), catalog);
        assert!(!data.exists());
        assert!(store.read_record().unwrap().pending_delete.is_none());
        assert_eq!(store.load().unwrap(), catalog);
    }

    #[test]
    fn store_roundtrips_and_deletes_only_the_selected_profile_data() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        native_fs::create_private_directories(&root).unwrap();
        let store = ProfileStore::new(&root);
        let empty = store.load().unwrap();
        let mut catalog = empty.clone();
        let first = catalog
            .upsert(None, draft("Games", ProfileMode::Persistent))
            .unwrap();
        let second = catalog
            .upsert(None, draft("Work", ProfileMode::Persistent))
            .unwrap();
        catalog.set_default(Some(first));
        store.replace(&empty, &catalog).unwrap();
        assert_eq!(store.load().unwrap(), catalog);
        let first_lease = ProfileStorage::new(&root, first).open().unwrap();
        let second_lease = ProfileStorage::new(&root, second).open().unwrap();
        fs::write(first_lease.data.join("sample"), b"first").unwrap();
        fs::write(second_lease.data.join("sample"), b"second").unwrap();
        assert!(store.delete(&catalog, first).is_err());
        assert_eq!(store.load().unwrap(), catalog);
        let first_data = first_lease.data.clone();
        drop(first_lease);
        let next = store.delete(&catalog, first).unwrap();
        assert_eq!(next.default_id(), None);
        assert!(!first_data.exists());
        assert_eq!(
            fs::read(second_lease.data.join("sample")).unwrap(),
            b"second"
        );
        assert_eq!(store.load().unwrap(), next);
        assert!(store.replace(&catalog, &catalog).is_err());
    }
}
