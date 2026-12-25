#![forbid(unsafe_code)]

use radiance_desktop::{
    TransferOptions, TransferUpdate, download, download_to, download_to_observed,
    download_with_options, resolve_destination,
    resume::{Profile, continue_with_options},
};
use std::{
    fs,
    io::{self, Read, Write},
    net::TcpListener,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }

    fn under(parent: &Path) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("radiance-transfer-{}-{serial}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("create test directory: {error}"),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn serve(body: &'static [u8], declared_length: usize) -> (String, thread::JoinHandle<()>) {
    serve_with_disposition(body, declared_length, None)
}

fn serve_with_disposition(
    body: &'static [u8],
    declared_length: usize,
    disposition: Option<&'static str>,
) -> (String, thread::JoinHandle<()>) {
    serve_with_headers(body, declared_length, disposition, "", "")
}

fn serve_with_headers(
    body: &'static [u8],
    declared_length: usize,
    disposition: Option<&'static str>,
    extra_headers: impl Into<String>,
    status: &'static str,
) -> (String, thread::JoinHandle<()>) {
    let extra_headers = extra_headers.into();
    let status = if status.is_empty() { "200 OK" } else { status };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let task = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept test connection: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0u8; 1];
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
            assert!(header.len() <= 16 * 1024);
        }
        assert!(header.starts_with(b"GET /file HTTP/1."));
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {declared_length}\r\n{extra_headers}Connection: close\r\n"
        )
        .unwrap();
        if let Some(value) = disposition {
            write!(stream, "Content-Disposition: {value}\r\n").unwrap();
        }
        stream.write_all(b"\r\n").unwrap();
        if let Err(error) = stream.write_all(body) {
            assert!(matches!(
                error.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
            ));
        }
    });
    (format!("http://{address}/file"), task)
}

#[test]
fn complete_response_is_published_byte_for_byte() {
    let root = Scratch::new();
    let destination = root.0.join("result.bin");
    let body = b"Radiance\0\xff\r\n";
    let (url, origin) = serve(body, body.len());
    let written = download(&url, &destination).unwrap();
    origin.join().unwrap();
    assert_eq!(written, body.len() as u64);
    assert_eq!(fs::read(destination).unwrap(), body);
}

#[test]
fn truncated_response_never_publishes_a_final_file() {
    let root = Scratch::new();
    let destination = root.0.join("result.bin");
    let (url, origin) = serve(b"short", 200);
    assert!(download(&url, &destination).is_err());
    origin.join().unwrap();
    assert!(!destination.exists());
}

#[test]
fn an_existing_destination_is_rejected_before_any_request() {
    let root = Scratch::new();
    let destination = root.0.join("result.bin");
    fs::write(&destination, b"keep this").unwrap();
    let error = download("not a URL", &destination).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&destination).unwrap(), b"keep this");
}

#[test]
fn an_existing_folder_uses_the_server_filename_and_does_not_overwrite() {
    let root = Scratch::new();
    let folder = root.0.join("Descargas de prueba");
    fs::create_dir(&folder).unwrap();
    let body = b"download into the folder";
    let header = Some("attachment; filename=old.zip; filename*=UTF-8''caf%C3%A9.zip");
    let (url, origin) = serve_with_disposition(body, body.len(), header);
    let choice = resolve_destination(&url, &folder.to_string_lossy()).unwrap();
    assert_eq!(choice.preview(), folder.join("file"));
    assert_eq!(
        resolve_destination(&url, &format!("{}/", folder.display())),
        Some(choice)
    );

    let choice = resolve_destination(&url, &folder.to_string_lossy())
        .unwrap()
        .with_filename_hint("name-from-head.zip");
    let (destination, result) = download_to(&url, choice);
    assert_eq!(destination, folder.join("café.zip"));
    assert_eq!(result.unwrap(), body.len() as u64);
    origin.join().unwrap();
    assert_eq!(fs::read(&destination).unwrap(), body);

    let (url, origin) = serve_with_disposition(b"new", 3, header);
    let choice = resolve_destination(&url, &folder.to_string_lossy()).unwrap();
    let (path, result) = download_to(&url, choice);
    assert_eq!(path, destination);
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    origin.join().unwrap();
    assert_eq!(fs::read(destination).unwrap(), body);
    assert!(resolve_destination(&url, &format!("{}/missing/", folder.display())).is_none());
}

