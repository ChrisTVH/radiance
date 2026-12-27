use crate::{profile::formats::Category, runtime::Diagnostic};
use radiance_platform::fs as native_fs;
use std::{
    borrow::Cow,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use radiance_core::download::{Download, DownloadId, Failure, PauseReason, State};
use radiance_desktop::resume::Profile;

const MAX_RECORD: u64 = 128 * 1024;
// Leave space for the destination, retained path, and history metadata.
pub(crate) const MAX_DESCRIPTION_BYTES: usize = 64 * 1024;
const STAGING: &str = ".history-stage-v1";
const RETIRE_LIMIT: usize = 16;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Details {
    pub category_override: Option<Category>,
    pub diagnostic: Option<Diagnostic>,
    pub single_attempt: bool,
}

pub struct Record {
    pub name: String,
    pub description: String,
    pub received: u64,
    pub total: Option<u64>,
    pub last_attempt: Option<SystemTime>,
    pub state: State,
    pub destination: Option<PathBuf>,
    pub retained: Option<PathBuf>,
    pub details: Details,
}

fn removal_marker(profile: &Profile, id: DownloadId) -> std::path::PathBuf {
    profile.directory().join(format!("{}.hidden", id.0))
}

pub fn is_hidden(profile: &Profile, id: DownloadId) -> bool {
    !matches!(profile.hidden_marker(id.0), Ok(false))
}

/// Hide the row without deleting a destination or a checkpoint.
pub fn hide(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let lock = profile.history_lock()?;
    lock.lock()?;
    let marker = removal_marker(profile, id);
    match native_fs::create_new_private(&marker) {
        Ok(file) => {
            file.sync_all()?;
            native_fs::sync_directory(profile.directory())
        }
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists && profile.hidden_marker(id.0)? =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn purge(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let lock = profile.history_lock()?;
    lock.lock()?;
    if !profile.hidden_marker(id.0)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "history is still visible",
        ));
    }
    if remove_private_leaf(profile, &filename(profile, id))? {
        native_fs::sync_directory(profile.directory())?;
    }
    Ok(())
}

/// The caller holds the history lock. Only a canonical, private regular
/// leaf without alternate names is eligible; unknown objects remain intact.
fn remove_private_leaf(profile: &Profile, path: &Path) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let directory = fs::symlink_metadata(profile.directory())?;
    if !metadata.is_file()
        || !native_fs::is_private(&metadata)
        || native_fs::link_count(&metadata) != 1
        || native_fs::owner_id(&metadata) != native_fs::owner_id(&directory)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected history leaf",
        ));
    }
    fs::remove_file(path)?;
    Ok(true)
}

fn require_visible(profile: &Profile, id: DownloadId) -> io::Result<()> {
    if profile.hidden_marker(id.0)? {
        return Err(io::Error::new(io::ErrorKind::NotFound, "history is hidden"));
    }
    Ok(())
}

pub fn read_all(profile: &Profile) -> Vec<(DownloadId, Record)> {
    let Ok(entries) = fs::read_dir(profile.directory()) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "history" || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let id = DownloadId(path.file_stem()?.to_str()?.parse::<u64>().ok()?);
            if path != filename(profile, id) || !matches!(profile.hidden_marker(id.0), Ok(false)) {
                return None;
            }
            let raw = super::read_regular(&path, MAX_RECORD).ok()?;
            Some((id, decode(&raw)?))
        })
        .collect()
}

/// Retry interrupted retirements off the UI thread. A legacy writer can
/// recreate a history leaf, so its durable tombstone is always retained.
/// Each lock is held for at most one small batch; advance the same directory
/// iterator even when a batch contains unexpected or busy entries.
pub(crate) fn compact(profile: &Profile) {
    let mut retired = Vec::with_capacity(RETIRE_LIMIT);
    let mut staging = Vec::with_capacity(RETIRE_LIMIT);
    compact_history_batch(profile, &[], true);
    let Ok(entries) = fs::read_dir(profile.directory()) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if Profile::is_coordinated_staging(&path) {
            staging.push(path);
            if staging.len() == RETIRE_LIMIT {
                let _ = profile.compact_coordinated_staging(&staging);
                staging.clear();
            }
        } else if path
            .extension()
            .is_some_and(|extension| extension == "history")
            && let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.parse::<u64>().ok())
                .map(DownloadId)
            && path == filename(profile, id)
            && matches!(profile.hidden_marker(id.0), Ok(true))
        {
            retired.push(id);
            if retired.len() == RETIRE_LIMIT {
                compact_history_batch(profile, &retired, false);
                retired.clear();
            }
        }
    }
    if !retired.is_empty() {
        compact_history_batch(profile, &retired, false);
    }
    if !staging.is_empty() {
        let _ = profile.compact_coordinated_staging(&staging);
    }
}

