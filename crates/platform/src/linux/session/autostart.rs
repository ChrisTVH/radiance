//! Per-user XDG desktop-session autostart registration.
use crate::fs::{self as native_fs, FileIdentity};
use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::ffi::OsStringExt,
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
        enable(&directory, &launch_executable(&env::current_exe()?)?)
    } else {
        disable(&directory)
    }
}

/// Upgrade a previously enabled, managed launch to tray-only startup.
pub fn refresh_registration() -> io::Result<()> {
    refresh(&autostart_dir()?)
}

const APPIMAGE_MARKER: &str = ".radiance-appimage";
const APPIMAGE_MARKER_CONTENT: &[u8] = b"Radiance AppImage v1\n";

fn untrusted_image() -> io::Error {
    io::Error::other("Cannot establish a persistent, trusted AppImage launch path")
}

fn launch_executable(executable: &Path) -> io::Result<PathBuf> {
    let Some(appdir) = executable
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .filter(|dir| executable == dir.join("usr/bin/radiance"))
    else {
        return Ok(executable.to_owned());
    };
    // Ordinary native installs ignore APPIMAGE and APPDIR, which may be inherited
    // from an unrelated launcher. The packaged payload has its own marker.
    let marker = appdir.join(APPIMAGE_MARKER);
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(executable.to_owned());
        }
        Ok(info) if info.is_file() && info.len() == APPIMAGE_MARKER_CONTENT.len() as u64 => {}
        _ => return Err(untrusted_image()),
    }
    let mut content = Vec::new();
    native_fs::open_regular_readonly(&marker)?
        .take(APPIMAGE_MARKER_CONTENT.len() as u64 + 1)
        .read_to_end(&mut content)?;
    if content != APPIMAGE_MARKER_CONTENT {
        return Err(untrusted_image());
    }

    // The pinned Type 2 runtime preserves a kernel pipe to its FUSE daemon
    // across exec, plus an open descriptor for the mounted AppDir. In extract
    // mode it retains the actual image as the waiting parent instead.
    if let Some(source) =
        appimage_mount_source(&fs::read_to_string("/proc/self/mountinfo")?, appdir)?
    {
        return mounted_image(appdir, source.as_deref());
    }
    let status = fs::read_to_string("/proc/self/status")?;
    let parent: u32 = status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:"))
        .and_then(|pid| pid.trim().parse().ok())
        .filter(|&pid| pid > 1)
        .ok_or_else(untrusted_image)?;
    let parent_exe = PathBuf::from(format!("/proc/{parent}/exe"));
    let identity = FileIdentity::from_metadata(&fs::metadata(&parent_exe)?);
    let path = fs::read_link(parent_exe)?;
    validate_image(&path, appdir, Some(identity))
}

fn decode_mount_path(field: &str) -> io::Result<PathBuf> {
    let mut bytes = field.bytes();
    let mut decoded = Vec::with_capacity(field.len());
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            decoded.push(byte);
            continue;
        }
        decoded.push(match (bytes.next(), bytes.next(), bytes.next()) {
            (Some(b'0'), Some(b'4'), Some(b'0')) => b' ',
            (Some(b'0'), Some(b'1'), Some(b'1')) => b'\t',
            (Some(b'0'), Some(b'1'), Some(b'2')) => b'\n',
            (Some(b'1'), Some(b'3'), Some(b'4')) => b'\\',
            _ => return Err(untrusted_image()),
        });
    }
    Ok(PathBuf::from(OsString::from_vec(decoded)))
}

fn appimage_mount_source(mountinfo: &str, appdir: &Path) -> io::Result<Option<Option<PathBuf>>> {
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let mut fields = left.split_ascii_whitespace().skip(4);
        let Some(point) = fields.next() else { continue };
        if decode_mount_path(point)? != appdir {
            continue;
        }
        if !fields
            .next()
            .is_some_and(|options| options.split(',').any(|opt| opt == "ro"))
        {
            return Err(untrusted_image());
        }
        let mut fields = right.split_ascii_whitespace();
        if !matches!(fields.next(), Some("fuse.squashfuse")) {
            return Err(untrusted_image());
        }
        let source = decode_mount_path(fields.next().ok_or_else(untrusted_image)?)?;
        // libfuse may expose only a filesystem label, not the backing path.
        return Ok(Some(source.is_absolute().then_some(source)));
    }
    Ok(None)
}

