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
    collections::BTreeMap,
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
const MAX_RECORD: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;

#[derive(Default)]
struct Sources {
    records: BTreeMap<u64, Source>,
}

struct Source {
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

pub(super) fn protected(root: &Path, id: DownloadId) -> io::Result<bool> {
    Ok(marker_exists(&marker_path(root, id))? || entry(&legacy_path(root, id))?.is_some())
}

fn reject_legacy_origin(root: &Path, id: DownloadId) -> io::Result<()> {
    radiance_platform::browser_storage::reject_legacy(&legacy_path(root, id))
}

fn validate_source(source: &Source) -> io::Result<()> {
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
    if data.len() > MAX_RECORD || take(&mut data, MAGIC.len())? != MAGIC {
        return Err(invalid());
    }
    let count = read_u32(&mut data)?;
    if count > MAX_ENTRIES {
        return Err(invalid());
    }
    let mut sources = Sources::default();
    for _ in 0..count {
        let id = u64::from_le_bytes(take(&mut data, 8)?.try_into().map_err(|_| invalid())?);
        let source = Source {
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
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(sources.records.len() as u32).to_le_bytes());
    for (id, source) in &sources.records {
        validate_source(source)?;
        if *id == 0 {
            return Err(invalid());
        }
        out.extend_from_slice(&id.to_le_bytes());
        write_field(&mut out, &source.current)?;
        write_field(&mut out, &source.original)?;
        write_field(&mut out, &source.origin)?;
    }
    Ok(out)
}

fn read(root: &Path) -> io::Result<(Sources, Option<Vec<u8>>)> {
    let ready = marker_exists(&root.join(READY))?;
    let Some(ciphertext) = read_private_record(&root.join(FILE), MAX_RECORD as u64 + OVERHEAD)?
    else {
        // Once a bundle has existed, missing ciphertext is not permission to
        // create a fresh key, even when every download has been removed.
        if ready {
            return Err(invalid());
        }
        return Ok((Sources::default(), None));
    };
    let decoded = decode(&open_record(PURPOSE, &ciphertext)?)?;
    Ok((decoded, Some(ciphertext.to_vec())))
}

fn publish(
    root: &Path,
    directory: &File,
    sources: &Sources,
    previous: Option<&[u8]>,
) -> io::Result<()> {
    let plaintext = encode(sources)?;
    let ciphertext = seal_record(PURPOSE, previous, &plaintext)?;
    let (mut file, temporary) = loop {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!(".browser-sources-{}-{seq}", std::process::id()));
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
        fs::rename(&temporary, root.join(FILE))?;
        native_fs::sync_directory_handle(directory)?;
        // Read back authenticated bytes before publishing the durable ready marker.
        let result = read_private_record(&root.join(FILE), MAX_RECORD as u64 + OVERHEAD)?
            .ok_or_else(invalid)?;
        if open_record(PURPOSE, &result)?.as_slice() != plaintext {
            return Err(invalid());
        }
        durable_marker(root, &root.join(READY), directory)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn ordinary_source(root: &Path, id: DownloadId) -> io::Result<Source> {
    let current = read_source(&named(root, id, ".source"))?;
    let original = read_source(&named(root, id, ".original-source"))?.or_else(|| current.clone());
    Ok(Source {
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
            sources.records.insert(id.0, legacy);
            publish(root, directory, &sources, previous.as_deref())?;
            durable_marker(root, &marker, directory)?;
            return Ok(true);
        }
    }
    // A fresh browser download has no authoritative ordinary files. Mark it
    // before admission so no subsequent write can expose its sensitive URL.
    durable_marker(root, &marker, directory)?;
    let (mut sources, previous) = read(root)?;
    let mut changed = previous.is_none();
    if browser && !sources.records.contains_key(&id.0) {
        let legacy = ordinary_source(root, id)?;
        if legacy.current.is_some() || legacy.original.is_some() {
            validate_source(&legacy)?;
            sources.records.insert(id.0, legacy);
            changed = true;
        }
    }
    if changed {
        publish(root, directory, &sources, previous.as_deref())?;
    } else {
        durable_marker(root, &root.join(READY), directory)?;
    }
    Ok(true)
}

pub(super) fn save(
    root: &Path,
    directory: &File,
    id: DownloadId,
    url: &str,
    origin: Option<String>,
) -> io::Result<()> {
    reject_legacy_origin(root, id)?;
    if !marker_exists(&marker_path(root, id))? {
        return Err(invalid());
    }
    let (mut sources, previous) = read(root)?;
    let entry = sources.records.entry(id.0).or_insert_with(|| Source {
        current: None,
        original: None,
        origin: None,
    });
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
    Ok(())
}
