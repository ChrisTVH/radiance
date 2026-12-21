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
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_RECORD: u64 = 65_536;
static SERIAL: AtomicU64 = AtomicU64::new(0);
pub(crate) const MAX_SPEED_LIMIT_KBPS: u32 = 1_000_000;
pub(crate) const MAX_QUOTA_MB: u32 = 1_000_000;
pub(crate) const MAX_QUOTA_HOURS: u16 = 8_760;
const DEFAULT_SPEED_LIMIT_KBPS: u32 = 1_024;
const DEFAULT_QUOTA_MB: u32 = 200;
const DEFAULT_QUOTA_HOURS: u16 = 5;
const DEFAULT_MINIMIZE_TO_TRAY: bool = false;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub extensions: String,
    pub folder: String,
}

pub(crate) const DEFAULT_MAX_ACTIVE_DOWNLOADS: u8 = 3;
pub(crate) const DEFAULT_MAX_ACTIVE_PER_HOST: u8 = 2;
const DEFAULT_MAX_ACTIVE_QUEUED: u8 = 1;
pub(crate) const MAX_ACTIVE_DOWNLOADS: u8 = 16;

#[derive(Clone, PartialEq, Eq)]
pub struct Preferences {
    pub rules: [Rule; 6],
    pub default: Category,
    pub remember: bool,
    pub last_folder: String,
    pub theme: Appearance,
    pub language: Option<Language>,
    pub max_connections: ConnectionLimit,
    pub max_active_downloads: u8,
    pub max_active_per_host: u8,
    pub max_active_queued: u8,
    pub units: ByteUnits,
    pub graphics: Backend,
    pub text_size: TextSize,
    pub history_layout: HistoryLayout,
    pub partial_directory: Option<PathBuf>,
    pub preserve_remote_modified: bool,
    pub clock_format: ClockFormat,
    pub user_agent: String,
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
    columns: u8,
    actions: u8,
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
            last_folder: String::new(),
            theme: Appearance::default(),
            language: None,
            max_connections: ConnectionLimit::default(),
            max_active_downloads: DEFAULT_MAX_ACTIVE_DOWNLOADS,
            max_active_per_host: DEFAULT_MAX_ACTIVE_PER_HOST,
            max_active_queued: DEFAULT_MAX_ACTIVE_QUEUED,
            units: ByteUnits::default(),
            graphics: Backend::default(),
            text_size: TextSize::default(),
            history_layout: HistoryLayout::default(),
            partial_directory: None,
            preserve_remote_modified: false,
            clock_format: ClockFormat::default(),
            user_agent: String::new(),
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
    pub fn load(profile: &Profile) -> Option<Self> {
        let raw = super::read_regular(&profile.directory().join("categories"), MAX_RECORD).ok()?;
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

    pub fn save(&self, profile: &Profile) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid preferences",
            ));
        }
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = profile
            .directory()
            .join(format!(".categories-{}-{serial}", std::process::id()));
        let mut temp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let result = (|| {
            // Keep the older record layouts when the new setting is at its default.
            let version = if self.max_active_queued != DEFAULT_MAX_ACTIVE_QUEUED {
                15
            } else if self.max_active_downloads != DEFAULT_MAX_ACTIVE_DOWNLOADS
                || self.max_active_per_host != DEFAULT_MAX_ACTIVE_PER_HOST
            {
                14
            } else {
                match (self.notification_started, self.clock_format) {
                    (false, _) => 13,
                    (true, ClockFormat::System) => 11,
                    (true, _) => 12,
                }
            };
            writeln!(
                temp,
                "{version}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
                match self.theme {
                    Appearance::Dark => "dark",
                    Appearance::Light => "light",
                },
                match self.language {
                    None => "system",
                    Some(Language::Spanish) => "es",
                    Some(Language::English) => "en",
                },
                self.max_connections,
                match self.units {
                    ByteUnits::Iec => "iec",
                    ByteUnits::Si => "si",
                },
                self.graphics.id(),
                self.user_agent,
                u8::from(self.clipboard_autofill),
                self.default.index(),
                u8::from(self.remember),
                self.last_folder
            )?;
            for rule in &self.rules {
                writeln!(temp, "{}\n{}\n{}", rule.name, rule.extensions, rule.folder)?;
            }
            writeln!(
                temp,
                "{}\n{}\n{}\n{}\n{}\n{}",
                u8::from(self.speed_limit_enabled),
                self.speed_limit_kbps,
                u8::from(self.quota_enabled),
                self.quota_mb,
                self.quota_hours,
                u8::from(self.quota_warn),
            )?;
            for enabled in self.notifications {
                writeln!(temp, "{}", u8::from(enabled))?;
            }
            writeln!(temp, "{}", u8::from(self.minimize_to_tray))?;
            writeln!(temp, "{}", self.text_size.id())?;
            writeln!(
                temp,
                "{}\n{}\n{}\n{}",
                self.history_layout.columns,
                self.history_layout.actions,
                self.partial_directory
                    .as_deref()
                    .and_then(Path::to_str)
                    .unwrap_or(""),
                u8::from(self.preserve_remote_modified)
            )?;
            if version >= 12 {
                writeln!(temp, "{}", self.clock_format.id())?;
            }
            if version >= 13 {
                writeln!(temp, "{}", u8::from(self.notification_started))?;
            }
            if version >= 14 {
                writeln!(
                    temp,
                    "{}\n{}",
                    self.max_active_downloads, self.max_active_per_host
                )?;
            }
            if version >= 15 {
                writeln!(temp, "{}", self.max_active_queued)?;
            }
            temp.sync_all()?;
            fs::rename(&path, profile.directory().join("categories"))?;
            File::open(profile.directory())?.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }
}