#[test]
fn folder_falls_back_to_the_url_when_the_header_is_absent_or_unsafe() {
    for header in [None, Some("attachment; filename*=UTF-8''..%2Foutside.zip")] {
        let root = Scratch::new();
        let (url, origin) = serve_with_disposition(b"ok", 2, header);
        let choice = resolve_destination(&url, &root.0.to_string_lossy()).unwrap();
        let (path, result) = download_to(&url, choice);
        assert_eq!(result.unwrap(), 2);
        origin.join().unwrap();
        assert_eq!(path, root.0.join("file"));
        assert_eq!(fs::read(path).unwrap(), b"ok");
    }
}

#[test]
fn explicit_filename_overrides_the_server_hint() {
    let root = Scratch::new();
    let (url, origin) = serve_with_disposition(b"ok", 2, Some("attachment; filename=server.txt"));
    let destination = root.0.join("mine.txt");
    let choice = resolve_destination(&url, &destination.to_string_lossy()).unwrap();
    let (path, result) = download_to(&url, choice);
    assert_eq!(result.unwrap(), 2);
    origin.join().unwrap();
    assert_eq!(path, destination);
    assert_eq!(fs::read(path).unwrap(), b"ok");
    assert!(!root.0.join("server.txt").exists());
}

#[test]
fn a_real_transfer_emits_destination_and_positive_progress_before_it_finishes() {
    let root = Scratch::new();
    let folder = root.0.to_str().unwrap();
    let (url, origin) = serve_with_disposition(b"body", 4, Some("attachment; filename=report.pdf"));
    let choice = resolve_destination(&url, folder).unwrap();
    let mut reported = None;
    let mut totals = vec![];
    let (path, result) = download_to_observed(&url, choice, |event| match event {
        TransferUpdate::Connections(1) => {}
        TransferUpdate::Connections(_)
        | TransferUpdate::ConnectionProgress(_)
        | TransferUpdate::NetworkProgress(_) => {
            panic!("single-stream fixture opened parallel ranges")
        }
        TransferUpdate::Destination(path) => {
            assert!(!path.exists());
            reported = Some(path.to_owned());
        }
        TransferUpdate::MissingResumeValidator | TransferUpdate::RetainedPartial(_) => {
            panic!("no journal was supplied");
        }
        TransferUpdate::QuotaWarning(_) => panic!("quota was not configured"),
        TransferUpdate::Recoverable
        | TransferUpdate::AuthenticatedSource(_)
        | TransferUpdate::Restarted
        | TransferUpdate::VerifiedNewLink
        | TransferUpdate::VerifyingPrefix { .. }
        | TransferUpdate::DurableOffset { .. }
        | TransferUpdate::Checkpoint { .. }
        | TransferUpdate::PhysicalParts
        | TransferUpdate::Assembling => {
            panic!("no journal was supplied")
        }
        TransferUpdate::Progress { received, total } => {
            let destination = reported.as_ref().expect("destination precedes progress");
            assert!(!destination.exists(), "progress precedes publication");
            totals.push((received, total));
        }
    });
    assert_eq!(result.unwrap(), 4);
    origin.join().unwrap();
    assert_eq!(reported, Some(path.clone()));
    assert_eq!(totals.first(), Some(&(0, Some(4))));
    assert!(
        totals
            .iter()
            .any(|&(received, total)| received > 0 && total == Some(4))
    );
    assert_eq!(fs::read(path).unwrap(), b"body");
}

#[test]
fn a_truncated_source_without_a_validator_preserves_bytes_but_cannot_resume() {
    let root = Scratch::new();
    let destination = root.0.join("result.bin");
    let journal = root.0.join("no-validator.resume");
    let (url, origin) = serve(b"partial body", 500);
    let choice = resolve_destination(&url, destination.to_str().unwrap()).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut retained = None;
    let (_, result) =
        radiance_desktop::download_recoverable(&url, choice, Some(&journal), &stop, |update| {
            if let TransferUpdate::RetainedPartial(path) = update {
                retained = Some(path.to_owned());
            }
        });
    assert!(result.is_err());
    origin.join().unwrap();
    assert_eq!(fs::read(retained.unwrap()).unwrap(), b"partial body");
    assert!(!destination.exists());
    assert!(!journal.exists());
}

