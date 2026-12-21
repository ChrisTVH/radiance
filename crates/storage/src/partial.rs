use crate::file_identity::{Identity, canonical_file_path};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

/// A private, exclusively created temporary file in the destination directory.
///
/// The destination's parent must already exist. As with other path-based
/// operations, the caller must choose a directory it trusts not to be changed
/// concurrently by an adversary. The destination itself is never opened for
/// writing, and an existing file or symlink is never replaced.
///
/// Dropping an unpublished transfer discards its partial file unless enrolled
/// in recovery. Publication is atomic and attempts to persist the new directory
/// entry, but a filesystem may not support syncing directories.
#[derive(Debug)]
pub struct PartialFile {
    pub(super) file: File,
    pub(super) temporary: PathBuf,
    pub(super) destination: PathBuf,
    pub(super) identity: Identity,
    pub(super) keep: bool,
}

impl PartialFile {
    /// Create a fresh temporary file next to the named destination.
    pub fn create(destination: &Path) -> io::Result<Self> {
        Self::create_in(destination, None)
    }

    /// Place staging data in an existing trusted directory when requested.
    pub fn create_in(destination: &Path, directory: Option<&Path>) -> io::Result<Self> {
        let destination = canonical_file_path(destination)?;
        let chosen_directory = directory.map(Path::canonicalize).transpose()?;
        let directory = destination
            .parent()
            .expect("canonical destination has a parent");

        let directory = chosen_directory.as_deref().unwrap_or(directory);

        match fs::symlink_metadata(&destination) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        for _ in 0..128 {
            let serial = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
            let temporary = directory.join(format!(
                ".radiance-{}-{serial:016x}.part",
                std::process::id()
            ));
            // A user can explicitly choose a filename that resembles our own.
            // Do not create the partial at the intended final path.
            if temporary == destination {
                continue;
            }
            let file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            // If the handle cannot be identified, do not unlink an unverified path.
            let identity = Identity::from_metadata(&file.metadata()?);
            return Ok(Self {
                file,
                temporary,
                destination,
                identity,
                keep: false,
            });
        }

        Err(io::Error::other(
            "could not allocate a temporary download file",
        ))
    }

    /// Keep written bytes for inspection, without publishing or authorizing resume.
    pub fn retain_unverified(mut self) -> io::Result<Option<PathBuf>> {
        let meta = self.file.metadata()?;
        if !self.identity.matches(&self.temporary) || meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "temporary download file changed",
            ));
        }
        if meta.len() == 0 {
            return Ok(None);
        }
        self.keep = true;
        self.file.sync_all()?;
        Ok(Some(self.temporary.clone()))
    }

    /// Sync the file contents and make the destination visible without replacing it.
    ///
    /// The hard link is the commit point. If removing the temporary name then
    /// or the directory cannot be synced, the destination is still visible:
    /// do not report an unpublished transfer that cannot be safely retried.
    /// A filesystem without hard links fails rather than falling back to overwrite.
    pub fn publish(mut self) -> io::Result<()> {
        let result = self.publish_in_place();
        if result.is_err() && self.temporary.parent() != self.destination.parent() {
            self.keep = true;
        }
        result
    }

    pub fn set_modified(&self, modified: std::time::SystemTime) -> io::Result<()> {
        self.file.set_modified(modified)
    }

    /// Keep ownership of the partial after failure so callers can retain it.
    pub fn publish_in_place(&mut self) -> io::Result<()> {
        self.file.sync_all()?;
        if !self.identity.matches(&self.temporary) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "temporary download file changed",
            ));
        }
        match fs::hard_link(&self.temporary, &self.destination) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                let stage = self.copy_to_destination()?;
                fs::hard_link(&stage.temporary, &self.destination)?;
            }
            Err(error) => return Err(error),
        }
        let parent = self
            .destination
            .parent()
            .expect("canonical destination has a parent");
        let _ = File::open(parent).and_then(|directory| directory.sync_all());
        Ok(())
    }

    pub(super) fn copy_to_destination(&self) -> io::Result<Self> {
        let mut stage = Self::create(&self.destination)?;
        self.copy_into_stage(&mut stage)?;
        Ok(stage)
    }

    pub(super) fn copy_into_stage(&self, stage: &mut Self) -> io::Result<()> {
        let mut source = File::open(&self.temporary)?;
        let meta = source.metadata()?;
        if Identity::from_metadata(&meta) != self.identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "temporary download file changed",
            ));
        }
        use std::io::Read;
        let count = io::copy(&mut (&mut source).take(meta.len()), stage)?;
        if count != meta.len() || source.metadata()?.len() != count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "temporary download length changed",
            ));
        }
        stage.set_modified(meta.modified()?)?;
        stage.file.sync_all()?;
        Ok(())
    }
}

impl Write for PartialFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.keep && self.identity.matches(&self.temporary) {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}
