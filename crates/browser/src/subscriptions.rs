//! Public filter subscription updates. This store never contains browsing data.

use crate::{BlockingError, BlockingRules, filters::convertible_line};
use adblock::lists::{ExpiresInterval, read_list_metadata};
use radiance_platform::{browser_storage, fs as native_fs};
use reqwest::{
    StatusCode,
    blocking::Client,
    header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED},
};
use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;
const DAY: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterLanguage {
    English,
    Spanish,
}

pub(super) struct Source {
    title: &'static str,
    url: &'static str,
    pub bundled: &'static str,
    regional: bool,
    update_after: u64,
}

impl Source {
    pub(super) fn enabled(&self, language: FilterLanguage) -> bool {
        !self.regional || language == FilterLanguage::Spanish
    }

    fn validate(&self, body: &str) -> Result<(), UpdateError> {
        let expected = format!("! Title: {}", self.title);
        if body.len() as u64 > MAX_LIST_BYTES
            || !body.starts_with("[Adblock Plus ")
            || !body.lines().take(32).any(|line| line.trim() == expected)
            // ABP conditionals must be resolved by the provider before compilation.
            // Ignoring directives would apply rules from both branches.
            || body.lines().any(|line| {
                let line = line.trim_start();
                ["!#include", "!#if", "!#else", "!#endif"].iter().any(|directive| line.starts_with(directive))
            })
            || body
                .lines()
                .filter(|line| {
                    let line = line.trim();
                    !line.is_empty() && !line.starts_with(['!', '[']) && convertible_line(line)
                })
                .take(100)
                .count()
                < 100
        {
            return Err(UpdateError::InvalidList(self.title));
        }
        Ok(())
    }
}

pub(super) const SOURCES: [Source; 3] = [
    Source {
        title: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        bundled: include_str!("../assets/easylist.txt"),
        regional: false,
        update_after: DAY * 4,
    },
    Source {
        title: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        bundled: include_str!("../assets/easyprivacy.txt"),
        regional: false,
        update_after: DAY * 4,
    },
    Source {
        title: "EasyList Spanish",
        url: "https://easylist-downloads.adblockplus.org/easylistspanish.txt",
        bundled: include_str!("../assets/easylistspanish.txt"),
        regional: true,
        update_after: DAY,
    },
];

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
            body: source.bundled.to_owned(),
            etag: None,
            modified: None,
            checked_at: None,
        }
    }

    fn due(&self, source: &Source, now: u64) -> bool {
        let interval = match read_list_metadata(&self.body).expires {
            Some(ExpiresInterval::Hours(hours)) => u64::from(hours) * 3600,
            Some(ExpiresInterval::Days(days)) => u64::from(days) * DAY,
            None => source.update_after,
        }
        .clamp(4 * 3600, 14 * DAY);
        self.checked_at
            .is_none_or(|checked| now < checked || now - checked >= interval)
    }
}

#[derive(Clone)]
pub struct FilterCatalog {
    path: PathBuf,
    language: FilterLanguage,
    lists: [ListState; SOURCES.len()],
    revision: Option<CacheRevision>,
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

impl PreparedUpdate {
    pub fn rules(&self) -> Option<&BlockingRules> {
        self.rules.as_ref()
    }
}

// Per-instance generation counters cannot detect an atomic replacement by
// another process or by a catalog opened for a different language.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheRevision {
    file: native_fs::FileIdentity,
    changed: (i64, i64),
}

impl CacheRevision {
    fn from_file(info: &fs::Metadata) -> io::Result<Self> {
        if !info.is_file() || native_fs::unix_mode(info) & 0o022 != 0 {
            return Err(io::Error::other("invalid filter cache file"));
        }
        Ok(Self {
            file: native_fs::FileIdentity::from_metadata(info),
            changed: native_fs::change_stamp(info),
        })
    }

