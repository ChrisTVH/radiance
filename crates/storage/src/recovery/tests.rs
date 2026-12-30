use super::journal::{read_record, write_record};
use super::*;
use std::fs::OpenOptions;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

// Frozen output of the pre-split recovery.rs Record::encode for these synthetic fields.
const LEGACY_V1: &[u8] = &[
    0x52, 0x41, 0x44, 0x49, 0x41, 0x4e, 0x43, 0x45, 0x01, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
    0x07, 0x08, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
    0x77, 0x88, 0x80, 0x70, 0x60, 0x50, 0x40, 0x30, 0x20, 0x10, 0x31, 0x00, 0x00, 0x00, 0x2f, 0x76,
    0x61, 0x72, 0x2f, 0x74, 0x6d, 0x70, 0x2f, 0x72, 0x61, 0x2d, 0xff, 0x2f, 0x2e, 0x72, 0x61, 0x64,
    0x69, 0x61, 0x6e, 0x63, 0x65, 0x2d, 0x31, 0x32, 0x33, 0x2d, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35,
    0x36, 0x37, 0x38, 0x39, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x2e, 0x70, 0x61, 0x72, 0x74, 0x18,
    0x00, 0x00, 0x00, 0x2f, 0x76, 0x61, 0x72, 0x2f, 0x74, 0x6d, 0x70, 0x2f, 0x72, 0x61, 0x2d, 0xff,
    0x2f, 0x66, 0x69, 0x6c, 0x65, 0x2d, 0xfe, 0x2e, 0x62, 0x69, 0x6e, 0x1c, 0x00, 0x00, 0x00, 0x68,
    0x74, 0x74, 0x70, 0x73, 0x3a, 0x2f, 0x2f, 0x65, 0x78, 0x61, 0x6d, 0x70, 0x6c, 0x65, 0x2e, 0x74,
    0x65, 0x73, 0x74, 0x2f, 0x61, 0x72, 0x63, 0x68, 0x69, 0x76, 0x65, 0x08, 0x00, 0x00, 0x00, 0x22,
    0x6c, 0x65, 0x67, 0x61, 0x63, 0x79, 0x22,
];

#[test]
fn preserves_legacy_v1_journal_with_non_utf8_paths() {
    let record = Record::decode(LEGACY_V1).unwrap();
    assert_eq!(
        record.temporary.as_os_str().as_bytes(),
        b"/var/tmp/ra-\xff/.radiance-123-0123456789abcdef.part"
    );
    assert_eq!(
        record.destination.as_os_str().as_bytes(),
        b"/var/tmp/ra-\xff/file-\xfe.bin"
    );
    assert_eq!(record.url, "https://example.test/archive");
    assert_eq!(record.etag, "\"legacy\"");
    assert_eq!(record.total, 0x0807_0605_0403_0201);
    assert_eq!(record.committed, 0x0102_0304_0506_0708);
    assert_eq!(
        record.identity.unix_parts(),
        (0x8877_6655_4433_2211, 0x1020_3040_5060_7080)
    );
    assert!(!record.publishing);
    assert_eq!(record.encode().unwrap(), LEGACY_V1);
}

const URL: &str = "https://example.test/archive?private=do-not-log";
const ETAG: &str = "\"stable\"";

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        loop {
            let id = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
            let base =
                std::env::temp_dir().join(format!("radiance-recovery-{}-{id}", std::process::id()));
            let mut builder = fs::DirBuilder::new();
            use std::os::unix::fs::DirBuilderExt;
            match builder.mode(0o700).create(&base) {
                Ok(()) => return Self(base),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create scratch directory: {e}"),
            }
        }
    }
    fn journal(&self) -> PathBuf {
        self.0.join("checkpoint")
    }
    fn destination(&self) -> PathBuf {
        self.0.join("archive")
    }
    fn enroll(&self, total: u64) -> RecoverablePartial {
        PartialFile::create(&self.destination())
            .unwrap()
            .enroll(&self.journal(), URL, ETAG, total)
            .unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn partial(journal: &Path) -> RecoverablePartial {
    let Recovery::Partial(value) = RecoverablePartial::open(journal).unwrap() else {
        panic!("expected recoverable partial");
    };
    value
}

#[test]
fn journal_requires_a_file_spelling() {
    let scratch = Scratch::new();
    for suffix in ["/", "/.", "/.."] {
        let mut path = scratch.journal().into_os_string();
        path.push(suffix);
        assert!(journal_path(&PathBuf::from(path)).is_err());
    }
    assert_eq!(journal_path(&scratch.journal()).unwrap(), scratch.journal());
}

#[test]
fn empty_checkpoint_cleanup_preserves_written_bytes_and_published_empty_files() {
    let scratch = Scratch::new();
    let cleanup = || discard_empty_checkpoint(&scratch.journal(), &scratch.destination());
    let part = scratch.enroll(8);
    assert_eq!(cleanup().unwrap_err().kind(), ErrorKind::WouldBlock);
    drop(part);
    assert!(cleanup().unwrap());
    assert!(!cleanup().unwrap());

    let mut part = scratch.enroll(8);
    part.write_all(b"x").unwrap();
    drop(part);
    assert!(!cleanup().unwrap());
    assert!(scratch.journal().exists());
    assert!(discard_checkpoint(&scratch.journal(), &scratch.destination(), false).unwrap());

    scratch.enroll(0).publish().unwrap();
    assert!(!cleanup().unwrap());
    assert!(scratch.destination().is_file());
}

#[test]
fn discard_finishes_when_only_the_journal_remains() {
    let scratch = Scratch::new();
    let data_dir = scratch.0.join("downloads");
    fs::create_dir(&data_dir).unwrap();
    let journal = scratch.journal();
    let destination = data_dir.join("archive");
    let mut transfer = PartialFile::create(&destination)
        .unwrap()
        .enroll(&journal, URL, ETAG, 8)
        .unwrap();
    transfer.write_all(b"abc").unwrap();
    transfer.checkpoint().unwrap();
    let temporary = transfer.record.temporary.clone();
    drop(transfer);
    fs::remove_file(temporary).unwrap();

    assert!(discard_checkpoint(&journal, &destination, false).unwrap());
    assert!(!journal.exists());
    assert!(!destination.exists());
    assert!(!discard_checkpoint(&journal, &destination, false).unwrap());
}

#[test]
fn discard_rejects_a_busy_checkpoint_and_removes_only_its_partial() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    assert!(!discard_checkpoint(&journal, &destination, false).unwrap());
    let mut transfer = scratch.enroll(8);
    transfer.write_all(b"abc").unwrap();
    transfer.checkpoint().unwrap();
    transfer.write_all(b"de").unwrap();
    let part = transfer.record.temporary.clone();
    assert_eq!(
        discard_checkpoint(&journal, &destination, false)
            .unwrap_err()
            .kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(fs::read(&part).unwrap(), b"abcde");
    drop(transfer);
    assert!(discard_checkpoint(&journal, &scratch.0.join("other"), true).is_err());
    assert!(journal.exists());
    assert_eq!(fs::read(&part).unwrap(), b"abcde");
    assert!(discard_checkpoint(&journal, &destination, false).unwrap());
    assert!(!journal.exists());
    assert!(!part.exists());
    assert!(!destination.exists());
}

#[test]
fn published_checkpoint_requires_explicit_permission_and_matching_file() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    assert_eq!(
        discard_checkpoint(&journal, &destination, false)
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&destination).unwrap(), b"abc");
    assert!(discard_checkpoint(&journal, &destination, true).unwrap());
    assert!(!journal.exists());
    assert!(!destination.exists());

    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    fs::rename(&destination, scratch.0.join("original")).unwrap();
    fs::write(&destination, b"xyz").unwrap();
    assert!(discard_checkpoint(&journal, &destination, true).is_err());
    assert_eq!(fs::read(&destination).unwrap(), b"xyz");
    assert!(journal.exists());
}

