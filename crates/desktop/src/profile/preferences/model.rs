//! Preference types, defaults, validation, and category rules.

use crate::{
    app::schedule_time::ClockFormat,
    graphics::{Backend, TextSize},
    profile::{formats::Category, proxy::ProxySettings},
};
use radiance_browser::{SearchEngine, ShortcutSet};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, LanguageId},
    theme::ThemeId,
};
use std::path::{Path, PathBuf};

pub(crate) const MAX_SPEED_LIMIT_KBPS: u32 = 1_000_000;
pub(crate) const MAX_QUOTA_MB: u32 = 1_000_000;
pub(crate) const MAX_QUOTA_HOURS: u16 = 8_760;
pub(super) const DEFAULT_SPEED_LIMIT_KBPS: u32 = 1_024;
pub(super) const DEFAULT_QUOTA_MB: u32 = 200;
pub(super) const DEFAULT_QUOTA_HOURS: u16 = 5;
pub(super) const DEFAULT_MINIMIZE_TO_TRAY: bool = false;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Rule {
    // Legacy preference field retained for lossless record round-tripping.
    // Category labels now come exclusively from the presentation catalog.
    pub name: String,
    pub extensions: String,
    pub folder: String,
}

pub(crate) const DEFAULT_MAX_ACTIVE_DOWNLOADS: u8 = 3;
pub(crate) const DEFAULT_MAX_ACTIVE_PER_HOST: u8 = 2;
pub(super) const DEFAULT_MAX_ACTIVE_QUEUED: u8 = 1;
pub(crate) const MAX_ACTIVE_DOWNLOADS: u8 = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowserMemoryMode {
    Moderate,
    #[default]
    Balanced,
    Maximum,
}

