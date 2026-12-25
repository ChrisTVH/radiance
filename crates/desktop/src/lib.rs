#![forbid(unsafe_code)]

#[cfg(all(feature = "browser", target_os = "linux"))]
pub mod browser_bridge;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub mod browser_chrome;
pub use radiance_presentation::{i18n, theme};

const _: () = assert!(radiance_browser::ProfileColor::ALL.len() == i18n::PROFILE_COLOR_COUNT);
pub mod transfer;
pub mod upload;

pub use transfer::{
    ConnectionControl, ConnectionLimit, ConnectionLimits, ConnectionPhase, ConnectionProgress,
    Destination, MAX_CONNECTIONS, QuotaEvent, QuotaSnapshot, StorageMode, TransferOptions,
    TransferUpdate, download, download_recoverable, download_to, download_to_observed,
    download_with_limit, download_with_options, is_quota_error, resolve_destination,
    restart_download, restart_with_limit, restart_with_options, resume,
};
