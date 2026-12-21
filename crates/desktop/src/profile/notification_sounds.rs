//! Private notification sound settings and validated audio copies.
use radiance_desktop::resume::Profile;
use radiance_platform::fs as native_fs;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const FILE_NAME: &str = "notification-sounds";
const SLOTS: usize = 5;
const MAX_RECORD: u64 = 4096;
const MAX_WAV: u64 = 2 * 1024 * 1024;
const MAX_SECONDS: u32 = 5;
const MAX_NAME: usize = 96;
static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BundledSound {
    Crystal,
    Pulse,
}

impl BundledSound {
    pub(crate) const ALL: [Self; 2] = [Self::Crystal, Self::Pulse];

    const fn key(self) -> &'static str {
        match self {
            Self::Crystal => "crystal",
            Self::Pulse => "pulse",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Choice {
    #[default]
    Desktop,
    Silent,
    Bundled(BundledSound),
    Custom,
}

impl Choice {
    fn key(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Silent => "silent",
            Self::Bundled(sound) => sound.key(),
            Self::Custom => "custom",
        }
    }

    fn parse(key: &str) -> Option<Self> {
        Some(match key {
            "desktop" => Self::Desktop,
            "silent" => Self::Silent,
            "crystal" => Self::Bundled(BundledSound::Crystal),
            "pulse" => Self::Bundled(BundledSound::Pulse),
            "custom" => Self::Custom,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Custom {
    revision: u128,
    basename: String,
}

impl Custom {
    fn path(&self, profile: &Profile, slot: usize) -> PathBuf {
        profile.directory().join(format!(
            "notification-custom-{slot}-{:032x}.wav",
            self.revision
        ))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Slot {
    choice: Choice,
    custom: Option<Custom>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct NotificationSounds {
    slots: [Slot; SLOTS],
}

impl NotificationSounds {
    pub(crate) fn load(profile: &Profile) -> Self {
        match Self::load_record(profile) {
            Ok(sounds) => sounds,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            // An unreadable sound record must not turn a muted event back on.
            Err(_) => Self {
                slots: std::array::from_fn(|_| Slot {
                    choice: Choice::Silent,
                    custom: None,
                }),
            },
        }
    }

    fn load_record(profile: &Profile) -> io::Result<Self> {
        let raw = read_bounded(&profile.directory().join(FILE_NAME), MAX_RECORD, true)?;
        let text = std::str::from_utf8(&raw).map_err(|_| invalid_record())?;
        Self::parse(text).ok_or_else(invalid_record)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut rows = text.lines();
        if rows.next()? != "1" {
            return None;
        }
        let mut result = Self::default();
        for slot in &mut result.slots {
            let mut fields = rows.next()?.splitn(3, ' ');
            slot.choice = Choice::parse(fields.next()?)?;
            if let Some(revision) = fields.next() {
                let revision = (revision.len() == 32)
                    .then(|| u128::from_str_radix(revision, 16).ok())
                    .flatten()?;
                let basename = fields.next()?;
                if !valid_basename(basename) {
                    return None;
                }
                slot.custom = Some(Custom {
                    revision,
                    basename: basename.to_owned(),
                });
            }
            if slot.choice == Choice::Custom && slot.custom.is_none() {
                return None;
            }
        }
        rows.next().is_none().then_some(result)
    }

    pub(crate) fn save(&self, profile: &Profile) -> io::Result<()> {
        self.write_record(profile)?;
        native_fs::sync_directory(profile.directory())
    }

    fn write_record(&self, profile: &Profile) -> io::Result<()> {
        let mut data = Vec::with_capacity(256);
        writeln!(data, "1")?;
        for slot in &self.slots {
            match &slot.custom {
                Some(custom) => writeln!(
                    data,
                    "{} {:032x} {}",
                    slot.choice.key(),
                    custom.revision,
                    custom.basename
                )?,
                None if slot.choice == Choice::Custom => return Err(invalid_record()),
                None => writeln!(data, "{}", slot.choice.key())?,
            }
        }
        publish(profile, &profile.directory().join(FILE_NAME), &data, true)
    }

    pub(crate) fn get(&self, index: usize) -> Choice {
        self.slots[index].choice
    }

    pub(crate) fn set(&mut self, index: usize, choice: Choice) {
        self.slots[index].choice = choice;
    }

    pub(crate) fn custom_name(&self, index: usize) -> Option<&str> {
        self.slots[index]
            .custom
            .as_ref()
            .map(|custom| custom.basename.as_str())
    }

    pub(crate) fn custom_path(&self, profile: &Profile, index: usize) -> Option<PathBuf> {
        let path = self.slots[index].custom.as_ref()?.path(profile, index);
        let (mut file, info) = open_bounded(&path, MAX_WAV, true).ok()?;
        let mut header = [0; 44];
        file.read_exact(&mut header).ok()?;
        // Imported copies have an exact, canonical layout. Check that the
        // file still fits that layout before giving its path to the desktop.
        let length = u32::try_from(info.len()).ok()?;
        let data_length = length.checked_sub(44)?;
        (header[..4] == *b"RIFF"
            && header[4..8] == (length - 8).to_le_bytes()
            && header[8..16] == *b"WAVEfmt "
            && header[16..20] == 16u32.to_le_bytes()
            && header[36..40] == *b"data"
            && header[40..44] == data_length.to_le_bytes()
            && valid_pcm(&header[20..36], data_length as usize).is_some())
        .then_some(path)
    }

    /// Copy just the validated PCM, then switch the persisted slot to that copy.
    pub(crate) fn select_custom(
        &mut self,
        profile: &Profile,
        index: usize,
        source: &Path,
    ) -> io::Result<()> {
        if !source.is_absolute()
            || !source
                .extension()
                .is_some_and(|value| value.eq_ignore_ascii_case("wav"))
        {
            return Err(invalid_wav());
        }
        let basename = source
            .file_name()
            .ok_or_else(invalid_wav)?
            .to_string_lossy()
            .chars()
            .filter(|c| visible_basename_char(*c))
            .take(MAX_NAME)
            .collect::<String>();
        let basename = basename.trim();
        let basename = if basename.is_empty() {
            "sound.wav"
        } else {
            basename
        };
        let data = canonical_wav(&read_bounded(source, MAX_WAV, false)?)?;
        let (custom, path) = loop {
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?;
            let custom = Custom {
                revision: time
                    .as_nanos()
                    .wrapping_add(u128::from(SERIAL.fetch_add(1, Ordering::Relaxed))),
                basename: basename.to_owned(),
            };
            let path = custom.path(profile, index);
            match publish(profile, &path, &data, false) {
                Ok(()) => break (custom, path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let old = self.slots[index]
            .custom
            .as_ref()
            .map(|custom| custom.path(profile, index));
        let mut next = self.clone();
        next.slots[index] = Slot {
            choice: Choice::Custom,
            custom: Some(custom),
        };
        // The copy must be durable before publishing a record that names it.
        if let Err(error) =
            native_fs::sync_directory(profile.directory()).and_then(|()| next.write_record(profile))
        {
            let _ = fs::remove_file(&path);
            let _ = native_fs::sync_directory(profile.directory());
            return Err(error);
        }
        *self = next;
        // The record is already visible. On a sync error keep both revisions
        // so it can still resolve either record after recovery.
        native_fs::sync_directory(profile.directory())?;
        if let Some(old) = old
            && fs::symlink_metadata(&old).is_ok_and(|info| {
                info.is_file() && native_fs::is_private(&info) && native_fs::link_count(&info) == 1
            })
        {
            let _ = fs::remove_file(old);
        }
        Ok(())
    }
}

/// Materialize the bundled, in-process sound where the desktop can read it.
pub(crate) fn bundled_path(
    profile: &Profile,
    index: usize,
    sound: BundledSound,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    if index >= SLOTS {
        return Err(invalid_wav());
    }
    let path = profile
        .directory()
        .join(format!("notification-{}-{index}.wav", sound.key()));
    let normalized = canonical_wav(bytes)?;
    if read_bounded(&path, MAX_WAV, true).is_ok_and(|current| current == normalized) {
        return Ok(path);
    }
    publish(profile, &path, &normalized, true)?;
    native_fs::sync_directory(profile.directory())?;
    Ok(path)
}

fn valid_basename(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_NAME && name.chars().all(visible_basename_char)
}

fn visible_basename_char(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '/' | '\\'
                | '\u{061c}'
                | '\u{200e}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

fn invalid_wav() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unsupported notification WAV")
}

fn invalid_record() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid sound preferences")
}

fn valid_file(info: &Metadata, limit: u64, private: bool) -> bool {
    info.is_file()
        && (1..=limit).contains(&info.len())
        && (!private || (native_fs::is_private(info) && native_fs::link_count(info) == 1))
}

fn open_bounded(path: &Path, limit: u64, private: bool) -> io::Result<(File, Metadata)> {
    let expected = fs::symlink_metadata(path)?;
    if !valid_file(&expected, limit, private) {
        return Err(invalid_record());
    }
    let file = native_fs::open_regular_readonly(path)?;
    let actual = file.metadata()?;
    if !valid_file(&actual, limit, private) || !native_fs::same_file(&expected, &actual) {
        return Err(invalid_record());
    }
    Ok((file, actual))
}

fn read_bounded(path: &Path, limit: u64, private: bool) -> io::Result<Vec<u8>> {
    let (file, actual) = open_bounded(path, limit, private)?;
    let mut bytes = Vec::with_capacity(actual.len() as usize);
    (&file).take(limit + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() as u64 != actual.len()
        || native_fs::change_stamp(&actual) != native_fs::change_stamp(&after)
    {
        return Err(invalid_record());
    }
    Ok(bytes)
}

fn publish(profile: &Profile, path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let dir = profile.directory();
    let (temporary, mut file) = loop {
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let temporary = dir.join(format!(
            ".notification-sound-{}-{serial}",
            std::process::id()
        ));
        match native_fs::create_new_private(&temporary) {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| {
        if replace {
            fs::rename(&temporary, path)
        } else {
            fs::hard_link(&temporary, path)?;
            fs::remove_file(&temporary)
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn read_le<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..)?.get(..N)?.try_into().ok()
}

fn valid_pcm(format: &[u8], pcm_length: usize) -> Option<()> {
    let encoding = u16::from_le_bytes(read_le(format, 0)?);
    let channels = u16::from_le_bytes(read_le(format, 2)?);
    let frequency = u32::from_le_bytes(read_le(format, 4)?);
    let rate = u32::from_le_bytes(read_le(format, 8)?);
    let alignment = u16::from_le_bytes(read_le(format, 12)?);
    let depth = u16::from_le_bytes(read_le(format, 14)?);
    if encoding != 1
        || !(1..=2).contains(&channels)
        || !(8_000..=96_000).contains(&frequency)
        || depth != 16
        || alignment != channels * 2
        || rate != frequency * u32::from(alignment)
        || pcm_length == 0
        || !pcm_length.is_multiple_of(usize::from(alignment))
        || pcm_length > (rate * MAX_SECONDS) as usize
    {
        return None;
    }
    Some(())
}

/// Rewrap only 16-bit PCM in a minimal WAV; tags and arbitrary chunks are discarded.
fn canonical_wav(bytes: &[u8]) -> io::Result<Vec<u8>> {
    fn decode(bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.len() as u64 > MAX_WAV
            || bytes.get(..4)? != b"RIFF"
            || bytes.get(8..12)? != b"WAVE"
            || usize::try_from(u32::from_le_bytes(read_le(bytes, 4)?))
                .ok()?
                .checked_add(8)?
                != bytes.len()
        {
            return None;
        }
        let mut position = 12;
        let mut pcm = None;
        let mut format = None;
        while position < bytes.len() {
            let tag: [u8; 4] = read_le(bytes, position)?;
            let length = u32::from_le_bytes(read_le(bytes, position + 4)?) as usize;
            let start = position + 8;
            let end = start.checked_add(length)?;
            let chunk = bytes.get(start..end)?;
            position = end.checked_add(length % 2)?;
            if position > bytes.len() {
                return None;
            }
            match &tag {
                b"fmt " if format.is_none() => format = Some(chunk),
                b"data" if pcm.is_none() => pcm = Some(chunk),
                b"fmt " | b"data" => return None,
                _ => {}
            }
        }
        let format = format?;
        let pcm = pcm?;
        valid_pcm(format, pcm.len())?;
        let mut output = Vec::with_capacity(44 + pcm.len());
        output.extend_from_slice(b"RIFF");
        output.extend_from_slice(&((36 + pcm.len()) as u32).to_le_bytes());
        output.extend_from_slice(b"WAVEfmt ");
        output.extend_from_slice(&16u32.to_le_bytes());
        output.extend_from_slice(&format[..16]);
        output.extend_from_slice(b"data");
        output.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        output.extend_from_slice(pcm);
        Some(output)
    }
    decode(bytes).ok_or_else(invalid_wav)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture {
        root: PathBuf,
        profile: Profile,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "radiance-notification-sounds-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let profile = Profile::open(&root.join("profile")).unwrap();
            Self { root, profile }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn wav(frames: usize, sample: i16) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&((36 + frames * 2) as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&96_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&((frames * 2) as u32).to_le_bytes());
        for _ in 0..frames {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn sound_record_is_independent_private_and_malformed_records_are_silent() {
        let fixture = Fixture::new();
        let profile = &fixture.profile;
        let unrelated = profile.directory().join("categories");
        fs::write(&unrelated, b"unrelated settings").unwrap();
        let mut sounds = NotificationSounds::load(profile);
        assert_eq!(sounds.get(0), Choice::Desktop);
        sounds.set(0, Choice::Silent);
        sounds.set(3, Choice::Bundled(BundledSound::Crystal));
        sounds.set(1, Choice::Bundled(BundledSound::Pulse));
        sounds.save(profile).unwrap();
        assert_eq!(NotificationSounds::load(profile), sounds);
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated settings");
        let record = profile.directory().join(FILE_NAME);
        assert!(native_fs::is_private(&fs::metadata(&record).unwrap()));
        assert_eq!(
            fs::read_to_string(&record).unwrap(),
            "1\nsilent\npulse\ndesktop\ncrystal\ndesktop\n"
        );
        fs::write(&record, b"corrupted").unwrap();
        assert_eq!(NotificationSounds::load(profile).get(3), Choice::Silent);
    }

    #[test]
    fn imports_and_replaces_only_selected_events_without_persisting_source_paths() {
        let fixture = Fixture::new();
        let profile = &fixture.profile;
        let first = fixture.root.join("Small chime.WAV");
        let second = fixture.root.join("Other.wav");
        let wav_a = wav(50, 42);
        let wav_b = wav(30, 12);
        fs::write(&first, &wav_a).unwrap();
        fs::write(&second, &wav_b).unwrap();
        let mut sounds = NotificationSounds::default();
        sounds.select_custom(profile, 0, &first).unwrap();
        sounds.select_custom(profile, 4, &first).unwrap();
        assert_eq!(sounds.custom_name(0), Some("Small chime.WAV"));
        let initial = sounds.custom_path(profile, 0).unwrap();
        let unaffected = sounds.custom_path(profile, 4).unwrap();
        assert_ne!(initial, unaffected);
        sounds.select_custom(profile, 0, &second).unwrap();
        let new_path = sounds.custom_path(profile, 0).unwrap();
        assert_ne!(initial, new_path);
        assert!(!initial.exists());
        assert_eq!(fs::read(new_path).unwrap(), wav_b);
        assert_eq!(fs::read(unaffected).unwrap(), wav_a);
        assert_eq!(NotificationSounds::load(profile), sounds);
        let raw = fs::read_to_string(profile.directory().join(FILE_NAME)).unwrap();
        assert!(!raw.contains(fixture.root.to_str().unwrap()));
        sounds.set(0, Choice::Silent);
        sounds.save(profile).unwrap();
        assert_eq!(
            NotificationSounds::load(profile).custom_name(0),
            Some("Other.wav")
        );
        fs::remove_file(second).unwrap();
        assert!(sounds.custom_path(profile, 0).unwrap().exists());
    }

    #[test]
    fn rejects_damaged_private_copies_on_delivery_and_allows_replacement() {
        let fixture = Fixture::new();
        let source = fixture.root.join("sound.wav");
        let good = wav(42, 21);
        fs::write(&source, &good).unwrap();
        let mut sounds = NotificationSounds::default();
        sounds.select_custom(&fixture.profile, 0, &source).unwrap();
        let saved = sounds.custom_path(&fixture.profile, 0).unwrap();
        fs::write(&saved, &good[..good.len() - 2]).unwrap();
        assert!(sounds.custom_path(&fixture.profile, 0).is_none());
        let mut bad_format = good;
        bad_format[20..22].copy_from_slice(&3u16.to_le_bytes());
        fs::write(&saved, bad_format).unwrap();
        assert!(sounds.custom_path(&fixture.profile, 0).is_none());
        sounds.select_custom(&fixture.profile, 0, &source).unwrap();
        assert!(sounds.custom_path(&fixture.profile, 0).is_some());
        assert!(!saved.exists());
    }

    #[test]
    fn rejects_symlinks_and_rolls_back_new_copy_if_preferences_cannot_be_published() {
        let fixture = Fixture::new();
        let profile = &fixture.profile;
        let real = fixture.root.join("tone.wav");
        let link = fixture.root.join("linked.wav");
        fs::write(&real, wav(10, 21)).unwrap();
        symlink(&real, &link).unwrap();
        let mut sounds = NotificationSounds::load(profile);
        assert!(sounds.select_custom(profile, 0, &link).is_err());
        fs::create_dir(profile.directory().join(FILE_NAME)).unwrap();
        assert!(sounds.select_custom(profile, 0, &real).is_err());
        assert_eq!(sounds.get(0), Choice::Desktop);
        assert_eq!(fs::read_dir(profile.directory()).unwrap().count(), 1);
    }

    #[test]
    fn permits_bounded_pcm_and_discards_unsent_metadata() {
        let plain = wav(69, 13);
        let mut tagged = plain.clone();
        tagged.splice(36..36, *b"JUNK\x03\0\0\0abc\0");
        let total = (tagged.len() - 8) as u32;
        tagged[4..8].copy_from_slice(&total.to_le_bytes());
        assert_eq!(canonical_wav(&tagged).unwrap(), plain);
        let mut wrong_rate = plain.clone();
        wrong_rate[28..32].copy_from_slice(&420u32.to_le_bytes());
        assert!(canonical_wav(&wrong_rate).is_err());
        assert!(canonical_wav(&plain[..plain.len() - 1]).is_err());
        assert!(canonical_wav(&wav(48_000 * 5 + 1, 42)).is_err());
        assert!(canonical_wav(&wav(0, 42)).is_err());
    }

    #[test]
    fn approved_bundled_assets_are_distinct_and_already_canonical() {
        use crate::runtime::notifications::NotificationKind;

        let mut previous = Vec::new();
        for kind in NotificationKind::ALL {
            for family in BundledSound::ALL {
                let asset = kind.bundled_bytes(family).unwrap();
                assert_eq!(canonical_wav(asset).unwrap(), asset);
                assert!(
                    !previous.contains(&asset),
                    "{kind:?} {family:?} duplicates an earlier sound"
                );
                previous.push(asset);
            }
        }
    }

    #[test]
    fn materializes_bundled_audio_idempotently_in_private_profile() {
        let fixture = Fixture::new();
        let data = wav(42, 13);
        let path = bundled_path(&fixture.profile, 1, BundledSound::Crystal, &data).unwrap();
        assert_eq!(fs::read(&path).unwrap(), data);
        let old_metadata = fs::metadata(&path).unwrap();
        assert!(native_fs::is_private(&old_metadata));
        assert_eq!(
            bundled_path(&fixture.profile, 1, BundledSound::Crystal, &data).unwrap(),
            path
        );
        assert_eq!(path.file_name().unwrap(), "notification-crystal-1.wav");
        let pulse_data = wav(42, 23);
        let pulse = bundled_path(&fixture.profile, 1, BundledSound::Pulse, &pulse_data).unwrap();
        assert_eq!(pulse.file_name().unwrap(), "notification-pulse-1.wav");
        assert_eq!(fs::read(pulse).unwrap(), pulse_data);
        assert_eq!(fs::read(&path).unwrap(), data);
        assert!(native_fs::same_file(
            &old_metadata,
            &fs::metadata(&path).unwrap()
        ));
    }
}
