#![forbid(unsafe_code)]

use radiance_desktop::{
    ConnectionLimit, ConnectionPhase, TransferOptions, TransferUpdate, download_recoverable,
    download_with_limit, download_with_options, resolve_destination, resume::Profile,
};
use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const BLOCK: usize = 2 * 1024 * 1024;
const SIZE: usize = 12 * BLOCK + 11;
const TIMEOUT: Duration = Duration::from_secs(8);

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    listener: TcpListener,
    url: String,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "radiance-parallel-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/sample.zip", listener.local_addr().unwrap());
        Self {
            root,
            listener,
            url,
        }
    }

    fn run(&self, observer: impl FnMut(TransferUpdate<'_>)) -> (PathBuf, io::Result<u64>) {
        let profile = Profile::open(&self.root.join("state")).unwrap();
        let path = self.root.join("sample.zip");
        let choice = resolve_destination(&self.url, path.to_str().unwrap()).unwrap();
        download_recoverable(
            &self.url,
            choice,
            Some(&profile.journal(81)),
            &AtomicBool::new(false),
            observer,
        )
    }

    fn run_with_limit(
        &self,
        limit: u8,
        observer: impl FnMut(TransferUpdate<'_>),
    ) -> (PathBuf, io::Result<u64>) {
        let profile = Profile::open(&self.root.join("state")).unwrap();
        let path = self.root.join("sample.zip");
        let choice = resolve_destination(&self.url, path.to_str().unwrap()).unwrap();
        download_with_limit(
            &self.url,
            choice,
            Some(&profile.journal(81)),
            &AtomicBool::new(false),
            ConnectionLimit::new(limit).unwrap(),
            observer,
        )
    }

    fn assert_no_more_requests(&self) {
        assert_eq!(
            self.listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock,
        );
    }

    fn checkpoint(&self) -> u64 {
        Profile::open(&self.root.join("state"))
            .unwrap()
            .recover()
            .unwrap()[0]
            .received
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(TIMEOUT)).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(3));
            }
            Err(error) => panic!("could not receive all concurrent requests: {error}"),
        }
    }
}

fn headers(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
        assert!(request.len() < 8192);
    }
    String::from_utf8(request).unwrap().to_ascii_lowercase()
}

fn discovery(listener: &TcpListener) -> TcpStream {
    discovery_with_agent(listener, None)
}

fn discovery_with_agent(listener: &TcpListener, expected: Option<&str>) -> TcpStream {
    let mut stream = accept(listener);
    let request = headers(&mut stream);
    assert_agent(&request, expected);
    assert!(!request.contains("\r\nrange:"));
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nETag: \"stable\"\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    stream
}

fn request(listener: &TcpListener) -> (usize, usize, TcpStream) {
    request_with_agent(listener, None)
}

fn assert_agent(request: &str, expected: Option<&str>) {
    if let Some(expected) = expected {
        assert!(
            request
                .lines()
                .any(|line| { line.strip_prefix("user-agent: ") == Some(expected) }),
            "missing expected User-Agent"
        );
    }
}

fn request_with_agent(listener: &TcpListener, expected: Option<&str>) -> (usize, usize, TcpStream) {
    let mut stream = accept(listener);
    let request = headers(&mut stream);
    assert_agent(&request, expected);
    assert!(request.contains("\r\nif-range: \"stable\"\r\n"));
    let range = request
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .unwrap();
    let (start, end) = range.split_once('-').unwrap();
    (
        start.parse().unwrap(),
        end.parse::<usize>().unwrap() + 1,
        stream,
    )
}

fn value(index: usize) -> u8 {
    (index as u8).wrapping_add((index / BLOCK) as u8)
}

fn bytes(mut stream: TcpStream, start: usize, end: usize) {
    assert!(start < end && end <= SIZE);
    write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{SIZE}\r\nETag: \"stable\"\r\nConnection: close\r\n\r\n", end - start, end - 1).unwrap();
    write_body(&mut stream, start, end);
}

fn write_body(stream: &mut TcpStream, start: usize, end: usize) {
    let mut buffer = [0; 32 * 1024];
    for offset in (start..end).step_by(buffer.len()) {
        let count = (end - offset).min(buffer.len());
        for (index, byte) in buffer[..count].iter_mut().enumerate() {
            *byte = value(offset + index);
        }
        stream.write_all(&buffer[..count]).unwrap();
    }
}

fn assert_payload(path: &Path) {
    let data = fs::read(path).unwrap();
    assert_eq!(data.len(), SIZE);
    assert!(
        data.iter()
            .copied()
            .enumerate()
            .all(|(index, byte)| byte == value(index))
    );
}

