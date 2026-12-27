//! Browser actions and validated, user-editable keyboard bindings.
//!
//! Shortcuts describe logical keys rather than platform scancodes. The desktop
//! intercepts them only in its focused browser surface, so the native child
//! receives an action, not an untrusted accelerator string.

mod action;
mod bindings;
mod chord;
mod overrides;

#[cfg(test)]
mod tests;

pub use action::ShortcutAction;
pub use bindings::ShortcutSet;
pub use overrides::ShortcutOverrides;
