//! Parent-relative publication and append-only updates of owned files.
use super::{FileIdentity, change_stamp, link_count, modified_stamp, owner_id, unix_mode};
use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, mkdirat, open, openat, renameat_with, statat, unlinkat,
};
use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "unsafe owned file or directory",
    )
}

fn leaf(name: &str) -> io::Result<()> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains('/') {
        return Err(invalid());
    }
    Ok(())
}

fn safe_directory(meta: &Metadata) -> bool {
    meta.is_dir()
        && unix_mode(meta) & 0o022 == 0
        && owner_id(meta) == rustix::process::geteuid().as_raw()
}

/// The opened directory supplies all subsequent name resolution. Neither a
/// replacement pathname nor a symlink at a child can redirect an update.
pub struct OwnedDirectory(File);

impl OwnedDirectory {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::from(open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        if !safe_directory(&file.metadata()?) {
            return Err(invalid());
        }
        Ok(Self(file))
    }

    pub fn child(&self, name: &str) -> io::Result<Self> {
        leaf(name)?;
        match mkdirat(&self.0, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
            Ok(()) => {}
            Err(error) if error == rustix::io::Errno::EXIST => {}
            Err(error) => return Err(error.into()),
        }
        let file = File::from(openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let meta = file.metadata()?;
        if !safe_directory(&meta) || owner_id(&meta) != owner_id(&self.0.metadata()?) {
            return Err(invalid());
        }
        Ok(Self(file))
    }

    fn matches(&self, name: &str, meta: &Metadata) -> io::Result<bool> {
        let info = statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(FileIdentity::from_metadata(meta)
            == FileIdentity::from_unix_parts(info.st_dev, info.st_ino))
    }

    fn regular(&self, name: &str) -> io::Result<bool> {
        match statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(info)
                if rustix::fs::FileType::from_raw_mode(info.st_mode)
                    == rustix::fs::FileType::RegularFile =>
            {
                Ok(true)
            }
            Ok(_) => Err(invalid()),
            Err(error) if error == rustix::io::Errno::NOENT => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Stage and publish a new private file without replacing an existing one.
    pub fn publish_new(&self, name: &str, source: impl FnOnce() -> String) -> io::Result<bool> {
        leaf(name)?;
        if self.regular(name)? {
            return Ok(false);
        }
        let mut attempts = 0u8;
        let (temp, mut file) = loop {
            attempts += 1;
            let name = format!(
                ".radiance-example-{}-{}.tmp",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed),
            );
            match openat(
                &self.0,
                name.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            ) {
                Ok(fd) => break (name, File::from(fd)),
                Err(error) if error == rustix::io::Errno::EXIST && attempts < 64 => continue,
                Err(error) => return Err(error.into()),
            }
        };
        let meta = file.metadata()?;
        let result = (|| {
            file.write_all(source().as_bytes())?;
            file.sync_all()?;
            if !self.matches(&temp, &meta)? {
                return Err(invalid());
            }
            // Publish and retire the staging name in one operation: a crash
            // cannot leave a second hard link that disables future updates.
            match renameat_with(
                &self.0,
                temp.as_str(),
                &self.0,
                name,
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => Ok(true),
                Err(error) if error == rustix::io::Errno::EXIST && self.regular(name)? => Ok(false),
                Err(error) => Err(error.into()),
            }
        })();
        drop(file);
        if self.matches(&temp, &meta).unwrap_or(false) {
            unlinkat(&self.0, temp.as_str(), AtFlags::empty())?;
        }
        if result.is_ok() {
            self.0.sync_all()?;
        }
        result
    }

    fn safe_file(&self, meta: &Metadata) -> io::Result<bool> {
        Ok(meta.is_file()
            && link_count(meta) == 1
            && unix_mode(meta) & 0o022 == 0
            && owner_id(meta) == owner_id(&self.0.metadata()?))
    }

    /// Read under an advisory lock and append only to the same, regular,
    /// single-link file. Recheck the source before writing; a non-cooperating
    /// editor can still save after the append, but its data is never replaced.
    pub fn append_if(
        &self,
        name: &str,
        limit: usize,
        plan: impl FnOnce(&str) -> Option<String>,
    ) -> io::Result<bool> {
        leaf(name)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut reader = File::from(openat(&self.0, name, flags, Mode::empty())?);
        let meta = reader.metadata()?;
        if !self.safe_file(&meta)? || meta.len() > limit as u64 {
            return Ok(false);
        }
        match reader.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
        let before = reader.metadata()?;
        if !self.safe_file(&before)? || !self.matches(name, &before)? {
            return Ok(false);
        }
        let mut source = String::new();
        if (&mut reader)
            .take(limit as u64 + 1)
            .read_to_string(&mut source)
            .is_err()
            || source.len() > limit
        {
            return Ok(false);
        }
        let Some(suffix) = plan(&source) else {
            return Ok(false);
        };
        if suffix.is_empty() || source.len().saturating_add(suffix.len()) > limit {
            return Ok(false);
        }

        let mut writer = File::from(openat(
            &self.0,
            name,
            OFlags::RDWR | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let current = writer.metadata()?;
        let unchanged = |meta: &Metadata| {
            FileIdentity::from_metadata(meta) == FileIdentity::from_metadata(&before)
                && meta.len() == before.len()
                && modified_stamp(meta) == modified_stamp(&before)
                && change_stamp(meta) == change_stamp(&before)
        };
        if !self.safe_file(&current)? || !unchanged(&current) || !self.matches(name, &current)? {
            return Ok(false);
        }
        let mut verified = Vec::new();
        (&mut writer)
            .take(limit as u64 + 1)
            .read_to_end(&mut verified)?;
        let current = writer.metadata()?;
        if verified != source.as_bytes()
            || !unchanged(&current)
            || !self.safe_file(&current)?
            || !self.matches(name, &current)?
        {
            return Ok(false);
        }
        let written = loop {
            match writer.write(suffix.as_bytes()) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        writer.sync_all()?;
        self.0.sync_all()?;
        if written != suffix.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "incomplete presentation comment append; retry on next refresh",
            ));
        }
        Ok(true)
    }
}

#[cfg(feature = "browser-storage")]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let hash = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut result = String::with_capacity(64);
    for value in hash.as_ref() {
        write!(&mut result, "{value:02x}").expect("string write");
    }
    result
}