impl BrowserMemoryMode {
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Moderate => "moderate",
            Self::Balanced => "balanced",
            Self::Maximum => "maximum",
        }
    }

    pub(super) fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "moderate" => Self::Moderate,
            "balanced" => Self::Balanced,
            "maximum" => Self::Maximum,
            _ => return None,
        })
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) const fn inactivity(self) -> std::time::Duration {
        let minutes = match self {
            Self::Moderate => 30,
            Self::Balanced => 10,
            Self::Maximum => 3,
        };
        std::time::Duration::from_secs(minutes * 60)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Preferences {
    pub rules: [Rule; 6],
    pub default: Category,
    pub remember: bool,
    pub browser_enabled: bool,
    pub browser_gpu: bool,
    pub browser_memory_saver: bool,
    pub browser_memory_mode: BrowserMemoryMode,
    pub browser_shortcuts: ShortcutSet,
    pub browser_search_engine: SearchEngine,
    pub last_folder: String,
    pub theme: Option<ThemeId>,
    pub language: Option<LanguageId>,
    pub max_connections: ConnectionLimit,
    pub max_active_downloads: u8,
    pub max_active_per_host: u8,
    pub max_active_queued: u8,
    pub units: ByteUnits,
    pub graphics: Backend,
    pub text_size: TextSize,
    pub history_layout: HistoryLayout,
    pub storage_mode: radiance_storage::StorageMode,
    pub partial_directory: Option<PathBuf>,
    pub preserve_remote_modified: bool,
    pub clock_format: ClockFormat,
    pub user_agent: String,
    pub(crate) proxy: ProxySettings,
    pub clipboard_autofill: bool,
    pub speed_limit_enabled: bool,
    pub speed_limit_kbps: u32,
    pub quota_enabled: bool,
    pub quota_mb: u32,
    pub quota_hours: u16,
    pub quota_warn: bool,
    pub notifications: [bool; 4],
    pub notification_started: bool,
    pub minimize_to_tray: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HistoryLayout {
    pub(super) columns: u8,
    pub(super) actions: u8,
}

impl Default for HistoryLayout {
    fn default() -> Self {
        Self {
            columns: 127,
            actions: 15,
        }
    }
}

impl HistoryLayout {
    pub fn column(self, index: usize) -> bool {
        index == 0 || (index < 7 && self.columns & (1 << index) != 0)
    }

    pub fn action(self, index: usize) -> bool {
        index < 4 && self.actions & (1 << index) != 0
    }

    pub fn set_column(&mut self, index: usize, shown: bool) {
        if (1..7).contains(&index) {
            self.columns = (self.columns & !(1 << index)) | (u8::from(shown) << index);
        }
    }

    pub fn set_action(&mut self, index: usize, shown: bool) {
        if index < 4 {
            self.actions = (self.actions & !(1 << index)) | (u8::from(shown) << index);
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            rules: std::array::from_fn(|_| Rule::default()),
            default: Category::Other,
            remember: true,
            browser_enabled: true,
            browser_gpu: true,
            browser_memory_saver: true,
            browser_memory_mode: BrowserMemoryMode::Balanced,
            browser_shortcuts: ShortcutSet::default(),
            browser_search_engine: SearchEngine::default(),
            last_folder: String::new(),
            theme: None,
            language: None,
            max_connections: ConnectionLimit::default(),
            max_active_downloads: DEFAULT_MAX_ACTIVE_DOWNLOADS,
            max_active_per_host: DEFAULT_MAX_ACTIVE_PER_HOST,
            max_active_queued: DEFAULT_MAX_ACTIVE_QUEUED,
            units: ByteUnits::default(),
            graphics: Backend::default(),
            text_size: TextSize::default(),
            history_layout: HistoryLayout::default(),
            storage_mode: radiance_storage::StorageMode::Continuous,
            partial_directory: None,
            preserve_remote_modified: false,
            clock_format: ClockFormat::default(),
            user_agent: String::new(),
            proxy: ProxySettings::default(),
            clipboard_autofill: true,
            speed_limit_enabled: false,
            speed_limit_kbps: DEFAULT_SPEED_LIMIT_KBPS,
            quota_enabled: false,
            quota_mb: DEFAULT_QUOTA_MB,
            quota_hours: DEFAULT_QUOTA_HOURS,
            quota_warn: true,
            notifications: [true; 4],
            notification_started: true,
            minimize_to_tray: DEFAULT_MINIMIZE_TO_TRAY,
        }
    }
}

impl Preferences {
    pub fn rule(&self, category: Category) -> &Rule {
        &self.rules[category.index()]
    }

    pub fn rule_mut(&mut self, category: Category) -> &mut Rule {
        &mut self.rules[category.index()]
    }

    pub fn valid(&self) -> bool {
        (1..=MAX_ACTIVE_DOWNLOADS).contains(&self.max_active_downloads)
            && (1..=MAX_ACTIVE_DOWNLOADS).contains(&self.max_active_per_host)
            && (1..=MAX_ACTIVE_DOWNLOADS).contains(&self.max_active_queued)
            && self.valid_categories()
            && self.valid_user_agent()
            && self.proxy.valid()
            && self.partial_directory.as_ref().is_none_or(|path| {
                path.to_str()
                    .is_some_and(|value| !value.is_empty() && valid_path(value))
            })
            && (1..=MAX_SPEED_LIMIT_KBPS).contains(&self.speed_limit_kbps)
            && (1..=MAX_QUOTA_MB).contains(&self.quota_mb)
            && (1..=MAX_QUOTA_HOURS).contains(&self.quota_hours)
    }

    pub fn valid_user_agent(&self) -> bool {
        radiance_http::UserAgent::parse(&self.user_agent).is_some()
    }

    pub fn valid_categories(&self) -> bool {
        self.rules.iter().all(|rule| {
            rule.name.len() <= 96
                && !rule.name.chars().any(char::is_control)
                && valid_path(&rule.folder)
                && rule.extensions.len() <= 512
                && rule.extensions.split(',').all(valid_extension)
        }) && valid_path(&self.last_folder)
    }

    pub fn classify(&self, path: &Path) -> Category {
        let name = path
            .file_name()
            .map(|name| name.as_encoded_bytes())
            .unwrap_or_default();
        let mut custom = None;
        let mut longest = 0;
        for category in Category::ALL {
            for suffix in self
                .rule(category)
                .extensions
                .split(',')
                .map(custom_extension)
            {
                if suffix.len() > longest
                    && name
                        .len()
                        .checked_sub(suffix.len() + 1)
                        .is_some_and(|start| {
                            start > 0
                                && name[start] == b'.'
                                && name[start + 1..].eq_ignore_ascii_case(suffix.as_bytes())
                        })
                {
                    longest = suffix.len();
                    custom = Some(category);
                }
            }
        }
        custom
            .or_else(|| crate::profile::formats::known_category(path))
            .unwrap_or(self.default)
    }

    pub fn set_remember(&mut self, remember: bool) {
        self.remember = remember;
        if !remember {
            self.last_folder.clear();
        }
    }

    pub fn target(&self, category: Option<Category>) -> String {
        let category_folder = &self.rule(category.unwrap_or(self.default)).folder;
        if !category_folder.is_empty() && Path::new(category_folder).is_dir() {
            return category_folder.clone();
        }
        self.remembered_folder()
            .and_then(Path::to_str)
            .unwrap_or_default()
            .to_owned()
    }

    pub fn remembered_folder(&self) -> Option<&Path> {
        let folder = Path::new(&self.last_folder);
        (self.remember && folder.is_absolute() && folder.is_dir()).then_some(folder)
    }
}

fn custom_extension(value: &str) -> &str {
    value.trim().trim_start_matches('.')
}

pub(super) fn valid_extension(value: &str) -> bool {
    // Extensions are stored verbatim as one line in the profile.
    if value.contains(['\r', '\n']) {
        return false;
    }
    value.trim().is_empty()
        || custom_extension(value).split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
}

pub(super) fn valid_path(value: &str) -> bool {
    value.len() <= 4096
        && !value.chars().any(char::is_control)
        && (value.is_empty() || PathBuf::from(value).is_absolute())
}
