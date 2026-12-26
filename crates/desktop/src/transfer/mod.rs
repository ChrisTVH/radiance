mod control;
mod parallel;
mod parts;
mod profile;
pub mod resume;
pub use radiance_storage::StorageMode;

use control::MeteredResponse;
pub use control::{ConnectionControl, ConnectionLimits, QuotaEvent, QuotaSnapshot, is_quota_error};

use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, atomic::AtomicBool},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Destination(DestinationKind);

#[derive(Clone, Debug, Eq, PartialEq)]
enum DestinationKind {
    File(PathBuf),
    Folder {
        path: PathBuf,
        fallback: String,
        unique_name: bool,
    },
}

impl Destination {
    pub fn preview(&self) -> PathBuf {
        match &self.0 {
            DestinationKind::File(path) => path.clone(),
            DestinationKind::Folder { path, fallback, .. } => path.join(fallback),
        }
    }

    /// Change only the fallback for a directory destination. A filename in
    /// the actual download response still takes priority over this hint.
    pub fn with_filename_hint(mut self, filename: &str) -> Self {
        if let DestinationKind::Folder { fallback, .. } = &mut self.0
            && !filename.is_empty()
            && filename.len() <= 255
            && filename.trim() == filename
            && !filename.starts_with('.')
            && !filename
                .chars()
                .any(|ch| ch.is_control() || ch == '/' || ch == '\\')
        {
            *fallback = filename.to_owned();
        }
        self
    }

    /// Use the first unoccupied automatic name for recurring folder downloads.
    /// Explicit file destinations and the final no-overwrite check are unchanged.
    pub fn with_unique_name(mut self) -> Self {
        if let DestinationKind::Folder { unique_name, .. } = &mut self.0 {
            *unique_name = true;
        }
        self
    }

    pub fn explicit_file(&self) -> Option<&Path> {
        match &self.0 {
            DestinationKind::File(path) => Some(path),
            DestinationKind::Folder { .. } => None,
        }
    }
}

/// An existing directory uses an automatic name; an explicit path takes precedence.
pub fn resolve_destination(url: &str, destination: &str) -> Option<Destination> {
    let fallback = radiance_http::suggested_filename(url.trim()).ok()?;
    resolve_named_destination(&fallback, destination)
}

/// Resolve an already authorized native response filename without a URL or a
/// network probe. The chosen file remains subject to exclusive publication.
pub fn resolve_named_destination(fallback: &str, destination: &str) -> Option<Destination> {
    if fallback.is_empty()
        || fallback.len() > 255
        || fallback.starts_with('.')
        || fallback
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return None;
    }
    let path = Path::new(destination);
    if !path.is_absolute() || destination.contains('\0') {
        return None;
    }
    if path.is_dir() {
        return Some(Destination(DestinationKind::Folder {
            path: path.to_owned(),
            fallback: fallback.to_owned(),
            unique_name: false,
        }));
    }
    let last = destination.rsplit('/').next()?;
    if matches!(last, "" | "." | "..") || path.file_name().is_none() {
        return None;
    }
    Some(Destination(DestinationKind::File(path.to_owned())))
}

// Recurring downloads may start together before either target is published.
// The guard coordinates live attempts; storage still publishes without
// overwriting, including when a different process creates the destination.
static LIVE_NAMES: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

struct NameReservation(PathBuf);

impl NameReservation {
    fn acquire(path: PathBuf) -> Option<Self> {
        let inserted = LIVE_NAMES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.clone());
        if inserted { Some(Self(path)) } else { None }
    }
}

