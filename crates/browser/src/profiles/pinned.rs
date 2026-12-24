//! Explicitly pinned pages, not browser history or serialized session state.
use super::{ProfileCatalog, ProfileMode, ProfileStore};
use radiance_platform::{browser_storage, fs as native_fs};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

const RECORD: &str = "pinned-tabs.sealed";
const READY: &str = ".pinned-tabs.ready";
const LEGACY: &str = "pinned-tabs.json";
const PURPOSE: &str = "browser-pins-v1";
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PINS: usize = 64;
pub const PIN_ICON_SIZE: usize = 16;
pub const PIN_ICON_BYTES: usize = PIN_ICON_SIZE * PIN_ICON_SIZE * 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedPage {
    pub profile: Option<u64>,
    pub mode: ProfileMode,
    pub url: String,
    pub title: String,
    /// Fixed, uncompressed RGBA pixels; restored without a file/image decoder.
    pub icon: Option<Vec<u8>>,
}

impl PinnedPage {
    pub fn valid(&self) -> bool {
        self.profile != Some(0)
            && (self.profile.is_some() || self.mode == ProfileMode::Ephemeral)
            && !self.url.is_empty()
            && self.url.len() <= 8192
            && !self
                .url
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            && !self.url.contains('\\')
            && reqwest::Url::parse(&self.url).is_ok_and(|uri| {
                matches!(uri.scheme(), "http" | "https")
                    && self.url.split_once("://").is_some_and(|(_, tail)| {
                        let authority = tail.split(['/', '?', '#']).next().unwrap_or("");
                        !authority.is_empty() && !authority.contains('@')
                    })
                    && uri.host_str().is_some()
                    && uri.username().is_empty()
                    && uri.password().is_none()
            })
            && self.title.len() <= 512
            && !self.title.chars().any(char::is_control)
            && self
                .icon
                .as_ref()
                .is_none_or(|icon| icon.len() == PIN_ICON_BYTES)
    }