#[test]
fn redirected_version_tag_is_not_evidence_for_the_original_link() {
    let root = Scratch::new();
    let destination = root.0.join("result.bin");
    let journal = root.0.join("redirect.resume");
    let (target, origin) =
        serve_with_headers(b"partial", 500, None, "ETag: \"final-only\"\r\n", "200 OK");
    let (url, redirect) =
        serve_with_headers(b"", 0, None, format!("Location: {target}\r\n"), "302 Found");
    let choice = resolve_destination(&url, destination.to_str().unwrap()).unwrap();
    let mut missing = false;
    let mut retained = None;
    let (_, result) = radiance_desktop::download_recoverable(
        &url,
        choice,
        Some(&journal),
        &AtomicBool::new(false),
        |update| match update {
            TransferUpdate::MissingResumeValidator => missing = true,
            TransferUpdate::RetainedPartial(path) => {
                assert!(missing);
                retained = Some(path.to_owned());
            }
            TransferUpdate::Recoverable => panic!("redirected tag enrolled the original link"),
            _ => {}
        },
    );
    redirect.join().unwrap();
    origin.join().unwrap();
    assert!(result.is_err());
    assert_eq!(fs::read(retained.unwrap()).unwrap(), b"partial");
    assert!(!journal.exists());
    assert!(!destination.exists());
}

#[test]
fn an_unusable_destination_directory_fails_without_touching_existing_data() {
    let root = Scratch::new();
    let parent = root.0.join("plain-file");
    fs::write(&parent, b"untouched").unwrap();
    let error = download("not a URL", &parent.join("result.bin")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    assert_eq!(fs::read(parent).unwrap(), b"untouched");
}

const MODIFIED: &str = "Last-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\n";
const DATE_SECONDS: u64 = 784_111_777;

#[test]
fn preserves_the_server_timestamp_only_when_requested() {
    for enabled in [false, true] {
        let root = Scratch::new();
        let destination = root.0.join("modified.dat");
        let (url, origin) = serve_with_headers(b"test", 4, None, MODIFIED, "200 OK");
        let options = TransferOptions {
            preserve_remote_modified: enabled,
            ..Default::default()
        };
        let choice = resolve_destination(&url, destination.to_str().unwrap()).unwrap();
        let (_, result) = download_with_options(
            &url,
            choice,
            None,
            &AtomicBool::new(false),
            &options,
            |_| {},
        );
        assert_eq!(result.unwrap(), 4);
        origin.join().unwrap();
        let expected = std::time::UNIX_EPOCH + Duration::from_secs(DATE_SECONDS);
        assert_eq!(
            fs::metadata(&destination).unwrap().modified().unwrap() == expected,
            enabled
        );
    }
}

#[test]
fn cross_device_resume_keeps_the_original_partial_and_date_when_settings_change() {
    // No mount or elevated system permissions are needed: tmpfs is normally
    // already present. Skip only when this Linux runner has no second device.
    let root = Scratch::new();
    let tmpfs = Path::new("/dev/shm");
    let Ok(device) = fs::metadata(tmpfs) else {
        return;
    };
    if device.dev() == fs::metadata(&root.0).unwrap().dev() {
        return;
    }
    let partials = Scratch::under(tmpfs);
    let target = root.0.join("across-devices.bin");
    let profile = Profile::open(&root.0.join("profile")).unwrap();
    let journal = profile.journal(1);

    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", origin.local_addr().unwrap());
    origin.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        for ranged in [false, true] {
            let cutoff = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match origin.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < cutoff =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept fixture: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut single = [0];
                stream.read_exact(&mut single).unwrap();
                request.push(single[0]);
                assert!(request.len() < 8192);
            }
            if ranged {
                assert!(
                    String::from_utf8(request)
                        .unwrap()
                        .to_ascii_lowercase()
                        .contains("\r\nrange: bytes=4-\r\n")
                );
                stream.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 4\r\nContent-Range: bytes 4-7/8\r\nETag: \"stable\"\r\nConnection: close\r\n\r\nefgh").unwrap();
            } else {
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 8\r\nETag: \"stable\"\r\n{MODIFIED}Connection: close\r\n\r\nabcd").unwrap();
            }
        }
    });
    let stop = AtomicBool::new(false);
    let options = TransferOptions {
        partial_directory: Some(partials.0.clone()),
        ..Default::default()
    };
    let destination = resolve_destination(&url, target.to_str().unwrap()).unwrap();
    let (_, result) =
        download_with_options(&url, destination, Some(&journal), &stop, &options, |_| {});
    assert!(result.is_err());
    assert!(!target.exists());
    let files: Vec<_> = fs::read_dir(&partials.0)
        .unwrap()
        .map(|item| item.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(fs::read(&files[0]).unwrap(), b"abcd");
    // Start a fresh attempt, with the directory setting reset and dates now enabled.
    let next = TransferOptions {
        preserve_remote_modified: true,
        ..Default::default()
    };
    assert_eq!(
        continue_with_options(&journal, &stop, &next, |_| {}).unwrap(),
        8
    );
    server.join().unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"abcdefgh");
    assert_eq!(
        fs::metadata(&target).unwrap().modified().unwrap(),
        std::time::UNIX_EPOCH + Duration::from_secs(DATE_SECONDS)
    );
    assert!(fs::read_dir(&partials.0).unwrap().next().is_none());
    assert!(profile.recover().unwrap()[0].completed);
}

