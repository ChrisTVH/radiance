#![forbid(unsafe_code)]

#[path = "../src/test_support/keyring.rs"]
mod keyring;

use radiance_desktop::{
    ConnectionLimit, StorageMode, TransferOptions, TransferUpdate, download_with_options,
    resolve_destination,
    resume::{Profile, continue_link_with_options, continue_with_options},
};
use radiance_storage::{PartialFile, RecoverablePartial, Recovery};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

const BLOCK: usize = 2 * 1024 * 1024;
const SIZE: usize = 3 * BLOCK + 73;
const PROTECTED_TAG: &str = "protected-renewal";
const PROTECTED_COOKIE: &str = "fixture=parts-browser-context";
static NEXT: AtomicU64 = AtomicU64::new(0);

fn bytes() -> Vec<u8> {
    (0..SIZE)
        .map(|i| ((i / 391 + i * 13) % 251) as u8)
        .collect()
}

type RecordedRanges = Vec<Option<(usize, usize)>>;

struct Fixture {
    root: PathBuf,
    profile: Profile,
    url: String,
    requests: Arc<Mutex<RecordedRanges>>,
    done: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn new(data: Vec<u8>, ranges: bool) -> Self {
        Self::with_tag(data, ranges, "fixture")
    }

    fn with_tag(data: Vec<u8>, ranges: bool, tag: &'static str) -> Self {
        Self::with_rejected_span(data, ranges, tag, None)
    }

    fn with_rejected_span(
        data: Vec<u8>,
        ranges: bool,
        tag: &'static str,
        reject: Option<usize>,
    ) -> Self {
        Self::with_faults(data, ranges, tag, reject, None)
    }

