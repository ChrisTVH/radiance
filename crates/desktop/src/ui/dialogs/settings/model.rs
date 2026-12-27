use std::{io, time::Instant};

use super::{notifications::SoundEditor, proxy::ProxyDraft};

use crate::{
    graphics::Backend,
    profile::{
        formats::Category,
        preferences::{MAX_QUOTA_HOURS, MAX_QUOTA_MB, MAX_SPEED_LIMIT_KBPS, Preferences},
    },
    runtime::notifications::PreviewResult,
};
use radiance_desktop::{
    i18n::{Catalog, Language, LocalizedText},
    theme::{Appearance, ThemeResource},
};

#[derive(Clone, Copy)]
pub enum Concurrency {
    Global,
    Host,
    Queue,
}

#[derive(Clone)]
pub struct Editor {
    pub values: Preferences,
    pub available_languages: Vec<Language>,
    pub available_themes: Vec<ThemeResource>,
    pub graphics: Backend,
    pub graphics_notice: Option<Instant>,
    pub(crate) notification_test_feedback: Option<PreviewResult>,
    pub(crate) notification_sounds: crate::profile::notification_sounds::NotificationSounds,
    pub(crate) notification_sounds_available: bool,
    pub(crate) notification_sound_busy: bool,
    pub(crate) notification_sound_failed: bool,
    pub(crate) sound_editor: SoundEditor,
    pub active: Category,
    pub page: Page,
    pub(crate) compact_index: bool,
    pub write_error: bool,
    pub(crate) native_transfer_active: bool,
    pub(crate) autostart: Autostart,
    pub(crate) browser_profiles: super::browser::BrowserEditor,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) shortcut_draft: super::browser::ShortcutEditor,
    pub(super) categories_valid: bool,
    pub(super) user_agent_valid: bool,
    pub(super) connection_draft: [String; 3],
    pub(crate) proxy_draft: ProxyDraft,
}

impl Editor {
    pub(crate) fn new(values: Preferences, graphics: Backend, active: Category) -> Self {
        let categories_valid = values.valid_categories();
        let user_agent_valid = values.valid_user_agent();
        let connection_draft = [
            values.speed_limit_kbps.to_string(),
            values.quota_mb.to_string(),
            values.quota_hours.to_string(),
        ];
        let proxy_draft = ProxyDraft::new(&values.proxy);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let shortcut_draft = super::browser::ShortcutEditor::new(&values.browser_shortcuts);
        Self {
            values,
            available_languages: vec![Language::English, Language::Spanish],
            available_themes: vec![
                ThemeResource::builtin(Appearance::Dark),
                ThemeResource::builtin(Appearance::Light),
            ],
            graphics,
            graphics_notice: None,
            notification_test_feedback: None,
            notification_sounds: Default::default(),
            notification_sounds_available: false,
            notification_sound_busy: false,
            notification_sound_failed: false,
            sound_editor: SoundEditor::default(),
            active,
            page: Page::General,
            compact_index: false,
            write_error: false,
            native_transfer_active: false,
            autostart: Autostart::Unavailable,
            browser_profiles: Default::default(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            shortcut_draft,
            categories_valid,
            user_agent_valid,
            connection_draft,
            proxy_draft,
        }
    }

    pub(crate) fn set_presentation_resources(
        &mut self,
        languages: Vec<Language>,
        themes: Vec<ThemeResource>,
    ) {
        self.available_languages = languages;
        self.available_themes = themes;
    }

    pub(crate) fn edit_connection_number(
        &mut self,
        field: ConnectionField,
        draft: String,
    ) -> Option<u32> {
        let value = field.parse(&draft);
        self.connection_draft[field as usize] = draft;
        value
    }

    pub(crate) fn refresh_validation(&mut self) {
        self.categories_valid = self.values.valid_categories();
        self.user_agent_valid = self.values.valid_user_agent();
    }
}

/// Reflect the desktop session setting; do not duplicate it in the profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Autostart {
    Unavailable,
    Known(bool),
    ChangeFailed(Option<bool>),
}

impl Autostart {
    pub(crate) fn from_status(status: io::Result<bool>) -> Self {
        status.map_or(Self::Unavailable, Self::Known)
    }

    pub(super) fn checked(self) -> Option<bool> {
        match self {
            Self::Unavailable => None,
            Self::Known(checked) => Some(checked),
            Self::ChangeFailed(status) => status,
        }
    }

    pub(crate) fn set(
        &mut self,
        enabled: bool,
        update: impl FnOnce(bool) -> io::Result<()>,
        read: impl FnOnce() -> io::Result<bool>,
    ) {
        if self.checked().is_none() {
            return;
        }
        *self = match update(enabled) {
            Ok(()) => Self::Known(enabled),
            // Publication may have succeeded before a cleanup or sync failure.
            Err(_) => Self::ChangeFailed(read().ok()),
        };
    }
}

