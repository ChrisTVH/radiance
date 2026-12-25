//! Application-level resource discovery, refresh, and fallback regressions.
use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "radiance-presentation-{name}-{}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn custom_resources_resolve_system_and_explicit_ids_without_replacing_builtins() {
    let fixture = Fixture::new("load");
    fs::create_dir(fixture.0.join("locales")).unwrap();
    fs::create_dir(fixture.0.join("themes")).unwrap();
    fs::write(
        fixture.0.join("locales/fr.toml"),
        "queue = \"Téléchargements\"\n[meta]\nname = \"Français\"\n",
    )
    .unwrap();
    fs::write(
        fixture.0.join("locales/en.toml"),
        "queue = \"Do not replace\"\n",
    )
    .unwrap();
    fs::write(
        fixture.0.join("themes/ocean.toml"),
        "background = \"#123456\"\n[meta]\nname = \"Ocean\"\nbase = \"dark\"\n",
    )
    .unwrap();
    let loaded = PresentationResources::load(
        Some(&fixture.0),
        Some("fr_FR.UTF-8".into()),
        Appearance::Light,
        Discovery::All,
    );
    assert_eq!(loaded.language(None).catalog().queue, "Téléchargements");
    assert_eq!(
        loaded
            .language(Some(&LanguageId::english()))
            .catalog()
            .queue,
        "Downloads"
    );
    assert_eq!(loaded.theme(None).base, Appearance::Light);
    assert_eq!(
        loaded
            .theme(Some(&ThemeId::parse("ocean").unwrap()))
            .colors
            .background,
        [0x12, 0x34, 0x56]
    );
    assert_eq!(
        loaded.language(Some(&LanguageId::parse("missing").unwrap())),
        Language::English
    );
}

#[test]
fn repeated_refreshes_coalesce_without_discarding_the_last_request() {
    let mut app = App::with_profile(Engine::Real, None);
    app.preferences.language = None;
    app.schedule_labels.insert(42, "local time".into());
    let original_generation = app.schedule_label_generation;
    assert_eq!(app.refresh_presentation().units(), 1);
    let first = app.presentation_generation;
    for _ in 0..32 {
        assert_eq!(app.refresh_presentation().units(), 0);
    }
    assert_eq!(app.presentation_generation, first);
    let spanish = PresentationResources::with_system(Some("es_ES".into()), Appearance::Dark);
    let english = PresentationResources::with_system(Some("en".into()), Appearance::Light);
    assert_eq!(app.apply_presentation(first, spanish.clone()).units(), 1);
    let second = app.presentation_generation;
    assert_ne!(first, second);
    assert_eq!(app.apply_presentation(first, english.clone()).units(), 0);
    assert_eq!(app.language, Language::Spanish);
    assert_eq!(app.apply_presentation(second, english).units(), 0);
    assert_eq!(app.language, Language::English);
    assert_eq!(app.apply_presentation(second, spanish).units(), 0);
    assert_eq!(app.language, Language::English);
    assert_eq!(app.schedule_labels[&42], "local time");
    assert_eq!(app.schedule_label_generation, original_generation);
    assert_eq!(app.refresh_presentation().units(), 1);
    let pending = app.presentation_generation;
    app.shutdown_requested = true;
    assert_eq!(
        app.apply_presentation(pending, PresentationResources::builtin())
            .units(),
        0
    );
    assert_eq!(app.refresh_presentation().units(), 0);
    app.shutdown_requested = false;
    assert_eq!(app.refresh_presentation().units(), 1);
}

#[test]
fn surplus_resources_do_not_disable_the_whole_directory() {
    let fixture = Fixture::new("limit");
    for number in (0..=MAX_RESOURCE_FILES).rev() {
        fs::write(fixture.0.join(format!("z{number:03}.toml")), "").unwrap();
    }
    fs::create_dir(fixture.0.join("a.toml")).unwrap();
    let mut invalid = 0;
    let paths = resource_paths(&fixture.0, &mut invalid);
    assert_eq!(paths.len(), MAX_RESOURCE_FILES);
    assert_eq!(invalid, 2);
    assert!(paths[0].ends_with("z000.toml"));
    assert!(
        paths
            .last()
            .unwrap()
            .ends_with(format!("z{:03}.toml", MAX_RESOURCE_FILES - 1))
    );
}

#[cfg(unix)]
#[test]
fn discovery_does_not_read_through_a_symlinked_resource_root() {
    let fixture = Fixture::new("symlink");
    let target = fixture.0.join("target");
    fs::create_dir_all(target.join("locales")).unwrap();
    fs::write(
        target.join("locales/fr.toml"),
        "queue = 'External'\n[meta]\nname = 'French'\n",
    )
    .unwrap();
    let link = fixture.0.join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let resources = PresentationResources::load(
        Some(&link),
        Some("fr".into()),
        Appearance::Light,
        Discovery::All,
    );
    assert_eq!(resources.language(None), Language::English);
    assert!(!target.join("README.md").exists());
}

#[test]
fn startup_exports_examples_but_defers_unselected_resources_until_settings() {
    let fixture = Fixture::new("startup");
    let load = |scope| {
        PresentationResources::load(
            Some(&fixture.0),
            Some("es_ES.UTF-8".into()),
            Appearance::Light,
            scope,
        )
    };
    let initial = load(Discovery::Startup {
        language: None,
        theme: None,
    });
    assert_eq!(initial.languages, [Language::English, Language::Spanish]);
    assert_eq!(initial.theme(None).base, Appearance::Light);
    assert_eq!(initial.themes.len(), 2);
    assert_eq!(initial.language(None), Language::Spanish);
    for (relative, _) in radiance_presentation::examples::files() {
        assert!(fixture.0.join(relative).is_file());
    }
    let full = load(Discovery::All);
    assert_eq!(full.languages.len(), 3);
    assert_eq!(full.themes.len(), 4);
    assert_eq!(initial.language(None), full.language(None));
    assert_eq!(initial.theme(None), full.theme(None));
}