impl Drop for NameReservation {
    fn drop(&mut self) {
        LIVE_NAMES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn available_name(folder: &Path, filename: &str) -> io::Result<(PathBuf, NameReservation)> {
    const MAX_NAME_BYTES: usize = 255;
    fn fit(value: &str, bytes: usize) -> &str {
        &value[..value.floor_char_boundary(bytes)]
    }
    let directory = folder.canonicalize()?;
    let file = Path::new(filename);
    let stem = file
        .file_stem()
        .and_then(|text| text.to_str())
        .unwrap_or(filename);
    let extension = file
        .extension()
        .and_then(|text| text.to_str())
        .filter(|text| !text.is_empty());
    let stem_minimum = stem.chars().next().map_or(0, char::len_utf8);
    for number in 1..=1000 {
        let candidate = if number == 1 {
            folder.join(filename)
        } else {
            let suffix = format!(" ({number})");
            let budget = MAX_NAME_BYTES - suffix.len();
            let extension = extension
                .map(|ext| fit(ext, budget - stem_minimum - 1))
                .filter(|ext| !ext.is_empty());
            let stem_budget = budget - extension.map_or(0, |ext| ext.len() + 1);
            let stem = fit(stem, stem_budget);
            if let Some(ext) = extension {
                folder.join(format!("{stem}{suffix}.{ext}"))
            } else {
                folder.join(format!("{stem}{suffix}"))
            }
        };
        let Some(reservation) = NameReservation::acquire(
            directory.join(candidate.file_name().expect("validated filename")),
        ) else {
            continue;
        };
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((candidate, reservation));
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "automatic download names are already occupied",
    ))
}

pub const MAX_CONNECTIONS: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionLimit(u8);

impl ConnectionLimit {
    pub const SINGLE: Self = Self(1);
    pub const OPTIONS: [Self; 7] = [
        Self(1),
        Self(2),
        Self(4),
        Self(8),
        Self(16),
        Self(24),
        Self(32),
    ];

    pub const fn new(value: u8) -> Option<Self> {
        match value {
            1 | 2 | 4 | 8 | 16 | 24 | 32 => Some(Self(value)),
            _ => None,
        }
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    /// Reduce pressure only after a retryable interruption; HTTP rate-limit
    /// responses never enter this retry path.
    pub fn after_failures(self, failures: u8) -> Self {
        let ceiling = match failures {
            0 => return self,
            1 => (self.0 / 2).min(8),
            2 => (self.0 / 4).min(2),
            _ => 1,
        };
        Self::OPTIONS
            .into_iter()
            .rev()
            .find(|limit| limit.0 <= ceiling)
            .unwrap_or(Self::SINGLE)
    }
}

impl Default for ConnectionLimit {
    fn default() -> Self {
        Self(4)
    }
}

impl std::fmt::Display for ConnectionLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Exact, ephemeral URL binding of a UI-approved credential.
#[derive(Clone)]
pub struct CredentialSource(String);

impl CredentialSource {
    pub fn new(url: String) -> Self {
        Self(url)
    }

    fn matches(&self, url: &str) -> bool {
        self.0 == url
    }
}

impl std::fmt::Debug for CredentialSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CredentialSource([redacted])")
    }
}

/// The authenticated checkpoint no longer matches the URL bound to a
/// previously approved credential. Explicit reauthorization is required.
#[derive(Debug)]
pub struct CredentialSourceChanged;

impl std::fmt::Display for CredentialSourceChanged {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("resume credential source changed")
    }
}

impl std::error::Error for CredentialSourceChanged {}

/// HTTP and concurrency settings captured once for a transfer attempt.
#[derive(Clone, Debug, Default)]
pub struct TransferOptions {
    pub limit: ConnectionLimit,
    /// A fresh independent GET; never enroll its URL as a resumable source.
    pub single_attempt: bool,
    pub user_agent: radiance_http::UserAgent,
    /// Validated routing policy shared by every request in this attempt.
    pub proxy: radiance_http::ProxyPolicy,
    /// User-approved HTTPS Basic credentials, scoped by the HTTP client.
    pub credentials: Option<radiance_http::SiteCredentials>,
    pub credential_source: Option<CredentialSource>,
    pub browser_context: Option<radiance_http::BrowserRequestContext>,
    /// Provenance supplied by the source store before admitting a transfer.
    /// An existing protected journal always overrides this request flag.
    pub protected_source: bool,
    pub connection: ConnectionControl,
    /// Storage for newly allocated partial files; current checkpoints never move.
    pub partial_directory: Option<PathBuf>,
    /// Physical layout of new resumable checkpoints. Existing layouts come from storage.
    pub storage_mode: StorageMode,
    pub preserve_remote_modified: bool,
}

impl TransferOptions {
    pub(crate) fn protected_journal(&self, journal: &Path) -> io::Result<bool> {
        let persisted = resume::Profile::protected_journal(journal).map_err(protection_failure)?;
        Ok(self.protected_source || self.browser_context.is_some() || persisted)
    }
}

