use super::{Editor, controls::heading};
use crate::{
    app::Message,
    color,
    runtime::notifications::NotificationKind,
    ui::{components::hatched_rule, dialogs::checkbox, views::control_style},
};
use iced::{
    Element,
    widget::{button, column, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

pub(super) fn notifications(
    editor: &Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let mut form = column![
        heading(catalog.settings_notifications),
        text(catalog.settings_notifications_hint)
            .size(14)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    for kind in NotificationKind::ALL {
        let name = match kind {
            NotificationKind::Completed => catalog.notification_completed_setting,
            NotificationKind::NetworkFailed => catalog.notification_network_failed_setting,
            NotificationKind::Restarted => catalog.notification_restarted_setting,
            NotificationKind::ActionRequired => catalog.notification_action_required_setting,
            NotificationKind::Started => catalog.notification_started_setting,
        };
        let enabled = if kind == NotificationKind::Started {
            editor.values.notification_started
        } else {
            editor.values.notifications[kind.index()]
        };
        form = form.push(checkbox(
            name,
            enabled,
            Message::SettingsNotification(kind, !enabled),
            colors,
        ));
    }
    form = form.push(hatched_rule(colors)).push(
        button(text(catalog.notification_test).size(15))
            .padding([6, 10])
            .style(move |_, state| control_style(colors, state, false))
            .on_press(Message::TestNotification),
    );
    if editor.notification_test_failed {
        form = form.push(
            text(catalog.notification_test_failed)
                .size(14)
                .color(color(colors.error)),
        );
    }
    form.into()
}