fn compact_history_batch(profile: &Profile, ids: &[DownloadId], include_stage: bool) {
    if let Ok(lock) = profile.history_lock()
        && lock.try_lock().is_ok()
    {
        let mut changed = include_stage
            && remove_private_leaf(profile, &profile.directory().join(STAGING)).unwrap_or(false);
        for &id in ids {
            if matches!(profile.hidden_marker(id.0), Ok(true)) {
                changed |= remove_private_leaf(profile, &filename(profile, id)).unwrap_or(false);
            }
        }
        if changed {
            let _ = native_fs::sync_directory(profile.directory());
        }
    }
}

pub fn save(
    profile: &Profile,
    transfer: &Download,
    name: &str,
    description: &str,
    retained: Option<&Path>,
    destination: Option<&Path>,
    details: Details,
) -> io::Result<()> {
    let data = encode_for_save(transfer, name, description, retained, destination, details);
    write_encoded(profile, transfer.id(), &data)
}

// Capture the owned record on the UI thread without any filesystem I/O.
pub fn encode_for_save(
    transfer: &Download,
    name: &str,
    description: &str,
    retained: Option<&Path>,
    destination: Option<&Path>,
    details: Details,
) -> String {
    let progress = transfer.progress();
    let time = transfer
        .last_attempt()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let state = match transfer.state() {
        State::Completed => "done",
        State::Paused(PauseReason::User) => "paused",
        State::Paused(PauseReason::Shutdown) => "stopped",
        State::Paused(PauseReason::Cancelled) => "cancelled",
        State::Failed(reason) => encode_failure(reason),
        _ => "pending",
    };
    // Store a length prefix so newlines and arbitrary user text round-trip.
    // Keep v4 for UTF-8 paths. Version 5 records byte-exact paths when
    // canonicalization or recovery yields a name not representable as UTF-8.
    // Version 6 retains those byte-exact paths and identifies one-shot rows.
    let encoded_paths = details.single_attempt
        || [retained, destination]
            .into_iter()
            .flatten()
            .any(|path| path.to_str().is_none());
    let version = if details.single_attempt {
        6
    } else if encoded_paths {
        5
    } else {
        4
    };
    let retained = encode_path(retained, encoded_paths);
    let destination = encode_path(destination, encoded_paths);
    let category = details
        .category_override
        .map_or_else(|| "-".to_owned(), |category| category.index().to_string());
    let diagnostic = details
        .diagnostic
        .map_or_else(|| "-".to_owned(), encode_diagnostic);
    format!(
        "{version}\n{state}\n{}\n{}\n{}\n{}\n{}\n{}\n{category}\n{diagnostic}\n{name}{retained}{destination}{description}",
        progress.received(),
        progress
            .total()
            .map_or_else(|| "-".into(), |number| number.to_string()),
        time.map_or_else(|| "-".into(), |time| time.as_secs().to_string()),
        name.len(),
        retained.len(),
        destination.len(),
    )
}

pub fn write_encoded(profile: &Profile, id: DownloadId, data: &str) -> io::Result<()> {
    if data.len() as u64 > MAX_RECORD {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "history record exceeds size limit",
        ));
    }
    let lock = profile.history_lock()?;
    lock.lock()?;
    require_visible(profile, id)?;
    // This reserved staging name is never used by old versions. Every
    // current writer holds the same stable lock; one interrupted write can
    // leave at most one staged record.
    let temp_path = profile.directory().join(STAGING);
    remove_private_leaf(profile, &temp_path)?;
    let mut temp = native_fs::create_new_private(&temp_path)?;
    let metadata = temp.metadata()?;
    let result = (|| {
        temp.write_all(data.as_bytes())?;
        temp.sync_all()?;
        require_visible(profile, id)?;
        if !native_fs::same_file(&metadata, &fs::symlink_metadata(&temp_path)?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "history staging changed",
            ));
        }
        fs::rename(&temp_path, filename(profile, id))?;
        native_fs::sync_directory(profile.directory())
    })();
    if result.is_err()
        && fs::symlink_metadata(&temp_path)
            .is_ok_and(|current| native_fs::same_file(&metadata, &current))
    {
        let _ = remove_private_leaf(profile, &temp_path);
    }
    result
}