    pub fn matches_profile(&self, catalog: &ProfileCatalog) -> bool {
        self.profile
            .map_or(self.mode == ProfileMode::Ephemeral, |id| {
                catalog
                    .get(id)
                    .is_some_and(|profile| profile.mode() == self.mode)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedTab {
    pub id: u64,
    pub page: PinnedPage,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    next_id: u64,
    tabs: Vec<PinnedTab>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            version: 1,
            next_id: 1,
            tabs: Vec::new(),
        }
    }
}

impl Record {
    fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        self.version == 1
            && self.next_id > 0
            && self.tabs.len() <= MAX_PINS
            && self.tabs.iter().all(|tab| {
                tab.id > 0 && tab.id < self.next_id && ids.insert(tab.id) && tab.page.valid()
            })
    }
}

/// Each edit merges with current storage under an exclusive lock. Updates and
/// removals compare the expected entry so another instance cannot lose edits.
pub struct PinnedStore {
    root: PathBuf,
}

impl PinnedStore {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
        }
    }

    fn check_root(&self) -> io::Result<()> {
        let info = fs::symlink_metadata(&self.root)?;
        if !self.root.is_absolute() || !info.is_dir() || !native_fs::is_private(&info) {
            return Err(invalid());
        }
        Ok(())
    }

    fn read(&self) -> io::Result<Record> {
        self.check_root()?;
        let path = self.root.join(RECORD);
        browser_storage::reject_legacy(&self.root.join(LEGACY))?;
        let Some(bytes) =
            browser_storage::read_private_record(&path, MAX_BYTES + browser_storage::OVERHEAD)?
        else {
            if super::publication::exists(&self.root, READY)? {
                return Err(invalid());
            }
            return Ok(Record::default());
        };
        let plaintext = browser_storage::open_record(PURPOSE, &bytes)?;
        Self::decode(&plaintext)
    }

    fn decode(data: &[u8]) -> io::Result<Record> {
        let record: Record = serde_json::from_slice(data).map_err(io::Error::other)?;
        if !record.valid() {
            return Err(invalid());
        }
        Ok(record)
    }

    pub fn load(&self) -> io::Result<Vec<PinnedTab>> {
        Ok(self.read()?.tabs)
    }

    fn edit<T>(&self, apply: impl FnOnce(&mut Record) -> io::Result<T>) -> io::Result<T> {
        self.check_root()?;
        let _lock = browser_storage::lock_private_file(&self.root.join(".pinned-tabs.lock"))?;
        let mut record = self.read()?;
        let result = apply(&mut record)?;
        self.write(&record)?;
        Ok(result)
    }

    fn write(&self, record: &Record) -> io::Result<()> {
        if !record.valid() {
            return Err(invalid());
        }
        let data = serde_json::to_vec(record).map_err(io::Error::other)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        let previous = browser_storage::read_private_record(
            &self.root.join(RECORD),
            MAX_BYTES + browser_storage::OVERHEAD,
        )?;
        let ciphertext = browser_storage::seal_record(
            PURPOSE,
            previous.as_ref().map(|bytes| bytes.as_slice()),
            &data,
        )?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&ciphertext)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join(RECORD))
            .map_err(|err| err.error)?;
        native_fs::sync_directory(&self.root)?;
        super::publication::record(&self.root, READY)
    }

    pub fn insert(&self, page: PinnedPage) -> io::Result<PinnedTab> {
        if !page.valid() {
            return Err(invalid());
        }
        self.edit(|record| {
            if page.profile.is_some()
                && !page.matches_profile(&ProfileStore::new(&self.root).catalog_for_pins()?)
            {
                return Err(invalid());
            }
            if record.tabs.len() >= MAX_PINS {
                return Err(invalid());
            }
            let tab = PinnedTab {
                id: record.next_id,
                page,
            };
            record.next_id = record.next_id.checked_add(1).ok_or_else(invalid)?;
            record.tabs.push(tab.clone());
            Ok(tab)
        })
    }

    pub fn replace(&self, previous: &PinnedTab, page: PinnedPage) -> io::Result<PinnedTab> {
        if !page.valid() || page.profile != previous.page.profile || page.mode != previous.page.mode
        {
            return Err(invalid());
        }
        self.edit(|record| {
            if page.profile.is_some()
                && !page.matches_profile(&ProfileStore::new(&self.root).catalog_for_pins()?)
            {
                return Err(invalid());
            }
            let entry = record
                .tabs
                .iter_mut()
                .find(|tab| **tab == *previous)
                .ok_or_else(stale)?;
            entry.page = page;
            Ok(entry.clone())
        })
    }

    /// Validate and lock pin storage before publishing a profile deletion.
    /// A corrupt pin file must not strand a fresh profile tombstone.
    pub(super) fn prepare_profile_removal(&self, profile: u64) -> io::Result<PreparedPinRemoval> {
        self.check_root()?;
        let lock = browser_storage::lock_private_file(&self.root.join(".pinned-tabs.lock"))?;
        let mut record = self.read()?;
        let before = record.tabs.len();
        record.tabs.retain(|tab| tab.page.profile != Some(profile));
        let record = (record.tabs.len() != before).then_some(record);
        Ok(PreparedPinRemoval {
            store: Self::new(&self.root),
            record,
            _lock: lock,
        })
    }

    pub fn remove(&self, previous: &PinnedTab) -> io::Result<()> {
        self.edit(|record| {
            let index = record
                .tabs
                .iter()
                .position(|tab| tab == previous)
                .ok_or_else(stale)?;
            record.tabs.remove(index);
            Ok(())
        })
    }
}

/// Keep the pin lock until the profile tombstone is published and all its
/// matching records are durably pruned. No pin data changes during preflight.
pub(super) struct PreparedPinRemoval {
    store: PinnedStore,
    record: Option<Record>,
    _lock: File,
}

impl PreparedPinRemoval {
    pub(super) fn finish(self) -> io::Result<()> {
        if let Some(record) = self.record.as_ref() {
            self.store.write(record)?;
        }
        Ok(())
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid pinned tabs record")
}

fn stale() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "pinned tab changed in another instance",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProfileDraft;