fn parse_flag(value: &str) -> Option<bool> {
    match value {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn custom_extension(value: &str) -> &str {
    value.trim().trim_start_matches('.')
}

fn valid_extension(value: &str) -> bool {
    value.trim().is_empty()
        || custom_extension(value).split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
}

fn valid_path(value: &str) -> bool {
    value.len() <= 4096
        && !value.chars().any(char::is_control)
        && (value.is_empty() || PathBuf::from(value).is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_remember_forgets_the_previous_folder() {
        let mut preferences = Preferences {
            remember: true,
            last_folder: "/tmp".into(),
            ..Preferences::default()
        };
        preferences.set_remember(false);
        assert!(preferences.last_folder.is_empty());
        preferences.set_remember(true);
        assert!(preferences.target(None).is_empty());
    }

    #[test]
    fn a_v1_record_keeps_categories_and_uses_safe_defaults_for_new_settings() {
        let root =
            std::env::temp_dir().join(format!("radiance-settings-v1-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let mut raw = format!("1\n{}\n0\n\n", Category::Music.index());
        for category in Category::ALL {
            if category == Category::Document {
                raw.push_str("Custom documents\nnote\n/var/tmp\n");
            } else {
                raw.push_str("\n\n\n");
            }
        }
        fs::write(profile.directory().join("categories"), raw).unwrap();
        let prefs = Preferences::load(&profile).unwrap();
        assert_eq!(prefs.theme, Appearance::Dark);
        assert_eq!(prefs.language, None);
        assert_eq!(prefs.max_connections.get(), 4);
        assert_eq!(prefs.units, ByteUnits::Iec);
        assert_eq!(prefs.graphics, Backend::Vulkan);
        assert_eq!(prefs.default, Category::Music);
        assert!(!prefs.remember);
        assert_eq!(prefs.rule(Category::Document).extensions, "note");
        prefs.save(&profile).unwrap();
        assert_eq!(
            Preferences::load(&profile)
                .unwrap()
                .rule(Category::Document)
                .folder,
            "/var/tmp"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_v2_record_defaults_to_iec_without_losing_other_preferences() {
        let root =
            std::env::temp_dir().join(format!("radiance-settings-v2-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let mut raw = format!("2\nlight\nes\n16\n{}\n0\n\n", Category::Music.index());
        raw.push_str(&"\n\n\n".repeat(Category::ALL.len()));
        fs::write(profile.directory().join("categories"), raw).unwrap();
        let prefs = Preferences::load(&profile).unwrap();
        assert_eq!(prefs.theme, Appearance::Light);
        assert_eq!(prefs.language, Some(Language::Spanish));
        assert_eq!(prefs.max_connections.get(), 16);
        assert_eq!(prefs.units, ByteUnits::Iec);
        assert_eq!(prefs.graphics, Backend::Vulkan);
        assert_eq!(prefs.default, Category::Music);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn v3_and_unknown_graphics_preserve_preferences() {
        let root =
            std::env::temp_dir().join(format!("radiance-settings-graphics-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        for (version, graphics_line) in [(3, ""), (4, "unknown\n")] {
            let mut raw = format!(
                "{version}\nlight\nes\n8\nsi\n{graphics_line}{}\n1\n/var/tmp\n",
                Category::Archive.index(),
            );
            raw.push_str(&"\n\n\n".repeat(Category::ALL.len()));
            fs::write(profile.directory().join("categories"), raw).unwrap();
            let prefs = Preferences::load(&profile).unwrap();
            assert_eq!(prefs.graphics, Backend::Vulkan);
            assert!(prefs.user_agent.is_empty());
            assert_eq!(prefs.language, Some(Language::Spanish));
            assert_eq!(prefs.units, ByteUnits::Si);
            assert_eq!(prefs.max_connections.get(), 8);
            assert_eq!(prefs.last_folder, "/var/tmp");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_v5_profile_uses_clipboard_autofill_by_default() {
        let root =
            std::env::temp_dir().join(format!("radiance-settings-v5-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let mut raw = format!(
            "5\nlight\nes\n16\nsi\nopengl\nExample/1\n{}\n1\n/var/tmp\n",
            Category::Archive.index(),
        );
        raw.push_str(&"\n\n\n".repeat(Category::ALL.len()));
        fs::write(profile.directory().join("categories"), raw).unwrap();
        let prefs = Preferences::load(&profile).unwrap();
        assert!(prefs.clipboard_autofill);
        assert_eq!(prefs.user_agent, "Example/1");
        assert_eq!(prefs.graphics, Backend::OpenGl);
        assert_eq!(prefs.last_folder, "/var/tmp");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn v6_keeps_clipboard_and_connection_preferences_and_migrates_to_v11() {
        let root =
            std::env::temp_dir().join(format!("radiance-settings-v6-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        let mut raw = format!(
            "6\nlight\nes\n16\nsi\nopengl\nExample/1\n0\n{}\n1\n/var/tmp\n",
            Category::Archive.index(),
        );
        raw.push_str(&"\n\n\n".repeat(Category::ALL.len()));
        fs::write(&path, raw).unwrap();
        let mut prefs = Preferences::load(&profile).unwrap();
        assert!(!prefs.clipboard_autofill);
        assert_eq!(prefs.max_connections.get(), 16);
        assert_eq!(prefs.user_agent, "Example/1");
        assert!(!prefs.speed_limit_enabled);
        assert_eq!(prefs.speed_limit_kbps, 1_024);
        assert!(!prefs.quota_enabled);
        assert_eq!(prefs.quota_mb, 200);
        assert_eq!(prefs.quota_hours, 5);
        assert!(prefs.quota_warn);

        prefs.speed_limit_enabled = true;
        prefs.speed_limit_kbps = MAX_SPEED_LIMIT_KBPS;
        prefs.quota_enabled = true;
        prefs.quota_mb = 275;
        prefs.quota_hours = 10;
        prefs.quota_warn = false;
        prefs.save(&profile).unwrap();
        let valid = fs::read_to_string(&path).unwrap();
        assert!(valid.starts_with("11\n"));
        assert!(Preferences::load(&profile).unwrap() == prefs);

        prefs.quota_hours = 0;
        assert_eq!(
            prefs.save(&profile).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), valid);

        let malformed = format!(
            "{}\n2\n100\n127\n15\n\n0\n",
            valid.strip_suffix("\n0\n100\n127\n15\n\n0\n").unwrap()
        );
        fs::write(&path, malformed).unwrap();
        assert!(Preferences::load(&profile).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn v8_keeps_notifications_without_enabling_tray_on_upgrade() {
        let directory =
            std::env::temp_dir().join(format!("radiance-settings-v8-{}", std::process::id()));
        let profile = Profile::open(&directory).unwrap();
        let prefs = Preferences {
            notifications: [false, true, false, true],
            minimize_to_tray: true,
            ..Preferences::default()
        };
        prefs.save(&profile).unwrap();
        let path = profile.directory().join("categories");
        let raw = fs::read_to_string(&path).unwrap();
        let legacy = raw
            .strip_suffix("1\n100\n127\n15\n\n0\n")
            .unwrap()
            .replacen("11\n", "8\n", 1);
        fs::write(path, legacy).unwrap();
        let restored = Preferences::load(&profile).unwrap();
        assert_eq!(restored.notifications, prefs.notifications);
        assert!(!restored.minimize_to_tray);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn v7_enables_notifications_and_v11_preserves_independent_choices() {
        let root =
            std::env::temp_dir().join(format!("radiance-settings-v7-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        let mut raw = format!(
            "7\nlight\nes\n16\nsi\nopengl\nExample/1\n0\n{}\n1\n/var/tmp\n",
            Category::Archive.index(),
        );
        raw.push_str(&"\n\n\n".repeat(Category::ALL.len()));
        raw.push_str("1\n1400\n1\n640\n7\n0\n");
        fs::write(&path, raw).unwrap();

        let mut prefs = Preferences::load(&profile).unwrap();
        assert_eq!(prefs.notifications, [true; 4]);
        assert_eq!(prefs.max_connections.get(), 16);
        assert!(!prefs.clipboard_autofill);
        assert!(prefs.speed_limit_enabled && prefs.quota_enabled);
        assert_eq!(prefs.speed_limit_kbps, 1400);
        assert_eq!(prefs.quota_mb, 640);
        assert_eq!(prefs.quota_hours, 7);
        assert!(!prefs.quota_warn);
        prefs.notifications = [true, false, true, false];
        assert!(!prefs.minimize_to_tray);
        prefs.minimize_to_tray = true;
        prefs.save(&profile).unwrap();
        assert!(Preferences::load(&profile).unwrap() == prefs);
        let valid = fs::read_to_string(&path).unwrap();
        assert!(valid.starts_with("11\n") && valid.ends_with("1\n0\n1\n0\n1\n100\n127\n15\n\n0\n"));
        fs::write(&path, valid.strip_suffix("0\n").unwrap()).unwrap();
        assert!(Preferences::load(&profile).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_visibility_and_download_file_preferences_roundtrip() {
        let root =
            std::env::temp_dir().join(format!("radiance-history-layout-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let mut prefs = Preferences {
            partial_directory: Some(PathBuf::from("/tmp/radiance-parciales")),
            preserve_remote_modified: true,
            ..Preferences::default()
        };
        prefs.history_layout.set_column(0, false);
        prefs.history_layout.set_column(3, false);
        prefs.history_layout.set_action(1, false);
        prefs.history_layout.set_action(99, false);
        prefs.save(&profile).unwrap();
        let restored = Preferences::load(&profile).unwrap();
        assert!(restored == prefs);
        assert!(restored.history_layout.column(0));
        assert!(!restored.history_layout.column(3));
        assert!(!restored.history_layout.action(1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn damaged_v11_field_does_not_disable_limits_or_reset_other_settings() {
        let root =
            std::env::temp_dir().join(format!("radiance-v11-recovery-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        let prefs = Preferences {
            history_layout: HistoryLayout {
                columns: 3,
                actions: 2,
            },
            partial_directory: Some(PathBuf::from("/tmp/partials")),
            preserve_remote_modified: true,
            speed_limit_enabled: true,
            quota_enabled: true,
            quota_mb: 321,
            ..Preferences::default()
        };
        prefs.save(&profile).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        let mut invalid = prefs.clone();
        invalid.partial_directory = Some(PathBuf::from("relative"));
        assert_eq!(
            invalid.save(&profile).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        let base = raw.strip_suffix("3\n2\n/tmp/partials\n1\n").unwrap();
        for (field, value) in [
            (0, "128"),
            (0, "bad"),
            (1, "16"),
            (2, "relative"),
            (3, "bad"),
        ] {
            let mut fields = ["3", "2", "/tmp/partials", "1"];
            fields[field] = value;
            fs::write(&path, format!("{}{}\n", base, fields.join("\n"))).unwrap();
            let mut expected = prefs.clone();
            match field {
                0 => expected.history_layout.columns = HistoryLayout::default().columns,
                1 => expected.history_layout.actions = HistoryLayout::default().actions,
                2 => expected.partial_directory = None,
                _ => expected.preserve_remote_modified = false,
            }
            assert!(Preferences::load(&profile).unwrap() == expected);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn clock_format_roundtrips_and_unknown_override_keeps_other_settings() {
        let root =
            std::env::temp_dir().join(format!("radiance-clock-format-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        let system = Preferences {
            quota_enabled: true,
            quota_mb: 543,
            preserve_remote_modified: true,
            ..Preferences::default()
        };
        system.save(&profile).unwrap();
        let legacy = fs::read_to_string(&path).unwrap();
        assert!(legacy.starts_with("11\n"));
        assert!(Preferences::load(&profile).unwrap() == system);
        for clock_format in [ClockFormat::H12, ClockFormat::H24] {
            let prefs = Preferences {
                clock_format,
                ..system.clone()
            };
            prefs.save(&profile).unwrap();
            let raw = fs::read_to_string(&path).unwrap();
            assert!(raw.starts_with("12\n"));
            assert!(Preferences::load(&profile).unwrap() == prefs);
        }

        let raw = legacy.replacen("11\n", "12\n", 1);
        fs::write(&path, format!("{raw}unknown\n")).unwrap();
        assert!(Preferences::load(&profile).unwrap() == system);
        fs::write(&path, raw).unwrap();
        assert!(Preferences::load(&profile).is_none());
        system.save(&profile).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), legacy);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrency_migrates_and_bad_fields_fall_back_independently() {
        let root =
            std::env::temp_dir().join(format!("radiance-concurrency-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        let legacy = Preferences {
            notification_started: false,
            speed_limit_enabled: true,
            ..Preferences::default()
        };
        legacy.save(&profile).unwrap();
        assert!(fs::read_to_string(&path).unwrap().starts_with("13\n"));
        assert!(Preferences::load(&profile).unwrap() == legacy);
        let changed = Preferences {
            max_active_downloads: 7,
            max_active_per_host: 12,
            ..legacy.clone()
        };
        changed.save(&profile).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("14\n"));
        assert!(Preferences::load(&profile).unwrap() == changed);
        let base = text.strip_suffix("7\n12\n").unwrap();
        for (suffix, global, host) in [
            ("bad\n12\n", DEFAULT_MAX_ACTIVE_DOWNLOADS, 12),
            ("7\n17\n", 7, DEFAULT_MAX_ACTIVE_PER_HOST),
            ("7\n", 7, DEFAULT_MAX_ACTIVE_PER_HOST),
        ] {
            fs::write(&path, format!("{base}{suffix}")).unwrap();
            assert!(
                Preferences::load(&profile).unwrap()
                    == Preferences {
                        max_active_downloads: global,
                        max_active_per_host: host,
                        ..legacy.clone()
                    }
            );
        }
        let queued = Preferences {
            max_active_queued: 4,
            ..changed.clone()
        };
        queued.save(&profile).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("15\n"));
        assert!(Preferences::load(&profile).unwrap() == queued);
        let base = text.strip_suffix("4\n").unwrap();
        for suffix in ["0\n", "17\n", ""] {
            fs::write(&path, format!("{base}{suffix}")).unwrap();
            assert!(Preferences::load(&profile).unwrap() == changed);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn started_notification_migrates_independently_of_existing_flags_and_clock() {
        let root = std::env::temp_dir().join(format!(
            "radiance-started-notification-{}",
            std::process::id()
        ));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        for (clock_format, version) in [(ClockFormat::System, "11"), (ClockFormat::H24, "12")] {
            let enabled = Preferences {
                clock_format,
                notifications: [false, true, false, true],
                quota_enabled: true,
                ..Preferences::default()
            };
            enabled.save(&profile).unwrap();
            let before = fs::read_to_string(&path).unwrap();
            assert_eq!(before.lines().next(), Some(version));
            assert!(Preferences::load(&profile).unwrap() == enabled);

            let disabled = Preferences {
                notification_started: false,
                ..enabled.clone()
            };
            disabled.save(&profile).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.starts_with("13\n") && saved.ends_with("0\n"));
            assert!(Preferences::load(&profile).unwrap() == disabled);

            let base = saved.strip_suffix("0\n").unwrap();
            fs::write(&path, format!("{base}unknown\n")).unwrap();
            assert!(Preferences::load(&profile).unwrap() == enabled);
            enabled.save(&profile).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn text_size_roundtrips_and_v9_keeps_the_system_default() {
        let root = std::env::temp_dir().join(format!("radiance-text-size-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let path = profile.directory().join("categories");
        for (size, scale) in TextSize::ALL
            .into_iter()
            .zip([1.0, 1.1, 1.25, 1.5, 1.75, 2.0])
        {
            let prefs = Preferences {
                text_size: size,
                minimize_to_tray: true,
                ..Preferences::default()
            };
            prefs.save(&profile).unwrap();
            let restored = Preferences::load(&profile).unwrap();
            assert!(restored == prefs);
            assert_eq!(restored.text_size.factor(), scale);
        }
        let raw = fs::read_to_string(&path).unwrap();
        let raw = raw
            .strip_suffix("127\n15\n\n0\n")
            .unwrap()
            .replacen("11\n", "10\n", 1);
        let v9 = raw
            .strip_suffix("200\n")
            .unwrap()
            .replacen("10\n", "9\n", 1);
        fs::write(&path, v9).unwrap();
        let restored = Preferences::load(&profile).unwrap();
        assert_eq!(restored.text_size, TextSize::Default);
        assert!(restored.minimize_to_tray);
        let unknown = format!("{}250\n", raw.strip_suffix("200\n").unwrap());
        fs::write(&path, unknown).unwrap();
        assert!(Preferences::load(&profile).unwrap() == restored);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn custom_extensions_and_folders_survive_reload() {
        let root =
            std::env::temp_dir().join(format!("radiance-category-test-{}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let mut prefs = Preferences {
            default: Category::Music,
            theme: Appearance::Light,
            language: Some(Language::Spanish),
            max_connections: ConnectionLimit::new(24).unwrap(),
            units: ByteUnits::Si,
            graphics: Backend::OpenGl,
            user_agent: "RadianceFixture/2.0 (Custom)".into(),
            ..Preferences::default()
        };
        prefs.rule_mut(Category::Document).extensions = "conf, .note, .backup.zz".into();
        prefs.rule_mut(Category::Archive).extensions = "zz".into();
        prefs.rule_mut(Category::Document).name = "My documents".into();
        prefs.rule_mut(Category::Document).folder = root.to_string_lossy().into_owned();
        prefs.save(&profile).unwrap();
        let recovered = Preferences::load(&profile).unwrap();
        assert_eq!(recovered.theme, Appearance::Light);
        assert_eq!(recovered.language, Some(Language::Spanish));
        assert_eq!(recovered.max_connections.get(), 24);
        assert_eq!(recovered.units, ByteUnits::Si);
        assert_eq!(recovered.graphics, Backend::OpenGl);
        assert_eq!(recovered.user_agent, "RadianceFixture/2.0 (Custom)");
        assert_eq!(
            recovered.classify(Path::new("README.NOTE")),
            Category::Document
        );
        assert_eq!(
            recovered.classify(Path::new("without-extension")),
            Category::Music
        );
        assert_eq!(recovered.classify(Path::new("photo.JPG")), Category::Other);
        assert_eq!(
            recovered.classify(Path::new("my.BACKUP.ZZ")),
            Category::Document
        );
        assert_eq!(recovered.classify(Path::new("my.zz")), Category::Archive);
        assert!(!valid_extension("tar..madeup"));
        assert!(!valid_extension("*"));
        assert_eq!(recovered.rule(Category::Document).name, "My documents");
        assert_eq!(
            recovered.target(Some(Category::Document)),
            root.to_string_lossy()
        );
        assert!(recovered.target(Some(Category::Video)).is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
