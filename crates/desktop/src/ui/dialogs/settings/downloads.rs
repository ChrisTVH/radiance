use super::{
    Editor,
    controls::{focusable_button, heading, item},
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
use radiance_storage::StorageMode;

pub(super) fn downloads<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut form = column![
        heading(catalog.download_storage_mode.clone()),
        row![
            storage_choice(editor, StorageMode::Continuous, catalog, colors),
            storage_choice(editor, StorageMode::Parts, catalog, colors),
        ]
        .spacing(5)
        .wrap(),
        text(catalog.download_storage_hint.clone())
            .size(13)
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color(colors.muted)),
        hatched_rule(colors),
        heading(catalog.units.clone()),
        row![
            item(
                catalog.units_iec.clone(),
                editor.values.units == ByteUnits::Iec,
                Message::SettingsUnits(ByteUnits::Iec),
                colors,
            ),
            item(
                catalog.units_si.clone(),
                editor.values.units == ByteUnits::Si,
                Message::SettingsUnits(ByteUnits::Si),
                colors,
            ),
        ]
        .spacing(5)
        .wrap(),
        hatched_rule(colors),
        checkbox(
            catalog.remember_folder.clone(),
            editor.values.remember,
            Message::RememberFolder,
            colors
        ),
        hatched_rule(colors),
        checkbox(
            catalog.clipboard_autofill.clone(),
            editor.values.clipboard_autofill,
            Message::SettingsClipboardAutofill(!editor.values.clipboard_autofill),
            colors
        ),
        hatched_rule(colors),
        heading(catalog.download_user_agent.clone()),
        super::super::editable_text(
            flat_input(
                radiance_http::DEFAULT_USER_AGENT,
                &editor.values.user_agent,
                colors
            )
            .width(Length::Fill)
            .on_input(Message::SettingsUserAgent),
            &editor.values.user_agent,
            catalog,
            colors,
        ),
        text(catalog.download_user_agent_hint.clone())
            .size(13)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    if !editor.user_agent_valid {
        form = form.push(
            text(catalog.download_user_agent_invalid.clone())
                .size(14)
                .color(color(colors.error)),
        );
    }
    form = form.push(hatched_rule(colors)).push(checkbox(
        catalog.preserve_remote_modified.clone(),
        editor.values.preserve_remote_modified,
        Message::SettingsPreserveRemoteModified(!editor.values.preserve_remote_modified),
        colors,
    ));
    let directory = editor.values.partial_directory.as_deref();
    form = form
        .push(hatched_rule(colors))
        .push(heading(catalog.partial_directory.clone()))
        .push(super::super::marquee::ellipsized_label(
            directory.map_or_else(
                || catalog.partial_directory_default.to_string(),
                |path| path.to_string_lossy().into_owned(),
            ),
            14.0,
            22.0,
            None,
        ))
        .push(
            row![
                dialog_button(catalog.browse_folder.clone(), colors)
                    .on_press(Message::BrowsePartialDirectory),
                dialog_button(catalog.partial_directory_reset.clone(), colors)
                    .on_press_maybe(directory.map(|_| Message::SettingsResetPartialDirectory)),
            ]
            .spacing(8)
            .wrap(),
        )
        .push(
            text(catalog.partial_directory_hint.clone())
                .size(13)
                .color(color(colors.muted)),
        );
    form.into()
}

fn storage_choice(
    editor: &Editor,
    mode: StorageMode,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let label = match mode {
        StorageMode::Continuous => &catalog.download_storage_continuous,
        StorageMode::Parts => &catalog.download_storage_parts,
    };
    let action = Message::SettingsStorageMode(mode);
    focusable_button(
        item(
            label.clone(),
            editor.values.storage_mode == mode,
            action.clone(),
            colors,
        ),
        Some(action),
        colors,
    )
}
