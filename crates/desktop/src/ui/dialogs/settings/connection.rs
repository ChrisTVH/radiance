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
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};

pub(super) fn connection<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let info = |label: LocalizedText| text(label).size(13).color(color(colors.muted));
    let invalid = |label: LocalizedText| text(label).size(13).color(color(colors.error));
    let number = |field: ConnectionField, label: LocalizedText| {
        column![
            text(label).size(14),
            super::super::editable_text(
                flat_input("", &editor.connection_draft[field as usize], colors)
                    .width(150)
                    .on_input(move |value| Message::SettingsConnectionNumber(field, value)),
                &editor.connection_draft[field as usize],
                catalog,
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
        heading(catalog.connection_speed.clone()),
        checkbox(
            catalog.connection_speed_enabled.clone(),
            editor.values.speed_limit_enabled,
            Message::SettingsSpeedLimitEnabled(!editor.values.speed_limit_enabled),
            colors,
        )
        .on_press_maybe((!editor.native_transfer_active).then_some(
            Message::SettingsSpeedLimitEnabled(!editor.values.speed_limit_enabled)
        )),
        editor
            .native_transfer_active
            .then(|| info(catalog.connection_native_transfer_limit.clone())),
        number(
            ConnectionField::Speed,
            catalog.connection_speed_value.clone()
        ),
        info(catalog.connection_speed_hint.clone()),
    ]
    .spacing(6);
    if !valid(ConnectionField::Speed) {
        speed = speed.push(invalid(catalog.connection_speed_invalid.clone()));
    }

    let mut quota = column![
        heading(catalog.connection_quota.clone()),
        checkbox(
            catalog.connection_quota_enabled.clone(),
            editor.values.quota_enabled,
            Message::SettingsQuotaEnabled(!editor.values.quota_enabled),
            colors,
        )
        .on_press_maybe(
            (!editor.native_transfer_active)
                .then_some(Message::SettingsQuotaEnabled(!editor.values.quota_enabled))
        ),
        row![
            number(
                ConnectionField::QuotaAmount,
                catalog.connection_quota_value.clone()
            ),
            number(
                ConnectionField::QuotaHours,
                catalog.connection_quota_period.clone()
            ),
        ]
        .spacing(10)
        .wrap(),
        checkbox(
            catalog.connection_quota_warn.clone(),
            editor.values.quota_warn,
            Message::SettingsQuotaWarning(!editor.values.quota_warn),
            colors,
        ),
        info(catalog.connection_quota_hint.clone()),
    ]
    .spacing(6);
    if !valid(ConnectionField::QuotaAmount) || !valid(ConnectionField::QuotaHours) {
        quota = quota.push(invalid(catalog.connection_quota_invalid.clone()));
    }

    let concurrency = |label: LocalizedText, limit, value: u8| {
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
        heading(catalog.ui_settings_concurrent_files.clone()),
        info(catalog.ui_settings_concurrent_files_hint.clone()),
        row![
            concurrency(
                catalog.ui_settings_concurrency_total.clone(),
                Concurrency::Global,
                editor.values.max_active_downloads
            ),
            concurrency(
                catalog.ui_settings_concurrency_host.clone(),
                Concurrency::Host,
                editor.values.max_active_per_host
            ),
            concurrency(
                catalog.ui_settings_concurrency_queue.clone(),
                Concurrency::Queue,
                editor.values.max_active_queued
            ),
        ]
        .spacing(18)
        .wrap(),
        hatched_rule(colors),
        heading(catalog.ui_settings_connections_per_file.clone()),
        info(catalog.ui_settings_connections_per_file_hint.clone()),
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
