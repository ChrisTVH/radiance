use super::{
    Editor,
    controls::{heading, item},
};
use crate::{
    app::Message,
    color,
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, dialog_button, flat_input},
    },
};
use iced::{
    Element, Length,
    widget::{column, row, text},
};
use radiance_desktop::{
    i18n::{ByteUnits, Catalog},
    theme::Colors,
};

pub(super) fn downloads<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut form = column![
        heading(catalog.units),
        row![
            item(
                catalog.units_iec,
                editor.values.units == ByteUnits::Iec,
                Message::SettingsUnits(ByteUnits::Iec),
                colors,
            ),
            item(
                catalog.units_si,
                editor.values.units == ByteUnits::Si,
                Message::SettingsUnits(ByteUnits::Si),
                colors,
            ),
        ]
        .spacing(5)
        .wrap(),
        hatched_rule(colors),
        checkbox(
            catalog.remember_folder,
            editor.values.remember,
            Message::RememberFolder,
            colors
        ),
        hatched_rule(colors),
        checkbox(
            catalog.clipboard_autofill,
            editor.values.clipboard_autofill,
            Message::SettingsClipboardAutofill(!editor.values.clipboard_autofill),
            colors
        ),
        hatched_rule(colors),
        heading(catalog.download_user_agent),
        super::super::editable_text(
            flat_input(
                radiance_http::DEFAULT_USER_AGENT,
                &editor.values.user_agent,
                colors
            )
            .width(Length::Fill)
            .on_input(Message::SettingsUserAgent),
            &editor.values.user_agent,
            super::super::menu_language(catalog),
            colors,
        ),
        text(catalog.download_user_agent_hint)
            .size(13)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    if !editor.user_agent_valid {
        form = form.push(
            text(catalog.download_user_agent_invalid)
                .size(14)
                .color(color(colors.error)),
        );
    }
    form = form.push(hatched_rule(colors)).push(checkbox(
        catalog.preserve_remote_modified,
        editor.values.preserve_remote_modified,
        Message::SettingsPreserveRemoteModified(!editor.values.preserve_remote_modified),
        colors,
    ));
    let directory = editor.values.partial_directory.as_deref();
    form = form
        .push(hatched_rule(colors))
        .push(heading(catalog.partial_directory))
        .push(super::super::marquee::ellipsized_label(
            directory.map_or_else(
                || catalog.partial_directory_default.to_owned(),
                |path| path.to_string_lossy().into_owned(),
            ),
            14.0,
            22.0,
            None,
        ))
        .push(
            row![
                dialog_button(catalog.browse_folder, colors)
                    .on_press(Message::BrowsePartialDirectory),
                dialog_button(catalog.partial_directory_reset, colors)
                    .on_press_maybe(directory.map(|_| Message::SettingsResetPartialDirectory)),
            ]
            .spacing(8)
            .wrap(),
        )
        .push(
            text(catalog.partial_directory_hint)
                .size(13)
                .color(color(colors.muted)),
        );
    form.into()
}
