//! Private references to site credentials. Passwords are held only by the
//! session or the system keyring, never by this profile record.

use std::{
    collections::HashSet,
    fs::{self, File, Metadata, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use radiance_desktop::resume::Profile;
use radiance_http::BasicChallenge;

const FILE: &str = "site-rules";
const VERSION: &str = "1\n";
const MAX_ROWS: usize = 128;
const MAX_ORIGIN: usize = 512;
const MAX_DIRECTORY: usize = 4096;
const MAX_REALM: usize = 1024;
const MAX_USERNAME: usize = 512;
const MAX_RECORD: u64 = 1024 * 1024;
static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct SiteRule {
    pub id: String,
    pub origin: String,
    pub realm: String,
    pub directory: String,
    pub username: String,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid site rule record")
}

fn field(value: &str, limit: usize) -> bool {
    value.len() <= limit && !value.chars().any(char::is_control)
}

fn valid_scope(rule: &SiteRule) -> bool {
    field(&rule.origin, MAX_ORIGIN)
        && rule.directory.starts_with('/')
        && rule.directory.ends_with('/')
        && !rule.directory.contains(['?', '#'])
        && field(&rule.directory, MAX_DIRECTORY)
        && field(&rule.realm, MAX_REALM)
        && BasicChallenge::from_https_request(
            &format!("{}{}", rule.origin, rule.directory),
            &rule.realm,
        )
        .is_some_and(|scope| scope.origin() == rule.origin && scope.directory() == rule.directory)
}

fn valid(rules: &[SiteRule]) -> bool {
    let mut ids = HashSet::new();
    let mut scopes = HashSet::new();
    rules.len() <= MAX_ROWS
        && rules.iter().all(|rule| {
            !rule.id.is_empty()
                && rule.id.len() <= 128
                && rule
                    .id
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
                && ids.insert(&rule.id)
                && valid_scope(rule)
                && !rule.username.is_empty()
                && !rule.username.contains(':')
                && field(&rule.username, MAX_USERNAME)
                && scopes.insert((&rule.origin, &rule.realm, &rule.directory))
        })
}

fn open_private_directory(path: &Path) -> io::Result<File> {
    let private = |meta: &Metadata| meta.is_dir() && meta.permissions().mode() & 0o077 == 0;
    let before = fs::symlink_metadata(path)?;
    if !private(&before) {
        return Err(invalid());
    }
    let directory = File::open(path)?;
    let after = directory.metadata()?;
    if !private(&after) || (before.dev(), before.ino()) != (after.dev(), after.ino()) {
        return Err(invalid());
    }
    Ok(directory)
}

pub(crate) fn load(profile: &Profile) -> io::Result<Vec<SiteRule>> {
    let path = profile.directory();
    let dir = open_private_directory(path)?;
    dir.lock_shared()?;
    read(path, &dir)
}

fn read(dir: &Path, directory: &File) -> io::Result<Vec<SiteRule>> {
    let path = dir.join(FILE);
    let owner = directory.metadata()?.uid();
    let private = |meta: &Metadata| {
        meta.is_file()
            && meta.uid() == owner
            && meta.permissions().mode() & 0o7777 == 0o600
            && meta.nlink() == 1
            && meta.len() <= MAX_RECORD
    };
    let before = match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(meta) if private(&meta) => meta,
        Ok(_) => return Err(invalid()),
        Err(error) => return Err(error),
    };
    let file = File::open(&path)?;
    let after = file.metadata()?;
    if !private(&after) || (before.dev(), before.ino()) != (after.dev(), after.ino()) {
        return Err(invalid());
    }
    let mut text = String::new();
    file.take(MAX_RECORD + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_RECORD {
        return Err(invalid());
    }
    decode(&text).ok_or_else(invalid)
}

fn decode(text: &str) -> Option<Vec<SiteRule>> {
    if !text.ends_with('\n') {
        return None;
    }
    let mut lines = text.strip_prefix(VERSION)?.split_terminator('\n');
    let mut rules = Vec::new();
    while let Some(id) = lines.next() {
        if rules.len() == MAX_ROWS {
            return None;
        }
        rules.push(SiteRule {
            id: id.into(),
            origin: lines.next()?.into(),
            realm: lines.next()?.into(),
            directory: lines.next()?.into(),
            username: lines.next()?.into(),
        });
    }
    valid(&rules).then_some(rules)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveOutcome {
    Durable,
    VisibleOnly,
}

pub(crate) fn save(
    profile: &Profile,
    expected: &[SiteRule],
    next: &[SiteRule],
) -> io::Result<SaveOutcome> {
    if !valid(next) {
        return Err(invalid());
    }
    let path = profile.directory();
    let dir = open_private_directory(path)?;
    dir.lock()?;
    if read(path, &dir)? != expected {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "site rules changed",
        ));
    }
    if expected == next {
        return dir.sync_all().map(|()| SaveOutcome::Durable);
    }
    let (mut temp, staged) = loop {
        let count = SERIAL.fetch_add(1, Ordering::Relaxed);
        let staged = path.join(format!(".site-rules-{}-{count}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staged)
        {
            Ok(file) => break (file, staged),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        temp.set_permissions(Permissions::from_mode(0o600))?;
        temp.write_all(VERSION.as_bytes())?;
        for rule in next {
            writeln!(
                temp,
                "{}\n{}\n{}\n{}\n{}",
                rule.id, rule.origin, rule.realm, rule.directory, rule.username
            )?;
        }
        temp.sync_all()?;
        publish(&staged, &path.join(FILE), || dir.sync_all())
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

fn publish(
    staged: &Path,
    path: &Path,
    sync_directory: impl FnOnce() -> io::Result<()>,
) -> io::Result<SaveOutcome> {
    fs::rename(staged, path)?;
    // Once the reference is visible, rolling back by deleting the new
    // keyring item would leave the published rule broken. A sync failure is
    // not a failure to publish; callers should also retain the prior item.
    Ok(match sync_directory() {
        Ok(()) => SaveOutcome::Durable,
        Err(_) => SaveOutcome::VisibleOnly,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn profile(test: &str) -> (Profile, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("radiance-site-rules-{}-{test}", std::process::id()));
        (Profile::open(&root).unwrap(), root)
    }

    #[test]
    fn saves_private_metadata_and_rejects_stale_or_invalid_changes() {
        let (profile, root) = profile("metadata");
        let rule = SiteRule {
            id: "fixture-ref".into(),
            origin: "https://example.test".into(),
            realm: "Mi cuenta".into(),
            directory: "/files/".into(),
            username: "sample".into(),
        };
        save(&profile, &[], std::slice::from_ref(&rule)).unwrap();
        assert!(load(&profile).unwrap() == [rule.clone()]);
        assert_eq!(
            root.join(FILE).metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            decode("1\nother\nhttps://example.test\nRealm\n/files/\nwhat\n")
                .expect("canonical metadata")
                .len(),
            1
        );
        assert!(decode("1\nother\nhttps://example.test\nRealm\n/files/\ntruncated").is_none());
        assert!(decode("1\nother\nhttps://example.test\nRealm\n/files/\nwith\r\n").is_none());
        for (origin, directory) in [
            ("https://EXAMPLE.test", "/files/"),
            ("https://example.test:443", "/files/"),
            ("https://person@example.test", "/files/"),
            ("https://example.test/trailing", "/files/"),
            ("http://example.test", "/files/"),
            ("https://example.test", "/files/../"),
            ("https://example.test", "/files%2fprivate/"),
            ("https://example.test", "/files/%25/"),
        ] {
            let mut invalid = rule.clone();
            invalid.origin = origin.into();
            invalid.directory = directory.into();
            assert!(!valid(&[invalid]));
        }
        assert_eq!(
            save(&profile, &[], &[]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut invalid = rule.clone();
        invalid.origin = "http://example.test".into();
        assert_eq!(
            save(&profile, std::slice::from_ref(&rule), &[invalid])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        let path = root.join(FILE);
        fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            load(&profile).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        save(&profile, &[rule], &[]).unwrap();
        assert!(load(&profile).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_links_and_profile_permissions_changed_after_open() {
        let (profile, root) = profile("links");
        let fixture = root.join("fixture");
        fs::write(&fixture, VERSION).unwrap();
        fs::set_permissions(&fixture, Permissions::from_mode(0o600)).unwrap();
        let path = root.join(FILE);

        symlink(&fixture, &path).unwrap();
        assert_eq!(
            load(&profile).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_file(&path).unwrap();

        fs::hard_link(&fixture, &path).unwrap();
        assert_eq!(
            load(&profile).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_file(&path).unwrap();

        fs::set_permissions(&root, Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            load(&profile).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            save(&profile, &[], &[]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn failed_directory_sync_does_not_report_a_visible_rename_as_unpublished() {
        let (_, root) = profile("sync");
        let staged = root.join("staged");
        let destination = root.join("destination");
        fs::write(&staged, "new reference").unwrap();
        let outcome = publish(&staged, &destination, || {
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
        assert_eq!(outcome, SaveOutcome::VisibleOnly);
        assert_eq!(fs::read_to_string(&destination).unwrap(), "new reference");
        assert!(
            publish(&staged, &destination, || panic!(
                "rename must succeed first"
            ))
            .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }
}
