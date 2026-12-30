//! Local publication of a sealed native response. This transaction contains no
//! URL, credentials, validators or authority to issue another network request.
use crate::{
    PartialFile,
    file_identity::canonical_file_path,
    recovery::journal::{
        compact_journal_staging, journal_path, open_regular, sync_parent, write_private,
    },
};
use radiance_platform::{
    browser_storage::{RecordCipher, lock_private_file, read_private_record},
    fs::{
        FileIdentity, change_stamp, is_private, link_count, modified_stamp, path_from_unix_bytes,
        unix_path_bytes,
    },
};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const MAGIC: &[u8; 8] = b"RADNAT01";
const MAX_PATH: usize = 65_536;
const MAX_RECORD: u64 = (MAX_PATH * 2 + 128) as u64;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid native publication record",
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Copying = 0,
    Sealed = 1,
}

#[derive(Debug)]
struct Record {
    phase: Phase,
    stage: PathBuf,
    destination: PathBuf,
    identity: FileIdentity,
    modified: (i64, i64),
    total: u64,
}

impl Record {
    fn encode(&self) -> io::Result<Vec<u8>> {
        let stage = unix_path_bytes(&self.stage);
        let target = unix_path_bytes(&self.destination);
        if stage.is_empty()
            || target.is_empty()
            || stage.len() > MAX_PATH
            || target.len() > MAX_PATH
        {
            return Err(invalid());
        }
        let (device, inode) = self.identity.unix_parts();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.push(self.phase as u8);
        bytes.extend_from_slice(&self.total.to_le_bytes());
        bytes.extend_from_slice(&device.to_le_bytes());
        bytes.extend_from_slice(&inode.to_le_bytes());
        bytes.extend_from_slice(&self.modified.0.to_le_bytes());
        bytes.extend_from_slice(&self.modified.1.to_le_bytes());
        bytes.extend_from_slice(&(stage.len() as u32).to_le_bytes());
        bytes.extend_from_slice(stage);
        bytes.extend_from_slice(target);
        Ok(bytes)
    }

    fn decode(bytes: &[u8], allow_missing_parent: bool) -> io::Result<Self> {
        if bytes.len() as u64 > MAX_RECORD || !bytes.starts_with(MAGIC) || bytes.len() < 55 {
            return Err(invalid());
        }
        let phase = match bytes[8] {
            0 => Phase::Copying,
            1 => Phase::Sealed,
            _ => return Err(invalid()),
        };
        let number = |offset| {
            u64::from_le_bytes(
                bytes[offset..offset + 8]
                    .try_into()
                    .expect("checked prefix"),
            )
        };
        let stage_len =
            u32::from_le_bytes(bytes[49..53].try_into().expect("checked prefix")) as usize;
        if stage_len == 0
            || stage_len > MAX_PATH
            || bytes.len() <= 53 + stage_len
            || bytes.len() - 53 - stage_len > MAX_PATH
        {
            return Err(invalid());
        }
        let stage = path_from_unix_bytes(bytes[53..53 + stage_len].to_vec());
        let destination = path_from_unix_bytes(bytes[53 + stage_len..].to_vec());
        let record = Self {
            phase,
            stage,
            destination,
            identity: FileIdentity::from_unix_parts(number(17), number(25)),
            modified: (number(33) as i64, number(41) as i64),
            total: number(9),
        };
        record.validate_paths_with_absence(allow_missing_parent)?;
        Ok(record)
    }

    fn validate_paths(&self) -> io::Result<()> {
        self.validate_paths_with_absence(false)
    }

