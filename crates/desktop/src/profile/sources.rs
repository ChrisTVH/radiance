//! Private, bounded download sources for explicit restart.

use radiance_platform::fs as native_fs;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use radiance_core::download::DownloadId;
use radiance_desktop::resume::Profile;

#[cfg(all(feature = "browser", target_os = "linux"))]
use radiance_desktop::browser_bridge::BrowserOrigin;

mod browser;

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn check_browser_bundle(root: &Path) -> io::Result<()> {
    let directory = native_fs::open_directory(root)?;
    directory.lock_shared()?;
    browser::check_bundle(root)
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn authenticate_browser_bundle_locked(root: &Path) -> io::Result<()> {
    browser::check_removal(root)
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn initialize_browser_bundle(root: &Path) -> io::Result<()> {
    browser::initialize_bundle(root)
}

/// A browser offer is protected before the engine starts, without recording
/// its unverified URL. Existing protected downloads use the same check.
pub(crate) fn prepare_protection(
    profile: &Profile,
    id: DownloadId,
    browser_offer: bool,
) -> io::Result<bool> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock()?;
    browser::prepare(profile.directory(), &directory, id, browser_offer)
}

/// Record the consumed authorization without storing a reusable source.
pub(crate) fn claim_single_attempt(
    profile: &Profile,
    id: DownloadId,
    history: &str,
) -> io::Result<()> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock()?;
    browser::claim_single(profile.directory(), &directory, id)?;
    super::history::write_claimed(profile, id, history)
}

/// The bounded ready index is redundant routing evidence for single-use IDs;
/// ordinary downloads need no wallet access to establish that they are
/// not marked. It is not an authenticated grant to replay anything.
pub(crate) fn verify_replay_allowed(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    browser::reject_claim(profile.directory(), id)
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn save_browser(
    profile: &Profile,
    id: DownloadId,
    url: &str,
    origin: Option<&BrowserOrigin>,
) -> io::Result<()> {
    if !valid_url(url) || origin.is_some_and(|origin| !origin.valid()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid browser source",
        ));
    }
    let serialized = origin
        .map(serde_json::to_string)
        .transpose()
        .map_err(io::Error::other)?;
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock()?;
    browser::prepare(profile.directory(), &directory, id, true)?;
    browser::save(profile.directory(), &directory, id, url, serialized)
}

#[cfg(all(feature = "browser", target_os = "linux"))]
pub fn load_browser_origin(profile: &Profile, id: DownloadId) -> io::Result<Option<BrowserOrigin>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    if !browser::protected(profile.directory(), id)? {
        return Ok(None);
    }
    let Some(data) = browser::load_origin(profile.directory(), id)? else {
        return Ok(None);
    };
    let origin: BrowserOrigin = serde_json::from_str(&data)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid browser origin"))?;
    if !origin.valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid browser origin",
        ));
    }
    Ok(Some(origin))
}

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
    // Keep source conversion and publication serialized across app processes.
    directory.lock()?;
    if browser::protected(profile.directory(), id)? {
        return browser::save(profile.directory(), &directory, id, url, None);
    }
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

#[cfg(test)]
pub fn load(profile: &Profile, id: DownloadId) -> io::Result<Option<String>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    if browser::protected(profile.directory(), id)? {
        return browser::load(profile.directory(), id, false);
    }
    read_source(&filename(profile, id))
}

/// A saved source paired with its transport provenance. New transfers must
/// keep a decrypted browser URL protected even though they get a fresh ID.
#[derive(Clone)]
pub struct RedownloadSource {
    pub(crate) url: String,
    pub(crate) protected: bool,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) origin: Option<BrowserOrigin>,
}

impl RedownloadSource {
    pub(crate) fn ordinary(url: String) -> Self {
        Self {
            url,
            protected: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            origin: None,
        }
    }
}

/// Classify and read the source under the publication lock. Do not use a
/// cache or legacy plaintext source when browser provenance is protected.
/// Called only by the explicit source-action worker, not the UI thread.
pub(crate) fn load_for_redownload(
    profile: &Profile,
    id: DownloadId,
    cached: Option<String>,
    known_sensitive: bool,
) -> io::Result<Option<RedownloadSource>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    browser::reject_claim(profile.directory(), id)?;
    if browser::protected(profile.directory(), id)? {
        let Some((url, origin)) = browser::load_for_redownload(profile.directory(), id)? else {
            return Ok(None);
        };
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let origin = origin
            .map(|data| {
                serde_json::from_str::<BrowserOrigin>(&data)
                    .ok()
                    .filter(BrowserOrigin::valid)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "invalid browser origin")
                    })
            })
            .transpose()?;
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        let _ = origin;
        return Ok(Some(RedownloadSource {
            url,
            protected: true,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            origin,
        }));
    }
    if known_sensitive || Profile::protected_journal(&profile.journal(id.0))? {
        // A missing source marker must not turn a protected checkpoint or
        // known browser transfer into an ordinary download.
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "protected download source unavailable",
        ));
    }
    Ok(match cached {
        Some(url) => Some(url),
        None => read_source(&filename(profile, id))?,
    }
    .map(RedownloadSource::ordinary))
}

