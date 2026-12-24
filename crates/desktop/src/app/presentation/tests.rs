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
    let resources = PresentationResources::load(Some(&link), Some("fr".into()), Appearance::Light);
    assert_eq!(resources.language(None), Language::English);
    assert!(!target.join("README.md").exists());
}