#[test]
fn overlong_replacement_metadata_is_rejected_before_reading() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let mut transfer = scratch.enroll(8);
    transfer.write_all(b"abcde").unwrap();
    transfer.checkpoint().unwrap();
    drop(transfer);
    let mut transfer = partial(&journal);
    let url = format!("https://example.test/{}", "a".repeat(65_536));
    let mut source = &b"abcdefgh"[..];

    let error = transfer
        .verify_and_replace_source(&url, ETAG, &mut source, &AtomicBool::new(false))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(source, b"abcdefgh");
    assert_eq!(read_record(&journal).unwrap().url, URL);
    assert_eq!(transfer.offset(), 5);
}

#[test]
fn confirmed_checkpoint_requires_the_current_snapshot() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &destination, None).is_err());

    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    fs::write(&destination, b"xyz").unwrap();
    fs::File::open(&destination)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &destination, Some(&confirmed)).is_err());
    assert!(journal.is_file());
    assert_eq!(fs::read(&destination).unwrap(), b"xyz");
    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &destination, Some(&confirmed)).unwrap());
    assert!(!journal.exists());
    assert!(!destination.exists());
}

#[test]
fn confirmed_published_file_can_have_user_selected_permissions() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();

    let stale = ConfirmedFile::capture(&destination).unwrap().unwrap();
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &destination, Some(&stale)).is_err());
    assert_eq!(fs::read(&destination).unwrap(), b"abc");
    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &destination, Some(&confirmed)).unwrap());
    assert!(!journal.exists());
    assert!(!destination.exists());
}

#[test]
fn confirmed_checkpoint_cleans_journal_for_an_already_removed_file() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    fs::remove_file(&destination).unwrap();

    assert!(discard_confirmed_checkpoint(&journal, &destination, None).unwrap());
    assert!(!journal.exists());
}

#[test]
fn replacement_source_updates_only_after_the_entire_prefix_matches() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let mut transfer = scratch.enroll(8);
    transfer.write_all(b"abcde").unwrap();
    transfer.checkpoint().unwrap();
    let path = transfer.record.temporary.clone();
    drop(transfer);
    let mut transfer = partial(&journal);
    let new_url = "https://example.test/replacement";
    let new_tag = "\"new\"";
    let stop = AtomicBool::new(false);

    for (mut source, kind) in [
        (&b"abXdefgh"[..], ErrorKind::InvalidData),
        (&b"ab"[..], ErrorKind::UnexpectedEof),
    ] {
        assert_eq!(
            transfer
                .verify_and_replace_source(new_url, new_tag, &mut source, &stop)
                .unwrap_err()
                .kind(),
            kind
        );
        let record = read_record(&journal).unwrap();
        assert_eq!(record.url, URL);
        assert_eq!(record.etag, ETAG);
        assert_eq!(fs::read(&path).unwrap(), b"abcde");
    }

    let mut source = &b"abcdefgh"[..];
    let paused = AtomicBool::new(true);
    assert_eq!(
        transfer
            .verify_and_replace_source(new_url, new_tag, &mut source, &paused)
            .unwrap_err()
            .kind(),
        ErrorKind::ConnectionAborted
    );
    assert_eq!(source, b"abcdefgh");
    assert_eq!(read_record(&journal).unwrap().url, URL);

    transfer
        .verify_and_replace_source(new_url, new_tag, &mut source, &stop)
        .unwrap();
    assert_eq!(source, b"fgh");
    assert_eq!(transfer.url(), new_url);
    assert_eq!(transfer.offset(), 5);
    assert_eq!(read_record(&journal).unwrap().etag, new_tag);
    assert_eq!(fs::read(&path).unwrap(), b"abcde");
    transfer.write_all(source).unwrap();
    transfer.publish().unwrap();
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"abcdefgh");
}

#[test]
fn restart_truncates_only_uncheckpointed_bytes_and_finishes_without_overwrite() {
    let scratch = Scratch::new();
    let mut first = scratch.enroll(8);
    first.write_all(b"abc").unwrap();
    assert_eq!(first.checkpoint().unwrap(), 3);
    first.write_all(b"xx").unwrap();
    let temporary = first.record.temporary.clone();
    assert_eq!(
        radiance_platform::fs::unix_mode(&fs::metadata(scratch.journal()).unwrap()) & 0o777,
        0o600
    );
    drop(first);
    let mut reopened = partial(&scratch.journal());
    assert_eq!(reopened.offset(), 3);
    assert_eq!(reopened.total(), 8);
    assert_eq!(reopened.etag(), ETAG);
    assert_eq!(reopened.url(), URL);
    assert!(!format!("{reopened:?}").contains("do-not-log"));
    assert_eq!(fs::read(&temporary).unwrap(), b"abc");
    assert!(!scratch.destination().exists());
    reopened.write_all(b"defgh").unwrap();
    reopened.publish().unwrap();
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"abcdefgh");
    assert!(!temporary.exists());
    assert!(matches!(
        RecoverablePartial::open(&scratch.journal()).unwrap(),
        Recovery::Published { total: 8, .. }
    ));
}

#[test]
fn rejects_concurrent_reconciliation_and_duplicate_enrollment() {
    let scratch = Scratch::new();
    let mut first = scratch.enroll(8);
    first.write_all(b"abc").unwrap();
    first.checkpoint().unwrap();
    first.write_all(b"de").unwrap();
    let busy = RecoverablePartial::open(&scratch.journal()).unwrap_err();
    assert_eq!(busy.kind(), ErrorKind::WouldBlock);
    let duplicate = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll(&scratch.journal(), URL, ETAG, 8)
        .unwrap_err();
    assert_eq!(duplicate.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&first.record.temporary).unwrap(), b"abcde");
    drop(first);
    assert_eq!(partial(&scratch.journal()).offset(), 3);
}

#[test]
fn never_repairs_a_missing_short_or_replaced_partial() {
    for broken in ["short", "missing", "replaced", "symlink"] {
        let scratch = Scratch::new();
        let mut transfer = scratch.enroll(8);
        transfer.write_all(b"abcd").unwrap();
        transfer.checkpoint().unwrap();
        let path = transfer.record.temporary.clone();
        drop(transfer);
        match broken {
            "missing" => fs::remove_file(&path).unwrap(),
            "short" => OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(1)
                .unwrap(),
            "replaced" => {
                fs::rename(&path, scratch.0.join("original")).unwrap();
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .unwrap()
                    .write_all(b"unrelated data")
                    .unwrap();
            }
            _ => {
                fs::remove_file(&path).unwrap();
                fs::write(scratch.0.join("other"), b"keep").unwrap();
                symlink(scratch.0.join("other"), &path).unwrap();
            }
        }
        assert_eq!(
            RecoverablePartial::open(&scratch.journal())
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData,
            "{broken}"
        );
        assert_eq!(read_record(&scratch.journal()).unwrap().committed, 4);
        assert!(!scratch.destination().exists());
    }
}

#[test]
fn full_unverified_body_keeps_one_byte_to_revalidate() {
    for legacy in [false, true] {
        let scratch = Scratch::new();
        let mut transfer = scratch.enroll(3);
        transfer.write_all(b"abc").unwrap();
        if legacy {
            transfer.partial.file.sync_all().unwrap();
            transfer.record.committed = 3;
            write_record(&scratch.journal(), &transfer.record, true).unwrap();
        } else {
            assert_eq!(transfer.checkpoint().unwrap(), 2);
        }
        let path = transfer.record.temporary.clone();
        drop(transfer);
        let mut resumed = partial(&scratch.journal());
        assert_eq!(resumed.offset(), 2);
        assert_eq!(
            fs::read(path).unwrap(),
            &b"abc"[..if legacy { 3 } else { 2 }]
        );
        resumed.write_all(b"c").unwrap();
        resumed.publish().unwrap();
        assert_eq!(fs::read(scratch.destination()).unwrap(), b"abc");
    }
}

#[test]
fn checkpoint_preserves_a_validated_body_awaiting_publication() {
    let scratch = Scratch::new();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.save(true).unwrap();
    drop(transfer);

    let mut recovered = partial(&scratch.journal());
    assert_eq!(recovered.checkpoint().unwrap(), 3);
    drop(recovered);
    let recovered = partial(&scratch.journal());
    assert!(recovered.ready_to_publish());
    recovered.publish().unwrap();
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"abc");
}

