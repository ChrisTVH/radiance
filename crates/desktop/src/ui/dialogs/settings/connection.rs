use super::{
    Concurrency, ConnectionField, Editor,
    controls::{heading, item, step_button},
    proxy,
};
use crate::{
    app::Message,
    color,
    profile::preferences::MAX_ACTIVE_DOWNLOADS,
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, flat_input},
    },
};
use iced::{
    Alignment, Element,
    widget::{column, row, text},
};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{Catalog, Language},
    theme::Colors,
};

pub(super) fn connection<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let info = |label: &'static str| text(label).size(13).color(color(colors.muted));
    let invalid = |label: &'static str| text(label).size(13).color(color(colors.error));
    let number = |field: ConnectionField, label: &'static str| {
        column![
            text(label).size(14),
            super::super::editable_text(
                flat_input("", &editor.connection_draft[field as usize], colors)
                    .width(150)
                    .on_input(move |value| Message::SettingsConnectionNumber(field, value)),
                &editor.connection_draft[field as usize],
                super::super::menu_language(catalog),
                colors,
            ),
        ]
        .spacing(3)
        .width(150)
    };
    let valid = |field: ConnectionField| {
        field
            .parse(&editor.connection_draft[field as usize])
            .is_some()
    };
    let mut limits = row![].spacing(5);
    for limit in ConnectionLimit::OPTIONS {
        limits = limits.push(
            item(
                limit.get().to_string(),
                editor.values.max_connections == limit,
                Message::SettingsConnections(limit),
                colors,
            )
            .width(42),
        );
    }
    let mut speed = column![
        heading(catalog.connection_speed),
        checkbox(
            catalog.connection_speed_enabled,
            editor.values.speed_limit_enabled,
            Message::SettingsSpeedLimitEnabled(!editor.values.speed_limit_enabled),
            colors,
        ),
        number(ConnectionField::Speed, catalog.connection_speed_value),
        info(catalog.connection_speed_hint),
    ]
    .spacing(6);
    if !valid(ConnectionField::Speed) {
        speed = speed.push(invalid(catalog.connection_speed_invalid));
    }

    let mut quota = column![
        heading(catalog.connection_quota),
        checkbox(
            catalog.connection_quota_enabled,
            editor.values.quota_enabled,
            Message::SettingsQuotaEnabled(!editor.values.quota_enabled),
            colors,
        ),
        row![
            number(ConnectionField::QuotaAmount, catalog.connection_quota_value),
            number(ConnectionField::QuotaHours, catalog.connection_quota_period),
        ]
        .spacing(10)
        .wrap(),
        checkbox(
            catalog.connection_quota_warn,
            editor.values.quota_warn,
            Message::SettingsQuotaWarning(!editor.values.quota_warn),
            colors,
        ),
        info(catalog.connection_quota_hint),
    ]
    .spacing(6);
    if !valid(ConnectionField::QuotaAmount) || !valid(ConnectionField::QuotaHours) {
        quota = quota.push(invalid(catalog.connection_quota_invalid));
    }

    let spanish = std::ptr::eq(catalog, Language::Spanish.catalog());
    let caption = |en, es| if spanish { es } else { en };
    let concurrency = |label: &'static str, limit, value: u8| {
        let update = |value| Message::SettingsConcurrency(limit, value);
        column![
            text(label).size(14),
            row![
                step_button("−", (value > 1).then(|| update(value - 1)), colors),
                text(value.to_string())
                    .size(15)
                    .width(26)
                    .align_x(Alignment::Center),
                step_button(
                    "+",
                    (value < MAX_ACTIVE_DOWNLOADS).then(|| update(value + 1)),
                    colors
                ),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        ]
        .spacing(3)
    };
    column![
        heading(caption("Files at a time", "Archivos a la vez")),
        info(caption(
            "The queue cannot exceed the total or per-server limit. The server is taken from the original link.",
            "La cola no puede superar el límite total ni el del mismo servidor, que se determina por el enlace original.",
        )),
        row![
            concurrency(caption("Total", "En total"), Concurrency::Global, editor.values.max_active_downloads),
            concurrency(caption("Same server", "Mismo servidor"), Concurrency::Host, editor.values.max_active_per_host),
            concurrency(caption("From queue", "Desde la cola"), Concurrency::Queue, editor.values.max_active_queued),
        ].spacing(18).wrap(),
        hatched_rule(colors),
        heading(caption("Connections per file", "Conexiones por archivo")),
        info(caption(
            "A single file can use several connections. Changes apply to new transfers.",
            "Un mismo archivo puede usar varias conexiones. Los cambios se aplican a las transferencias nuevas.",
        )),
        limits.wrap(),
        hatched_rule(colors),
        speed,
        hatched_rule(colors),
        quota,
        hatched_rule(colors),
        proxy::view(editor, catalog, colors),
    ]
    .spacing(8)
    .into()
}