fn pipe_ends(process: &Path, access: u32) -> io::Result<HashSet<PathBuf>> {
    let mut pipes = HashSet::new();
    for entry in fs::read_dir(process.join("fd"))?.flatten() {
        let Ok(link) = fs::read_link(entry.path()) else {
            continue;
        };
        if !link.as_os_str().as_encoded_bytes().starts_with(b"pipe:[") {
            continue;
        }
        let Ok(info) = fs::read_to_string(process.join("fdinfo").join(entry.file_name())) else {
            continue;
        };
        let flags = info
            .lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .and_then(|value| u32::from_str_radix(value.trim(), 8).ok());
        if flags.is_some_and(|flags| flags & 3 == access) {
            pipes.insert(link);
        }
    }
    Ok(pipes)
}

fn mounted_image(appdir: &Path, reported_source: Option<&Path>) -> io::Result<PathBuf> {
    // The upstream runtime duplicates its mount descriptor to fd 1023.
    // Never infer identity from a directory name or an environment variable.
    let root = fs::metadata(appdir)?;
    if !root.is_dir() || !native_fs::same_file(&root, &fs::metadata("/proc/self/fd/1023")?) {
        return Err(untrusted_image());
    }
    let readers = pipe_ends(Path::new("/proc/self"), 0)?;
    if readers.is_empty() {
        return Err(untrusted_image());
    }
    let owner = native_fs::owner_id(&fs::metadata("/proc/self")?);
    let mut result = None;
    for entry in fs::read_dir("/proc")?.flatten() {
        let name = entry.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let process = entry.path();
        let Ok(info) = entry.metadata() else { continue };
        if native_fs::owner_id(&info) != owner {
            continue;
        }
        let Ok(exe) = fs::read_link(process.join("exe")) else {
            continue;
        };
        if reported_source.is_some_and(|source| source != exe) {
            continue;
        }
        // Only consider the runtime daemon, not another application inheriting
        // the reader. Match the actual write end using the kernel pipe inode.
        let Ok(writers) = pipe_ends(&process, 1) else {
            continue;
        };
        if readers.is_disjoint(&writers) {
            continue;
        }
        let Ok(descriptors) = fs::read_dir(process.join("fd")) else {
            continue;
        };
        if !descriptors
            .flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|target| target == Path::new("/dev/fuse")))
        {
            continue;
        }
        let Ok(identity) =
            fs::metadata(process.join("exe")).map(|info| FileIdentity::from_metadata(&info))
        else {
            continue;
        };
        let Ok(image) = validate_image(&exe, appdir, Some(identity)) else {
            continue;
        };
        if result.as_ref().is_some_and(|path| path != &image) {
            return Err(untrusted_image());
        }
        result = Some(image);
    }
    result.ok_or_else(untrusted_image)
}