    fn with_faults(
        data: Vec<u8>,
        ranges: bool,
        tag: &'static str,
        reject: Option<usize>,
        reset: Option<usize>,
    ) -> Self {
        let root = std::env::temp_dir().join(format!(
            "radiance-parts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let profile = Profile::open(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let done = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let data = Arc::new(data);
        let server = Some(thread::spawn({
            let (done, requests) = (done.clone(), requests.clone());
            move || {
                thread::scope(|scope| {
                    while !done.load(Ordering::Relaxed) {
                        if let Ok((stream, _)) = listener.accept() {
                            let data = data.clone();
                            let requests = requests.clone();
                            scope.spawn(move || {
                                serve(stream, &data, &requests, ranges, tag, reject, reset)
                            });
                        } else {
                            thread::sleep(Duration::from_millis(3));
                        }
                    }
                })
            }
        }));
        Self {
            root,
            profile,
            url,
            requests,
            done,
            server,
        }
    }

    fn journal(&self) -> PathBuf {
        self.profile.journal(1)
    }
    fn destination(&self) -> PathBuf {
        self.root.join("file.bin")
    }

    fn seed_hole(&self, data: &[u8]) {
        let mut part = PartialFile::create(&self.destination())
            .unwrap()
            .enroll_with_mode(
                &self.journal(),
                &self.url,
                "\"fixture\"",
                SIZE as u64,
                StorageMode::Parts,
            )
            .unwrap();
        let region = part.missing_ranges()[1].clone();
        assert_eq!(region.start, BLOCK as u64);
        part.write_verified_span(
            region.start,
            &data[region.start as usize..region.end as usize],
        )
        .unwrap();
        assert_eq!(part.offset(), 0);
        assert_eq!(part.durable_bytes(), BLOCK as u64);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        self.server.take().unwrap().join().unwrap();
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn serve(
    mut stream: TcpStream,
    data: &[u8],
    requests: &Mutex<RecordedRanges>,
    ranges: bool,
    tag: &str,
    reject: Option<usize>,
    reset: Option<usize>,
) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if stream.read_exact(&mut byte).is_err() {
            return;
        }
        request.push(byte[0]);
        assert!(request.len() < 16384);
    }
    let request = String::from_utf8(request).unwrap().to_lowercase();
    // The isolated protected fixture is served only to its renewed browser URL.
    if tag == PROTECTED_TAG {
        assert!(request.starts_with("get /file?token=protected-renewed "));
        assert!(request.contains(&format!("\r\ncookie: {PROTECTED_COOKIE}\r\n")));
        assert!(request.contains("\r\nrange: bytes="));
    }
    let range = request
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .map(|value| {
            let (left, right) = value.split_once('-').unwrap();
            (
                left.parse::<usize>().unwrap(),
                right.parse::<usize>().unwrap_or(data.len() - 1),
            )
        });
    requests.lock().unwrap().push(range);
    if let Some((start, _)) = range
        && reset == Some(start)
    {
        // Deliberately cut the first lane before a valid response.
        return;
    }
    if let Some((start, _)) = range
        && reject == Some(start)
    {
        if reset.is_some() {
            thread::sleep(Duration::from_millis(60));
        }
        let _ = stream.write_all(
            b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let (start, end) = range.filter(|_| ranges).unwrap_or((0, data.len() - 1));
    let len = end - start + 1;
    let response = if ranges && range.is_some() {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {len}\r\nContent-Range: bytes {start}-{end}/{}\r\n",
            data.len()
        )
    } else {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n")
    };
    let _ = write!(
        stream,
        "{response}ETag: \"{tag}\"\r\nConnection: close\r\n\r\n"
    )
    .and_then(|_| stream.write_all(&data[start..=end]));
}

#[test]
fn parts_resume_uses_recorded_layout_and_never_refetches_saved_extent() {
    let data = bytes();
    let fixture = Fixture::new(data.clone(), true);
    fixture.seed_hole(&data);
    let mut assembling = false;
    let mut segmented = false;
    let options = TransferOptions {
        storage_mode: StorageMode::Continuous,
        limit: ConnectionLimit::new(2).unwrap(),
        ..Default::default()
    };
    assert_eq!(
        continue_with_options(
            &fixture.journal(),
            &AtomicBool::new(false),
            &options,
            |event| match event {
                TransferUpdate::PhysicalParts => segmented = true,
                TransferUpdate::Assembling => assembling = true,
                TransferUpdate::DurableOffset { received, total } => {
                    assert_eq!(received, BLOCK as u64);
                    assert_eq!(total, SIZE as u64);
                }
                _ => {}
            }
        )
        .unwrap(),
        SIZE as u64
    );
    assert!(assembling && segmented);
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    let mut requests = fixture.requests.lock().unwrap().clone();
    requests.sort();
    assert_eq!(
        requests,
        vec![
            Some((0, BLOCK - 1)),
            Some((2 * BLOCK, 3 * BLOCK - 1)),
            Some((3 * BLOCK, SIZE - 1))
        ]
    );
}

#[test]
fn parts_no_range_fallback_keeps_single_stream_and_assembling() {
    let data = bytes();
    let fixture = Fixture::new(data.clone(), false);
    let mut parts = false;
    let mut assembly = false;
    let options = TransferOptions {
        storage_mode: StorageMode::Parts,
        limit: ConnectionLimit::new(2).unwrap(),
        ..Default::default()
    };
    let destination =
        resolve_destination(&fixture.url, fixture.destination().to_str().unwrap()).unwrap();
    let (_, result) = download_with_options(
        &fixture.url,
        destination,
        Some(&fixture.journal()),
        &AtomicBool::new(false),
        &options,
        |event| match event {
            TransferUpdate::PhysicalParts => parts = true,
            TransferUpdate::Assembling => assembly = true,
            _ => {}
        },
    );
    assert_eq!(result.unwrap(), SIZE as u64);
    assert!(parts && assembly);
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    assert_eq!(
        *fixture.requests.lock().unwrap(),
        vec![None, Some((0, BLOCK - 1))]
    );
}

#[test]
fn renewed_link_disagreeing_with_noncontiguous_extent_preserves_old_checkpoint() {
    let data = bytes();
    let mut different = data.clone();
    different[2 * BLOCK - 17] ^= 1;
    let fixture = Fixture::new(different, true);
    fixture.seed_hole(&data);
    let replacement = format!("{}?renewed", fixture.url);
    let stop = AtomicBool::new(false);
    let error = continue_link_with_options(
        &fixture.journal(),
        &replacement,
        &stop,
        &TransferOptions::default(),
        |_| {},
    )
    .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<radiance_http::Error>()),
        Some(&radiance_http::Error::RepresentationChanged)
    );
    let Recovery::Partial(part) = RecoverablePartial::open(&fixture.journal()).unwrap() else {
        panic!("partial lost");
    };
    assert_eq!(part.url(), fixture.url);
    assert_eq!(part.offset(), 0);
    assert_eq!(part.durable_bytes(), BLOCK as u64);
    let mut retained = vec![0; BLOCK];
    part.read_retained_at(BLOCK as u64, &mut retained).unwrap();
    assert_eq!(retained, data[BLOCK..2 * BLOCK]);
    assert!(!fixture.destination().exists());
}

#[test]
fn renewed_link_with_matching_holes_keeps_exact_file() {
    let data = bytes();
    let fixture = Fixture::new(data.clone(), true);
    fixture.seed_hole(&data);
    let replacement = format!("{}?renewed", fixture.url);
    let stop = AtomicBool::new(false);
    let mut accepted = false;
    assert_eq!(
        continue_link_with_options(
            &fixture.journal(),
            &replacement,
            &stop,
            &TransferOptions::default(),
            |event| {
                if matches!(event, TransferUpdate::VerifiedNewLink) {
                    accepted = true;
                }
            }
        )
        .unwrap(),
        SIZE as u64
    );
    assert!(accepted);
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
}

#[test]
fn changed_validator_samples_initial_three_percent_as_well_as_tail() {
    let data = bytes();
    let mut changed = data.clone();
    changed[BLOCK + 1] ^= 1;
    let fixture = Fixture::with_tag(changed, true, "changed");
    fixture.seed_hole(&data);
    let replacement = format!("{}?renewed", fixture.url);
    let error = continue_link_with_options(
        &fixture.journal(),
        &replacement,
        &AtomicBool::new(false),
        &TransferOptions::default(),
        |_| {},
    )
    .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<radiance_http::Error>()),
        Some(&radiance_http::Error::RepresentationChanged)
    );
    assert_eq!(
        *fixture.requests.lock().unwrap(),
        vec![
            Some((2 * BLOCK - 65536, 2 * BLOCK - 1)),
            Some((BLOCK, BLOCK + (BLOCK * 3).div_ceil(100) - 1))
        ]
    );
    let Recovery::Partial(part) = RecoverablePartial::open(&fixture.journal()).unwrap() else {
        panic!("partial lost");
    };
    assert_eq!(part.url(), fixture.url);
    assert_eq!(part.etag(), "\"fixture\"");
    assert_eq!(part.durable_bytes(), BLOCK as u64);
}

