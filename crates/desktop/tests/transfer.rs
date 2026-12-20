#![forbid(unsafe_code)]

use radiance_desktop::{
    TransferUpdate, download, download_to, download_to_observed, resolve_destination,
};
use std::{
    fs,
    io::{self, Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("radiance-transfer-{}-{serial}", std::process::id()));
            match fs::create_dir(&path) {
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
            "HTTP/1.1 200 OK\r\nContent-Length: {declared_length}\r\nConnection: close\r\n"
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

    let choice = resolve_destination(&url, &folder.to_string_lossy()).unwrap();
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
fn a_real_transfer_emits_destination_and_known_size_before_it_finishes() {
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
        TransferUpdate::RetainedPartial(_) => panic!("no journal was supplied"),
        TransferUpdate::QuotaWarning(_) => panic!("quota was not configured"),
        TransferUpdate::Recoverable
        | TransferUpdate::Restarted
        | TransferUpdate::VerifiedNewLink
        | TransferUpdate::VerifyingPrefix { .. }
        | TransferUpdate::DurableOffset { .. }
        | TransferUpdate::Checkpoint { .. } => {
            panic!("no journal was supplied")
        }
        TransferUpdate::Progress { received, total } => {
            assert!(reported.is_some());
            totals.push((received, total));
        }
    });
    assert_eq!(result.unwrap(), 4);
    origin.join().unwrap();
    assert_eq!(reported, Some(path.clone()));
    assert_eq!(totals.first(), Some(&(0, Some(4))));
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
fn an_unusable_destination_directory_fails_without_touching_existing_data() {
    let root = Scratch::new();
    let parent = root.0.join("plain-file");
    fs::write(&parent, b"untouched").unwrap();
    let error = download("not a URL", &parent.join("result.bin")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    assert_eq!(fs::read(parent).unwrap(), b"untouched");
}