#[test]
fn recognizes_link_after_crash_and_cleans_up_only_the_matching_partial() {
    let scratch = Scratch::new();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.save(true).unwrap();
    let temp = transfer.record.temporary.clone();
    fs::hard_link(&temp, scratch.destination()).unwrap();
    drop(transfer);
    assert!(matches!(
        RecoverablePartial::open(&scratch.journal()).unwrap(),
        Recovery::Published { total: 3, .. }
    ));
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"abc");
    assert!(!temp.exists());
}

#[test]
fn reconciliation_and_confirmed_removal_accept_the_published_file_permissions() {
    for remove in [false, true] {
        let scratch = Scratch::new();
        let destination = scratch.destination();
        let journal = scratch.journal();
        let mut transfer = scratch.enroll(3);
        transfer.write_all(b"abc").unwrap();
        transfer.save(true).unwrap();
        let temporary = transfer.record.temporary.clone();
        fs::hard_link(&temporary, &destination).unwrap();
        drop(transfer);
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o640)).unwrap();

        if remove {
            let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
            assert!(
                discard_confirmed_checkpoint(&journal, &destination, Some(&confirmed)).unwrap()
            );
            assert!(!destination.exists() && !journal.exists());
        } else {
            assert!(matches!(
                RecoverablePartial::open(&journal).unwrap(),
                Recovery::Published { total: 3, .. }
            ));
            assert_eq!(fs::read(&destination).unwrap(), b"abc");
        }
        assert!(!temporary.exists());
    }
}

#[test]
fn publication_requires_complete_bytes_and_preserves_collisions() {
    let scratch = Scratch::new();
    let mut transfer = scratch.enroll(4);
    assert!(transfer.write_all(b"oversized").is_err());
    transfer.write_all(b"ab").unwrap();
    transfer.checkpoint().unwrap();
    assert!(transfer.publish().is_err());
    let mut transfer = partial(&scratch.journal());
    transfer.write_all(b"cd").unwrap();
    fs::write(scratch.destination(), b"keep").unwrap();
    let temporary = transfer.record.temporary.clone();
    assert_eq!(
        transfer.publish().unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"keep");
    assert_eq!(fs::read(&temporary).unwrap(), b"abcd");
    assert_eq!(
        RecoverablePartial::open(&scratch.journal())
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );

    // The foreign file blocks publication, not an explicit discard of the partial.
    assert!(discard_checkpoint(&scratch.journal(), &scratch.destination(), false).unwrap());
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"keep");
    assert!(!temporary.exists());
    assert!(!scratch.journal().exists());
}

#[test]
fn custom_partial_publication_reconciles_a_cross_device_commit() {
    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, UNIX_EPOCH};

    let scratch = Scratch::new();
    let staging_root = PathBuf::from("/dev/shm");
    let Ok(other) = fs::metadata(&staging_root) else {
        return;
    };
    if other.dev() == fs::metadata(&scratch.0).unwrap().dev() {
        return;
    }
    let serial = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
    let staging =
        Scratch(staging_root.join(format!("radiance-test-{}-{serial}", std::process::id())));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging.0)
        .unwrap();
    let journal = scratch.journal();
    let target = scratch.destination();
    let date = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let mut transfer = PartialFile::create_in(&target, Some(&staging.0))
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.remember_remote_modified(Some(date)).unwrap();
    transfer.write_all(b"ab").unwrap();
    transfer.checkpoint().unwrap();
    drop(transfer);
    let mut reopened = partial(&journal);
    assert_eq!(reopened.remote_modified(), Some(date));
    reopened.remember_remote_modified(None).unwrap();
    reopened.write_all(b"c").unwrap();
    reopened.set_modified(date).unwrap();
    fs::write(&target, b"original").unwrap();
    assert_eq!(
        reopened.publish().unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&target).unwrap(), b"original");
    fs::remove_file(&target).unwrap();
    let reopened = partial(&journal);
    assert!(reopened.ready_to_publish());
    reopened.publish().unwrap();
    assert!(matches!(
        RecoverablePartial::open(&journal).unwrap(),
        Recovery::Published { total: 3, .. }
    ));
    assert_eq!(fs::read(&target).unwrap(), b"abc");
    assert_eq!(fs::metadata(&target).unwrap().modified().unwrap(), date);
    assert!(fs::read_dir(&staging.0).unwrap().next().is_none());
    let confirmed = crate::ConfirmedFile::capture(&target).unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &target, confirmed.as_ref()).unwrap());
    assert!(!target.exists());

    let mut transfer = PartialFile::create_in(&target, Some(&staging.0))
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.write_all(b"xyz").unwrap();
    transfer.save(true).unwrap();
    let mut stage = transfer.partial.copy_to_destination().unwrap();
    let temporary = transfer.record.temporary.clone();
    let stage_path = stage.temporary.clone();
    transfer.record.stage = Some((stage_path.clone(), stage.identity));
    write_record(&journal, &transfer.record, true).unwrap();
    fs::hard_link(&stage_path, &target).unwrap();
    stage.keep = true;
    drop(stage);
    drop(transfer);
    // Both staging paths still exist as they would after a crash at commit.
    assert!(temporary.exists() && stage_path.exists());
    assert!(matches!(
        RecoverablePartial::open(&journal).unwrap(),
        Recovery::Published { total: 3, .. }
    ));
    assert!(!temporary.exists() && !stage_path.exists());
    assert_eq!(fs::read(&target).unwrap(), b"xyz");
}

#[test]
fn resuming_after_an_interrupted_publication_cleans_only_the_recorded_stage() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let target = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.save(true).unwrap();
    let mut stage = PartialFile::create(&target).unwrap();
    stage.write_all(b"a").unwrap();
    let stage_path = stage.temporary.clone();
    transfer.record.stage = Some((stage_path.clone(), stage.identity));
    write_record(&journal, &transfer.record, true).unwrap();
    stage.keep = true;
    drop(stage);
    drop(transfer);
    assert_eq!(fs::read(&stage_path).unwrap(), b"a");
    partial(&journal).publish().unwrap();
    assert!(!stage_path.exists());
    assert_eq!(fs::read(&target).unwrap(), b"abc");
}

#[test]
fn browser_marker_blocks_plaintext_enrollment_and_legacy_open_without_keyring() {
    let scratch = Scratch::new();
    let journal = scratch.0.join("42.resume");
    let marker = scratch.0.join("42.browser-source");
    let mut part = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll(&journal, URL, ETAG, 8)
        .unwrap();
    part.write_all(b"abc").unwrap();
    part.checkpoint().unwrap();
    drop(part);
    radiance_platform::fs::create_new_private(&marker).unwrap();
    let original = fs::read(&journal).unwrap();
    assert!(checkpoint_is_protected(&journal).unwrap());
    assert_eq!(
        inspect_protected_checkpoint(&journal, false)
            .unwrap()
            .unwrap()
            .received,
        3
    );
    assert!(RecoverablePartial::open_unprotected(&journal).is_err());
    assert!(RecoverablePartial::open(&journal).is_err());
    assert!(discard_checkpoint(&journal, &scratch.destination(), false).is_err());
    assert_eq!(fs::read(&journal).unwrap(), original);

    let new_journal = scratch.0.join("43.resume");
    radiance_platform::fs::create_new_private(&scratch.0.join("43.browser-source")).unwrap();
    assert!(
        PartialFile::create(&scratch.0.join("other"))
            .unwrap()
            .enroll(&new_journal, URL, ETAG, 8)
            .is_err()
    );
    assert!(!new_journal.exists());
}

#[test]
fn durable_protection_marker_rejects_legacy_and_plaintext_downgrade_without_wallet() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let part = scratch.enroll(8);
    drop(part);
    let original = fs::read(&journal).unwrap();
    journal::mark_protected(&journal).unwrap();
    assert!(checkpoint_is_protected(&journal).unwrap());
    assert!(inspect_protected_checkpoint(&journal, true).is_err());
    assert!(RecoverablePartial::open(&journal).is_err());
    assert!(RecoverablePartial::open_protected(&journal).is_err());
    assert!(authenticate_protected_checkpoint(&journal).is_err());
    assert!(discard_checkpoint(&journal, &scratch.destination(), false).is_err());
    assert_eq!(fs::read(&journal).unwrap(), original);
}

