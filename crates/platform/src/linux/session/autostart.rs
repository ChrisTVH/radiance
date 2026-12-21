//! Per-user XDG desktop-session autostart registration.
use crate::fs::{self as native_fs, FileIdentity};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const ENTRY_NAME: &str = "radiance.desktop";
const ENTRY_HEADER: &str = "[Desktop Entry]\nType=Application\nName=Radiance\nIcon=radiance\nTerminal=false\nX-Radiance-Managed-Autostart=1\n";
const AUTOSTART_SUFFIX: &str = "\" --autostart\n";
const MAX_ENTRY_BYTES: u64 = 32 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Whether Radiance has registered itself to start with the user's desktop.
pub fn is_enabled() -> io::Result<bool> {
    Ok(read_owned(&autostart_dir()?)?.is_some())
}

/// Create or remove Radiance's registration without modifying foreign entries.
pub fn set_enabled(enabled: bool) -> io::Result<()> {
    let directory = autostart_dir()?;
    if enabled {
        enable(&directory, &env::current_exe()?)
    } else {
        disable(&directory)
    }
}

/// Upgrade a previously enabled, managed launch to tray-only startup.
pub fn refresh_registration() -> io::Result<()> {
    refresh(&autostart_dir()?)
}

fn autostart_dir() -> io::Result<PathBuf> {
    config_home(env::var_os("XDG_CONFIG_HOME"), || env::var_os("HOME"))
        .map(|base| base.join("autostart"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no absolute XDG configuration directory",
            )
        })
}

fn config_home(xdg: Option<OsString>, home: impl FnOnce() -> Option<OsString>) -> Option<PathBuf> {
    xdg.map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })
}

fn check_directory(dir: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() && native_fs::unix_mode(&metadata) & 0o022 == 0 => {
            Ok(true)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "autostart path is not a trusted directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn foreign_entry() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "autostart registration with this name is not managed by Radiance",
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EntryKind {
    Legacy,
    Tray,
}

#[derive(Debug, Eq, PartialEq)]
struct Registration {
    identity: FileIdentity,
    changed: (i64, i64),
    kind: EntryKind,
    content: String,
}

fn read_owned(dir: &Path) -> io::Result<Option<Registration>> {
    if !check_directory(dir)? {
        return Ok(None);
    }
    let path = dir.join(ENTRY_NAME);
    let expected = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => FileIdentity::from_metadata(&metadata),
        Ok(_) => return Err(foreign_entry()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let file = File::open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || FileIdentity::from_metadata(&metadata) != expected
        || native_fs::unix_mode(&metadata) & 0o022 != 0
        || metadata.len() > MAX_ENTRY_BYTES
    {
        return Err(foreign_entry());
    }
    let mut bytes = Vec::new();
    file.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Err(foreign_entry());
    }
    let content = String::from_utf8(bytes).map_err(|_| foreign_entry())?;
    let command = content
        .strip_prefix(ENTRY_HEADER)
        .and_then(|body| body.strip_prefix("Exec=\""))
        .ok_or_else(foreign_entry)?;
    let (exec, kind) = if let Some(exec) = command.strip_suffix(AUTOSTART_SUFFIX) {
        (exec, EntryKind::Tray)
    } else if let Some(exec) = command.strip_suffix("\"\n") {
        (exec, EntryKind::Legacy)
    } else {
        return Err(foreign_entry());
    };
    if !valid_encoded_executable(exec) {
        return Err(foreign_entry());
    }
    Ok(Some(Registration {
        identity: expected,
        changed: native_fs::change_stamp(&metadata),
        kind,
        content,
    }))
}

fn valid_encoded_executable(exec: &str) -> bool {
    if !exec.starts_with('/') {
        return false;
    }
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '%' if chars.next() == Some('%') => {}
            '\\' if chars.next() == Some('\\') => match chars.next() {
                Some('"' | '`' | '$') => {}
                Some('\\') if chars.next() == Some('\\') => {}
                _ => return false,
            },
            '%' | '\\' | '"' | '`' | '$' | '=' => return false,
            c if c.is_control() => return false,
            _ => {}
        }
    }
    true
}

fn refresh(dir: &Path) -> io::Result<()> {
    if let Some(registration) = read_owned(dir)?
        && registration.kind == EntryKind::Legacy
    {
        // Starting another installation must never change the registered executable.
        let command = registration
            .content
            .strip_suffix('\n')
            .expect("validated entry");
        let content = format!("{command} --autostart\n");
        replace_registration(dir, &registration, &content)?;
    }
    Ok(())
}