#[test]
fn retained_external_partial_records_do_not_allow_deleting_a_replaced_file() {
    let root = Scratch::new();
    let partials = root.0.join("alternate");
    fs::create_dir(&partials).unwrap();
    let profile = Profile::open(&root.0.join("profile")).unwrap();
    let options = TransferOptions {
        partial_directory: Some(partials),
        ..Default::default()
    };
    for replace in [false, true] {
        let journal = profile.journal(u64::from(replace));
        let target = root.0.join("result.bin");
        let (url, origin) = serve(b"partial body", 500);
        let choice = resolve_destination(&url, target.to_str().unwrap()).unwrap();
        let mut retained = None;
        let (_, result) = download_with_options(
            &url,
            choice,
            Some(&journal),
            &AtomicBool::new(false),
            &options,
            |update| {
                if let TransferUpdate::RetainedPartial(path) = update {
                    retained = Some(path.to_owned());
                }
            },
        );
        assert!(result.is_err());
        origin.join().unwrap();
        let retained = retained.unwrap();
        assert_eq!(fs::read(&retained).unwrap(), b"partial body");
        if replace {
            fs::rename(&retained, retained.with_extension("old")).unwrap();
            fs::write(&retained, b"unrelated file").unwrap();
        }
        assert!(radiance_storage::discard_recorded_partial(&journal, &target, &retained).unwrap());
        if replace {
            assert_eq!(fs::read(&retained).unwrap(), b"unrelated file");
        } else {
            assert!(!retained.exists());
        }
        assert!(!journal.with_extension("retained").exists());
    }
}

#[test]
fn recurring_folder_transfer_uses_get_filename_and_skips_occupied_paths() {
    use std::os::unix::fs::symlink;

    let root = Scratch::new();
    fs::write(root.0.join("report.zip"), b"first").unwrap();
    let dangling = root.0.join("report (2).zip");
    symlink("unrelated-missing-file", &dangling).unwrap();
    let (url, origin) =
        serve_with_disposition(b"third", 5, Some("attachment; filename=report.zip"));
    let destination = resolve_destination(&url, root.0.to_str().unwrap())
        .unwrap()
        .with_filename_hint("head-hint.zip")
        .with_unique_name();
    let (path, result) = download_to(&url, destination);
    origin.join().unwrap();
    assert_eq!(result.unwrap(), 5);
    assert_eq!(path, root.0.join("report (3).zip"));
    assert_eq!(fs::read(path).unwrap(), b"third");
    assert_eq!(fs::read(root.0.join("report.zip")).unwrap(), b"first");
    assert_eq!(
        fs::read_link(dangling).unwrap(),
        PathBuf::from("unrelated-missing-file")
    );
}

