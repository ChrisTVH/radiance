//! Encrypted download provenance and source URLs for browser-originated transfers.
//!
//! The empty per-download marker routes reads and writes to the authenticated
//! bundle even in lightweight builds and when the wallet is unavailable. A
//! marker is durable before a new browser source can be saved; legacy source
//! files never become an unencrypted fallback.
use super::{MAX_SOURCE, SERIAL, entry, read_source, valid_url};
use radiance_core::download::DownloadId;
use radiance_platform::{
    browser_storage::{OVERHEAD, open_record, read_private_record, seal_record},
    fs as native_fs,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

const PURPOSE: &str = "radiance.browser-download-sources.v1";
const FILE: &str = "browser-download-sources.sealed";
const READY: &str = ".browser-download-sources.ready";
const MARKER: &str = ".browser-source";
const LEGACY: &str = ".browser-origin";
const MAGIC: &[u8; 8] = b"RADBSRC1";
const MAGIC_CLAIMS: &[u8; 8] = b"RADBSRC2";
const MAX_RECORD: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;

#[derive(Default)]
struct Sources {
    records: BTreeMap<u64, Source>,
}

struct Source {
    single_claim: bool,
    current: Option<String>,
    original: Option<String>,
    // Kept opaque in lightweight builds, where browser_bridge is not compiled.
    origin: Option<String>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid protected browser download sources",
    )
}

fn named(root: &Path, id: DownloadId, suffix: &str) -> PathBuf {
    root.join(format!("{}{suffix}", id.0))
}

pub(super) fn marker_path(root: &Path, id: DownloadId) -> PathBuf {
    named(root, id, MARKER)
}

pub(super) fn legacy_path(root: &Path, id: DownloadId) -> PathBuf {
    named(root, id, LEGACY)
}

fn marker_exists(path: &Path) -> io::Result<bool> {
    match entry(path)? {
        Some(info) if info.len() == 0 => Ok(true),
        Some(_) => Err(invalid()),
        None => Ok(false),
    }
}

fn durable_marker(root: &Path, path: &Path, directory: &File) -> io::Result<()> {
    if marker_exists(path)? {
        return Ok(());
    }
    // Empty file: no keys, URLs, or origin metadata are stored here.
    let file = native_fs::create_new_private(path)?;
    native_fs::set_private_file_permissions(&file)?;
    file.sync_all()?;
    native_fs::sync_directory_handle(directory)?;
    if !marker_exists(path)? || path.parent() != Some(root) {
        return Err(invalid());
    }
    Ok(())
}

const READY_CLAIMS: &[u8; 8] = b"RADBCLM1";
const MAX_READY: u64 = 8 + MAX_ENTRIES as u64 * 8;

/// The ready marker is also a bounded routing index. It is not a grant:
/// an indexed ID must never be used without authenticating the bundle.
fn ready_ids(root: &Path) -> io::Result<Option<BTreeSet<u64>>> {
    let Some(data) = read_private_record(&root.join(READY), MAX_READY)? else {
        return Ok(None);
    };
    if data.is_empty() {
        return Ok(Some(BTreeSet::new()));
    }
    let Some(data) = data.strip_prefix(READY_CLAIMS) else {
        return Err(invalid());
    };
    let (chunks, tail) = data.as_chunks::<8>();
    if !tail.is_empty() || chunks.len() > MAX_ENTRIES {
        return Err(invalid());
    }
    let mut ids = BTreeSet::new();
    for value in chunks {
        let id = u64::from_le_bytes(*value);
        if id == 0 || !ids.insert(id) {
            return Err(invalid());
        }
    }
    Ok(Some(ids))
}

fn ensure_ready(root: &Path, directory: &File) -> io::Result<()> {
    if ready_ids(root)?.is_none() {
        durable_marker(root, &root.join(READY), directory)?;
    }
    Ok(())
}