#[test]
fn absent_checkpoint_distinguishes_provenance_from_durable_protection() {
    let scratch = Scratch::new();
    let journal = scratch.0.join("42.resume");
    radiance_platform::fs::create_new_private(&scratch.0.join("42.browser-source")).unwrap();
    assert!(checkpoint_is_protected(&journal).unwrap());
    assert!(!checkpoint_requires_authentication(&journal).unwrap());
    assert!(!authenticate_protected_checkpoint(&journal).unwrap());
    assert!(!discard_checkpoint(&journal, &scratch.destination(), false).unwrap());
    journal::mark_protected(&journal).unwrap();
    assert!(checkpoint_requires_authentication(&journal).unwrap());
    assert!(authenticate_protected_checkpoint(&journal).is_err());
    assert!(discard_checkpoint(&journal, &scratch.destination(), false).is_err());
}

#[cfg(feature = "protected-journals")]
fn assert_isolated_keyring() {
    assert!(
        std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                "string:org.radiance.TestKeyring",
            ])
            .output()
            .is_ok_and(|output| output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
        "Use tools/bash/verification/test-browser-vault.sh",
    );
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn protected_checkpoint_migration_and_crash_prefixes() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("42.resume");
    let mut part = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll(&journal, URL, ETAG, 8)
        .unwrap();
    let partial = part.record.temporary.clone();
    part.write_all(b"abc").unwrap();
    part.checkpoint().unwrap();
    part.write_all(b"de").unwrap();
    drop(part);
    radiance_platform::fs::create_new_private(&scratch.0.join("42.browser-source")).unwrap();
    let plain = fs::read(&journal).unwrap();
    assert!(
        plain
            .windows(URL.len())
            .any(|window| window == URL.as_bytes())
    );
    assert_eq!(fs::metadata(&partial).unwrap().len(), 5);
    assert!(authenticate_protected_checkpoint(&journal).unwrap());
    let sealed = fs::read(&journal).unwrap();
    assert!(envelope::is_sealed(&sealed));
    assert!(
        !sealed
            .windows(URL.len())
            .any(|window| window == URL.as_bytes())
    );
    assert!(
        !sealed
            .windows(ETAG.len())
            .any(|window| window == ETAG.as_bytes())
    );
    assert_eq!(fs::metadata(&partial).unwrap().len(), 5); // migration didn't truncate
    assert_eq!(
        inspect_protected_checkpoint(&journal, false)
            .unwrap()
            .unwrap()
            .received,
        3
    );
    assert!(journal::protected_marker(&journal).unwrap());

    // Simulate a crash after the durable v3 rename and before marker publication.
    fs::remove_file(journal.with_extension("resume-protected")).unwrap();
    assert!(checkpoint_is_protected(&journal).unwrap());
    let mut resumed = self::partial(&journal);
    assert!(journal::protected_marker(&journal).unwrap());
    assert_eq!(resumed.offset(), 3);
    assert_eq!(resumed.url(), URL);
    assert_eq!(resumed.etag(), ETAG);
    assert_eq!(fs::metadata(&partial).unwrap().len(), 3);
    resumed.write_all(b"def").unwrap();
    assert_eq!(resumed.checkpoint().unwrap(), 6);
    let before_replacement = fs::read(&journal).unwrap();
    let replacement_url = "https://example.test/replacement?token=synthetic";
    let replacement_etag = "\"new-tag\"";
    let mut source = &b"abcdefgh"[..];
    resumed
        .verify_and_replace_source(
            replacement_url,
            replacement_etag,
            &mut source,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(source, b"gh");
    let after_replacement = fs::read(&journal).unwrap();
    let record_key = |bytes: &[u8]| {
        let length = u32::from_le_bytes(bytes[9..13].try_into().unwrap()) as usize;
        bytes[13 + length + 8..13 + length + 24].to_vec()
    };
    assert_eq!(
        record_key(&before_replacement),
        record_key(&after_replacement)
    );
    assert_ne!(before_replacement, after_replacement);
    assert!(
        !after_replacement
            .windows(replacement_url.len())
            .any(|window| window == replacement_url.as_bytes())
    );
    assert!(
        !after_replacement
            .windows(replacement_etag.len())
            .any(|window| window == replacement_etag.as_bytes())
    );
    drop(resumed);

    // Authenticated inner Record must match every public hint field, and the
    // envelope cannot be substituted at a different checkpoint pathname.
    let sealed = fs::read(&journal).unwrap();
    let other = scratch.0.join("43.resume");
    journal::write_private(&other, &sealed, false).unwrap();
    assert!(RecoverablePartial::open(&other).is_err());
    let mut tampered = sealed.clone();
    tampered[13] ^= 1; // first byte of received hint
    journal::write_private(&journal, &tampered, true).unwrap();
    assert!(RecoverablePartial::open(&journal).is_err());
    assert!(discard_checkpoint(&journal, &scratch.destination(), false).is_err());
    assert_eq!(fs::metadata(&partial).unwrap().len(), 6);
    assert_eq!(fs::read(&journal).unwrap(), tampered);

    // Restoring a previously published plaintext record must not downgrade it.
    journal::write_private(&journal, &plain, true).unwrap();
    assert!(RecoverablePartial::open_protected(&journal).is_err());
    assert_eq!(fs::read(&journal).unwrap(), plain);
    journal::write_private(&journal, &sealed, true).unwrap();
    let mut resumed = self::partial(&journal);
    assert_eq!(resumed.url(), replacement_url);
    assert_eq!(resumed.etag(), replacement_etag);
    resumed.write_all(b"gh").unwrap();
    resumed.publish().unwrap();
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"abcdefgh");
    assert!(matches!(
        RecoverablePartial::open(&journal).unwrap(),
        Recovery::Published { total: 8, .. }
    ));
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn completed_legacy_browser_checkpoint_can_migrate_without_rewriting_download() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("12.resume");
    let mut part = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    part.write_all(b"abc").unwrap();
    part.publish().unwrap();
    let identity = Identity::from_metadata(&fs::metadata(scratch.destination()).unwrap());
    radiance_platform::fs::create_new_private(&scratch.0.join("12.browser-source")).unwrap();
    assert!(matches!(
        RecoverablePartial::open_protected(&journal).unwrap(),
        Recovery::Published { total: 3, .. }
    ));
    assert!(identity.matches(&scratch.destination()));
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"abc");
    assert!(envelope::is_sealed(&fs::read(&journal).unwrap()));
    assert!(journal::protected_marker(&journal).unwrap());
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn prepared_protected_enrollment_and_missing_key_fail_closed() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("1.resume");
    let prepared = PreparedCheckpoint::new(&journal).unwrap();
    assert!(!journal.exists());
    let mut part = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll_prepared(&journal, URL, ETAG, 8, prepared)
        .unwrap();
    part.write_all(b"abc").unwrap();
    part.checkpoint().unwrap();
    let partial = part.record.temporary.clone();
    drop(part);
    let sealed = fs::read(&journal).unwrap();
    let hint_length = u32::from_le_bytes(sealed[9..13].try_into().unwrap()) as usize;
    let mut missing_key = sealed.clone();
    // Key ID begins immediately after the inner ciphertext magic.
    missing_key[13 + hint_length + 8..13 + hint_length + 24].fill(0);
    journal::write_private(&journal, &missing_key, true).unwrap();
    assert!(checkpoint_is_protected(&journal).unwrap());
    assert_eq!(
        inspect_protected_checkpoint(&journal, false)
            .unwrap()
            .unwrap()
            .received,
        3
    );
    assert_eq!(
        authenticate_protected_checkpoint(&journal)
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    assert!(RecoverablePartial::open_protected(&journal).is_err());
    assert!(discard_checkpoint(&journal, &scratch.destination(), false).is_err());
    assert_eq!(fs::read(&journal).unwrap(), missing_key);
    assert_eq!(fs::read(&partial).unwrap(), b"abc");
}

