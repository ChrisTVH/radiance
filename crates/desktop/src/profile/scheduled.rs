//! Private, bounded queue for immediate, one-shot and recurring downloads.

mod codec;

use radiance_platform::{browser_storage, fs as native_fs};
use std::{
    collections::HashSet,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use radiance_desktop::resume::Profile;

use crate::app::schedule_time::Recurrence;

use super::{formats::Category, history::MAX_DESCRIPTION_BYTES, sources};

const NAME: &str = "scheduled-downloads";
const V1: &str = "1\n";
const V2: &str = "2\n";
const V3: &str = "3\n";
const V4: &str = "4\n";
const PURPOSE: &str = "radiance.browser-download-queue.v1";
const MAX_ORIGIN: usize = 64 * 1024;
const MAX_BASENAME: usize = 255;
const MAX_PATH: usize = 4096;
const MAX_HEADER: usize = 128;
const MAX_URL: usize = 64 * 1024;
pub(crate) const MAX_SCHEDULED: usize = 128;
const MAX_RECORD: usize = V3.len()
    + MAX_SCHEDULED
        * (MAX_HEADER
            + 2
            + MAX_URL
            + MAX_PATH
            + MAX_DESCRIPTION_BYTES
            + 2 * MAX_BASENAME
            + MAX_ORIGIN);
static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scheduled {
    pub id: u64,
    pub when: u64,
    pub recurrence: Recurrence,
    pub url: String,
    pub destination: String,
    pub description: String,
    pub category: Option<Category>,
    pub configured_destination: bool,
    pub launched: bool,
    // None: untried; Some(None): checked; Some(Some(name)): verified basename.
    pub name_probe: Option<Option<String>>,
    pub browser: Option<BrowserSource>,
}

/// Only non-credential browser metadata may survive a restart. Lightweight
/// builds retain the bounded landing-page record without interpreting it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BrowserSource {
    pub filename: String,
    pub origin: Option<String>,
}

impl BrowserSource {
    fn valid(&self) -> bool {
        valid_basename(&self.filename)
            && self.origin.as_deref().is_none_or(|origin| {
                let bounded = !origin.is_empty()
                    && origin.len() <= MAX_ORIGIN
                    && !origin.chars().any(char::is_control);
                #[cfg(all(feature = "browser", target_os = "linux"))]
                let bounded = bounded
                    && serde_json::from_str::<radiance_desktop::browser_bridge::BrowserOrigin>(
                        origin,
                    )
                    .is_ok_and(|value| value.valid());
                bounded
            })
    }
}

/// Keep this handle for the scheduler's lifetime. The file stays in place
/// when the app exits so every instance locks the same inode.
#[derive(Debug)]
pub(crate) struct Owner(File);

impl Drop for Owner {
    fn drop(&mut self) {
        // A concurrent fork can retain the open file description until exec,
        // even with close-on-exec. Release the lock when the scheduler ends.
        let _ = self.0.unlock();
    }
}

pub(crate) fn acquire_owner(profile: &Profile) -> io::Result<Owner> {
    let path = profile.directory().join(".scheduled-owner");
    let private = |info: &Metadata| {
        info.is_file()
            && native_fs::unix_mode(info) & 0o7777 == 0o600
            && native_fs::link_count(info) == 1
            && info.len() == 0
    };
    let file = match native_fs::create_new_private(&path) {
        Ok(file) => {
            native_fs::set_private_file_permissions(&file)?;
            file
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let before = fs::symlink_metadata(&path)?;
            if !private(&before) {
                return Err(invalid());
            }
            let file = OpenOptions::new().write(true).open(&path)?;
            let after = file.metadata()?;
            if !native_fs::same_file(&before, &after) {
                return Err(invalid());
            }
            file
        }
        Err(error) => return Err(error),
    };
    if !private(&file.metadata()?) {
        return Err(invalid());
    }
    file.try_lock()?;
    Ok(Owner(file))
}

pub(crate) fn load(profile: &Profile) -> io::Result<Vec<Scheduled>> {
    let directory = native_fs::open_directory(profile.directory())?;
    directory.lock_shared()?;
    read(&profile.directory().join(NAME)).map(|(jobs, _)| jobs)
}