/// A newly claimed one-shot ID may never overwrite another row. A
/// partial initial write is unreadable and cannot authorize another attempt.
pub(super) fn write_claimed(profile: &Profile, id: DownloadId, data: &str) -> io::Result<()> {
    if data.len() as u64 > MAX_RECORD || !decode(data).is_some_and(|row| row.details.single_attempt)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid one-shot history",
        ));
    }
    let lock = profile.history_lock()?;
    lock.lock()?;
    require_visible(profile, id)?;
    let mut file = native_fs::create_new_private(&filename(profile, id))?;
    file.write_all(data.as_bytes())?;
    file.sync_all()?;
    native_fs::sync_directory(profile.directory())
}

fn filename(profile: &Profile, id: DownloadId) -> std::path::PathBuf {
    profile.directory().join(format!("{}.history", id.0))
}

fn decode(raw: &str) -> Option<Record> {
    let version = match raw.split_once('\n')?.0 {
        "1" => 1,
        "2" => 2,
        "3" => 3,
        "4" => 4,
        "5" => 5,
        "6" => 6,
        _ => return None,
    };
    let mut parts = raw.splitn(if version >= 4 { 11 } else { version + 6 }, '\n');
    parts.next()?;
    let state = match parts.next()? {
        "done" => State::Completed,
        "paused" if version >= 3 => State::Paused(PauseReason::User),
        "stopped" if version >= 3 => State::Paused(PauseReason::Shutdown),
        "cancelled" if version >= 3 => State::Paused(PauseReason::Cancelled),
        "pending" => State::Pending,
        value => State::Failed(decode_failure(value)?),
    };
    let received = parts.next()?.parse::<u64>().ok()?;
    let total = optional_number::<u64>(parts.next()?)?;
    if total.is_some_and(|total| received > total)
        || (state == State::Completed && total != Some(received))
    {
        return None;
    }
    let last_attempt = optional_number::<u64>(parts.next()?)?
        .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)));
    let length = parts.next()?.parse::<usize>().ok()?;
    let partial_len = if version >= 2 {
        parts.next()?.parse::<usize>().ok()?
    } else {
        0
    };
    let path_len = if version >= 3 {
        parts.next()?.parse::<usize>().ok()?
    } else {
        0
    };
    let details = if version >= 4 {
        let category_override = match optional_number::<usize>(parts.next()?)? {
            Some(index) => Some(*Category::ALL.get(index)?),
            None => None,
        };
        let diagnostic = match parts.next()? {
            "-" => None,
            value => Some(decode_diagnostic(value)?),
        };
        Details {
            category_override,
            diagnostic,
            single_attempt: version == 6,
        }
    } else {
        Details::default()
    };
    let (name, rest) = parts.next()?.split_at_checked(length)?;
    let (retained, rest) = rest.split_at_checked(partial_len)?;
    let (destination, description) = rest.split_at_checked(path_len)?;
    let destination = decode_path(destination, version >= 5)?;
    let retained = decode_path(retained, version >= 5)?;
    Some(Record {
        name: name.into(),
        description: description.into(),
        received,
        total,
        last_attempt,
        state,
        destination,
        retained,
        details,
    })
}

fn encode_path(path: Option<&Path>, encoded: bool) -> Cow<'_, str> {
    let Some(path) = path else {
        return Cow::Borrowed("");
    };
    if !encoded {
        return Cow::Borrowed(path.to_str().unwrap_or_default());
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = native_fs::unix_path_bytes(path);
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Cow::Owned(result)
}

fn decode_path(value: &str, encoded: bool) -> Option<Option<PathBuf>> {
    if value.is_empty() {
        return Some(None);
    }
    if !encoded {
        return Some(Some(PathBuf::from(value)));
    }
    let (pairs, remainder) = value.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let decode_digit = |byte| char::from(byte).to_digit(16).map(|digit| digit as u8);
    let bytes = pairs
        .iter()
        .map(|pair| Some((decode_digit(pair[0])? << 4) | decode_digit(pair[1])?))
        .collect::<Option<Vec<_>>>()?;
    let path = native_fs::path_from_unix_bytes(bytes);
    (path.is_absolute() && !native_fs::unix_path_bytes(&path).contains(&0)).then_some(Some(path))
}

fn optional_number<N: FromStr>(text: &str) -> Option<Option<N>> {
    if text == "-" {
        Some(None)
    } else {
        text.parse().ok().map(Some)
    }
}

