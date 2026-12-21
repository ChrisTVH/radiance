//! Desktop preferences and their versioned profile record.

mod model;
mod read;
mod write;

#[cfg(test)]
mod tests;

pub(crate) use model::{
    DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST, MAX_ACTIVE_DOWNLOADS,
    MAX_QUOTA_HOURS, MAX_QUOTA_MB, MAX_SPEED_LIMIT_KBPS,
};
pub use model::{HistoryLayout, Preferences, Rule};

const FILE_NAME: &str = "categories";
