//! Read current and legacy preference record versions.

use crate::{
    app::schedule_time::ClockFormat,
    graphics::{Backend, TextSize},
    profile::formats::Category,
};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, Language},
    resume::Profile,
    theme::Appearance,
};
use std::path::PathBuf;

use super::{
    DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST, FILE_NAME, HistoryLayout,
    MAX_ACTIVE_DOWNLOADS, Preferences, Rule,
    model::{
        DEFAULT_MAX_ACTIVE_QUEUED, DEFAULT_MINIMIZE_TO_TRAY, DEFAULT_QUOTA_HOURS, DEFAULT_QUOTA_MB,
        DEFAULT_SPEED_LIMIT_KBPS, valid_path,
    },
};

const MAX_RECORD: u64 = 65_536;

impl Preferences {
    pub fn load(profile: &Profile) -> Option<Self> {
        let raw =
            crate::profile::read_regular(&profile.directory().join(FILE_NAME), MAX_RECORD).ok()?;
        let mut v = raw.lines();
        let version = v.next()?;
        let (theme, language, max_connections, units) = match version {
            "1" => (
                Appearance::default(),
                None,
                ConnectionLimit::default(),
                ByteUnits::default(),
            ),
            "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14"
            | "15" => {
                let theme = match v.next()? {
                    "dark" => Appearance::Dark,
                    "light" => Appearance::Light,
                    _ => return None,
                };
                let language = match v.next()? {
                    "system" => None,
                    "es" => Some(Language::Spanish),
                    "en" => Some(Language::English),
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
            "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15"
        ) {
            Backend::parse(v.next()?).unwrap_or_default()
        } else {
            Backend::default()
        };
        let user_agent = if matches!(
            version,
            "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15"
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
            "6" | "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15"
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
            "7" | "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15"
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
        if matches!(version, "8" | "9" | "10" | "11" | "12" | "13" | "14" | "15") {
            // Order: completed, network failed, restarted, action required.
            for enabled in &mut notifications {
                *enabled = parse_flag(v.next()?)?;
            }
        }
        let minimize_to_tray = if matches!(version, "9" | "10" | "11" | "12" | "13" | "14" | "15") {
            parse_flag(v.next()?)?
        } else {
            DEFAULT_MINIMIZE_TO_TRAY
        };
        let text_size = if matches!(version, "10" | "11" | "12" | "13" | "14" | "15") {
            // An unknown display scale must not reset unrelated settings,
            // especially bandwidth quotas and notification preferences.
            TextSize::parse(v.next()?).unwrap_or_default()
        } else {
            TextSize::default()
        };
        let (history_layout, partial_directory, preserve_remote_modified) =
            if matches!(version, "11" | "12" | "13" | "14" | "15") {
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
        let clock_format = if matches!(version, "12" | "13" | "14" | "15") {
            ClockFormat::parse(v.next()?).unwrap_or_default()
        } else {
            ClockFormat::default()
        };
        let notification_started = if matches!(version, "13" | "14" | "15") {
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
        let (max_active_downloads, max_active_per_host) = if matches!(version, "14" | "15") {
            (
                concurrency(v.next(), DEFAULT_MAX_ACTIVE_DOWNLOADS),
                concurrency(v.next(), DEFAULT_MAX_ACTIVE_PER_HOST),
            )
        } else {
            (DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST)
        };
        let max_active_queued = if version == "15" {
            concurrency(v.next(), DEFAULT_MAX_ACTIVE_QUEUED)
        } else {
            DEFAULT_MAX_ACTIVE_QUEUED
        };
        if v.next().is_some() {
            return None;
        }
        let prefs = Self {
            rules,
            default,
            remember,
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
            partial_directory,
            preserve_remote_modified,
            clock_format,
            user_agent,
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
