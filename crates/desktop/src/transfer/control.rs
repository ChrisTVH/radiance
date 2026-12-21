use std::{
    error::Error,
    fmt, io,
    io::Read,
    sync::{Arc, Condvar, Mutex, MutexGuard, atomic::AtomicBool},
    time::{Duration, Instant, SystemTime},
};

use super::resume::check_stop;

const DEFAULT_PERIOD: Duration = Duration::from_secs(86_400);
const CANCEL_POLL: Duration = Duration::from_millis(25);
const NANOS_PER_SECOND: u128 = Duration::from_secs(1).as_nanos();
const CHUNK: u64 = 32 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionLimits {
    pub bytes_per_second: Option<u64>,
    pub quota_bytes: Option<u64>,
    pub quota_period: Duration,
    pub warn: bool,
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        Self {
            bytes_per_second: None,
            quota_bytes: None,
            quota_period: DEFAULT_PERIOD,
            warn: false,
        }
    }
}

/// Bookkeeping for the current fixed quota window. Timestamps use UTC and
/// survive restarts. Rate pacing uses a separate monotonic clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuotaSnapshot {
    pub started_at: SystemTime,
    pub bytes: u64,
    pub warned: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuotaEvent {
    pub used: u64,
    pub limit: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ConnectionControl(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug)]
struct State {
    limits: ConnectionLimits,
    window: Option<QuotaSnapshot>,
    reserved: u64,
    warning: Option<QuotaEvent>,
    /// A capacity-bounded numerator in "byte nanoseconds".
    tokens: u128,
    refilled: Instant,
}

impl Default for State {
    fn default() -> Self {
        Self {
            limits: ConnectionLimits::default(),
            window: None,
            reserved: 0,
            warning: None,
            tokens: 0,
            refilled: Instant::now(),
        }
    }
}

impl State {
    fn renew(&mut self, now: SystemTime) {
        if self.window.is_some_and(|window| {
            now.duration_since(window.started_at)
                .is_ok_and(|elapsed| elapsed >= self.limits.quota_period)
        }) {
            self.window = None;
            self.warning = None;
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.refilled).as_nanos();
        self.refilled = now;
        if let Some(rate) = self.limits.bytes_per_second {
            self.tokens = self
                .tokens
                .saturating_add(elapsed.saturating_mul(u128::from(rate)))
                .min(token_capacity(rate));
        }
    }

    fn commit(&mut self, now: SystemTime, bytes: u64) {
        self.renew(now);
        if bytes == 0 {
            return;
        }
        let Some(limit) = self.limits.quota_bytes else {
            return;
        };
        let window = self.window.get_or_insert(QuotaSnapshot {
            started_at: now,
            bytes: 0,
            warned: false,
        });
        window.bytes = window.bytes.saturating_add(bytes);
        if self.limits.warn && !window.warned && window.bytes >= warning_threshold(limit) {
            window.warned = true;
            self.warning = Some(QuotaEvent {
                used: window.bytes,
                limit,
            });
        }
    }

    fn used(&self) -> u64 {
        self.window.map_or(0, |window| window.bytes)
    }

    fn available_quota(&self) -> Option<u64> {
        self.limits.quota_bytes.map(|limit| {
            limit
                .saturating_sub(self.used())
                .saturating_sub(self.reserved)
        })
    }
    fn reservation_budget(&self) -> u64 {
        let Some(limit) = self.limits.quota_bytes else {
            return u64::MAX;
        };
        let used = self.used();
        // Reserve through the warning boundary before admitting the rest. A
        // large read must not jump from below 90% directly to the quota stop.
        let threshold = warning_threshold(limit);
        let end = if self.limits.warn
            && used < threshold
            && !self.window.is_some_and(|window| window.warned)
        {
            threshold
        } else {
            limit
        };
        end.saturating_sub(used).saturating_sub(self.reserved)
    }
}

fn warning_threshold(limit: u64) -> u64 {
    // Round 90% up, except for tiny allowances where that would leave no
    // remaining byte at all. A one-byte allowance has no earlier boundary.
    (limit - limit / 10).min(if limit > 1 { limit - 1 } else { limit })
}

fn token_capacity(rate: u64) -> u128 {
    u128::from((rate / 10).clamp(1, CHUNK)) * NANOS_PER_SECOND
}

impl ConnectionControl {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Shared changes take effect for future read reservations, including in
    /// active transfers; a read already admitted cannot be recalled.
    pub fn configure(&self, mut limits: ConnectionLimits) {
        limits.bytes_per_second = limits.bytes_per_second.filter(|speed| *speed > 0);
        limits.quota_period = if limits.quota_period.is_zero() {
            DEFAULT_PERIOD
        } else {
            limits.quota_period
        };
        let mut state = self.state();
        let now = Instant::now();
        state.refill(now);
        if state.limits.bytes_per_second != limits.bytes_per_second {
            state.tokens = match (state.limits.bytes_per_second, limits.bytes_per_second) {
                (None, Some(speed)) => token_capacity(speed),
                (_, Some(speed)) => state.tokens.min(token_capacity(speed)),
                (_, None) => 0,
            };
        }
        state.limits = limits;
        state.renew(SystemTime::now());
        self.0.changed.notify_all();
    }