#[test]
fn changed_validator_matching_samples_download_only_missing_ranges() {
    let data = bytes();
    let fixture = Fixture::with_tag(data.clone(), true, "changed");
    fixture.seed_hole(&data);
    let replacement = format!("{}?renewed", fixture.url);
    assert_eq!(
        continue_link_with_options(
            &fixture.journal(),
            &replacement,
            &AtomicBool::new(false),
            &TransferOptions::default(),
            |_| {}
        )
        .unwrap(),
        SIZE as u64
    );
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    let requests = fixture.requests.lock().unwrap().clone();
    assert_eq!(
        &requests[..2],
        &[
            Some((2 * BLOCK - 65536, 2 * BLOCK - 1)),
            Some((BLOCK, BLOCK + (BLOCK * 3).div_ceil(100) - 1))
        ]
    );
    let mut missing = requests[2..].to_vec();
    missing.sort();
    assert_eq!(
        missing,
        vec![
            Some((0, BLOCK - 1)),
            Some((2 * BLOCK, 3 * BLOCK - 1)),
            Some((3 * BLOCK, SIZE - 1))
        ]
    );
}

#[test]
fn opening_cohort_throttle_reuses_admitted_body_without_enrolling_probe_data() {
    let data = bytes();
    let fixture = Fixture::with_rejected_span(data.clone(), true, "fixture", Some(BLOCK));
    let options = TransferOptions {
        storage_mode: StorageMode::Parts,
        limit: ConnectionLimit::new(4).unwrap(),
        ..Default::default()
    };
    let destination =
        resolve_destination(&fixture.url, fixture.destination().to_str().unwrap()).unwrap();
    let (_, result) = download_with_options(
        &fixture.url,
        destination,
        Some(&fixture.journal()),
        &AtomicBool::new(false),
        &options,
        |_| {},
    );
    assert_eq!(result.unwrap(), SIZE as u64);
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    let mut requests = fixture.requests.lock().unwrap().clone();
    requests.sort();
    assert_eq!(
        requests,
        vec![
            None,
            Some((0, BLOCK - 1)),
            Some((BLOCK, 2 * BLOCK - 1)),
            Some((2 * BLOCK, 3 * BLOCK - 1))
        ]
    );
}

