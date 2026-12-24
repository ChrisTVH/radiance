//! Native integrations used by Radiance on Linux.
#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

mod linux;

#[cfg(feature = "browser-storage")]
pub use linux::browser::storage as browser_storage;
pub use linux::fs;

#[cfg(feature = "browser")]
pub use linux::browser::webview as browser;

#[cfg(feature = "locale")]
pub use linux::locale;

#[cfg(feature = "desktop")]
pub use linux::{
    dirs, process, proxy,
    session::{appearance, autostart, notifications, site_secrets, tray},
};

#[cfg(feature = "offscreen")]
pub use linux::browser::offscreen;