#[test]
fn missing_protected_publication_rejects_unprotected_incomplete_and_reappearing_data() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"ab").unwrap();
    transfer.checkpoint().unwrap();
    let partial = transfer.record.temporary.clone();
    drop(transfer);
    let legacy = journal.with_extension("browser-source");
    radiance_platform::fs::create_new_private(&legacy).unwrap();
    assert!(discard_missing_protected_publication(&journal, &destination).is_err());
    assert_eq!(fs::read(&partial).unwrap(), b"ab");
    fs::remove_file(&legacy).unwrap();
    let mut transfer = self::partial(&journal);
    transfer.write_all(b"c").unwrap();
    transfer.publish().unwrap();
    fs::remove_file(&destination).unwrap();
    assert!(discard_missing_protected_publication(&journal, &destination).is_err());
    radiance_platform::fs::create_new_private(&legacy).unwrap();
    let before = fs::read(&journal).unwrap();
    for path in [&destination, &partial] {
        fs::write(path, b"unrelated").unwrap();
        assert!(discard_missing_protected_publication(&journal, &destination).is_err());
        assert_eq!(fs::read(path).unwrap(), b"unrelated");
        assert_eq!(fs::read(&journal).unwrap(), before);
        fs::remove_file(path).unwrap();
    }
    assert!(discard_missing_protected_publication(&journal, &scratch.0.join("other")).is_err());
    assert!(!journal::protected_marker(&journal).unwrap());
    journal::mark_protected(&journal).unwrap();
    assert!(discard_missing_protected_publication(&journal, &destination).is_err());
    assert_eq!(fs::read(&journal).unwrap(), before);
}

