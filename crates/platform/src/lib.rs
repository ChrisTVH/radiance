//! Native integrations used by Radiance on Linux.
#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

mod linux;

pub use linux::{browser_storage, fs};

#[cfg(feature = "browser")]
pub use linux::browser;

#[cfg(feature = "desktop")]
pub use linux::{
    dirs, locale, process, proxy,
    session::{autostart, notifications, site_secrets, tray},
};
