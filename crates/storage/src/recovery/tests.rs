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
