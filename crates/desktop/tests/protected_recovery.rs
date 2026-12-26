#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

//! Exercise browser-originated checkpoint protection through the actual HTTP
//! transfer API, including process exit, legacy conversion and source renewal.
//! Run under tools/bash/verification/test-browser-vault.sh; no real wallet is accessed.

#[path = "../src/test_support/keyring.rs"]
mod keyring;

use radiance_desktop::{
    ConnectionLimit, TransferOptions, TransferUpdate, download_with_options, resolve_destination,
    restart_with_options,
    resume::{Profile, continue_link_with_options, continue_with_options},
};
use radiance_http::BrowserRequestContext;
use radiance_storage::{
    RecoverablePartial, Recovery, authenticate_protected_checkpoint, discard_checkpoint,
    discard_recorded_partial,
};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::{ffi::OsStringExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

const BODY: &[u8] = b"first synthetic bytes; verified remaining bytes\n";
const CUT: usize = 12;
const NEXT: usize = 30;
const ID: u64 = 381;
const OLD_URL_TOKEN: &str = "synthetic-protected-url-before";
const NEW_URL_TOKEN: &str = "synthetic-protected-url-after";
const OLD_ETAG: &str = "\"synthetic-protected-tag-before\"";
const NEW_ETAG: &str = "\"synthetic-protected-tag-after\"";
const COOKIE: &str = "session=synthetic-protected-cookie";
const REFERER_TOKEN: &str = "synthetic-protected-referrer";
const MARKER: &str = "synthetic checkpoint test";
static FIXTURES: Mutex<()> = Mutex::new(());

struct Scratch(PathBuf);

impl Scratch {
    fn create(case: &str) -> Self {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "radiance-protected-recovery-{}-{case}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::write(root.join("test-marker"), MARKER).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn child_root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os("RADIANCE_TEST_PROTECTED_ROOT").unwrap());
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(
        root.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("radiance-protected-recovery-"))
    );
    assert_eq!(
        fs::read_to_string(root.join("test-marker")).unwrap(),
        MARKER
    );
    root
}

fn read_headers(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.extend(byte);
        assert!(request.len() <= 16_384);
    }
    String::from_utf8(request).unwrap().to_ascii_lowercase()
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream
                    .set_write_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("protected fixture accept: {error}"),
        }
    }
}

fn full_response(stream: &mut TcpStream, etag: &str, cut: usize) {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: {etag}\r\nConnection: close\r\n\r\n",
        BODY.len()
    )
    .unwrap();
    stream.write_all(&BODY[..cut]).unwrap();
}

fn ranged_response(stream: &mut TcpStream, etag: &str, offset: usize) {
    write!(
        stream,
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {offset}-{}/{}\r\nETag: {etag}\r\nConnection: close\r\n\r\n",
        BODY.len() - offset,
        BODY.len() - 1,
        BODY.len(),
    )
    .unwrap();
    stream.write_all(&BODY[offset..]).unwrap();
}

fn contains(bytes: &[u8], sentinel: &str) -> bool {
    bytes
        .windows(sentinel.len())
        .any(|part| part == sentinel.as_bytes())
}

