//! Narrow Linux EGL initialization boundary for the private GPU compositor.
#![cfg(all(target_os = "linux", feature = "egl"))]
#![deny(unsafe_op_in_unsafe_fn)]

mod linux;
pub use linux::{Context, open};

mod export;
pub use export::{CanvasFence, Export, ExportBuffer, ExportDevice};
mod sync_file;
pub use sync_file::{FenceStatus, fence_status, fence_status as sync_file_status, wait_fence};

#[cfg(feature = "consumer-gles")]
pub mod consumer;
#[cfg(feature = "consumer-vulkan")]
pub mod vulkan_consumer;
