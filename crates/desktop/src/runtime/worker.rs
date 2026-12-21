use super::Diagnostic;
use radiance_core::download::{AttemptId, Event, Failure};
use radiance_desktop::{
    ConnectionProgress, Destination, TransferOptions, TransferUpdate, download_with_options,
    restart_with_options,
    resume::{continue_link_with_options, continue_with_options},
};
use std::{
    ffi::OsStr,
    io,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub enum Request {
    New {
        url: String,
        destination: Destination,
        journal: Option<PathBuf>,
    },
    Restart {
        url: String,
        path: PathBuf,
        retained: Option<PathBuf>,
        journal: Option<PathBuf>,
    },
    Resume(PathBuf),
    Replace {
        journal: PathBuf,
        url: String,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Engine {
    #[default]
    Real,
    Demo(Demo),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Demo {
    Complete,
    UnknownSize,
    Fail,
}

#[derive(Clone)]
pub struct RetainedPartial {
    pub path: PathBuf,
    pub missing_resume_validator: bool,
}

#[derive(Clone)]
pub enum Notice {
    Destination(PathBuf),
    Recoverable,
    Connections(u8),
    ConnectionProgress(ConnectionProgress),
    NetworkProgress {
        received: u64,
        sampled_at: Instant,
    },
    VerifiedNewLink,
    VerifyingPrefix {
        matched: u64,
        total: u64,
    },
    Restarted,
    DurableOffset {
        received: u64,
        total: u64,
    },
    Checkpoint(u64),
    Diagnostic(Diagnostic),
    RetainedPartial(RetainedPartial),
    /// Terminal: retry requires an explicit, scoped credential decision.
    BasicAuthenticationRequired(radiance_http::BasicChallenge),
    /// Evidence that the exact candidate was used and accepted over HTTPS.
    SiteCredentialsVerified,
    /// A validated file response was received, without proof of login.
    SiteDownloadAccessGranted,
    Paused,
    QuotaWarning,
    QuotaReached,
    Event(Event),
}

// Lane samples from different connections arrive independently. Publish them
// with a shared cadence so the history and details do not redraw per socket.
#[derive(Default)]
pub(crate) struct NoticeBatcher {
    pending: Vec<Notice>,
    last_sample_batch: Option<Instant>,
}

impl NoticeBatcher {
    const INTERVAL: Duration = Duration::from_millis(125);
    const MAX_PENDING: usize = 256;

    pub fn push(&mut self, notice: Notice, now: Instant) -> Option<Vec<Notice>> {
        let sampled = is_visual_sample(&notice);
        // A prefix percentage is display-only. Retain the last sample of a
        // contiguous run for the same total, without crossing control notices.
        if let (
            Some(Notice::VerifyingPrefix {
                matched: old,
                total,
            }),
            Notice::VerifyingPrefix {
                matched,
                total: next_total,
            },
        ) = (self.pending.last_mut(), &notice)
            && total == next_total
            && *old <= *matched
        {
            *old = *matched;
        } else {
            self.pending.push(notice);
        }
        if !sampled
            || self.pending.len() >= Self::MAX_PENDING
            || self
                .last_sample_batch
                .is_none_or(|last| now.saturating_duration_since(last) >= Self::INTERVAL)
        {
            self.flush(now)
        } else {
            None
        }
    }

    pub fn flush(&mut self, now: Instant) -> Option<Vec<Notice>> {
        if self.pending.is_empty() {
            return None;
        }
        if self.pending.iter().any(is_visual_sample) {
            self.last_sample_batch = Some(now);
        }
        Some(std::mem::take(&mut self.pending))
    }
}

fn is_visual_sample(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::ConnectionProgress(_)
            | Notice::NetworkProgress { .. }
            | Notice::Checkpoint(_)
            | Notice::Event(Event::Progress { .. })
            | Notice::VerifyingPrefix { .. }
    )
}

// Header validation alone does not prove that this particular download can
// proceed: a resume can still reject its representation, and a new transfer
// can fail to reserve its destination. These notices are emitted only after
// the transfer has admitted its source and prepared to write or publish.
fn is_download_admission(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::Connections(_)
            | Notice::ConnectionProgress(_)
            | Notice::NetworkProgress { .. }
            | Notice::Event(Event::Progress { .. } | Event::Published(_))
    )
}

impl Engine {
    pub fn parse(argument: Option<&OsStr>) -> Option<Self> {
        match argument {
            None => Some(Self::Real),
            Some(arg) if arg == "--demo" => Some(Self::Demo(Demo::Complete)),
            Some(arg) if arg == "--demo=unknown" => Some(Self::Demo(Demo::UnknownSize)),
            Some(arg) if arg == "--demo=error" => Some(Self::Demo(Demo::Fail)),
            Some(_) => None,
        }
    }

    pub fn run(
        self,
        request: Request,
        attempt: AttemptId,
        stop: &AtomicBool,
        options: &TransferOptions,
        mut notify: impl FnMut(Notice),
    ) {
        // A fresh acceptance tracker is shared by just this attempt's
        // full, resumed and parallel requests; session clones are untouched.
        let attempt_options = options
            .credentials
            .as_ref()
            .filter(|_| self == Self::Real)
            .map(|credentials| TransferOptions {
                credentials: Some(credentials.for_attempt()),
                ..options.clone()
            });
        let options = attempt_options.as_ref().unwrap_or(options);
        let attempt_credentials = attempt_options
            .as_ref()
            .and_then(|attempt| attempt.credentials.as_ref());
        let mut reported_access = false;
        let mut reported_credentials = false;
        let mut notify = |notice| {
            if is_download_admission(&notice)
                && !stop.load(Ordering::Relaxed)
                && let Some(credentials) = attempt_credentials
            {
                if !reported_credentials && credentials.was_accepted() {
                    reported_credentials = true;
                    reported_access = true;
                    notify(Notice::SiteCredentialsVerified);
                } else if !reported_access && credentials.has_download_access() {
                    reported_access = true;
                    notify(Notice::SiteDownloadAccessGranted);
                }
            }
            notify(notice);
        };
        let result = if self == Self::Real {
            let mut missing_resume_validator = false;
            let update = |update: TransferUpdate<'_>| {
                notify(match update {
                    TransferUpdate::Destination(path) => Notice::Destination(path.to_owned()),
                    TransferUpdate::Recoverable => Notice::Recoverable,
                    TransferUpdate::MissingResumeValidator => {
                        missing_resume_validator = true;
                        return;
                    }
                    TransferUpdate::QuotaWarning(_) => Notice::QuotaWarning,
                    TransferUpdate::Restarted => Notice::Restarted,
                    TransferUpdate::VerifiedNewLink => Notice::VerifiedNewLink,
                    TransferUpdate::VerifyingPrefix { matched, total } => {
                        Notice::VerifyingPrefix { matched, total }
                    }
                    TransferUpdate::Connections(active) => Notice::Connections(active),
                    TransferUpdate::ConnectionProgress(progress) => {
                        Notice::ConnectionProgress(progress)
                    }
                    TransferUpdate::NetworkProgress(received) => Notice::NetworkProgress {
                        received,
                        sampled_at: Instant::now(),
                    },
                    TransferUpdate::DurableOffset { received, total } => {
                        Notice::DurableOffset { received, total }
                    }
                    TransferUpdate::Checkpoint { received } => Notice::Checkpoint(received),
                    TransferUpdate::RetainedPartial(path) => {
                        Notice::RetainedPartial(RetainedPartial {
                            path: path.to_owned(),
                            missing_resume_validator,
                        })
                    }
                    TransferUpdate::Progress { received, total } => {
                        progress(attempt, received, total)
                    }
                })
            };
            match request {
                Request::New {
                    url,
                    destination,
                    journal,
                } => {
                    download_with_options(
                        url.trim(),
                        destination,
                        journal.as_deref(),
                        stop,
                        options,
                        update,
                    )
                    .1
                }
                Request::Restart {
                    url,
                    path,
                    retained,
                    journal,
                } => restart_with_options(
                    &url,
                    &path,
                    journal.as_deref(),
                    stop,
                    options,
                    || {
                        crate::runtime::files::discard_data(
                            journal.as_deref(),
                            &path,
                            retained.as_deref(),
                            false,
                            None,
                        )
                    },
                    update,
                ),
                Request::Resume(journal) => continue_with_options(&journal, stop, options, update),
                Request::Replace { journal, url } => {
                    continue_link_with_options(&journal, url.trim(), stop, options, update)
                }
            }
        } else if let (Self::Demo(scenario), Request::New { destination, .. }) = (self, request) {
            notify(Notice::Destination(destination.preview()));
            simulate(scenario, attempt, Duration::from_millis(380), stop, notify);
            return;
        } else {
            notify(Notice::Diagnostic(Diagnostic::Storage));
            finish(attempt, Err(Failure::Storage), notify);
            return;
        };

        match result {
            Ok(received) => finish(attempt, Ok(received), notify),
            Err(error) => {
                if error.kind() == io::ErrorKind::ConnectionAborted && stop.load(Ordering::Relaxed)
                {
                    notify(Notice::Paused);
                    return;
                }
                if radiance_desktop::is_quota_error(&error) {
                    notify(Notice::QuotaReached);
                    return;
                }
                if let Some(radiance_http::Error::BasicAuthenticationRequired(challenge)) = error
                    .get_ref()
                    .and_then(|source| source.downcast_ref::<radiance_http::Error>())
                {
                    if stop.load(Ordering::Relaxed) {
                        notify(Notice::Paused);
                    } else {
                        notify(Notice::BasicAuthenticationRequired(challenge.clone()));
                    }
                    return;
                }
                let reason = failure(&error);
                notify(Notice::Diagnostic(diagnostic(&error, reason)));
                // All transient failures share the same bounded retry budget.
                // The app retains the exact pending request until it is verified.
                if reason == Failure::TransientNetwork {
                    notify(Notice::Event(Event::Interrupted(attempt)));
                } else {
                    finish(attempt, Err(reason), notify);
                }
            }
        }
    }
}

fn progress(attempt: AttemptId, received: u64, total: Option<u64>) -> Notice {
    Notice::Event(Event::Progress {
        attempt,
        received,
        total,
    })
}

fn finish(attempt: AttemptId, result: Result<u64, Failure>, mut notify: impl FnMut(Notice)) {
    if let Ok(received) = result {
        notify(progress(attempt, received, Some(received)));
    }
    notify(Notice::Event(match result {
        Ok(_) => Event::Published(attempt),
        Err(reason) => Event::Failed { attempt, reason },
    }));
}

fn simulate(
    scenario: Demo,
    attempt: AttemptId,
    tick: Duration,
    stop: &AtomicBool,
    mut notify: impl FnMut(Notice),
) {
    const STEP: u64 = 1024 * 1024;
    const STEPS: u64 = 5;
    let total = (scenario != Demo::UnknownSize).then_some(STEP * STEPS);
    if stop.load(Ordering::Relaxed) {
        notify(Notice::Paused);
        return;
    }
    notify(progress(attempt, 0, total));
    for step in 1..=STEPS {
        std::thread::sleep(tick);
        if stop.load(Ordering::Relaxed) {
            notify(Notice::Paused);
            return;
        }
        notify(progress(attempt, STEP * step, total));
        if scenario == Demo::Fail && step == 2 {
            notify(Notice::Diagnostic(Diagnostic::ConnectionInterrupted));
            finish(attempt, Err(Failure::TransientNetwork), notify);
            return;
        }
    }
    finish(attempt, Ok(STEP * STEPS), notify);
}

fn diagnostic(error: &io::Error, failure: Failure) -> Diagnostic {
    use radiance_http::Error as HttpError;

    if let Some(source) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<HttpError>())
    {
        return match source {
            HttpError::BasicAuthenticationRequired(_) => Diagnostic::HttpStatus(401),
            HttpError::UnexpectedStatus(code) | HttpError::RetryLater(code) => {
                Diagnostic::HttpStatus(*code)
            }
            HttpError::TimedOut => Diagnostic::Timeout,
            HttpError::RequestInterrupted => Diagnostic::ConnectionInterrupted,
            HttpError::RepresentationChanged => Diagnostic::SourceChanged,
            HttpError::InvalidUrl | HttpError::UnsupportedEncoding | HttpError::InvalidFraming => {
                Diagnostic::InvalidResponse
            }
            HttpError::ClientSetup => Diagnostic::Storage,
            HttpError::ProxyConfiguration => Diagnostic::ProxyConfiguration,
            HttpError::MissingProxyCredentials => Diagnostic::MissingProxyCredentials,
            HttpError::RequestFailed => Diagnostic::RequestFailed,
        };
    }
    match failure {
        Failure::TransientNetwork if error.kind() == io::ErrorKind::TimedOut => Diagnostic::Timeout,
        Failure::TransientNetwork => Diagnostic::ConnectionInterrupted,
        Failure::SourceUnavailable => Diagnostic::RequestFailed,
        Failure::SourceChanged => Diagnostic::SourceChanged,
        Failure::InvalidResponse => Diagnostic::InvalidResponse,
        _ => Diagnostic::Storage,
    }
}

