//! Apply preference and category-editor messages.

use super::super::{App, Editor, Instant, SettingsPage, Task};
use super::Message;
use super::{Concurrency, NotificationKind};

impl App {
    pub(super) fn update_settings(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SettingsMinimizeToTray(value) => {
                self.edit_preferences(|prefs, _| prefs.minimize_to_tray = value);
            }
            Message::Preferences if !self.has_modal() => {
                self.history_scroll_y.set(0.0);
                self.settings = Some(Editor::new(
                    self.preferences.clone(),
                    self.graphics,
                    self.category.unwrap_or(self.preferences.default),
                ));
            }
            Message::SettingsPage(page) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                {
                    editor.page = page;
                    return iced::widget::operation::snap_to(
                        crate::ui::dialogs::settings::OPTIONS_SCROLL,
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                }
            }
            Message::SettingsClockFormat(format) => {
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.page == SettingsPage::General)
                {
                    self.edit_preferences(|prefs, _| prefs.clock_format = format);
                }
            }
            Message::SettingsLanguage(value) => {
                self.edit_preferences(|prefs, _| prefs.language = value);
            }
            Message::SettingsTextSize(value) => {
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.page == SettingsPage::Graphics)
                {
                    self.edit_preferences(|prefs, _| prefs.text_size = value);
                }
            }
            Message::SettingsHistoryColumn(index, shown) => {
                self.edit_preferences(|prefs, _| prefs.history_layout.set_column(index, shown));
            }
            Message::SettingsToolbarAction(index, shown) => {
                self.edit_preferences(|prefs, _| prefs.history_layout.set_action(index, shown));
            }
            Message::SettingsAppearance(value) => {
                self.edit_preferences(|prefs, _| prefs.theme = value);
            }
            Message::SettingsConcurrency(limit, value) => {
                if (1..=crate::profile::preferences::MAX_ACTIVE_DOWNLOADS).contains(&value)
                    && self
                        .settings
                        .as_ref()
                        .is_some_and(|editor| editor.page == SettingsPage::Connection)
                {
                    self.edit_preferences(|prefs, _| match limit {
                        Concurrency::Global => prefs.max_active_downloads = value,
                        Concurrency::Host => prefs.max_active_per_host = value,
                        Concurrency::Queue => prefs.max_active_queued = value,
                    });
                }
            }
            Message::SettingsConnections(value) => {
                self.edit_preferences(|prefs, _| prefs.max_connections = value);
            }
            Message::SettingsConnectionNumber(field, draft) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                    && let Some(value) = editor.edit_connection_number(field, draft)
                {
                    self.edit_preferences(|prefs, _| field.apply(prefs, value));
                }
            }
            Message::SettingsSpeedLimitEnabled(enabled) => {
                self.edit_preferences(|prefs, _| prefs.speed_limit_enabled = enabled);
            }
            Message::SettingsQuotaEnabled(enabled) => {
                self.edit_preferences(|prefs, _| prefs.quota_enabled = enabled);
            }
            Message::SettingsQuotaWarning(enabled) => {
                self.edit_preferences(|prefs, _| prefs.quota_warn = enabled);
            }
            Message::SettingsUnits(value) => {
                self.edit_preferences(|prefs, _| prefs.units = value);
            }
            Message::SettingsClipboardAutofill(value) => {
                self.edit_preferences(|prefs, _| prefs.clipboard_autofill = value);
            }
            Message::SettingsPreserveRemoteModified(enabled) if self.download_settings_open() => {
                self.edit_preferences(|prefs, _| prefs.preserve_remote_modified = enabled);
            }
            Message::SettingsResetPartialDirectory if self.download_settings_open() => {
                self.edit_preferences(|prefs, _| prefs.partial_directory = None);
            }
            Message::SettingsNotification(kind, enabled) => {
                self.edit_preferences(|prefs, _| {
                    if kind == NotificationKind::Started {
                        prefs.notification_started = enabled;
                    } else {
                        prefs.notifications[kind.index()] = enabled;
                    }
                });
            }
            Message::SettingsUserAgent(value) => {
                self.edit_preferences(|prefs, _| prefs.user_agent.clone_from(&value));
            }
            Message::SettingsGraphics(value) => {
                let previous = self.preferences.graphics;
                self.edit_preferences(|prefs, _| prefs.graphics = value);
                if let Some(editor) = &mut self.settings {
                    if value == self.graphics || self.preferences.graphics != value {
                        editor.graphics_notice = None;
                    } else if previous != self.preferences.graphics {
                        editor.graphics_notice = Some(Instant::now());
                    }
                }
            }
            Message::GraphicsNoticeExpired(token) => {
                if let Some(editor) = &mut self.settings
                    && editor.graphics_notice == Some(token)
                {
                    editor.graphics_notice = None;
                }
            }
            Message::EditCategory(category) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                {
                    editor.active = category;
                    return iced::widget::operation::snap_to(
                        crate::ui::dialogs::settings::OPTIONS_SCROLL,
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                }
            }
            Message::CategoryName(value) => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).name.clone_from(&value)
                });
            }
            Message::CategoryExtensions(value) => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).extensions.clone_from(&value);
                });
            }
            Message::CategoryFolder(value) => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).folder.clone_from(&value)
                });
            }
            Message::CategoryDefault => {
                self.edit_preferences(|prefs, active| prefs.default = active);
            }
            Message::RememberFolder => {
                let remember = !self.preferences.remember;
                self.edit_preferences(|prefs, _| prefs.set_remember(remember));
            }
            Message::Preferences => {}
            Message::SettingsPreserveRemoteModified(_) | Message::SettingsResetPartialDirectory => {
            }
            _ => unreachable!("router only passes settings messages"),
        }
        Task::none()
    }
}
