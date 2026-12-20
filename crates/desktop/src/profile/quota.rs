//! Private fixed-window quota accounting retained between launches.
use radiance_desktop::{ConnectionControl, QuotaSnapshot, resume::Profile};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

const NAME: &str = "connection-usage";
const INTERVAL: Duration = Duration::from_secs(2);
static SERIAL: AtomicU64 = AtomicU64::new(0);
static WRITING: Mutex<()> = Mutex::new(());

pub(crate) fn load(profile: &Profile) -> Option<QuotaSnapshot> {
    let path = profile.directory().join(NAME);
    let before = fs::symlink_metadata(&path).ok()?;
    let private = |info: &fs::Metadata| {
        info.is_file()
            && info.permissions().mode() & 0o077 == 0
            && info.nlink() == 1
            && info.len() <= 128
    };
    if !private(&before) {
        return None;
    }
    let file = File::open(path).ok()?;
    let info = file.metadata().ok()?;
    if !private(&info) || (before.dev(), before.ino()) != (info.dev(), info.ino()) {
        return None;
    }
    let mut raw = String::new();
    file.take(129).read_to_string(&mut raw).ok()?;
    if raw.len() > 128 {
        return None;
    }
    let mut fields = raw.lines();
    if fields.next()? != "1" {
        return None;
    }
    let seconds = fields.next()?.parse::<u64>().ok()?;
    let nanos = fields.next()?.parse::<u32>().ok()?;
    if nanos >= 1_000_000_000 {
        return None;
    }
    let started_at = SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))?;
    let bytes = fields.next()?.parse::<u64>().ok()?;
    let warned = match fields.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    fields.next().is_none().then_some(QuotaSnapshot {
        started_at,
        bytes,
        warned,
    })
}

fn write(profile: &Profile, snapshot: &QuotaSnapshot) -> io::Result<()> {
    let timestamp = snapshot
        .started_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let dir = profile.directory();
    let (mut file, temp) = loop {
        let temp = dir.join(format!(
            ".connection-usage-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
        {
            Ok(file) => break (file, temp),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        writeln!(
            file,
            "1\n{}\n{}\n{}\n{}",
            timestamp.as_secs(),
            timestamp.subsec_nanos(),
            snapshot.bytes,
            u8::from(snapshot.warned)
        )?;
        file.sync_all()?;
        fs::rename(&temp, dir.join(NAME))?;
        File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(crate) struct Writer<'a> {
    profile: Option<&'a Profile>,
    last_check: Option<Instant>,
    saved: Option<(SystemTime, u64, bool)>,
}

impl<'a> Writer<'a> {
    pub(crate) fn new(profile: Option<&'a Profile>) -> Self {
        Self {
            profile,
            last_check: None,
            saved: None,
        }
    }

    pub(crate) fn update(&mut self, control: &ConnectionControl, now: Instant, force: bool) {
        let Some(profile) = self.profile else { return };
        if !force
            && self
                .last_check
                .is_some_and(|last| now.saturating_duration_since(last) < INTERVAL)
        {
            return;
        }
        self.last_check = Some(now);
        // Take the live snapshot only after acquiring the writer lock. A worker
        // finishing beside a new attempt must not write an older snapshot last.
        let _guard = WRITING.lock().unwrap_or_else(|error| error.into_inner());
        let Some(snapshot) = control.quota_snapshot() else {
            return;
        };
        let key = (snapshot.started_at, snapshot.bytes, snapshot.warned);
        if self.saved != Some(key) && write(profile, &snapshot).is_ok() {
            self.saved = Some(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_usage_round_trips_and_invalid_records_are_ignored() {
        let root = std::env::temp_dir().join(format!("radiance-quota-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        assert!(load(&profile).is_none());
        let started_at = SystemTime::UNIX_EPOCH + Duration::new(1234, 789);
        let sample = QuotaSnapshot {
            started_at,
            bytes: 42_000,
            warned: true,
        };
        write(&profile, &sample).unwrap();
        let loaded = load(&profile).unwrap();
        assert_eq!(
            (loaded.started_at, loaded.bytes, loaded.warned),
            (started_at, 42_000, true)
        );
        fs::write(profile.directory().join(NAME), "1\n1\n1000000000\n5\n1\n").unwrap();
        assert!(load(&profile).is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
