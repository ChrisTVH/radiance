//! Ownership records for incomplete downloads that cannot be resumed.

use crate::{
    ConfirmedFile, PartialFile,
    file_identity::canonical_file_path,
    recovery::journal::{journal_path, open_regular, sync_parent, write_private},
};
use radiance_platform::fs::{
    FileIdentity, change_stamp, link_count, modified_stamp, unix_path_bytes,
};
use std::{
    ffi::OsStr,
    fs::{self, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_RECORD: u64 = 16 * 1024;

impl PartialFile {
    /// For a separate partials directory, bind a retained file to its private
    /// download record so changing the preference cannot authorize deleting
    /// a different file.
    pub fn retain_unverified_for(mut self, journal: &Path) -> io::Result<Option<PathBuf>> {
        if self.temporary.parent() == self.destination.parent() {
            return self.retain_unverified();
        }
        let metadata = self.file.metadata()?;
        if !self.identity.matches(&self.temporary) || link_count(&metadata) != 1 {
            return Err(invalid());
        }
        if metadata.len() == 0 {
            return Ok(None);
        }
        // Keep the user's data even when the private profile cannot record it.
        self.keep = true;
        self.file.sync_all()?;
        sync_parent(&self.temporary)?;
        let record = record_path(journal)?;
        if record == self.destination || record == self.temporary {
            return Err(invalid());
        }
        let bytes = encode(&self.destination, &self.temporary, &metadata);
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid());
        }
        write_private(&record, &bytes, false)?;
        sync_parent(&record)?;
        Ok(Some(self.temporary.clone()))
    }
}

/// True means the ownership record handled the path. If the partial was
/// removed or replaced, leave whatever is now at that path untouched.
pub fn discard_recorded_partial(journal: &Path, target: &Path, partial: &Path) -> io::Result<bool> {
    let trusted_path = record_path(journal)?;
    let file = match open_regular(&trusted_path, false) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
        Ok(file) => file,
    };
    file.try_lock()?;
    let mut data = Vec::new();
    (&file).take(MAX_RECORD + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_RECORD {
        return Err(invalid());
    }
    let target = canonical_file_path(target)?;
    let current = canonical_file_path(partial).or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound && partial.is_absolute() {
            Ok(partial.to_owned())
        } else {
            Err(error)
        }
    })?;
    let header = data
        .split(|&byte| byte == b'\n')
        .next()
        .ok_or_else(invalid)?;
    let mut fields = std::str::from_utf8(header)
        .map_err(|_| invalid())?
        .split_ascii_whitespace();
    if fields.next() != Some("v1") {
        return Err(invalid());
    }
    let size = fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(invalid)?;
    let paths = data.get(header.len() + 1..).ok_or_else(invalid)?;
    let (expected_target, expected_partial) = paths.split_at_checked(size).ok_or_else(invalid)?;
    if expected_target != unix_path_bytes(&target)
        || expected_partial != unix_path_bytes(&current)
        || current == target
    {
        return Err(invalid());
    }
    // Never follow a replaced path (including a symlink) to remove new data.
    match fs::symlink_metadata(&current) {
        Ok(metadata) if metadata.is_file() => {
            if let Some(confirmed) = ConfirmedFile::capture(&current)? {
                let signature = fields.collect::<Vec<_>>().join(" ");
                if confirmed.matches_storage_signature(&signature)? {
                    confirmed.remove()?;
                }
            }
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::remove_file(&trusted_path)?;
    sync_parent(&trusted_path)?;
    Ok(true)
}

pub(super) fn signature(meta: &Metadata) -> String {
    let (device, inode) = FileIdentity::from_metadata(meta).unix_parts();
    let (ctime, ctime_nsec) = change_stamp(meta);
    let (mtime, mtime_nsec) = modified_stamp(meta);
    format!(
        "{device} {inode} {ctime} {ctime_nsec} {mtime} {mtime_nsec} {}",
        meta.len()
    )
}

fn encode(target: &Path, partial: &Path, meta: &Metadata) -> Vec<u8> {
    let target = unix_path_bytes(target);
    [
        format!("v1 {} {}\n", target.len(), signature(meta)).as_bytes(),
        target,
        unix_path_bytes(partial),
    ]
    .concat()
}

fn record_path(journal: &Path) -> io::Result<PathBuf> {
    if journal.extension() != Some(OsStr::new("resume")) {
        return Err(invalid());
    }
    journal_path(&journal.with_extension("retained"))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid retained partial ownership record",
    )
}
