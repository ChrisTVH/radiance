//! Validate navigation requested by browser chrome without changing signed links.
use super::{Browser, BrowserError};
use url::Url;
use webkit6::prelude::*;

impl Browser {
    /// Only addresses supplied to the browser chrome are normalized here.
    /// WebKit handles page redirects, resources, cookies, and native navigation.
    pub fn navigate(&self, address: &str) -> Result<(), BrowserError> {
        let uri = navigation_uri(address).ok_or(BrowserError::InvalidAddress)?;
        self.view.load_uri(uri.as_str());
        Ok(())
    }
}

pub(super) fn navigation_uri(address: &str) -> Option<Url> {
    let url = Url::parse(address.trim()).ok()?;
    match url.scheme() {
        "http" | "https" if url.host().is_some() => Some(url),
        "about" if url.as_str() == "about:blank" => Some(url),
        _ => None,
    }
}
