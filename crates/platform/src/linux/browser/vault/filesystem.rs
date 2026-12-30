//! Encrypted filesystem lifecycle; WebKit only sees the mounted directory.
use super::keys::{self, Key, KeyId};
use crate::fs as native_fs;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MARKER: &str = "key-id";
const READY: &str = "ready-v1";
const CONFIG: &str = "gocryptfs.conf";
pub(in super::super) const NATIVE_KEY_SCOPE: &str = "native-key-scope-v1";

fn failure(message: &'static str) -> io::Error {
    io::Error::other(message)
}
fn private_dir(path: &Path) -> io::Result<()> {
    native_fs::create_private_directories(path)?;
    let info = fs::symlink_metadata(path)?;
    if !info.is_dir() || !native_fs::is_private(&info) {
        return Err(failure("Unsafe browser vault directory"));
    }
    Ok(())
}
fn helper() -> io::Result<PathBuf> {
    native_fs::trusted_sibling_executable("radiance-gocryptfs").map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            failure("Encrypted browser storage requires the packaged radiance-gocryptfs helper")
        } else {
            error
        }
    })
}
fn invoke(parameters: &[&std::ffi::OsStr], key: &Key) -> io::Result<()> {
    let mut child = Command::new(helper()?)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(parameters)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Pass randomly generated material via a pipe only, never argv, env, or a file.
    let mut encoded = Zeroizing::new(String::with_capacity(65));
    use std::fmt::Write as _;
    for byte in key.iter() {
        write!(&mut *encoded, "{byte:02x}")
            .map_err(|_| failure("Cannot encode browser vault credential"))?;
    }
    encoded.push('\n');
    if child
        .stdin
        .take()
        .ok_or_else(|| failure("Cannot open vault helper pipe"))?
        .write_all(encoded.as_bytes())
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failure("Cannot supply browser vault credential"));
    }
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure("Browser vault helper timed out"));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if !status.success() {
        return Err(failure(
            "Encrypted browser storage could not be opened. Check FUSE and the matching key.",
        ));
    }
    Ok(())
}
fn decode_mount_path(path: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let mut octal = 0u32;
        for _ in 0..3 {
            let digit = bytes
                .next()
                .filter(|byte| matches!(byte, b'0'..=b'7'))
                .ok_or_else(|| failure("Invalid mount table entry"))?;
            octal = (octal << 3) | u32::from(digit - b'0');
        }
        out.push(u8::try_from(octal).map_err(|_| failure("Invalid mount table escape"))?);
    }
    Ok(out)
}
// Mount type alone cannot distinguish two different gocryptfs mounts. Also
// refuse nested mounts before recursively deleting a profile directory.
fn inspect_mounts(folder: &Path, table: &[u8]) -> io::Result<bool> {
    let mount = folder.join("mount");
    let cipher = folder.join("ciphertext");
    let mut mounted = false;
    for line in table
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<_> = line.split(|byte| *byte == b' ').collect();
        let field = |index: usize| {
            fields
                .get(index)
                .copied()
                .ok_or_else(|| failure("Invalid mount table entry"))
        };
        let name = decode_mount_path(field(4)?)?;
        let target = Path::new(std::ffi::OsStr::from_bytes(&name));
        if !target.starts_with(folder) {
            continue;
        }
        let separator = fields
            .iter()
            .position(|field| *field == b"-")
            .ok_or_else(|| failure("Invalid mount table entry"))?;
        if target != mount
            || mounted
            || field(3)? != b"/"
            || field(separator + 1)? != b"fuse.gocryptfs"
            || decode_mount_path(field(separator + 2)?)? != cipher.as_os_str().as_bytes()
        {
            return Err(failure("Unexpected filesystem in browser vault directory"));
        }
        mounted = true;
    }
    Ok(mounted)
}

fn profile_mount(folder: &Path) -> io::Result<bool> {
    inspect_mounts(
        &fs::canonicalize(folder)?,
        &fs::read("/proc/self/mountinfo")?,
    )
}

fn mount_is_live(path: &Path) -> io::Result<bool> {
    let parent = path
        .parent()
        .ok_or_else(|| failure("Missing browser vault parent"))?;
    // Do not stat a verified FUSE mount: a disconnected daemon can make
    // metadata fail with ENOTCONN (or hang), even though normal unmount
    // remains possible. Mountinfo validates type, source and exact target.
    if profile_mount(parent)? {
        return Ok(true);
    }
    let entry = fs::symlink_metadata(path)?;
    if !entry.is_dir() {
        return Err(failure("Unsafe browser vault mountpoint"));
    }
    if entry.dev() != fs::metadata(parent)?.dev() {
        return Err(failure("Unrecognized browser vault mountpoint"));
    }
    Ok(false)
}
// Keep the same open file description (and its flock) in the short-lived
// unmount process. If the owner is terminated abruptly, a new process still
// cannot re-use this path until the old helper has finished. Normal -u
// does not read stdin. Never give this descriptor to the persistent daemon.
fn unmount_stdio(command: &mut Command, lock: &File) -> io::Result<()> {
    command
        .stdin(Stdio::from(lock.try_clone()?))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(())
}

