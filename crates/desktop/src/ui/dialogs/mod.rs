//! Desktop dialogs and their shared presentation helpers.

mod add_download;
mod controls;
pub(crate) mod credentials;
pub mod management;
pub(crate) mod marquee;
mod modal;
pub mod picker;
pub(crate) mod picker_icons;
pub mod progress;
#[cfg(test)]
mod progress_perf;
mod properties;
pub(crate) mod schedule;
pub mod settings;
#[cfg(test)]
mod tests;

use crate::ui::views::flat_scrollbar;
use controls::{ACTION_HEIGHT, checkbox, dialog_actions, dialog_button};
use modal::{modal, modal_panel, modal_with_footer, picker_modal};

pub(crate) use add_download::BATCH_LINK_FIELD;
pub use add_download::URL_FIELD;
pub use add_download::add;
pub(crate) use controls::flat_input;
pub use properties::properties;
