//! Narrow Linux EGL initialization boundary for the private GPU compositor.
#![cfg(all(target_os = "linux", feature = "egl"))]
#![deny(unsafe_op_in_unsafe_fn)]

mod linux;
pub use linux::{Context, open};
