//! Official subscriptions, offline baseline, and validation of provider data.
use super::UpdateError;
use super::preprocessor;
use crate::blocking::rules::{BlockingError, BlockingRules, MAX_LINE_BYTES, convertible_line};
use std::borrow::Cow;

pub(super) const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterLanguage {
    English,
    Spanish,
}

pub(super) struct Source {
    pub(super) title: &'static str,
    pub(super) url: &'static str,
    pub(super) bundled: Option<&'static str>,
    pub(super) format: Format,
    pub(super) regional: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Format {
    Abp,
    Ubo,
}

impl Source {
    pub(super) fn enabled(&self, language: FilterLanguage) -> bool {
        !self.regional || language == FilterLanguage::Spanish
    }

    pub(super) fn body_for_compile<'a>(&self, body: &'a str) -> Result<Cow<'a, str>, UpdateError> {
        match self.format {
            Format::Abp => {
                // ABP provider files are already consolidated. Do not apply
                // both branches if a provider starts shipping raw directives.
                if body.lines().any(|line| line.trim_start().starts_with("!#")) {
                    return Err(UpdateError::InvalidList(self.title));
                }
                Ok(Cow::Borrowed(body))
            }
            Format::Ubo => preprocessor::resolve(body)
                .map(Cow::Owned)
                .map_err(|_| UpdateError::InvalidList(self.title)),
        }
    }

    pub(super) fn validate(&self, body: &str) -> Result<(), UpdateError> {
        let expected = format!("! Title: {}", self.title);
        let header = match self.format {
            Format::Abp => body.starts_with("[Adblock Plus "),
            // Official consolidated uAssets CDN lists omit the ABP header.
            Format::Ubo => body
                .lines()
                .next()
                .is_some_and(|line| line.trim() == expected),
        };
        if body.len() as u64 > MAX_LIST_BYTES
            || body.lines().any(|line| line.len() > MAX_LINE_BYTES)
            || !header
            || !body.lines().take(32).any(|line| line.trim() == expected)
        {
            return Err(UpdateError::InvalidList(self.title));
        }
        let processed = self.body_for_compile(body)?;
        if processed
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

// Keep the original three positions stable for subscriptions-v1 migration.
pub(super) const BUNDLED_SOURCE_COUNT: usize = 3;
pub(super) const SOURCES: [Source; 8] = [
    Source {
        title: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        bundled: Some(include_str!("../../../assets/easylist.txt")),
        format: Format::Abp,
        regional: false,
    },
    Source {
        title: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        bundled: Some(include_str!("../../../assets/easyprivacy.txt")),
        format: Format::Abp,
        regional: false,
    },
    Source {
        title: "EasyList Spanish",
        url: "https://easylist-downloads.adblockplus.org/easylistspanish.txt",
        bundled: Some(include_str!("../../../assets/easylistspanish.txt")),
        format: Format::Abp,
        regional: true,
    },
    // uBlock Origin's five default first-party lists, downloaded at runtime.
    // Source: https://github.com/gorhill/uBlock/blob/master/assets/assets.json
    // Their GPL-3.0 data files are not embedded in the Apache-2.0 executable.
    Source {
        title: "uBlock filters",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssetsCDN/main/filters/filters.min.txt",
        bundled: None,
        format: Format::Ubo,
        regional: false,
    },
    Source {
        title: "uBlock filters – Badware risks",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssetsCDN/main/filters/badware.min.txt",
        bundled: None,
        format: Format::Ubo,
        regional: false,
    },
    Source {
        title: "uBlock filters – Privacy",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssetsCDN/main/filters/privacy.min.txt",
        bundled: None,
        format: Format::Ubo,
        regional: false,
    },
    Source {
        title: "uBlock filters – Unbreak",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssetsCDN/main/filters/unbreak.min.txt",
        bundled: None,
        format: Format::Ubo,
        regional: false,
    },
    Source {
        title: "uBlock filters – Quick fixes",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssetsCDN/main/filters/quick-fixes.min.txt",
        bundled: None,
        format: Format::Ubo,
        regional: false,
    },
];

impl BlockingRules {
    /// Offline defaults; no website or subscription request is made on startup.
    pub fn bundled(language: FilterLanguage) -> Result<Self, BlockingError> {
        Self::compile(
            SOURCES
                .iter()
                .filter(|source| source.enabled(language))
                .filter_map(|source| source.bundled),
        )
    }
}
