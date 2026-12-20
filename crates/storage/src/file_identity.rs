use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Identity {
    pub(super) device: u64,
    pub(super) inode: u64,
}

impl Identity {
    pub(super) fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }

    pub(super) fn matches(self, path: &Path) -> bool {
        fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && Self::from_metadata(&metadata) == self)
    }
}

pub(super) fn file_name(path: &Path) -> Option<&OsStr> {
    // Path::file_name normalizes a trailing slash or "/.". Do not turn
    // an explicit directory spelling into a regular output file.
    let last = path
        .as_os_str()
        .as_encoded_bytes()
        .rsplit(|&byte| byte == b'/')
        .next();
    if matches!(last, None | Some(b"" | b"." | b"..")) {
        return None;
    }
    path.file_name()
}

pub(super) fn canonical_file_path(destination: &Path) -> io::Result<PathBuf> {
    let name = file_name(destination)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing filename"))?;
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = parent.canonicalize()?;
    Ok(directory.join(name))
}