#[cfg(test)]
mod autostart_tests {
    use super::*;

    #[test]
    fn failed_write_rereads_the_actual_status_and_can_be_retried() {
        for actual in [false, true] {
            let mut state = Autostart::from_status(Ok(false));
            state.set(
                true,
                |enabled| {
                    assert!(enabled);
                    Err(io::Error::other("could not finish the update"))
                },
                || Ok(actual),
            );
            assert_eq!(state, Autostart::ChangeFailed(Some(actual)));
            assert_eq!(state.checked(), Some(actual));
            state.set(!actual, |_| Ok(()), || panic!("read after success"));
            assert_eq!(state, Autostart::Known(!actual));
        }
    }

    #[test]
    fn unreadable_status_after_a_failed_change_does_not_claim_the_old_value() {
        let mut state = Autostart::Known(true);
        state.set(
            false,
            |_| Err(io::Error::other("write failed")),
            || Err(io::Error::other("status unavailable")),
        );
        assert_eq!(state, Autostart::ChangeFailed(None));
        assert_eq!(state.checked(), None);
    }

    #[test]
    fn unavailable_status_does_not_allow_writes() {
        let mut state = Autostart::from_status(Err(io::Error::from(io::ErrorKind::InvalidData)));
        assert_eq!(state.checked(), None);
        state.set(
            true,
            |_| panic!("an unavailable login setting cannot be changed"),
            || panic!("no change was attempted"),
        );
        assert_eq!(state, Autostart::Unavailable);
    }
}

#[derive(Clone, Copy)]
pub enum ConnectionField {
    Speed,
    QuotaAmount,
    QuotaHours,
}

impl ConnectionField {
    pub(super) fn parse(self, draft: &str) -> Option<u32> {
        let max = match self {
            Self::Speed => MAX_SPEED_LIMIT_KBPS,
            Self::QuotaAmount => MAX_QUOTA_MB,
            Self::QuotaHours => u32::from(MAX_QUOTA_HOURS),
        };
        if !draft.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        draft.parse().ok().filter(|value| (1..=max).contains(value))
    }

    pub(crate) fn apply(self, preferences: &mut Preferences, value: u32) {
        match self {
            Self::Speed => preferences.speed_limit_kbps = value,
            Self::QuotaAmount => preferences.quota_mb = value,
            Self::QuotaHours => {
                if let Ok(hours) = u16::try_from(value) {
                    preferences.quota_hours = hours;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Page {
    #[default]
    General,
    Interface,
    Notifications,
    Downloads,
    DownloadFiles,
    Categories,
    Connection,
    Proxy,
    Credentials,
    Browser,
    BrowserProfiles,
    BrowserShortcuts,
    Performance,
}

impl Page {
    pub(super) const GROUPS: [&'static [Self]; 3] = [
        &[Self::General, Self::Interface, Self::Notifications],
        &[Self::Downloads, Self::Connection, Self::Credentials],
        &[Self::Browser, Self::Performance],
    ];

    pub(super) fn root(self) -> Self {
        match self {
            Self::DownloadFiles | Self::Categories => Self::Downloads,
            Self::Proxy => Self::Connection,
            Self::BrowserProfiles | Self::BrowserShortcuts => Self::Browser,
            page => page,
        }
    }

    pub(super) fn tabs(self) -> &'static [Self] {
        match self.root() {
            Self::Downloads => &[Self::Downloads, Self::DownloadFiles, Self::Categories],
            Self::Connection => &[Self::Connection, Self::Proxy],
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::Browser => &[Self::Browser, Self::BrowserProfiles, Self::BrowserShortcuts],
            _ => &[],
        }
    }

    pub(super) fn tab_label(self, catalog: &Catalog) -> LocalizedText {
        match self {
            Self::Downloads => catalog.ui_settings_behavior.clone(),
            Self::Connection => catalog.ui_settings_transfers.clone(),
            Self::Browser => catalog.settings_general.clone(),
            page => page.label(catalog),
        }
    }

    pub(super) fn label(self, catalog: &Catalog) -> LocalizedText {
        match self {
            Self::General => catalog.settings_general.clone(),
            Self::Interface => catalog.ui_settings_interface.clone(),
            Self::Notifications => catalog.settings_notifications.clone(),
            Self::Downloads => catalog.settings_downloads.clone(),
            Self::DownloadFiles => catalog.ui_settings_files.clone(),
            Self::Categories => catalog.category_settings.clone(),
            Self::Connection => catalog.settings_connection.clone(),
            Self::Proxy => catalog.proxy_heading.clone(),
            Self::Credentials => catalog.ui_settings_credentials.clone(),
            Self::Browser => catalog.settings_browser.clone(),
            Self::BrowserProfiles => catalog.ui_settings_profiles.clone(),
            Self::BrowserShortcuts => catalog.ui_settings_shortcuts.clone(),
            Self::Performance => catalog.ui_settings_performance.clone(),
        }
    }
}
