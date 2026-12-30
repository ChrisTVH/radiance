//! Read current and legacy preference record versions.

use crate::{
    app::schedule_time::ClockFormat,
    graphics::{Backend, TextSize},
    profile::{
        formats::Category,
        proxy::{AdvancedProxy, ManualProxy, ProxyEndpoint, ProxySettings, valid_pac_url},
    },
};
use radiance_browser::{SearchEngine, ShortcutSet};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, LanguageId},
    resume::Profile,
    theme::ThemeId,
};
use std::{io, path::PathBuf};

use super::{
    BrowserMemoryMode, DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST, FILE_NAME,
    HistoryLayout, MAX_ACTIVE_DOWNLOADS, Preferences, Rule,
    model::{
        DEFAULT_MAX_ACTIVE_QUEUED, DEFAULT_MINIMIZE_TO_TRAY, DEFAULT_QUOTA_HOURS, DEFAULT_QUOTA_MB,
        DEFAULT_SPEED_LIMIT_KBPS, valid_path,
    },
};

const MAX_RECORD: u64 = 65_536;

impl Preferences {
    pub fn load(profile: &Profile) -> Option<Self> {
        match Self::read_record(profile) {
            Ok(raw) => Some(Self::parse(&raw)?.with_shortcut_file(profile)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // The independent shortcut record can be the first setting
                // ever saved on a fresh profile.
                super::shortcuts::load(profile)
                    .ok()
                    .flatten()
                    .map(|overrides| Self {
                        browser_shortcuts: overrides.resolve().unwrap_or_default(),
                        ..Self::default()
                    })
            }
            Err(_) => None,
        }
    }

