//! Optional browser compositor selection, separate from the desktop renderer.
use crate::{
    app::Message,
    color,
    ui::interaction::{Role, Semantic, control},
};
use iced::{
    Element, Length, Pixels,
    widget::{column, container, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

use super::super::Editor;

const GPU_SECTION: &str = "radiance.browser-gpu.section";

pub(in crate::ui::dialogs::settings) fn view(
    editor: &Editor,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let enabled = editor.values.browser_gpu;
    let action = Message::SettingsBrowserGpu(!enabled);
    container(
        column![
            control(
                crate::ui::dialogs::controls::checkbox(
                    catalog.browser_gpu.clone(),
                    enabled,
                    action.clone(),
                    colors,
                ),
                Some(action),
                Semantic::new(
                    "settings.browser.gpu",
                    Role::CheckBox,
                    catalog.browser_gpu.as_ref()
                )
                .checked(enabled),
                colors,
            ),
            text(catalog.browser_gpu_hint.clone())
                .size(13)
                .line_height(Pixels(19.0))
                .color(color(colors.muted))
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
    .id(GPU_SECTION)
    .width(Length::Fill)
    .into()
}