fn failure(error: &io::Error) -> Failure {
    if error
        .get_ref()
        .and_then(|source| source.downcast_ref::<radiance_http::Error>())
        .is_some_and(|source| matches!(source, radiance_http::Error::RepresentationChanged))
    {
        return Failure::SourceChanged;
    }
    match error.kind() {
        io::ErrorKind::AlreadyExists => Failure::DestinationExists,
        io::ErrorKind::NotConnected => Failure::SourceUnavailable,
        io::ErrorKind::TimedOut
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::NetworkDown
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::UnexpectedEof => Failure::TransientNetwork,
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => Failure::InvalidResponse,
        _ => Failure::Storage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_core::download::{Command, Download, DownloadId, State};
    use std::time::SystemTime;

    #[test]
    fn batching_keeps_visual_samples_in_order_and_never_delays_control_notices() {
        let mut batcher = NoticeBatcher::default();
        let start = Instant::now();
        let network = |received| Notice::NetworkProgress {
            received,
            sampled_at: start + Duration::from_millis(received),
        };
        assert!(matches!(
            batcher.push(network(1), start).unwrap().as_slice(),
            [Notice::NetworkProgress { received: 1, .. }]
        ));
        for bytes in 2..=16 {
            assert!(
                batcher
                    .push(network(bytes), start + Duration::from_millis(bytes))
                    .is_none()
            );
        }
        let update = batcher
            .push(Notice::Checkpoint(16), start + NoticeBatcher::INTERVAL)
            .unwrap();
        assert_eq!(update.len(), 16);
        for (notice, bytes) in update.iter().take(15).zip(2..=16) {
            assert!(
                matches!(notice, Notice::NetworkProgress { received, sampled_at }
                if *received == bytes && *sampled_at == start + Duration::from_millis(bytes))
            );
        }
        assert!(matches!(update.last(), Some(Notice::Checkpoint(16))));
        let now = start + NoticeBatcher::INTERVAL;
        assert!(batcher.push(network(17), now).is_none());
        assert!(matches!(
            batcher.push(Notice::Paused, now).unwrap().as_slice(),
            [Notice::NetworkProgress { received: 17, .. }, Notice::Paused]
        ));
        assert!(batcher.flush(now).is_none());
    }

    #[test]
    fn prefix_batches_keep_only_the_latest_adjacent_sample_without_delaying_control() {
        let mut batcher = NoticeBatcher::default();
        let start = Instant::now();
        let prefix = |matched, total| Notice::VerifyingPrefix { matched, total };
        assert!(batcher.push(prefix(1, 200), start).is_some());
        let tick = start + Duration::from_millis(10);
        for matched in [2, 3, 10] {
            assert!(batcher.push(prefix(matched, 200), tick).is_none());
        }
        assert!(batcher.push(prefix(11, 300), tick).is_none());
        assert!(matches!(
            batcher
                .push(Notice::VerifiedNewLink, tick)
                .unwrap()
                .as_slice(),
            [
                Notice::VerifyingPrefix {
                    matched: 10,
                    total: 200
                },
                Notice::VerifyingPrefix {
                    matched: 11,
                    total: 300
                },
                Notice::VerifiedNewLink,
            ]
        ));
    }

    #[test]
    fn demo_scenarios_emit_the_core_events_used_for_real_downloads() {
        for scenario in [Demo::Complete, Demo::UnknownSize, Demo::Fail] {
            let mut download = Download::new(DownloadId(1));
            let now = SystemTime::UNIX_EPOCH;
            download.command(Command::Start, now).unwrap();
            let attempt = download.active_attempt().unwrap();
            let mut first = None;
            let mut reports = 0;
            simulate(
                scenario,
                attempt,
                Duration::ZERO,
                &AtomicBool::new(false),
                |notice| match notice {
                    Notice::Event(event) => {
                        first.get_or_insert(event);
                        download.event(event, now).unwrap();
                        reports += 1;
                    }
                    Notice::Diagnostic(Diagnostic::ConnectionInterrupted)
                        if scenario == Demo::Fail => {}
                    _ => panic!("unexpected demo notice"),
                },
            );
            assert!(reports >= 4);
            assert_eq!(
                first,
                Some(Event::Progress {
                    attempt,
                    received: 0,
                    total: (scenario != Demo::UnknownSize).then_some(5 * 1024 * 1024)
                })
            );
            assert_eq!(
                download.state(),
                if scenario == Demo::Fail {
                    State::Failed(Failure::TransientNetwork)
                } else {
                    State::Completed
                }
            );
        }
    }

    #[test]
    fn demo_ignores_the_url_and_does_not_create_the_destination() {
        let root = std::env::temp_dir().join(format!("radiance-demo-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("untouched.bin");
        let choice = radiance_desktop::resolve_destination(
            "https://example.test/untouched.bin",
            path.to_str().unwrap(),
        )
        .unwrap();
        let mut transfer = Download::new(DownloadId(7));
        let now = SystemTime::UNIX_EPOCH;
        transfer.command(Command::Start, now).unwrap();
        let attempt = transfer.active_attempt().unwrap();
        Engine::Demo(Demo::Fail).run(
            Request::New {
                url: "not a network URL".into(),
                destination: choice,
                journal: None,
            },
            attempt,
            &AtomicBool::new(false),
            &TransferOptions::default(),
            |notice| {
                if let Notice::Event(event) = notice {
                    transfer.event(event, now).unwrap();
                }
            },
        );
        assert_eq!(transfer.state(), State::Failed(Failure::TransientNetwork));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn demo_acknowledges_stop_without_emitting_later_progress() {
        let mut download = Download::new(DownloadId(1));
        download
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        let attempt = download.active_attempt().unwrap();
        let stop = AtomicBool::new(false);
        let mut reports = vec![];
        simulate(Demo::Complete, attempt, Duration::ZERO, &stop, |notice| {
            reports.push(notice);
            stop.store(true, Ordering::Relaxed);
        });
        assert!(matches!(
            reports.as_slice(),
            [
                Notice::Event(Event::Progress { received: 0, .. }),
                Notice::Paused
            ]
        ));
    }

    fn observe_initial_http_error(code: u16, response: &'static [u8]) -> Vec<Notice> {
        observe_http_attempt(
            code,
            response,
            &TransferOptions::default(),
            |url, destination| Request::New {
                destination: radiance_desktop::resolve_destination(
                    &url,
                    destination.to_str().unwrap(),
                )
                .unwrap(),
                url,
                journal: None,
            },
            |destination| assert!(!destination.exists()),
        )
    }

    fn observe_http_attempt(
        code: u16,
        response: &'static [u8],
        options: &TransferOptions,
        prepare: impl FnOnce(String, &std::path::Path) -> Request,
        verify: impl FnOnce(&std::path::Path),
    ) -> Vec<Notice> {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("http://{address}/archive?secret=private-value");
        let root = std::env::temp_dir().join(format!(
            "radiance-diagnostic-test-{}-{code}",
            std::process::id()
        ));
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let destination = root.join("result.bin");
        let request = prepare(url, &destination);
        let mut download = Download::new(DownloadId(2));
        download
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        if matches!(request, Request::Resume(_) | Request::Replace { .. }) {
            download
                .command(Command::Pause, SystemTime::UNIX_EPOCH)
                .unwrap();
            download
                .command(Command::Resume, SystemTime::UNIX_EPOCH)
                .unwrap();
        }
        let attempt = download.active_attempt().unwrap();
        let origin = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("diagnostic fixture accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                assert!(headers.len() < 8192);
                headers.extend(byte);
            }
            stream.write_all(response).unwrap();
        });
        let mut notices = Vec::new();
        Engine::Real.run(
            request,
            attempt,
            &AtomicBool::new(false),
            options,
            |notice| notices.push(notice),
        );
        origin.join().unwrap();
        verify(&destination);
        notices
    }

    #[test]
    fn missing_validator_evidence_belongs_to_retained_bytes_not_the_transfer_error() {
        const PLAIN: &[u8] =
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nabc";
        const WEAK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nETag: W/\"fixture\"\r\nConnection: close\r\n\r\nabc";
        const STRONG: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nETag: \"fixture\"\r\nConnection: close\r\n\r\nabc";
        const COMPLETE: &[u8] =
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc";

        for (fixture, response, journal, retained, recoverable, published) in [
            (215, PLAIN, true, true, false, false),
            (216, WEAK, true, true, false, false),
            (217, STRONG, true, false, true, false),
            (218, PLAIN, false, false, false, false),
            (219, COMPLETE, true, false, false, true),
        ] {
            let notices = observe_http_attempt(
                fixture,
                response,
                &TransferOptions::default(),
                |url, destination| Request::New {
                    destination: radiance_desktop::resolve_destination(
                        &url,
                        destination.to_str().unwrap(),
                    )
                    .unwrap(),
                    url,
                    journal: journal.then(|| destination.with_extension("journal")),
                },
                |destination| assert_eq!(destination.exists(), published),
            );
            let part = notices.iter().find_map(|n| match n {
                Notice::RetainedPartial(partial) => Some(partial),
                _ => None,
            });
            assert_eq!(
                part.map(|part| part.missing_resume_validator),
                retained.then_some(true)
            );
            assert_eq!(
                notices.iter().any(|n| matches!(n, Notice::Recoverable)),
                recoverable
            );
            assert_eq!(
                notices.iter().any(|n| matches!(n, Notice::Diagnostic(_))),
                !published
            );
        }
    }

    fn test_site_candidate() -> TransferOptions {
        let challenge = radiance_http::BasicChallenge::from_https_request(
            "https://example.test/archive",
            "public-response fixture",
        )
        .unwrap();
        TransferOptions {
            credentials: radiance_http::SiteCredentials::new(
                challenge,
                "fixture".into(),
                "local".into(),
            ),
            ..TransferOptions::default()
        }
    }

    #[test]
    fn site_access_precedes_zero_byte_transfer_but_never_claims_a_public_login() {
        let notices = observe_http_attempt(
            200,
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            &test_site_candidate(),
            |url, destination| Request::New {
                destination: radiance_desktop::resolve_destination(
                    &url,
                    destination.to_str().unwrap(),
                )
                .unwrap(),
                url,
                journal: None,
            },
            |destination| assert!(std::fs::read(destination).unwrap().is_empty()),
        );
        assert!(matches!(
            notices.as_slice(),
            [
                Notice::Destination(_),
                Notice::SiteDownloadAccessGranted,
                Notice::Connections(1),
                ..,
                Notice::Event(Event::Published(_)),
            ]
        ));
        assert!(
            !notices
                .iter()
                .any(|notice| matches!(notice, Notice::SiteCredentialsVerified))
        );
        assert_eq!(
            notices
                .iter()
                .filter(|notice| matches!(notice, Notice::SiteDownloadAccessGranted))
                .count(),
            1
        );
    }

    #[test]
    fn site_access_does_not_open_progress_for_a_changed_representation() {
        let notices = observe_http_attempt(
            210,
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nETag: \"changed\"\r\nConnection: close\r\n\r\nabc",
            &test_site_candidate(),
            |url, destination| {
                let journal = destination.with_extension("journal");
                drop(radiance_storage::PartialFile::create(destination)
                    .unwrap()
                    .enroll(&journal, &url, "\"old\"", 3).unwrap());
                Request::Resume(journal)
            },
            |destination| {
                assert!(!destination.exists());
                let radiance_storage::Recovery::Partial(part) =
                    radiance_storage::RecoverablePartial::open(&destination.with_extension("journal")).unwrap()
                else { panic!("checkpoint no longer available") };
                assert_eq!(part.offset(), 0);
                assert_eq!(part.etag(), "\"old\"");
            },
        );
        assert!(matches!(
            notices.as_slice(),
            [
                Notice::Destination(_),
                Notice::Recoverable,
                Notice::DurableOffset { received: 0, .. },
                Notice::Diagnostic(Diagnostic::SourceChanged),
                Notice::Event(Event::Failed {
                    reason: Failure::SourceChanged,
                    ..
                }),
            ]
        ));
    }

    #[test]
    fn published_local_resume_does_not_assert_remote_access() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!(
            "radiance-local-auth-proof-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let destination = root.join("result.bin");
        let journal = root.join("result.journal");
        let bytes = b"already complete";
        let mut stored = radiance_storage::PartialFile::create(&destination)
            .unwrap()
            .enroll(
                &journal,
                "https://example.test/not-requested",
                "\"local\"",
                bytes.len() as u64,
            )
            .unwrap();
        stored.write_all(bytes).unwrap();
        stored.publish().unwrap();
        let mut download = Download::new(DownloadId(2));
        download
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        download
            .command(Command::Pause, SystemTime::UNIX_EPOCH)
            .unwrap();
        download
            .command(Command::Resume, SystemTime::UNIX_EPOCH)
            .unwrap();
        let mut notices = Vec::new();
        Engine::Real.run(
            Request::Resume(journal),
            download.active_attempt().unwrap(),
            &AtomicBool::new(false),
            &test_site_candidate(),
            |notice| notices.push(notice),
        );
        assert!(matches!(notices.as_slice(), [
            Notice::Destination(_),
            Notice::DurableOffset { received, total },
            Notice::Event(Event::Progress { .. }),
            Notice::Event(Event::Published(_)),
        ] if received == total && *total == bytes.len() as u64));
        assert_eq!(std::fs::read(&destination).unwrap(), bytes);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn site_access_does_not_open_progress_when_destination_is_occupied() {
        let notices = observe_http_attempt(
            211,
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew",
            &test_site_candidate(),
            |url, destination| {
                std::fs::write(destination, b"existing").unwrap();
                Request::New {
                    destination: radiance_desktop::resolve_destination(
                        &url,
                        destination.to_str().unwrap(),
                    )
                    .unwrap(),
                    url,
                    journal: None,
                }
            },
            |destination| assert_eq!(std::fs::read(destination).unwrap(), b"existing"),
        );
        assert!(matches!(
            notices.as_slice(),
            [
                Notice::Destination(_),
                Notice::Diagnostic(Diagnostic::Storage),
                Notice::Event(Event::Failed {
                    reason: Failure::DestinationExists,
                    ..
                }),
            ]
        ));
    }

    #[test]
    fn http_diagnostic_is_redacted_and_precedes_the_failed_notice() {
        let notices = observe_initial_http_error(
            403,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(matches!(
            notices.as_slice(),
            [
                Notice::Destination(_),
                Notice::Diagnostic(Diagnostic::HttpStatus(403)),
                Notice::Event(Event::Failed {
                    reason: Failure::SourceUnavailable,
                    ..
                }),
            ]
        ));
        assert_eq!(
            format!("{:?}", Diagnostic::HttpStatus(403)),
            "HttpStatus(403)"
        );
    }

    #[test]
    fn plain_http_and_proxy_challenges_never_request_site_credentials() {
        for (code, response) in [
            (401, &b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=site\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..]),
            (407, &b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=proxy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..]),
        ] {
            let notices = observe_initial_http_error(code, response);
            assert!(matches!(
                notices.as_slice(),
                [
                    Notice::Destination(_),
                    Notice::Diagnostic(Diagnostic::HttpStatus(reported)),
                    Notice::Event(Event::Failed { reason: Failure::SourceUnavailable, .. }),
                ] if *reported == code
            ));
        }
    }

    #[test]
    fn the_initial_request_retries_transient_failures_but_not_throttling() {
        let transient = observe_initial_http_error(
            503,
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(matches!(
            transient.as_slice(),
            [
                Notice::Destination(_),
                Notice::Diagnostic(Diagnostic::HttpStatus(503)),
                Notice::Event(Event::Interrupted(_)),
            ]
        ));
        let throttled = observe_initial_http_error(429,
            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert!(matches!(
            throttled.as_slice(),
            [
                Notice::Destination(_),
                Notice::Diagnostic(Diagnostic::HttpStatus(429)),
                Notice::Event(Event::Failed {
                    reason: Failure::SourceUnavailable,
                    ..
                }),
            ]
        ));
    }

    #[test]
    fn stopped_real_transfer_reports_no_diagnostic() {
        let url = "https://example.test/not-requested";
        let destination =
            radiance_desktop::resolve_destination(url, "/tmp/unrequested-radiance").unwrap();
        let mut download = Download::new(DownloadId(3));
        download
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        let attempt = download.active_attempt().unwrap();
        let mut notices = Vec::new();
        Engine::Real.run(
            Request::New {
                url: url.into(),
                destination,
                journal: None,
            },
            attempt,
            &AtomicBool::new(true),
            &TransferOptions::default(),
            |notice| notices.push(notice),
        );
        assert!(matches!(notices.as_slice(), [Notice::Paused]));
    }

    #[test]
    fn normal_launch_uses_the_real_engine_and_demo_is_explicit() {
        assert_eq!(Engine::parse(None), Some(Engine::Real));
        assert_eq!(
            Engine::parse(Some(OsStr::new("--demo=error"))),
            Some(Engine::Demo(Demo::Fail))
        );
        assert_eq!(Engine::parse(Some(OsStr::new("--dem"))), None);
    }
}
