//! Browser-specific storage primitives and optional WebKitGTK integration.
#[cfg(all(feature = "browser-storage", feature = "desktop"))]
mod native_metadata;
#[cfg(all(feature = "browser-storage", feature = "desktop"))]
mod native_spool;
#[cfg(feature = "browser-storage")]
pub mod storage;
#[cfg(feature = "browser-storage")]
mod vault;

#[cfg(feature = "browser")]
pub mod webview;

#[cfg(feature = "offscreen")]
pub mod offscreen;

#[cfg(all(
    feature = "browser-storage",
    feature = "desktop",
    feature = "offscreen"
))]
pub mod source_bus;
