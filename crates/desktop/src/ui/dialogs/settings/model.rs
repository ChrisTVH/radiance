use std::time::Instant;

use super::proxy::ProxyDraft;

use crate::{
    graphics::Backend,
    profile::{
        formats::Category,
        preferences::{MAX_QUOTA_HOURS, MAX_QUOTA_MB, MAX_SPEED_LIMIT_KBPS, Preferences},
    },
};
use radiance_desktop::i18n::{Catalog, Language};

#[derive(Clone, Copy)]
pub enum Concurrency {
    Global,
    Host,
    Queue,
}

#[derive(Clone)]
pub struct Editor {
    pub values: Preferences,
    pub graphics: Backend,
    pub graphics_notice: Option<Instant>,
    pub notification_test_failed: bool,
    pub active: Category,
    pub page: Page,
    pub write_error: bool,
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
        Self {
            values,
            graphics,
            graphics_notice: None,
            notification_test_failed: false,
            active,
            page: Page::General,
            write_error: false,
            categories_valid,
            user_agent_valid,
            connection_draft,
            proxy_draft,
        }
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
    Downloads,
    Connection,
    Credentials,
    Notifications,
    Theme,
    Graphics,
    Categories,
}

impl Page {
    pub(super) const ALL: [Self; 8] = [
        Self::General,
        Self::Downloads,
        Self::Connection,
        Self::Credentials,
        Self::Notifications,
        Self::Theme,
        Self::Graphics,
        Self::Categories,
    ];

    pub(super) fn label(self, catalog: &'static Catalog) -> &'static str {
        match self {
            Self::General => catalog.settings_general,
            Self::Downloads => catalog.settings_downloads,
            Self::Connection => catalog.settings_connection,
            Self::Credentials if std::ptr::eq(catalog, Language::Spanish.catalog()) => {
                "Credenciales"
            }
            Self::Credentials => "Credentials",
            Self::Notifications => catalog.settings_notifications,
            Self::Theme => catalog.theme,
            Self::Graphics => catalog.settings_graphics,
            Self::Categories => catalog.category_settings,
        }
    }
}