    fn current(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(info) => Self::from_file(&info).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn check_cache_directory(path: &Path) -> io::Result<()> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_dir() || native_fs::unix_mode(&info) & 0o022 != 0 {
        return Err(io::Error::other(
            "filter cache directory is not application-controlled",
        ));
    }
    Ok(())
}

impl FilterCatalog {
    /// Read the last known good snapshot. Missing, corrupt or incompatible
    /// cache content falls back to the bundled lists without network access.
    pub fn load(cache_directory: &Path, language: FilterLanguage) -> Self {
        let path = cache_directory.join("subscriptions-v1.json");
        let revision = check_cache_directory(cache_directory)
            .ok()
            .and_then(|()| CacheRevision::current(&path).ok().flatten());
        let entries = revision.and_then(|revision| {
            let file = File::open(&path).ok()?;
            let info = file.metadata().ok()?;
            if CacheRevision::from_file(&info).ok()? != revision || info.len() > MAX_CACHE_BYTES {
                return None;
            }
            let mut bytes = Vec::new();
            file.take(MAX_CACHE_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_CACHE_BYTES {
                return None;
            }
            let lists: [ListState; SOURCES.len()] = serde_json::from_slice(&bytes).ok()?;
            SOURCES
                .iter()
                .zip(&lists)
                .all(|(source, state)| source.validate(&state.body).is_ok())
                .then_some(lists)
        });
        Self {
            path,
            language,
            lists: entries.unwrap_or_else(|| SOURCES.each_ref().map(ListState::bundled)),
            revision,
            generation: 0,
        }
    }

    pub fn initial_rules(&self) -> Result<BlockingRules, BlockingError> {
        self.compile(&self.lists)
            .or_else(|_| BlockingRules::bundled(self.language))
    }

    fn compile(&self, lists: &[ListState; SOURCES.len()]) -> Result<BlockingRules, BlockingError> {
        BlockingRules::compile(SOURCES.iter().zip(lists).filter_map(|(source, state)| {
            source.enabled(self.language).then_some(state.body.as_str())
        }))
    }

    /// Fetch expired subscriptions using an independent HTTPS-only client.
    /// Run on a worker thread. A failed refresh leaves the active rules and
    /// the persisted snapshot unchanged.
    pub fn prepare_update(&self, force: bool) -> Result<Option<PreparedUpdate>, UpdateError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if !force
            && !SOURCES
                .iter()
                .zip(&self.lists)
                .any(|(source, state)| source.enabled(self.language) && state.due(source, now))
        {
            return Ok(None);
        }
        let client = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(45))
            .user_agent("Radiance filter subscriptions")
            .build()
            .map_err(UpdateError::Request)?;
        self.prepare_with(now, force, |source, previous| {
            fetch(&client, source, previous)
        })
    }

    fn prepare_with(
        &self,
        now: u64,
        force: bool,
        mut fetch: impl FnMut(&Source, &ListState) -> Result<ListState, UpdateError>,
    ) -> Result<Option<PreparedUpdate>, UpdateError> {
        let mut candidate = self.lists.clone();
        let mut checked = false;
        let mut changed = false;
        for ((source, previous), next) in SOURCES.iter().zip(&self.lists).zip(&mut candidate) {
            if !source.enabled(self.language) || (!force && !previous.due(source, now)) {
                continue;
            }
            *next = fetch(source, previous)?;
            source.validate(&next.body)?;
            checked = true;
            changed |= next.body != previous.body;
            next.checked_at = Some(now);
        }
        if !checked {
            return Ok(None);
        }
        let rules = changed
            .then(|| self.compile(&candidate))
            .transpose()
            .map_err(UpdateError::Blocking)?;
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

    /// Persist a candidate after the caller has validated the native filter format.
    /// The platform coordinator calls this before swapping in the validated filter.
    pub fn commit_verified(&mut self, update: PreparedUpdate) -> Result<(), UpdateError> {
        self.check_update(&update)?;
        let parent = self.path.parent().ok_or_else(|| {
            UpdateError::Storage(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Filter cache has no parent",
            ))
        })?;
        native_fs::create_private_directories(parent).map_err(UpdateError::Storage)?;
        check_cache_directory(parent).map_err(UpdateError::Storage)?;
        let _lock = browser_storage::lock_private_file(&parent.join(".subscriptions-v1.lock"))
            .map_err(UpdateError::Storage)?;
        if CacheRevision::current(&self.path).map_err(UpdateError::Storage)? != self.revision {
            return Err(UpdateError::Stale);
        }
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(UpdateError::Storage)?;
        let bytes = serde_json::to_vec(&update.lists).map_err(UpdateError::Encoding)?;
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return Err(UpdateError::Storage(io::Error::new(
                io::ErrorKind::InvalidData,
                "Filter snapshot exceeds cache size limit",
            )));
        }
        file.write_all(&bytes).map_err(UpdateError::Storage)?;
        file.flush().map_err(UpdateError::Storage)?;
        file.as_file().sync_all().map_err(UpdateError::Storage)?;
        let published = file
            .persist(&self.path)
            .map_err(|error| UpdateError::Storage(error.error))?;
        self.revision = Some(
            CacheRevision::from_file(&published.metadata().map_err(UpdateError::Storage)?)
                .map_err(UpdateError::Storage)?,
        );
        self.lists = update.lists;
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }
}