/// Read an ordinary source only. Hold the same lock as source publication so
/// a concurrent conversion to protected storage cannot invoke its keyring on
/// the caller's thread or keep it waiting behind another process's keyring.
pub(crate) fn load_unprotected(profile: &Profile, id: DownloadId) -> io::Result<Option<String>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.try_lock_shared()?;
    if browser::protected(profile.directory(), id)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "protected download source requires authentication",
        ));
    }
    read_source(&filename(profile, id))
}

#[cfg(test)]
pub(crate) fn load_original(profile: &Profile, id: DownloadId) -> io::Result<Option<String>> {
    Ok(load_original_with_cache(profile, id, None, false)?.map(|link| link.url))
}

#[derive(Clone)]
pub(crate) struct OriginalLink {
    pub(crate) url: String,
    pub(crate) generation: Option<Arc<File>>,
}

pub(crate) fn load_original_with_cache(
    profile: &Profile,
    id: DownloadId,
    cached: Option<String>,
    known_sensitive: bool,
) -> io::Result<Option<OriginalLink>> {
    let base = profile.directory();
    let directory = native_fs::open_directory(base)?;
    directory.lock_shared()?;
    browser::reject_claim(base, id)?;
    if browser::protected(base, id)? {
        let current = super::browser_recovery::active_root(base)?;
        let generation = Arc::new(super::browser_recovery::lease(base, &current)?);
        return Ok(browser::load(base, id, true)?.map(|url| OriginalLink {
            url,
            generation: Some(generation),
        }));
    }
    if known_sensitive || Profile::protected_journal(&profile.journal(id.0))? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let url = if cached.is_some() {
        cached
    } else {
        match read_source(&original_filename(profile, id))? {
            Some(original) => Some(original),
            None => read_source(&filename(profile, id))?,
        }
    };
    Ok(url.map(|url| OriginalLink {
        url,
        generation: None,
    }))
}

fn read_source(path: &Path) -> io::Result<Option<String>> {
    let url = read_private_text(path)?;
    if url.as_ref().is_some_and(|url| !valid_url(url)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid download source",
        ));
    }
    Ok(url)
}

fn read_private_text(path: &Path) -> io::Result<Option<String>> {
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
    if url.len() > MAX_SOURCE {
        return Err(invalid_entry());
    }
    Ok(Some(url))
}

// Keep deletion preflight identical to the later removal validation, including
// the ordinary source files' existing private regular-file requirements.
fn removal_paths(profile: &Profile, id: DownloadId) -> io::Result<[(PathBuf, bool); 4]> {
    let checked = |path: PathBuf| -> io::Result<(PathBuf, bool)> {
        let exists = entry(&path)?.is_some();
        Ok((path, exists))
    };
    Ok([
        checked(filename(profile, id))?,
        checked(original_filename(profile, id))?,
        checked(browser::legacy_path(profile.directory(), id))?,
        checked(browser::marker_path(profile.directory(), id))?,
    ])
}

/// Authenticate available source metadata before deleting the user's file.
/// This preflight never changes the bundle or creates a key.
pub(crate) fn check_removal(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    removal_paths(profile, id)?;
    if browser::protected(profile.directory(), id)? {
        browser::check_removal(profile.directory())?;
    }
    Ok(())
}

