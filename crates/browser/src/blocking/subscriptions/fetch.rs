//! Conditional HTTP requests for public filter data.
use super::{
    FilterCatalog, ListState, PreparedUpdate, SOURCES, UpdateError,
    sources::{MAX_LIST_BYTES, Source},
};
use reqwest::{
    StatusCode,
    blocking::Client,
    header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED},
};
use std::{
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

impl FilterCatalog {
    /// Fetch expired subscriptions using an independent HTTPS-only client.
    /// Run on a worker thread. A failed source retains its last verified state;
    /// successful changes must be verified together before activation.
    pub fn prepare_update(&self, force: bool) -> Result<Option<PreparedUpdate>, UpdateError> {
        self.prepare_update_cancellable(force, &AtomicBool::new(false))
    }

    /// Stop between requests and before compilation when the browser is retired.
    pub fn prepare_update_cancellable(
        &self,
        force: bool,
        cancel: &AtomicBool,
    ) -> Result<Option<PreparedUpdate>, UpdateError> {
        let cancelled = || cancel.load(Ordering::Relaxed);
        if cancelled() {
            return Err(UpdateError::Cancelled);
        }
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
        self.prepare_with_cancel(now, force, cancelled, |source, previous| {
            fetch(&client, source, previous)
        })
    }
}

pub(super) fn fetch(
    client: &Client,
    source: &Source,
    previous: &ListState,
) -> Result<ListState, UpdateError> {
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