fn unmount(path: &Path, lock: &File) -> io::Result<()> {
    // Never use lazy or forced unmounts: active network processes may still write.
    let mut command = Command::new("/usr/bin/fusermount3");
    command.env_clear().args([
        std::ffi::OsStr::new("-u"),
        std::ffi::OsStr::new("--"),
        path.as_os_str(),
    ]);
    unmount_stdio(&mut command, lock)?;
    let mut helper = command.spawn()?;
    let started = Instant::now();
    let status = loop {
        match helper.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            _ => {
                // Only stop our own unmount helper, never the FUSE daemon
                // or a browser process. Wait for it before releasing the
                // session lock so it cannot later unmount a new owner.
                let _ = helper.kill();
                break helper.wait()?;
            }
        }
    };
    if mount_is_live(path)? {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Browser vault is still in use. Close the browser and retry.",
        ));
    }
    if !status.success() {
        return Err(failure("Browser vault unmount could not be confirmed"));
    }
    Ok(())
}
fn read_id(path: &Path) -> io::Result<KeyId> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file()
        || !native_fs::is_private(&before)
        || native_fs::link_count(&before) != 1
        || before.len() != 16
    {
        return Err(failure("Invalid browser vault key identifier"));
    }
    let mut file = File::open(path)?;
    if !native_fs::same_file(&before, &file.metadata()?) {
        return Err(failure("Browser vault key identifier changed"));
    }
    let mut id = [0; 16];
    file.read_exact(&mut id)?;
    Ok(id)
}
// Check the entry itself: try_exists() follows symlinks and treats a dangling
// control file as absent. Never use special files as helper input.
fn private_control(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info)
            if info.is_file()
                && native_fs::is_private(&info)
                && native_fs::link_count(&info) == 1 =>
        {
            Ok(true)
        }
        Ok(_) => Err(failure("Unsafe browser vault control file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn write_marker(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = native_fs::create_new_private(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    native_fs::sync_directory(
        path.parent()
            .ok_or_else(|| failure("Missing browser vault parent"))?,
    )
}
fn create_or_open(
    folder: &Path,
    lock: &File,
    scope: Option<&str>,
) -> io::Result<(Key, PathBuf, PathBuf)> {
    helper()?; // Check the packaged helper before creating any credentials.
    private_dir(folder)?;
    profile_mount(folder)?;
    let cipher = fs::canonicalize(folder)?.join("ciphertext");
    let mount = folder.join("mount");
    private_dir(&cipher)?;
    if profile_mount(folder)? {
        // A preceding crashed process may have left a disconnected mount.
        // Verify it without touching FUSE; never detach a surviving writer.
        unmount(&mount, lock)?;
    }
    private_dir(&mount)?;
    if fs::read_dir(&mount)?.next().is_some() {
        return Err(failure("Browser vault mountpoint is not empty"));
    }
    let marker = folder.join(MARKER);
    let config = cipher.join(CONFIG);
    let ready = private_control(&folder.join(READY))?;
    let key = if private_control(&marker)? {
        if !private_control(&config)? {
            return Err(failure(
                "Incomplete browser vault initialization. Restore the vault from backup.",
            ));
        }
        keys::lookup(read_id(&marker)?)?
    } else {
        if ready || fs::read_dir(&cipher)?.next().is_some() {
            return Err(failure(
                "Browser vault key identifier is missing. Restore the matching key; existing data is unchanged.",
            ));
        }
        let key = if let Some(scope) = scope {
            let id = keys::random()?;
            // Native spools reserve their disposable credential before
            // contacting Secret Service. Failed initialization retains the
            // identity for explicitly authorized empty-spool retirement.
            write_marker(&folder.join(NATIVE_KEY_SCOPE), scope.as_bytes())?;
            write_marker(&marker, &id)?;
            keys::create_for_id(id, Some(scope.to_owned()))?
        } else {
            // Persistent profiles retain the existing retry semantics when
            // the user's keyring is locked before initialization.
            let (id, key) = keys::create()?;
            write_marker(&marker, &id)?;
            key
        };
        invoke(
            &[
                "-q".as_ref(),
                "-nosyslog".as_ref(),
                "-init".as_ref(),
                "-passfile".as_ref(),
                "/dev/stdin".as_ref(),
                cipher.as_os_str(),
            ],
            &key,
        )?;
        native_fs::sync_directory(&cipher)?;
        key
    };
    Ok((key, cipher, mount))
}
#[derive(Debug)]
pub(in super::super) struct MountedVault {
    path: PathBuf,
    lock: File,
}
impl MountedVault {
    pub(in super::super) fn open(folder: &Path, lock: File) -> io::Result<Self> {
        Self::open_scoped(folder, lock, None)
    }
    /// A metadata read may unlock a complete vault but never initialize one
    /// or allocate a new key for an incomplete profile.
    pub(in super::super) fn open_existing(folder: &Path, lock: File) -> io::Result<Self> {
        if !private_control(&folder.join(READY))?
            || !private_control(&folder.join(MARKER))?
            || !private_control(&folder.join("ciphertext").join(CONFIG))?
        {
            return Err(failure(
                "Incomplete browser vault; existing data is unchanged",
            ));
        }
        Self::open(folder, lock)
    }