    fn validate_paths_with_absence(&self, allow_missing_parent: bool) -> io::Result<()> {
        let canonical = |path: &Path| match canonical_file_path(path) {
            Ok(actual) => Ok(actual == path),
            Err(error) if allow_missing_parent && error.kind() == io::ErrorKind::NotFound => {
                // The authenticated receipt stored a canonical path when the
                // response was published. Only the absence-only retirement
                // below can accept a now missing parent without re-resolving.
                Ok(path.is_absolute())
            }
            Err(error) => Err(error),
        };
        if self.stage == self.destination
            || self.stage.parent() != self.destination.parent()
            || !canonical(&self.stage)?
            || !canonical(&self.destination)?
            || !self
                .stage
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".radiance-") && n.ends_with(".part"))
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn verify(&self, path: &Path) -> io::Result<File> {
        let file = open_regular(path, false)?;
        let metadata = file.metadata()?;
        if FileIdentity::from_metadata(&metadata) != self.identity
            || !self.identity.matches(path)
            || metadata.len() != self.total
            || modified_stamp(&metadata) != self.modified
        {
            return Err(invalid());
        }
        Ok(file)
    }
}

fn purpose(path: &Path) -> String {
    use std::fmt::Write as _;
    let mut result = "radiance.native.publication.v1:".to_string();
    for byte in unix_path_bytes(path) {
        write!(&mut result, "{byte:02x}").expect("string");
    }
    result
}

fn record_path(path: &Path) -> io::Result<PathBuf> {
    if path.extension().and_then(|v| v.to_str()) != Some("native-publication") {
        return Err(invalid());
    }
    journal_path(path)
}

fn write_record(
    path: &Path,
    record: &Record,
    cipher: &RecordCipher,
    replace: bool,
) -> io::Result<()> {
    write_private(path, &cipher.encrypt(&record.encode()?)?, replace)?;
    sync_parent(path)
}

fn read_record(path: &Path) -> io::Result<(Record, RecordCipher)> {
    read_record_with_absence(path, false)
}

fn read_record_with_absence(
    path: &Path,
    allow_missing_parent: bool,
) -> io::Result<(Record, RecordCipher)> {
    if fs::symlink_metadata(path).is_ok_and(|meta| link_count(&meta) == 2) {
        // A non-replacing publication interrupted just after link may leave
        // the reserved staging alias. Only the journal's own lock can retire
        // it; an unrelated hardlink still fails the normal record validation.
        compact_journal_staging(path.parent().ok_or_else(invalid)?)?;
    }
    let data = read_private_record(path, MAX_RECORD)?
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let (cipher, decoded) = RecordCipher::open(purpose(path), &data)?;
    Ok((Record::decode(&decoded, allow_missing_parent)?, cipher))
}

/// Copy only response bytes (not mode, timestamps, xattrs, URI or source inode)
/// from an already sealed, private regular-file handle to the authorized path.
/// The source must remain retained until durable history acknowledges publication.
/// The separate journal is deliberately not compatible with HTTP recovery.
pub fn publish_native_response(
    mut source: File,
    destination: &Path,
    journal: &Path,
    expected: u64,
    stop: &AtomicBool,
) -> io::Result<NativePublication> {
    let journal = record_path(journal)?;
    let _lock = lock_private_file(&journal.with_extension("native-publication-lock"))?;
    if fs::symlink_metadata(&journal).is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    let before = source.metadata()?;
    if !before.is_file()
        || !is_private(&before)
        || link_count(&before) != 1
        || before.len() != expected
    {
        return Err(invalid());
    }
    source.seek(SeekFrom::Start(0))?;
    let mut stage = PartialFile::create(destination)?;
    if stage.temporary == journal || stage.destination == journal || stop.load(Ordering::Acquire) {
        return Err(invalid());
    }
    let mut record = Record {
        phase: Phase::Copying,
        stage: stage.temporary.clone(),
        destination: stage.destination.clone(),
        identity: stage.identity,
        modified: modified_stamp(&stage.file.metadata()?),
        total: expected,
    };
    let cipher = RecordCipher::create(purpose(&journal))?;
    // Persist the stage identity before copying any response bytes. Once the
    // record is visible, a later crash must not turn it into an orphan stage.
    write_private(&journal, &cipher.encrypt(&record.encode()?)?, false)?;
    stage.keep = true;
    sync_parent(&journal)?;
    let mut remaining = expected;
    let mut buffer = [0_u8; 64 * 1024];
    while remaining != 0 {
        if stop.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "native publication cancelled",
            ));
        }
        let count = usize::try_from(remaining.min(buffer.len() as u64)).expect("bounded block");
        let read = source.read(&mut buffer[..count])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "native response truncated",
            ));
        }
        stage.write_all(&buffer[..read])?;
        remaining -= read as u64;
    }
    let after = source.metadata()?;
    if source.read(&mut buffer[..1])? != 0
        || FileIdentity::from_metadata(&before) != FileIdentity::from_metadata(&after)
        || modified_stamp(&before) != modified_stamp(&after)
        || change_stamp(&before) != change_stamp(&after)
        || link_count(&after) != 1
        || after.len() != expected
        || stop.load(Ordering::Acquire)
    {
        return Err(invalid());
    }
    stage.file.sync_all()?;
    sync_parent(&record.stage)?;
    record.phase = Phase::Sealed;
    record.modified = modified_stamp(&stage.file.metadata()?);
    write_record(&journal, &record, &cipher, true)?;
    // After the sealed record is durable, a stop or crash cannot authorize
    // another HTTP request; local publication can be recovered idempotently.
    drop(stage);
    commit(journal, record)
}