fn encode_diagnostic(diagnostic: Diagnostic) -> String {
    match diagnostic {
        Diagnostic::HttpStatus(code) => format!("http:{code}"),
        Diagnostic::Timeout => "timeout".into(),
        Diagnostic::ConnectionInterrupted => "interrupted".into(),
        Diagnostic::RequestFailed => "request-failed".into(),
        Diagnostic::ProxyConfiguration => "proxy-configuration".into(),
        Diagnostic::MissingProxyCredentials => "missing-proxy-credentials".into(),
        Diagnostic::SourceChanged => "source-changed".into(),
        Diagnostic::InvalidResponse => "invalid-response".into(),
        // Detailed startup errors are session-only; keep older readers compatible.
        Diagnostic::Storage | Diagnostic::LocalState | Diagnostic::BrowserStorage(_) => {
            "storage".into()
        }
        Diagnostic::QuotaWarning => "-".into(),
        Diagnostic::QuotaReached => "quota-reached".into(),
    }
}

fn decode_diagnostic(raw: &str) -> Option<Diagnostic> {
    Some(match raw {
        "timeout" => Diagnostic::Timeout,
        "interrupted" => Diagnostic::ConnectionInterrupted,
        "request-failed" => Diagnostic::RequestFailed,
        "proxy-configuration" => Diagnostic::ProxyConfiguration,
        "missing-proxy-credentials" => Diagnostic::MissingProxyCredentials,
        "source-changed" => Diagnostic::SourceChanged,
        "invalid-response" => Diagnostic::InvalidResponse,
        "storage" => Diagnostic::Storage,
        "quota-reached" => Diagnostic::QuotaReached,
        http => Diagnostic::HttpStatus(
            http.strip_prefix("http:")?
                .parse::<u16>()
                .ok()
                .filter(|code| (100..=599).contains(code))?,
        ),
    })
}

fn encode_failure(reason: Failure) -> &'static str {
    match reason {
        Failure::TransientNetwork => "network",
        Failure::SourceUnavailable => "unavailable",
        Failure::SourceChanged => "changed",
        Failure::InvalidResponse => "response",
        Failure::DestinationExists => "occupied",
        Failure::Storage => "storage",
    }
}