fn assert_no_secrets(bytes: &[u8]) {
    for sentinel in [
        OLD_URL_TOKEN,
        NEW_URL_TOKEN,
        OLD_ETAG,
        NEW_ETAG,
        COOKIE,
        REFERER_TOKEN,
    ] {
        // Do not dump record bytes or print the tested token on failure.
        assert!(
            !contains(bytes, sentinel),
            "unexpected plaintext in protected fixture"
        );
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, records: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                walk(&path, records);
            } else {
                assert!(metadata.is_file());
                assert!(metadata.len() <= 1024 * 1024);
                records.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    let mut records = BTreeMap::new();
    walk(root, &mut records);
    records
}

fn ensure_private_records(root: &Path) {
    for bytes in snapshot(root).values() {
        assert_no_secrets(bytes);
    }
}

fn options(protected: bool, url: Option<&str>) -> TransferOptions {
    let browser_context = url.map(|url| {
        let referer = format!("http://127.0.0.1/landing?token={REFERER_TOKEN}");
        BrowserRequestContext::new(url, None, Some(&referer), Some(COOKIE)).unwrap()
    });
    TransferOptions {
        limit: ConnectionLimit::SINGLE,
        protected_source: protected,
        browser_context,
        ..TransferOptions::default()
    }
}

#[test]
fn protected_recovery_child() {
    let Some(phase) = std::env::var_os("RADIANCE_TEST_PROTECTED_PHASE") else {
        return;
    };
    keyring::assert_isolated();
    let root = child_root();
    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let file = root.join("result.bin");
    let old_url = std::env::var("RADIANCE_TEST_PROTECTED_OLD_URL").unwrap();
    let new_url = std::env::var("RADIANCE_TEST_PROTECTED_NEW_URL").unwrap();
    let stop = AtomicBool::new(false);
    match phase.to_str().unwrap() {
        "fresh" | "ordinary" => {
            let protected = phase == "fresh";
            let choice = resolve_destination(&old_url, file.to_str().unwrap()).unwrap();
            let (_, result) = download_with_options(
                &old_url,
                choice,
                Some(&journal),
                &stop,
                &options(false, protected.then_some(old_url.as_str())),
                |_| {},
            );
            assert!(result.is_err());
            assert!(!file.exists());
            let rows = profile.recover().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].received, CUT as u64);
            assert!(!rows[0].completed);
            assert_eq!(rows[0].unverified, protected);
        }
        "renew" => {
            // A browser-derived replacement must upgrade an old plaintext
            // journal before verifying and committing any new representation.
            let result = continue_link_with_options(
                &journal,
                &new_url,
                &stop,
                &options(true, Some(&new_url)),
                |_| {},
            );
            assert!(result.is_err());
            assert!(!file.exists());
            let rows = profile.recover().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].received, NEXT as u64);
            assert!(!rows[0].completed);
            assert!(rows[0].unverified);
        }
        "locked" | "downgraded" | "tampered" => {
            // Parent launches the locked phase with an empty *separate*
            // fixture keyring. The recovery row remains visible, but no
            // replacement, network retry or mutation may follow.
            if phase == "locked" {
                let rows = profile.recover().unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].destination, file);
                assert_eq!(rows[0].received, CUT as u64);
                assert_eq!(rows[0].total, BODY.len() as u64);
                assert!(!rows[0].completed);
                assert!(rows[0].unverified);
            }
            let result = continue_with_options(&journal, &stop, &options(false, None), |_| {});
            assert!(result.is_err());
            assert!(!file.exists());
        }
        "resume-fresh" | "resume-renewed" => {
            let offset = if phase == "resume-fresh" { CUT } else { NEXT };
            let rows = profile.recover().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].received, offset as u64);
            assert!(!rows[0].completed);
            // Deliberately no browser header context or protected flag in the
            // new process. The durable checkpoint must remember protection.
            assert_eq!(
                continue_with_options(&journal, &stop, &options(false, None), |_| {}).unwrap(),
                BODY.len() as u64
            );
            assert_eq!(fs::read(file).unwrap(), BODY);
        }
        "restart-weak" => {
            // Ownership records are only created for staging outside the
            // destination directory. Exercise that path explicitly.
            let partials = root.join("partials");
            fs::DirBuilder::new().mode(0o700).create(&partials).unwrap();
            let options = TransferOptions {
                partial_directory: Some(partials.clone()),
                ..options(true, Some(&new_url))
            };
            let mut retained = None;
            let result = restart_with_options(
                &new_url,
                &file,
                Some(&journal),
                &stop,
                &options,
                || {
                    assert!(discard_checkpoint(&journal, &file, false)?);
                    Ok(())
                },
                |notice| {
                    if let TransferUpdate::RetainedPartial(path) = notice {
                        retained = Some(path.to_owned());
                    }
                },
            );
            assert!(result.is_err());
            let retained = retained.expect("unverified weak-validator partial");
            assert_eq!(retained.parent(), Some(partials.as_path()));
            assert!(journal.with_extension("retained").is_file());
            assert_eq!(fs::metadata(&retained).unwrap().len(), NEXT as u64);
            fs::write(
                root.join("retained-fixture-path"),
                retained.as_os_str().as_encoded_bytes(),
            )
            .unwrap();
            assert!(!journal.exists());
            assert!(Profile::protected_journal(&journal).unwrap());
            assert!(!Profile::requires_protected_checkpoint(&journal).unwrap());
            assert!(profile.protected_journals().unwrap().is_empty());
            assert!(profile.recover().unwrap().is_empty());
            assert!(!authenticate_protected_checkpoint(&journal).unwrap());
        }
        "restart-retired-locked" => {
            // This child has an empty, different wallet. The public retired
            // discriminator cannot authorize a replacement request or discard.
            assert!(!journal.exists());
            assert!(profile.protected_journals().unwrap().is_empty());
            let result = restart_with_options(
                &new_url,
                &file,
                Some(&journal),
                &stop,
                &options(false, None),
                || panic!("locked retirement cannot authorize discard"),
                |_| {},
            );
            assert!(result.is_err());
            assert!(!file.exists());
        }
        "restart-retired" => {
            let retained = PathBuf::from(std::ffi::OsString::from_vec(
                fs::read(root.join("retained-fixture-path")).unwrap(),
            ));
            assert!(!journal.exists());
            assert!(profile.protected_journals().unwrap().is_empty());
            assert_eq!(
                restart_with_options(
                    &new_url,
                    &file,
                    Some(&journal),
                    &stop,
                    &options(false, None),
                    || {
                        assert!(discard_recorded_partial(&journal, &file, &retained)?);
                        Ok(())
                    },
                    |_| {},
                )
                .unwrap(),
                BODY.len() as u64
            );
            assert!(!retained.exists());
            assert!(!journal.with_extension("retained").exists());
            assert_eq!(fs::read(&file).unwrap(), BODY);
            assert!(Profile::requires_protected_checkpoint(&journal).unwrap());
        }
        "recover-marker" => {
            assert!(authenticate_protected_checkpoint(&journal).unwrap());
        }
        "reconcile" => {
            let rows = profile.recover().unwrap();
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].completed);
            assert!(rows[0].unverified);
            assert_eq!(rows[0].received, BODY.len() as u64);
            match RecoverablePartial::open_protected(&journal).unwrap() {
                Recovery::Published { destination, total } => {
                    assert_eq!(destination, file);
                    assert_eq!(total, BODY.len() as u64);
                }
                Recovery::Partial(_) => panic!("publication was not reconciled"),
            }
            assert_eq!(fs::read(file).unwrap(), BODY);
        }
        _ => panic!("unknown protected recovery fixture phase"),
    }
}