pub fn remove(profile: &Profile, id: DownloadId) -> io::Result<()> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock()?;
    let [current, original, origin, (marker, marker_exists)] = removal_paths(profile, id)?;
    if browser::protected(profile.directory(), id)? {
        browser::remove(profile.directory(), &directory, id)?;
    }
    let paths = [current, original, origin];
    for (path, existing) in paths {
        if existing
            && let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    native_fs::sync_directory_handle(&directory)?;
    if marker_exists {
        fs::remove_file(marker)?;
        native_fs::sync_directory_handle(&directory)?;
    }
    Ok(())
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
    fn ordinary_source_lookup_never_falls_back_through_browser_protection() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        save(profile, ID, URL).unwrap();
        assert_eq!(load_unprotected(profile, ID).unwrap().as_deref(), Some(URL));
        let marker = browser::marker_path(profile.directory(), ID);
        native_fs::create_new_private(&marker)
            .unwrap()
            .sync_all()
            .unwrap();
        assert_eq!(
            load_unprotected(profile, ID).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read_to_string(filename(profile, ID)).unwrap(), URL);
    }

    #[test]
    fn ordinary_source_lookup_does_not_wait_behind_an_exclusive_writer() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        save(profile, ID, URL).unwrap();
        let writer = native_fs::open_directory(profile.directory()).unwrap();
        writer.lock().unwrap();
        assert_eq!(
            load_unprotected(profile, ID).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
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

        check_removal(profile, ID).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(next));
        remove(profile, ID).unwrap();
        check_removal(profile, ID).unwrap();
        remove(profile, ID).unwrap();
        assert_eq!(load(profile, ID).unwrap(), None);
        assert_eq!(load_original(profile, ID).unwrap(), None);
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn browser_origin_roundtrips_privately_with_legacy_sources() {
        assert_test_keyring();
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let original = "https://example.test/original?token=original";
        save(profile, ID, original).unwrap();
        assert!(load_browser_origin(profile, ID).unwrap().is_none());
        let origin = BrowserOrigin {
            page: "https://example.test/share?token=landing".into(),
            suggested: "file.zip".into(),
            profile_id: Some(4),
            profile_mode: radiance_browser::ProfileMode::Persistent,
        };
        save_browser(profile, ID, URL, Some(&origin)).unwrap();
        let path = profile.directory().join("browser-download-sources.sealed");
        let ciphertext = fs::read(&path).unwrap();
        assert!(
            !ciphertext
                .windows(URL.len())
                .any(|bytes| bytes == URL.as_bytes())
        );
        assert!(
            !ciphertext
                .windows(origin.page.len())
                .any(|bytes| bytes == origin.page.as_bytes())
        );
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            load_browser_origin(profile, ID).unwrap(),
            Some(origin.clone())
        );
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(URL));
        assert_eq!(
            load_original(profile, ID).unwrap().as_deref(),
            Some(original)
        );
        let mut invalid = origin.clone();
        invalid.page = "https://user:secret@example.test/share".into();
        assert!(save_browser(profile, ID, URL, Some(&invalid)).is_err());
        assert_eq!(load_browser_origin(profile, ID).unwrap(), Some(origin));
        assert_eq!(fs::read_to_string(filename(profile, ID)).unwrap(), original);
        // Recovery preserves the ordinary file and routing marker, but
        // neither that file nor the app cache can revive a retired URL.
        let generation = profile.directory().join("browser-generation-1");
        native_fs::create_private_directories(&generation).unwrap();
        initialize_browser_bundle(&generation).unwrap();
        native_fs::create_new_private(&profile.directory().join(".browser-generation-v1"))
            .unwrap()
            .write_all(b"1")
            .unwrap();
        assert!(prepare_protection(profile, ID, true).unwrap());
        assert_eq!(
            load_original_with_cache(profile, ID, Some(original.into()), true)
                .unwrap()
                .map(|link| link.url),
            None
        );
        assert_eq!(load(profile, ID).unwrap(), None);
        assert_eq!(fs::read_to_string(filename(profile, ID)).unwrap(), original);
        remove(profile, ID).unwrap();
        assert!(!filename(profile, ID).exists());
        assert!(!browser::marker_path(profile.directory(), ID).exists());
        assert_eq!(load(profile, ID).unwrap(), None);
    }

    fn assert_test_keyring() {
        let output = std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                "string:org.radiance.TestKeyring",
            ])
            .output()
            .expect("isolated fixture");
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")
        );
    }

    #[test]
    #[ignore = "requires isolated locked Secret Service fixture"]
    fn claim_locked_wallet_does_not_poison_ready_marker() {
        assert_test_keyring();
        // Refuse to run without the dedicated synthetic locked collection.
        let output = std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.secrets",
                "/org/freedesktop/secrets/collection/test",
                "org.freedesktop.DBus.Properties.Get",
                "string:org.freedesktop.Secret.Collection",
                "string:Locked",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")
        );
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let transfer = radiance_core::download::Download::new(ID);
        let record = super::super::history::encode_for_save(
            &transfer,
            "one.bin",
            "",
            None,
            None,
            super::super::history::Details {
                single_attempt: true,
                ..Default::default()
            },
        );
        assert!(claim_single_attempt(profile, ID, &record).is_err());
        assert!(
            !profile
                .directory()
                .join(".browser-download-sources.ready")
                .exists()
        );
        assert!(
            !profile
                .directory()
                .join("browser-download-sources.sealed")
                .exists()
        );
        assert!(!browser::marker_path(profile.directory(), ID).exists());
        assert!(
            !profile
                .directory()
                .join(format!("{}.history", ID.0))
                .exists()
        );
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn single_attempt_claim_survives_reopen_and_cannot_become_a_source() {
        assert_test_keyring();
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let transfer = radiance_core::download::Download::new(ID);
        let history = super::super::history::encode_for_save(
            &transfer,
            "one.bin",
            "",
            None,
            None,
            super::super::history::Details {
                single_attempt: true,
                ..Default::default()
            },
        );
        claim_single_attempt(profile, ID, &history).unwrap();
        let reopened = Profile::open(profile.directory()).unwrap();
        assert!(claim_single_attempt(&reopened, ID, &history).is_err());
        assert!(prepare_protection(&reopened, ID, true).is_err());
        assert!(save(&reopened, ID, URL).is_err());
        assert_eq!(load(&reopened, ID).unwrap(), None);
        assert!(load_original_with_cache(&reopened, ID, Some(URL.into()), true).is_err());
        assert!(load_for_redownload(&reopened, ID, Some(URL.into()), true).is_err());
        assert!(!filename(&reopened, ID).exists());
        assert!(!original_filename(&reopened, ID).exists());
        let before = fs::read(reopened.directory().join(format!("{}.history", ID.0))).unwrap();
        assert!(claim_single_attempt(&reopened, ID, &history).is_err());
        assert_eq!(
            fs::read(reopened.directory().join(format!("{}.history", ID.0))).unwrap(),
            before
        );

        // A deleted marker and forged ordinary source still cannot authorize
        // replay through a restored history or missing-file redownload.
        fs::remove_file(browser::marker_path(reopened.directory(), ID)).unwrap();
        let mut injected = native_fs::create_new_private(&filename(&reopened, ID)).unwrap();
        injected.write_all(URL.as_bytes()).unwrap();
        injected.sync_all().unwrap();
        let ordinary_history = super::super::history::encode_for_save(
            &transfer,
            "one.bin",
            "",
            None,
            None,
            Default::default(),
        );
        assert!(ordinary_history.starts_with("4\n"));
        super::super::history::write_encoded(&reopened, ID, &ordinary_history).unwrap();
        assert!(verify_replay_allowed(&reopened, ID).is_err());
        assert!(load_for_redownload(&reopened, ID, None, false).is_err());

        let collided = DownloadId(ID.0 + 1);
        let existing = reopened.directory().join(format!("{}.history", collided.0));
        let mut file = native_fs::create_new_private(&existing).unwrap();
        file.write_all(b"existing row").unwrap();
        file.sync_all().unwrap();
        assert!(claim_single_attempt(&reopened, collided, &history).is_err());
        assert_eq!(fs::read(existing).unwrap(), b"existing row");
        assert!(!browser::marker_path(reopened.directory(), collided).exists());
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn browser_sources_without_origin_cannot_fall_back_to_plaintext() {
        assert_test_keyring();
        let fixture = Fixture::new();
        let profile = &fixture.0;
        prepare_protection(profile, ID, true).unwrap();
        save(profile, ID, URL).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(URL));
        assert!(!filename(profile, ID).exists());
        assert!(!original_filename(profile, ID).exists());
        let path = profile.directory().join("browser-download-sources.sealed");
        let ciphertext = fs::read(&path).unwrap();
        assert!(
            !ciphertext
                .windows(URL.len())
                .any(|bytes| bytes == URL.as_bytes())
        );
        let next = "https://example.test/file.zip?token=new";
        save(profile, ID, next).unwrap();
        let updated = fs::read(&path).unwrap();
        assert_eq!(&ciphertext[8..24], &updated[8..24]);
        assert_ne!(ciphertext, updated);
        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(URL));
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(next));
        // Simulate tampering and missing ciphertext, even in a lightweight build.
        fs::write(&path, b"corrupt").unwrap();
        assert!(load(profile, ID).is_err());
        assert!(save(profile, ID, URL).is_err());
        fs::remove_file(path).unwrap();
        assert!(save(profile, ID, URL).is_err());
        assert!(!filename(profile, ID).exists());
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn failed_browser_conversion_keeps_ordinary_sources_authoritative() {
        assert_test_keyring();
        let fixture = Fixture::new();
        let profile = &fixture.0;
        const OTHER: DownloadId = DownloadId(8);
        const UPDATED: &str = "https://example.test/ordinary-updated.zip";
        const LATEST: &str = "https://example.test/ordinary-latest.zip";
        const BROWSER: &str = "https://example.test/browser.zip?token=sensitive";
        prepare_protection(profile, OTHER, true).unwrap();
        save(profile, OTHER, URL).unwrap();
        save(profile, ID, URL).unwrap();
        let path = profile.directory().join("browser-download-sources.sealed");
        let authenticated = fs::read(&path).unwrap();
        let mut missing = authenticated.clone();
        missing[8..24].fill(0);
        if missing == authenticated {
            missing[8..24].fill(1);
        }
        fs::write(&path, &missing).unwrap();
        assert!(prepare_protection(profile, ID, true).is_err());
        assert!(!browser::marker_path(profile.directory(), ID).exists());
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(URL));
        save(profile, ID, UPDATED).unwrap();
        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(URL));
        assert_eq!(fs::read(&path).unwrap(), missing);
        fs::write(&path, &authenticated).unwrap();
        prepare_protection(profile, ID, true).unwrap();

        // A crash after sealed publication but before the marker leaves a
        // stale authenticated snapshot. Retry must import the newer raw URL.
        fs::remove_file(browser::marker_path(profile.directory(), ID)).unwrap();
        save(profile, ID, LATEST).unwrap();
        prepare_protection(profile, ID, true).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(LATEST));
        assert_eq!(load_original(profile, ID).unwrap().as_deref(), Some(URL));
        save(profile, ID, BROWSER).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(BROWSER));
        assert_eq!(fs::read_to_string(filename(profile, ID)).unwrap(), LATEST);
        assert_eq!(load(profile, OTHER).unwrap().as_deref(), Some(URL));
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn protected_removal_preflight_rejects_missing_key_without_changes() {
        assert_test_keyring();
        let fixture = Fixture::new();
        let profile = &fixture.0;
        prepare_protection(profile, ID, true).unwrap();
        save(profile, ID, URL).unwrap();
        let path = profile.directory().join("browser-download-sources.sealed");
        let authenticated = fs::read(&path).unwrap();
        check_removal(profile, ID).unwrap();
        assert_eq!(fs::read(&path).unwrap(), authenticated);
        // The header's key ID selects a credential. Point to a nonexistent
        // credential without altering the shared mock keyring or other tests.
        let mut missing = authenticated.clone();
        missing[8..24].fill(0);
        if missing == authenticated {
            missing[8..24].fill(1);
        }
        fs::write(&path, &missing).unwrap();
        assert_eq!(
            check_removal(profile, ID).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(fs::read(&path).unwrap(), missing);
        assert!(browser::marker_path(profile.directory(), ID).exists());
        assert!(!filename(profile, ID).exists());
        fs::write(&path, &authenticated).unwrap();
        check_removal(profile, ID).unwrap();
        assert_eq!(load(profile, ID).unwrap().as_deref(), Some(URL));
        remove(profile, ID).unwrap();
    }

    #[test]
    fn legacy_browser_origin_blocks_plaintext_fallback_without_modification() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        save(profile, ID, URL).unwrap();
        let legacy = browser::legacy_path(profile.directory(), ID);
        let origin = "synthetic-legacy-origin";
        write_source(profile, &legacy, origin, false).unwrap();
        assert!(load(profile, ID).is_err());
        assert!(load_original(profile, ID).is_err());
        assert!(save(profile, ID, URL).is_err());
        assert!(prepare_protection(profile, ID, true).is_err());
        assert_eq!(fs::read_to_string(&legacy).unwrap(), origin);
        assert_eq!(fs::read_to_string(filename(profile, ID)).unwrap(), URL);
        assert!(
            !profile
                .directory()
                .join("browser-download-sources.sealed")
                .exists()
        );
        assert!(!browser::marker_path(profile.directory(), ID).exists());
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
        assert!(check_removal(profile, ID).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), URL);
        fs::remove_file(&path).unwrap();

        let socket = UnixListener::bind(&path).unwrap();
        assert!(load(profile, ID).is_err());
        assert!(save(profile, ID, URL).is_err());
        assert!(remove(profile, ID).is_err());
        assert!(check_removal(profile, ID).is_err());
        drop(socket);
        fs::remove_file(&path).unwrap();

        fs::write(&path, URL).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o644)).unwrap();
        assert!(load(profile, ID).is_err());
        assert!(check_removal(profile, ID).is_err());
    }
}
