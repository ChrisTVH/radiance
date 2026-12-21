use super::{
    Autostart, Editor,
    controls::{choice, heading, item},
};
use crate::{
    app::{Message, schedule_time::ClockFormat},
    color,
    ui::{components::hatched_rule, dialogs::checkbox},
};
use iced::{
    Element,
    widget::{column, container, row, text},
};
use radiance_desktop::{
    i18n::{Catalog, Language},
    theme::Colors,
};

pub(super) fn general<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let language = editor.values.language;
    let options = column![
        choice(
            catalog.system_language,
            language.is_none(),
            Message::SettingsLanguage(None),
            colors,
        ),
        choice(
            "English",
            language == Some(Language::English),
            Message::SettingsLanguage(Some(Language::English)),
            colors,
        ),
        choice(
            "Español",
            language == Some(Language::Spanish),
            Message::SettingsLanguage(Some(Language::Spanish)),
            colors,
        ),
    ]
    .spacing(3);
    let spanish = std::ptr::eq(catalog, Language::Spanish.catalog());
    let title = |en, es| if spanish { es } else { en };
    let layout = editor.values.history_layout;
    let columns = catalog
        .columns
        .iter()
        .enumerate()
        .skip(1)
        .map(|(index, label)| {
            checkbox(
                label,
                layout.column(index),
                Message::SettingsHistoryColumn(index, !layout.column(index)),
                colors,
            )
            .into()
        });
    let actions = crate::ui::views::toolbar_labels(catalog)
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            checkbox(
                label,
                layout.action(index),
                Message::SettingsToolbarAction(index, !layout.action(index)),
                colors,
            )
            .into()
        });
    let startup_message = |message| text(message).size(13).color(color(colors.muted));
    let mut startup = column![].spacing(5);
    if let Some(checked) = editor.autostart.checked() {
        startup = startup
            .push(checkbox(
                catalog.autostart_enabled,
                checked,
                Message::SettingsAutostart(!checked),
                colors,
            ))
            .push(startup_message(catalog.autostart_hint));
    } else {
        startup = startup.push(startup_message(catalog.autostart_unavailable));
    }
    if matches!(editor.autostart, Autostart::ChangeFailed(_)) {
        startup = startup.push(startup_message(catalog.autostart_change_failed));
    }
    column![
        heading(catalog.autostart_settings),
        startup,
        hatched_rule(colors),
        heading(catalog.language),
        container(options).max_width(295),
        hatched_rule(colors),
        heading(title("Clock format", "Formato del reloj")),
        row(ClockFormat::ALL.into_iter().map(|format| {
            let label = match format {
                ClockFormat::System => title("System", "Del sistema"),
                ClockFormat::H12 => title("12 hours", "12 horas"),
                ClockFormat::H24 => title("24 hours", "24 horas"),
            };
            item(
                label,
                editor.values.clock_format == format,
                Message::SettingsClockFormat(format),
                colors,
            )
            .into()
        }))
        .spacing(5)
        .wrap(),
        text(title(
            "Used for scheduled downloads. Does not change the scheduled time.",
            "Se usa en descargas programadas. No cambia la hora ya programada.",
        ))
        .size(13)
        .color(color(colors.muted)),
        hatched_rule(colors),
        heading(catalog.tray_settings),
        checkbox(
            catalog.tray_minimize_enabled,
            editor.values.minimize_to_tray,
            Message::SettingsMinimizeToTray(!editor.values.minimize_to_tray),
            colors,
        ),
        text(catalog.tray_fallback)
            .size(13)
            .color(color(colors.muted)),
    ]
    .push(hatched_rule(colors))
    .push(heading(title("History columns", "Columnas del historial")))
    .extend(columns)
    .push(hatched_rule(colors))
    .push(heading(title("Toolbar buttons", "Botones de la barra")))
    .extend(actions)
    .spacing(5)
    .into()
}
