//! Independent, bounded storage for explicit keyboard binding overrides.
use radiance_browser::{ShortcutOverrides, ShortcutSet};
use radiance_desktop::resume::Profile;
use radiance_platform::fs as native_fs;
use std::{
    fs,
    io::{self, Read},
};

pub(super) const FILE_NAME: &str = "browser-shortcuts";
const MAX_RECORD: u64 = 65_536;

#[derive(PartialEq, Eq)]
struct Snapshot {
    raw: String,
    identity: native_fs::FileIdentity,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid browser shortcut record",
    )
}

fn snapshot(profile: &Profile) -> io::Result<Option<Snapshot>> {
    let directory = fs::symlink_metadata(profile.directory())?;
    if !directory.is_dir() || !native_fs::is_private(&directory) {
        return Err(invalid());
    }
    let path = profile.directory().join(FILE_NAME);
    let valid = |meta: &fs::Metadata| {
        meta.is_file()
            && native_fs::is_private(meta)
            && match native_fs::link_count(meta) {
                1 => true,
                // First publication is a no-replace link followed by removal
                // of the stage. A crash between them leaves both names; never
                // accept an additional link to an unrelated file.
                2 => native_fs::FileIdentity::from_metadata(meta).matches(
                    &profile
                        .directory()
                        .join(".radiance-browser-shortcuts-stage-v1.tmp"),
                ),
                _ => false,
            }
            && native_fs::owner_id(meta) == native_fs::owner_id(&directory)
            && meta.len() <= MAX_RECORD
    };
    let before = match fs::symlink_metadata(&path) {
        Ok(meta) if valid(&meta) => meta,
        Ok(_) => return Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut file = native_fs::open_regular_readonly(&path)?;
    let opened = file.metadata()?;
    if !valid(&opened) || !native_fs::same_file(&before, &opened) {
        return Err(invalid());
    }
    let mut raw = String::new();
    (&mut file).take(MAX_RECORD + 1).read_to_string(&mut raw)?;
    let after = file.metadata()?;
    let identity = native_fs::FileIdentity::from_metadata(&after);
    if raw.len() as u64 > MAX_RECORD
        || !valid(&after)
        || native_fs::change_stamp(&after) != native_fs::change_stamp(&opened)
        || !identity.matches(&path)
    {
        return Err(invalid());
    }
    Ok(Some(Snapshot { raw, identity }))
}

pub(super) fn load(profile: &Profile) -> io::Result<Option<ShortcutOverrides>> {
    snapshot(profile)?
        .map(|record| ShortcutOverrides::parse(&record.raw).ok_or_else(invalid))
        .transpose()
}

pub(super) fn legacy_field(raw: &str) -> Option<&str> {
    let mut lines = raw.lines();
    if !matches!(lines.next()?, "21" | "22" | "23" | "24") {
        return None;
    }
    let field = lines.nth(3)?;
    ShortcutSet::from_stored(field)?;
    Some(field)
}

#[cfg(any(test, all(feature = "browser", target_os = "linux")))]
impl super::Preferences {
    pub(crate) fn save_browser_shortcuts(
        profile: &Profile,
        active: &ShortcutSet,
        draft: &ShortcutSet,
        reset: bool,
        explicitly_disabled: &[radiance_browser::ShortcutAction],
    ) -> io::Result<ShortcutSet> {
        use std::io::Write;

        // Serialize read/modify/write of the sidecar across Radiance instances.
        // No lock or publication of the general preferences is required.
        let mut stage = native_fs::PrivateStage::begin(profile.directory(), "browser-shortcuts")?;
        let previous = snapshot(profile)?;
        let overrides = if let Some(record) = &previous {
            ShortcutOverrides::parse(&record.raw).ok_or_else(invalid)?
        } else {
            match Self::read_record(profile) {
                Ok(raw) => {
                    Self::parse(&raw).ok_or_else(invalid)?;
                    legacy_field(&raw)
                        .and_then(ShortcutOverrides::from_legacy)
                        .unwrap_or_default()
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    ShortcutOverrides::default()
                }
                Err(error) => return Err(error),
            }
        };
        if overrides.resolve().as_ref() != Some(active) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "browser shortcut settings changed in another instance",
            ));
        }
        let updated = overrides
            .edited(draft, reset, explicitly_disabled)
            .ok_or_else(invalid)?;
        let effective = updated.resolve().ok_or_else(invalid)?;
        if previous.is_some() && updated == overrides {
            return Ok(effective);
        }
        stage.write_all(updated.render().as_bytes())?;
        if snapshot(profile)? != previous {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "browser shortcut record changed during publication",
            ));
        }
        stage.publish(&profile.directory().join(FILE_NAME), previous.is_some())?;
        native_fs::sync_directory(profile.directory())?;
        Ok(effective)
    }
}
