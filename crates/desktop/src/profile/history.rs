use crate::{profile::formats::Category, runtime::Diagnostic};
use radiance_platform::fs as native_fs;
use std::{
    borrow::Cow,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use radiance_core::download::{Download, DownloadId, Failure, PauseReason, State};
use radiance_desktop::resume::Profile;

const MAX_RECORD: u64 = 128 * 1024;
// Leave space for the destination, retained path, and history metadata.
pub(crate) const MAX_DESCRIPTION_BYTES: usize = 64 * 1024;
static SERIAL: AtomicU64 = AtomicU64::new(0);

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
    fs::symlink_metadata(removal_marker(profile, id)).is_ok_and(|info| info.is_file())
}

/// Hide the row without deleting a destination or a checkpoint.
pub fn hide(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let marker = removal_marker(profile, id);
    match native_fs::create_new_private(&marker) {
        Ok(file) => {
            file.sync_all()?;
            native_fs::sync_directory(profile.directory())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && is_hidden(profile, id) => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn purge(profile: &Profile, id: DownloadId) -> io::Result<()> {
    match fs::remove_file(filename(profile, id)) {
        Ok(()) => native_fs::sync_directory(profile.directory()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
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
            let id = path.file_stem()?.to_str()?.parse::<u64>().ok()?;
            if path != filename(profile, DownloadId(id)) {
                return None;
            }
            let raw = super::read_regular(&path, MAX_RECORD).ok()?;
            Some((DownloadId(id), decode(&raw)?))
        })
        .collect()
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
    let (mut temp, temp_path) = loop {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let temp_path = profile
            .directory()
            .join(format!(".history-{}-{seq}", std::process::id()));
        match native_fs::create_new_private(&temp_path) {
            Ok(file) => break (file, temp_path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        temp.write_all(data.as_bytes())?;
        temp.sync_all()?;
        fs::rename(&temp_path, filename(profile, id))?;
        native_fs::sync_directory(profile.directory())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp_path);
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
        Diagnostic::Storage => "storage".into(),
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
