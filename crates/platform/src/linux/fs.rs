//! Filesystem primitives used by the Linux backend.
#[cfg(feature = "desktop")]
mod owned;
mod staging;
#[cfg(feature = "desktop")]
pub use owned::OwnedDirectory;
#[cfg(all(feature = "desktop", feature = "browser-storage"))]
pub use owned::sha256_hex;
pub use staging::PrivateStage;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions},
    io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// Identity of a file on a Unix filesystem, represented as (device, inode).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileIdentity {
    device: u64,
    inode: u64,
}

impl FileIdentity {
    pub fn from_unix_parts(device: u64, inode: u64) -> Self {
        Self { device, inode }
    }

    pub fn unix_parts(self) -> (u64, u64) {
        (self.device, self.inode)
    }

    pub fn from_metadata(metadata: &Metadata) -> Self {
        Self::from_unix_parts(metadata.dev(), metadata.ino())
    }

    /// Compare the final path component without following a symbolic link.
    pub fn matches(self, path: &Path) -> bool {
        fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && Self::from_metadata(&metadata) == self)
    }
}

pub fn same_file(left: &Metadata, right: &Metadata) -> bool {
    FileIdentity::from_metadata(left) == FileIdentity::from_metadata(right)
}

pub fn owner_id(metadata: &Metadata) -> u32 {
    metadata.uid()
}

pub fn unix_mode(metadata: &Metadata) -> u32 {
    metadata.mode()
}

pub fn change_stamp(metadata: &Metadata) -> (i64, i64) {
    (metadata.ctime(), metadata.ctime_nsec())
}

pub fn modified_stamp(metadata: &Metadata) -> (i64, i64) {
    (metadata.mtime(), metadata.mtime_nsec())
}

pub fn link_count(metadata: &Metadata) -> u64 {
    metadata.nlink()
}

/// Whether POSIX permissions grant no access to group or other users.
pub fn is_private(metadata: &Metadata) -> bool {
    unix_mode(metadata) & 0o077 == 0
}

/// Open a regular file for reading without following its final symlink or
/// waiting for a writer if the selected entry is now a FIFO.
#[cfg(feature = "desktop")]
pub fn open_regular_readonly(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};

    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
    let file = File::from(open(path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    Ok(file)
}

pub fn private_open_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.mode(0o600);
    options
}

pub fn create_new_private(path: &Path) -> io::Result<File> {
    private_open_options()
        .write(true)
        .create_new(true)
        .open(path)
}

pub fn set_private_file_permissions(file: &File) -> io::Result<()> {
    file.set_permissions(Permissions::from_mode(0o600))
}

pub fn create_private_directories(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub fn open_directory(path: &Path) -> io::Result<File> {
    if path.as_os_str().is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    // On Linux a trailing slash requires a directory during lookup. Checking
    // metadata separately would not constrain the subsequent open operation.
    File::open(path.join(""))
}

pub fn sync_directory_handle(directory: &File) -> io::Result<()> {
    directory.sync_all()
}

pub fn sync_directory(path: &Path) -> io::Result<()> {
    sync_directory_handle(&open_directory(path)?)
}

/// Lossless byte spelling of a path on Unix.
pub fn unix_path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

pub fn path_from_unix_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes))
}

/// Get a filename without accepting an explicit directory spelling.
pub fn output_file_name(path: &Path) -> Option<&OsStr> {
    // Path::file_name normalizes a trailing slash or "/.".
    let last = unix_path_bytes(path).rsplit(|&byte| byte == b'/').next();
    if matches!(last, None | Some(b"" | b"." | b"..")) {
        return None;
    }
    path.file_name()
}

fn trusted_owner(uid: u32, executable_owner: u32, root_owner: u32) -> bool {
    uid == 0 || uid == executable_owner || uid == root_owner
}

fn package_directory(mode: u32, shared_ancestor: bool) -> bool {
    mode & 0o022 == 0 || (shared_ancestor && mode & 0o1000 != 0)
}

/// Resolve one named executable from the same trusted installation as this process.
pub fn trusted_sibling_executable(name: &str) -> io::Result<PathBuf> {
    if Path::new(name).file_name() != Some(OsStr::new(name)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an executable filename",
        ));
    }
    let current = std::env::current_exe()?;
    let directory = current
        .parent()
        .ok_or_else(|| io::Error::other("Cannot locate sibling executable"))?;
    // Child processes handle sensitive application state. A mode-0755 file
    // belonging to an unrelated account is not a trusted installation. Check
    // the path as well so it cannot be swapped between validation and exec.
    let owner = fs::metadata("/proc/self/exe")?.uid();
    let root_owner = fs::metadata("/")?.uid();
    for parent in directory.ancestors() {
        let info = fs::symlink_metadata(parent)?;
        if !info.is_dir()
            || !trusted_owner(info.uid(), owner, root_owner)
            || !package_directory(info.mode(), parent != directory)
        {
            return Err(io::Error::other("Untrusted sibling executable directory"));
        }
    }
    let path = directory.join(name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file()
        || !trusted_owner(meta.uid(), owner, root_owner)
        || meta.mode() & 0o022 != 0
        || meta.mode() & 0o111 == 0
    {
        return Err(io::Error::other("Untrusted sibling executable"));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_must_belong_to_the_installation_and_not_be_replaceable() {
        for name in [
            "",
            ".",
            "..",
            "../other",
            "/usr/bin/other",
            "bin/other",
            "other/",
        ] {
            assert_eq!(
                trusted_sibling_executable(name).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(trusted_owner(1000, 1000, 0));
        assert!(trusted_owner(0, 1000, 0));
        assert!(!trusted_owner(1001, 1000, 0));
        assert!(package_directory(0o755, false));
        assert!(!package_directory(0o775, false));
        assert!(!package_directory(0o777, true));
        assert!(package_directory(0o1777, true));
        assert!(!package_directory(0o1777, false));
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn regular_reader_accepts_files_but_rejects_directories_and_symlinks() {
        use std::{io::Read, os::unix::fs::symlink, time::SystemTime};

        let serial = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "radiance-regular-reader-{}-{serial}",
            std::process::id()
        ));
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let path = root.join("regular");
        let link = root.join("link");
        fs::write(&path, b"data").unwrap();
        symlink(&path, &link).unwrap();
        let mut bytes = Vec::new();
        open_regular_readonly(&path)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"data");
        assert!(open_regular_readonly(&root).is_err());
        assert!(open_regular_readonly(&link).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_operations_require_a_directory() {
        let file = std::env::current_exe().unwrap();
        assert!(
            open_directory(file.parent().unwrap())
                .unwrap()
                .metadata()
                .unwrap()
                .is_dir()
        );
        assert_eq!(
            open_directory(&file).unwrap_err().kind(),
            io::ErrorKind::NotADirectory
        );
        assert_eq!(
            sync_directory(&file).unwrap_err().kind(),
            io::ErrorKind::NotADirectory
        );
        assert_eq!(
            open_directory(Path::new("")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
