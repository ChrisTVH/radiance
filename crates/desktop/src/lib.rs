#![forbid(unsafe_code)]

pub mod i18n;
pub mod theme;
pub mod transfer;

pub use transfer::{
    ConnectionControl, ConnectionLimit, ConnectionLimits, ConnectionPhase, ConnectionProgress,
    Destination, MAX_CONNECTIONS, QuotaEvent, QuotaSnapshot, TransferOptions, TransferUpdate,
    download, download_recoverable, download_to, download_to_observed, download_with_limit,
    download_with_options, is_quota_error, resolve_destination, restart_download,
    restart_with_limit, restart_with_options, resume,
};