fn decode_failure(text: &str) -> Option<Failure> {
    Some(match text {
        "network" => Failure::TransientNetwork,
        "unavailable" => Failure::SourceUnavailable,
        "changed" => Failure::SourceChanged,
        "response" => Failure::InvalidResponse,
        "occupied" => Failure::DestinationExists,
        "storage" => Failure::Storage,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_a_completed_row_leaves_the_download_untouched() {
        let root = std::env::temp_dir().join(format!("radiance-history-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let file = root.join("untouched.bin");
        fs::write(&file, b"keep").unwrap();
        let id = DownloadId(8);
        let transfer = Download::restore(id, 4, 4, Some(UNIX_EPOCH), true).unwrap();
        save(
            &profile,
            &transfer,
            "untouched.bin",
            "note",
            None,
            Some(&file),
            Details {
                category_override: Some(Category::Archive),
                diagnostic: Some(Diagnostic::HttpStatus(503)),
                single_attempt: false,
            },
        )
        .unwrap();
        let records = read_all(&profile);
        assert_eq!(records[0].1.description, "note");
        assert_eq!(
            records[0].1.details,
            Details {
                category_override: Some(Category::Archive),
                diagnostic: Some(Diagnostic::HttpStatus(503)),
                single_attempt: false,
            }
        );
        assert_eq!(records[0].1.destination.as_deref(), Some(file.as_path()));
        hide(&profile, id).unwrap();
        assert!(is_hidden(&profile, id));
        assert_eq!(fs::read(file).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retired_history_stays_hidden_from_late_writers_and_only_history_is_compacted() {
        let root = std::env::temp_dir().join(format!(
            "radiance-history-retirement-{}",
            std::process::id()
        ));
        let profile = Profile::open(&root).unwrap();
        let id = DownloadId(9);
        let transfer = Download::restore(id, 4, 4, Some(UNIX_EPOCH), true).unwrap();
        let raw = encode_for_save(&transfer, "keep", "", None, None, Details::default());
        write_encoded(&profile, id, &raw).unwrap();
        hide(&profile, id).unwrap();
        assert!(write_encoded(&profile, id, &raw).is_err());
        // An old binary might still publish after retirement; its tombstone
        // must survive, and no unrelated checkpoint is eligible for cleanup.
        let journal = profile.journal(id.0);
        fs::write(&journal, b"preserve").unwrap();
        let old_temp = root.join(".history-123-4");
        fs::write(&old_temp, b"uncoordinated").unwrap();
        native_fs::create_new_private(&root.join(STAGING)).unwrap();
        assert!(read_all(&profile).is_empty());
        assert!(filename(&profile, id).exists());
        assert!(root.join(STAGING).exists());
        compact(&profile);
        assert!(!filename(&profile, id).exists());
        assert!(!root.join(STAGING).exists());
        assert!(removal_marker(&profile, id).exists());
        assert_eq!(fs::read(&journal).unwrap(), b"preserve");
        assert_eq!(fs::read(old_temp).unwrap(), b"uncoordinated");

        let invalid_id = DownloadId(10);
        let transfer = Download::restore(invalid_id, 4, 4, Some(UNIX_EPOCH), true).unwrap();
        let raw = encode_for_save(&transfer, "keep", "", None, None, Details::default());
        write_encoded(&profile, invalid_id, &raw).unwrap();
        std::os::unix::fs::symlink(&journal, removal_marker(&profile, invalid_id)).unwrap();
        assert!(write_encoded(&profile, invalid_id, &raw).is_err());
        assert!(read_all(&profile).is_empty());
        compact(&profile);
        assert!(filename(&profile, invalid_id).is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compaction_progresses_past_multiple_batches_of_unexpected_entries() {
        let root =
            std::env::temp_dir().join(format!("radiance-history-batches-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let foreign = root.join("foreign");
        fs::write(&foreign, b"preserve").unwrap();
        for index in 1..=(RETIRE_LIMIT as u64 * 3) {
            let id = DownloadId(index);
            hide(&profile, id).unwrap();
            // Even a valid retirement marker does not authorize unlinking an
            // anomalous history leaf or following an unexpected source link.
            std::os::unix::fs::symlink(&foreign, filename(&profile, id)).unwrap();
            std::os::unix::fs::symlink(&foreign, root.join(format!(".source-123-{index}")))
                .unwrap();
        }
        let id = DownloadId(100);
        let transfer = Download::restore(id, 4, 4, Some(UNIX_EPOCH), true).unwrap();
        let raw = encode_for_save(&transfer, "keep", "", None, None, Details::default());
        write_encoded(&profile, id, &raw).unwrap();
        hide(&profile, id).unwrap();
        let stage = root.join(".source-123-100");
        native_fs::create_new_private(&stage).unwrap();
        compact(&profile);
        assert!(!filename(&profile, id).exists());
        assert!(!stage.exists());
        assert!(
            fs::symlink_metadata(filename(&profile, DownloadId(1)))
                .unwrap()
                .is_symlink()
        );
        assert!(
            fs::symlink_metadata(root.join(".source-123-1"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(fs::read(&foreign).unwrap(), b"preserve");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn previous_history_has_no_destination_and_paused_history_keeps_its_reason() {
        let old = decode("2\npending\n0\n-\n-\n1\n0\nxnote").unwrap();
        assert_eq!(old.name, "x");
        assert_eq!(old.description, "note");
        assert!(old.destination.is_none());
        let path = "/tmp/download.dat";
        let raw = format!("3\npaused\n1\n2\n10\n1\n0\n{}\nx{path}note", path.len());
        let record = decode(&raw).unwrap();
        assert_eq!(record.state, State::Paused(PauseReason::User));
        assert_eq!(record.destination, Some(PathBuf::from(path)));
        assert_eq!(record.description, "note");
    }

    #[test]
    fn history_keeps_non_utf8_paths_and_text_in_separate_fields() {
        let destination = native_fs::path_from_unix_bytes(b"/tmp/archivo-\xff.zip".to_vec());
        let retained = PathBuf::from("/tmp/retained.part");
        let transfer = Download::restore(DownloadId(2), 3, 8, Some(UNIX_EPOCH), false).unwrap();
        let raw = encode_for_save(
            &transfer,
            "archivo.zip",
            "Línea 1\nLínea 2",
            Some(&retained),
            Some(&destination),
            Details::default(),
        );
        assert!(raw.starts_with("5\n"));
        let record = decode(&raw).unwrap();
        assert_eq!(record.destination, Some(destination));
        assert_eq!(record.retained, Some(retained));
        assert_eq!(record.description, "Línea 1\nLínea 2");
        assert_eq!(decode_path("2f7", true), None);
        assert_eq!(decode_path("2fzz", true), None);
    }

    #[test]
    fn names_and_multiline_descriptions_round_trip_without_reparsing_payload() {
        let raw = "1\ndone\n20\n20\n1700000000\n8\ncafé.txtdesc\nsegunda línea";
        let name_size = "café.txt".len();
        let raw = raw.replacen("\n8\n", &format!("\n{name_size}\n"), 1);
        let record = decode(&raw).unwrap();
        assert_eq!(record.name, "café.txt");
        assert_eq!(record.description, "desc\nsegunda línea");
        assert_eq!(record.state, State::Completed);
        assert_eq!(record.total, Some(20));
        assert!(decode("1\ndone\n10\n20\n-\n0\n").is_none());
    }
}
