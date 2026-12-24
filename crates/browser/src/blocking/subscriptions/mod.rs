//! Public filter subscription updates. This store never contains browsing data.
mod cache;
mod fetch;
mod preprocessor;
mod sources;
#[cfg(test)]
mod tests;

use super::rules::{BlockingError, BlockingRules};
use cache::CacheRevision;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
pub use sources::FilterLanguage;
use sources::{SOURCES, Source};
use std::{
    collections::hash_map::RandomState,
    error::Error,
    fmt,
    hash::{BuildHasher, Hash, Hasher},
    io,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
pub enum UpdateError {
    Request(reqwest::Error),
    Status {
        list: &'static str,
        status: StatusCode,
    },
    InvalidList(&'static str),
    Storage(io::Error),
    Encoding(serde_json::Error),
    Blocking(BlockingError),
    Stale,
    Cancelled,
    #[cfg(all(feature = "webkit", target_os = "linux"))]
    Native(crate::BrowserError),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request(error) => write!(f, "Filter update request failed: {error}"),
            Self::Status { list, status } => write!(f, "{list} returned HTTP {status}"),
            Self::InvalidList(list) => write!(f, "{list} returned an invalid filter list"),
            Self::Storage(error) => write!(f, "Could not store filter subscriptions: {error}"),
            Self::Encoding(error) => write!(f, "Could not encode filter subscriptions: {error}"),
            Self::Blocking(error) => fmt::Display::fmt(error, f),
            Self::Stale => f.write_str("A newer filter update is already active"),
            Self::Cancelled => f.write_str("Filter update cancelled"),
            #[cfg(all(feature = "webkit", target_os = "linux"))]
            Self::Native(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl Error for UpdateError {}

#[derive(Clone, Serialize, Deserialize)]
struct ListState {
    body: String,
    etag: Option<String>,
    modified: Option<String>,
    checked_at: Option<u64>,
}

impl ListState {
    fn bundled(source: &Source) -> Self {
        Self {
            body: source.bundled.unwrap_or_default().to_owned(),
            etag: None,
            modified: None,
            checked_at: None,
        }
    }

    fn is_missing(&self, source: &Source) -> bool {
        source.bundled.is_none()
            && self.body.is_empty()
            && self.etag.is_none()
            && self.modified.is_none()
            && self.checked_at.is_none()
    }

    fn seconds_until_refresh(&self, source: &Source, now: u64) -> u64 {
        if self.is_missing(source) {
            return 0;
        }
        self.checked_at
            .filter(|checked| *checked <= now)
            .map_or(0, |checked| {
                FilterCatalog::REFRESH_INTERVAL
                    .as_secs()
                    .saturating_sub(now - checked)
            })
    }

    fn due(&self, source: &Source, now: u64) -> bool {
        self.seconds_until_refresh(source, now) == 0
    }
}

/// Process-local identity of the enabled filter bodies, not their HTTP metadata.
/// The keyed hash is used for cache coherence only, never to validate remote data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterContentKey(u64);

/// Which enabled subscriptions supplied verified content. Avoid replacing a
/// working in-memory filter with an incomplete recovery after cache failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterCoverage(u64);

impl FilterCoverage {
    pub fn covers(self, previous: Self) -> bool {
        self.0 & previous.0 == previous.0
    }
}

fn lists_coverage(language: FilterLanguage, lists: &[ListState; SOURCES.len()]) -> FilterCoverage {
    FilterCoverage(
        SOURCES
            .iter()
            .zip(lists)
            .enumerate()
            .filter(|(_, (source, state))| source.enabled(language) && !state.is_missing(source))
            .fold(0, |mask, (index, _)| mask | (1u64 << index)),
    )
}

fn content_key<'a>(
    language: FilterLanguage,
    bodies: impl IntoIterator<Item = (usize, &'a str)>,
) -> FilterContentKey {
    static HASHER: OnceLock<RandomState> = OnceLock::new();
    let mut hash = HASHER.get_or_init(RandomState::new).build_hasher();
    (language == FilterLanguage::Spanish).hash(&mut hash);
    for (index, body) in bodies {
        index.hash(&mut hash);
        body.hash(&mut hash);
    }
    FilterContentKey(hash.finish())
}

fn lists_key(language: FilterLanguage, lists: &[ListState; SOURCES.len()]) -> FilterContentKey {
    content_key(
        language,
        SOURCES
            .iter()
            .zip(lists)
            .enumerate()
            .filter(|(_, (source, state))| source.enabled(language) && !state.is_missing(source))
            .map(|(index, (_, state))| (index, state.body.as_str())),
    )
}

#[derive(Clone)]
pub struct FilterCatalog {
    path: PathBuf,
    language: FilterLanguage,
    lists: [ListState; SOURCES.len()],
    revision: Option<CacheRevision>,
    loaded_snapshot: bool,
    generation: u64,
}

/// A staged refresh, not yet trusted by WebKit or committed to the disk cache.
pub struct PreparedUpdate {
    path: PathBuf,
    language: FilterLanguage,
    revision: Option<CacheRevision>,
    generation: u64,
    lists: [ListState; SOURCES.len()],
    rules: Option<BlockingRules>,
}

fn refresh_delay(
    language: FilterLanguage,
    lists: &[ListState; SOURCES.len()],
    now: u64,
) -> Duration {
    Duration::from_secs(
        SOURCES
            .iter()
            .zip(lists)
            .filter(|(source, _)| source.enabled(language))
            .map(|(source, state)| state.seconds_until_refresh(source, now))
            .min()
            .unwrap_or(FilterCatalog::REFRESH_INTERVAL.as_secs()),
    )
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl PreparedUpdate {
    pub fn refresh_delay(&self) -> Duration {
        refresh_delay(self.language, &self.lists, unix_now())
    }

    pub fn coverage(&self) -> FilterCoverage {
        lists_coverage(self.language, &self.lists)
    }

    pub fn content_key(&self) -> FilterContentKey {
        lists_key(self.language, &self.lists)
    }

    pub fn rules(&self) -> Option<&BlockingRules> {
        self.rules.as_ref()
    }
}

impl FilterCatalog {
    /// A conditional check every twelve hours, measured from persisted per-list
    /// verification timestamps. Unchanged bodies never trigger compilation.
    pub const REFRESH_INTERVAL: Duration = Duration::from_secs(12 * 3600);

    pub fn refresh_delay(&self) -> Duration {
        refresh_delay(self.language, &self.lists, unix_now())
    }

    pub fn coverage(&self) -> FilterCoverage {
        lists_coverage(self.language, &self.lists)
    }

    pub fn bundled_coverage(language: FilterLanguage) -> FilterCoverage {
        FilterCoverage(
            SOURCES
                .iter()
                .enumerate()
                .filter(|(_, source)| source.enabled(language) && source.bundled.is_some())
                .fold(0, |mask, (index, _)| mask | (1u64 << index)),
        )
    }

    pub fn initial_rules(&self) -> Result<BlockingRules, BlockingError> {
        self.cached_rules()
            .or_else(|_| BlockingRules::bundled(self.language))
    }

    pub fn content_key(&self) -> FilterContentKey {
        lists_key(self.language, &self.lists)
    }

    /// Whether the cache contained a validated snapshot, rather than an offline fallback.
    pub fn has_snapshot(&self) -> bool {
        self.loaded_snapshot
    }

    pub fn bundled_content_key(language: FilterLanguage) -> FilterContentKey {
        content_key(
            language,
            SOURCES
                .iter()
                .enumerate()
                .filter(|(_, source)| source.enabled(language))
                .filter_map(|(index, source)| source.bundled.map(|body| (index, body))),
        )
    }

    /// Compile exactly the loaded content. The caller may separately choose
    /// the bundled baseline without falsely marking this content as installed.
    pub fn cached_rules(&self) -> Result<BlockingRules, BlockingError> {
        self.compile(&self.lists)
    }

    fn compile(&self, lists: &[ListState; SOURCES.len()]) -> Result<BlockingRules, BlockingError> {
        let processed = SOURCES
            .iter()
            .zip(lists)
            .filter(|(source, state)| source.enabled(self.language) && !state.is_missing(source))
            .map(|(source, state)| source.body_for_compile(&state.body))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| BlockingError::Conversion)?;
        BlockingRules::compile(processed.iter().map(|body| body.as_ref()))
    }

    #[cfg(test)]
    fn prepare_with(
        &self,
        now: u64,
        force: bool,
        fetch: impl FnMut(&Source, &ListState) -> Result<ListState, UpdateError>,
    ) -> Result<Option<PreparedUpdate>, UpdateError> {
        self.prepare_with_cancel(now, force, || false, fetch)
    }

    fn prepare_with_cancel(
        &self,
        now: u64,
        force: bool,
        cancelled: impl Fn() -> bool,
        mut fetch: impl FnMut(&Source, &ListState) -> Result<ListState, UpdateError>,
    ) -> Result<Option<PreparedUpdate>, UpdateError> {
        if cancelled() {
            return Err(UpdateError::Cancelled);
        }
        let mut candidate = self.lists.clone();
        let mut checked = false;
        let mut changed = false;
        let mut first_failure = None;
        for ((source, previous), next) in SOURCES.iter().zip(&self.lists).zip(&mut candidate) {
            if cancelled() {
                return Err(UpdateError::Cancelled);
            }
            if !source.enabled(self.language) || (!force && !previous.due(source, now)) {
                continue;
            }
            let result = fetch(source, previous).and_then(|state| {
                if cancelled() {
                    return Err(UpdateError::Cancelled);
                }
                source.validate(&state.body)?;
                Ok(state)
            });
            match result {
                Ok(state) => *next = state,
                // Each failed source retains its last verified state (or
                // offline baseline). A provider outage must not prevent
                // independently successful sources from being verified together.
                Err(error) => {
                    first_failure.get_or_insert(error);
                    continue;
                }
            }
            checked = true;
            changed |= next.body != previous.body;
            next.checked_at = Some(now);
        }
        if cancelled() {
            return Err(UpdateError::Cancelled);
        }
        if !checked {
            return first_failure.map_or(Ok(None), Err);
        }
        let rules = changed
            .then(|| self.compile(&candidate))
            .transpose()
            .map_err(UpdateError::Blocking)?;
        if cancelled() {
            return Err(UpdateError::Cancelled);
        }
        Ok(Some(PreparedUpdate {
            path: self.path.clone(),
            language: self.language,
            revision: self.revision,
            generation: self.generation,
            lists: candidate,
            rules,
        }))
    }

    pub(crate) fn check_update(&self, update: &PreparedUpdate) -> Result<(), UpdateError> {
        if self.path != update.path
            || self.language != update.language
            || self.revision != update.revision
            || self.generation != update.generation
        {
            return Err(UpdateError::Stale);
        }
        Ok(())
    }
}