/// A verified local publication; the encrypted receipt remains until the
/// caller has persisted completed history. No method exposes a request source.
#[derive(Clone, Debug)]
pub struct NativePublication {
    destination: PathBuf,
    total: u64,
    identity: FileIdentity,
}

impl NativePublication {
    pub fn destination(&self) -> &Path {
        &self.destination
    }
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Retire the receipt only after completed history is durably stored.
    pub fn acknowledge(self, journal: &Path) -> io::Result<()> {
        let journal = record_path(journal)?;
        let _lock = lock_private_file(&journal.with_extension("native-publication-lock"))?;
        let (record, _) = read_record(&journal)?;
        if record.phase != Phase::Sealed
            || record.destination != self.destination
            || record.total != self.total
            || record.identity != self.identity
        {
            return Err(invalid());
        }
        record.verify(&record.destination)?;
        fs::remove_file(&journal)?;
        sync_parent(&journal)
    }
}

/// Recover only a fully copied, authenticated stage. A copying record must
/// retain its stage and spool for explicit local recovery/cleanup.
pub fn recover_native_publication(journal: &Path) -> io::Result<NativePublication> {
    let journal = record_path(journal)?;
    let _lock = lock_private_file(&journal.with_extension("native-publication-lock"))?;
    let (record, _) = read_record(&journal)?;
    if record.phase != Phase::Sealed {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "native publication was not sealed",
        ));
    }
    commit(journal, record)
}

/// Reconcile a receipt for history that was already durably completed.
/// If the user moved or removed the final file, do not publish it again.
pub fn verify_completed_native_publication(
    journal: &Path,
    destination: &Path,
    total: u64,
) -> io::Result<NativePublication> {
    let journal = record_path(journal)?;
    let _lock = lock_private_file(&journal.with_extension("native-publication-lock"))?;
    let (record, _) = read_record(&journal)?;
    if record.destination != destination || record.total != total {
        return Err(invalid());
    }
    complete_existing(journal, record)
}