fn ensure_current(dir: &Path, registration: &Registration) -> io::Result<()> {
    if read_owned(dir)?.as_ref() == Some(registration) {
        Ok(())
    } else {
        Err(foreign_entry())
    }
}

fn replace_registration(dir: &Path, registration: &Registration, content: &str) -> io::Result<()> {
    write_temp(dir, content, |temp| {
        // Leave externally removed, replaced or edited entries alone.
        ensure_current(dir, registration)?;
        fs::rename(temp, dir.join(ENTRY_NAME))
    })
}

fn enable(dir: &Path, executable: &Path) -> io::Result<()> {
    let content = entry_content(executable)?;
    if let Some(registration) = read_owned(dir)? {
        return if registration.content == content {
            Ok(())
        } else {
            replace_registration(dir, &registration, &content)
        };
    }
    if !check_directory(dir)? {
        native_fs::create_private_directories(dir)?;
        check_directory(dir)?;
    }
    // Publish the complete registration without replacing an existing entry.
    match write_temp(dir, &content, |temp| {
        fs::hard_link(temp, dir.join(ENTRY_NAME))
    }) {
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && read_owned(dir)?.is_some_and(|entry| entry.content == content) =>
        {
            Ok(())
        }
        result => result,
    }
}

fn write_temp(
    dir: &Path,
    content: &str,
    publish: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if content.len() as u64 > MAX_ENTRY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "autostart registration exceeds the size limit",
        ));
    }
    let (path, mut file) = loop {
        let number = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(
            ".radiance-autostart-{}-{number}.tmp",
            std::process::id()
        ));
        match native_fs::create_new_private(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| publish(&path));
    let cleanup = match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    };
    result.and(cleanup)?;
    native_fs::sync_directory(dir)
}

fn disable(dir: &Path) -> io::Result<()> {
    if let Some(registration) = read_owned(dir)? {
        ensure_current(dir, &registration)?;
        fs::remove_file(dir.join(ENTRY_NAME))?;
        native_fs::sync_directory(dir)?;
    }
    Ok(())
}

