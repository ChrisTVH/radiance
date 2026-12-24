//! Last-known-good snapshots and atomic publication.
use super::{
    FilterCatalog, FilterLanguage, ListState, PreparedUpdate, SOURCES, UpdateError,
    sources::BUNDLED_SOURCE_COUNT,
};
use radiance_platform::{browser_storage, fs as native_fs};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;

// Per-instance generation counters cannot detect an atomic replacement by
// another process or by a catalog opened for a different language.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct CacheRevision {
    file: native_fs::FileIdentity,
    changed: (i64, i64),
}

impl CacheRevision {
    fn from_file(info: &fs::Metadata) -> io::Result<Self> {
        if !info.is_file() || native_fs::unix_mode(info) & 0o022 != 0 {
            return Err(io::Error::other("invalid filter cache file"));
        }
        Ok(Self {
            file: native_fs::FileIdentity::from_metadata(info),
            changed: native_fs::change_stamp(info),
        })
    }

    fn current(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(info) => Self::from_file(&info).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn check_cache_directory(path: &Path) -> io::Result<()> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_dir() || native_fs::unix_mode(&info) & 0o022 != 0 {
        return Err(io::Error::other(
            "filter cache directory is not application-controlled",
        ));
    }
    Ok(())
}

impl FilterCatalog {
    /// Read the last known good snapshot. Missing, corrupt or incompatible
    /// cache content falls back to the bundled lists without network access.
    pub fn load(cache_directory: &Path, language: FilterLanguage) -> Self {
        let path = cache_directory.join("subscriptions-v1.json");
        let revision = check_cache_directory(cache_directory)
            .ok()
            .and_then(|()| CacheRevision::current(&path).ok().flatten());
        let entries = revision.and_then(|revision| {
            let file = File::open(&path).ok()?;
            let info = file.metadata().ok()?;
            if CacheRevision::from_file(&info).ok()? != revision || info.len() > MAX_CACHE_BYTES {
                return None;
            }
            let mut bytes = Vec::new();
            file.take(MAX_CACHE_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_CACHE_BYTES {
                return None;
            }
            let mut lists: Vec<ListState> = serde_json::from_slice(&bytes).ok()?;
            if lists.len() == BUNDLED_SOURCE_COUNT {
                // Version 1 originally held only the offline baseline. Append
                // empty remote entries without discarding valid old cache data.
                lists.extend(
                    SOURCES[BUNDLED_SOURCE_COUNT..]
                        .iter()
                        .map(ListState::bundled),
                );
            }
            let lists: [ListState; SOURCES.len()] = lists.try_into().ok()?;
            SOURCES
                .iter()
                .zip(&lists)
                .all(|(source, state)| {
                    state.is_missing(source) || source.validate(&state.body).is_ok()
                })
                .then_some(lists)
        });
        let loaded_snapshot = entries.is_some();
        Self {
            path,
            language,
            lists: entries.unwrap_or_else(|| SOURCES.each_ref().map(ListState::bundled)),
            revision,
            loaded_snapshot,
            generation: 0,
        }
    }

    /// Persist a candidate after the caller has validated the native filter format.
    /// The platform coordinator calls this before swapping in the validated filter.
    pub fn commit_verified(&mut self, update: PreparedUpdate) -> Result<(), UpdateError> {
        self.check_update(&update)?;
        let parent = self.path.parent().ok_or_else(|| {
            UpdateError::Storage(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Filter cache has no parent",
            ))
        })?;
        native_fs::create_private_directories(parent).map_err(UpdateError::Storage)?;
        check_cache_directory(parent).map_err(UpdateError::Storage)?;
        let _lock = browser_storage::lock_private_file(&parent.join(".subscriptions-v1.lock"))
            .map_err(UpdateError::Storage)?;
        if CacheRevision::current(&self.path).map_err(UpdateError::Storage)? != self.revision {
            return Err(UpdateError::Stale);
        }
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(UpdateError::Storage)?;
        let bytes = serde_json::to_vec(&update.lists).map_err(UpdateError::Encoding)?;
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return Err(UpdateError::Storage(io::Error::new(
                io::ErrorKind::InvalidData,
                "Filter snapshot exceeds cache size limit",
            )));
        }
        file.write_all(&bytes).map_err(UpdateError::Storage)?;
        file.flush().map_err(UpdateError::Storage)?;
        file.as_file().sync_all().map_err(UpdateError::Storage)?;
        let published = file
            .persist(&self.path)
            .map_err(|error| UpdateError::Storage(error.error))?;
        native_fs::sync_directory(parent).map_err(UpdateError::Storage)?;
        self.revision = Some(
            CacheRevision::from_file(&published.metadata().map_err(UpdateError::Storage)?)
                .map_err(UpdateError::Storage)?,
        );
        self.lists = update.lists;
        self.loaded_snapshot = true;
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }
}
