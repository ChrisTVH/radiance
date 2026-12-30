use crate::{
    app::schedule_time::ClockFormat,
    graphics::{Backend, TextSize},
    profile::formats::Category,
};
use radiance_browser::{ShortcutAction, ShortcutSet};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, LanguageId},
    resume::Profile,
    theme::ThemeId,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use super::{
    DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST, HistoryLayout, MAX_SPEED_LIMIT_KBPS,
    Preferences, model::valid_extension,
};

#[test]
fn proxy_routing_at_startup_distinguishes_missing_and_unreadable_preferences() {
    use crate::{app::App, profile::proxy::ProxySettings, runtime::worker::Engine};

    let root = std::env::temp_dir().join(format!("radiance-proxy-startup-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let restored = || {
        App::with_profile(Engine::Real, Some(profile.clone()))
            .preferences
            .proxy
    };

    assert!(restored() == ProxySettings::Direct);
    Preferences {
        proxy: ProxySettings::System,
        ..legacy_defaults()
    }
    .save(&profile)
    .unwrap();
    assert!(restored() == ProxySettings::System);

    // Damage an unrelated field before the saved routing policy.
    let data = fs::read_to_string(&path).unwrap();
    let mut fields: Vec<_> = data.lines().collect();
    fields[1] = "invalid-theme";
    let damaged = fields.join("\n");
    fs::write(&path, &damaged).unwrap();
    assert!(restored() == ProxySettings::Unavailable);
    assert_eq!(fs::read_to_string(&path).unwrap(), damaged);

    // An existing record that cannot be decoded is not a first run either.
    fs::write(&path, [0xff]).unwrap();
    assert!(restored() == ProxySettings::Unavailable);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_browser_flag_round_trips_with_non_default_routing() {
    use crate::profile::proxy::ProxySettings;

    let root =
        std::env::temp_dir().join(format!("radiance-settings-browser-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let mut settings = Preferences {
        proxy: ProxySettings::System,
        ..legacy_defaults()
    };
    settings.save(&profile).unwrap();
    assert!(fs::read_to_string(&path).unwrap().starts_with("16\n"));
    assert!(Preferences::load(&profile).unwrap().browser_enabled);
    assert!(Preferences::load(&profile).unwrap().browser_shortcuts == ShortcutSet::default());
    settings.browser_enabled = false;
    settings.save(&profile).unwrap();
    assert!(fs::read_to_string(&path).unwrap().starts_with("18\n0\n"));
    assert!(Preferences::load(&profile).unwrap() == settings);
    settings.browser_memory_saver = false;
    settings.browser_memory_mode = super::BrowserMemoryMode::Maximum;
    settings.save(&profile).unwrap();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .starts_with("19\n0\n0\nmaximum\n")
    );
    assert!(Preferences::load(&profile).unwrap() == settings);
    settings.browser_enabled = true;
    settings.save(&profile).unwrap();
    assert!(Preferences::load(&profile).unwrap() == settings);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn disabling_remember_forgets_the_previous_folder() {
    let mut preferences = Preferences {
        remember: true,
        last_folder: "/tmp".into(),
        ..legacy_defaults()
    };
    preferences.set_remember(false);
    assert!(preferences.last_folder.is_empty());
    preferences.set_remember(true);
    assert!(preferences.target(None).is_empty());
}

#[test]
fn a_v1_record_keeps_categories_and_uses_safe_defaults_for_new_settings() {
    let root = std::env::temp_dir().join(format!("radiance-settings-v1-{}", std::process::id()));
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
    assert_eq!(prefs.theme, None);
    assert_eq!(prefs.language, None);
    assert!(prefs.browser_shortcuts == ShortcutSet::default());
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
    let root = std::env::temp_dir().join(format!("radiance-settings-v2-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut raw = format!("2\nlight\nes\n16\n{}\n0\n\n", Category::Music.index());
    raw.push_str(&"\n\n\n".repeat(Category::ALL.len()));
    fs::write(profile.directory().join("categories"), raw).unwrap();
    let prefs = Preferences::load(&profile).unwrap();
    assert_eq!(prefs.theme, Some(ThemeId::light()));
    assert_eq!(prefs.language, Some(LanguageId::spanish()));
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
        assert_eq!(prefs.language, Some(LanguageId::spanish()));
        assert_eq!(prefs.units, ByteUnits::Si);
        assert_eq!(prefs.max_connections.get(), 8);
        assert_eq!(prefs.last_folder, "/var/tmp");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_v5_profile_uses_clipboard_autofill_by_default() {
    let root = std::env::temp_dir().join(format!("radiance-settings-v5-{}", std::process::id()));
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
    let root = std::env::temp_dir().join(format!("radiance-settings-v6-{}", std::process::id()));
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
        ..legacy_defaults()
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
    let root = std::env::temp_dir().join(format!("radiance-settings-v7-{}", std::process::id()));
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
    let root = std::env::temp_dir().join(format!("radiance-history-layout-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut prefs = Preferences {
        partial_directory: Some(PathBuf::from("/tmp/radiance-parciales")),
        preserve_remote_modified: true,
        ..legacy_defaults()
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
    let root = std::env::temp_dir().join(format!("radiance-v11-recovery-{}", std::process::id()));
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
        ..legacy_defaults()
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
    let root = std::env::temp_dir().join(format!("radiance-clock-format-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let system = Preferences {
        quota_enabled: true,
        quota_mb: 543,
        preserve_remote_modified: true,
        ..legacy_defaults()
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
    let root = std::env::temp_dir().join(format!("radiance-concurrency-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let legacy = Preferences {
        notification_started: false,
        speed_limit_enabled: true,
        ..legacy_defaults()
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
            ..legacy_defaults()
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
            ..legacy_defaults()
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
    let root = std::env::temp_dir().join(format!("radiance-category-test-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut prefs = Preferences {
        default: Category::Music,
        theme: Some(ThemeId::light()),
        language: Some(LanguageId::spanish()),
        max_connections: ConnectionLimit::new(24).unwrap(),
        units: ByteUnits::Si,
        graphics: Backend::OpenGl,
        user_agent: "RadianceFixture/2.0 (Custom)".into(),
        ..legacy_defaults()
    };
    prefs.rule_mut(Category::Document).extensions = "conf, .note, .backup.zz".into();
    prefs.rule_mut(Category::Archive).extensions = "zz".into();
    prefs.rule_mut(Category::Document).name = "My documents".into();
    prefs.rule_mut(Category::Document).folder = root.to_string_lossy().into_owned();
    prefs.save(&profile).unwrap();
    let recovered = Preferences::load(&profile).unwrap();
    assert_eq!(recovered.theme, Some(ThemeId::light()));
    assert_eq!(recovered.language, Some(LanguageId::spanish()));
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

#[test]
fn multiline_extensions_cannot_replace_the_saved_preferences() {
    let root = std::env::temp_dir().join(format!(
        "radiance-settings-extensions-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut saved = legacy_defaults();
    saved.rule_mut(Category::Document).extensions = ".note,\t.txt".into();
    saved.save(&profile).unwrap();
    assert!(Preferences::load(&profile).unwrap() == saved);
    let mut edited = saved.clone();
    for value in ["note\n", "\n,txt", "note\r\n,txt"] {
        edited.rule_mut(Category::Document).extensions = value.into();
        assert_eq!(
            edited.save(&profile).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(Preferences::load(&profile).unwrap() == saved);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_proxy_migrates_and_each_mode_round_trips() {
    use crate::profile::proxy::{AdvancedProxy, ManualProxy, ProxyEndpoint, ProxySettings};

    let root = std::env::temp_dir().join(format!("radiance-settings-proxy-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let mut prefs = Preferences {
        quota_enabled: true,
        max_active_queued: 2,
        ..legacy_defaults()
    };
    prefs.save(&profile).unwrap();
    let legacy = fs::read_to_string(&path).unwrap();
    assert!(legacy.starts_with("15\n"));
    assert!(Preferences::load(&profile).unwrap().proxy == ProxySettings::Direct);
    let prefix = legacy.replacen("15\n", "16\n", 1);
    let endpoint = "socks5h://proxy.example:1080";
    fs::write(&path, format!("{prefix}manual\n{endpoint}\n")).unwrap();
    assert!(
        Preferences::load(&profile).unwrap().proxy
            == ProxySettings::Manual(ManualProxy::new(endpoint.into(), true, true, false).unwrap())
    );
    for proxy in [
        ProxySettings::System,
        ProxySettings::Manual(ManualProxy::new(endpoint.into(), true, false, true).unwrap()),
        ProxySettings::Advanced(AdvancedProxy {
            http: ProxyEndpoint::new("https://secure.example:8443".into(), true),
            https: ProxyEndpoint::new(endpoint.into(), false),
        }),
        ProxySettings::Pac("https://proxy.example/routing.pac".into()),
    ] {
        prefs.proxy = proxy;
        prefs.save(&profile).unwrap();
        assert!(Preferences::load(&profile).unwrap() == prefs);
    }

    let prefix = legacy.replacen("15\n", "17\n", 1);
    for invalid in [
        "",
        "manual\n",
        "manual\nhttp://proxy.example\n0\n0\n0\n",
        "system\nextra\n",
        "advanced\noff\noff\n",
        "pac\nhttp://proxy.example/routing.pac\n",
    ] {
        fs::write(&path, format!("{prefix}{invalid}")).unwrap();
        let loaded = Preferences::load(&profile).unwrap();
        assert!(loaded.proxy == ProxySettings::Unavailable);
        assert!(loaded.quota_enabled);
        assert_eq!(loaded.max_active_queued, 2);
        loaded.save(&profile).unwrap();
        assert!(Preferences::load(&profile).unwrap() == loaded);
    }

    let saved = fs::read_to_string(&path).unwrap();
    for unsupported in [
        "http://user:fixture@proxy.example:8080",
        "http://proxy.example:3128\r\n",
        "ftp://proxy.example",
        "socks://proxy.example",
    ] {
        prefs.proxy = ProxySettings::Manual(ManualProxy {
            endpoint: unsupported.into(),
            http: true,
            https: true,
            requires_auth: false,
        });
        assert_eq!(
            prefs.save(&profile).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn dynamic_presentation_preferences_round_trip_and_default_to_system() {
    let root = std::env::temp_dir().join(format!(
        "radiance-presentation-prefs-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut settings = Preferences::default();
    assert_eq!(settings.theme, None);
    assert_eq!(settings.language, None);
    settings.save(&profile).unwrap();
    assert!(
        fs::read_to_string(profile.directory().join("categories"))
            .unwrap()
            .starts_with("20\n")
    );
    assert!(Preferences::load(&profile).unwrap() == settings);
    settings.theme = Some(ThemeId::parse("ocean").unwrap());
    settings.language = Some(LanguageId::parse("fr-ca").unwrap());
    settings.save(&profile).unwrap();
    assert!(Preferences::load(&profile).unwrap() == settings);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn custom_browser_shortcuts_round_trip_and_reset_to_the_previous_layout() {
    use crate::profile::proxy::{ManualProxy, ProxySettings};

    let root = std::env::temp_dir().join(format!("radiance-shortcut-prefs-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let mut legacy = Preferences {
        browser_enabled: false,
        browser_memory_saver: false,
        browser_memory_mode: super::BrowserMemoryMode::Maximum,
        theme: Some(ThemeId::parse("ocean").unwrap()),
        language: Some(LanguageId::parse("fr-ca").unwrap()),
        max_active_queued: 2,
        quota_enabled: true,
        proxy: ProxySettings::Manual(
            ManualProxy::new("socks5h://proxy.example:1080".into(), true, false, true).unwrap(),
        ),
        ..Preferences::default()
    };
    let mut draft = ShortcutSet::default().draft();
    // Exchange two actions and disable another one without introducing
    // a new chord or relying on the parser's choice of spelling.
    draft.swap(0, 1);
    draft[2].clear();
    let custom = ShortcutSet::from_draft(&draft).unwrap();
    assert!(custom != ShortcutSet::default());
    for dynamic_presentation in [true, false] {
        if !dynamic_presentation {
            legacy.theme = Some(ThemeId::dark());
            legacy.language = Some(LanguageId::english());
        }
        legacy.save(&profile).unwrap();
        let earlier = fs::read_to_string(&path).unwrap();
        assert!(earlier.starts_with(if dynamic_presentation { "20\n" } else { "19\n" }));
        assert!(Preferences::load(&profile).unwrap() == legacy);

        let mut settings = legacy.clone();
        settings.browser_shortcuts = custom.clone();
        settings.save_legacy_fixture(&profile).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.starts_with("21\n0\n0\nmaximum\n"));
        assert_eq!(
            raw.lines().nth(4),
            Some(
                ShortcutAction::ALL
                    .map(|action| settings.browser_shortcuts.binding(action))
                    .join("|")
                    .as_str()
            )
        );
        assert!(Preferences::load(&profile).unwrap() == settings);

        // Only the optional shortcut field is invalid; preserve a proxy,
        // quota, theme, language, and browser choices that still decode.
        let mut lines: Vec<_> = raw.lines().collect();
        lines[4] = "not-a-shortcut-record";
        fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        assert!(Preferences::load(&profile).unwrap() == legacy);

        // Restoring defaults returns the file to the exact prior format.
        settings.browser_shortcuts = ShortcutSet::default();
        settings.save_legacy_fixture(&profile).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), earlier);
        assert!(Preferences::load(&profile).unwrap() == legacy);
    }
    fs::remove_dir_all(root).unwrap();
}

// Older-format fixtures explicitly choose the built-in dark theme. New
// profiles default to the system theme and use record 20.
fn legacy_defaults() -> Preferences {
    Preferences {
        theme: Some(ThemeId::dark()),
        ..Preferences::default()
    }
}

#[test]
fn browser_gpu_defaults_on_and_preserves_explicit_disable() {
    use crate::profile::proxy::{ManualProxy, ProxySettings};
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!(
        "radiance-browser-gpu-prefs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut directory = fs::DirBuilder::new();
    #[cfg(unix)]
    directory.mode(0o700);
    directory.create(&root).unwrap();
    let profile = Profile::open(&root).unwrap();
    let path = root.join("categories");
    let mut previous = Preferences {
        proxy: ProxySettings::Manual(
            ManualProxy::new("socks5h://proxy.example:1080".into(), true, false, true).unwrap(),
        ),
        quota_enabled: true,
        ..Preferences::default()
    };
    assert!(previous.browser_gpu);
    let mut draft = ShortcutSet::default().draft();
    draft.swap(0, 1);
    for custom_shortcuts in [false, true] {
        if custom_shortcuts {
            previous.browser_shortcuts = ShortcutSet::from_draft(&draft).unwrap();
        }
        previous.save_legacy_fixture(&profile).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        assert!(original.starts_with(if custom_shortcuts { "21\n" } else { "20\n" }));
        assert!(Preferences::load(&profile).unwrap() == previous);

        let mut settings = previous.clone();
        settings.browser_gpu = false;
        settings.save(&profile).unwrap();
        let record = fs::read_to_string(&path).unwrap();
        assert!(record.starts_with("22\n"));
        assert_eq!(record.lines().nth(5), Some("0"));
        // Do not gate loading or writing on browser-gpu: software-only builds
        // must retain the explicit choice for a future GPU-capable launch.
        assert!(Preferences::load(&profile).unwrap() == settings);

        let mut lines: Vec<_> = record.lines().collect();
        lines[5] = "invalid";
        fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        assert!(Preferences::load(&profile).unwrap() == settings);

        settings.browser_gpu = true;
        settings.save(&profile).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
    // Keep the native GPU integration fixture aligned with the real reader.
    fs::write(
        &path,
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/data/browser-fixtures/browser-gpu-preferences"
        )),
    )
    .unwrap();
    let fixture = Preferences::load(&profile).unwrap();
    assert!(fixture.browser_gpu && fixture.browser_enabled);
    assert!(fixture.browser_shortcuts.is_default());
    assert_eq!(fixture.graphics, Backend::Software);
    assert!(fixture.proxy == ProxySettings::Direct);
    let record = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<_> = record.lines().collect();
    lines[5] = "0";
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    let disabled = Preferences::load(&profile).unwrap();
    let mut expected = fixture;
    expected.browser_gpu = false;
    assert!(disabled == expected);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parts_storage_mode_round_trips_without_changing_previous_preferences() {
    use crate::profile::proxy::ProxySettings;
    use radiance_storage::StorageMode;
    let root = std::env::temp_dir().join(format!(
        "radiance-storage-mode-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let mut bindings = ShortcutSet::default().draft();
    bindings.swap(0, 1);
    let mut settings = Preferences {
        browser_enabled: false,
        browser_memory_saver: false,
        browser_memory_mode: super::BrowserMemoryMode::Maximum,
        browser_shortcuts: ShortcutSet::from_draft(&bindings).unwrap(),
        browser_gpu: false,
        theme: Some(ThemeId::parse("ocean").unwrap()),
        language: Some(LanguageId::parse("fr-ca").unwrap()),
        proxy: ProxySettings::System,
        ..Preferences::default()
    };

    assert_eq!(settings.storage_mode, StorageMode::Continuous);
    settings.save_legacy_fixture(&profile).unwrap();
    let old = fs::read_to_string(&path).unwrap();
    assert!(old.starts_with("22\n"));
    assert!(Preferences::load(&profile).unwrap() == settings);
    settings.storage_mode = StorageMode::Parts;
    settings.save(&profile).unwrap();
    let parts = fs::read_to_string(&path).unwrap();
    assert!(parts.starts_with("23\n"));
    assert!(Preferences::load(&profile).unwrap() == settings);

    // An unknown choice must not reset proxy routing or other valid settings.
    settings.storage_mode = StorageMode::Continuous;
    fs::write(&path, parts.replacen("\nparts\n", "\nunknown\n", 1)).unwrap();
    assert!(Preferences::load_for_transfers(&profile) == settings);
    settings.save(&profile).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    fs::remove_dir_all(root).unwrap();
}

struct ShortcutProfileFixture(PathBuf);

impl ShortcutProfileFixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "radiance-shortcut-sidecar-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Self(path)
    }
}

impl Drop for ShortcutProfileFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn shortcut_sidecar_preserves_legacy_snapshot_and_resolves_new_defaults() {
    use crate::profile::proxy::ProxySettings;
    use radiance_browser::ShortcutOverrides;

    let directory = ShortcutProfileFixture::new();
    let profile = Profile::open(&directory.0).unwrap();
    let categories = profile.directory().join("categories");
    let sidecar = profile.directory().join(super::shortcuts::FILE_NAME);

    let mut legacy_prefs = Preferences {
        proxy: ProxySettings::System,
        ..Preferences::default()
    };
    let mut draft = ShortcutSet::default().draft();
    draft[ShortcutAction::ZoomReset.index()].clear();
    draft[ShortcutAction::NewTab.index()] = "Ctrl+0".into();
    draft[ShortcutAction::CloseTab.index()].clear();
    legacy_prefs.browser_shortcuts = ShortcutSet::from_draft(draft).unwrap();
    legacy_prefs.save_legacy_fixture(&profile).unwrap();
    let raw = fs::read_to_string(&categories).unwrap();
    let mut lines: Vec<_> = raw.lines().collect();
    let old_field = lines[4].split('|').take(18).collect::<Vec<_>>().join("|");
    lines[4] = &old_field;
    let original = format!("{}\n", lines.join("\n"));
    fs::write(&categories, &original).unwrap();

    let mut prefs = Preferences::load_for_desktop(&profile);
    assert!(prefs == legacy_prefs);
    assert!(!sidecar.exists());
    assert_eq!(fs::read_to_string(&categories).unwrap(), original);

    let mut draft = prefs.browser_shortcuts.draft();
    draft[ShortcutAction::Reload.index()] = "F6".into();
    let modified = ShortcutSet::from_draft(draft).unwrap();
    prefs.browser_shortcuts = Preferences::save_browser_shortcuts(
        &profile,
        &prefs.browser_shortcuts,
        &modified,
        false,
        &[],
    )
    .unwrap();
    assert_eq!(prefs.browser_shortcuts, modified);
    assert_eq!(fs::read_to_string(&categories).unwrap(), original);
    let saved = fs::read_to_string(&sidecar).unwrap();
    assert!(saved.contains("new-tab=Ctrl+0\n"));
    assert!(saved.contains("close-tab=\n"));
    assert!(saved.contains("reload=F6\n"));
    assert!(!saved.contains("zoom-reset"));
    assert!(Preferences::load_for_desktop(&profile) == prefs);
    assert!(Preferences::load_for_transfers(&profile) == legacy_prefs);
    // A second instance loaded before the first change cannot overwrite it
    // with a stale draft, even though the old positional field is untouched.
    assert!(
        Preferences::save_browser_shortcuts(
            &profile,
            &legacy_prefs.browser_shortcuts,
            &ShortcutSet::default(),
            true,
            &[],
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), saved);

    // General saves preserve the old positional bytes and leave the sidecar
    // alone. Old readers can keep using and modifying their independent view.
    prefs.quota_enabled = true;
    prefs.save(&profile).unwrap();
    let raw = fs::read_to_string(&categories).unwrap();
    assert_eq!(raw.lines().nth(4), Some(old_field.as_str()));
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), saved);
    let mut downgraded = Preferences::load_for_transfers(&profile);
    assert!(downgraded.proxy == ProxySettings::System);
    downgraded.clipboard_autofill = false;
    downgraded.save_legacy_fixture(&profile).unwrap();
    let reopened = Preferences::load_for_desktop(&profile);
    assert!(!reopened.clipboard_autofill);
    assert_eq!(reopened.browser_shortcuts, modified);

    // Unknown future fields are preserved on a normal edit and an explicit
    // reset. Removing the known overrides never resurrects the legacy values.
    let with_future = format!("{saved}future-action=Unknown+Key\n");
    fs::write(&sidecar, &with_future).unwrap();
    let restored = Preferences::save_browser_shortcuts(
        &profile,
        &modified,
        &ShortcutSet::default(),
        true,
        &[],
    )
    .unwrap();
    assert_eq!(restored, ShortcutSet::default());
    let final_record = fs::read_to_string(&sidecar).unwrap();
    assert_eq!(
        final_record,
        "radiance-browser-shortcuts:1\nfuture-action=Unknown+Key\n"
    );
    assert_eq!(
        ShortcutOverrides::parse(&final_record).unwrap().resolve(),
        Some(restored),
    );
    let mut reopened = Preferences::load_for_desktop(&profile);
    reopened.quota_enabled = false;
    reopened.save(&profile).unwrap();
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), final_record);
    assert!(
        Preferences::load_for_desktop(&profile)
            .browser_shortcuts
            .is_default()
    );
    // Idempotent reapplication must not replace the durable inode.
    let before = fs::metadata(&sidecar).unwrap();
    Preferences::save_browser_shortcuts(
        &profile,
        &ShortcutSet::default(),
        &ShortcutSet::default(),
        true,
        &[],
    )
    .unwrap();
    assert!(radiance_platform::fs::same_file(
        &before,
        &fs::metadata(&sidecar).unwrap()
    ));
}

#[test]
fn corrupt_or_linked_shortcut_sidecar_never_overwrites_or_resets_proxy() {
    use crate::profile::proxy::ProxySettings;
    use std::os::unix::fs::symlink;
    let directory = ShortcutProfileFixture::new();
    let profile = Profile::open(&directory.0).unwrap();
    let sidecar = profile.directory().join(super::shortcuts::FILE_NAME);
    let defaults = ShortcutSet::default();
    let mut old = Preferences {
        proxy: ProxySettings::System,
        ..Preferences::default()
    };
    let mut draft = defaults.draft();
    draft[ShortcutAction::Reload.index()] = "F6".into();
    old.browser_shortcuts = ShortcutSet::from_draft(draft).unwrap();
    old.save_legacy_fixture(&profile).unwrap();

    for corrupt in [
        "radiance-browser-shortcuts:2\n",
        "radiance-browser-shortcuts:1\nreload=Ctrl+Q\n",
    ] {
        fs::write(&sidecar, corrupt).unwrap();
        fs::set_permissions(
            &sidecar,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        let mut loaded = Preferences::load_for_desktop(&profile);
        assert_eq!(loaded.browser_shortcuts, defaults);
        assert!(loaded.proxy == ProxySettings::System);
        loaded.quota_enabled = true;
        loaded.save(&profile).unwrap();
        assert!(
            Preferences::save_browser_shortcuts(
                &profile,
                &defaults,
                &old.browser_shortcuts,
                false,
                &[]
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), corrupt);
        assert!(Preferences::load_for_transfers(&profile).proxy == ProxySettings::System);
    }

    fs::remove_file(&sidecar).unwrap();
    let target = profile.directory().join("unrelated");
    fs::write(&target, "preserve").unwrap();
    symlink(&target, &sidecar).unwrap();
    assert!(
        Preferences::save_browser_shortcuts(
            &profile,
            &defaults,
            &old.browser_shortcuts,
            false,
            &[]
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "preserve");

    fs::remove_file(&sidecar).unwrap();
    fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    fs::hard_link(&target, &sidecar).unwrap();
    assert!(
        Preferences::save_browser_shortcuts(
            &profile,
            &defaults,
            &old.browser_shortcuts,
            false,
            &[]
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "preserve");
}

#[test]
fn interrupted_shortcut_publication_still_loads_the_committed_bindings() {
    let directory = ShortcutProfileFixture::new();
    let profile = Profile::open(&directory.0).unwrap();
    let sidecar = profile.directory().join(super::shortcuts::FILE_NAME);
    let staging = profile
        .directory()
        .join(".radiance-browser-shortcuts-stage-v1.tmp");
    let defaults = ShortcutSet::default();
    let mut draft = defaults.draft();
    draft[ShortcutAction::Reload.index()] = "F6".into();
    let custom = ShortcutSet::from_draft(draft).unwrap();
    Preferences::save_browser_shortcuts(&profile, &defaults, &custom, false, &[]).unwrap();
    let unrelated = profile.directory().join("other");
    fs::hard_link(&sidecar, &unrelated).unwrap();
    std::os::unix::fs::symlink(&unrelated, &staging).unwrap();
    assert!(super::shortcuts::load(&profile).is_err());
    fs::remove_file(&staging).unwrap();
    fs::rename(&unrelated, &staging).unwrap(); // crash immediately after publication
    assert_eq!(
        Preferences::load_for_desktop(&profile).browser_shortcuts,
        custom
    );
    assert!(staging.exists()); // loading is read-only
    Preferences::save_browser_shortcuts(&profile, &custom, &defaults, true, &[]).unwrap();
    assert!(!staging.exists());
    assert_eq!(
        Preferences::load_for_desktop(&profile).browser_shortcuts,
        defaults
    );
}

#[test]
fn browser_search_engine_round_trips_and_preserves_legacy_settings() {
    use crate::profile::proxy::ProxySettings;
    use radiance_browser::SearchEngine;

    let root = std::env::temp_dir().join(format!("radiance-search-engine-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = profile.directory().join("categories");
    let mut bindings = ShortcutSet::default().draft();
    bindings.swap(0, 1);
    let mut prefs = Preferences {
        proxy: ProxySettings::System,
        browser_gpu: false,
        browser_memory_saver: false,
        storage_mode: radiance_storage::StorageMode::Parts,
        browser_shortcuts: ShortcutSet::from_draft(&bindings).unwrap(),
        theme: Some(ThemeId::parse("custom-theme").unwrap()),
        language: Some(LanguageId::parse("fr-ca").unwrap()),
        ..Preferences::default()
    };

    prefs.save_legacy_fixture(&profile).unwrap();
    let original = fs::read_to_string(&path).unwrap();
    assert!(original.starts_with("23\n"));
    assert_eq!(
        Preferences::load(&profile).unwrap().browser_search_engine,
        SearchEngine::Startpage
    );
    for engine in SearchEngine::ALL {
        prefs.browser_search_engine = engine;
        prefs.save(&profile).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        if engine == SearchEngine::default() {
            assert_eq!(raw, original);
        } else {
            assert!(raw.starts_with("24\n"));
            let encoded: Vec<_> = raw.lines().collect();
            assert_eq!(encoded[7], engine.id());
            // Unknown optional choices never reset proxy, custom shortcuts, or
            // unrelated settings.
            let malformed =
                raw.replacen(&format!("\n{}\n", engine.id()), "\nunknown-provider\n", 1);
            fs::write(&path, malformed).unwrap();
            let mut fallback = prefs.clone();
            fallback.browser_search_engine = SearchEngine::default();
            assert!(Preferences::load(&profile).unwrap() == fallback);
            prefs.save(&profile).unwrap();
        }
        assert!(Preferences::load(&profile).unwrap() == prefs);
    }
    prefs.browser_search_engine = SearchEngine::default();
    prefs.save(&profile).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}
