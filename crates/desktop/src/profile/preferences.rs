//! Desktop preferences and their versioned profile record.

mod model;
mod read;
mod shortcuts;
mod write;

#[cfg(test)]
mod tests;

pub use model::{BrowserMemoryMode, HistoryLayout, Preferences, Rule};
pub(crate) use model::{
    DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST, MAX_ACTIVE_DOWNLOADS,
    MAX_QUOTA_HOURS, MAX_QUOTA_MB, MAX_SPEED_LIMIT_KBPS,
};

const FILE_NAME: &str = "categories";
