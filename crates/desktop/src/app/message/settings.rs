//! Apply preference and category-editor messages.

use super::super::{App, Editor, Instant, SettingsPage, Task};
use super::Message;
use super::{Concurrency, NotificationKind, ProxyAction};
use crate::profile::proxy::ProxySettings;
use crate::{
    app::proxy::ProxySession,
    runtime::worker::Engine,
    ui::dialogs::settings::{
        Autostart, PROXY_SECTION, ProxyMode, reveal_proxy, reveal_proxy_apply,
    },
};
use radiance_platform::autostart;

impl App {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    fn browser_settings_open(&self, page: SettingsPage) -> bool {
        self.picker.is_none()
            && self
                .settings
                .as_ref()
                .is_some_and(|editor| editor.page == page)
    }

    pub(super) fn update_settings(&mut self, message: Message) -> Task<Message> {
        // Ordinary and page-specific entry points share the same editor.
        let compact_index = matches!(message, Message::Preferences);
        let message = match message {
            Message::Preferences => Message::PreferencesPage(SettingsPage::General),
            other => other,
        };
        match message {
            Message::SettingsMinimizeToTray(value) => {
                self.edit_preferences(|prefs, _| prefs.minimize_to_tray = value);
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::SettingsBrowserSecurity(action) => {
                if let Some(job) = self.update_browser_security(action) {
                    return Task::future(job.run());
                }
            }
            Message::BrowserSecurityFinished(serial, result) => {
                return self.finish_browser_security(serial, *result);
            }
            Message::BrowserUploadHistoryRead(serial, id, result) => {
                self.finish_upload_history(serial, id, *result);
                return self.finish_shutdown();
            }
            Message::BrowserProfileWritten(serial, result) => {
                self.finish_browser_write(serial, *result);
                return self.finish_shutdown();
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::SettingsBrowserEnabled(enabled) => {
                if self.browser_settings_open(SettingsPage::Browser)
                    && self.edit_preferences_checked(|prefs, _| prefs.browser_enabled = enabled)
                    && !enabled
                {
                    self.browser_panel = crate::app::BrowserPanelMode::Hidden;
                    if let Some(editor) = &mut self.settings {
                        editor.browser_profiles.draft = None;
                        editor.browser_profiles.pending_delete = None;
                        editor.browser_profiles.upload_request = None;
                        editor.browser_profiles.upload_history = None;
                        editor.browser_profiles.upload_clear_confirm = false;
                    }
                } else if let Some(editor) = &mut self.settings {
                    editor.values.browser_enabled = self.preferences.browser_enabled;
                }
                if self.browser_settings_open(SettingsPage::Browser) && self.browser_enabled() {
                    return self.request_browser_editor_catalog();
                }
            }
            #[cfg(all(feature = "browser", feature = "browser-gpu", target_os = "linux"))]
            Message::SettingsBrowserGpu(enabled) => {
                // This choice is read only when a new browser helper starts.
                // Changing it must neither close the panel nor retire a host.
                if self.browser_settings_open(SettingsPage::Performance)
                    && self.browser_enabled()
                    && !self.edit_preferences_checked(|prefs, _| prefs.browser_gpu = enabled)
                    && let Some(editor) = &mut self.settings
                {
                    editor.values.browser_gpu = self.preferences.browser_gpu;
                }
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::SettingsBrowserSearchEngine(engine) => {
                if self.browser_settings_open(SettingsPage::Browser)
                    && self.browser_enabled()
                    && !self
                        .edit_preferences_checked(|prefs, _| prefs.browser_search_engine = engine)
                    && let Some(editor) = &mut self.settings
                {
                    editor.values.browser_search_engine = self.preferences.browser_search_engine;
                }
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::SettingsBrowserMemorySaver(enabled) => {
                if self.browser_settings_open(SettingsPage::Browser)
                    && self.browser_enabled()
                    && !self
                        .edit_preferences_checked(|prefs, _| prefs.browser_memory_saver = enabled)
                    && let Some(editor) = &mut self.settings
                {
                    editor.values.browser_memory_saver = self.preferences.browser_memory_saver;
                }
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::SettingsBrowserMemoryMode(mode) => {
                if self.browser_settings_open(SettingsPage::Browser)
                    && self.browser_memory_saver().is_some()
                    && !self.edit_preferences_checked(|prefs, _| prefs.browser_memory_mode = mode)
                    && let Some(editor) = &mut self.settings
                {
                    editor.values.browser_memory_mode = self.preferences.browser_memory_mode;
                }
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::SettingsBrowserShortcut(action) => {
                self.update_browser_shortcut(action);
            }
            Message::SettingsBrowserProfile(action) => {
                #[cfg(all(feature = "browser", target_os = "linux"))]
                if !self.browser_enabled() {
                    return Task::none();
                }
                let reveal = matches!(
                    &action,
                    crate::ui::dialogs::settings::ProfileAction::New
                        | crate::ui::dialogs::settings::ProfileAction::Edit(_)
                );
                if let Some(job) = self.update_browser_profiles(action) {
                    return Task::future(job.run());
                }
                if reveal
                    && self.settings.as_ref().is_some_and(|editor| {
                        editor.page == SettingsPage::BrowserProfiles
                            && editor.browser_profiles.draft.is_some()
                    })
                {
                    return crate::ui::dialogs::settings::reveal_form(
                        crate::ui::dialogs::settings::PROFILE_EDITOR,
                    );
                }
            }
            Message::PreferencesPage(page) if !self.has_modal() => {
                self.history_scroll_y.set(0.0);
                let mut editor = Editor::new(
                    self.preferences.clone(),
                    self.graphics,
                    self.category.unwrap_or(self.preferences.default),
                );
                editor
                    .proxy_draft
                    .set_active_credentials(&self.proxy_credentials);
                editor.autostart = startup_status(self.engine);
                #[cfg(all(feature = "browser", target_os = "linux"))]
                {
                    editor.native_transfer_active = !self.native_active.is_empty();
                }
                editor.notification_sounds = self.notification_sounds.clone();
                editor.notification_sounds_available =
                    self.engine == Engine::Real && self.profile.is_some();
                editor.notification_sound_busy = self.sound_import.is_pending();
                editor.page = page;
                editor.compact_index = compact_index;
                editor.set_presentation_resources(
                    self.presentation.languages.clone(),
                    self.presentation.themes.clone(),
                );
                self.settings = Some(editor);
                if page == SettingsPage::BrowserProfiles {
                    return Task::batch([
                        crate::ui::dialogs::settings::reveal_form(
                            crate::ui::dialogs::settings::PROFILE_SECTION,
                        ),
                        self.request_browser_editor_catalog(),
                    ]);
                }
                if matches!(page, SettingsPage::General | SettingsPage::Interface) {
                    return self.refresh_presentation();
                }
            }
            Message::SettingsPage(page) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                {
                    if editor.proxy_draft.authentication.is_some() {
                        return Task::none();
                    }
                    if page != SettingsPage::BrowserProfiles {
                        editor.browser_profiles.upload_request = None;
                        editor.browser_profiles.upload_history = None;
                        editor.browser_profiles.upload_clear_confirm = false;
                    }
                    editor.page = page;
                    editor.compact_index = false;
                    if page == SettingsPage::General {
                        editor.autostart = startup_status(self.engine);
                    }
                    let scroll = iced::widget::operation::snap_to(
                        crate::ui::dialogs::settings::OPTIONS_SCROLL,
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                    return if matches!(page, SettingsPage::General | SettingsPage::Interface) {
                        Task::batch([scroll, self.refresh_presentation()])
                    } else if page == SettingsPage::BrowserProfiles {
                        Task::batch([scroll, self.request_browser_editor_catalog()])
                    } else {
                        scroll
                    };
                }
            }
            Message::SettingsIndex => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                    && editor.proxy_draft.authentication.is_none()
                {
                    editor.browser_profiles.upload_request = None;
                    editor.browser_profiles.upload_history = None;
                    editor.browser_profiles.upload_clear_confirm = false;
                    editor.compact_index = true;
                    editor.page = SettingsPage::General;
                }
            }
            Message::SettingsAutostart(enabled) => {
                if self.engine == Engine::Real
                    && self.picker.is_none()
                    && let Some(editor) = self
                        .settings
                        .as_mut()
                        .filter(|e| e.page == SettingsPage::General)
                {
                    editor
                        .autostart
                        .set(enabled, autostart::set_enabled, autostart::is_enabled);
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
                self.edit_preferences(|prefs, _| prefs.language = value.clone());
            }
            Message::SettingsTextSize(value) => {
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.page == SettingsPage::Interface)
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
            Message::SettingsTheme(value) => {
                self.edit_preferences(|prefs, _| prefs.theme = value.clone());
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
            Message::SettingsProxy(action) => return self.update_proxy_settings(action),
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
            Message::SettingsStorageMode(mode) if self.download_settings_open() => {
                self.edit_preferences(|prefs, _| prefs.storage_mode = mode);
            }
            Message::SettingsPreserveRemoteModified(enabled)
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.page == SettingsPage::Downloads) =>
            {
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
            Message::Preferences | Message::PreferencesPage(_) => {}
            Message::SettingsStorageMode(_)
            | Message::SettingsPreserveRemoteModified(_)
            | Message::SettingsResetPartialDirectory => {}
            _ => unreachable!("router only passes settings messages"),
        }
        Task::none()
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    fn update_browser_shortcut(&mut self, action: crate::ui::dialogs::settings::ShortcutEdit) {
        use crate::{profile::preferences::Preferences, ui::dialogs::settings::ShortcutEdit};

        if !self.browser_settings_open(SettingsPage::BrowserShortcuts) || !self.browser_enabled() {
            return;
        }
        match action {
            ShortcutEdit::Binding(key, value) => {
                if let Some(editor) = &mut self.settings {
                    editor.shortcut_draft.edit(key, value);
                }
            }
            ShortcutEdit::Defaults => {
                if let Some(editor) = &mut self.settings {
                    editor.shortcut_draft.restore_defaults();
                }
            }
            ShortcutEdit::Apply => {
                let Some(editor) = &mut self.settings else {
                    return;
                };
                let Some(bindings) = editor.shortcut_draft.candidate() else {
                    return;
                };
                let result = if let Some(profile) = &self.profile {
                    Preferences::save_browser_shortcuts(
                        profile,
                        &self.preferences.browser_shortcuts,
                        &bindings,
                        editor.shortcut_draft.restoring_defaults(),
                        &editor.shortcut_draft.explicitly_disabled(),
                    )
                } else {
                    Ok(bindings)
                };
                match result {
                    Ok(effective) => {
                        self.preferences.browser_shortcuts = effective;
                        editor
                            .values
                            .browser_shortcuts
                            .clone_from(&self.preferences.browser_shortcuts);
                        editor
                            .shortcut_draft
                            .reset(&self.preferences.browser_shortcuts);
                        if editor.values == self.preferences {
                            editor.write_error = false;
                        }
                    }
                    Err(_) => {
                        // Keep both the unapplied draft and the last confirmed
                        // active bindings available for a retry.
                        editor.write_error = true;
                    }
                }
            }
        }
    }

    fn update_proxy_settings(&mut self, action: ProxyAction) -> Task<Message> {
        let Some(editor) = self
            .settings
            .as_mut()
            .filter(|editor| self.picker.is_none() && editor.page == SettingsPage::Proxy)
        else {
            return Task::none();
        };
        let draft = &mut editor.proxy_draft;
        if draft.authentication.is_some()
            && !matches!(
                action,
                ProxyAction::Username(_)
                    | ProxyAction::Password(_)
                    | ProxyAction::CredentialsDone
                    | ProxyAction::CredentialsDisable
                    | ProxyAction::CredentialsCancel
            )
        {
            return Task::none();
        }
        match action {
            ProxyAction::Mode(mode) => {
                draft.select(mode);
                match mode {
                    ProxyMode::Direct => {
                        self.commit_proxy(ProxySettings::Direct, ProxySession::default())
                    }
                    ProxyMode::System => {
                        self.commit_proxy(ProxySettings::System, ProxySession::default())
                    }
                    ProxyMode::Manual | ProxyMode::Advanced | ProxyMode::Pac => {
                        return reveal_proxy(PROXY_SECTION);
                    }
                }
            }
            ProxyAction::Kind(slot, kind) => draft.kind(slot, kind),
            ProxyAction::Host(slot, host) => draft.host(slot, host),
            ProxyAction::Port(slot, port) => draft.port(slot, port),
            ProxyAction::Traffic { https, enabled } => draft.traffic(https, enabled),
            ProxyAction::Route(slot, enabled) => {
                draft.route_enabled(slot, enabled);
                if enabled && draft.mode == ProxyMode::Advanced {
                    return reveal_proxy(slot.form_id());
                }
            }
            ProxyAction::PacUrl(url) => draft.pac_url(url),
            ProxyAction::OpenCredentials(slot) => {
                if draft.open_authentication(slot) {
                    return iced::widget::operation::focus(
                        crate::ui::dialogs::settings::PROXY_USERNAME_FIELD,
                    );
                }
            }
            ProxyAction::Username(value) => {
                if let Some((_, credentials)) = &mut draft.authentication
                    && value.len() <= usize::from(u8::MAX)
                {
                    credentials.username = value;
                }
            }
            ProxyAction::Password(value) => {
                if let Some((_, credentials)) = &mut draft.authentication
                    && value.len() <= usize::from(u8::MAX)
                {
                    credentials.password = value;
                }
            }
            ProxyAction::CredentialsCancel => draft.authentication = None,
            ProxyAction::CredentialsDisable | ProxyAction::CredentialsDone => {
                if draft.apply_authentication(matches!(action, ProxyAction::CredentialsDone)) {
                    return reveal_proxy_apply();
                }
            }
            ProxyAction::Apply => {
                if let Some((settings, session)) = draft.candidate() {
                    self.commit_proxy(settings, session);
                }
            }
        }
        Task::none()
    }

    fn commit_proxy(&mut self, proxy: ProxySettings, mut session: ProxySession) {
        session.retain_unchanged(&self.proxy_credentials, &self.preferences.proxy, &proxy);
        if self.edit_preferences_checked(|prefs, _| prefs.proxy.clone_from(&proxy)) {
            self.proxy_credentials = session;
            if let Some(editor) = &mut self.settings {
                editor
                    .proxy_draft
                    .reset(&self.preferences.proxy, &self.proxy_credentials);
            }
        }
        // The active label follows the applied policy, even after a failed write.
        if let Some(editor) = &mut self.settings {
            editor.values.proxy.clone_from(&self.preferences.proxy);
        }
    }
}

fn startup_status(engine: Engine) -> Autostart {
    if engine == Engine::Real {
        Autostart::from_status(autostart::is_enabled())
    } else {
        Autostart::Unavailable
    }
}
