//! Settings editor and responsive preferences pages.
mod appearance;
mod categories;
mod connection;
mod controls;
mod downloads;
mod general;
mod layout;
mod model;
mod notifications;

#[cfg(test)]
mod tests;

pub(super) use controls::focusable_button;
pub use layout::OPTIONS_SCROLL;
pub(crate) use layout::view;
pub use model::{Concurrency, ConnectionField, Editor, Page};