    pub fn quota_snapshot(&self) -> Option<QuotaSnapshot> {
        let mut state = self.state();
        state.renew(SystemTime::now());
        state.window
    }

    /// Restore quota state when opening a profile, before starting workers.
    pub fn restore_quota(&self, snapshot: Option<QuotaSnapshot>) {
        let mut state = self.state();
        state.window = snapshot;
        state.warning = None;
        state.renew(SystemTime::now());
        self.0.changed.notify_all();
    }

    /// Reject a new request or destructive restart before opening/altering
    /// resources when the current allowance has already been consumed.
    pub fn check_quota(&self) -> io::Result<()> {
        let mut state = self.state();
        state.renew(SystemTime::now());
        if state
            .limits
            .quota_bytes
            .is_some_and(|limit| state.used() >= limit)
        {
            Err(io::Error::other(QuotaReached))
        } else {
            Ok(())
        }
    }

    pub(super) fn take_warning(&self) -> Option<QuotaEvent> {
        self.state().warning.take()
    }

    pub(super) fn can_cover(&self, bytes: u64) -> bool {
        let mut state = self.state();
        state.renew(SystemTime::now());
        state.available_quota().is_none_or(|budget| bytes <= budget)
    }

    fn reserve(&self, size: usize, stop: &AtomicBool) -> io::Result<Reservation<'_>> {
        let mut state = self.state();
        loop {
            check_stop(stop)?;
            state.renew(SystemTime::now());
            state.refill(Instant::now());
            if state
                .limits
                .quota_bytes
                .is_some_and(|limit| state.used() >= limit)
            {
                return Err(io::Error::other(QuotaReached));
            }
            let budget = state.reservation_budget();
            let ready = if state.limits.bytes_per_second.is_some() {
                (state.tokens / NANOS_PER_SECOND) as u64
            } else {
                u64::MAX
            };
            let requested = (size as u64).min(CHUNK).min(budget);
            let minimum = state
                .limits
                .bytes_per_second
                .map_or(1, |speed| (speed / 100).clamp(1, CHUNK).min(requested));
            let admitted = requested.min(ready);
            if admitted > 0 && admitted >= minimum {
                let speed = state.limits.bytes_per_second;
                if speed.is_some() {
                    state.tokens -= u128::from(admitted) * NANOS_PER_SECOND;
                }
                state.reserved += admitted;
                return Ok(Reservation {
                    control: self,
                    size: admitted,
                    speed,
                    committed: false,
                });
            }
            let wait = if ready < minimum
                && let Some(speed) = state.limits.bytes_per_second
            {
                let needed = u128::from(minimum) * NANOS_PER_SECOND - state.tokens;
                let until_next = needed.div_ceil(u128::from(speed)) as u64;
                Duration::from_nanos(until_next).min(CANCEL_POLL)
            } else {
                CANCEL_POLL
            };
            (state, _) = self
                .0
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn settle(&self, reserved: u64, bytes: u64, original_speed: Option<u64>) {
        let mut state = self.state();
        state.reserved -= reserved;
        state.refill(Instant::now());
        if let Some(speed) = original_speed
            && state.limits.bytes_per_second == Some(speed)
        {
            state.tokens = (state.tokens + u128::from(reserved - bytes) * NANOS_PER_SECOND)
                .min(token_capacity(speed));
        }
        state.commit(SystemTime::now(), bytes);
        self.0.changed.notify_all();
    }
}

struct Reservation<'a> {
    control: &'a ConnectionControl,
    size: u64,
    speed: Option<u64>,
    committed: bool,
}

impl Reservation<'_> {
    fn finish(mut self, bytes: u64) {
        self.control.settle(self.size, bytes, self.speed);
        self.committed = true;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.control.settle(self.size, 0, self.speed);
        }
    }
}

#[derive(Debug)]
struct QuotaReached;

impl fmt::Display for QuotaReached {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("download quota reached")
    }
}

impl Error for QuotaReached {}

pub fn is_quota_error(error: &io::Error) -> bool {
    let mut inner = error.get_ref().map(|cause| cause as &dyn Error);
    while let Some(cause) = inner {
        if cause.is::<QuotaReached>() {
            return true;
        }
        inner = if let Some(error) = cause.downcast_ref::<io::Error>() {
            error.get_ref().map(|cause| cause as &dyn Error)
        } else {
            cause.source()
        };
    }
    false
}