fn run_child(root: &Path, phase: &str, old_url: &str, new_url: &str, empty_wallet: bool) {
    let executable = std::env::current_exe().unwrap();
    let mut child = if empty_wallet {
        // Run the same child behind a second, empty in-memory wallet. The
        // wrapper starts a new private D-Bus session before invoking the test.
        let mut command = Command::new("bash");
        command.arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/bash/verification/test-browser-vault.sh"
        ));
        command.arg(&executable);
        command
    } else {
        Command::new(&executable)
    };
    let output = child
        .args(["--exact", "protected_recovery_child", "--nocapture"])
        .env("RADIANCE_TEST_PROTECTED_PHASE", phase)
        .env("RADIANCE_TEST_PROTECTED_ROOT", root)
        .env("RADIANCE_TEST_PROTECTED_OLD_URL", old_url)
        .env("RADIANCE_TEST_PROTECTED_NEW_URL", new_url)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{phase}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_no_secrets(&output.stdout);
    assert_no_secrets(&output.stderr);
}

fn local_endpoint() -> (TcpListener, String, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = listener.local_addr().unwrap();
    (
        listener,
        format!("http://{endpoint}/file?token={OLD_URL_TOKEN}"),
        format!("http://{endpoint}/file?token={NEW_URL_TOKEN}"),
    )
}

