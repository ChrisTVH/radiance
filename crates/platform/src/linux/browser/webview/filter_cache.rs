//! A bounded, private native-filter cache. Cache availability is optional;
//! every failed lookup still goes through WebKit's normal compilation.
use crate::{browser_storage, fs as native_fs};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use webkit6::glib;

// Keep a few generations so a refresh need not replace a filter still leased
// by another session. Each slot reuses the same identifiers for all partitions.
const SLOT_COUNT: usize = 4;
const MAX_PARTS: usize = 16;
const DIGEST_LENGTH: usize = 64;
const MARKER_LENGTH: usize = DIGEST_LENGTH * 2 + 1;
const MAX_STORE_BYTES: u64 = 256 * 1024 * 1024;

pub(super) struct CacheSlot {
    path: PathBuf,
    marker: File,
    key: String,
    hit: bool,
}

fn private_dir(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !native_fs::is_private(&metadata) {
        return Err(io::Error::other("Native filter directory is not private"));
    }
    Ok(())
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            native_fs::create_private_directories(path)?;
        }
        Err(e) => return Err(e),
    }
    private_dir(path)
}

fn store_entries(
    path: &Path,
    enforce_budget: bool,
) -> io::Result<Vec<(fs::DirEntry, fs::Metadata)>> {
    private_dir(path)?;
    let mut entries = Vec::new();
    let mut total = 0_u64;
    // The WebKit store is flat. Refuse links, non-regular entries, or files
    // another user could modify; never clean up or follow arbitrary entries.
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if !metadata.is_file()
            || native_fs::link_count(&metadata) != 1
            || native_fs::unix_mode(&metadata) & 0o022 != 0
            || entries.len() >= MAX_PARTS
        {
            return Err(io::Error::other("Unsafe native filter store entry"));
        }
        if enforce_budget {
            total = total
                .checked_add(metadata.len())
                .filter(|sum| *sum <= MAX_STORE_BYTES)
                .ok_or_else(|| io::Error::other("Native filter cache exceeds size limit"))?;
        }
        entries.push((entry, metadata));
    }
    entries.sort_unstable_by_key(|(entry, _)| entry.file_name());
    Ok(entries)
}

fn store_digest(path: &Path, sync: bool) -> io::Result<String> {
    let entries = store_entries(path, true)?;
    let mut digest = glib::Checksum::new(glib::ChecksumType::Sha256)
        .ok_or_else(|| io::Error::other("SHA-256 unavailable"))?;
    digest.update(&(entries.len() as u64).to_le_bytes());
    let mut buffer = [0_u8; 32 * 1024];
    for (entry, before) in entries {
        let name = entry.file_name();
        let name = name.as_bytes();
        let mut file = File::open(entry.path())?;
        let metadata = file.metadata()?;
        if !native_fs::same_file(&before, &metadata) || metadata.len() != before.len() {
            return Err(io::Error::other("Native filter file changed"));
        }
        digest.update(&(name.len() as u64).to_le_bytes());
        digest.update(name);
        digest.update(&metadata.len().to_le_bytes());
        let mut remaining = metadata.len();
        while remaining != 0 {
            let limit = remaining.min(buffer.len() as u64) as usize;
            let count = file.read(&mut buffer[..limit])?;
            if count == 0 {
                return Err(io::Error::other("Truncated native filter file"));
            }
            digest.update(&buffer[..count]);
            remaining -= count as u64;
        }
        if file.read(&mut buffer[..1])? != 0 || file.metadata()?.len() != metadata.len() {
            return Err(io::Error::other("Native filter file changed while reading"));
        }
        if sync {
            file.sync_all()?;
        }
    }
    digest
        .string()
        .ok_or_else(|| io::Error::other("Could not finish native store checksum"))
}

fn base(directory: &Path) -> io::Result<PathBuf> {
    // The subscription cache can predate the native cache. Its root must be
    // under an application-owned private profile, never a symbolic link.
    if !directory.is_absolute() {
        return Err(io::Error::other("Expected an absolute filter cache path"));
    }
    let profile = directory
        .parent()
        .ok_or_else(|| io::Error::other("Filter cache has no profile root"))?;
    private_dir(profile)?;
    native_fs::create_private_directories(directory)?;
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || native_fs::unix_mode(&metadata) & 0o022 != 0 {
        return Err(io::Error::other("Unsafe subscription cache directory"));
    }
    let base = directory.join("native-v1");
    create_private_dir(&base)?;
    Ok(base)
}