#[test]
fn strict_protected_publication_discard_rejects_plain_and_missing_checkpoint() {
    let scratch = Scratch::new();
    let journal = scratch.journal();
    let destination = scratch.destination();
    let mut transfer = scratch.enroll(3);
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    let original = fs::read(&journal).unwrap();
    assert!(discard_confirmed_protected_publication(&journal, &destination, &confirmed).is_err());
    assert_eq!(fs::read(&journal).unwrap(), original);
    assert_eq!(fs::read(&destination).unwrap(), b"abc");
    assert!(
        discard_confirmed_protected_publication(
            &scratch.0.join("missing.resume"),
            &destination,
            &confirmed
        )
        .is_err()
    );
    assert_eq!(fs::read(&destination).unwrap(), b"abc");
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn strict_protected_publication_discard_authenticates_completed_identity_only() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("1.resume");
    let destination = scratch.destination();
    let mut transfer = PartialFile::create(&destination)
        .unwrap()
        .enroll_protected(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.write_all(b"ab").unwrap();
    transfer.checkpoint().unwrap();
    let partial = transfer.record.temporary.clone();
    drop(transfer);

    let unrelated = scratch.0.join("unrelated");
    fs::write(&unrelated, b"abc").unwrap();
    let unrelated_confirmation = ConfirmedFile::capture(&unrelated).unwrap().unwrap();
    let before = fs::read(&journal).unwrap();
    assert!(
        discard_confirmed_protected_publication(&journal, &destination, &unrelated_confirmation)
            .is_err()
    );
    assert_eq!(fs::read(&partial).unwrap(), b"ab");
    assert_eq!(fs::read(&journal).unwrap(), before);
    assert_eq!(fs::read(&unrelated).unwrap(), b"abc");

    let mut transfer = self::partial(&journal);
    transfer.write_all(b"c").unwrap();
    transfer.publish().unwrap();
    let before = fs::read(&journal).unwrap();
    assert!(
        discard_confirmed_protected_publication(&journal, &destination, &unrelated_confirmation)
            .is_err()
    );
    assert_eq!(fs::read(&journal).unwrap(), before);
    assert_eq!(fs::read(&destination).unwrap(), b"abc");

    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    assert!(discard_confirmed_protected_publication(&journal, &destination, &confirmed).unwrap());
    assert!(!destination.exists());
    assert!(!journal.exists());
    assert_eq!(fs::read(&unrelated).unwrap(), b"abc");
}

#[test]
fn strict_legacy_publication_discard_checks_completion_and_confirmation_before_migration() {
    let scratch = Scratch::new();
    let journal = scratch.0.join("1.resume");
    let destination = scratch.destination();
    let mut transfer = PartialFile::create(&destination)
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.write_all(b"ab").unwrap();
    transfer.checkpoint().unwrap();
    let partial = transfer.record.temporary.clone();
    drop(transfer);
    let unrelated = scratch.0.join("unrelated");
    fs::write(&unrelated, b"abc").unwrap();
    let unrelated_confirmation = ConfirmedFile::capture(&unrelated).unwrap().unwrap();
    // Even a correctly identified legacy marker must not authenticate an
    // incomplete checkpoint or trigger wallet access for an unrelated file.
    let browser_marker = journal.with_extension("browser-source");
    radiance_platform::fs::create_new_private(&browser_marker).unwrap();
    let plain = fs::read(&journal).unwrap();
    assert!(
        discard_confirmed_protected_publication(&journal, &destination, &unrelated_confirmation)
            .is_err()
    );
    assert_eq!(fs::read(&partial).unwrap(), b"ab");
    assert_eq!(fs::read(&journal).unwrap(), plain);
    assert!(!journal::protected_marker(&journal).unwrap());
    // Complete the fixture as an ordinary transfer, then identify it as legacy.
    fs::remove_file(&browser_marker).unwrap();
    let mut transfer = self::partial(&journal);
    transfer.write_all(b"c").unwrap();
    transfer.publish().unwrap();
    radiance_platform::fs::create_new_private(&browser_marker).unwrap();
    let plain = fs::read(&journal).unwrap();
    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    assert!(discard_confirmed_protected_publication(&journal, &unrelated, &confirmed).is_err());
    assert!(
        discard_confirmed_protected_publication(&journal, &destination, &unrelated_confirmation)
            .is_err()
    );
    // A publisher owning the final inode prevents both migration and deletion.
    let held = fs::File::open(&destination).unwrap();
    held.try_lock().unwrap();
    assert!(discard_confirmed_protected_publication(&journal, &destination, &confirmed).is_err());
    drop(held);
    fs::write(&destination, b"xyz").unwrap();
    assert!(discard_confirmed_protected_publication(&journal, &destination, &confirmed).is_err());
    assert_eq!(fs::read(&destination).unwrap(), b"xyz");
    assert_eq!(fs::read(&unrelated).unwrap(), b"abc");
    assert_eq!(fs::read(&journal).unwrap(), plain);
    assert!(!journal::protected_marker(&journal).unwrap());
    // A previously marked protected journal can never migrate a plaintext
    // substitute, even when the caller freshly confirms its destination.
    journal::mark_protected(&journal).unwrap();
    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    assert!(discard_confirmed_protected_publication(&journal, &destination, &confirmed).is_err());
    assert_eq!(fs::read(&journal).unwrap(), plain);
    assert_eq!(fs::read(&destination).unwrap(), b"xyz");
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn strict_legacy_publication_discard_migrates_only_the_confirmed_publication() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("1.resume");
    let destination = scratch.destination();
    let mut transfer = PartialFile::create(&destination)
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    radiance_platform::fs::create_new_private(&journal.with_extension("browser-source")).unwrap();
    let unrelated = scratch.0.join("unrelated");
    fs::write(&unrelated, b"abc").unwrap();
    let confirmed = ConfirmedFile::capture(&destination).unwrap().unwrap();
    assert!(!envelope::is_sealed(&fs::read(&journal).unwrap()));
    assert!(discard_confirmed_protected_publication(&journal, &destination, &confirmed).unwrap());
    assert!(!journal.exists());
    assert!(!destination.exists());
    assert_eq!(fs::read(&unrelated).unwrap(), b"abc");
    // Retirement still keeps the downgrade guard for this transfer ID.
    assert!(checkpoint_is_protected(&journal).unwrap());
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn retired_checkpoint_absence_is_authenticated_and_cannot_downgrade_enrollment() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("retired.resume");
    let target = scratch.destination();
    let marker = journal.with_extension("resume-protected");
    let mut part = PartialFile::create(&target)
        .unwrap()
        .enroll_protected(&journal, URL, ETAG, 8)
        .unwrap();
    part.write_all(b"abc").unwrap();
    part.checkpoint().unwrap();
    let plain = part.record.encode().unwrap();
    let temporary = part.record.temporary.clone();
    let prepared = PreparedCheckpoint::new(&journal).unwrap();
    drop(part);

    assert!(discard_checkpoint(&journal, &target, false).unwrap());
    assert!(!journal.exists());
    assert!(!temporary.exists());
    assert!(checkpoint_is_protected(&journal).unwrap());
    assert!(!checkpoint_requires_authentication(&journal).unwrap());
    assert!(!authenticate_protected_checkpoint(&journal).unwrap());
    assert!(!discard_checkpoint(&journal, &target, false).unwrap());
    let retirement = fs::read(&marker).unwrap();
    assert!(!retirement.is_empty());

    // Structural discovery does not grant authority. Corrupt ciphertext and
    // missing keys must reject absence before permitting another operation.
    let mut corrupt = retirement.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    journal::write_private(&marker, &corrupt, true).unwrap();
    assert!(!checkpoint_requires_authentication(&journal).unwrap());
    assert!(authenticate_protected_checkpoint(&journal).is_err());
    assert!(discard_checkpoint(&journal, &target, false).is_err());
    assert_eq!(fs::read(&marker).unwrap(), corrupt);
    let mut missing_key = retirement.clone();
    let id_start = envelope::RETIREMENT_MAGIC.len() + 8;
    missing_key[id_start..id_start + 16].fill(0);
    journal::write_private(&marker, &missing_key, true).unwrap();
    assert_eq!(
        authenticate_protected_checkpoint(&journal)
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    assert!(discard_checkpoint(&journal, &target, false).is_err());
    journal::write_private(&marker, &retirement, true).unwrap();

    // A valid retirement proof is path-bound and does not permit replaying
    // plaintext, or enrolling a new ordinary checkpoint under this ID.
    let other = scratch.0.join("other.resume");
    journal::write_private(
        &other.with_extension("resume-protected"),
        &retirement,
        false,
    )
    .unwrap();
    assert!(authenticate_protected_checkpoint(&other).is_err());
    journal::write_private(&journal, &plain, false).unwrap();
    assert!(checkpoint_requires_authentication(&journal).unwrap());
    assert!(RecoverablePartial::open_protected(&journal).is_err());
    assert!(discard_checkpoint(&journal, &target, false).is_err());
    assert_eq!(fs::read(&journal).unwrap(), plain);
    fs::remove_file(&journal).unwrap();
    assert!(
        PartialFile::create(&target)
            .unwrap()
            .enroll(&journal, URL, ETAG, 8)
            .is_err()
    );
    assert_eq!(fs::read(&marker).unwrap(), retirement);

    // The replacement cipher was obtained before discard and can reactivate
    // protection for a new durable checkpoint, without a fresh key lookup.
    let mut replacement = PartialFile::create(&target)
        .unwrap()
        .enroll_prepared(&journal, URL, ETAG, 4, prepared)
        .unwrap();
    replacement.write_all(b"xy").unwrap();
    replacement.checkpoint().unwrap();
    drop(replacement);
    assert!(matches!(
        journal::marker_state(&journal).unwrap(),
        journal::MarkerState::Active(_)
    ));
    assert!(checkpoint_requires_authentication(&journal).unwrap());
    assert!(authenticate_protected_checkpoint(&journal).unwrap());
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn retirement_prefix_with_existing_sealed_record_still_requires_authentication() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("prefix.resume");
    let target = scratch.destination();
    let mut part = PartialFile::create(&target)
        .unwrap()
        .enroll_protected(&journal, URL, ETAG, 5)
        .unwrap();
    part.write_all(b"abc").unwrap();
    part.checkpoint().unwrap();
    drop(part);
    let sealed = fs::read(&journal).unwrap();
    assert!(discard_checkpoint(&journal, &target, false).unwrap());
    // Model the crash prefix after retired marker publication, before
    // manifest unlink: data removal was already synchronized.
    journal::write_private(&journal, &sealed, false).unwrap();
    assert!(checkpoint_requires_authentication(&journal).unwrap());
    assert!(RecoverablePartial::open_unprotected(&journal).is_err());
    assert!(authenticate_protected_checkpoint(&journal).unwrap());
    assert!(matches!(
        journal::marker_state(&journal).unwrap(),
        journal::MarkerState::Active(_)
    ));
    assert!(RecoverablePartial::open_protected(&journal).is_err());
    // Still an authenticated record that can be explicitly discarded again,
    // despite the interrupted data deletion and missing partial.
    assert!(discard_checkpoint(&journal, &target, false).unwrap());
    assert!(!checkpoint_requires_authentication(&journal).unwrap());
    assert!(!authenticate_protected_checkpoint(&journal).unwrap());
}

#[test]
fn query_renewal_checks_the_tail_and_restores_write_cursor_past_four_gib() {
    use std::io::Read;
    let scratch = Scratch::new();
    let offset = 4_700_000_000;
    let mut part = scratch.enroll(offset + 1);
    // A real high file offset, without transferring or allocating 4.7 GB.
    part.partial.file.set_len(offset).unwrap();
    part.partial.file.seek(SeekFrom::Start(offset - 1)).unwrap();
    part.partial.file.write_all(b"x").unwrap();
    part.written = offset;
    part.checkpoint().unwrap();
    // Reopen the checkpoint as resume does: the enrollment handle is write-only.
    drop(part);
    let mut part = partial(&scratch.journal());
    let stop = AtomicBool::new(false);
    let next = "https://example.test/archive?renewed";
    let mut bytes = vec![0; 65536];
    let mut matched = 0;
    for correct in [false, true] {
        if correct {
            *bytes.last_mut().unwrap() = b'x';
        }
        let attempt = part
            .begin_sampled_renewal(next, ETAG, None, &stop, |_| {})
            .unwrap()
            .finish(&mut bytes.as_slice(), None, &stop, |n| matched = n);
        if correct {
            attempt.unwrap();
        } else {
            assert!(
                attempt
                    .unwrap_err()
                    .get_ref()
                    .unwrap()
                    .is::<SourceMismatch>()
            );
            assert_eq!(part.url(), URL);
            assert_eq!(read_record(&scratch.journal()).unwrap().url, URL);
        }
        assert_eq!(part.partial.file.stream_position().unwrap(), offset);
    }
    assert_eq!(matched, 65536);
    assert_eq!(part.url(), next);
    part.write_all(b"!").unwrap();
    part.partial.file.seek(SeekFrom::Start(offset - 1)).unwrap();
    let mut end = [0; 2];
    part.partial.file.read_exact(&mut end).unwrap();
    assert_eq!(&end, b"x!");
}

const PART_QUANTUM: u64 = 2 * 1024 * 1024;

fn enroll_parts(scratch: &Scratch, total: u64) -> RecoverablePartial {
    PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll_with_mode(&scratch.journal(), URL, ETAG, total, StorageMode::Parts)
        .unwrap()
}

#[test]
fn physical_parts_recover_noncontiguous_data_and_assemble_in_order() {
    let scratch = Scratch::new();
    let total = PART_QUANTUM + 3;
    let mut part = enroll_parts(&scratch, total);
    assert_eq!(part.storage_mode(), StorageMode::Parts);
    assert_eq!(
        part.missing_ranges(),
        vec![0..PART_QUANTUM, PART_QUANTUM..total]
    );
    assert_eq!(part.write_verified_span(PART_QUANTUM, b"end").unwrap(), 3);
    let record = read_record(&scratch.journal()).unwrap();
    let entries = record.parts.as_ref().unwrap();
    let name = &entries[1].file.as_ref().unwrap().0;
    let path = record.temporary.with_file_name(name);
    assert_eq!(fs::read(&path).unwrap(), b"end");
    assert_eq!(fs::metadata(&record.temporary).unwrap().len(), 0);
    drop(part);
    assert!(!discard_empty_checkpoint(&scratch.journal(), &scratch.destination()).unwrap());

    let mut part = partial(&scratch.journal());
    assert_eq!(part.durable_bytes(), 3);
    assert_eq!(part.offset(), 0);
    assert_eq!(part.retained_ranges(), vec![PART_QUANTUM..total]);
    assert_eq!(part.missing_ranges(), vec![0..PART_QUANTUM]);
    let mut bytes = [0; 3];
    part.read_retained_at(PART_QUANTUM, &mut bytes).unwrap();
    assert_eq!(&bytes, b"end");
    assert!(part.read_retained_at(PART_QUANTUM - 1, &mut bytes).is_err());
    assert!(part.write_verified_span(PART_QUANTUM + 1, b"X").is_err());
    let prefix = vec![b'a'; PART_QUANTUM as usize];
    part.write_verified_span(0, &prefix).unwrap();
    assert!(part.ready_to_publish());
    // A fully framed transfer can recover locally without another GET.
    drop(part);
    let part = partial(&scratch.journal());
    assert!(part.ready_to_publish());
    part.publish().unwrap();
    let mut expected = prefix;
    expected.extend_from_slice(b"end");
    assert_eq!(fs::read(scratch.destination()).unwrap(), expected);
    assert!(!path.exists());
    assert!(!record.temporary.exists());
    assert!(
        matches!(RecoverablePartial::open(&scratch.journal()).unwrap(), Recovery::Published { total: n, .. } if n == total)
    );
}

#[test]
fn physical_parts_sequential_checkpoint_does_not_commit_unframed_final_byte() {
    let scratch = Scratch::new();
    let total = PART_QUANTUM + 1;
    let mut part = enroll_parts(&scratch, total);
    part.write_all(&vec![b'x'; total as usize]).unwrap();
    assert_eq!(part.checkpoint().unwrap(), total - 1);
    assert!(!part.ready_to_publish());
    drop(part);
    let mut part = partial(&scratch.journal());
    assert_eq!(part.offset(), total - 1);
    part.write_all(b"z").unwrap();
    part.publish().unwrap();
    let data = fs::read(scratch.destination()).unwrap();
    assert_eq!(data.len() as u64, total);
    assert_eq!(data.last(), Some(&b'z'));
}

#[test]
fn physical_parts_source_witness_rejects_same_inode_mutation() {
    let scratch = Scratch::new();
    let mut part = enroll_parts(&scratch, PART_QUANTUM + 3);
    part.write_verified_span(PART_QUANTUM, b"ab").unwrap();
    let witness = part.begin_parts_verification().unwrap();
    let extent = &part.record.parts.as_ref().unwrap()[1];
    let path = part
        .record
        .temporary
        .with_file_name(&extent.file.as_ref().unwrap().0);
    fs::write(&path, b"zz").unwrap();
    assert!(
        part.replace_verified_source("https://example.test/new", "\"two\"", None, witness)
            .is_err()
    );
    assert_eq!(part.url(), URL);
    assert_eq!(part.etag(), ETAG);
    drop(part);
    let mut part = partial(&scratch.journal());
    let witness = part.begin_parts_verification().unwrap();
    let mut data = [0; 2];
    part.read_retained_at(PART_QUANTUM, &mut data).unwrap();
    assert_eq!(&data, b"zz");
    part.replace_verified_source("https://example.test/new", "\"two\"", None, witness)
        .unwrap();
    assert_eq!(part.etag(), "\"two\"");
}

#[test]
fn physical_parts_failed_publication_preserves_parts_and_occupied_destination() {
    let scratch = Scratch::new();
    let mut part = enroll_parts(&scratch, PART_QUANTUM + 1);
    part.write_verified_span(PART_QUANTUM, b"b").unwrap();
    part.write_verified_span(0, &vec![b'a'; PART_QUANTUM as usize])
        .unwrap();
    fs::write(scratch.destination(), b"unrelated").unwrap();
    assert!(part.publish().is_err());
    assert_eq!(fs::read(scratch.destination()).unwrap(), b"unrelated");
    // The unrelated destination must remain intact on failed publication.
    fs::remove_file(scratch.destination()).unwrap();
    let part = partial(&scratch.journal());
    assert!(part.ready_to_publish());
    part.publish().unwrap();
    assert_eq!(fs::read(scratch.destination()).unwrap().last(), Some(&b'b'));
}

#[test]
fn physical_parts_reject_truncated_or_replaced_part_without_removing_it() {
    for replace in [false, true] {
        let scratch = Scratch::new();
        let mut part = enroll_parts(&scratch, PART_QUANTUM + 3);
        part.write_verified_span(PART_QUANTUM, b"ab").unwrap();
        let path = part.record.temporary.with_file_name(
            &part.record.parts.as_ref().unwrap()[1]
                .file
                .as_ref()
                .unwrap()
                .0,
        );
        drop(part);
        if replace {
            let replacement = scratch.0.join("unrelated");
            fs::write(&replacement, b"keep").unwrap();
            fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600)).unwrap();
            fs::rename(replacement, &path).unwrap();
        } else {
            OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(1)
                .unwrap();
        }
        assert!(RecoverablePartial::open(&scratch.journal()).is_err());
        if replace {
            assert!(discard_checkpoint(&scratch.journal(), &scratch.destination(), false).is_err());
            assert_eq!(fs::read(path).unwrap(), b"keep");
        }
    }
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn protected_physical_parts_restore_only_from_authenticated_checkpoint() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("52.resume");
    let mut part = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll_protected_with_mode(&journal, URL, ETAG, PART_QUANTUM + 3, StorageMode::Parts)
        .unwrap();
    part.write_verified_span(PART_QUANTUM, b"end").unwrap();
    let record = (*part.record).clone();
    let path = record
        .temporary
        .with_file_name(&record.parts.as_ref().unwrap()[1].file.as_ref().unwrap().0);
    drop(part);
    assert!(checkpoint_is_protected(&journal).unwrap());
    assert_eq!(
        inspect_protected_checkpoint(&journal, false)
            .unwrap()
            .unwrap()
            .received,
        3
    );
    assert!(RecoverablePartial::open_unprotected(&journal).is_err());
    let sealed = fs::read(&journal).unwrap();
    // A plaintext replacement cannot downgrade a prior protected journal.
    journal::write_private(&journal, &record.encode().unwrap(), true).unwrap();
    assert!(RecoverablePartial::open(&journal).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"end");
    journal::write_private(&journal, &sealed, true).unwrap();
    let Recovery::Partial(mut part) = RecoverablePartial::open_protected(&journal).unwrap() else {
        panic!("expected partial")
    };
    assert_eq!(part.durable_bytes(), 3);
    part.write_verified_span(0, &vec![b'a'; PART_QUANTUM as usize])
        .unwrap();
    assert!(part.ready_to_publish());
    part.publish().unwrap();
    assert!(!path.exists());
    assert!(matches!(
        RecoverablePartial::open_protected(&journal).unwrap(),
        Recovery::Published { .. }
    ));
}

