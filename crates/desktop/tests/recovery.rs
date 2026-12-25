#![forbid(unsafe_code)]

#[path = "../src/test_support/keyring.rs"]
mod keyring;

use radiance_desktop::{
    TransferUpdate, download_recoverable, resolve_destination, restart_download,
    resume::{Profile, continue_transfer},
};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const BODY: &[u8] = b"first bytes; second bytes\n";
const CUT: usize = 12;
const ID: u64 = 123;

// The subprocess test can briefly inherit flock descriptors between fork and exec.
// Run the recovery fixtures separately so that lock is never from an unrelated test.
static FIXTURES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn read_headers(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.extend(byte);
        assert!(request.len() < 16_384);
    }
    String::from_utf8(request).unwrap().to_ascii_lowercase()
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match listener.accept() {
            Ok((stream, _)) => return stream,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5))
            }
            Err(error) => panic!("accept fixture: {error}"),
        }
    }
}

fn checkpoint_offset(journal: &std::path::Path) -> u64 {
    use radiance_storage::{RecoverablePartial, Recovery};
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match RecoverablePartial::open(journal) {
            Ok(Recovery::Partial(part)) => return part.offset(),
            Ok(Recovery::Published { .. }) => panic!("fixture published an incomplete transfer"),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("could not inspect durable checkpoint: {error}"),
        }
    }
}

#[test]
fn recovery_child() {
    let Some(phase) = std::env::var_os("RADIANCE_TEST_RECOVERY_PHASE") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("RADIANCE_TEST_RECOVERY_ROOT").unwrap());
    let url = std::env::var("RADIANCE_TEST_RECOVERY_URL").unwrap();
    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let file = root.join("result.bin");
    let stop = AtomicBool::new(false);
    if phase == "start" {
        let choice = resolve_destination(&url, file.to_str().unwrap()).unwrap();
        let (_, result) = download_recoverable(&url, choice, Some(&journal), &stop, |_| {});
        assert!(result.is_err());
        assert!(!file.exists());
    } else if phase == "resume" {
        let rows = profile.recover().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].received, CUT as u64);
        assert!(!rows[0].completed);
        assert_eq!(
            continue_transfer(&journal, &stop, |_| {}).unwrap(),
            BODY.len() as u64
        );
        assert_eq!(fs::read(file).unwrap(), BODY);
    } else {
        let rows = profile.recover().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].completed);
        assert_eq!(rows[0].received, BODY.len() as u64);
    }
}