#[test]
fn failure_in_one_group_does_not_erase_confirmed_later_group() {
    let data = bytes();
    let fixture = Fixture::with_rejected_span(data.clone(), true, "fixture", Some(0));
    fixture.seed_hole(&data);
    let options = TransferOptions {
        storage_mode: StorageMode::Continuous,
        limit: ConnectionLimit::new(4).unwrap(),
        ..Default::default()
    };
    assert!(
        continue_with_options(
            &fixture.journal(),
            &AtomicBool::new(false),
            &options,
            |_| {}
        )
        .is_err()
    );
    let Recovery::Partial(part) = RecoverablePartial::open(&fixture.journal()).unwrap() else {
        panic!("partial lost");
    };
    assert_eq!(part.durable_bytes(), (SIZE - BLOCK) as u64);
    assert_eq!(part.offset(), 0);
    assert!(
        part.retained_ranges()
            .iter()
            .all(|range| range.start >= BLOCK as u64)
    );
    assert!(!fixture.destination().exists());
}

#[test]
fn resumed_noncontiguous_job_admits_full_body_once_and_fills_only_holes() {
    let data = bytes();
    let fixture = Fixture::new(data.clone(), false);
    fixture.seed_hole(&data);
    assert_eq!(
        continue_with_options(
            &fixture.journal(),
            &AtomicBool::new(false),
            &TransferOptions::default(),
            |_| {}
        )
        .unwrap(),
        SIZE as u64
    );
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    assert_eq!(
        *fixture.requests.lock().unwrap(),
        vec![Some((3 * BLOCK, SIZE - 1))]
    );
}

#[test]
fn renewed_noncontiguous_job_admits_full_body_once_and_fills_only_holes() {
    let data = bytes();
    let fixture = Fixture::with_tag(data.clone(), false, "changed");
    fixture.seed_hole(&data);
    let renewed = format!("{}?renewed", fixture.url);
    assert_eq!(
        continue_link_with_options(
            &fixture.journal(),
            &renewed,
            &AtomicBool::new(false),
            &TransferOptions::default(),
            |_| {}
        )
        .unwrap(),
        SIZE as u64
    );
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    assert_eq!(
        *fixture.requests.lock().unwrap(),
        vec![Some((2 * BLOCK - 65536, 2 * BLOCK - 1))]
    );
}

#[test]
fn rejected_full_renewal_drops_provisional_holes_and_preserves_original() {
    let data = bytes();
    let mut changed = data.clone();
    changed[BLOCK + 7] ^= 1;
    let fixture = Fixture::with_tag(changed, false, "changed");
    fixture.seed_hole(&data);
    let renewed = format!("{}?renewed", fixture.url);
    let error = continue_link_with_options(
        &fixture.journal(),
        &renewed,
        &AtomicBool::new(false),
        &TransferOptions::default(),
        |_| {},
    )
    .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<radiance_http::Error>()),
        Some(&radiance_http::Error::RepresentationChanged)
    );
    let Recovery::Partial(part) = RecoverablePartial::open(&fixture.journal()).unwrap() else {
        panic!("partial lost");
    };
    assert_eq!(part.url(), fixture.url);
    assert_eq!(part.etag(), "\"fixture\"");
    assert_eq!(part.offset(), 0);
    assert_eq!(part.durable_bytes(), BLOCK as u64);
    assert!(!fixture.destination().exists());
}

#[test]
fn delayed_throttle_takes_precedence_over_earlier_reset() {
    let data = bytes();
    let fixture = Fixture::with_faults(data.clone(), true, "fixture", Some(2 * BLOCK), Some(0));
    fixture.seed_hole(&data);
    let options = TransferOptions {
        limit: ConnectionLimit::new(4).unwrap(),
        ..Default::default()
    };
    let error = continue_with_options(
        &fixture.journal(),
        &AtomicBool::new(false),
        &options,
        |_| {},
    )
    .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<radiance_http::Error>()),
        Some(&radiance_http::Error::RetryLater(429))
    );
    let Recovery::Partial(part) = RecoverablePartial::open(&fixture.journal()).unwrap() else {
        panic!("partial lost");
    };
    assert_eq!(part.offset(), 0);
    assert_eq!(part.durable_bytes(), (BLOCK + 73) as u64);
    assert!(
        part.retained_ranges()
            .contains(&((3 * BLOCK) as u64..SIZE as u64))
    );
}