/// Reuse the existing ready record, publishing the no-secret index before
/// its authenticated claim. A crash in between must still forbid reuse.
fn write_ready(root: &Path, directory: &File, ids: &BTreeSet<u64>) -> io::Result<()> {
    if ids.len() > MAX_ENTRIES || ids.contains(&0) {
        return Err(invalid());
    }
    let mut data = Vec::new();
    if !ids.is_empty() {
        data.extend_from_slice(READY_CLAIMS);
        for id in ids {
            data.extend_from_slice(&id.to_le_bytes());
        }
    }
    let (mut file, temp) = loop {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!(".browser-ready-{}-{seq}", std::process::id()));
        match native_fs::create_new_private(&path) {
            Ok(file) => break (file, path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(&data)?;
        file.sync_all()?;
        fs::rename(&temp, root.join(READY))?;
        native_fs::sync_directory_handle(directory)?;
        if ready_ids(root)?.as_ref() != Some(ids) {
            return Err(invalid());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) fn protected(root: &Path, id: DownloadId) -> io::Result<bool> {
    Ok(marker_exists(&marker_path(root, id))?
        || entry(&legacy_path(root, id))?.is_some()
        || ready_ids(root)?.is_some_and(|ids| ids.contains(&id.0)))
}

fn reject_legacy_origin(root: &Path, id: DownloadId) -> io::Result<()> {
    radiance_platform::browser_storage::reject_legacy(&legacy_path(root, id))
}

fn validate_source(source: &Source) -> io::Result<()> {
    if source.single_claim {
        return if source.current.is_none() && source.original.is_none() && source.origin.is_none() {
            Ok(())
        } else {
            Err(invalid())
        };
    }
    if source.current.as_ref().is_some_and(|url| !valid_url(url))
        || source.original.as_ref().is_some_and(|url| !valid_url(url))
        || source
            .origin
            .as_ref()
            .is_some_and(|origin| origin.is_empty() || origin.len() > MAX_SOURCE)
        || (source.current.is_some() && source.original.is_none())
        || (source.current.is_none() && source.original.is_none() && source.origin.is_none())
    {
        return Err(invalid());
    }
    Ok(())
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> io::Result<&'a [u8]> {
    let (head, tail) = input.split_at_checked(size).ok_or_else(invalid)?;
    *input = tail;
    Ok(head)
}

fn read_u32(input: &mut &[u8]) -> io::Result<usize> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into().map_err(|_| invalid())?) as usize)
}

fn read_field(input: &mut &[u8]) -> io::Result<Option<String>> {
    let len = read_u32(input)?;
    if len == 0 {
        return Ok(None);
    }
    if len > MAX_SOURCE {
        return Err(invalid());
    }
    let text = std::str::from_utf8(take(input, len)?).map_err(|_| invalid())?;
    Ok(Some(text.to_owned()))
}

fn decode(mut data: &[u8]) -> io::Result<Sources> {
    if data.len() > MAX_RECORD {
        return Err(invalid());
    }
    let with_claims = match take(&mut data, MAGIC.len())? {
        magic if magic == MAGIC => false,
        magic if magic == MAGIC_CLAIMS => true,
        _ => return Err(invalid()),
    };
    let count = read_u32(&mut data)?;
    if count > MAX_ENTRIES {
        return Err(invalid());
    }
    let mut sources = Sources::default();
    for _ in 0..count {
        let id = u64::from_le_bytes(take(&mut data, 8)?.try_into().map_err(|_| invalid())?);
        let single_claim = if with_claims {
            match take(&mut data, 1)?[0] {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            }
        } else {
            false
        };
        let source = Source {
            single_claim,
            current: read_field(&mut data)?,
            original: read_field(&mut data)?,
            origin: read_field(&mut data)?,
        };
        validate_source(&source)?;
        if id == 0 || sources.records.insert(id, source).is_some() {
            return Err(invalid());
        }
    }
    if !data.is_empty() {
        return Err(invalid());
    }
    Ok(sources)
}