/// Publish only if the on-disk queue still matches the caller's previous view.
/// Two app instances cannot both claim the same pending row before launching it.
pub(crate) fn save(
    profile: &Profile,
    expected: &[Scheduled],
    next: &[Scheduled],
) -> io::Result<()> {
    if !valid(next) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid download schedule",
        ));
    }
    let dir = profile.directory();
    let directory = native_fs::open_directory(dir)?;
    directory.lock()?;
    let destination = dir.join(NAME);
    let (current, previous) = read(&destination)?;
    if current != expected {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "download schedule changed",
        ));
    }
    if expected == next {
        return Ok(());
    }

    let (mut file, temporary) = loop {
        let nonce = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            ".scheduled-downloads-{}-{nonce}",
            std::process::id()
        ));
        match native_fs::create_new_private(&path) {
            Ok(file) => break (file, path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        native_fs::set_private_file_permissions(&file)?;
        let protected = next.iter().any(|job| job.browser.is_some());
        let encoded = codec::encode(next, protected)?;
        if protected {
            let ciphertext = browser_storage::seal_record(PURPOSE, previous.as_deref(), &encoded)?;
            file.write_all(V4.as_bytes())?;
            file.write_all(&ciphertext)?;
        } else {
            file.write_all(&encoded)?;
        }
        file.sync_all()?;
        fs::rename(&temporary, &destination)?;
        native_fs::sync_directory_handle(&directory)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid download schedule record",
    )
}

fn read(path: &Path) -> io::Result<(Vec<Scheduled>, Option<Vec<u8>>)> {
    let limit = MAX_RECORD as u64 + V4.len() as u64 + browser_storage::OVERHEAD;
    let private = |info: &Metadata| {
        info.is_file()
            && native_fs::unix_mode(info) & 0o7777 == 0o600
            && native_fs::link_count(info) == 1
            && info.len() <= limit
    };
    let before = match fs::symlink_metadata(path) {
        Ok(info) if private(&info) => info,
        Ok(_) => return Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        Err(error) => return Err(error),
    };
    let file = File::open(path)?;
    let after = file.metadata()?;
    if !private(&after) || !native_fs::same_file(&before, &after) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    if bytes.starts_with(V4.as_bytes()) {
        let ciphertext = bytes.split_off(V4.len());
        let clear = browser_storage::open_record(PURPOSE, &ciphertext)?;
        let text = std::str::from_utf8(&clear).map_err(|_| invalid())?;
        let jobs = codec::decode(text, true).ok_or_else(invalid)?;
        Ok((jobs, Some(ciphertext)))
    } else {
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
        Ok((codec::decode(text, false).ok_or_else(invalid)?, None))
    }
}

fn valid(queue: &[Scheduled]) -> bool {
    let mut ids = HashSet::new();
    queue.len() <= MAX_SCHEDULED
        && queue.iter().all(|entry| {
            entry.id != 0
                && ids.insert(entry.id)
                && (entry.recurrence == Recurrence::Once
                    || (entry.when != 0 && entry.configured_destination))
                && i64::try_from(entry.when)
                    .ok()
                    .and_then(chrono::DateTime::from_timestamp_secs)
                    .is_some()
                && entry.browser.as_ref().is_none_or(BrowserSource::valid)
                && entry.url.len() <= MAX_URL
                && sources::valid_url(&entry.url)
                && entry.destination.len() <= MAX_PATH
                && !entry.destination.chars().any(char::is_control)
                && Path::new(&entry.destination).is_absolute()
                && entry.description.len() <= MAX_DESCRIPTION_BYTES
                && entry
                    .name_probe
                    .as_ref()
                    .and_then(Option::as_deref)
                    .is_none_or(valid_basename)
        })
}