#[test]
#[ignore = "requires an isolated Secret Service (tools/bash/verification/test-browser-vault.sh)"]
fn protected_parts_browser_query_renewal_remains_encrypted_and_resumes_exactly() {
    keyring::assert_isolated();
    let data = bytes();
    let fixture = Fixture::with_tag(data.clone(), true, PROTECTED_TAG);
    let original = format!("{}?token=protected-original", fixture.url);
    let renewed = format!("{}?token=protected-renewed", fixture.url);
    let journal = fixture.journal();
    let mut part = PartialFile::create(&fixture.destination())
        .unwrap()
        .enroll_protected_with_mode(
            &journal,
            &original,
            "\"fixture\"",
            SIZE as u64,
            StorageMode::Parts,
        )
        .unwrap();
    let extent = part.missing_ranges()[1].clone();
    part.write_verified_span(
        extent.start,
        &data[extent.start as usize..extent.end as usize],
    )
    .unwrap();
    assert_eq!(part.offset(), 0);
    assert_eq!(part.durable_bytes(), BLOCK as u64);
    drop(part);
    assert!(radiance_storage::checkpoint_is_protected(&journal).unwrap());
    let original_envelope = fs::read(&journal).unwrap();

    let options = TransferOptions {
        storage_mode: StorageMode::Continuous, // recorded physical layout wins
        browser_context: radiance_http::BrowserRequestContext::new(
            &renewed,
            None,
            None,
            Some(PROTECTED_COOKIE),
        ),
        limit: ConnectionLimit::SINGLE,
        ..Default::default()
    };
    assert!(options.browser_context.is_some());
    let stop = AtomicBool::new(false);
    let mut admitted = false;
    let error = continue_link_with_options(&journal, &renewed, &stop, &options, |notice| {
        if matches!(notice, TransferUpdate::VerifiedNewLink) {
            admitted = true;
            // Reopen the newly committed identity before fetching any missing
            // spans, to prove both encrypted provenance and recovery survive.
            stop.store(true, Ordering::Relaxed);
        }
    })
    .unwrap_err();
    assert!(admitted);
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionAborted);
    assert!(!fixture.destination().exists());
    assert!(radiance_storage::checkpoint_is_protected(&journal).unwrap());
    assert!(RecoverablePartial::open_unprotected(&journal).is_err());
    let sealed = fs::read(&journal).unwrap();
    assert_ne!(sealed, original_envelope);
    for secret in [original.as_str(), renewed.as_str(), PROTECTED_COOKIE] {
        assert!(
            !sealed
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
    }
    let Recovery::Partial(part) = RecoverablePartial::open_protected(&journal).unwrap() else {
        panic!("protected checkpoint missing");
    };
    assert_eq!(part.url(), renewed);
    assert_eq!(part.etag(), format!("\"{PROTECTED_TAG}\""));
    assert!(part.is_segmented());
    assert_eq!(part.offset(), 0);
    assert_eq!(part.durable_bytes(), BLOCK as u64);
    drop(part);

    let sample_requests = vec![
        Some((2 * BLOCK - 65536, 2 * BLOCK - 1)),
        Some((BLOCK, BLOCK + (BLOCK * 3).div_ceil(100) - 1)),
    ];
    assert_eq!(*fixture.requests.lock().unwrap(), sample_requests);
    stop.store(false, Ordering::Relaxed);
    let mut protected_source = false;
    assert_eq!(
        continue_with_options(&journal, &stop, &options, |notice| {
            if let TransferUpdate::AuthenticatedSource(source) = notice {
                assert_eq!(source, renewed);
                protected_source = true;
            }
        })
        .unwrap(),
        SIZE as u64
    );
    assert!(protected_source);
    assert_eq!(fs::read(fixture.destination()).unwrap(), data);
    assert!(radiance_storage::checkpoint_is_protected(&journal).unwrap());
    assert!(
        matches!(RecoverablePartial::open_protected(&journal).unwrap(), Recovery::Published { total, .. } if total == SIZE as u64)
    );
    let requests = fixture.requests.lock().unwrap();
    assert_eq!(&requests[..2], &sample_requests);
    let mut suffix = requests[2..].to_vec();
    suffix.sort();
    assert_eq!(
        suffix,
        vec![
            Some((0, BLOCK - 1)),
            Some((2 * BLOCK, 3 * BLOCK - 1)),
            Some((3 * BLOCK, SIZE - 1))
        ]
    );
}