fn respond_to_batch(listener: &TcpListener, next: usize, count: usize) -> usize {
    respond_to_batch_with_agent(listener, next, count, None)
}

fn respond_to_batch_with_agent(
    listener: &TcpListener,
    mut next: usize,
    count: usize,
    expected: Option<&str>,
) -> usize {
    // Receiving all requests before answering any proves actual concurrency.
    let mut pending: Vec<_> = (0..count)
        .map(|_| request_with_agent(listener, expected))
        .collect();
    pending.sort_by_key(|(start, _, _)| *start);
    for (start, end, _) in &pending {
        assert_eq!((*start, *end), (next, SIZE.min(next + BLOCK)));
        next = *end;
    }
    for (start, end, stream) in pending.into_iter().rev() {
        bytes(stream, start, end);
    }
    next
}

fn respond_to_batches(listener: &TcpListener, mut next: usize) {
    // The first group reserves one socket for the original response.
    next = respond_to_batch(listener, next, (SIZE - next).div_ceil(BLOCK).min(3));
    while next < SIZE {
        next = respond_to_batch(listener, next, (SIZE - next).div_ceil(BLOCK).min(4));
    }
}

#[test]
fn choosing_one_uses_only_the_original_stream() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        // A range-capable-sized download with a strong ETag is normally
        // eligible, but the explicit single-connection setting avoids probing.
        let mut original = discovery(&listener);
        write_body(&mut original, 0, SIZE);
    });
    let mut capacity = Vec::new();
    let (path, result) = fixture.run_with_limit(1, |notice| match notice {
        TransferUpdate::Connections(count) => capacity.push(count),
        TransferUpdate::ConnectionProgress(_) | TransferUpdate::NetworkProgress(_) => {
            panic!("a parallel range was started despite a ceiling of one")
        }
        _ => {}
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert!(capacity.iter().all(|&count| count == 1));
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn choosing_two_overlaps_two_requests_and_never_opens_a_third_lane() {
    const AGENT: &str = "radiance parallel fixture/2.0";
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let original = discovery_with_agent(&listener, Some(AGENT));
        let (start, end, probe) = request_with_agent(&listener, Some(AGENT));
        assert_eq!((start, end), (0, BLOCK));
        bytes(probe, start, end);
        drop(original);
        let mut next = respond_to_batch_with_agent(&listener, BLOCK, 1, Some(AGENT));
        while next < SIZE {
            next = respond_to_batch_with_agent(
                &listener,
                next,
                (SIZE - next).div_ceil(BLOCK).min(2),
                Some(AGENT),
            );
        }
    });
    let mut capacity = Vec::new();
    let profile = Profile::open(&fixture.root.join("state")).unwrap();
    let target = fixture.root.join("sample.zip");
    let choice = resolve_destination(&fixture.url, target.to_str().unwrap()).unwrap();
    let (path, result) = download_with_options(
        &fixture.url,
        choice,
        Some(&profile.journal(81)),
        &AtomicBool::new(false),
        &TransferOptions {
            limit: ConnectionLimit::new(2).unwrap(),
            user_agent: radiance_http::UserAgent::parse(AGENT).unwrap(),
            ..TransferOptions::default()
        },
        |notice| match notice {
            TransferUpdate::Connections(count) => capacity.push(count),
            TransferUpdate::ConnectionProgress(progress) => {
                assert!((1..=2).contains(&progress.index))
            }
            _ => {}
        },
    );
    assert_eq!(result.unwrap(), SIZE as u64);
    assert!(capacity.contains(&2));
    assert!(capacity.iter().all(|&count| count <= 2));
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn choosing_eight_increases_actual_overlap_after_the_initial_window() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        assert_eq!((start, end), (0, BLOCK));
        bytes(probe, start, end);
        drop(original);
        // Respond in reverse: the first span releases the contiguous window
        // only after the other three responses have all been sent.
        let next = respond_to_batch(&listener, BLOCK, 4);
        assert_eq!(next, 5 * BLOCK);
        assert_eq!(respond_to_batch(&listener, next, 8), SIZE);
    });
    let mut capacity = Vec::new();
    let mut highest_lane = 0;
    let (path, result) = fixture.run_with_limit(8, |notice| match notice {
        TransferUpdate::Connections(count) => capacity.push(count),
        TransferUpdate::ConnectionProgress(progress) => {
            highest_lane = highest_lane.max(progress.index);
        }
        _ => {}
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert_eq!(
        capacity
            .into_iter()
            .filter(|&count| count > 1)
            .collect::<Vec<_>>(),
        [4, 8],
    );
    assert_eq!(highest_lane, 8);
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn parallel_requests_may_finish_out_of_order_without_reordering_the_file() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        assert_eq!((start, end), (0, BLOCK));
        bytes(probe, start, end);
        drop(original);
        respond_to_batches(&listener, BLOCK);
    });
    let mut counts = Vec::new();
    let mut checkpoints = Vec::new();
    let mut aggregate = Vec::new();
    let mut lanes = [None; 4];
    let mut seen = [false; 4];
    let mut partial = false;
    let mut reused = false;
    let mut downloaded = 0;
    let (path, result) = fixture.run(|notice| match notice {
        TransferUpdate::Connections(active) => counts.push(active),
        TransferUpdate::Checkpoint { received } => checkpoints.push(received),
        TransferUpdate::NetworkProgress(received) => aggregate.push(received),
        TransferUpdate::ConnectionProgress(progress) => {
            let lane = usize::from(progress.index - 1);
            seen[lane] = true;
            assert!(progress.start < progress.end && progress.end <= SIZE as u64);
            assert!(progress.received <= progress.end - progress.start);
            if let Some(old) = lanes[lane] {
                let old: radiance_desktop::ConnectionProgress = old;
                if old.start == progress.start {
                    assert!(progress.received >= old.received);
                    downloaded += progress.received - old.received;
                } else {
                    reused = true;
                    assert!(progress.start >= old.end);
                    assert_eq!(progress.phase, ConnectionPhase::Receiving);
                    assert_eq!(progress.received, 0);
                }
            } else {
                downloaded += progress.received;
            }
            match progress.phase {
                ConnectionPhase::Receiving => {
                    partial |=
                        progress.received > 0 && progress.received < progress.end - progress.start;
                }
                ConnectionPhase::Saved => {
                    let durable = *checkpoints.last().unwrap();
                    if progress.end > durable {
                        assert_eq!(progress.end, SIZE as u64);
                        assert!(fixture.root.join("sample.zip").exists());
                    }
                }
                _ => {}
            }
            lanes[lane] = Some(progress);
        }
        _ => {}
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert!(counts.contains(&4));
    assert!(seen.into_iter().all(|observed| observed));
    assert!(partial);
    assert!(reused);
    assert!(aggregate.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(aggregate.last(), Some(&(SIZE as u64)));
    assert_eq!(downloaded, SIZE as u64);
    assert!(counts.iter().all(|&value| value <= 4));
    assert!(checkpoints.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(checkpoints.first(), Some(&(BLOCK as u64)));
    assert_payload(&path);
    server.join().unwrap();
}

#[test]
fn a_server_ignoring_the_range_falls_back_to_the_original_stream() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut original = discovery(&listener);
        let (start, end, mut rejected) = request(&listener);
        assert_eq!((start, end), (0, BLOCK));
        rejected.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nETag: \"stable\"\r\nConnection: close\r\n\r\n").unwrap();
        drop(rejected);
        write_body(&mut original, 0, SIZE);
    });
    let (path, result) = fixture.run(|notice| {
        assert!(!matches!(notice, TransferUpdate::Connections(active) if active > 1));
        assert!(!matches!(
            notice,
            TransferUpdate::ConnectionProgress(_) | TransferUpdate::NetworkProgress(_)
        ));
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert_payload(&path);
    server.join().unwrap();
}

#[test]
fn a_cut_probe_body_keeps_the_original_stream_and_discards_probe_bytes() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut original = discovery(&listener);
        let (start, end, mut probe) = request(&listener);
        assert_eq!((start, end), (0, BLOCK));
        write!(probe, "HTTP/1.1 206 Partial Content\r\nContent-Length: {BLOCK}\r\nContent-Range: bytes 0-{}/{SIZE}\r\nETag: \"stable\"\r\nConnection: close\r\n\r\nshort", end - 1).unwrap();
        drop(probe);
        write_body(&mut original, 0, SIZE);
    });
    let (path, result) = fixture.run(|notice| {
        assert!(!matches!(notice, TransferUpdate::Connections(active) if active > 1));
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn rate_limited_capability_probe_finishes_the_admitted_stream_without_more_requests() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        // The initial GET is authorized. This origin declines a second
        // connection while that response remains open.
        let mut original = discovery(&listener);
        let (start, end, mut probe) = request(&listener);
        assert_eq!((start, end), (0, BLOCK));
        probe.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 60\r\nConnection: close\r\n\r\n").unwrap();
        drop(probe);
        write_body(&mut original, 0, SIZE);
    });
    let (path, result) = fixture.run_with_limit(8, |notice| {
        assert!(!matches!(notice, TransferUpdate::Connections(active) if active > 1));
        assert!(!matches!(notice, TransferUpdate::ConnectionProgress(_)));
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn interrupted_original_after_throttled_probe_preserves_the_throttle() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut original = discovery(&listener);
        let (_, _, mut probe) = request(&listener);
        probe.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 60\r\nConnection: close\r\n\r\n").unwrap();
        drop(probe);
        // The accepted stream itself is then interrupted. Do not transform
        // the known server throttle into a transient retryable network error.
        write_body(&mut original, 0, 1024);
    });
    let (path, result) = fixture.run_with_limit(8, |_| {});
    let error = result.unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<radiance_http::Error>(),
        Some(&radiance_http::Error::RetryLater(429))
    );
    assert!(!path.exists());
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn opening_cohort_keeps_original_open_and_falls_back_on_throttle() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        bytes(probe, start, end);
        // With a limit of four, at most three additional sockets open while
        // retaining the original as a fallback.
        let mut batch: Vec<_> = (0..3).map(|_| request(&listener)).collect();
        original.set_nonblocking(true).unwrap();
        assert_eq!(
            original.peek(&mut [0u8; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        original.set_nonblocking(false).unwrap();
        batch.sort_by_key(|(start, _, _)| *start);
        let (start, _, mut refused) = batch.remove(1);
        assert_eq!(start, 2 * BLOCK);
        refused.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 60\r\nConnection: close\r\n\r\n").unwrap();
        drop(refused);
        for (start, end, stream) in batch.into_iter().rev() {
            bytes(stream, start, end);
        }
        write_body(&mut original, 0, SIZE);
    });
    let mut capacity = Vec::new();
    let (path, result) = fixture.run_with_limit(4, |notice| {
        if let TransferUpdate::Connections(n) = notice {
            capacity.push(n);
        }
    });
    assert_eq!(result.unwrap(), SIZE as u64);
    assert!(capacity.contains(&4) && capacity.last() == Some(&1));
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn opening_cohort_never_splices_a_mismatching_original_response() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        bytes(probe, start, end);
        let mut batch: Vec<_> = (0..3).map(|_| request(&listener)).collect();
        batch.sort_by_key(|(start, _, _)| *start);
        let (_, _, mut refused) = batch.remove(1);
        refused
            .write_all(
                b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        drop(refused);
        for (start, end, stream) in batch.into_iter().rev() {
            bytes(stream, start, end);
        }
        // The server incorrectly gave both representations the same validator.
        // Never combine the already validated ranges with a different stream.
        original.write_all(&[0xff; 32 * 1024]).unwrap();
    });
    let (path, result) = fixture.run_with_limit(4, |_| {});
    assert_eq!(
        result
            .unwrap_err()
            .get_ref()
            .unwrap()
            .downcast_ref::<radiance_http::Error>(),
        Some(&radiance_http::Error::RepresentationChanged)
    );
    assert!(!path.exists());
    assert_eq!(fixture.checkpoint(), (2 * BLOCK) as u64);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn successful_opening_cohort_retires_original_before_opening_more() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let mut original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        bytes(probe, start, end);
        let mut batch: Vec<_> = (0..3).map(|_| request(&listener)).collect();
        original.set_nonblocking(true).unwrap();
        assert_eq!(
            original.peek(&mut [0u8; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        original.set_nonblocking(false).unwrap();
        batch.sort_by_key(|(start, _, _)| *start);
        for (start, end, stream) in batch.into_iter().rev() {
            bytes(stream, start, end);
        }
        assert_eq!(original.read(&mut [0u8; 1]).unwrap(), 0);
        let mut next = 4 * BLOCK;
        while next < SIZE {
            next = respond_to_batch(&listener, next, (SIZE - next).div_ceil(BLOCK).min(4));
        }
    });
    let (path, result) = fixture.run_with_limit(4, |_| {});
    assert_eq!(result.unwrap(), SIZE as u64);
    assert_payload(&path);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn throttling_preserves_only_the_contiguous_checkpoint() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        bytes(probe, start, end);
        drop(original);
        let mut pending: Vec<_> = (0..4).map(|_| request(&listener)).collect();
        pending.sort_by_key(|(start, _, _)| *start);
        let (start, _, mut throttled) = pending.remove(2);
        assert_eq!(start, 3 * BLOCK);
        throttled.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 60\r\nConnection: close\r\n\r\n").unwrap();
        drop(throttled);
        for (start, end, stream) in pending.into_iter().rev() {
            bytes(stream, start, end);
        }
    });
    let mut failed = None;
    let (path, result) = fixture.run_with_limit(8, |notice| {
        assert!(!matches!(notice, TransferUpdate::Connections(count) if count > 4));
        if let TransferUpdate::ConnectionProgress(progress) = notice
            && progress.phase == ConnectionPhase::Failed
        {
            assert!(failed.replace(progress).is_none());
        }
    });
    let progress = failed.unwrap();
    assert_eq!(progress.start, (3 * BLOCK) as u64);
    assert_eq!(progress.received, 0);
    let error = result.unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<radiance_http::Error>(),
        Some(&radiance_http::Error::RetryLater(429))
    );
    assert!(!path.exists());
    assert_eq!(fixture.checkpoint(), (3 * BLOCK) as u64);
    server.join().unwrap();
    fixture.assert_no_more_requests();
}

