//! Private, bounded download sources for explicit restart.

use radiance_platform::fs as native_fs;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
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

fn original_filename(profile: &Profile, id: DownloadId) -> PathBuf {
    profile
        .directory()
        .join(format!("{}.original-source", id.0))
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
    if !info.is_file()
        || native_fs::unix_mode(info) & 0o7777 != 0o600
        || native_fs::link_count(info) != 1
    {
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
    let directory = native_fs::open_directory(profile.directory())?;
    // Keep legacy migration and publication serialized across app processes.
    directory.lock()?;
    let destination = filename(profile, id);
    let original = original_filename(profile, id);
    let had_current = entry(&destination)?.is_some();
    // An unreadable original URL must not stop updating the verified current
    // source. Keep it unchanged; load_original will still reject bad contents.
    let creating_original = entry(&original)?.is_none();
    if creating_original {
        let previous = read_source(&destination)?;
        let first = previous.as_deref().unwrap_or(url);
        write_source(profile, &original, first, false)?;
        native_fs::sync_directory_handle(&directory)?;
    }
    if let Err(error) = write_source(profile, &destination, url, true) {
        if creating_original && !had_current {
            let _ = fs::remove_file(original);
            let _ = native_fs::sync_directory_handle(&directory);
        }
        return Err(error);
    }
    native_fs::sync_directory_handle(&directory)
}

fn write_source(profile: &Profile, destination: &Path, url: &str, replace: bool) -> io::Result<()> {
    // Both source names are inside the private profile and all saves take
    // its exclusive lock. Use one rename for a new original, too: a crash
    // between link and unlink would leave a record with two hard links.
    if !replace && entry(destination)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "original source already exists",
        ));
    }
    let (mut file, temporary) = loop {
        let sequence = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = profile
            .directory()
            .join(format!(".source-{}-{sequence}", std::process::id()));
        match native_fs::create_new_private(&path) {
            Ok(file) => break (file, path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        native_fs::set_private_file_permissions(&file)?;
        file.write_all(url.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub fn load(profile: &Profile, id: DownloadId) -> io::Result<Option<String>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    read_source(&filename(profile, id))
}

pub fn load_original(profile: &Profile, id: DownloadId) -> io::Result<Option<String>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    match read_source(&original_filename(profile, id))? {
        Some(original) => Ok(Some(original)),
        None => read_source(&filename(profile, id)),
    }
}

fn read_source(path: &Path) -> io::Result<Option<String>> {
    let Some(before) = entry(path)? else {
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
    if !native_fs::same_file(&before, &after) {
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
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock()?;
    let current = filename(profile, id);
    let original = original_filename(profile, id);
    // Validate both before deleting either; do not follow or remove foreign entries.
    let paths = [(&current, entry(&current)?), (&original, entry(&original)?)];
    for (path, existing) in paths {
        if existing.is_some()
            && let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    native_fs::sync_directory_handle(&directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::Permissions,
        os::unix::{
            fs::{MetadataExt, PermissionsExt, symlink},
            net::UnixListener,
        },
    };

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

        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(URL));
        let next = "http://example.test/replacement";
        save(profile, ID, next).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(next));
        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(URL));
        assert_eq!(
            original_filename(profile, ID).metadata().unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_dir(profile.directory()).unwrap().count(), 2);

        remove(profile, ID).unwrap();
        remove(profile, ID).unwrap();
        assert_eq!(load(profile, ID).unwrap(), None);
        assert_eq!(load_original(profile, ID).unwrap(), None);
    }

    #[test]
    fn preserves_exact_legacy_source_and_does_not_fallback_on_corruption() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let legacy = "https://EXAMPLE.test/a%2Fb?token=a%20b";
        write_source(profile, &filename(profile, ID), legacy, true).unwrap();
        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(legacy));
        save(profile, ID, URL).unwrap();
        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(legacy));

        fs::write(original_filename(profile, ID), "not a URL").unwrap();
        assert_eq!(
            load_original(profile, ID).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(URL));
        let verified = "https://example.test/verified";
        save(profile, ID, verified).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(verified));
        assert_eq!(
            load_original(profile, ID).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn concurrent_first_saves_preserve_one_original() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        const NEXT: &str = "https://example.test/next";
        std::thread::scope(|scope| {
            let first = scope.spawn(|| save(profile, ID, URL));
            let second = scope.spawn(|| save(profile, ID, NEXT));
            first.join().unwrap().unwrap();
            second.join().unwrap().unwrap();
        });
        let original = load_original(profile, ID).unwrap().unwrap();
        let current = load(profile, ID).unwrap().unwrap();
        assert!(matches!(original.as_str(), URL | NEXT));
        assert!(matches!(current.as_str(), URL | NEXT));
        assert_ne!(original, current);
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
