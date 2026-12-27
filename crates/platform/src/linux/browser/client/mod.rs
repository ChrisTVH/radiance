//! Native client geometry, keymap, display ownership, and process accounting.
mod display;
pub(super) mod geometry;
mod keymap;
pub use super::process_memory::{
    BrowserMemory, BrowserMemorySource, browser_memory, native_network_metadata_isolated,
};
pub use display::DisplaySocket;
pub use geometry::frame_size;
pub use keymap::{KeymapBackend, system_keymap};
