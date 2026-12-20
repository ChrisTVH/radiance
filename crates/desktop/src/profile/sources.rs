//! Private, bounded download sources for explicit restart.

use std::{
    fs::{self, File, Metadata, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use radiance_core::download::DownloadId;
use radiance_desktop::resume::Profile;

const MAX_SOURCE: usize = 64 * 1024;
static SERIAL: AtomicU64 = AtomicU64::new(0);

fn filename(profile: &Profile, id: DownloadId) -> PathBuf {
    profile.directory().join(format!("{}.source", id.0))
}

pub(crate) fn valid_url(url: &str) -> bool {
    source_name(url).is_some()
}

pub(crate) fn source_name(url: &str) -> Option<String> {
    if url.len() > MAX_SOURCE || url.bytes().any(|byte| byte.is_ascii_control()) {
        return None;
    }
    radiance_http::suggested_filename(url).ok()
}

fn invalid_entry() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "download source is not a private regular file",
    )
}

fn check_entry(info: &Metadata) -> io::Result<()> {
    if !info.is_file() || info.permissions().mode() & 0o7777 != 0o600 || info.nlink() != 1 {
        return Err(invalid_entry());
    }
    Ok(())
}

fn entry(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            check_entry(&info)?;
            Ok(Some(info))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn save(profile: &Profile, id: DownloadId, url: &str) -> io::Result<()> {
    if !valid_url(url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid download source",
        ));
    }
    let destination = filename(profile, id);
    entry(&destination)?;
    let (mut file, temporary) = loop {
        let sequence = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = profile
            .directory()
            .join(format!(".source-{}-{sequence}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => break (file, path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.set_permissions(Permissions::from_mode(0o600))?;
        file.write_all(url.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, &destination)?;
        File::open(profile.directory())?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub fn load(profile: &Profile, id: DownloadId) -> io::Result<Option<String>> {
    let path = filename(profile, id);
    let Some(before) = entry(&path)? else {
        return Ok(None);
    };

    // The profile directory is private. Verify the opened entry as well as the path.
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let after = file.metadata()?;
    check_entry(&after)?;
    if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
        return Err(invalid_entry());
    }
    let mut url = String::new();
    file.take(MAX_SOURCE as u64 + 1).read_to_string(&mut url)?;
    if !valid_url(&url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid download source",
        ));
    }
    Ok(Some(url))
}

pub fn remove(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let path = filename(profile, id);
    if entry(&path)?.is_none() {
        return Ok(());
    }
    match fs::remove_file(path) {
        Ok(()) => File::open(profile.directory())?.sync_all(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    const ID: DownloadId = DownloadId(7);
    const URL: &str = "https://example.test/file.zip?token=private";

    struct Fixture(Profile);

    impl Fixture {
        fn new() -> Self {
            let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "radiance-download-source-{}-{seq}",
                std::process::id()
            ));
            Self(Profile::open(&dir).unwrap())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.directory());
        }
    }

    #[test]
    fn roundtrips_replaces_and_removes_private_sources() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        assert_eq!(load(profile, ID).unwrap(), None);
        save(profile, ID, URL).unwrap();
        let path = filename(profile, ID);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(URL));

        let next = "http://example.test/replacement";
        save(profile, ID, next).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(next));
        assert_eq!(fs::read_dir(profile.directory()).unwrap().count(), 1);

        remove(profile, ID).unwrap();
        remove(profile, ID).unwrap();
        assert_eq!(load(profile, ID).unwrap(), None);
    }

    #[test]
    fn rejects_invalid_or_oversized_sources_without_exposing_them() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let invalid = ["file:///private", "https://example.test/\nprivate"];
        for url in invalid {
            let error = save(profile, ID, url).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(!error.to_string().contains("private"));
        }
        assert_eq!(load(profile, ID).unwrap(), None);

        let oversized = format!("{URL}{}", "x".repeat(MAX_SOURCE));
        assert_eq!(
            save(profile, ID, &oversized).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        save(profile, ID, URL).unwrap();
        fs::write(filename(profile, ID), oversized).unwrap();
        let error = load(profile, ID).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!error.to_string().contains("token"));
    }

    #[test]
    fn refuses_symlinks_nonregular_entries_and_nonprivate_files() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let path = filename(profile, ID);
        let target = profile.directory().join("other");
        fs::write(&target, URL).unwrap();
        symlink(&target, &path).unwrap();
        assert!(load(profile, ID).is_err());
        assert!(save(profile, ID, URL).is_err());
        assert!(remove(profile, ID).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), URL);
        fs::remove_file(&path).unwrap();

        let socket = UnixListener::bind(&path).unwrap();
        assert!(load(profile, ID).is_err());
        assert!(save(profile, ID, URL).is_err());
        assert!(remove(profile, ID).is_err());
        drop(socket);
        fs::remove_file(&path).unwrap();

        fs::write(&path, URL).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o644)).unwrap();
        assert!(load(profile, ID).is_err());
    }
}
