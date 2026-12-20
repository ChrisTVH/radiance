#![forbid(unsafe_code)]

pub mod i18n;
pub mod theme;
pub mod transfer;

pub use transfer::{
    ConnectionLimit, ConnectionPhase, ConnectionProgress, Destination, MAX_CONNECTIONS,
    TransferOptions, TransferUpdate, download, download_recoverable, download_to,
    download_to_observed, download_with_limit, download_with_options, resolve_destination,
    restart_download, restart_with_limit, restart_with_options, resume,
};