    pub(crate) fn load_for_transfers(profile: &Profile) -> Self {
        match Self::read_record(profile) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Ok(raw) => Self::parse(&raw).unwrap_or_else(Self::unknown_routing),
            Err(_) => Self::unknown_routing(),
        }
    }

    pub(crate) fn load_for_desktop(profile: &Profile) -> Self {
        Self::load_for_transfers(profile).with_shortcut_file(profile)
    }

    fn with_shortcut_file(mut self, profile: &Profile) -> Self {
        match super::shortcuts::load(profile) {
            Ok(Some(overrides)) => {
                self.browser_shortcuts = overrides.resolve().unwrap_or_default();
            }
            Ok(None) => {}
            // A damaged or unfamiliar sidecar is not evidence that the user
            // chose to restore an obsolete positional map. Don't overwrite it.
            Err(_) => self.browser_shortcuts = ShortcutSet::default(),
        }
        self
    }

    /// A fresh profile can use direct routing. A damaged or unreadable
    /// profile cannot establish that direct connections were authorized.
    pub(crate) fn unknown_routing() -> Self {
        Self {
            proxy: ProxySettings::Unavailable,
            ..Self::default()
        }
    }

    pub(super) fn read_record(profile: &Profile) -> io::Result<String> {
        crate::profile::read_regular(&profile.directory().join(FILE_NAME), MAX_RECORD)
    }

    pub(super) fn parse(raw: &str) -> Option<Self> {
        let mut v = raw.lines();
        let record = v.next()?;
        // Browser preferences precede the version 17 fields in newer layouts.
        let browser_enabled = match record {
            "18" | "19" | "20" | "21" | "22" | "23" | "24" => parse_flag(v.next()?)?,
            _ => true,
        };
        let (browser_memory_saver, browser_memory_mode) =
            if matches!(record, "19" | "20" | "21" | "22" | "23" | "24") {
                (parse_flag(v.next()?)?, BrowserMemoryMode::parse(v.next()?)?)
            } else {
                (true, BrowserMemoryMode::Balanced)
            };
        let browser_shortcuts = if matches!(record, "21" | "22" | "23" | "24") {
            // A malformed optional binding must not reset unrelated settings
            // or change the saved routing policy.
            ShortcutSet::from_stored(v.next()?).unwrap_or_default()
        } else {
            ShortcutSet::default()
        };
        // Legacy records have no explicit choice and use the current default.
        // A malformed explicit choice falls back to software without resetting
        // unrelated preferences (including routing).
        let browser_gpu = if matches!(record, "22" | "23" | "24") {
            parse_flag(v.next()?).unwrap_or(false)
        } else {
            true
        };
        let storage_mode = if matches!(record, "23" | "24") {
            match v.next()? {
                "parts" => radiance_storage::StorageMode::Parts,
                _ => radiance_storage::StorageMode::Continuous,
            }
        } else {
            radiance_storage::StorageMode::Continuous
        };
        // Unrecognized optional provider IDs must not invalidate routing or
        // unrelated preferences. The default remains the original provider.
        let browser_search_engine = if record == "24" {
            SearchEngine::parse(v.next()?).unwrap_or_default()
        } else {
            SearchEngine::default()
        };
        let version = match record {
            "18" | "19" | "20" | "21" | "22" | "23" | "24" => "17",
            legacy => legacy,
        };
        let (theme, language, max_connections, units) = match version {
            "1" => (None, None, ConnectionLimit::default(), ByteUnits::default()),
            "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14"
            | "15" | "16" | "17" => {
                let theme = match v.next()? {
                    "dark" => Some(ThemeId::dark()),
                    "light" => Some(ThemeId::light()),
                    "system" if matches!(record, "20" | "21" | "22" | "23" | "24") => None,
                    id if matches!(record, "20" | "21" | "22" | "23" | "24") => {
                        Some(ThemeId::parse(id).ok()?)
                    }
                    _ => return None,
                };
                let language = match v.next()? {
                    "system" => None,
                    "es" => Some(LanguageId::spanish()),
                    "en" => Some(LanguageId::english()),
                    id if matches!(record, "20" | "21" | "22" | "23" | "24") => {
                        Some(LanguageId::parse(id).ok()?)
                    }
                    _ => return None,
                };
                let max_connections = ConnectionLimit::new(v.next()?.parse().ok()?)?;
                let units = if version != "2" {
                    match v.next()? {
                        "iec" => ByteUnits::Iec,
                        "si" => ByteUnits::Si,
                        _ => return None,
                    }
                } else {
                    ByteUnits::default()
                };
                (theme, language, max_connections, units)
            }
            _ => return None,
        };
        let graphics = if matches!(
            version,
            "4" | "5"
                | "6"
                | "7"
                | "8"
                | "9"
                | "10"
                | "11"
                | "12"
                | "13"
                | "14"
                | "15"
                | "16"
                | "17"
        ) {
            Backend::parse(v.next()?).unwrap_or_default()
        } else {
            Backend::default()
        };
        let user_agent = if matches!(
            version,
            "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17"
        ) {
            let stored = v.next()?;
            if radiance_http::UserAgent::parse(stored).is_some() {
                stored.to_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let clipboard_autofill = if matches!(
            version,
            "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17"
        ) {
            match v.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            }
        } else {
            true
        };
        let default = *Category::ALL.get(v.next()?.parse::<usize>().ok()?)?;
        let remember = match v.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let last_folder = v.next()?.to_owned();
        let mut rules = std::array::from_fn(|_| Rule::default());
        for rule in &mut rules {
            rule.name = v.next()?.to_owned();
            rule.extensions = v.next()?.to_owned();
            rule.folder = v.next()?.to_owned();
        }
        let (
            speed_limit_enabled,
            speed_limit_kbps,
            quota_enabled,
            quota_mb,
            quota_hours,
            quota_warn,
        ) = if matches!(
            version,
            "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17"
        ) {
            (
                parse_flag(v.next()?)?,
                v.next()?.parse().ok()?,
                parse_flag(v.next()?)?,
                v.next()?.parse().ok()?,
                v.next()?.parse().ok()?,
                parse_flag(v.next()?)?,
            )
        } else {
            (
                false,
                DEFAULT_SPEED_LIMIT_KBPS,
                false,
                DEFAULT_QUOTA_MB,
                DEFAULT_QUOTA_HOURS,
                true,
            )
        };
        let mut notifications = [true; 4];
        if matches!(
            version,
            "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17"
        ) {
            // Order: completed, network failed, restarted, action required.
            for enabled in &mut notifications {
                *enabled = parse_flag(v.next()?)?;
            }
        }
        let minimize_to_tray = if matches!(
            version,
            "9" | "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17"
        ) {
            parse_flag(v.next()?)?
        } else {
            DEFAULT_MINIMIZE_TO_TRAY
        };
        let text_size = if matches!(
            version,
            "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17"
        ) {
            // An unknown display scale must not reset unrelated settings,
            // especially bandwidth quotas and notification preferences.
            TextSize::parse(v.next()?).unwrap_or_default()
        } else {
            TextSize::default()
        };
        let (history_layout, partial_directory, preserve_remote_modified) =
            if matches!(version, "11" | "12" | "13" | "14" | "15" | "16" | "17") {
                // Require all fields to be present, but a bad optional setting must
                // not disable valid bandwidth limits or reset unrelated preferences.
                let defaults = HistoryLayout::default();
                let columns = v
                    .next()?
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n <= defaults.columns)
                    .unwrap_or(defaults.columns);
                let actions = v
                    .next()?
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n <= defaults.actions)
                    .unwrap_or(defaults.actions);
                let path = v.next()?;
                (
                    HistoryLayout {
                        columns: columns | 1,
                        actions,
                    },
                    (!path.is_empty() && valid_path(path)).then(|| PathBuf::from(path)),
                    parse_flag(v.next()?).unwrap_or(false),
                )
            } else {
                (HistoryLayout::default(), None, false)
            };
        let clock_format = if matches!(version, "12" | "13" | "14" | "15" | "16" | "17") {
            ClockFormat::parse(v.next()?).unwrap_or_default()
        } else {
            ClockFormat::default()
        };
        let notification_started = if matches!(version, "13" | "14" | "15" | "16" | "17") {
            parse_flag(v.next()?).unwrap_or(true)
        } else {
            true
        };
        let concurrency = |value: Option<&str>, default| {
            value
                .and_then(|value| value.parse::<u8>().ok())
                .filter(|value| (1..=MAX_ACTIVE_DOWNLOADS).contains(value))
                .unwrap_or(default)
        };
        let (max_active_downloads, max_active_per_host) =
            if matches!(version, "14" | "15" | "16" | "17") {
                (
                    concurrency(v.next(), DEFAULT_MAX_ACTIVE_DOWNLOADS),
                    concurrency(v.next(), DEFAULT_MAX_ACTIVE_PER_HOST),
                )
            } else {
                (DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST)
            };
        let max_active_queued = if matches!(version, "15" | "16" | "17") {
            concurrency(v.next(), DEFAULT_MAX_ACTIVE_QUEUED)
        } else {
            DEFAULT_MAX_ACTIVE_QUEUED
        };
        let proxy = if matches!(version, "16" | "17") {
            // A damaged routing record must not enable direct connections.
            let proxy = match v.next() {
                Some("system") => ProxySettings::System,
                Some("direct") => ProxySettings::Direct,
                Some("manual") => read_manual_proxy(&mut v, version == "17")
                    .map_or(ProxySettings::Unavailable, ProxySettings::Manual),
                Some("advanced") if version == "17" => read_advanced_proxy(&mut v)
                    .map_or(ProxySettings::Unavailable, ProxySettings::Advanced),
                Some("pac") if version == "17" => v
                    .next()
                    .filter(|url| valid_pac_url(url))
                    .map_or(ProxySettings::Unavailable, |url| {
                        ProxySettings::Pac(url.to_owned())
                    }),
                _ => ProxySettings::Unavailable,
            };
            if v.next().is_some() {
                ProxySettings::Unavailable
            } else {
                proxy
            }
        } else if v.next().is_none() {
            ProxySettings::Direct
        } else {
            return None;
        };
        let prefs = Self {
            rules,
            default,
            remember,
            browser_enabled,
            browser_gpu,
            browser_memory_saver,
            browser_memory_mode,
            browser_shortcuts,
            browser_search_engine,
            last_folder,
            theme,
            language,
            max_connections,
            max_active_downloads,
            max_active_per_host,
            max_active_queued,
            units,
            graphics,
            text_size,
            history_layout,
            storage_mode,
            partial_directory,
            preserve_remote_modified,
            clock_format,
            user_agent,
            proxy,
            clipboard_autofill,
            speed_limit_enabled,
            speed_limit_kbps,
            quota_enabled,
            quota_mb,
            quota_hours,
            quota_warn,
            notifications,
            notification_started,
            minimize_to_tray,
        };
        prefs.valid().then_some(prefs)
    }
}

fn parse_flag(value: &str) -> Option<bool> {
    match value {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn read_manual_proxy(lines: &mut std::str::Lines<'_>, split: bool) -> Option<ManualProxy> {
    let endpoint = lines.next()?.to_owned();
    let (http, https, requires_auth) = if split {
        (
            parse_flag(lines.next()?)?,
            parse_flag(lines.next()?)?,
            parse_flag(lines.next()?)?,
        )
    } else {
        (true, true, false)
    };
    ManualProxy::new(endpoint, http, https, requires_auth)
}

fn read_advanced_proxy(lines: &mut std::str::Lines<'_>) -> Option<AdvancedProxy> {
    fn route(lines: &mut std::str::Lines<'_>) -> Option<Option<ProxyEndpoint>> {
        let credentials = match lines.next()? {
            "off" => return Some(None),
            "anonymous" => false,
            "authenticated" => true,
            _ => return None,
        };
        Some(Some(ProxyEndpoint::new(
            lines.next()?.to_owned(),
            credentials,
        )?))
    }

    let routes = AdvancedProxy {
        http: route(lines)?,
        https: route(lines)?,
    };
    routes.valid().then_some(routes)
}
