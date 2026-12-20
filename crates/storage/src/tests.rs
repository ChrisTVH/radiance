use crate::{ConfirmedFile, PartialFile};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let directory = std::env::temp_dir();
        for _ in 0..128 {
            let serial = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(
                "radiance-storage-test-{}-{serial:016x}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("could not create test directory: {error}"),
            }
        }
        panic!("could not allocate test directory");
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn confirmed_files_are_removed_only_when_unchanged() {
    let directory = TestDirectory::new();
    let path = directory.0.join("selected");
    assert!(ConfirmedFile::capture(&path).unwrap().is_none());
    fs::write(&path, b"original").unwrap();
    let captured = ConfirmedFile::capture(&path).unwrap().unwrap();
    fs::rename(&path, directory.0.join("moved")).unwrap();
    fs::write(&path, b"unrelated").unwrap();
    assert!(captured.remove().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"unrelated");
    let captured = ConfirmedFile::capture(&path).unwrap().unwrap();
    fs::write(&path, b"edited").unwrap();
    assert!(captured.remove().is_err());
    let link = directory.0.join("link");
    symlink(&path, &link).unwrap();
    assert!(ConfirmedFile::capture(&link).is_err());
    ConfirmedFile::capture(&path)
        .unwrap()
        .unwrap()
        .remove()
        .unwrap();
    assert!(!path.exists());
    assert!(fs::symlink_metadata(link).unwrap().is_symlink());
}

#[test]
fn explicit_directory_spelling_is_not_created_as_a_file() {
    let directory = TestDirectory::new();
    for name in ["album/", "album/.", "album/.."] {
        assert_eq!(
            PartialFile::create(&directory.0.join(name))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
}

#[test]
fn publish_makes_complete_bytes_visible_and_removes_temporary_name() {
    let directory = TestDirectory::new();
    let destination = directory.0.join("archive");
    let mut transfer = PartialFile::create(&destination).unwrap();
    transfer.write_all(b"complete contents").unwrap();
    assert!(!destination.exists());
    transfer.publish().unwrap();
    assert_eq!(fs::read(&destination).unwrap(), b"complete contents");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

#[test]
fn failed_or_abandoned_transfer_never_creates_a_destination() {
    let directory = TestDirectory::new();
    let destination = directory.0.join("archive");
    {
        let mut transfer = PartialFile::create(&destination).unwrap();
        transfer.write_all(b"partial").unwrap();
    }
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
}

#[test]
fn destination_created_mid_transfer_is_not_replaced() {
    let directory = TestDirectory::new();
    let destination = directory.0.join("archive");
    let mut transfer = PartialFile::create(&destination).unwrap();
    transfer.write_all(b"download").unwrap();
    fs::write(&destination, b"original").unwrap();
    assert_eq!(
        transfer.publish().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&destination).unwrap(), b"original");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

#[test]
fn an_existing_dangling_symlink_is_not_followed() {
    let directory = TestDirectory::new();
    let destination = directory.0.join("archive");
    let missing = directory.0.join("missing");
    symlink(&missing, &destination).unwrap();
    assert_eq!(
        PartialFile::create(&destination).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(!missing.exists());
    assert_eq!(fs::read_link(&destination).unwrap(), missing);
}

#[test]
fn two_transfers_use_different_temporaries() {
    let directory = TestDirectory::new();
    let destination = directory.0.join("archive");
    let first = PartialFile::create(&destination).unwrap();
    let second = PartialFile::create(&destination).unwrap();
    assert_ne!(first.temporary, second.temporary);
    first.publish().unwrap();
    assert_eq!(
        second.publish().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
}
