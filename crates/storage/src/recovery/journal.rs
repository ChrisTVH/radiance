use super::invalid;
use super::record::{MANIFEST_LIMIT, Record};
use crate::file_identity::{Identity, file_name};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_JOURNAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn journal_path(path: &Path) -> io::Result<PathBuf> {
    let filename = file_name(path).ok_or_else(|| invalid("missing journal filename"))?;
    let actual_parent = parent(path)?.canonicalize()?;
    let metadata = actual_parent.metadata()?;
    if !metadata.is_dir() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "journal directory is not private",
        ));
    }
    Ok(actual_parent.join(filename))
}

pub(super) fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|part| !part.as_os_str().is_empty())
        .ok_or_else(|| invalid("missing parent directory"))
}

pub(crate) fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(parent(path)?)?.sync_all()
}

pub(super) fn private_regular(metadata: &Metadata) -> bool {
    metadata.is_file() && metadata.mode() & 0o077 == 0
}

pub(crate) fn open_regular(path: &Path, writable: bool) -> io::Result<File> {
    let expected = fs::symlink_metadata(path)?;
    if !private_regular(&expected) {
        return Err(invalid("recovery path is not a private regular file"));
    }
    let file = OpenOptions::new().read(true).write(writable).open(path)?;
    let actual = file.metadata()?;
    if !private_regular(&actual)
        || Identity::from_metadata(&expected) != Identity::from_metadata(&actual)
    {
        return Err(invalid("recovery path changed while opening"));
    }
    Ok(file)
}

pub(super) fn read_record(path: &Path) -> io::Result<Record> {
    decode_record(&open_regular(path, false)?)
}

pub(super) fn decode_record(file: &File) -> io::Result<Record> {
    let mut bytes = Vec::new();
    file.take(MANIFEST_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MANIFEST_LIMIT {
        return Err(invalid("recovery journal is too large"));
    }
    Record::decode(&bytes)
}

pub(super) fn write_record(path: &Path, record: &Record, replace: bool) -> io::Result<()> {
    write_private(path, &record.encode()?, replace)
}

pub(crate) fn write_private(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let directory = parent(path)?;
    for _ in 0..128 {
        let serial = NEXT_JOURNAL.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".radiance-journal-{}-{serial:016x}.tmp",
            std::process::id()
        ));
        if temporary == path {
            continue;
        }
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let identity = Identity::from_metadata(&file.metadata()?);
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            if !identity.matches(&temporary) {
                return Err(invalid("journal staging path changed"));
            }
            if replace {
                fs::rename(&temporary, path)
            } else {
                fs::hard_link(&temporary, path)
            }
        })();
        if identity.matches(&temporary) {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    Err(io::Error::other(
        "could not allocate a journal staging file",
    ))
}