#[test]
fn physical_parts_retry_abandoned_assembly_and_preserve_requested_timestamp() {
    let scratch = Scratch::new();
    let mut part = enroll_parts(&scratch, PART_QUANTUM + 1);
    part.write_verified_span(0, &vec![b'a'; PART_QUANTUM as usize])
        .unwrap();
    part.write_verified_span(PART_QUANTUM, b"z").unwrap();
    let mut stage = PartialFile::create(&scratch.destination()).unwrap();
    stage.write_all(b"incomplete").unwrap();
    stage.file.sync_all().unwrap();
    let stage_path = stage.temporary.clone();
    let mut record = (*part.record).clone();
    record.stage = Some((stage.temporary.clone(), stage.identity));
    write_record(&scratch.journal(), &record, true).unwrap();
    stage.keep = true;
    drop(stage);
    drop(part);
    let part = partial(&scratch.journal());
    assert!(part.ready_to_publish());
    let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    part.set_modified(timestamp).unwrap();
    part.publish().unwrap();
    assert!(!stage_path.exists());
    let meta = fs::metadata(scratch.destination()).unwrap();
    assert_eq!(meta.modified().unwrap(), timestamp);
    assert_eq!(meta.len(), PART_QUANTUM + 1);
}

#[test]
fn physical_parts_plaintext_record_cannot_claim_another_jobs_piece() {
    let left = Scratch::new();
    let right = Scratch::new();
    // Both jobs use a common partial parent, to exercise the ownership name
    // check rather than merely being rejected because directories differ.
    let total = PART_QUANTUM + 2;
    let mut owner = PartialFile::create(&left.destination())
        .unwrap()
        .enroll_with_mode(&left.journal(), URL, ETAG, total, StorageMode::Parts)
        .unwrap();
    owner.write_verified_span(PART_QUANTUM, b"ab").unwrap();
    let other = PartialFile::create_in(&right.destination(), Some(&left.0))
        .unwrap()
        .enroll_with_mode(&right.journal(), URL, ETAG, total, StorageMode::Parts)
        .unwrap();
    let owned = owner.record.parts.as_ref().unwrap()[1]
        .file
        .clone()
        .unwrap();
    let owner_path = owner.record.temporary.with_file_name(&owned.0);
    let mut forged = (*other.record).clone();
    forged.parts.as_mut().unwrap()[1].file = Some(owned);
    forged.parts.as_mut().unwrap()[1].committed = 2;
    assert!(forged.validate().is_err());
    // Raw record encoding is used deliberately to simulate damaged storage.
    journal::write_private(&right.journal(), &forged.encode().unwrap(), true).unwrap();
    drop(other);
    drop(owner);
    assert!(RecoverablePartial::open(&right.journal()).is_err());
    assert!(discard_checkpoint(&right.journal(), &right.destination(), false).is_err());
    assert_eq!(fs::read(owner_path).unwrap(), b"ab");
    let owner = partial(&left.journal());
    assert_eq!(owner.durable_bytes(), 2);
}