#[test]
fn recurring_folder_suffix_respects_utf8_filename_length() {
    let root = Scratch::new();
    let long_name = format!("{}x.zip", "é".repeat(125));
    assert_eq!(long_name.len(), 255);
    fs::write(root.0.join(&long_name), b"first").unwrap();
    let (url, origin) = serve(b"next", 4);
    let destination = resolve_destination(&url, root.0.to_str().unwrap())
        .unwrap()
        .with_filename_hint(&long_name)
        .with_unique_name();
    let (path, result) = download_to(&url, destination);
    origin.join().unwrap();
    assert_eq!(result.unwrap(), 4);
    assert_eq!(path, root.0.join(format!("{} (2).zip", "é".repeat(123))));
    assert_eq!(fs::read(path).unwrap(), b"next");
}

#[test]
fn overlapping_recurring_transfers_publish_both_files() {
    use std::{sync::mpsc, time::Duration};
    let root = Scratch::new();
    let (ready, seen) = mpsc::channel();
    let mut workers = Vec::new();
    let mut release = Vec::new();
    for body in [&b"one"[..], &b"two"[..]] {
        let (url, origin) =
            serve_with_disposition(body, 3, Some("attachment; filename=report.zip"));
        let destination = resolve_destination(&url, root.0.to_str().unwrap())
            .unwrap()
            .with_unique_name();
        let (send, go) = mpsc::channel();
        release.push(send);
        let ready = ready.clone();
        workers.push(std::thread::spawn(move || {
            let (path, result) =
                radiance_desktop::download_to_observed(&url, destination, |notice| {
                    if matches!(notice, TransferUpdate::Destination(_)) {
                        ready.send(()).unwrap();
                        go.recv_timeout(Duration::from_secs(5)).unwrap();
                    }
                });
            origin.join().unwrap();
            assert_eq!(result.unwrap(), 3);
            assert_eq!(fs::read(&path).unwrap(), body);
            path
        }));
    }
    for _ in 0..2 {
        seen.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    for send in release {
        send.send(()).unwrap();
    }
    let mut paths: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    paths.sort();
    assert_eq!(
        paths,
        [root.0.join("report (2).zip"), root.0.join("report.zip")]
    );
}

#[test]
fn credential_retry_waits_for_get_before_creating_the_partial() {
    use radiance_http::{BasicChallenge, SiteCredentials};
    use std::io::{BufRead, BufReader};

    let root = Scratch::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/report", listener.local_addr().unwrap());
    let target = root.0.join("report.txt");
    // A public local origin proves access but exercises no credential send.
    let candidate = SiteCredentials::new(
        BasicChallenge::from_https_request("https://example.test/report", "fixture").unwrap(),
        "fixture".into(),
        "local".into(),
    )
    .unwrap()
    .for_attempt();
    let options = TransferOptions {
        credentials: Some(candidate.clone()),
        ..TransferOptions::default()
    };
    let path = root.0.clone();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("test listener: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut stream = BufReader::new(stream);
        let mut first = String::new();
        stream.read_line(&mut first).unwrap();
        assert!(first.starts_with("GET /report HTTP/"));
        loop {
            let mut header = String::new();
            assert_ne!(stream.read_line(&mut header).unwrap(), 0);
            if header == "\r\n" {
                break;
            }
            assert!(!header.to_ascii_lowercase().starts_with("authorization:"));
        }
        assert!(fs::read_dir(path).unwrap().next().is_none());
        stream
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc")
            .unwrap();
    });
    let destination = resolve_destination(&url, target.to_str().unwrap()).unwrap();
    let (_, result) = download_with_options(
        &url,
        destination,
        None,
        &AtomicBool::new(false),
        &options,
        |_| {},
    );
    server.join().unwrap();
    assert_eq!(result.unwrap(), 3);
    assert_eq!(fs::read(target).unwrap(), b"abc");
    assert!(candidate.has_download_access());
    assert!(!candidate.was_accepted());
}