/// All body reads pass through the same aggregate limiter. A prefetched byte
/// passes through accounting once, even if its original stream is reused.
pub(super) struct MeteredResponse<'a> {
    input: radiance_http::Response,
    stop: &'a AtomicBool,
    control: &'a ConnectionControl,
    framed_remaining: Option<u64>,
    prefetched: Option<u8>,
    eof: bool,
}

impl<'a> MeteredResponse<'a> {
    pub(super) fn new(
        input: radiance_http::Response,
        stop: &'a AtomicBool,
        control: &'a ConnectionControl,
    ) -> Self {
        Self {
            framed_remaining: input.framed_length(),
            input,
            stop,
            control,
            prefetched: None,
            eof: false,
        }
    }

    pub(super) fn total(&self) -> Option<u64> {
        self.input.total()
    }

    pub(super) fn last_modified(&self) -> Option<std::time::SystemTime> {
        self.input.last_modified()
    }

    pub(super) fn strong_etag(&self) -> Option<&str> {
        self.input.strong_etag()
    }

    pub(super) fn is_at_framed_end(&self) -> bool {
        self.eof || self.framed_remaining == Some(0)
    }

    pub(super) fn verify_body_start(&mut self) -> io::Result<()> {
        let mut first = [0];
        if self.read(&mut first)? == 1 {
            self.prefetched = Some(first[0]);
        } else if self.total().is_some_and(|total| total > 0) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "HTTP response body ended before its first byte",
            ));
        }
        Ok(())
    }
}

