//! Bounded file chooser selections in a live, persistent profile's vault.
//! No network completion, source URL, file content or absolute path is stored.
use radiance_platform::{browser_storage, fs as native_fs};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

#[cfg(any(test, all(feature = "webkit", target_os = "linux")))]
use std::time::{SystemTime, UNIX_EPOCH};

const HISTORY: &str = "radiance-upload-selections-v1.json";
const FAMILY: &str = "upload-selections";
const MAX_RECORD: u64 = 192 * 1024;
const MAX_ROWS: usize = 256;
const MAX_NAME: usize = 255;

/// The picker accepted a local file; this does not imply that a site uploaded it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadSelection {
    pub name: String,
    pub selected_at: u64,
}
impl std::fmt::Debug for UploadSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UploadSelection([redacted])")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    rows: Vec<UploadSelection>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid browser upload selection history",
    )
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME
        && !matches!(value, "." | "..")
        && !value.contains(['/', '\\'])
        && !value.chars().any(|ch| {
            ch.is_control()
                || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn checked_data(data: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(data)?;
    if !metadata.is_dir() || !data.is_absolute() || !native_fs::is_private(&metadata) {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn read(data: &Path) -> io::Result<Vec<UploadSelection>> {
    checked_data(data)?;
    let Some(bytes) = browser_storage::read_private_record(&data.join(HISTORY), MAX_RECORD)? else {
        return Ok(Vec::new());
    };
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if record.version != 1
        || record.rows.len() > MAX_ROWS
        || record.rows.iter().any(|row| !valid_name(&row.name))
    {
        return Err(invalid());
    }
    Ok(record.rows)
}

fn write(data: &Path, rows: Vec<UploadSelection>) -> io::Result<()> {
    let bytes = serde_json::to_vec(&Record { version: 1, rows }).map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err(invalid());
    }
    let mut stage = native_fs::PrivateStage::begin(data, FAMILY)?;
    stage.write_all(&bytes)?;
    stage.publish(&data.join(HISTORY), true)?;
    native_fs::sync_directory(data)
}

pub(super) fn clear(data: &Path) -> io::Result<()> {
    // Do not replace malformed, unsafe or unreadable data, even on clear.
    if read(data)?.is_empty() {
        return Ok(());
    }
    write(data, Vec::new())
}

#[cfg(any(test, all(feature = "webkit", target_os = "linux")))]
fn selections(confirmed_paths: &[String], at: SystemTime) -> io::Result<Vec<UploadSelection>> {
    let selected_at = at
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_secs();
    Ok(confirmed_paths
        .iter()
        .filter_map(|path| {
            let path = Path::new(path);
            if !path.is_absolute() {
                return None;
            }
            path.file_name()?.to_str()
        })
        .filter(|name| valid_name(name))
        .map(|name| UploadSelection {
            name: name.to_owned(),
            selected_at,
        })
        .collect())
}

#[cfg(any(test, all(feature = "webkit", target_os = "linux")))]
fn append_rows(data: &Path, selections: Vec<UploadSelection>) -> io::Result<()> {
    if selections.is_empty() {
        return Ok(());
    }
    let mut rows = read(data)?;
    rows.extend(selections);
    if rows.len() > MAX_ROWS {
        rows.drain(..rows.len() - MAX_ROWS);
    }
    write(data, rows)
}

/// A confirmed selection awaiting persistence. Keep the mount and the host
/// drain guard alive even if its tab closes before the I/O completes.
#[cfg(all(feature = "webkit", target_os = "linux"))]
pub struct UploadHistoryJob {
    lease: std::sync::Arc<browser_storage::ProfileLease>,
    rows: Vec<UploadSelection>,
    _activity: browser_storage::VaultActivity,
}

#[cfg(all(feature = "webkit", target_os = "linux"))]
impl UploadHistoryJob {
    pub fn prepare(browser: &crate::Browser, paths: &[String]) -> io::Result<Option<Self>> {
        let Some(lease) = browser.persistent_data_lease() else {
            return Ok(None);
        };
        let rows = selections(paths, SystemTime::now())?;
        Ok((!rows.is_empty()).then(|| Self {
            lease,
            rows,
            _activity: browser_storage::begin_vault_operation(),
        }))
    }

    /// Run in acceptance order on a background worker, never the GTK thread.
    pub fn persist(self) -> io::Result<()> {
        append_rows(&self.lease.data, self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        time::Duration,
    };

    fn append(data: &Path, paths: &[String], at: SystemTime) -> io::Result<()> {
        append_rows(data, selections(paths, at)?)
    }

    fn synthetic() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[test]
    fn upload_selections_are_bounded_separate_and_path_free() {
        let a = synthetic();
        let b = synthetic();
        let at = UNIX_EPOCH + Duration::from_secs(123);
        append(a.path(), &["/private/secret-folder/report.pdf".into()], at).unwrap();
        assert_eq!(
            read(a.path()).unwrap(),
            vec![UploadSelection {
                name: "report.pdf".into(),
                selected_at: 123
            }]
        );
        assert!(read(b.path()).unwrap().is_empty());
        let bytes = fs::read(a.path().join(HISTORY)).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private"));
        for _ in 0..3 {
            append(a.path(), &vec!["/synthetic/other.txt".into(); 128], at).unwrap();
        }
        let rows = read(a.path()).unwrap();
        assert_eq!(rows.len(), MAX_ROWS);
        assert!(rows.iter().all(|entry| entry.name == "other.txt"));
        clear(a.path()).unwrap();
        assert!(read(a.path()).unwrap().is_empty());
    }

    #[test]
    fn upload_history_does_not_overwrite_invalid_or_linked_records() {
        let root = synthetic();
        let file = root.path().join(HISTORY);
        let foreign = root.path().join("foreign");
        fs::write(&foreign, b"untouched").unwrap();
        symlink(&foreign, &file).unwrap();
        assert!(append(root.path(), &["/synthetic/file".into()], UNIX_EPOCH).is_err());
        assert!(clear(root.path()).is_err());
        assert_eq!(fs::read(&foreign).unwrap(), b"untouched");
        fs::remove_file(file).unwrap();
        let invalid = root.path().join(HISTORY);
        fs::write(&invalid, b"not json").unwrap();
        fs::set_permissions(&invalid, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(append(root.path(), &["/synthetic/file".into()], UNIX_EPOCH).is_err());
        assert!(clear(root.path()).is_err());
        assert_eq!(fs::read(invalid).unwrap(), b"not json");
    }

    #[test]
    fn unsafe_or_empty_names_do_not_create_a_history() {
        let root = synthetic();
        append(
            root.path(),
            &[
                "relative/path".into(),
                "/synthetic/line\nfeed".into(),
                "/synthetic/\u{202e}file".into(),
            ],
            UNIX_EPOCH,
        )
        .unwrap();
        assert!(!root.path().join(HISTORY).exists());
    }
}