/// Freeze provenance before any restart can remove a prior checkpoint.
struct JournalTarget<'a> {
    path: &'a Path,
    protected: bool,
    prepared: Option<radiance_storage::PreparedCheckpoint>,
    restarting: bool,
    storage_mode: StorageMode,
}

impl<'a> JournalTarget<'a> {
    fn select(path: Option<&'a Path>, options: &TransferOptions) -> io::Result<Option<Self>> {
        path.map(|path| {
            Ok(Self {
                path,
                protected: options.protected_journal(path)?,
                prepared: None,
                restarting: false,
                storage_mode: options.storage_mode,
            })
        })
        .transpose()
    }

    fn authenticate_previous(&self) -> io::Result<bool> {
        if self.protected {
            radiance_storage::authenticate_protected_checkpoint(self.path)
                .map_err(protection_failure)
        } else {
            Ok(false)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionProgress {
    pub index: u8,
    pub start: u64,
    /// Exclusive end of the assigned range.
    pub end: u64,
    /// Bytes received within this range.
    pub received: u64,
    pub phase: ConnectionPhase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionPhase {
    Receiving,
    Buffered,
    Saved,
    Failed,
}

pub enum TransferUpdate<'a> {
    Destination(&'a Path),
    /// An authenticated protected checkpoint's URL, for ephemeral credential binding.
    AuthenticatedSource(&'a str),
    Recoverable,
    /// The live journal stores independent physical parts.
    PhysicalParts,
    /// All data has been admitted; local file publication is underway.
    Assembling,
    /// The next retained partial has no usable strong validator for the requested URL.
    MissingResumeValidator,
    Connections(u8),
    ConnectionProgress(ConnectionProgress),
    NetworkProgress(u64),
    QuotaWarning(QuotaEvent),
    /// The explicitly supplied URL now backs this verified checkpoint.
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
    /// Aggregate durable bytes (a contiguous offset for continuous checkpoints).
    Checkpoint {
        received: u64,
    },
    RetainedPartial(&'a Path),
    Progress {
        received: u64,
        total: Option<u64>,
    },
}

/// Run one blocking transfer. Callers must not run this on the UI thread.
pub fn download(url: &str, destination: &Path) -> io::Result<u64> {
    download_to(
        url,
        Destination(DestinationKind::File(destination.to_owned())),
    )
    .1
}

/// Return the actual path chosen for the transfer, including on publication failure.
pub fn download_to(url: &str, destination: Destination) -> (PathBuf, io::Result<u64>) {
    download_to_observed(url, destination, |_| {})
}

pub fn download_to_observed(
    url: &str,
    destination: Destination,
    notify: impl FnMut(TransferUpdate<'_>),
) -> (PathBuf, io::Result<u64>) {
    download_recoverable(url, destination, None, &AtomicBool::new(false), notify)
}

pub fn download_recoverable(
    url: &str,
    destination: Destination,
    journal: Option<&Path>,
    stop: &AtomicBool,
    notify: impl FnMut(TransferUpdate<'_>),
) -> (PathBuf, io::Result<u64>) {
    download_with_limit(
        url,
        destination,
        journal,
        stop,
        ConnectionLimit::default(),
        notify,
    )
}

pub fn download_with_limit(
    url: &str,
    destination: Destination,
    journal: Option<&Path>,
    stop: &AtomicBool,
    limit: ConnectionLimit,
    notify: impl FnMut(TransferUpdate<'_>),
) -> (PathBuf, io::Result<u64>) {
    download_with_options(
        url,
        destination,
        journal,
        stop,
        &TransferOptions {
            limit,
            ..TransferOptions::default()
        },
        notify,
    )
}

pub fn download_with_options(
    url: &str,
    destination: Destination,
    journal: Option<&Path>,
    stop: &AtomicBool,
    options: &TransferOptions,
    mut notify: impl FnMut(TransferUpdate<'_>),
) -> (PathBuf, io::Result<u64>) {
    if let Err(error) = resume::check_stop(stop).and_then(|()| options.connection.check_quota()) {
        return (destination.preview(), Err(error));
    }
    let journal = match JournalTarget::select(journal, options).and_then(|journal| {
        if let Some(target) = &journal
            && target.authenticate_previous()?
        {
            return Err(io::Error::other(
                "existing protected checkpoint requires recovery",
            ));
        }
        Ok(journal)
    }) {
        Ok(journal) => journal,
        Err(error) => return (destination.preview(), Err(error)),
    };
    let (path, source, _name_reservation) = match destination.0 {
        DestinationKind::File(path) => {
            let get = || open_response(url, stop, options);
            let create = || {
                radiance_storage::PartialFile::create_in(
                    &path,
                    options.partial_directory.as_deref(),
                )
            };
            // A credential retry must establish access before creating any
            // partial, not just before publishing the final file.
            let source = if !options.single_attempt && options.credentials.is_some() {
                get().and_then(|response| {
                    resume::check_stop(stop)?;
                    options.connection.check_quota()?;
                    create().map(|partial| (response, partial))
                })
            } else {
                create().and_then(|partial| get().map(|response| (response, partial)))
            };
            (path, source, None)
        }
        DestinationKind::Folder {
            path,
            fallback,
            unique_name,
        } => {
            let response = match open_response(url, stop, options) {
                Ok(response) => response,
                Err(error) => return (path.join(fallback), Err(error)),
            };
            let name = response.filename().unwrap_or(&fallback);
            let preferred = path.join(name);
            let (path, reservation) = if unique_name {
                match available_name(&path, name) {
                    Ok((path, reservation)) => (path, Some(reservation)),
                    Err(error) => return (preferred, Err(error)),
                }
            } else {
                (preferred, None)
            };
            let source = radiance_storage::PartialFile::create_in(
                &path,
                options.partial_directory.as_deref(),
            )
            .map(|partial| (response, partial));
            (path, source, reservation)
        }
    };
    notify(TransferUpdate::Destination(&path));
    let result = source.and_then(|(response, partial)| {
        let response = MeteredResponse::new(response, stop, &options.connection);
        copy_response(url, response, partial, journal, stop, options, &mut notify)
    });
    (path, result)
}

fn open_response(
    url: &str,
    stop: &AtomicBool,
    options: &TransferOptions,
) -> io::Result<radiance_http::Response> {
    resume::check_stop(stop)?;
    options.connection.check_quota()?;
    let result = if options.single_attempt {
        radiance_http::get_once(url, &options.user_agent, &options.proxy)
    } else {
        radiance_http::get_with_browser_context(
            url,
            &options.user_agent,
            options.credentials.as_ref(),
            &options.proxy,
            options.browser_context.as_ref(),
        )
    };
    resume::checked_response(result, stop)
}

/// Verify that a full response is readable before replacing any existing
/// partial. Reuse that response for the transfer or to validate parallel ranges.
pub fn restart_download(
    url: &str,
    path: &Path,
    journal: Option<&Path>,
    stop: &AtomicBool,
    discard_previous: impl FnOnce() -> io::Result<()>,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    restart_with_limit(
        url,
        path,
        journal,
        stop,
        ConnectionLimit::default(),
        discard_previous,
        notify,
    )
}

pub fn restart_with_limit(
    url: &str,
    path: &Path,
    journal: Option<&Path>,
    stop: &AtomicBool,
    limit: ConnectionLimit,
    discard_previous: impl FnOnce() -> io::Result<()>,
    notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    restart_with_options(
        url,
        path,
        journal,
        stop,
        &TransferOptions {
            limit,
            ..TransferOptions::default()
        },
        discard_previous,
        notify,
    )
}

pub fn restart_with_options(
    url: &str,
    path: &Path,
    journal: Option<&Path>,
    stop: &AtomicBool,
    options: &TransferOptions,
    discard_previous: impl FnOnce() -> io::Result<()>,
    mut notify: impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    if options.single_attempt {
        return Err(io::Error::other("single-attempt transfer cannot restart"));
    }
    resume::check_stop(stop)?;
    options.connection.check_quota()?;
    let journal = JournalTarget::select(journal, options)?;
    if let Some(target) = &journal {
        target.authenticate_previous()?;
    }
    let response = resume::checked_response(
        radiance_http::get_with_browser_context(
            url,
            &options.user_agent,
            options.credentials.as_ref(),
            &options.proxy,
            options.browser_context.as_ref(),
        ),
        stop,
    )?;
    let mut response = MeteredResponse::new(response, stop, &options.connection);
    let started = response.verify_body_start();
    emit_quota_warning(options, &mut notify);
    resume::check_stop(stop)?;
    started.map_err(|error| {
        if error.kind() == io::ErrorKind::InvalidData {
            source_error(radiance_http::Error::RequestInterrupted)
        } else {
            error
        }
    })?;
    let partial =
        radiance_storage::PartialFile::create_in(path, options.partial_directory.as_deref())?;
    resume::check_stop(stop)?;
    // Preserve existing partial data if reading the new body is already
    // prohibited. A fully prefetched one-byte (or empty) body needs no budget.
    if !response.is_at_framed_end() {
        options.connection.check_quota()?;
    }
    // Recheck protection immediately before destructive replacement. A
    // concurrent migration must not permit plaintext recovery afterward.
    let journal = journal
        .map(|mut target| {
            target.protected |= options.protected_journal(target.path)?;
            target.authenticate_previous()?;
            // A restart of an existing job retains its recorded physical mode.
            if let Some(mode) =
                radiance_storage::inspect_storage_mode(target.path, path, target.protected)?
            {
                target.storage_mode = mode;
            }
            target.restarting = true;
            if target.protected && response.strong_etag().is_some() && response.total().is_some() {
                // Obtain the replacement cipher while the previous partial
                // still exists. No wallet access is needed to enroll afterward.
                target.prepared = Some(
                    radiance_storage::PreparedCheckpoint::new(target.path)
                        .map_err(protection_failure)?,
                );
            }
            Ok::<_, io::Error>(target)
        })
        .transpose()?;
    resume::check_stop(stop)?;
    discard_previous()?;
    notify(TransferUpdate::Restarted);
    notify(TransferUpdate::Destination(path));
    copy_response(url, response, partial, journal, stop, options, &mut notify)
}

fn copy_response(
    url: &str,
    response: MeteredResponse<'_>,
    mut partial: radiance_storage::PartialFile,
    mut journal: Option<JournalTarget<'_>>,
    stop: &AtomicBool,
    options: &TransferOptions,
    notify: &mut impl FnMut(TransferUpdate<'_>),
) -> io::Result<u64> {
    resume::check_stop(stop)?;
    let total = response.total();
    let modified = response.last_modified();
    let strong_etag = response.strong_etag();
    let missing_resume_validator = strong_etag.is_none();
    if !options.single_attempt
        && let (Some(journal), Some(etag), Some(total)) = (journal.as_mut(), strong_etag, total)
    {
        // A replacement can acquire browser provenance between request
        // admission and enrollment. Never downgrade a captured protected mode.
        let persisted = options.protected_journal(journal.path)?;
        let mut part = if let Some(prepared) = journal.prepared.take() {
            partial
                .enroll_prepared_with_mode(
                    journal.path,
                    url,
                    etag,
                    total,
                    prepared,
                    journal.storage_mode,
                )
                .map_err(protection_failure)?
        } else if journal.protected || persisted {
            // A protected restart must never query a fresh key after discard.
            // Abort if another writer changed the mode after preflight.
            if journal.restarting {
                return Err(io::Error::other(
                    "checkpoint protection changed during restart",
                ));
            }
            partial
                .enroll_protected_with_mode(journal.path, url, etag, total, journal.storage_mode)
                .map_err(protection_failure)?
        } else {
            partial.enroll_with_mode(journal.path, url, etag, total, journal.storage_mode)?
        };
        if part.is_segmented() {
            notify(TransferUpdate::PhysicalParts);
        }
        notify(TransferUpdate::Recoverable);
        part.remember_remote_modified(modified)?;
        if part.is_segmented() {
            return parts::start(response, part, stop, options, notify);
        }
        return parallel::copy_eligible(response, part, stop, options, notify);
    }
    notify(TransferUpdate::Connections(1));
    notify(TransferUpdate::Progress { received: 0, total });
    let mut last: Option<std::time::Instant> = None;
    let copy = radiance_core::engine::copy_observed(response, &mut partial, total, |received| {
        emit_quota_warning(options, notify);
        // Always report the first successful write, even if the body finishes
        // before the first periodic sample.
        if last.is_none_or(|sample| sample.elapsed() >= std::time::Duration::from_millis(150)) {
            notify(TransferUpdate::Progress { received, total });
            last = Some(std::time::Instant::now());
        }
    });
    emit_quota_warning(options, notify);
    match copy.and_then(|received| {
        resume::check_stop(stop)?;
        if options.preserve_remote_modified
            && let Some(modified) = modified
        {
            partial.set_modified(modified)?;
        }
        partial.publish_in_place()?;
        Ok(received)
    }) {
        Ok(received) => Ok(received),
        Err(error) => {
            if let Some(journal) = journal
                && let Some(path) = partial.retain_unverified_for(journal.path)?
            {
                if missing_resume_validator {
                    notify(TransferUpdate::MissingResumeValidator);
                }
                notify(TransferUpdate::RetainedPartial(&path));
            }
            Err(error)
        }
    }
}

fn emit_quota_warning(options: &TransferOptions, notify: &mut impl FnMut(TransferUpdate<'_>)) {
    if let Some(event) = options.connection.take_warning() {
        notify(TransferUpdate::QuotaWarning(event));
    }
}

/// Protection failures are storage failures, even if the wallet's underlying
/// transport used a timeout or disconnected. They must not trigger an HTTP
/// retry or offer a new link as though a remote representation changed.
fn protection_failure(_error: io::Error) -> io::Error {
    io::Error::other("checkpoint protection could not be verified")
}

fn source_error(error: radiance_http::Error) -> io::Error {
    use io::ErrorKind;
    use radiance_http::Error;

    let kind = match error {
        Error::InvalidUrl => ErrorKind::InvalidInput,
        Error::RepresentationChanged => ErrorKind::InvalidData,
        Error::RequestInterrupted | Error::UnexpectedStatus(408 | 500 | 502 | 503 | 504) => {
            ErrorKind::ConnectionReset
        }
        Error::BasicAuthenticationRequired(_) => ErrorKind::PermissionDenied,
        Error::ClientSetup
        | Error::ProxyConfiguration
        | Error::MissingProxyCredentials
        | Error::RequestFailed
        | Error::RetryLater(_)
        | Error::UnexpectedStatus(_) => ErrorKind::NotConnected,
        Error::TimedOut => ErrorKind::TimedOut,
        Error::UnsupportedEncoding | Error::InvalidFraming => ErrorKind::NotConnected,
    };
    io::Error::new(kind, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_settings_have_exact_choices_and_backoff_never_increases_pressure() {
        assert_eq!(
            ConnectionLimit::OPTIONS.map(ConnectionLimit::get),
            [1, 2, 4, 8, 16, 24, 32]
        );
        for value in 0..=u8::MAX {
            assert_eq!(
                ConnectionLimit::new(value).is_some(),
                ConnectionLimit::OPTIONS
                    .iter()
                    .any(|limit| limit.get() == value)
            );
        }
        for limit in ConnectionLimit::OPTIONS {
            let sequence = [0, 1, 2, 3].map(|n| limit.after_failures(n).get());
            assert_eq!(sequence[0], limit.get());
            assert_eq!(sequence[3], 1);
            assert!(sequence.windows(2).all(|pair| pair[0] >= pair[1]));
        }
    }

    #[test]
    fn preserves_meaningful_http_error_categories() {
        assert_eq!(
            source_error(radiance_http::Error::InvalidUrl).kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            source_error(radiance_http::Error::TimedOut).kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            source_error(radiance_http::Error::UnexpectedStatus(404)).kind(),
            io::ErrorKind::NotConnected
        );
        for error in [
            radiance_http::Error::RequestInterrupted,
            radiance_http::Error::UnexpectedStatus(503),
        ] {
            assert_eq!(source_error(error).kind(), io::ErrorKind::ConnectionReset);
        }
        for error in [
            radiance_http::Error::RequestFailed,
            radiance_http::Error::RetryLater(503),
            radiance_http::Error::UnexpectedStatus(403),
        ] {
            assert_eq!(source_error(error).kind(), io::ErrorKind::NotConnected);
        }
    }
}