impl Read for MeteredResponse<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_stop(self.stop)?;
        if buffer.is_empty() {
            return Ok(0);
        }
        if let Some(byte) = self.prefetched.take() {
            buffer[0] = byte;
            return Ok(1);
        }
        if self.eof {
            return Ok(0);
        }
        let at_expected_end = self.framed_remaining == Some(0);
        let count = if at_expected_end {
            // Keep the normal overrun check whenever there is credit for it.
            1
        } else {
            buffer.len().min(
                self.framed_remaining
                    .unwrap_or(u64::MAX)
                    .min(usize::MAX as u64) as usize,
            )
        };
        let reservation = match self.control.reserve(count, self.stop) {
            // A validated transport Content-Length already delimits this body.
            // Content-Range alone is not framing and never enters this branch.
            Err(error) if at_expected_end && is_quota_error(&error) => return Ok(0),
            other => other?,
        };
        let result = self.input.read(&mut buffer[..reservation.size as usize]);
        if let Ok(bytes) = result {
            reservation.finish(bytes as u64);
            if let Some(remaining) = &mut self.framed_remaining {
                *remaining = remaining.saturating_sub(bytes as u64);
            }
            self.eof = bytes == 0;
        } else {
            reservation.finish(u64::from(self.input.take_discarded_overrun()));
            // Report the user's pause rather than a coincident transport error.
            check_stop(self.stop)?;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};

    #[test]
    fn quota_reservations_aggregate_and_return_unused_budget() {
        let control = ConnectionControl::default();
        control.configure(ConnectionLimits {
            quota_bytes: Some(10),
            warn: true,
            ..Default::default()
        });
        let stop = AtomicBool::new(false);
        let first = control.reserve(6, &stop).unwrap();
        let second = control.clone();
        let next = second.reserve(6, &stop).unwrap();
        assert_eq!(next.size, 3);
        assert!(control.quota_snapshot().is_none());
        first.finish(5);
        next.finish(3);
        assert!(control.take_warning().is_none());
        let before_warning = control.reserve(6, &stop).unwrap();
        assert_eq!(before_warning.size, 1);
        before_warning.finish(1);
        assert_eq!(
            control.take_warning(),
            Some(QuotaEvent { used: 9, limit: 10 })
        );
        let tail = control.reserve(6, &stop).unwrap();
        assert_eq!(tail.size, 1);
        tail.finish(1);
        assert!(control.take_warning().is_none());
        assert_eq!(control.quota_snapshot().unwrap().bytes, 10);
        let error = control.reserve(1, &stop).err().unwrap();
        assert!(is_quota_error(&io::Error::other(error)));
    }

    #[test]
    fn quota_pauses_at_the_durable_offset_and_allows_exact_limit_completion() {
        use crate::{
            ConnectionLimit, TransferOptions, TransferUpdate, download_with_options,
            resolve_destination, resume,
        };
        use std::{
            fs,
            io::Write,
            net::{TcpListener, TcpStream},
            os::unix::fs::DirBuilderExt,
            path::PathBuf,
        };

        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = Fixture(
            std::env::temp_dir().join(format!("radiance-quota-fixture-{}", std::process::id())),
        );
        fs::DirBuilder::new().mode(0o700).create(&root.0).unwrap();
        let profile = resume::Profile::open(&root.0.join("state")).unwrap();
        let path = root.0.join("quota.txt");
        let journal = profile.journal(0x8050);
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}/quota.txt", server.local_addr().unwrap());
        let accept = || {
            let until = Instant::now() + Duration::from_secs(8);
            loop {
                match server.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("quota fixture: {error}"),
                }
            }
        };
        fn request(stream: &mut TcpStream) -> String {
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
                assert!(request.len() < 8192);
            }
            String::from_utf8(request).unwrap().to_ascii_lowercase()
        }
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut full = accept();
                assert!(!request(&mut full).contains("\r\nrange:"));
                full.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"quota-test\"\r\nConnection: close\r\n\r\nabcdefghij").unwrap();

                let mut remaining = accept();
                let header = request(&mut remaining);
                assert!(header.contains("\r\nrange: bytes=5-\r\n"));
                remaining.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"quota-test\"\r\nConnection: close\r\n\r\nfghij").unwrap();
            });
            let options = TransferOptions {
                limit: ConnectionLimit::SINGLE,
                ..Default::default()
            };
            let first_window = ConnectionLimits {
                quota_bytes: Some(5),
                warn: true,
                ..Default::default()
            };
            options.connection.configure(first_window);
            let stop = AtomicBool::new(false);
            let destination = resolve_destination(&url, path.to_str().unwrap()).unwrap();
            let mut warnings = Vec::new();
            let (_, result) = download_with_options(
                &url,
                destination,
                Some(&journal),
                &stop,
                &options,
                |notice| {
                    if let TransferUpdate::QuotaWarning(event) = notice {
                        warnings.push(event);
                    }
                },
            );
            assert!(is_quota_error(&result.unwrap_err()));
            assert_eq!(warnings, [QuotaEvent { used: 4, limit: 5 }]);
            assert!(!path.exists());
            assert_eq!(profile.recover().unwrap()[0].received, 5);
            // A fresh attempt at an exhausted quota must return without dialing.
            assert!(is_quota_error(
                &resume::continue_with_options(&journal, &stop, &options, |_| {}).unwrap_err()
            ));
            options.connection.configure(ConnectionLimits {
                quota_bytes: Some(10),
                ..first_window
            });
            assert_eq!(
                resume::continue_with_options(&journal, &stop, &options, |_| {}).unwrap(),
                10
            );
            assert_eq!(fs::read(&path).unwrap(), b"abcdefghij");
            assert_eq!(options.connection.quota_snapshot().unwrap().bytes, 10);
        });
    }

    #[test]
    fn renewal_starts_on_the_first_counted_byte() {
        let mut state = State::default();
        state.limits.quota_bytes = Some(10);
        state.limits.quota_period = Duration::from_secs(5);
        state.limits.warn = true;
        let now = SystemTime::UNIX_EPOCH;
        state.commit(now, 0);
        assert!(state.window.is_none());
        state.commit(now, 9);
        assert!(state.window.unwrap().warned);
        state.renew(now + Duration::from_secs(4));
        assert!(state.window.is_some());
        let later = now + Duration::from_secs(5);
        state.renew(later);
        assert!(state.window.is_none());
        state.commit(later, 1);
        assert_eq!(state.window.unwrap().started_at, later);
        assert_eq!(state.used(), 1);
        assert!(!state.window.unwrap().warned);
    }

    #[test]
    fn pace_is_shared_and_waits_are_cancellable() {
        let control = ConnectionControl::default();
        control.configure(ConnectionLimits {
            bytes_per_second: Some(1),
            // The first reader holds all quota until it settles, so the
            // cancellation assertion doesn't depend on real time advancing.
            quota_bytes: Some(1),
            ..Default::default()
        });
        let stop = AtomicBool::new(false);
        let first = control.reserve(10, &stop).unwrap();
        assert_eq!(first.size, 1);
        let mut state = control.state();
        let now = state.refilled;
        state.refill(now + Duration::from_millis(500));
        assert!(state.tokens < NANOS_PER_SECOND);
        state.refill(now + Duration::from_secs(2));
        assert_eq!(state.tokens, NANOS_PER_SECOND);
        // Set an empty bucket without any spare tokens, then verify stop while
        // another worker is blocked on the same shared credit.
        state.tokens = 0;
        state.refilled = Instant::now();
        drop(state);
        thread::scope(|scope| {
            let (ready, arrived) = mpsc::channel();
            let shared = control.clone();
            let stop_ref = &stop;
            scope.spawn(move || {
                let _ = ready.send(());
                assert_eq!(
                    shared.reserve(1, stop_ref).err().unwrap().kind(),
                    io::ErrorKind::ConnectionAborted,
                );
            });
            arrived.recv().unwrap();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        first.finish(1);
    }
}