fn write_field(out: &mut Vec<u8>, field: &Option<String>) -> io::Result<()> {
    let bytes = field.as_deref().unwrap_or_default().as_bytes();
    if bytes.len() > MAX_SOURCE || out.len().saturating_add(4 + bytes.len()) > MAX_RECORD {
        return Err(invalid());
    }
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn encode(sources: &Sources) -> io::Result<Vec<u8>> {
    if sources.records.len() > MAX_ENTRIES {
        return Err(invalid());
    }
    let with_claims = sources.records.values().any(|source| source.single_claim);
    let mut out = if with_claims { MAGIC_CLAIMS } else { MAGIC }.to_vec();
    out.extend_from_slice(&(sources.records.len() as u32).to_le_bytes());
    for (id, source) in &sources.records {
        validate_source(source)?;
        if *id == 0 {
            return Err(invalid());
        }
        out.extend_from_slice(&id.to_le_bytes());
        if with_claims {
            out.push(u8::from(source.single_claim));
        }
        write_field(&mut out, &source.current)?;
        write_field(&mut out, &source.original)?;
        write_field(&mut out, &source.origin)?;
    }
    Ok(out)
}

fn read(root: &Path) -> io::Result<(Sources, Option<Vec<u8>>)> {
    let ready = ready_ids(root)?;
    let active = crate::profile::browser_recovery::active_root(root)?;
    let Some(mut ciphertext) =
        read_private_record(&active.join(FILE), MAX_RECORD as u64 + OVERHEAD)?
    else {
        // Once a bundle has existed, missing ciphertext is not permission to
        // create a fresh key, even when every download has been removed.
        if ready.is_some() || active != root {
            return Err(invalid());
        }
        return Ok((Sources::default(), None));
    };
    let decoded = decode(&open_record(PURPOSE, &ciphertext)?)?;
    // An interrupted claim may leave an indexed ID without a record. The
    // reverse is not valid: publication always indexes claims first.
    if decoded.records.iter().any(|(id, record)| {
        record.single_claim && ready.as_ref().is_none_or(|ids| !ids.contains(id))
    }) {
        return Err(invalid());
    }
    Ok((decoded, Some(std::mem::take(&mut *ciphertext))))
}

fn publish(
    root: &Path,
    directory: &File,
    sources: &Sources,
    previous: Option<&[u8]>,
) -> io::Result<()> {
    let active = crate::profile::browser_recovery::active_root(root)?;
    let plaintext = encode(sources)?;
    let ciphertext = seal_record(PURPOSE, previous, &plaintext)?;
    let (mut file, temporary) = loop {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = active.join(format!(".browser-sources-{}-{seq}", std::process::id()));
        match native_fs::create_new_private(&path) {
            Ok(file) => break (file, path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        native_fs::set_private_file_permissions(&file)?;
        file.write_all(&ciphertext)?;
        file.sync_all()?;
        fs::rename(&temporary, active.join(FILE))?;
        if active != root {
            native_fs::sync_directory(&active)?;
        }
        native_fs::sync_directory_handle(directory)?;
        // Read back authenticated bytes before publishing the durable ready marker.
        let result = read_private_record(&active.join(FILE), MAX_RECORD as u64 + OVERHEAD)?
            .ok_or_else(invalid)?;
        if open_record(PURPOSE, &result)?.as_slice() != plaintext {
            return Err(invalid());
        }
        ensure_ready(root, directory)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(super) fn check_bundle(root: &Path) -> io::Result<()> {
    let active = crate::profile::browser_recovery::active_root(root)?;
    if !radiance_platform::browser_storage::check_record_key_presence(
        &active.join(FILE),
        MAX_RECORD as u64 + OVERHEAD,
    )? && (active != root || ready_ids(root)?.is_some())
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(super) fn initialize_bundle(root: &Path) -> io::Result<()> {
    let clear = encode(&Sources::default())?;
    let ciphertext = seal_record(PURPOSE, None, &clear)?;
    let mut stage = native_fs::PrivateStage::begin(root, "browser-source-generation")?;
    stage.write_all(&ciphertext)?;
    stage.publish(&root.join(FILE), false)?;
    native_fs::sync_directory(root)
}

fn ordinary_source(root: &Path, id: DownloadId) -> io::Result<Source> {
    let current = read_source(&named(root, id, ".source"))?;
    let original = read_source(&named(root, id, ".original-source"))?.or_else(|| current.clone());
    Ok(Source {
        single_claim: false,
        current,
        original,
        origin: None,
    })
}

/// Called with the desktop's directory lock held, before starting a transfer.
/// No unverified browser URL is stored until the transfer is admitted.
pub(super) fn prepare(
    root: &Path,
    directory: &File,
    id: DownloadId,
    browser: bool,
) -> io::Result<bool> {
    reject_claim(root, id)?;
    if !browser && !protected(root, id)? {
        return Ok(false);
    }
    reject_legacy_origin(root, id)?;
    let marker = marker_path(root, id);
    // A previously ordinary download remains usable until its current plaintext
    // sources have been authenticated in the new bundle. A crash before marker
    // publication leaves the ordinary files authoritative. Retry must refresh
    // an unmarked bundle entry from those files, not reuse its stale snapshot.
    if browser && !marker_exists(&marker)? {
        let legacy = ordinary_source(root, id)?;
        if legacy.current.is_some() || legacy.original.is_some() {
            validate_source(&legacy)?;
            let (mut sources, previous) = read(root)?;
            if sources
                .records
                .get(&id.0)
                .is_some_and(|source| source.single_claim)
            {
                return Err(invalid());
            }
            sources.records.insert(id.0, legacy);
            publish(root, directory, &sources, previous.as_deref())?;
            durable_marker(root, &marker, directory)?;
            return Ok(true);
        }
    }
    // A fresh browser download has no authoritative ordinary files. Mark it
    // before admission so no subsequent write can expose its sensitive URL.
    durable_marker(root, &marker, directory)?;
    let (sources, previous) = read(root)?;
    if sources
        .records
        .get(&id.0)
        .is_some_and(|source| source.single_claim)
    {
        return Err(invalid());
    }
    // From marker publication on, only the active authenticated record
    // may supply a URL. A retained ordinary file belongs to a previous
    // state, including when recovery selected a new, empty generation.
    if previous.is_none() {
        publish(root, directory, &sources, None)?;
    } else {
        ensure_ready(root, directory)?;
    }
    Ok(true)
}

/// Block indexed claims even if a per-ID routing marker is missing.
/// Unindexed ordinary transfers need not open the browser's wallet.
pub(super) fn reject_claim(root: &Path, id: DownloadId) -> io::Result<()> {
    if ready_ids(root)?.is_some_and(|ids| ids.contains(&id.0)) {
        return Err(invalid());
    }
    Ok(())
}

/// Claim a fresh transfer ID before any HTTP I/O. An old marker, even
/// without a record, is ambiguous and cannot be reused. No URL is retained.
pub(super) fn claim_single(root: &Path, directory: &File, id: DownloadId) -> io::Result<()> {
    reject_legacy_origin(root, id)?;
    let marker = marker_path(root, id);
    let (mut sources, mut previous) = read(root)?;
    let mut claims = ready_ids(root)?.unwrap_or_default();
    if id.0 == 0
        || claims.contains(&id.0)
        || marker_exists(&marker)?
        || entry(&named(root, id, ".source"))?.is_some()
        || entry(&named(root, id, ".original-source"))?.is_some()
        || sources.records.contains_key(&id.0)
    {
        return Err(invalid());
    }
    for suffix in [
        ".history",
        ".resume",
        ".resume-protected",
        ".retained",
        ".unverified",
        ".hidden",
    ] {
        if !matches!(fs::symlink_metadata(named(root, id, suffix)), Err(error) if error.kind() == io::ErrorKind::NotFound)
        {
            return Err(invalid());
        }
    }
    // Establish the encrypted bundle before writing any ready/index marker.
    // If wallet initialization is unavailable, no ready marker is published
    // that could permanently prevent a subsequent authorized initialization.
    if previous.is_none() {
        publish(root, directory, &sources, None)?;
        previous = read(root)?.1;
    }
    claims.insert(id.0);
    write_ready(root, directory, &claims)?;
    durable_marker(root, &marker, directory)?;
    sources.records.insert(
        id.0,
        Source {
            single_claim: true,
            current: None,
            original: None,
            origin: None,
        },
    );
    publish(root, directory, &sources, previous.as_deref())
}

pub(super) fn save(
    root: &Path,
    directory: &File,
    id: DownloadId,
    url: &str,
    origin: Option<String>,
) -> io::Result<()> {
    reject_claim(root, id)?;
    reject_legacy_origin(root, id)?;
    if !marker_exists(&marker_path(root, id))? {
        return Err(invalid());
    }
    let (mut sources, previous) = read(root)?;
    let entry = sources.records.entry(id.0).or_insert_with(|| Source {
        single_claim: false,
        current: None,
        original: None,
        origin: None,
    });
    if entry.single_claim {
        return Err(invalid());
    }
    if entry.original.is_none() {
        entry.original = Some(url.to_owned());
    }
    entry.current = Some(url.to_owned());
    if entry.origin.is_none() {
        entry.origin = origin;
    }
    publish(root, directory, &sources, previous.as_deref())
}

pub(super) fn load(root: &Path, id: DownloadId, original: bool) -> io::Result<Option<String>> {
    reject_legacy_origin(root, id)?;
    let (mut sources, _) = read(root)?;
    Ok(sources.records.remove(&id.0).and_then(|source| {
        if original {
            source.original.or(source.current)
        } else {
            source.current
        }
    }))
}

/// Keep URL and origin from the same authenticated bundle snapshot.
pub(super) fn load_for_redownload(
    root: &Path,
    id: DownloadId,
) -> io::Result<Option<(String, Option<String>)>> {
    reject_legacy_origin(root, id)?;
    Ok(read(root)?
        .0
        .records
        .remove(&id.0)
        .and_then(|source| Some((source.current?, source.origin))))
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(super) fn load_origin(root: &Path, id: DownloadId) -> io::Result<Option<String>> {
    reject_legacy_origin(root, id)?;
    Ok(read(root)?
        .0
        .records
        .remove(&id.0)
        .and_then(|source| source.origin))
}

/// Authenticate the current bundle without creating a new credential or writing.
pub(super) fn check_removal(root: &Path) -> io::Result<()> {
    read(root).map(|_| ())
}

/// Delete ciphertext first, then the caller removes retained legacy files and
/// finally the provenance marker. A crash cannot make old plaintext authoritative.
pub(super) fn remove(root: &Path, directory: &File, id: DownloadId) -> io::Result<()> {
    let (mut sources, previous) = read(root)?;
    if sources.records.remove(&id.0).is_some() {
        publish(root, directory, &sources, previous.as_deref())?;
    }
    if let Some(mut claims) = ready_ids(root)?
        && claims.remove(&id.0)
    {
        write_ready(root, directory, &claims)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_codec_preserves_legacy_reusable_sources_and_rejects_claim_with_url() {
        let mut sources = Sources::default();
        sources.records.insert(
            1,
            Source {
                single_claim: false,
                current: Some("https://example.test/download".into()),
                original: Some("https://example.test/download".into()),
                origin: None,
            },
        );
        let old = encode(&sources).unwrap();
        assert!(old.starts_with(MAGIC));
        assert!(!decode(&old).unwrap().records[&1].single_claim);
        sources.records.insert(
            2,
            Source {
                single_claim: true,
                current: None,
                original: None,
                origin: None,
            },
        );
        let new = encode(&sources).unwrap();
        assert!(new.starts_with(MAGIC_CLAIMS));
        let mut restored = decode(&new).unwrap();
        assert!(!restored.records[&1].single_claim);
        assert!(restored.records[&2].single_claim);
        restored.records.get_mut(&2).unwrap().current = Some("https://example.test/one".into());
        assert!(encode(&restored).is_err());
    }

    #[test]
    fn ready_index_routes_only_claimed_ids_without_opening_a_wallet() {
        let root =
            std::env::temp_dir().join(format!("radiance-ready-index-{}", std::process::id()));
        native_fs::create_private_directories(&root).unwrap();
        let directory = native_fs::open_directory(&root).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(root);
        let root = fixture.0.as_path();
        // An unreadable bundle proves that ordinary operations do not attempt
        // to authenticate a different download's browser sources.
        let mut ciphertext = native_fs::create_new_private(&root.join(FILE)).unwrap();
        ciphertext.write_all(b"not a valid envelope").unwrap();
        ensure_ready(root, &directory).unwrap();
        assert!(!prepare(root, &directory, DownloadId(1), false).unwrap());
        assert!(reject_claim(root, DownloadId(1)).is_ok());
        let claims = BTreeSet::from([2]);
        write_ready(root, &directory, &claims).unwrap();
        assert!(protected(root, DownloadId(2)).unwrap());
        assert!(reject_claim(root, DownloadId(2)).is_err());
        assert!(prepare(root, &directory, DownloadId(2), false).is_err());
        assert!(!prepare(root, &directory, DownloadId(1), false).unwrap());
        assert!(reject_claim(root, DownloadId(1)).is_ok());
        // Unknown schema, duplicate IDs and oversized records fail closed.
        for invalid_record in [
            b"unsupported".to_vec(),
            [
                READY_CLAIMS.as_slice(),
                &2u64.to_le_bytes(),
                &2u64.to_le_bytes(),
            ]
            .concat(),
            vec![0; MAX_READY as usize + 1],
        ] {
            fs::write(root.join(READY), invalid_record).unwrap();
            assert!(ready_ids(root).is_err());
            assert!(reject_claim(root, DownloadId(1)).is_err());
        }
    }
}