fn fetch(client: &Client, source: &Source, previous: &ListState) -> Result<ListState, UpdateError> {
    let mut request = client.get(source.url);
    if let Some(etag) = &previous.etag {
        request = request.header(IF_NONE_MATCH, etag);
    }
    if let Some(modified) = &previous.modified {
        request = request.header(IF_MODIFIED_SINCE, modified);
    }
    let response = request.send().map_err(UpdateError::Request)?;
    if response.status() == StatusCode::NOT_MODIFIED
        && (previous.etag.is_some() || previous.modified.is_some())
    {
        return Ok(previous.clone());
    }
    if response.status() != StatusCode::OK {
        return Err(UpdateError::Status {
            list: source.title,
            status: response.status(),
        });
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_LIST_BYTES)
    {
        return Err(UpdateError::InvalidList(source.title));
    }
    let etag = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let modified = response
        .headers()
        .get(LAST_MODIFIED)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let mut bytes = Vec::new();
    response
        .take(MAX_LIST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(UpdateError::Storage)?;
    if bytes.len() as u64 > MAX_LIST_BYTES {
        return Err(UpdateError::InvalidList(source.title));
    }
    let body = String::from_utf8(bytes).map_err(|_| UpdateError::InvalidList(source.title))?;
    Ok(ListState {
        body,
        etag,
        modified,
        checked_at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regional_refresh_follows_language_and_expiry() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
        let mut titles = Vec::new();
        let update = catalog
            .prepare_with(100, false, |source, previous| {
                titles.push(source.title);
                Ok(previous.clone())
            })
            .unwrap()
            .unwrap();
        assert_eq!(titles, ["EasyList", "EasyPrivacy"]);
        assert!(update.rules().is_none());
        catalog.commit_verified(update).unwrap();

        let reload = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
        titles.clear();
        let update = reload
            .prepare_with(101, false, |source, previous| {
                titles.push(source.title);
                Ok(previous.clone())
            })
            .unwrap()
            .unwrap();
        assert_eq!(titles, ["EasyList Spanish"]);
        assert!(update.rules().is_none());
    }

    #[test]
    fn invalid_refresh_does_not_replace_cached_lists() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
        let update = catalog
            .prepare_with(1, true, |_, previous| Ok(previous.clone()))
            .unwrap()
            .unwrap();
        catalog.commit_verified(update).unwrap();
        let good = fs::read(&catalog.path).unwrap();
        let error = catalog.prepare_with(2, true, |_, previous| {
            let mut bad = previous.clone();
            bad.body = "<html>Service unavailable</html>".to_owned();
            Ok(bad)
        });
        assert!(matches!(error, Err(UpdateError::InvalidList(_))));
        assert_eq!(fs::read(&catalog.path).unwrap(), good);
    }
    #[test]
    fn independently_loaded_catalogs_cannot_overwrite_each_others_refresh() {
        let root = tempfile::tempdir().unwrap();
        let mut first = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
        let mut stale = FilterCatalog::load(root.path(), FilterLanguage::English);
        let update = |catalog: &FilterCatalog| {
            catalog
                .prepare_with(7, true, |_, previous| Ok(previous.clone()))
                .unwrap()
                .unwrap()
        };
        let older = update(&stale);
        first.commit_verified(update(&first)).unwrap();
        assert!(matches!(
            stale.commit_verified(older),
            Err(UpdateError::Stale)
        ));
        let restored = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
        assert!(
            restored
                .lists
                .iter()
                .all(|state| state.checked_at == Some(7))
        );
    }

    #[test]
    fn unusable_subscription_is_not_masked_by_other_valid_lists() {
        let source = &SOURCES[0];
        let mut body = format!("[Adblock Plus 2.0]\n! Title: {}\n", source.title);
        for i in 0..150 {
            body.push_str(&format!("||{i}.example^$redirect=noop.js\n"));
        }
        assert!(matches!(
            source.validate(&body),
            Err(UpdateError::InvalidList(_))
        ));
    }

    #[test]
    fn conditional_fetch_preserves_body_and_sends_no_browser_credentials() {
        use std::{
            io::{BufRead, BufReader},
            net::TcpListener,
            thread,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let source = Source {
            url: Box::leak(
                format!("http://{}/public.txt", listener.local_addr().unwrap()).into_boxed_str(),
            ),
            ..SOURCES[0]
        };
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut headers = String::new();
            for _ in 0..64 {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                headers.push_str(&line);
            }
            let headers = headers.to_ascii_lowercase();
            assert!(headers.contains("if-none-match: \"known\""));
            assert!(headers.contains("if-modified-since: mon, 21 dec 2026 00:00:00 gmt"));
            assert!(!headers.contains("\r\ncookie:"));
            assert!(!headers.contains("\r\nauthorization:"));
            write!(
                stream,
                "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let mut previous = ListState::bundled(&source);
        previous.etag = Some("\"known\"".to_owned());
        previous.modified = Some("Mon, 21 Dec 2026 00:00:00 GMT".to_owned());
        // Only the test client permits loopback HTTP; production requires HTTPS.
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let refreshed = fetch(&client, &source, &previous).unwrap();
        assert_eq!(refreshed.body, previous.body);
        assert_eq!(refreshed.etag, previous.etag);
        worker.join().unwrap();
    }
    #[test]
    fn unprocessed_conditionals_do_not_replace_verified_lists() {
        let source = &SOURCES[0];
        let mut body = source.bundled.to_owned();
        body.push_str("\n!#if env_example\n||ads.example^\n!#endif\n");
        assert!(matches!(
            source.validate(&body),
            Err(UpdateError::InvalidList("EasyList"))
        ));
    }
}