#[test]
fn cancellable_physical_assembly_keeps_full_checkpoint_and_can_retry() {
    let scratch = Scratch::new();
    let mut part = enroll_parts(&scratch, PART_QUANTUM + 1);
    part.write_verified_span(PART_QUANTUM, b"z").unwrap();
    part.write_verified_span(0, &vec![b'a'; PART_QUANTUM as usize])
        .unwrap();
    let stop = AtomicBool::new(true);
    assert_eq!(
        part.publish_cancellable(&stop).unwrap_err().kind(),
        ErrorKind::ConnectionAborted
    );
    assert!(!scratch.destination().exists());
    let part = partial(&scratch.journal());
    assert!(part.ready_to_publish());
    assert_eq!(part.durable_bytes(), PART_QUANTUM + 1);
    stop.store(false, Ordering::Relaxed);
    part.publish_cancellable(&stop).unwrap();
    assert_eq!(fs::read(scratch.destination()).unwrap().last(), Some(&b'z'));
}

#[test]
fn storage_mode_enrollment_is_atomic_and_inspection_never_repairs_data() {
    let scratch = Scratch::new();
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false).unwrap(),
        None
    );
    let mut part = enroll_parts(&scratch, PART_QUANTUM + 3);
    // The first durable record alone carries mode and complete lazy plan.
    let record = read_record(&scratch.journal()).unwrap();
    assert_eq!(record.parts.as_ref().unwrap().len(), 2);
    assert!(record.parts.as_ref().unwrap()[1].file.is_none());
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false).unwrap(),
        Some(StorageMode::Parts)
    );
    assert!(inspect_storage_mode(&scratch.journal(), &scratch.0.join("other"), false).is_err());
    let manifest = open_regular(&scratch.journal(), false).unwrap();
    manifest.try_lock().unwrap();
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false)
            .unwrap_err()
            .kind(),
        ErrorKind::WouldBlock
    );
    drop(manifest);
    part.write_verified_span(PART_QUANTUM, b"ab").unwrap();
    let file = part.record.temporary.with_file_name(
        &part.record.parts.as_ref().unwrap()[1]
            .file
            .as_ref()
            .unwrap()
            .0,
    );
    drop(part);
    let f = OpenOptions::new().write(true).open(&file).unwrap();
    f.set_len(3).unwrap();
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false).unwrap(),
        Some(StorageMode::Parts)
    );
    assert_eq!(fs::metadata(&file).unwrap().len(), 3);
    f.set_len(1).unwrap();
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false).unwrap(),
        Some(StorageMode::Parts)
    );
    assert_eq!(fs::metadata(&file).unwrap().len(), 1);
    drop(f);
    fs::remove_file(&file).unwrap();
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false).unwrap(),
        Some(StorageMode::Parts)
    );
    assert!(discard_checkpoint(&scratch.journal(), &scratch.destination(), false).unwrap());
    let continuous = scratch.enroll(4);
    assert_eq!(
        inspect_storage_mode(&scratch.journal(), &scratch.destination(), false).unwrap(),
        Some(StorageMode::Continuous)
    );
    drop(continuous);
}

#[test]
fn physical_provisional_stage_is_unlinked_and_does_not_change_checkpoint() {
    use std::io::Read;
    let scratch = Scratch::new();
    let mut part = enroll_parts(&scratch, PART_QUANTUM + 3);
    part.write_verified_span(PART_QUANTUM, b"ab").unwrap();
    let before = fs::read(scratch.journal()).unwrap();
    let directory_entries = fs::read_dir(&scratch.0).unwrap().count();
    let mut stage = part.create_verification_stage().unwrap();
    assert_eq!(link_count(&stage.metadata().unwrap()), 0);
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), directory_entries);
    stage.write_all(b"temporary-hole").unwrap();
    stage.seek(SeekFrom::Start(0)).unwrap();
    let mut data = Vec::new();
    stage.read_to_end(&mut data).unwrap();
    assert_eq!(&data, b"temporary-hole");
    assert_eq!(fs::read(scratch.journal()).unwrap(), before);
    assert_eq!(part.durable_bytes(), 2);
}

#[cfg(feature = "protected-journals")]
#[test]
#[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn prepared_protected_mode_is_persistent_before_body_and_inspect_ignores_missing_piece() {
    assert_isolated_keyring();
    let scratch = Scratch::new();
    let journal = scratch.0.join("53.resume");
    let prepared = PreparedCheckpoint::new(&journal).unwrap();
    let mut part = PartialFile::create(&scratch.destination())
        .unwrap()
        .enroll_prepared_with_mode(
            &journal,
            URL,
            ETAG,
            PART_QUANTUM + 3,
            prepared,
            StorageMode::Parts,
        )
        .unwrap();
    assert_eq!(
        inspect_storage_mode(&journal, &scratch.destination(), true).unwrap(),
        Some(StorageMode::Parts)
    );
    assert!(inspect_storage_mode(&journal, &scratch.destination(), false).is_err());
    part.write_verified_span(PART_QUANTUM, b"ab").unwrap();
    let path = part.record.temporary.with_file_name(
        &part.record.parts.as_ref().unwrap()[1]
            .file
            .as_ref()
            .unwrap()
            .0,
    );
    drop(part);
    fs::remove_file(path).unwrap();
    assert_eq!(
        inspect_storage_mode(&journal, &scratch.destination(), true).unwrap(),
        Some(StorageMode::Parts)
    );
    assert!(discard_checkpoint(&journal, &scratch.destination(), false).unwrap());
    assert_eq!(
        inspect_storage_mode(&journal, &scratch.destination(), true).unwrap(),
        None
    );
}

#[test]
fn missing_completed_checkpoint_accepts_absent_parent_but_preserves_partial_data() {
    let scratch = Scratch::new();
    let folder = scratch.0.join("downloads");
    fs::create_dir(&folder).unwrap();
    let destination = folder.join("file.bin");
    let journal = scratch.journal();
    let mut transfer = PartialFile::create(&destination)
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.write_all(b"abc").unwrap();
    transfer.publish().unwrap();
    fs::remove_file(&destination).unwrap();
    fs::remove_dir(&folder).unwrap();
    assert!(discard_confirmed_checkpoint(&journal, &destination, None).unwrap());
    assert!(!journal.exists());

    fs::create_dir(&folder).unwrap();
    let mut transfer = PartialFile::create(&destination)
        .unwrap()
        .enroll(&journal, URL, ETAG, 3)
        .unwrap();
    transfer.write_all(b"abc").unwrap();
    // Completed bytes in a journal do not grant deletion authority when
    // its publication never produced a final file.
    transfer.save(true).unwrap();
    let temporary = transfer.record.temporary.clone();
    drop(transfer);
    assert!(discard_confirmed_checkpoint(&journal, &destination, None).is_err());
    assert_eq!(fs::read(&temporary).unwrap(), b"abc");
    assert!(journal.exists());
}