#[test]
fn pausing_parallel_ranges_resumes_only_from_the_durable_prefix() {
    check_parallel_resume(false);
}

#[test]
fn parallel_ranges_and_resumption_use_the_configured_proxy() {
    check_parallel_resume(true);
}

fn check_parallel_resume(proxied: bool) {
    use radiance_desktop::resume::continue_with_options;

    const PAUSE_AT: usize = 3 * BLOCK;
    let fixture = Fixture::new();
    let mut options = TransferOptions::default();
    let direct = proxied.then(|| {
        options.proxy = radiance_http::ProxyPolicy::manual(&format!(
            "http://{}",
            fixture.listener.local_addr().unwrap()
        ))
        .unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        origin.set_nonblocking(true).unwrap();
        origin
    });
    let url = direct.as_ref().map_or_else(
        || fixture.url.clone(),
        |origin| format!("http://{}/sample.zip", origin.local_addr().unwrap()),
    );
    let expected = proxied.then(|| format!("get {url} http/"));
    let listener = fixture.listener.try_clone().unwrap();
    let server = thread::spawn(move || {
        let original = discovery(&listener);
        let (start, end, probe) = request(&listener);
        assert_eq!((start, end), (0, BLOCK));
        bytes(probe, start, end);
        drop(original);
        let mut batch: Vec<_> = (0..3).map(|_| request(&listener)).collect();
        batch.sort_by_key(|(start, _, _)| *start);
        for (start, end, stream) in batch.into_iter().rev() {
            bytes(stream, start, end);
        }

        let mut initial_resume = accept(&listener);
        let request_headers = headers(&mut initial_resume);
        if let Some(expected) = expected {
            assert!(request_headers.starts_with(&expected));
        }
        assert!(request_headers.contains(&format!("\r\nrange: bytes={PAUSE_AT}-\r\n")));
        assert!(request_headers.contains("\r\nif-range: \"stable\"\r\n"));
        write!(initial_resume, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {PAUSE_AT}-{}/{SIZE}\r\nETag: \"stable\"\r\nConnection: close\r\n\r\n", SIZE - PAUSE_AT, SIZE - 1).unwrap();
        let (start, end, probe) = request(&listener);
        assert_eq!((start, end), (PAUSE_AT, PAUSE_AT + BLOCK));
        bytes(probe, start, end);
        drop(initial_resume);
        respond_to_batches(&listener, PAUSE_AT + BLOCK);
    });
    let profile = Profile::open(&fixture.root.join("state")).unwrap();
    let journal = profile.journal(81);
    let path = fixture.root.join("sample.zip");
    let choice = resolve_destination(&url, path.to_str().unwrap()).unwrap();
    let stop = AtomicBool::new(false);
    let (_, first) = download_with_options(
        &url,
        choice,
        Some(&journal),
        &stop,
        &options,
        |notice| {
            if matches!(notice, TransferUpdate::Checkpoint { received } if received == PAUSE_AT as u64)
            {
                stop.store(true, Ordering::Relaxed);
            }
        },
    );
    assert_eq!(first.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
    assert_eq!(fixture.checkpoint(), PAUSE_AT as u64);
    assert!(!path.exists());
    let mut resumed = None;
    let mut active = Vec::new();
    continue_with_options(
        &journal,
        &AtomicBool::new(false),
        &options,
        |notice| match notice {
            TransferUpdate::DurableOffset { received, .. } => resumed = Some(received),
            TransferUpdate::Connections(count) => active.push(count),
            _ => {}
        },
    )
    .unwrap();
    assert_eq!(resumed, Some(PAUSE_AT as u64));
    assert!(active.contains(&4));
    assert_payload(&path);
    server.join().unwrap();
    if let Some(direct) = direct {
        assert_eq!(
            direct.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
}