fn entry_content(executable: &Path) -> io::Result<String> {
    let command = executable
        .to_str()
        .filter(|s| {
            executable.is_absolute() && !s.contains('=') && !s.chars().any(char::is_control)
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported executable path for desktop autostart",
            )
        })?;
    let mut content = String::from(ENTRY_HEADER);
    content.push_str("Exec=\"");
    for character in command.chars() {
        // The desktop entry string is decoded before the command argument.
        match character {
            '\\' => content.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                content.push_str(r"\\");
                content.push(character);
            }
            '%' => content.push_str("%%"),
            _ => content.push(character),
        }
    }
    content.push_str(AUTOSTART_SUFFIX);
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, PermissionsExt, symlink},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let dir = env::temp_dir().join(format!(
                "radiance-autostart-test-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed),
            ));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Self(dir)
        }

        fn dir(&self) -> PathBuf {
            self.0.join("config/autostart")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn uses_absolute_xdg_or_absolute_home_only() {
        assert_eq!(
            config_home(Some("/custom/config".into()), || unreachable!()),
            Some("/custom/config".into())
        );
        assert_eq!(
            config_home(Some("relative".into()), || Some("/user".into())),
            Some("/user/.config".into())
        );
        assert_eq!(config_home(None, || Some("relative".into())), None);
    }

    #[test]
    fn creates_only_when_enabled_and_cleans_up_only_its_registration() {
        let fixture = Fixture::new();
        let dir = fixture.dir();
        let exe = Path::new("/opt/radiance");
        assert!(read_owned(&dir).unwrap().is_none());
        disable(&dir).unwrap();
        assert!(!dir.exists());

        enable(&dir, exe).unwrap();
        let created = read_owned(&dir).unwrap().unwrap();
        assert_eq!(created.kind, EntryKind::Tray);
        let path = dir.join(ENTRY_NAME);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            entry_content(exe).unwrap()
        );
        assert!(native_fs::is_private(&fs::metadata(&path).unwrap()));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        enable(&dir, exe).unwrap();
        assert_eq!(read_owned(&dir).unwrap(), Some(created));

        let moved = Path::new("/opt/new installation/radiance");
        enable(&dir, moved).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            entry_content(moved).unwrap()
        );

        let another = dir.join("another.desktop");
        fs::write(&another, "unrelated").unwrap();
        disable(&dir).unwrap();
        disable(&dir).unwrap();
        assert!(read_owned(&dir).unwrap().is_none());
        assert_eq!(fs::read_to_string(another).unwrap(), "unrelated");
    }

    #[test]
    fn rejects_conflicting_files_and_symlinks_without_touching_them() {
        let fixture = Fixture::new();
        let dir = fixture.dir();
        let exe = Path::new("/opt/radiance");
        native_fs::create_private_directories(&dir).unwrap();
        let path = dir.join(ENTRY_NAME);
        fs::write(&path, "[Desktop Entry]\nName=Unrelated\n").unwrap();
        assert_eq!(
            enable(&dir, exe).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            disable(&dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "[Desktop Entry]\nName=Unrelated\n"
        );

        let shared = entry_content(exe).unwrap();
        fs::write(&path, &shared).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        assert!(disable(&dir).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), shared);

        fs::remove_file(&path).unwrap();
        let target = fixture.0.join("elsewhere.desktop");
        fs::write(&target, entry_content(exe).unwrap()).unwrap();
        symlink(&target, &path).unwrap();
        assert!(read_owned(&dir).is_err());
        assert!(enable(&dir, exe).is_err());
        assert!(disable(&dir).is_err());
        assert_eq!(fs::read_link(&path).unwrap(), target);
        assert!(target.exists());

        let redirected = fixture.0.join("redirected");
        symlink(&dir, &redirected).unwrap();
        assert!(enable(&redirected, exe).is_err());
        assert!(disable(&redirected).is_err());
    }

    #[test]
    fn migrates_only_exact_legacy_registrations() {
        let fixture = Fixture::new();
        let dir = fixture.dir();
        refresh(&dir).unwrap();
        assert!(!dir.exists());

        native_fs::create_private_directories(&dir).unwrap();
        let path = dir.join(ENTRY_NAME);
        let exe = Path::new("/installed/Radiance Version 100%");
        let expected = entry_content(exe).unwrap();
        let legacy = expected.strip_suffix(" --autostart\n").unwrap().to_owned() + "\n";
        native_fs::create_new_private(&path)
            .unwrap()
            .write_all(legacy.as_bytes())
            .unwrap();
        assert_eq!(read_owned(&dir).unwrap().unwrap().kind, EntryKind::Legacy);
        refresh(&dir).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        assert_eq!(read_owned(&dir).unwrap().unwrap().kind, EntryKind::Tray);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        refresh(&dir).unwrap();

        for foreign in [
            legacy.clone() + "Hidden=true\n",
            format!("{ENTRY_HEADER}Exec=\"/old/Radiance\" \"extra arg\"\n"),
            String::from("[Desktop Entry]\nName=Unrelated\n"),
        ] {
            fs::write(&path, &foreign).unwrap();
            assert_eq!(
                refresh(&dir).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
        }
    }

    #[test]
    fn does_not_change_an_entry_edited_since_inspection() {
        let fixture = Fixture::new();
        let dir = fixture.dir();
        let exe = Path::new("/opt/Radiance");
        enable(&dir, exe).unwrap();
        let registration = read_owned(&dir).unwrap().unwrap();
        let updated = entry_content(Path::new("/opt/Updated Radiance")).unwrap();
        let path = dir.join(ENTRY_NAME);
        fs::write(&path, &updated).unwrap();
        assert!(replace_registration(&dir, &registration, &registration.content).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), updated);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn exec_uses_desktop_entry_quoting_instead_of_a_shell() {
        assert_eq!(
            entry_content(Path::new(r#"/opt/a b/%x\$"`'/Radiance"#)).unwrap(),
            format!(
                "{ENTRY_HEADER}{}\n",
                r#"Exec="/opt/a b/%%x\\\\\\$\\"\\`'/Radiance" --autostart"#
            ),
        );
        for path in ["relative", "/some/name=other", "/some/name\nother"] {
            assert!(entry_content(Path::new(path)).is_err());
        }
        let invalid = std::ffi::OsStr::from_bytes(b"/tmp/\xff");
        assert!(entry_content(Path::new(invalid)).is_err());
    }
}
