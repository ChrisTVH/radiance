//! Desktop dialogs and their shared presentation helpers.

mod add_download;
mod controls;
pub(crate) mod credentials;
pub mod management;
pub(crate) mod marquee;
mod modal;
mod modal_background;
pub(crate) use modal_background::background;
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
pub(crate) mod text_context;
#[cfg(test)]
mod visual_audit;

use crate::ui::views::flat_scrollbar;
use controls::{ACTION_HEIGHT, checkbox, dialog_actions, dialog_button};
use modal::{modal, modal_panel, picker_modal};
use picker_icons::disclosure;

pub use add_download::URL_FIELD;
pub use add_download::add;
pub(crate) use add_download::{BATCH_LINK_FIELD, DESTINATION_FIELD};
pub(crate) use controls::flat_input;
pub use properties::properties;

pub(crate) fn editable_text<'a>(
    input: impl Into<iced::Element<'a, crate::app::Message>>,
    value: &str,
    catalog: &radiance_desktop::i18n::Catalog,
    colors: radiance_desktop::theme::Colors,
) -> iced::Element<'a, crate::app::Message> {
    text_context::text_context(
        input,
        value,
        catalog,
        colors,
        text_context::Access::Editable,
    )
}

/// Describe a normal editable field by its public label, never by its content.
pub(crate) fn described_input<'a>(
    input: iced::widget::TextInput<'a, crate::app::Message>,
    id: impl Into<iced::advanced::widget::Id>,
    name: &str,
    value: &str,
    catalog: &radiance_desktop::i18n::Catalog,
    colors: radiance_desktop::theme::Colors,
) -> iced::Element<'a, crate::app::Message> {
    use crate::ui::interaction::{Role, Semantic, describe};
    let id = id.into();
    describe(
        editable_text(input.id(id.clone()), value, catalog, colors),
        Semantic::new(id, Role::TextInput, name),
    )
}