#[test]
fn a_new_process_requests_the_checkpoint_and_publishes_identical_bytes() {
    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    let root = std::env::temp_dir().join(format!("radiance-recovery-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        let request = read_headers(&mut first);
        assert!(!request.contains("\r\nrange:"));
        write!(
            first,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
            BODY.len()
        )
        .unwrap();
        first.write_all(&BODY[..CUT]).unwrap();
        drop(first);
        let mut second = accept(&listener);
        let request = read_headers(&mut second);
        assert!(
            request.contains(&format!("\r\nrange: bytes={CUT}-\r\n")),
            "{request}"
        );
        assert!(request.contains("\r\nif-range: \"v1\"\r\n"), "{request}");
        write!(second, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {CUT}-{}/{}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n", BODY.len() - CUT, BODY.len() - 1, BODY.len()).unwrap();
        second.write_all(&BODY[CUT..]).unwrap();
    });
    for phase in ["start", "resume", "reconcile"] {
        let executable = std::env::current_exe().unwrap();
        // An opt-in runner can execute the test binary again without host binfmt.
        let mut child = if let Some(runner) = std::env::var_os("RADIANCE_TEST_EXEC_RUNNER") {
            let mut command = Command::new(runner);
            command.arg(&executable);
            command
        } else {
            Command::new(&executable)
        };
        let output = child
            .args(["--exact", "recovery_child", "--nocapture"])
            .env("RADIANCE_TEST_RECOVERY_PHASE", phase)
            .env("RADIANCE_TEST_RECOVERY_ROOT", &root)
            .env("RADIANCE_TEST_RECOVERY_URL", &url)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{phase}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    server.join().unwrap();
}

#[test]
fn reopening_a_paused_empty_download_revalidates_and_publishes() {
    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    let root = std::env::temp_dir().join(format!("radiance-empty-recovery-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/empty", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let mut stream = accept(&listener);
            assert!(!read_headers(&mut stream).contains("\r\nrange:"));
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nETag: \"empty\"\r\nConnection: close\r\n\r\n").unwrap();
        }
    });
    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let file = root.join("empty");
    let choice = resolve_destination(&url, file.to_str().unwrap()).unwrap();
    let stop = AtomicBool::new(false);
    let (_, first) = download_recoverable(&url, choice, Some(&journal), &stop, |update| {
        if matches!(update, TransferUpdate::Recoverable) {
            stop.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(
        first.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionAborted
    );
    assert!(!file.exists());
    let mut offsets = Vec::new();
    let result = continue_transfer(&journal, &AtomicBool::new(false), |update| {
        if let TransferUpdate::DurableOffset { received, total } = update {
            offsets.push((received, total));
        }
    });
    assert_eq!(result.unwrap(), 0);
    assert_eq!(offsets, [(0, 0)]);
    assert_eq!(fs::metadata(file).unwrap().len(), 0);
    server.join().unwrap();
}

#[test]
fn interrupted_resume_keeps_the_offset_across_unavailable_responses() {
    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    use std::io::ErrorKind;
    const NEXT: usize = CUT + 4;
    let root = std::env::temp_dir().join(format!(
        "radiance-interrupted-resume-{}",
        std::process::id()
    ));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        assert!(!read_headers(&mut first).contains("\r\nrange:"));
        write!(
            first,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
            BODY.len()
        )
        .unwrap();
        first.write_all(&BODY[..CUT]).unwrap();
        drop(first);

        let mut interrupted = accept(&listener);
        let request = read_headers(&mut interrupted);
        assert!(request.contains(&format!("\r\nrange: bytes={CUT}-\r\n")));
        assert!(request.contains("\r\nif-range: \"v1\"\r\n"));
        write!(interrupted, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {CUT}-{}/{}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n", BODY.len() - CUT, BODY.len() - 1, BODY.len()).unwrap();
        interrupted.write_all(&BODY[CUT..NEXT]).unwrap();
        drop(interrupted);

        for response in [
            &b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
            &b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
            &b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
            &b"HTTP/1.1 403 Forbidden\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad"[..],
        ] {
            let mut stream = accept(&listener);
            let request = read_headers(&mut stream);
            assert!(request.contains(&format!("\r\nrange: bytes={NEXT}-\r\n")));
            assert!(request.contains("\r\nif-range: \"v1\"\r\n"));
            stream.write_all(response).unwrap();
        }

        let mut final_response = accept(&listener);
        let request = read_headers(&mut final_response);
        assert!(request.contains(&format!("\r\nrange: bytes={NEXT}-\r\n")));
        assert!(request.contains("\r\nif-range: \"v1\"\r\n"));
        write!(final_response, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {NEXT}-{}/{}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n", BODY.len() - NEXT, BODY.len() - 1, BODY.len()).unwrap();
        final_response.write_all(&BODY[NEXT..]).unwrap();
    });

    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let dest = root.join("result.bin");
    let target = resolve_destination(&url, dest.to_str().unwrap()).unwrap();
    let stop = AtomicBool::new(false);
    let (_, initial) = download_recoverable(&url, target, Some(&journal), &stop, |_| {});
    assert_eq!(initial.unwrap_err().kind(), ErrorKind::UnexpectedEof);
    assert_eq!(checkpoint_offset(&journal), CUT as u64);
    assert_eq!(
        continue_transfer(&journal, &stop, |_| {})
            .unwrap_err()
            .kind(),
        ErrorKind::UnexpectedEof
    );
    assert_eq!(checkpoint_offset(&journal), NEXT as u64);

    for expected in [
        ErrorKind::ConnectionReset,
        ErrorKind::NotConnected,
        ErrorKind::NotConnected,
        ErrorKind::InvalidData,
    ] {
        let err = continue_transfer(&journal, &stop, |_| {}).unwrap_err();
        assert_eq!(err.kind(), expected);
        assert_eq!(checkpoint_offset(&journal), NEXT as u64);
        assert!(!dest.exists());
    }
    assert_eq!(
        continue_transfer(&journal, &stop, |_| {}).unwrap(),
        BODY.len() as u64
    );
    assert_eq!(fs::read(dest).unwrap(), BODY);
    server.join().unwrap();
}

#[test]
fn periodic_and_cleanup_notices_match_the_durable_offset_after_pausing() {
    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    const MIB: usize = 1024 * 1024;
    let root =
        std::env::temp_dir().join(format!("radiance-checkpoint-notice-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut stream = accept(&listener);
        read_headers(&mut stream);
        stream
            .set_write_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"notice-test\"\r\nConnection: close\r\n\r\n", 3 * MIB).unwrap();
        let block = [0x41; 32 * 1024];
        for _ in 0..(3 * MIB / block.len()) {
            if let Err(error) = stream.write_all(&block) {
                assert!(matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                ));
                break;
            }
        }
    });
    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let file = root.join("result.bin");
    let choice = resolve_destination(&url, file.to_str().unwrap()).unwrap();
    let stop = AtomicBool::new(false);
    let mut saved_and_reported = Vec::new();
    let mut progress = 0;
    let (_, result) =
        download_recoverable(&url, choice, Some(&journal), &stop, |update| match update {
            TransferUpdate::Progress { received, .. } => progress = received,
            TransferUpdate::Checkpoint { received } => {
                assert!(received <= progress);
                saved_and_reported.push(received);
                stop.store(true, Ordering::Relaxed);
            }
            _ => {}
        });
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionAborted
    );
    assert!(!file.exists());
    let [periodic, cleanup] = saved_and_reported.as_slice() else {
        panic!("expected periodic and cleanup checkpoints: {saved_and_reported:?}");
    };
    assert!(*periodic >= 2 * MIB as u64);
    assert_eq!(cleanup, periodic);
    assert_eq!(profile.recover().unwrap()[0].received, *cleanup);
    server.join().unwrap();
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn a_new_url_only_replaces_the_journal_after_the_durable_prefix_matches() {
    keyring::assert_isolated();
    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    const NEXT: usize = CUT + 3;
    let root = std::env::temp_dir().join(format!("radiance-new-link-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let old_url = format!("http://{address}/old");
    let wrong_url = format!("http://{address}/wrong");
    let fresh_url = format!("http://{address}/fresh?token=renewed");
    let server = thread::spawn(move || {
        let mut first = accept(&listener);
        assert!(read_headers(&mut first).starts_with("get /old "));
        write!(
            first,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
            BODY.len()
        )
        .unwrap();
        first.write_all(&BODY[..CUT]).unwrap();
        drop(first);

        let mut wrong = accept(&listener);
        let headers = read_headers(&mut wrong);
        assert!(headers.starts_with("get /wrong "));
        assert!(!headers.contains("cookie: fresh="));
        assert!(!headers.contains("\r\nrange:"));
        write!(
            wrong,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
            BODY.len()
        )
        .unwrap();
        wrong.write_all(&[b'x'; BODY.len()]).unwrap();
        drop(wrong);

        let mut fresh = accept(&listener);
        let headers = read_headers(&mut fresh);
        assert!(headers.starts_with("get /fresh?token=renewed "));
        assert!(headers.contains("cookie: fresh=private"));
        assert!(!headers.contains("\r\nrange:"));
        write!(
            fresh,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v2\"\r\nConnection: close\r\n\r\n",
            BODY.len()
        )
        .unwrap();
        fresh.write_all(&BODY[..NEXT]).unwrap();
        drop(fresh);

        let mut again = accept(&listener);
        let headers = read_headers(&mut again);
        assert!(headers.starts_with("get /fresh?token=renewed "));
        assert!(headers.contains("cookie: fresh=private"));
        assert!(headers.contains(&format!("\r\nrange: bytes={NEXT}-\r\n")));
        assert!(headers.contains("\r\nif-range: \"v2\"\r\n"));
        write!(again, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {NEXT}-{}/{}\r\nContent-Length: {}\r\nETag: \"v2\"\r\nConnection: close\r\n\r\n", BODY.len() - 1, BODY.len(), BODY.len() - NEXT).unwrap();
        again.write_all(&BODY[NEXT..]).unwrap();
    });

    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let target = root.join("result.bin");
    let choice = resolve_destination(&old_url, target.to_str().unwrap()).unwrap();
    let stop = AtomicBool::new(false);
    let (_, initial) = download_recoverable(&old_url, choice, Some(&journal), &stop, |_| {});
    assert_eq!(
        initial.unwrap_err().kind(),
        std::io::ErrorKind::UnexpectedEof
    );

    let options = radiance_desktop::TransferOptions {
        limit: radiance_desktop::ConnectionLimit::SINGLE,
        browser_context: radiance_http::BrowserRequestContext::new(
            &fresh_url,
            None,
            None,
            Some("fresh=private"),
        ),
        ..Default::default()
    };
    let original = fs::read(&journal).unwrap();
    let failure = radiance_desktop::resume::continue_link_with_options(
        &journal,
        &wrong_url,
        &stop,
        &options,
        |notice| {
            assert!(!matches!(notice, TransferUpdate::VerifiedNewLink));
        },
    )
    .unwrap_err();
    assert!(matches!(
        failure
            .get_ref()
            .and_then(|source| source.downcast_ref::<radiance_http::Error>()),
        Some(radiance_http::Error::RepresentationChanged),
    ));
    // The browser context requires migrating the original checkpoint even
    // when the unverified replacement is rejected. Its identity is unchanged.
    let migrated = fs::read(&journal).unwrap();
    assert_ne!(migrated, original);
    assert!(
        !migrated
            .windows(old_url.len())
            .any(|bytes| bytes == old_url.as_bytes())
    );
    assert!(
        !migrated
            .windows(wrong_url.len())
            .any(|bytes| bytes == wrong_url.as_bytes())
    );
    let radiance_storage::Recovery::Partial(part) =
        radiance_storage::RecoverablePartial::open_protected(&journal).unwrap()
    else {
        panic!("expected a protected partial");
    };
    assert_eq!(part.url(), old_url);
    assert_eq!(part.offset(), CUT as u64);
    drop(part);
    assert!(!target.exists());

    let mut notified = false;
    let mut verified_prefix = Vec::new();
    let failure = radiance_desktop::resume::continue_link_with_options(
        &journal,
        &fresh_url,
        &stop,
        &options,
        |notice| match notice {
            TransferUpdate::VerifyingPrefix { matched, total } => {
                assert!(!notified);
                assert!(matched <= total);
                verified_prefix.push((matched, total));
            }
            TransferUpdate::VerifiedNewLink => {
                assert_eq!(verified_prefix.last(), Some(&(CUT as u64, CUT as u64)));
                notified = true;
            }
            _ => {}
        },
    )
    .unwrap_err();
    assert_eq!(failure.kind(), std::io::ErrorKind::UnexpectedEof);
    assert!(notified);
    assert_eq!(verified_prefix.first(), Some(&(0, CUT as u64)));
    let radiance_storage::Recovery::Partial(part) =
        radiance_storage::RecoverablePartial::open_protected(&journal).unwrap()
    else {
        panic!("expected a protected partial");
    };
    assert_eq!(part.offset(), NEXT as u64);
    assert_eq!(part.url(), fresh_url);
    drop(part);
    assert!(!target.exists());
    assert_eq!(
        radiance_desktop::resume::continue_with_options(&journal, &stop, &options, |_| {}).unwrap(),
        BODY.len() as u64
    );
    assert_eq!(fs::read(target).unwrap(), BODY);
    server.join().unwrap();
}

#[test]
fn replacement_verifies_parallel_ranges_without_trusting_a_matching_etag() {
    verify_replacement_ranges(false);
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn browser_replacement_preserves_parallel_verification_and_throttle_fallback() {
    keyring::assert_isolated();
    verify_replacement_ranges(true);
}

fn verify_replacement_ranges(browser: bool) {
    use radiance_desktop::{
        TransferOptions,
        resume::{CHECKPOINT_BYTES, continue_link_with_options},
    };
    use std::sync::atomic::AtomicUsize;

    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    let offset = (4 * CHECKPOINT_BYTES) as usize;
    let body: Vec<u8> = (0..offset + 8192).map(|n| (n % 251) as u8).collect();
    for mode in [
        "same",
        "valid",
        "corrupt",
        "throttled-probe",
        "throttled-prefix",
        "throttled-suffix",
    ] {
        let root =
            std::env::temp_dir().join(format!("rd-link-{mode}-{browser}-{}", std::process::id()));
        let profile = Profile::open(&root.join("state")).unwrap();
        let journal = profile.journal(ID);
        let target = root.join("file.bin");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let original_url = format!("{base}/old");
        let candidate = if mode == "same" {
            original_url.clone()
        } else {
            format!("{base}/new")
        };
        let partial = radiance_storage::PartialFile::create(&target).unwrap();
        let mut partial = if browser {
            partial.enroll_protected(&journal, &original_url, "\"shared\"", body.len() as u64)
        } else {
            partial.enroll(&journal, &original_url, "\"shared\"", body.len() as u64)
        }
        .unwrap();
        partial.write_all(&body[..offset]).unwrap();
        partial.checkpoint().unwrap();
        drop(partial);
        let saved = fs::read(&journal).unwrap();
        let mut remote = body.clone();
        if mode == "corrupt" {
            remote[offset - 1] ^= 1;
        }
        let stop_server = AtomicBool::new(false);
        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);
        let missing_prefix = AtomicUsize::new(0);
        let sent_full = AtomicBool::new(false);
        let (result, verified) = thread::scope(|scope| {
            let server = scope.spawn(|| {
                thread::scope(|requests| {
                    while !stop_server.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((mut socket, _)) => {
                                let remote = &remote;
                                let (active, max_active, missing_prefix, sent_full) =
                                    (&active, &max_active, &missing_prefix, &sent_full);
                                requests.spawn(move || {
                                    let headers = read_headers(&mut socket);
                                    assert!(headers.contains("\r\nuser-agent: radiance recovery fixture/1.0\r\n"));
                                    assert_eq!(
                                        headers.contains("\r\ncookie: fixture=browser\r\n"),
                                        browser,
                                    );
                                    let Some((start, end)) = headers.lines().find_map(|line| {
                                        line.strip_prefix("range: bytes=")?.split_once('-')
                                    }) else {
                                        assert!(!sent_full.swap(true, Ordering::Relaxed), "unexpected replacement GET");
                                        // Only throttle cases need the body of the retained stream.
                                        write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"shared\"\r\nConnection: close\r\n\r\n", remote.len()).unwrap();
                                        if mode.starts_with("throttled-") {
                                            socket.set_write_timeout(Some(Duration::from_secs(8))).unwrap();
                                            socket.write_all(remote).unwrap();
                                        }
                                        return;
                                    };
                                    assert!(headers.contains("\r\nif-range: \"shared\"\r\n"));
                                    let start = start.parse::<usize>().unwrap();
                                    let end = end.parse::<usize>().unwrap_or(remote.len() - 1);
                                    if (mode == "throttled-probe" && start == 0)
                                        || (mode == "throttled-prefix" && start > 0 && end < offset)
                                        || (mode == "throttled-suffix" && start == offset)
                                    {
                                        write!(socket, "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                                        return;
                                    }
                                    if end < offset {
                                        missing_prefix.fetch_add(end - start + 1, Ordering::Relaxed);
                                    }
                                    let simultaneous = active.fetch_add(1, Ordering::Relaxed) + 1;
                                    max_active.fetch_max(simultaneous, Ordering::Relaxed);
                                    thread::sleep(Duration::from_millis(25));
                                    write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"shared\"\r\nConnection: close\r\n\r\n", end - start + 1, remote.len()).unwrap();
                                    socket.write_all(&remote[start..=end]).unwrap();
                                    active.fetch_sub(1, Ordering::Relaxed);
                                });
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(1)),
                            Err(error) => panic!("accept fixture: {error}"),
                        }
                    }
                });
            });
            let mut verified = false;
            let result = continue_link_with_options(
                &journal,
                &candidate,
                &AtomicBool::new(false),
                &TransferOptions {
                    user_agent: radiance_http::UserAgent::parse("Radiance Recovery Fixture/1.0")
                        .unwrap(),
                    browser_context: browser.then(|| {
                        radiance_http::BrowserRequestContext::new(
                            &candidate,
                            None,
                            None,
                            Some("fixture=browser"),
                        )
                        .unwrap()
                    }),
                    ..TransferOptions::default()
                },
                |event| {
                    if matches!(event, TransferUpdate::VerifiedNewLink) {
                        verified = true;
                    }
                },
            );
            stop_server.store(true, Ordering::Relaxed);
            server.join().unwrap();
            (result, verified)
        });
        if mode.starts_with("throttled-") {
            assert!(sent_full.load(Ordering::Relaxed));
            let expected_prefix = match mode {
                "throttled-probe" => 0,
                "throttled-prefix" => CHECKPOINT_BYTES as usize,
                _ => offset,
            };
            assert_eq!(missing_prefix.load(Ordering::Relaxed), expected_prefix);
        } else if mode != "same" {
            assert!(max_active.load(Ordering::Relaxed) >= 2);
            assert_eq!(missing_prefix.load(Ordering::Relaxed), offset);
            assert!(sent_full.load(Ordering::Relaxed));
        } else {
            assert!(!sent_full.load(Ordering::Relaxed));
            assert_eq!(missing_prefix.load(Ordering::Relaxed), 0);
        }
        if mode == "corrupt" {
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .get_ref()
                    .and_then(|source| source.downcast_ref::<radiance_http::Error>()),
                Some(&radiance_http::Error::RepresentationChanged)
            );
            assert!(!verified);
            assert_eq!(fs::read(&journal).unwrap(), saved);
            if browser {
                let radiance_storage::Recovery::Partial(part) =
                    radiance_storage::RecoverablePartial::open_protected(&journal).unwrap()
                else {
                    panic!("expected protected checkpoint");
                };
                assert_eq!(part.url(), original_url);
                assert_eq!(part.offset(), offset as u64);
            } else {
                assert_eq!(checkpoint_offset(&journal), offset as u64);
            }
            assert!(!target.exists());
        } else {
            assert_eq!(result.unwrap(), body.len() as u64);
            assert!(verified);
            assert_eq!(fs::read(&target).unwrap(), body);
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn query_renewal_compares_only_the_required_windows_and_retains_the_response() {
    verify_query_renewal(false);
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn browser_query_renewal_preserves_the_protected_checkpoint() {
    keyring::assert_isolated();
    verify_query_renewal(true);
}

fn verify_query_renewal(browser: bool) {
    use radiance_desktop::{ConnectionLimit, TransferOptions, resume::continue_link_with_options};
    use radiance_storage::{PartialFile, RecoverablePartial, Recovery};

    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    const OVERLAP: usize = 64 * 1024;
    const LARGE_OFFSET: usize = 1_000_007;
    for mode in [
        "unchanged-tag",
        "changed-tag",
        "short-prefix",
        "tail-mismatch",
        "head-mismatch",
        "cancel",
        "different-path",
        "different-origin",
        "ignored-range",
        "ignored-range-mismatch",
        "head-ignored-range",
        "tail-ignored-range",
        "tail-ignored-range-mismatch",
    ] {
        let root = std::env::temp_dir().join(format!(
            "rd-query-renewal-{browser}-{mode}-{}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let profile = Profile::open(&root.join("state")).unwrap();
        let journal = profile.journal(ID);
        let target = root.join("file.bin");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let unused_origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let old_address = if mode == "different-origin" {
            unused_origin.local_addr().unwrap()
        } else {
            address
        };
        let original = format!("http://{old_address}/file?token=old");
        let new_path = if mode == "different-path" {
            "/other"
        } else {
            "/file"
        };
        let candidate = format!("http://{address}{new_path}?token=new");
        let offset = if mode == "short-prefix" {
            113
        } else {
            LARGE_OFFSET
        };
        let tail_start = offset.saturating_sub(OVERLAP);
        // This nonintegral percentage detects truncation rather than rounding up.
        let head_size = (offset * 3).div_ceil(100).min(tail_start);
        let body: Vec<_> = (0..offset + 8192).map(|n| (n % 251) as u8).collect();
        let mut remote = body.clone();
        match mode {
            "tail-mismatch" => remote[offset - 1] ^= 1,
            "head-mismatch" => remote[head_size - 1] ^= 1,
            "ignored-range-mismatch" | "tail-ignored-range-mismatch" => {
                remote[offset / 2] ^= 1;
            }
            _ => {}
        }
        let new_tag = if matches!(mode, "unchanged-tag" | "tail-mismatch") {
            "\"old\""
        } else {
            "\"new\""
        };
        let eligible = !matches!(mode, "different-path" | "different-origin");
        let full = !eligible || mode.starts_with("ignored-range");
        let mismatch = mode.ends_with("mismatch");
        let cancel = mode == "cancel";

        let partial = PartialFile::create(&target).unwrap();
        let mut part = if browser {
            partial.enroll_protected(&journal, &original, "\"old\"", body.len() as u64)
        } else {
            partial.enroll(&journal, &original, "\"old\"", body.len() as u64)
        }
        .unwrap();
        part.write_all(&body[..offset]).unwrap();
        assert_eq!(part.checkpoint().unwrap(), offset as u64);
        drop(part);
        let partial_path = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "part"))
            .unwrap();
        let original_journal = fs::read(&journal).unwrap();

        let stop = AtomicBool::new(false);
        let stop_server = AtomicBool::new(false);
        let mut progress = Vec::new();
        let mut verified = false;
        let (result, requests) = thread::scope(|scope| {
            let server = scope.spawn(|| {
                let mut requests = Vec::new();
                while !stop_server.load(Ordering::Relaxed) {
                    let mut socket = match listener.accept() {
                        Ok((socket, _)) => socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        Err(error) => panic!("accept renewal: {error}"),
                    };
                    socket.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
                    let headers = read_headers(&mut socket);
                    assert!(headers.starts_with(&format!("get {new_path}?token=new ")));
                    assert_eq!(
                        headers.contains("\r\ncookie: fixture=query-renewal\r\n"),
                        browser,
                    );
                    let range = headers.lines().find_map(|line| line.strip_prefix("range: bytes="));
                    let validator = headers.lines().find_map(|line| line.strip_prefix("if-range: "));
                    requests.push((range.map(str::to_owned), validator.map(str::to_owned)));

                    // Serve only well-formed fixture requests. Unexpected requests
                    // fail the exact request sequence assertion below.
                    let (start, end) = if let Some((start, end)) = range.and_then(|r| r.split_once('-')) {
                        (
                            start.parse::<usize>().unwrap(),
                            end.parse::<usize>().unwrap_or(remote.len() - 1),
                        )
                    } else {
                        (0, remote.len() - 1)
                    };
                    let ignored = (mode == "head-ignored-range" && requests.len() == 2)
                        || (mode.starts_with("tail-ignored-range") && requests.len() == 3);
                    if full || ignored || range.is_none() {
                        write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: {new_tag}\r\nConnection: close\r\n\r\n",
                            remote.len(),
                        )
                        .unwrap();
                        let _ = socket.write_all(&remote);
                    } else {
                        write!(
                            socket,
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: {new_tag}\r\nConnection: close\r\n\r\n",
                            end - start + 1,
                            remote.len(),
                        )
                        .unwrap();
                        // The UI throttles verification notices. Slow the head
                        // sample just enough to exercise cancellation after a
                        // positive progress update, before the tail request.
                        if cancel && start == 0 && end < offset {
                            thread::sleep(Duration::from_millis(350));
                        }
                        // An intentional mismatch or cancellation may close the body early.
                        let _ = socket.write_all(&remote[start..=end]);
                    }
                }
                requests
            });

            struct StopServer<'a>(&'a AtomicBool);
            impl Drop for StopServer<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let stop_guard = StopServer(&stop_server);
            let result = continue_link_with_options(
                &journal,
                &candidate,
                &stop,
                &TransferOptions {
                    limit: ConnectionLimit::SINGLE,
                    browser_context: browser.then(|| {
                        radiance_http::BrowserRequestContext::new(
                            &candidate,
                            None,
                            None,
                            Some("fixture=query-renewal"),
                        )
                        .unwrap()
                    }),
                    ..Default::default()
                },
                |notice| match notice {
                    TransferUpdate::VerifyingPrefix { matched, total } => {
                        assert!(!verified);
                        assert!(matched <= total);
                        assert!(progress.last().is_none_or(|p: &(u64, u64)| {
                            if p.1 == total {
                                p.0 <= matched
                            } else {
                                matched == 0 && p.1 < total
                            }
                        }));
                        progress.push((matched, total));
                        if cancel && matched > 0 {
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                    TransferUpdate::VerifiedNewLink => {
                        assert!(!verified);
                        verified = true;
                    }
                    _ => {}
                },
            );
            drop(stop_guard);
            (result, server.join().unwrap())
        });

        let mut expected = vec![(eligible.then(|| format!("{tail_start}-")), None)];
        if !full && new_tag != "\"old\"" && head_size != 0 {
            expected.push((
                Some(format!("0-{}", head_size - 1)),
                Some(new_tag.to_owned()),
            ));
            if !matches!(mode, "head-mismatch" | "head-ignored-range") && !cancel {
                expected.push((Some(format!("{tail_start}-")), Some(new_tag.to_owned())));
            }
        }
        assert_eq!(requests, expected, "{mode} (browser={browser})");

        if mismatch || cancel {
            let error = result.unwrap_err();
            if mismatch {
                assert_eq!(
                    error
                        .get_ref()
                        .and_then(|source| source.downcast_ref::<radiance_http::Error>()),
                    Some(&radiance_http::Error::RepresentationChanged),
                    "{mode}",
                );
            } else {
                assert_eq!(error.kind(), std::io::ErrorKind::ConnectionAborted);
            }
            assert!(!verified);
            assert_eq!(fs::read(&journal).unwrap(), original_journal);
            assert_eq!(fs::read(&partial_path).unwrap(), body[..offset]);
            let recovery = if browser {
                RecoverablePartial::open_protected(&journal)
            } else {
                RecoverablePartial::open(&journal)
            }
            .unwrap();
            let Recovery::Partial(part) = recovery else {
                panic!("expected original partial");
            };
            assert_eq!(part.url(), original);
            assert_eq!(part.etag(), "\"old\"");
            assert_eq!(part.offset(), offset as u64);
            assert!(!target.exists());
        } else {
            assert_eq!(result.unwrap(), body.len() as u64, "{mode}");
            assert!(verified);
            assert_eq!(fs::read(&target).unwrap(), body);
            let sample_size =
                (offset - tail_start + if new_tag == "\"old\"" { 0 } else { head_size }) as u64;
            let verified_size = if full || mode.contains("ignored-range") {
                offset as u64
            } else {
                sample_size
            };
            let initial_total = if full || mode == "head-ignored-range" {
                offset as u64
            } else {
                sample_size
            };
            assert_eq!(progress.first(), Some(&(0, initial_total)), "{mode}");
            assert_eq!(
                progress.last(),
                Some(&(verified_size, verified_size)),
                "{mode}"
            );
        }
    }
}

#[test]
fn a_failed_full_get_preserves_the_checkpoint_and_a_valid_full_get_restarts_it() {
    use radiance_storage::{PartialFile, discard_checkpoint};
    let _fixture = FIXTURES.lock().unwrap_or_else(|poison| poison.into_inner());
    const NEW_BODY: &[u8] = b"a completely different file";
    let root = std::env::temp_dir().join(format!("radiance-restart-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut ranged = accept(&listener);
        assert!(read_headers(&mut ranged).contains(&format!("\r\nrange: bytes={CUT}-\r\n")));
        ranged.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        drop(ranged);

        let mut broken = accept(&listener);
        assert!(!read_headers(&mut broken).contains("\r\nrange:"));
        broken
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        drop(broken);

        let mut truncated = accept(&listener);
        assert!(!read_headers(&mut truncated).contains("\r\nrange:"));
        truncated
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n")
            .unwrap();
        drop(truncated);

        let mut full = accept(&listener);
        assert!(!read_headers(&mut full).contains("\r\nrange:"));
        write!(
            full,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v2\"\r\nConnection: close\r\n\r\n",
            NEW_BODY.len()
        )
        .unwrap();
        full.write_all(NEW_BODY).unwrap();
    });

    let profile = Profile::open(&root.join("state")).unwrap();
    let journal = profile.journal(ID);
    let destination = root.join("result.bin");
    let mut part = PartialFile::create(&destination)
        .unwrap()
        .enroll(&journal, &url, "\"v1\"", BODY.len() as u64)
        .unwrap();
    part.write_all(&BODY[..CUT]).unwrap();
    assert_eq!(part.checkpoint().unwrap(), CUT as u64);
    drop(part);
    let stop = AtomicBool::new(false);
    let error = continue_transfer(&journal, &stop, |_| {}).unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<radiance_http::Error>(),
        Some(&radiance_http::Error::RepresentationChanged)
    );
    let error = restart_download(
        &url,
        &destination,
        Some(&journal),
        &stop,
        || panic!("the checkpoint must survive a missing full URL"),
        |_| panic!("must not announce a restart"),
    )
    .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<radiance_http::Error>(),
        Some(&radiance_http::Error::UnexpectedStatus(404))
    );
    assert_eq!(checkpoint_offset(&journal), CUT as u64);
    assert!(!destination.exists());
    assert!(
        restart_download(
            &url,
            &destination,
            Some(&journal),
            &stop,
            || panic!("headers are not enough to discard a partial"),
            |_| panic!("must not announce a restart with an empty truncated body")
        )
        .is_err()
    );
    assert_eq!(checkpoint_offset(&journal), CUT as u64);
    let mut restarted = false;
    let size = restart_download(
        &url,
        &destination,
        Some(&journal),
        &stop,
        || {
            assert!(discard_checkpoint(&journal, &destination, false)?);
            Ok(())
        },
        |update| match update {
            TransferUpdate::Restarted => restarted = true,
            TransferUpdate::Progress { .. } => assert!(restarted),
            _ => {}
        },
    )
    .unwrap();
    assert!(restarted);
    assert_eq!(size, NEW_BODY.len() as u64);
    assert_eq!(fs::read(&destination).unwrap(), NEW_BODY);
    server.join().unwrap();
}