#[test]
fn startup_preserves_regional_precedence_fallback_and_explicit_overrides() {
    let fixture = Fixture::new("regional");
    let locales = fixture.0.join("locales");
    fs::create_dir(&locales).unwrap();
    for id in ["fr", "fr-ca", "fr_ca", "it"] {
        fs::write(
            locales.join(format!("{id}.toml")),
            format!("queue = '{id}'"),
        )
        .unwrap();
    }
    let load = |scope| {
        PresentationResources::load(
            Some(&fixture.0),
            Some("FR_CA.UTF-8@variant".into()),
            Appearance::Dark,
            scope,
        )
    };
    for id in ["fr-ca", "fr_ca", "fr"] {
        let initial = load(Discovery::Startup {
            language: None,
            theme: None,
        });
        assert_eq!(initial.language(None).catalog().queue, id);
        assert_eq!(initial.language(None), load(Discovery::All).language(None));
        fs::write(locales.join(format!("{id}.toml")), "invalid = true").unwrap();
    }
    let selected = LanguageId::parse("it").unwrap();
    let theme = ThemeId::parse("custom-light").unwrap();
    let initial = load(Discovery::Startup {
        language: Some(selected.clone()),
        theme: Some(theme.clone()),
    });
    assert_eq!(initial.languages.len(), 3);
    assert_eq!(initial.themes.len(), 3);
    assert_eq!(initial.language(Some(&selected)).catalog().queue, "it");
    assert_eq!(initial.theme(Some(&theme)).id, theme);
    let missing = LanguageId::parse("missing").unwrap();
    let initial = load(Discovery::Startup {
        language: Some(missing.clone()),
        theme: None,
    });
    assert_eq!(initial.language(Some(&missing)), Language::English);
}

#[test]
fn switching_to_system_does_not_require_finishing_the_full_settings_refresh() {
    let fixture = Fixture::new("switch-system");
    fs::create_dir(fixture.0.join("locales")).unwrap();
    fs::write(fixture.0.join("locales/fr-ca.toml"), "queue = 'Québec'").unwrap();
    fs::write(fixture.0.join("locales/it.toml"), "queue = 'Scaricamenti'").unwrap();
    let italian = LanguageId::parse("it").unwrap();
    let initial = PresentationResources::load(
        Some(&fixture.0),
        Some("fr_CA.UTF-8".into()),
        Appearance::Light,
        Discovery::Startup {
            language: Some(italian.clone()),
            theme: None,
        },
    );
    let mut app = App::with_profile(Engine::Real, None);
    app.preferences.language = Some(italian);
    app.settings = Some(crate::ui::dialogs::settings::Editor::new(
        app.preferences.clone(),
        app.graphics,
        app.preferences.default,
    ));
    assert_eq!(app.load_initial_presentation().units(), 1);
    let generation = app.presentation_generation;
    assert_eq!(app.refresh_presentation().units(), 0);
    assert_eq!(app.apply_presentation(generation, initial).units(), 1);
    assert_eq!(app.language.catalog().queue, "Scaricamenti");
    let _ = app.update(Message::SettingsLanguage(None));
    assert_eq!(app.language.catalog().queue, "Québec");
    assert_eq!(app.preferences.language, None);
}

#[test]
fn settings_opened_during_startup_requests_a_full_followup() {
    let mut app = App::with_profile(Engine::Real, None);
    assert_eq!(app.load_initial_presentation().units(), 1);
    let first = app.presentation_generation;
    app.settings = Some(crate::ui::dialogs::settings::Editor::new(
        app.preferences.clone(),
        app.graphics,
        app.preferences.default,
    ));
    assert_eq!(app.update(Message::RefreshPresentation).units(), 0);
    assert_eq!(
        app.apply_presentation(first, PresentationResources::builtin())
            .units(),
        1
    );
    let second = app.presentation_generation;
    assert_ne!(first, second);
    let fixture = Fixture::new("followup");
    let full =
        PresentationResources::load(Some(&fixture.0), None, Appearance::Light, Discovery::All);
    assert_eq!(app.apply_presentation(second, full).units(), 0);
    assert_eq!(app.presentation.languages.len(), 3);
    assert_eq!(app.presentation.themes.len(), 4);
    let editor = app.settings.as_ref().unwrap();
    assert_eq!(editor.available_languages, app.presentation.languages);
    assert_eq!(editor.available_themes, app.presentation.themes);
}

#[test]
fn startup_and_settings_use_the_same_bounded_subset() {
    let fixture = Fixture::new("subset");
    let themes = fixture.0.join("themes");
    fs::create_dir(&themes).unwrap();
    for n in 0..MAX_RESOURCE_FILES {
        fs::write(
            themes.join(format!("a{n:03}.toml")),
            "background = '#112233'",
        )
        .unwrap();
    }
    let id = ThemeId::parse("custom-dark").unwrap();
    for scope in [
        Discovery::Startup {
            language: None,
            theme: Some(id.clone()),
        },
        Discovery::All,
    ] {
        let resources =
            PresentationResources::load(Some(&fixture.0), None, Appearance::Light, scope);
        assert_eq!(
            resources.theme(Some(&id)),
            ThemeResource::builtin(Appearance::Light)
        );
    }
}
