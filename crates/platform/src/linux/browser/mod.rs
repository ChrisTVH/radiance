//! Browser-specific storage primitives and optional WebKitGTK integration.
#[cfg(all(feature = "browser-storage", feature = "desktop"))]
mod native_metadata;
#[cfg(all(feature = "browser-storage", feature = "desktop"))]
mod native_spool;
#[cfg(feature = "browser-storage")]
pub mod storage;
#[cfg(feature = "browser-storage")]
mod vault;

#[cfg(feature = "browser-client")]
pub mod client;
#[cfg(any(feature = "browser", feature = "browser-client"))]
mod process_memory;
#[cfg(feature = "browser")]
pub mod webview;

#[cfg(feature = "offscreen")]
pub mod offscreen;

#[cfg(all(
    feature = "browser-storage",
    feature = "desktop",
    feature = "browser-client"
))]
pub mod source_bus;
