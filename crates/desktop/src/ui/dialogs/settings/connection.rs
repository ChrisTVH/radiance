use super::{
    Concurrency, ConnectionField, Editor,
    controls::{heading, item, named_step_button},
};
use crate::{
    app::Message,
    color,
    profile::preferences::MAX_ACTIVE_DOWNLOADS,
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, flat_input},
        interaction::{Role, Semantic, control},
    },
};
use iced::{
    Alignment, Element, Length,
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
            text(label.clone()).size(14),
            super::super::described_input(
                flat_input("", &editor.connection_draft[field as usize], colors)
                    .width(150)
                    .on_input(move |value| Message::SettingsConnectionNumber(field, value)),
                match field {
                    ConnectionField::Speed => "settings-speed-limit",
                    ConnectionField::QuotaAmount => "settings-quota-amount",
                    ConnectionField::QuotaHours => "settings-quota-hours",
                },
                label.as_ref(),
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
        let action = Message::SettingsConnections(limit);
        limits = limits.push(control(
            item(
                limit.get().to_string(),
                editor.values.max_connections == limit,
                action.clone(),
                colors,
            )
            .width(42),
            Some(action),
            Semantic::new(
                format!("settings.connection.limit.{}", limit.get()),
                Role::RadioButton,
                format!(
                    "{}: {}",
                    catalog.ui_settings_connections_per_file.as_ref(),
                    limit.get()
                ),
            )
            .checked(editor.values.max_connections == limit),
            colors,
        ));
    }
    let mut speed = column![
        heading(catalog.connection_speed.clone()),
        control(
            checkbox(
                catalog.connection_speed_enabled.clone(),
                editor.values.speed_limit_enabled,
                Message::SettingsSpeedLimitEnabled(!editor.values.speed_limit_enabled),
                colors
            ),
            (!editor.native_transfer_active).then_some(Message::SettingsSpeedLimitEnabled(
                !editor.values.speed_limit_enabled
            )),
            Semantic::new(
                "settings.connection.speed.enabled",
                Role::CheckBox,
                catalog.connection_speed_enabled.as_ref()
            )
            .checked(editor.values.speed_limit_enabled),
            colors,
        ),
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
        control(
            checkbox(
                catalog.connection_quota_enabled.clone(),
                editor.values.quota_enabled,
                Message::SettingsQuotaEnabled(!editor.values.quota_enabled),
                colors
            ),
            (!editor.native_transfer_active)
                .then_some(Message::SettingsQuotaEnabled(!editor.values.quota_enabled)),
            Semantic::new(
                "settings.connection.quota.enabled",
                Role::CheckBox,
                catalog.connection_quota_enabled.as_ref()
            )
            .checked(editor.values.quota_enabled),
            colors,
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
        control(
            checkbox(
                catalog.connection_quota_warn.clone(),
                editor.values.quota_warn,
                Message::SettingsQuotaWarning(!editor.values.quota_warn),
                colors
            ),
            Some(Message::SettingsQuotaWarning(!editor.values.quota_warn)),
            Semantic::new(
                "settings.connection.quota.warning",
                Role::CheckBox,
                catalog.connection_quota_warn.as_ref()
            )
            .checked(editor.values.quota_warn),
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
        let (decrease, increase) = match limit {
            Concurrency::Global => (
                "settings.connection.global.decrease",
                "settings.connection.global.increase",
            ),
            Concurrency::Host => (
                "settings.connection.host.decrease",
                "settings.connection.host.increase",
            ),
            Concurrency::Queue => (
                "settings.connection.queue.decrease",
                "settings.connection.queue.increase",
            ),
        };
        let decrease_label = format!("{} − ({value})", label.as_ref());
        let increase_label = format!("{} + ({value})", label.as_ref());
        column![
            text(label).size(14),
            row![
                named_step_button(
                    "−",
                    &decrease_label,
                    decrease,
                    (value > 1).then(|| update(value - 1)),
                    colors
                ),
                text(value.to_string())
                    .size(15)
                    .width(26)
                    .align_x(Alignment::Center),
                named_step_button(
                    "+",
                    &increase_label,
                    increase,
                    (value < MAX_ACTIVE_DOWNLOADS).then(|| update(value + 1)),
                    colors
                ),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        ]
        .spacing(3)
        .align_x(Alignment::Center)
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
        user_agent(editor, catalog, colors),
    ]
    .spacing(8)
    .into()
}

fn user_agent<'a>(editor: &'a Editor, catalog: &Catalog, colors: Colors) -> Element<'a, Message> {
    let mut form = column![
        heading(catalog.download_user_agent.clone()),
        super::super::described_input(
            flat_input(
                radiance_http::DEFAULT_USER_AGENT,
                &editor.values.user_agent,
                colors
            )
            .width(Length::Fill)
            .on_input(Message::SettingsUserAgent),
            "settings-user-agent",
            catalog.download_user_agent.as_ref(),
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
    form.into()
}