/// Remove only a stage authenticated by the native receipt. The output path
/// is never removed here; ordinary confirmed-file deletion owns that decision.
pub fn discard_native_publication(
    journal: &Path,
    destination: Option<&Path>,
    completed: bool,
) -> io::Result<()> {
    let journal = record_path(journal)?;
    let _lock = lock_private_file(&journal.with_extension("native-publication-lock"))?;
    let (record, _) = match read_record(&journal) {
        Ok(record) => record,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if destination.is_some_and(|destination| record.destination != destination)
        || journal == record.stage
        || journal == record.destination
    {
        return Err(invalid());
    }
    discard_stage(&record, completed)?;
    fs::remove_file(&journal)?;
    sync_parent(&journal)
}

/// Retire a completed native publication receipt only when its exact target
/// and stage are already absent. Never remove data through an absence-only
/// confirmation, including when a path reappears after confirmation.
pub fn discard_missing_native_publication(journal: &Path, destination: &Path) -> io::Result<()> {
    let journal = record_path(journal)?;
    let _lock = lock_private_file(&journal.with_extension("native-publication-lock"))?;
    let (record, _) = read_record_with_absence(&journal, true)?;
    if record.phase != Phase::Sealed
        || record.destination != destination
        || journal == record.stage
        || journal == record.destination
    {
        return Err(invalid());
    }
    require_native_absence(&record)?;
    match sync_parent(destination) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    require_native_absence(&record)?;
    fs::remove_file(&journal)?;
    sync_parent(&journal)
}

fn require_native_absence(record: &Record) -> io::Result<()> {
    for path in [&record.destination, &record.stage] {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(invalid()),
        }
    }
    Ok(())
}

