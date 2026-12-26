use super::{
    Autostart, Editor,
    controls::{ResourceGroups, heading, item, resource_order},
};
use crate::{
    app::{Message, schedule_time::ClockFormat},
    color,
    ui::{
        components::hatched_rule,
        dialogs::checkbox,
        interaction::{Role, Semantic, control},
    },
};
use iced::{
    Element,
    widget::{column, row, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

pub(super) fn language_options(editor: &Editor, catalog: &Catalog) -> ResourceGroups {
    let mut languages = editor.available_languages.iter().collect::<Vec<_>>();
    languages.sort_by_cached_key(|language| {
        let id = language.id();
        let builtin = id.is_builtin();
        resource_order(id, builtin, language.display_name())
    });
    let mut options = ResourceGroups::new((
        catalog.system_language.clone(),
        editor.values.language.is_none(),
        Message::SettingsLanguage(None),
    ));
    for language in languages {
        let id = language.id();
        let builtin = id.is_builtin();
        options.push(
            (
                language.display_name().to_owned().into(),
                editor.values.language.as_ref() == Some(&id),
                Message::SettingsLanguage(Some(id)),
            ),
            builtin,
        );
    }
    options
}

pub(super) fn general<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
    width: f32,
) -> Element<'a, Message> {
    let layout = editor.values.history_layout;
    let columns = catalog
        .columns
        .iter()
        .enumerate()
        .skip(1)
        .map(|(index, label)| {
            let checked = layout.column(index);
            let action = Message::SettingsHistoryColumn(index, !checked);
            control(
                checkbox(label.clone(), checked, action.clone(), colors),
                Some(action),
                Semantic::new(
                    format!("settings.history-column.{index}"),
                    Role::CheckBox,
                    label.as_ref(),
                )
                .checked(checked),
                colors,
            )
        });
    let actions = crate::ui::views::toolbar_labels(catalog)
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            let checked = layout.action(index);
            let action = Message::SettingsToolbarAction(index, !checked);
            control(
                checkbox(label.clone(), checked, action.clone(), colors),
                Some(action),
                Semantic::new(
                    format!("settings.toolbar-action.{index}"),
                    Role::CheckBox,
                    label.as_ref(),
                )
                .checked(checked),
                colors,
            )
        });
    let startup_message = |message| text(message).size(13).color(color(colors.muted));
    let mut startup = column![].spacing(5);
    if let Some(checked) = editor.autostart.checked() {
        startup = startup
            .push(control(
                checkbox(
                    catalog.autostart_enabled.clone(),
                    checked,
                    Message::SettingsAutostart(!checked),
                    colors,
                ),
                Some(Message::SettingsAutostart(!checked)),
                Semantic::new(
                    "settings.autostart",
                    Role::CheckBox,
                    catalog.autostart_enabled.as_ref(),
                )
                .checked(checked),
                colors,
            ))
            .push(startup_message(catalog.autostart_hint.clone()));
    } else {
        startup = startup.push(startup_message(catalog.autostart_unavailable.clone()));
    }
    if matches!(editor.autostart, Autostart::ChangeFailed(_)) {
        startup = startup.push(startup_message(catalog.autostart_change_failed.clone()));
    }
    column![
        heading(catalog.autostart_settings.clone()),
        startup,
        hatched_rule(colors),
        heading(catalog.language.clone()),
        language_options(editor, catalog).view(width, colors),
        control(
            item(
                catalog.ui_settings_refresh_presentation.clone(),
                false,
                Message::RefreshPresentation,
                colors
            ),
            Some(Message::RefreshPresentation),
            Semantic::new(
                "settings.language.refresh",
                Role::Button,
                catalog.ui_settings_refresh_presentation.as_ref()
            ),
            colors,
        ),
        hatched_rule(colors),
        heading(catalog.ui_settings_clock_format.clone()),
        row(ClockFormat::ALL.into_iter().map(|format| {
            let label = match format {
                ClockFormat::System => catalog.system_language.clone(),
                ClockFormat::H12 => catalog.ui_settings_clock_12h.clone(),
                ClockFormat::H24 => catalog.ui_settings_clock_24h.clone(),
            };
            let selected = editor.values.clock_format == format;
            let action = Message::SettingsClockFormat(format);
            control(
                item(label.clone(), selected, action.clone(), colors),
                Some(action),
                Semantic::new(
                    format!("settings.clock-format.{}", format.id()),
                    Role::RadioButton,
                    label.as_ref(),
                )
                .checked(selected),
                colors,
            )
        }))
        .spacing(5)
        .wrap(),
        text(catalog.ui_settings_clock_hint.clone())
            .size(13)
            .color(color(colors.muted)),
        hatched_rule(colors),
        heading(catalog.tray_settings.clone()),
        control(
            checkbox(
                catalog.tray_minimize_enabled.clone(),
                editor.values.minimize_to_tray,
                Message::SettingsMinimizeToTray(!editor.values.minimize_to_tray),
                colors
            ),
            Some(Message::SettingsMinimizeToTray(
                !editor.values.minimize_to_tray
            )),
            Semantic::new(
                "settings.tray-minimize",
                Role::CheckBox,
                catalog.tray_minimize_enabled.as_ref()
            )
            .checked(editor.values.minimize_to_tray),
            colors,
        ),
        text(catalog.tray_fallback.clone())
            .size(13)
            .color(color(colors.muted)),
    ]
    .push(hatched_rule(colors))
    .push(heading(catalog.ui_settings_history_columns.clone()))
    .extend(columns)
    .push(hatched_rule(colors))
    .push(heading(catalog.ui_settings_toolbar_buttons.clone()))
    .extend(actions)
    .spacing(5)
    .into()
}
