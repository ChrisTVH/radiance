//! Browser policy, filtering and session coordination, independent of the desktop UI.
#![forbid(unsafe_code)]

#[cfg(feature = "blocking")]
mod blocking;
mod profiles;
mod search;
mod shortcuts;
pub use search::SearchEngine;
#[cfg(feature = "blocking")]
mod site;
#[cfg(feature = "blocking")]
pub use site::{page_hostname, same_site};
#[cfg(all(feature = "webkit", target_os = "linux"))]
mod session;

#[cfg(feature = "blocking")]
pub use blocking::{
    BlockingError, BlockingRules, FilterCatalog, FilterContentKey, FilterCoverage, FilterLanguage,
    PopupRules, PreparedUpdate, UpdateError,
};
pub use profiles::{
    Profile, ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode, ProfileStore, SessionProfile,
    UploadSelection,
};

pub use shortcuts::{ShortcutAction, ShortcutOverrides, ShortcutSet};

#[cfg(feature = "blocking")]
pub use profiles::{PIN_ICON_BYTES, PIN_ICON_SIZE, PinnedPage, PinnedStore, PinnedTab};

#[cfg(all(feature = "webkit", target_os = "linux"))]
pub use radiance_platform::browser::{
    Browser, BrowserError, BrowserSession, Download, PreparedFilter, SuspendedTab, gtk, webkit,
};
#[cfg(all(feature = "webkit", target_os = "linux"))]
pub use session::{
    apply_update, open_ephemeral, open_prepared_profile, open_profile, prepare_protection,
    prepare_protection_cached,
};

#[cfg(all(feature = "webkit", target_os = "linux"))]
pub use profiles::UploadHistoryJob;
