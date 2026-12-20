use crate::{graphics::Backend, profile::formats::Category};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, Language},
    resume::Profile,
    theme::Appearance,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_RECORD: u64 = 65_536;
static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub extensions: String,
    pub folder: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Preferences {
    pub rules: [Rule; 6],
    pub default: Category,
    pub remember: bool,
    pub last_folder: String,
    pub theme: Appearance,
    pub language: Option<Language>,
    pub max_connections: ConnectionLimit,
    pub units: ByteUnits,
    pub graphics: Backend,
    pub user_agent: String,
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
            units: ByteUnits::default(),
            graphics: Backend::default(),
            user_agent: String::new(),
        }
    }
}

impl Preferences {
    pub fn load(profile: &Profile) -> Option<Self> {
        let mut raw = String::new();
        File::open(profile.directory().join("categories"))
            .ok()?
            .take(MAX_RECORD + 1)
            .read_to_string(&mut raw)
            .ok()?;
        if raw.len() as u64 > MAX_RECORD {
            return None;
        }
        let mut v = raw.lines();
        let version = v.next()?;
        let (theme, language, max_connections, units) = match version {
            "1" => (
                Appearance::default(),
                None,
                ConnectionLimit::default(),
                ByteUnits::default(),
            ),
            "2" | "3" | "4" | "5" => {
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
        let graphics = if matches!(version, "4" | "5") {
            Backend::parse(v.next()?).unwrap_or_default()
        } else {
            Backend::default()
        };
        let user_agent = if version == "5" {
            let stored = v.next()?;
            if radiance_http::UserAgent::parse(stored).is_some() {
                stored.to_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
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
            units,
            graphics,
            user_agent,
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
        self.valid_categories() && self.valid_user_agent()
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
                "invalid category preferences",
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
            writeln!(
                temp,
                "5\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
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
                self.default.index(),
                u8::from(self.remember),
                self.last_folder
            )?;
            for rule in &self.rules {
                writeln!(temp, "{}\n{}\n{}", rule.name, rule.extensions, rule.folder)?;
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
