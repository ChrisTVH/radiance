//! Browser-specific storage primitives and optional WebKitGTK integration.
#[cfg(feature = "browser-storage")]
pub mod storage;
#[cfg(feature = "browser-storage")]
mod vault;

#[cfg(feature = "browser")]
pub mod webview;

#[cfg(feature = "offscreen")]
pub mod offscreen;
