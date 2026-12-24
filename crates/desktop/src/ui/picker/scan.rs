//! Filesystem traversal and portable directory-listing results.
use crate::profile::formats::Category;
use std::ffi::OsStr;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub directory: bool,
    pub(super) hidden: bool,
    pub(super) regular_file: bool,
    pub(super) label: String,
    pub(super) category: Option<Category>,
}

impl Entry {
    pub fn label(&self) -> &str {
        &self.label
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Missing,
    Permission,
    Exists,
    InvalidName,
    UnsupportedPath,
    SoundUnavailable,
    UploadUnavailable,
    Read,
    Create,
}

#[derive(Clone, Copy)]
pub(super) enum Navigation {
    Initial,
    New,
    History(usize),
    Refresh,
}

#[derive(Clone)]
pub struct Scan {
    pub(super) id: u64,
    pub(super) path: PathBuf,
    pub(super) mode: Navigation,
    pub(super) result: Result<Vec<Entry>, Problem>,
    pub(super) created: bool,
}

pub(super) fn scan_directory(id: u64, path: PathBuf, mode: Navigation, created: bool) -> Scan {
    let result = (|| {
        if created {
            fs::create_dir(&path).map_err(|e| problem(e, true))?;
        }
        read(&path).map_err(|e| problem(e, false))
    })();
    Scan {
        id,
        path,
        mode,
        result,
        created,
    }
}

pub(super) fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let path = entry.path();
        let directory = if kind.is_symlink() {
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_dir() => true,
                Ok(metadata) if metadata.is_file() => false,
                _ => continue,
            }
        } else if kind.is_dir() || kind.is_file() {
            kind.is_dir()
        } else {
            continue;
        };
        let filename = entry.file_name();
        entries.push(Entry {
            label: display(&filename),
            category: (!directory).then(|| crate::profile::formats::category(&path)),
            path,
            directory,
            regular_file: kind.is_file(),
            hidden: radiance_platform::dirs::is_hidden_name(&filename),
        });
    }
    entries.sort_by_cached_key(|entry| {
        (
            !entry.directory,
            entry.label().to_lowercase(),
            entry.path.clone(),
        )
    });
    Ok(entries)
}

pub(super) fn problem(error: io::Error, create: bool) -> Problem {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Problem::Missing,
        io::ErrorKind::PermissionDenied => Problem::Permission,
        io::ErrorKind::AlreadyExists => Problem::Exists,
        _ if create => Problem::Create,
        _ => Problem::Read,
    }
}

pub fn display(value: &OsStr) -> String {
    value
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
            {
                '�'
            } else {
                c
            }
        })
        .collect()
}