fn valid_basename(name: &str) -> bool {
    // Apply the same basename constraints as the HTTP filename extractor
    // before trusting this persisted server-provided value.
    !name.is_empty()
        && name.trim() == name
        && !name.starts_with('.')
        && name.len() <= MAX_BASENAME
        && !matches!(name, "~" | "|")
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '/' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    struct Fixture(Profile);
    impl Fixture {
        fn new() -> Self {
            let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "radiance-scheduled-downloads-{}-{seq}",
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

    fn sample() -> Scheduled {
        Scheduled {
            id: 8,
            when: 1893456000,
            recurrence: Recurrence::Once,
            url: "https://example.test/zip?q=token%20here".into(),
            destination: "/tmp/Próxima descarga/".into(),
            description: "Hola\nSegunda línea.".into(),
            category: Some(Category::Archive),
            configured_destination: true,
            launched: false,
            name_probe: None,
            browser: None,
        }
    }

    #[test]
    fn owner_lock_is_exclusive_and_released_even_if_a_descriptor_is_retained() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let owner = acquire_owner(profile).unwrap();
        // A duplicate models the shared open file description of a pre-exec child.
        let retained = owner.0.try_clone().unwrap();
        assert_eq!(
            acquire_owner(profile).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(owner);
        let next = acquire_owner(profile).unwrap();
        drop(retained);
        assert_eq!(
            acquire_owner(profile).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(next);
        assert!(acquire_owner(profile).is_ok());
    }

    #[test]
    fn roundtrips_exact_fields_and_durably_claims_pending_row_once() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let pending = [sample()];
        assert!(load(profile).unwrap().is_empty());
        save(profile, &[], &pending).unwrap();
        assert_eq!(
            profile.directory().join(NAME).metadata().unwrap().mode() & 0o777,
            0o600
        );
        let old = load(profile).unwrap();
        assert!(old == pending);
        let mut claimed = old.clone();
        claimed[0].launched = true;
        save(profile, &old, &claimed).unwrap();
        assert!(load(profile).unwrap() == claimed);
        assert_eq!(
            save(profile, &old, &claimed).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        save(profile, &claimed, &[]).unwrap();
        assert!(load(profile).unwrap().is_empty());
    }

    #[test]
    fn loads_v1_as_untried_and_roundtrips_v3_probe_states() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let path = profile.directory().join(NAME);
        let old = sample();
        // Create the private file with the canonical v1 framing.
        save(profile, &[], std::slice::from_ref(&old)).unwrap();
        let v1 = format!(
            "{V1}{} {} 0 1 0 {} {} {}\n{}{}{}\n",
            old.id,
            old.when,
            old.url.len(),
            old.destination.len(),
            old.description.len(),
            old.url,
            old.destination,
            old.description
        );
        fs::write(&path, v1).unwrap();
        let mut expected = load(profile).unwrap();
        assert!(expected == [old]);
        for probe in [Some(None), Some(Some("Álbum.zip".into())), None] {
            let mut next = expected.clone();
            next[0].name_probe = probe;
            save(profile, &expected, &next).unwrap();
            assert!(fs::read_to_string(&path).unwrap().starts_with(V3));
            assert!(load(profile).unwrap() == next);
            expected = next;
        }
    }

    #[test]
    fn migrates_v2_and_persists_mixed_queue_without_losing_probe_state() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let path = profile.directory().join(NAME);
        let mut legacy = sample();
        let pending = [legacy.clone()];
        save(profile, &[], &pending).unwrap();

        let name = "Álbum.zip";
        let v2 = format!(
            "{V2}{} {} 0 1 0 {} {} {} {}\n{}{}{}{name}\n",
            legacy.id,
            legacy.when,
            legacy.url.len(),
            legacy.destination.len(),
            legacy.description.len(),
            name.len(),
            legacy.url,
            legacy.destination,
            legacy.description
        );
        fs::write(&path, v2).unwrap();
        legacy.name_probe = Some(Some(name.into()));
        let loaded = load(profile).unwrap();
        assert!(loaded == [legacy.clone()]);

        let mut queued = sample();
        queued.id += 1;
        queued.when = 0;
        let mut daily = legacy.clone();
        daily.recurrence = Recurrence::Daily;
        let mut weekly = legacy;
        weekly.id += 2;
        weekly.recurrence = Recurrence::Weekly;
        let mixed = [queued, daily, weekly];
        save(profile, &loaded, &mixed).unwrap();
        assert!(load(profile).unwrap() == mixed);

        let mut invalid = mixed.clone();
        invalid[0].recurrence = Recurrence::Daily;
        assert_eq!(
            save(profile, &mixed, &invalid).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(load(profile).unwrap() == mixed);
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn browser_queue_is_authenticated_before_downgrading_to_an_ordinary_queue() {
        crate::test_keyring::assert_isolated();
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let path = profile.directory().join(NAME);
        let ordinary = sample();
        let mut browser = sample();
        browser.id += 1;
        browser.browser = Some(BrowserSource {
            filename: "private.zip".into(),
            origin: None,
        });
        browser.url = "https://example.test/secret?signature=synthetic-token".into();
        let queue = [ordinary.clone(), browser.clone()];
        save(profile, &[], &queue).unwrap();
        let sealed = fs::read(&path).unwrap();
        assert!(sealed.starts_with(V4.as_bytes()));
        for private in [browser.url.as_bytes(), b"private.zip".as_slice()] {
            assert!(
                !sealed
                    .windows(private.len())
                    .any(|window| window == private)
            );
        }
        assert!(load(profile).unwrap() == queue);
        let mut missing = sealed.clone();
        missing[V4.len() + 8..V4.len() + 24].fill(0);
        fs::write(&path, &missing).unwrap();
        assert!(load(profile).is_err());
        assert!(save(profile, &queue, std::slice::from_ref(&ordinary)).is_err());
        assert_eq!(fs::read(&path).unwrap(), missing);
        fs::write(&path, &sealed).unwrap();
        save(profile, &queue, std::slice::from_ref(&ordinary)).unwrap();
        let plain = fs::read_to_string(path).unwrap();
        assert!(plain.starts_with(V3));
        assert!(!plain.contains("synthetic-token"));
        assert!(load(profile).unwrap() == [ordinary]);
    }

    #[test]
    fn recurring_downloads_require_a_folder_destination() {
        let mut job = sample();
        job.recurrence = Recurrence::Weekly;
        job.configured_destination = false;
        assert!(!valid(&[job]));
    }

    #[test]
    fn rejects_unusable_basenames_without_changing_the_queue() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let pending = [sample()];
        save(profile, &[], &pending).unwrap();
        let oversized = "á".repeat(MAX_BASENAME / 2 + 1);
        for name in [
            "",
            ".",
            "..",
            "two/parts",
            "two\\parts",
            "one\ntwo",
            &oversized,
        ] {
            let mut next = pending.clone();
            next[0].name_probe = Some(Some(name.into()));
            assert_eq!(
                save(profile, &pending, &next).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(load(profile).unwrap() == pending);
        }
    }

    #[test]
    fn rejects_invalid_updates_without_losing_pending_queue() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let pending = [sample()];
        save(profile, &[], &pending).unwrap();
        let mut bad = sample();
        bad.url = "file:///tmp/no-network".into();
        let mut relative = sample();
        relative.destination = "relative/".into();
        let duplicate = vec![sample(), sample()];
        let mut distant = sample();
        distant.when = u64::MAX;
        for next in [vec![bad], vec![relative], duplicate, vec![distant]] {
            assert_eq!(
                save(profile, &pending, &next).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(load(profile).unwrap() == pending);
        }
    }

    #[test]
    fn bounded_fields_require_valid_utf8_boundaries() {
        assert_eq!(codec::take_field("áZ", "2", 2), Some(("á", "Z")));
        assert!(codec::take_field("áZ", "1", 3).is_none());
        assert!(codec::take_field("áZ", "2", 1).is_none());
        assert!(codec::take_field("áZ", "4", 4).is_none());
    }

    #[test]
    fn refuses_nonprivate_or_corrupt_queue_and_does_not_replace_it() {
        let fixture = Fixture::new();
        let profile = &fixture.0;
        let path = profile.directory().join(NAME);
        let target = profile.directory().join("other");
        fs::write(&target, "intact").unwrap();
        symlink(&target, &path).unwrap();
        assert!(load(profile).is_err());
        assert!(save(profile, &[], &[sample()]).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "intact");
        fs::remove_file(&path).unwrap();
        save(profile, &[], &[sample()]).unwrap();
        fs::write(&path, "1\n8 4 0 0 0 999 4 1\n").unwrap();
        assert_eq!(
            load(profile).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            save(profile, &[], &[sample()]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