fn assert_headers_present(request: &str) {
    assert!(request.contains(&format!("\r\ncookie: {COOKIE}\r\n")));
    assert!(request.contains(REFERER_TOKEN));
}

fn assert_headers_absent(request: &str) {
    assert!(!request.contains("\r\ncookie:"));
    assert!(!request.contains("\r\nreferer:"));
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn encrypted_browser_checkpoint_survives_process_exit_and_key_unavailability() {
    keyring::assert_isolated();
    let _guard = FIXTURES.lock().unwrap_or_else(|error| error.into_inner());
    let root = Scratch::create("fresh");
    let (listener, old_url, new_url) = local_endpoint();
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        let request = read_headers(&mut first);
        assert!(request.contains(OLD_URL_TOKEN));
        assert!(!request.contains("\r\nrange:"));
        assert_headers_present(&request);
        full_response(&mut first, OLD_ETAG, CUT);
        drop(first);
        let mut last = accept(&listener);
        let request = read_headers(&mut last);
        assert!(request.contains(OLD_URL_TOKEN));
        assert!(request.contains(&format!("\r\nrange: bytes={CUT}-\r\n")));
        assert!(request.contains(&format!("\r\nif-range: {OLD_ETAG}\r\n")));
        assert_headers_absent(&request);
        ranged_response(&mut last, OLD_ETAG, CUT);
    });
    run_child(&root.0, "fresh", &old_url, &new_url, false);
    assert!(root.0.join("state").join(format!("{ID}.resume")).is_file());
    ensure_private_records(&root.0);
    let before = snapshot(&root.0);
    run_child(&root.0, "locked", &old_url, &new_url, true);
    assert_eq!(snapshot(&root.0), before);

    // Corrupt only the public discovery hint (the authenticated payload stays
    // intact). No network request or on-disk modification may follow.
    let journal = root.0.join("state").join(format!("{ID}.resume"));
    let marker = journal.with_extension("resume-protected");
    let sealed = fs::read(&journal).unwrap();
    assert!(sealed.starts_with(b"RADIANCE\x03"));
    let mut altered = sealed.clone();
    // The first eight hint bytes are the little-endian committed offset.
    // Flip its low bit; the resulting public hint remains in range.
    altered[13] ^= 1;
    fs::write(&journal, altered).unwrap();
    let corrupted = snapshot(&root.0);
    run_child(&root.0, "tampered", &old_url, &new_url, false);
    assert_eq!(snapshot(&root.0), corrupted);
    fs::write(&journal, sealed).unwrap();

    // Model a process interruption between synchronizing the sealed record
    // and creating its marker. A successful explicit authentication must
    // establish the marker even when no transfer runs.
    fs::remove_file(&marker).unwrap();
    run_child(&root.0, "recover-marker", &old_url, &new_url, false);
    assert_eq!(snapshot(&root.0), before);
    run_child(&root.0, "resume-fresh", &old_url, &new_url, false);
    ensure_private_records(&root.0);
    run_child(&root.0, "reconcile", &old_url, &new_url, false);
    ensure_private_records(&root.0);
    server.join().unwrap();
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn browser_renewal_migrates_plaintext_checkpoint_and_keeps_protection_on_resume() {
    keyring::assert_isolated();
    let _guard = FIXTURES.lock().unwrap_or_else(|error| error.into_inner());
    let root = Scratch::create("legacy");
    let (listener, old_url, new_url) = local_endpoint();
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        let request = read_headers(&mut first);
        assert!(request.contains(OLD_URL_TOKEN));
        assert_headers_absent(&request);
        full_response(&mut first, OLD_ETAG, CUT);
        drop(first);
        let mut renewal = accept(&listener);
        let request = read_headers(&mut renewal);
        assert!(request.contains(NEW_URL_TOKEN));
        assert!(!request.contains("\r\nrange:"));
        assert_headers_present(&request);
        full_response(&mut renewal, NEW_ETAG, NEXT);
        drop(renewal);
        let mut last = accept(&listener);
        let request = read_headers(&mut last);
        assert!(request.contains(NEW_URL_TOKEN));
        assert!(request.contains(&format!("\r\nrange: bytes={NEXT}-\r\n")));
        assert!(request.contains(&format!("\r\nif-range: {NEW_ETAG}\r\n")));
        assert_headers_absent(&request);
        ranged_response(&mut last, NEW_ETAG, NEXT);
    });
    run_child(&root.0, "ordinary", &old_url, &new_url, false);
    let journal = root.0.join("state").join(format!("{ID}.resume"));
    let legacy = fs::read(&journal).unwrap();
    assert!(contains(&legacy, OLD_URL_TOKEN));
    assert!(contains(&legacy, OLD_ETAG));
    run_child(&root.0, "renew", &old_url, &new_url, false);
    ensure_private_records(&root.0);

    // Simulate replay of an older plaintext checkpoint in this synthetic
    // profile. The live protection marker must refuse it, not migrate it
    // again. Restore the known authentic bytes before proceeding normally.
    let sealed = fs::read(&journal).unwrap();
    fs::write(&journal, &legacy).unwrap();
    let downgraded = snapshot(&root.0);
    run_child(&root.0, "downgraded", &old_url, &new_url, false);
    assert_eq!(snapshot(&root.0), downgraded);
    fs::write(&journal, sealed).unwrap();

    run_child(&root.0, "resume-renewed", &old_url, &new_url, false);
    ensure_private_records(&root.0);
    run_child(&root.0, "reconcile", &old_url, &new_url, false);
    ensure_private_records(&root.0);
    server.join().unwrap();
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn protected_restart_without_validator_retires_checkpoint_without_downgrading() {
    keyring::assert_isolated();
    let _guard = FIXTURES.lock().unwrap_or_else(|error| error.into_inner());
    let root = Scratch::create("retirement");
    let (listener, old_url, new_url) = local_endpoint();
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        let request = read_headers(&mut first);
        assert!(request.contains(OLD_URL_TOKEN));
        assert_headers_present(&request);
        full_response(&mut first, OLD_ETAG, CUT);
        drop(first);
        let mut weak = accept(&listener);
        let request = read_headers(&mut weak);
        assert!(request.contains(NEW_URL_TOKEN));
        assert!(!request.contains("\r\nrange:"));
        assert_headers_present(&request);
        write!(
            weak,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            BODY.len()
        )
        .unwrap();
        weak.write_all(&BODY[..NEXT]).unwrap();
        drop(weak);
        let mut last = accept(&listener);
        let request = read_headers(&mut last);
        assert!(request.contains(NEW_URL_TOKEN));
        assert!(!request.contains("\r\nrange:"));
        assert_headers_absent(&request);
        full_response(&mut last, NEW_ETAG, BODY.len());
    });
    run_child(&root.0, "fresh", &old_url, &new_url, false);
    run_child(&root.0, "restart-weak", &old_url, &new_url, false);
    ensure_private_records(&root.0);
    let before = snapshot(&root.0);
    run_child(&root.0, "restart-retired-locked", &old_url, &new_url, true);
    assert_eq!(snapshot(&root.0), before);
    run_child(&root.0, "restart-retired", &old_url, &new_url, false);
    ensure_private_records(&root.0);
    run_child(&root.0, "reconcile", &old_url, &new_url, false);
    server.join().unwrap();
}