fn content_key(parts: &[Vec<u8>], version: [u32; 3]) -> Option<String> {
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return None;
    }
    let mut hash = glib::Checksum::new(glib::ChecksumType::Sha256)?;
    hash.update(b"radiance-native-content-filter-v1\0");
    for version in version {
        hash.update(&version.to_le_bytes());
    }
    hash.update(std::env::consts::ARCH.as_bytes());
    hash.update(&[0]);
    hash.update(&(parts.len() as u64).to_le_bytes());
    for part in parts {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.string()
}

impl CacheSlot {
    pub(super) fn input_key(parts: &[Vec<u8>]) -> Option<String> {
        content_key(
            parts,
            [
                webkit6::functions::major_version(),
                webkit6::functions::minor_version(),
                webkit6::functions::micro_version(),
            ],
        )
    }

    #[cfg(all(test, feature = "offscreen"))]
    pub(super) fn acquire(directory: &Path, parts: &[Vec<u8>]) -> Option<Self> {
        Self::acquire_key(directory, Self::input_key(parts)?)
    }

    pub(super) fn acquire_key(directory: &Path, key: String) -> Option<Self> {
        let base = base(directory).ok()?;
        let mut fallback: Option<(Self, Option<std::time::SystemTime>, bool)> = None;
        for index in 0..SLOT_COUNT {
            let path = base.join(format!("slot-{index}"));
            // Keep the marker/lease outside WebKit's directory so only WebKit
            // ever touches its compiled files. No unlocked read is trusted.
            let Ok(marker) =
                browser_storage::lock_private_file(&base.join(format!("slot-{index}.lock")))
            else {
                continue;
            };
            let Ok(metadata) = marker.metadata() else {
                continue;
            };
            if metadata.len() > MARKER_LENGTH as u64 {
                continue;
            }
            if create_private_dir(&path)
                .and_then(|()| store_entries(&path, false))
                .is_err()
            {
                continue;
            }
            let mut slot = Self {
                path,
                marker,
                key: key.clone(),
                hit: false,
            };
            let mut previous = String::new();
            if Read::by_ref(&mut slot.marker)
                .take(MARKER_LENGTH as u64 + 1)
                .read_to_string(&mut previous)
                .is_err()
                || previous.len() > MARKER_LENGTH
            {
                continue;
            }
            // Hash compiled bytes only when the published input key matches.
            slot.hit = previous
                .split_once(':')
                .is_some_and(|(published, expected)| {
                    published == key
                        && store_digest(&slot.path, false).is_ok_and(|actual| actual == expected)
                });
            if slot.hit {
                return Some(slot);
            }
            let empty = previous.is_empty();
            let modified = metadata.modified().ok();
            if fallback.as_ref().is_none_or(|(_, old, old_empty)| {
                (empty && !old_empty) || (empty == *old_empty && modified < *old)
            }) {
                fallback = Some((slot, modified, empty));
            }
        }
        fallback.map(|(slot, _, _)| slot)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn hit(&self) -> bool {
        self.hit
    }

    /// Identify only canonical files written by our WebKit filter IDs. The
    /// slot lease excludes other Radiance readers/writers; unknown entries
    /// are never interpreted as a partition to remove.
    pub(super) fn obsolete_parts(&self, count: usize) -> io::Result<Vec<usize>> {
        if !(1..=MAX_PARTS).contains(&count) {
            return Err(io::Error::other("Invalid native partition count"));
        }
        let mut obsolete = Vec::new();
        for (entry, _) in store_entries(&self.path, false)? {
            let name = entry.file_name();
            let Some(index) = name
                .to_str()
                .and_then(|name| name.strip_prefix("ContentRuleList-radiance-content-blocking-"))
                .and_then(|index| {
                    let value = index.parse::<usize>().ok()?;
                    (index == value.to_string() && value < MAX_PARTS).then_some(value)
                })
            else {
                continue;
            };
            if index >= count {
                obsolete.push(index);
            }
        }
        Ok(obsolete)
    }

    /// Clear the publication marker durably before even one partition changes.
    /// A crash or failed compile must never advertise a mixed generation.
    pub(super) fn invalidate(&mut self) -> io::Result<()> {
        self.hit = false;
        self.marker.set_len(0)?;
        self.marker.seek(SeekFrom::Start(0))?;
        self.marker.sync_all()
    }

    /// Only publish after WebKit accepts every partition. No source text or
    /// browsing data is included in this marker, just the content digest.
    pub(super) fn publish(&mut self) -> io::Result<()> {
        let digest = store_digest(&self.path, true)?;
        native_fs::sync_directory(&self.path)?;
        self.marker.seek(SeekFrom::Start(0))?;
        self.marker
            .write_all(format!("{}:{digest}", self.key).as_bytes())?;
        self.marker.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VERSION: [u32; 3] = [2, 54, 5];

    fn root() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    fn acquire(directory: &Path, parts: &[Vec<u8>]) -> Option<CacheSlot> {
        CacheSlot::acquire_key(directory, content_key(parts, VERSION)?)
    }

    #[test]
    fn digest_preserves_boundaries_and_order() {
        let keys = [
            vec![b"ab".to_vec(), b"c".to_vec()],
            vec![b"a".to_vec(), b"bc".to_vec()],
            vec![b"c".to_vec(), b"ab".to_vec()],
        ]
        .map(|parts| content_key(&parts, VERSION).unwrap());
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[0], keys[2]);
        assert_ne!(
            content_key(&[b"same".to_vec()], VERSION),
            content_key(&[b"same".to_vec()], [2, 54, 6])
        );
    }

    #[test]
    fn publication_is_invalidated_and_held_slots_are_not_reused() {
        let root = root();
        let directory = root.path().join("browser-filters");
        let parts = vec![b"one".to_vec()];
        let mut first = acquire(&directory, &parts).unwrap();
        assert!(!first.hit());
        let path = first.path().to_owned();
        first.invalidate().unwrap();
        fs::write(first.path().join("fixture-filter"), b"original").unwrap();
        first.publish().unwrap();
        let other = acquire(&directory, &parts).unwrap();
        assert_ne!(other.path(), path);
        drop(other);
        drop(first);
        let hit = acquire(&directory, &parts).unwrap();
        assert!(hit.hit());
        assert_eq!(hit.path(), path);
        fs::write(hit.path().join("fixture-filter"), b"modified").unwrap();
        drop(hit);
        assert!(!acquire(&directory, &parts).unwrap().hit());
        let mut other = acquire(&directory, &[b"two".to_vec()]).unwrap();
        other.publish().unwrap();
        other.invalidate().unwrap();
        drop(other);
        assert!(!acquire(&directory, &[b"two".to_vec()]).unwrap().hit());
    }

    #[test]
    fn obsolete_parts_are_canonical_and_exclude_other_slots() {
        let root = root();
        let directory = root.path().join("browser-filters");
        let parts = vec![b"one".to_vec()];
        let slot = acquire(&directory, &parts).unwrap();
        let other = acquire(&directory, &parts).unwrap();
        for name in [
            "ContentRuleList-radiance-content-blocking-0",
            "ContentRuleList-radiance-content-blocking-2",
            "ContentRuleList-radiance-content-blocking-15",
            "ContentRuleList-radiance-content-blocking-02",
            "ContentRuleList-radiance-content-blocking-16",
            "foreign",
        ] {
            fs::write(slot.path().join(name), b"fixture").unwrap();
        }
        fs::write(
            other
                .path()
                .join("ContentRuleList-radiance-content-blocking-3"),
            b"keep",
        )
        .unwrap();
        assert_eq!(slot.obsolete_parts(1).unwrap(), vec![15, 2]);
        assert!(slot.obsolete_parts(0).is_err());
        assert!(
            other
                .path()
                .join("ContentRuleList-radiance-content-blocking-3")
                .exists()
        );
    }

    #[test]
    fn symlink_and_busy_cache_do_not_block_preparation() {
        let root = root();
        let directory = root.path().join("browser-filters");
        let parts = vec![b"one".to_vec()];
        let leases: Vec<_> = (0..SLOT_COUNT)
            .map(|_| acquire(&directory, &parts).unwrap())
            .collect();
        assert!(acquire(&directory, &parts).is_none());
        drop(leases);
        let target = root.path().join("unrelated");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"untouched").unwrap();
        let unsafe_directory = root.path().join("link");
        std::os::unix::fs::symlink(&target, &unsafe_directory).unwrap();
        assert!(acquire(&unsafe_directory, &parts).is_none());
        assert_eq!(fs::read(target.join("keep")).unwrap(), b"untouched");
    }
}
