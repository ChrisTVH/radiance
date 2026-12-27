//! Parent-owned private display socket directory.
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// The owner keeps this guard until the compositor and its client have exited.
pub struct DisplaySocket {
    _directory: tempfile::TempDir,
    path: PathBuf,
}
impl DisplaySocket {
    pub fn new() -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("radiance-wl-")
            .permissions(fs::Permissions::from_mode(0o700));
        #[cfg(all(feature = "desktop", feature = "browser-storage"))]
        let directory = Self::source_compatible_directory(&builder, &tempfile::env::temp_dir())?;
        #[cfg(not(all(feature = "desktop", feature = "browser-storage")))]
        let directory = builder.tempdir()?;
        let path = directory.path().join("wayland");
        Ok(Self {
            _directory: directory,
            path,
        })
    }

    #[cfg(all(feature = "desktop", feature = "browser-storage"))]
    fn source_compatible_directory(
        builder: &tempfile::Builder<'_, '_>,
        preferred: &Path,
    ) -> io::Result<tempfile::TempDir> {
        // Resolve aliases before creating the guard, so both the Wayland
        // socket and the private D-Bus socket have the same canonical owner.
        let directory = builder.tempdir_in(preferred.canonicalize()?)?;
        if super::super::source_bus::compatible_display_directory(directory.path()) {
            return Ok(directory);
        }
        // A valid TMPDIR may contain non-ASCII characters or be too long for
        // the source endpoint. Keep the browser usable without a public
        // accessibility fallback by using a short private local path.
        drop(directory);
        let directory = builder.tempdir_in(Path::new("/tmp").canonicalize()?)?;
        if !super::super::source_bus::compatible_display_directory(directory.path()) {
            return Err(io::Error::other(
                "private browser socket directory unavailable",
            ));
        }
        Ok(directory)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(all(test, feature = "desktop", feature = "browser-storage"))]
mod display_directory_tests {
    use super::*;

    fn builder() -> tempfile::Builder<'static, 'static> {
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("radiance-wl-")
            .permissions(fs::Permissions::from_mode(0o700));
        builder
    }

    #[test]
    fn canonical_usable_preferred_directory_is_retained() {
        let parent = tempfile::tempdir_in("/tmp").unwrap();
        let alias = parent.path().join("alias");
        let destination = parent.path().join("actual");
        fs::create_dir(&destination).unwrap();
        std::os::unix::fs::symlink(&destination, &alias).unwrap();
        let directory = DisplaySocket::source_compatible_directory(&builder(), &alias).unwrap();
        assert_eq!(
            directory.path().parent(),
            Some(destination.canonicalize().unwrap().as_path())
        );
        assert!(super::super::super::source_bus::compatible_display_directory(directory.path()));
    }

    #[test]
    fn unusual_preferred_directory_uses_short_private_guard() {
        let parent = tempfile::tempdir_in("/tmp").unwrap();
        let unusual = parent.path().join("with space");
        fs::create_dir(&unusual).unwrap();
        let directory = DisplaySocket::source_compatible_directory(&builder(), &unusual).unwrap();
        assert_eq!(
            directory.path().parent(),
            Some(Path::new("/tmp").canonicalize().unwrap().as_path())
        );
        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let path = directory.path().to_owned();
        assert!(super::super::super::source_bus::compatible_display_directory(&path));
        assert_eq!(fs::read_dir(&unusual).unwrap().count(), 0);
        drop(directory);
        assert!(!path.exists());
    }
}
