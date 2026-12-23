//! Native implementations for Linux.

pub mod browser_storage;
pub mod fs;

#[cfg(feature = "browser")]
pub mod browser;

#[cfg(feature = "desktop")]
pub mod dirs;
#[cfg(feature = "desktop")]
pub mod locale;
#[cfg(feature = "desktop")]
pub mod process;
#[cfg(feature = "desktop")]
pub mod proxy;
#[cfg(feature = "desktop")]
pub(super) mod session;