fn discard_stage(record: &Record, completed: bool) -> io::Result<()> {
    // A committed final inode that has not reached completed history must
    // first be reconciled. Never orphan it or delete it as a partial.
    if !completed && record.identity.matches(&record.destination) {
        return Err(invalid());
    }
    match fs::symlink_metadata(&record.stage) {
        Ok(_) => {
            let file = open_regular(&record.stage, false)?;
            let meta = file.metadata()?;
            if FileIdentity::from_metadata(&meta) != record.identity
                || !record.identity.matches(&record.stage)
                || (link_count(&meta) != 1
                    && !(completed
                        && record.identity.matches(&record.destination)
                        && link_count(&meta) == 2))
                || (record.phase == Phase::Sealed
                    && (meta.len() != record.total || modified_stamp(&meta) != record.modified))
            {
                return Err(invalid());
            }
            fs::remove_file(&record.stage)?;
            sync_parent(&record.stage)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn commit(journal: PathBuf, record: Record) -> io::Result<NativePublication> {
    record.validate_paths()?;
    if journal == record.stage || journal == record.destination || record.phase != Phase::Sealed {
        return Err(invalid());
    }
    match fs::symlink_metadata(&record.destination) {
        Ok(_) => {
            // A prior publication may have reached the commit point. Never
            // treat a different inode as our completed file.
            record.verify(&record.destination)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let stage = record.verify(&record.stage)?;
            if link_count(&stage.metadata()?) != 1 {
                return Err(invalid());
            }
            stage.sync_all()?;
            fs::hard_link(&record.stage, &record.destination)?;
        }
        Err(error) => return Err(error),
    }
    complete_existing(journal, record)
}

fn complete_existing(journal: PathBuf, record: Record) -> io::Result<NativePublication> {
    record.validate_paths()?;
    if journal == record.stage || journal == record.destination || record.phase != Phase::Sealed {
        return Err(invalid());
    }
    // Unlike commit(), absence is an error. Never recreate an already
    // completed download even if a tracked stage survived a crash.
    record.verify(&record.destination)?;
    sync_parent(&record.destination)?;
    match fs::symlink_metadata(&record.stage) {
        Ok(_) => {
            record.verify(&record.stage)?;
            fs::remove_file(&record.stage)?;
            sync_parent(&record.stage)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    record.verify(&record.destination)?;
    Ok(NativePublication {
        destination: record.destination,
        total: record.total,
        identity: record.identity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_platform::fs::create_new_private;
    use std::os::unix::fs::DirBuilderExt;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "radiance-native-publication-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn stage_fixture(root: &Path, data: &[u8]) -> Record {
        let mut partial = PartialFile::create(&root.join("final.bin")).unwrap();
        partial.write_all(data).unwrap();
        let record = Record {
            phase: Phase::Sealed,
            stage: partial.temporary.clone(),
            destination: partial.destination.clone(),
            identity: partial.identity,
            modified: modified_stamp(&partial.file.metadata().unwrap()),
            total: data.len() as u64,
        };
        partial.keep = true;
        record
    }

    #[test]
    fn native_record_is_bounded_and_never_contains_a_url() {
        let scratch = Scratch::new();
        let record = stage_fixture(&scratch.0, b"test");
        let encoded = record.encode().unwrap();
        let decoded = Record::decode(&encoded, false).unwrap();
        assert_eq!(decoded.destination, record.destination);
        assert_eq!(decoded.stage, record.stage);
        assert_eq!(decoded.identity, record.identity);
        assert_eq!(decoded.total, 4);
        assert!(Record::decode(&encoded[..30], false).is_err());
        let mut changed = encoded;
        changed[8] = 9;
        assert!(Record::decode(&changed, false).is_err());
    }

    #[test]
    fn absence_only_native_receipt_rejects_existing_data_and_accepts_missing_parent() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("downloads");
        fs::create_dir(&folder).unwrap();
        let record = stage_fixture(&folder, b"fixture");
        assert!(require_native_absence(&record).is_err());
        fs::remove_file(&record.stage).unwrap();
        fs::write(&record.destination, b"replacement").unwrap();
        assert!(require_native_absence(&record).is_err());
        fs::remove_file(&record.destination).unwrap();
        fs::remove_dir(&folder).unwrap();
        assert!(Record::decode(&record.encode().unwrap(), false).is_err());
        let decoded = Record::decode(&record.encode().unwrap(), true).unwrap();
        assert!(require_native_absence(&decoded).is_ok());
    }

    #[test]
    fn native_commit_is_local_and_idempotent_after_a_link() {
        let scratch = Scratch::new();
        let record = stage_fixture(&scratch.0, b"body");
        let stage = record.stage.clone();
        let destination = record.destination.clone();
        let journal = scratch.0.join("1.native-publication");
        fs::hard_link(&stage, &destination).unwrap();
        let replay = Record::decode(&record.encode().unwrap(), false).unwrap();
        let complete = commit(journal.clone(), record).unwrap();
        assert_eq!(complete.total(), 4);
        assert_eq!(fs::read(complete.destination()).unwrap(), b"body");
        assert!(!stage.exists());
        assert_eq!(commit(journal, replay).unwrap().total(), 4);
    }

    #[test]
    fn completed_native_receipt_never_recreates_a_missing_destination() {
        let scratch = Scratch::new();
        let record = stage_fixture(&scratch.0, b"response");
        let stage = record.stage.clone();
        let destination = record.destination.clone();
        let journal = scratch.0.join("3.native-publication");
        let replay = Record::decode(&record.encode().unwrap(), false).unwrap();
        assert!(complete_existing(journal.clone(), replay).is_err());
        assert!(!destination.exists());
        assert_eq!(fs::read(&stage).unwrap(), b"response");
        fs::hard_link(&stage, &destination).unwrap();
        let replay = Record::decode(&record.encode().unwrap(), false).unwrap();
        assert_eq!(complete_existing(journal, replay).unwrap().total(), 8);
        assert_eq!(fs::read(&destination).unwrap(), b"response");
        assert!(!stage.exists());
    }

    #[test]
    fn native_commit_refuses_collision_or_unsealed_stage() {
        let scratch = Scratch::new();
        let mut record = stage_fixture(&scratch.0, b"response");
        let stage = record.stage.clone();
        let destination = record.destination.clone();
        let journal = scratch.0.join("2.native-publication");
        record.phase = Phase::Copying;
        assert!(
            commit(
                journal.clone(),
                Record::decode(&record.encode().unwrap(), false).unwrap()
            )
            .is_err()
        );
        assert!(!destination.exists());
        record.phase = Phase::Sealed;
        create_new_private(&destination)
            .unwrap()
            .write_all(b"foreign")
            .unwrap();
        assert!(commit(journal, record).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"foreign");
        assert_eq!(fs::read(&stage).unwrap(), b"response");
    }

    #[test]
    fn native_discard_preserves_foreign_destination_and_rejects_replaced_stage() {
        let scratch = Scratch::new();
        let mut record = stage_fixture(&scratch.0, b"response");
        create_new_private(&record.destination)
            .unwrap()
            .write_all(b"foreign")
            .unwrap();
        record.phase = Phase::Copying;
        discard_stage(&record, false).unwrap();
        assert!(!record.stage.exists());
        assert_eq!(fs::read(&record.destination).unwrap(), b"foreign");
        fs::remove_file(&record.destination).unwrap();
        let record = stage_fixture(&scratch.0, b"response");
        fs::hard_link(&record.stage, &record.destination).unwrap();
        assert!(discard_stage(&record, false).is_err());
        assert!(record.stage.exists());
        discard_stage(&record, true).unwrap();
        assert_eq!(fs::read(&record.destination).unwrap(), b"response");
        fs::remove_file(&record.destination).unwrap();
        let record = stage_fixture(&scratch.0, b"response");
        let old = File::open(&record.stage).unwrap();
        fs::remove_file(&record.stage).unwrap();
        create_new_private(&record.stage)
            .unwrap()
            .write_all(b"foreign")
            .unwrap();
        assert!(discard_stage(&record, false).is_err());
        assert_eq!(fs::read(&record.stage).unwrap(), b"foreign");
        drop(old);
    }

    #[test]
    #[ignore = "requires isolated synthetic Secret Service"]
    fn native_protected_receipt_publishes_bytes_without_source_metadata() {
        assert!(
            std::process::Command::new("/usr/bin/dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus.NameHasOwner",
                    "string:org.radiance.TestKeyring"
                ])
                .output()
                .is_ok_and(|o| o.status.success()
                    && String::from_utf8_lossy(&o.stdout).contains("boolean true"))
        );
        let scratch = Scratch::new();
        let source = scratch.0.join("source");
        create_new_private(&source)
            .unwrap()
            .write_all(b"hello")
            .unwrap();
        let journal = scratch.0.join("1.native-publication");
        let destination = scratch.0.join("chosen.bin");
        let stop = AtomicBool::new(false);
        let published = publish_native_response(
            File::open(&source).unwrap(),
            &destination,
            &journal,
            5,
            &stop,
        )
        .unwrap();
        assert_eq!(published.destination(), destination);
        assert_eq!(fs::read(&destination).unwrap(), b"hello");
        assert!(fs::read(&journal).unwrap().starts_with(b"RADBENC1"));
        let recovered = recover_native_publication(&journal).unwrap();
        assert_eq!(recovered.total(), 5);
        recovered.acknowledge(&journal).unwrap();
        assert!(!journal.exists());
        assert_eq!(fs::read(&source).unwrap(), b"hello");

        // A correct receipt can authorize explicit cleanup of a stage that
        // collided with a foreign output, including after a restored row lost
        // its untrusted destination hint.
        let journal = scratch.0.join("2.native-publication");
        let record = stage_fixture(&scratch.0, b"hello");
        let occupied = record.destination.clone();
        let cipher = RecordCipher::create(purpose(&journal)).unwrap();
        write_record(&journal, &record, &cipher, false).unwrap();
        create_new_private(&occupied)
            .unwrap()
            .write_all(b"other")
            .unwrap();
        assert!(recover_native_publication(&journal).is_err());
        let (record, _) = read_record(&journal).unwrap();
        assert_eq!(fs::read(&record.stage).unwrap(), b"hello");
        assert!(discard_native_publication(&journal, Some(&destination), false).is_err());
        assert!(record.stage.exists());
        discard_native_publication(&journal, None, false).unwrap();
        assert!(!record.stage.exists());
        assert!(!journal.exists());
        assert_eq!(fs::read(&occupied).unwrap(), b"other");
    }
}