    #[cfg(feature = "desktop")]
    pub(in super::super) fn open_native(
        folder: &Path,
        lock: File,
        scope: &str,
    ) -> io::Result<Self> {
        Self::open_scoped(folder, lock, Some(scope))
    }
    fn open_scoped(folder: &Path, lock: File, scope: Option<&str>) -> io::Result<Self> {
        let ready = folder.join(READY);
        super::reject_legacy(&folder.join("data"))?;
        super::reject_legacy(&folder.join("cache"))?;
        let vault = Self::mount(folder, lock, scope)?;
        if !private_control(&ready)? {
            write_marker(&ready, b"1")?;
        }
        Ok(vault)
    }
    fn mount(folder: &Path, lock: File, scope: Option<&str>) -> io::Result<Self> {
        let (key, cipher, mount) = create_or_open(folder, &lock, scope)?;
        invoke(
            &[
                "-q".as_ref(),
                "-nosyslog".as_ref(),
                "-passfile".as_ref(),
                "/dev/stdin".as_ref(),
                cipher.as_os_str(),
                mount.as_os_str(),
            ],
            &key,
        )?;
        if !mount_is_live(&mount)? {
            return Err(failure("Browser vault mount was not established"));
        }
        Ok(Self { path: mount, lock })
    }
    pub(in super::super) fn try_close(&self) -> io::Result<()> {
        if mount_is_live(&self.path)? {
            unmount(&self.path, &self.lock)?;
        }
        Ok(())
    }

    pub(in super::super) fn path(&self) -> &Path {
        &self.path
    }
    pub(in super::super) fn is_mounted(folder: &Path) -> io::Result<bool> {
        profile_mount(folder)
    }

    pub(in super::super) fn ensure_closed(folder: &Path, lock: &File) -> io::Result<()> {
        if profile_mount(folder)? {
            unmount(&folder.join("mount"), lock)?;
        }
        Ok(())
    }
}
impl Drop for MountedVault {
    fn drop(&mut self) {
        if mount_is_live(&self.path).unwrap_or(false) {
            let _ = unmount(&self.path, &self.lock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmount_helper_retains_the_exclusive_session_after_parent_fd_closes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.lock");
        let lock = native_fs::create_new_private(&path).unwrap();
        lock.try_lock().unwrap();
        let mut command = Command::new("/usr/bin/sleep");
        command.arg("20");
        unmount_stdio(&mut command, &lock).unwrap();
        let mut child = command.spawn().unwrap();
        drop(command);
        drop(lock);

        let next = File::open(&path).unwrap();
        let contention = next.try_lock();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(matches!(contention, Err(std::fs::TryLockError::WouldBlock)));
        next.try_lock().unwrap();
    }

    #[test]
    fn damaged_control_paths_are_not_evidence_of_an_uninitialized_vault() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join(MARKER);
        assert!(!private_control(&marker).unwrap());
        std::os::unix::fs::symlink(temp.path().join("absent"), &marker).unwrap();
        assert!(private_control(&marker).is_err());
        let config = temp.path().join(CONFIG);
        fs::create_dir(&config).unwrap();
        assert!(private_control(&config).is_err());
        let ready = temp.path().join(READY);
        native_fs::create_new_private(&ready).unwrap();
        assert!(private_control(&ready).unwrap());
        fs::hard_link(&ready, temp.path().join("alias")).unwrap();
        assert!(private_control(&ready).is_err());
    }

    #[test]
    fn mount_identity_and_nested_mounts_must_match_before_recovery_or_removal() {
        let folder = Path::new("/private/test vault/1");
        let expected = br"18 1 0:5 / /private/test\040vault/1/mount rw - fuse.gocryptfs /private/test\040vault/1/ciphertext rw";
        assert!(inspect_mounts(folder, expected).unwrap());
        for line in [
            br"18 1 0:5 / /private/test\040vault/1/mount rw - fuse.gocryptfs /other/ciphertext rw".as_slice(),
            br"18 1 0:5 /sub /private/test\040vault/1/mount rw - fuse.gocryptfs /private/test\040vault/1/ciphertext rw",
            br"18 1 0:5 / /private/test\040vault/1/ciphertext/backup rw - ext4 /dev/example rw",
            br"18 1 0:5 / /private/test\040vault/1 rw - tmpfs tmpfs rw",
        ] {
            assert!(inspect_mounts(folder, line).is_err());
        }
        assert!(inspect_mounts(folder, &[expected.as_slice(), expected].join(&b'\n')).is_err());
        assert!(
            !inspect_mounts(
                folder,
                br"18 1 0:5 / /private/test\040vault/10/mount rw - ext4 /dev/example rw"
            )
            .unwrap()
        );
    }
}