fn validate_image(
    path: &Path,
    appdir: &Path,
    expected: Option<FileIdentity>,
) -> io::Result<PathBuf> {
    if !path.is_absolute()
        || path.starts_with(appdir)
        || ["/tmp", "/var/tmp", "/run", "/dev/shm"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
        || path.canonicalize()? != path
    {
        return Err(untrusted_image());
    }
    let owner = native_fs::owner_id(&fs::metadata("/proc/self")?);
    let root_owner = native_fs::owner_id(&fs::metadata("/")?);
    let trusted_owner = |uid| uid == owner || uid == root_owner || uid == 0;
    for directory in path.ancestors().skip(1) {
        let info = fs::symlink_metadata(directory)?;
        if !info.is_dir()
            || !trusted_owner(native_fs::owner_id(&info))
            || native_fs::unix_mode(&info) & 0o022 != 0
        {
            return Err(untrusted_image());
        }
    }
    let mut file = native_fs::open_regular_readonly(path)?;
    let info = file.metadata()?;
    if !trusted_owner(native_fs::owner_id(&info))
        || native_fs::unix_mode(&info) & 0o022 != 0
        || native_fs::unix_mode(&info) & 0o111 == 0
        || expected.is_some_and(|identity| identity != FileIdentity::from_metadata(&info))
        || !FileIdentity::from_metadata(&info).matches(path)
    {
        return Err(untrusted_image());
    }
    let mut header = [0_u8; 11];
    file.read_exact(&mut header)?;
    if &header[..4] != b"\x7fELF" || &header[8..] != b"AI\x02" {
        return Err(untrusted_image());
    }
    Ok(path.to_owned())
}

fn autostart_dir() -> io::Result<PathBuf> {
    crate::dirs::config_dir()
        .map(|base| base.join("autostart"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no absolute XDG configuration directory",
            )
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
    fn appimage_mount_source_requires_kernel_reported_path() {
        let root = Path::new("/tmp/.mount_Radiance 1");
        let mount = r"10 9 0:1 / /tmp/.mount_Radiance\0401 ro,nodev - fuse.squashfuse /home/user/Radiance\040release.AppImage ro,user_id=1000";
        assert_eq!(
            appimage_mount_source(mount, root).unwrap(),
            Some(Some(PathBuf::from("/home/user/Radiance release.AppImage")))
        );
        assert_eq!(
            appimage_mount_source(
                &mount.replace("/home/user/Radiance\\040release.AppImage", "squashfuse"),
                root
            )
            .unwrap(),
            Some(None)
        );
        assert!(appimage_mount_source(&mount.replace("ro,nodev", "rw,nodev"), root).is_err());
        assert!(appimage_mount_source(&mount.replace("fuse.squashfuse", "ext4"), root).is_err());
        assert_eq!(
            appimage_mount_source(mount, Path::new("/elsewhere")).unwrap(),
            None
        );
    }

    #[test]
    fn process_pipe_matching_distinguishes_readers_from_writers() {
        use std::process::{Command, Stdio};
        let mut child = Command::new("/usr/bin/sleep")
            .arg("10")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let process = PathBuf::from(format!("/proc/{}", child.id()));
        let reader = pipe_ends(Path::new("/proc/self"), 0).unwrap();
        let writer = pipe_ends(&process, 1).unwrap();
        let child_readers = pipe_ends(&process, 0).unwrap();
        // Always retire the synthetic process before asserting.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!reader.is_disjoint(&writer));
        assert!(writer.is_disjoint(&child_readers));
    }

    #[test]
    #[ignore = "requires this test binary packaged as usr/bin/radiance in the AppImage fixture"]
    fn appimage_launch_writes_outer_image_path() {
        let executable = env::current_exe().unwrap();
        let image = launch_executable(&executable).unwrap();
        assert_ne!(image, executable);
        assert_eq!(image, PathBuf::from(env::var_os("APPIMAGE").unwrap()));
        let fixture = Fixture::new();
        let directory = fixture.dir();
        enable(&directory, &image).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join(ENTRY_NAME)).unwrap(),
            entry_content(&image).unwrap()
        );
    }

    #[test]
    fn native_executable_keeps_its_own_path_and_ephemeral_images_are_rejected() {
        let fixture = Fixture::new();
        let path = fixture.0.join("usr/bin/radiance");
        assert_eq!(launch_executable(&path).unwrap(), path);
        assert!(validate_image(Path::new("/tmp/Radiance.AppImage"), &fixture.0, None).is_err());
        assert!(validate_image(Path::new("Radiance.AppImage"), &fixture.0, None).is_err());
    }

    #[test]
    fn uses_absolute_xdg_or_absolute_home_only() {
        assert_eq!(
            crate::linux::dirs::config_dir_from(Some("/custom/config".into()), || unreachable!()),
            Some("/custom/config".into())
        );
        assert_eq!(
            crate::linux::dirs::config_dir_from(Some("relative".into()), || Some("/user".into())),
            Some("/user/.config".into())
        );
        assert_eq!(
            crate::linux::dirs::config_dir_from(None, || Some("relative".into())),
            None
        );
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
