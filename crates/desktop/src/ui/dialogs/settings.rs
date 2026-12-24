//! Settings editor and responsive preferences pages.
mod appearance;
mod browser;
mod categories;
mod connection;
mod controls;
mod downloads;
mod general;
mod layout;
mod model;
mod notifications;
mod proxy;
mod scroll;

#[cfg(test)]
mod tests;

#[cfg(all(feature = "browser", target_os = "linux"))]
pub use browser::BrowserSecurityAction;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) use browser::BrowserSecurityState;
#[cfg(test)]
pub(crate) use browser::PROFILE_DEFAULT_SELECTOR;
pub use browser::ProfileAction;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub use browser::ShortcutEdit;
pub(crate) use browser::{PROFILE_EDITOR, PROFILE_SECTION, ProfileFeedback};
pub(super) use controls::focusable_button;
pub use layout::OPTIONS_SCROLL;
pub(crate) use layout::view;
pub(crate) use model::Autostart;
pub use model::{Concurrency, ConnectionField, Editor, Page};
pub(crate) use notifications::{SOUND_CHOICES, SOUND_EDITOR};
#[cfg(test)]
pub(super) use proxy::ProxySlot;
pub(crate) use proxy::USERNAME_FIELD as PROXY_USERNAME_FIELD;
pub use proxy::{ProxyAction, ProxyMode};
pub(crate) use scroll::{PROXY_SECTION, reveal_form, reveal_proxy, reveal_proxy_apply};