    fn private_root() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        native_fs::create_private_directories(&root).unwrap();
        (temp, root)
    }

    fn page(url: &str) -> PinnedPage {
        PinnedPage {
            profile: None,
            mode: ProfileMode::Ephemeral,
            url: url.into(),
            title: "Example".into(),
            icon: Some(vec![42; PIN_ICON_BYTES]),
        }
    }

    #[test]
    fn missing_published_pins_do_not_restart_the_id_sequence() {
        let (_temp, root) = private_root();
        super::super::publication::record(&root, READY).unwrap();
        let store = PinnedStore::new(&root);
        assert!(store.load().is_err());
        assert!(store.insert(page("https://example.test/")).is_err());
        assert!(!root.join(RECORD).exists());
    }

    #[test]
    fn old_pins_are_never_read_or_overwritten() {
        let (_temp, root) = private_root();
        let path = root.join(LEGACY);
        native_fs::create_new_private(&path)
            .unwrap()
            .write_all(b"legacy pins")
            .unwrap();
        let pins = PinnedStore::new(&root);
        assert_eq!(pins.load().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(pins.insert(page("https://example.test/")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"legacy pins");
        assert!(!root.join(RECORD).exists());
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn persistence_merges_other_instances_and_rejects_stale_updates() {
        crate::profiles::assert_isolated_keyring();
        let (_temp, root) = private_root();
        let a = PinnedStore::new(&root);
        let b = PinnedStore::new(&root);
        let first = a
            .insert(page("https://one.test/path?signature=abc"))
            .unwrap();
        let second = b.insert(page("http://two.test/")).unwrap();
        assert_eq!(a.load().unwrap(), vec![first.clone(), second.clone()]);
        let updated = a.replace(&first, page("https://one.test/next")).unwrap();
        assert!(b.remove(&first).is_err());
        b.remove(&second).unwrap();
        assert_eq!(a.load().unwrap(), [updated]);
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn rejects_unsafe_urls_icons_and_changed_profiles() {
        crate::profiles::assert_isolated_keyring();
        for url in [
            "file:///tmp/a",
            "data:text/plain,test",
            "javascript:void(0)",
            "https://user:password@example.test/",
            "https://a.test/\n",
            "https://a.test/\\evil",
            "https:///",
        ] {
            assert!(!page(url).valid(), "{url:?}");
        }
        let mut p = page("https://one.test/");
        p.icon = Some(vec![1; 2]);
        assert!(!p.valid());
        p.icon = None;
        p.profile = Some(1);
        p.mode = ProfileMode::Persistent;
        let mut catalog = ProfileCatalog::default();
        assert!(!p.matches_profile(&catalog));
        assert_eq!(
            catalog.upsert(
                None,
                ProfileDraft {
                    name: "One".into(),
                    mode: ProfileMode::Persistent,
                    ..Default::default()
                }
            ),
            Some(1)
        );
        assert!(p.matches_profile(&catalog));
        p.mode = ProfileMode::Ephemeral;
        assert!(!p.matches_profile(&catalog));
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn profile_deletion_removes_only_its_pins() {
        crate::profiles::assert_isolated_keyring();
        let (_temp, root) = private_root();
        let profiles = ProfileStore::new(&root);
        let before = profiles.load().unwrap();
        let mut catalog = before.clone();
        let id = catalog
            .upsert(
                None,
                ProfileDraft {
                    name: "Delete".into(),
                    mode: ProfileMode::Persistent,
                    ..Default::default()
                },
            )
            .unwrap();
        profiles.replace(&before, &catalog).unwrap();
        let pins = PinnedStore::new(&root);
        let other = pins.insert(page("https://other.test/")).unwrap();
        let mut own = page("https://private.test/");
        own.profile = Some(id);
        own.mode = ProfileMode::Persistent;
        pins.insert(own.clone()).unwrap();
        profiles.delete(&catalog, id).unwrap();
        assert_eq!(pins.load().unwrap(), [other]);
        assert!(pins.insert(own).is_err());
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn corrupt_pins_do_not_publish_a_profile_deletion_tombstone() {
        crate::profiles::assert_isolated_keyring();
        let (_temp, root) = private_root();
        let profiles = ProfileStore::new(&root);
        let previous = profiles.load().unwrap();
        let mut catalog = previous.clone();
        let id = catalog
            .upsert(
                None,
                ProfileDraft {
                    name: "Keep".into(),
                    mode: ProfileMode::Persistent,
                    ..Default::default()
                },
            )
            .unwrap();
        profiles.replace(&previous, &catalog).unwrap();
        let path = root.join(RECORD);
        let mut file = native_fs::create_new_private(&path).unwrap();
        file.write_all(b"invalid-json").unwrap();
        file.sync_all().unwrap();
        drop(file);
        assert!(profiles.delete(&catalog, id).is_err());
        assert_eq!(profiles.load().unwrap(), catalog);
        assert!(profiles.session(Some(id)).is_ok());
        assert_eq!(fs::read(path).unwrap(), b"invalid-json");
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn invalid_or_insecure_store_is_never_overwritten() {
        crate::profiles::assert_isolated_keyring();
        let (_temp, root) = private_root();
        let target = root.join(RECORD);
        let private = root.join("target");
        fs::write(&private, b"keep").unwrap();
        std::os::unix::fs::symlink(&private, &target).unwrap();
        let store = PinnedStore::new(&root);
        assert!(store.insert(page("https://one.test/")).is_err());
        assert_eq!(fs::read(private).unwrap(), b"keep");
    }
}
