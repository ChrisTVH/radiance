use super::*;

#[test]
fn settings_apply_and_persist_without_leaving_the_dialog() {
    let root = std::env::temp_dir().join(format!("radiance-settings-live-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let chosen_theme = app.appearance.target().toggle();
    let chosen_language = app.language.switch();
    let chosen_limit = ConnectionLimit::new(24).unwrap();

    let _ = app.update(Message::Search("keep this filter".into()));
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(SettingsPage::Interface));
    let _ = app.update(Message::SettingsTheme(Some(
        radiance_desktop::theme::ThemeResource::builtin(chosen_theme).id,
    )));
    assert_eq!(app.appearance.target(), chosen_theme);
    let _ = app.update(Message::SettingsPage(SettingsPage::General));
    let _ = app.update(Message::SettingsLanguage(Some(chosen_language.id())));
    assert_eq!(app.language, chosen_language);
    let _ = app.update(Message::SettingsPage(SettingsPage::Connection));
    let _ = app.update(Message::SettingsConnections(chosen_limit));
    assert_eq!(app.preferences.max_connections, chosen_limit);
    let _ = app.update(Message::SettingsPage(SettingsPage::General));
    let _ = app.update(Message::SettingsUnits(ByteUnits::Si));
    assert_eq!(app.preferences.units, ByteUnits::Si);
    assert_eq!(app.settings.as_ref().unwrap().page, SettingsPage::General);

    let _ = app.update(Message::SettingsPage(SettingsPage::Performance));
    let _ = app.update(Message::SettingsGraphics(crate::graphics::Backend::OpenGl));
    let _ = app.update(Message::SettingsPage(SettingsPage::Interface));
    let _ = app.update(Message::SettingsTextSize(crate::graphics::TextSize::P150));
    assert_eq!(app.preferences.text_size.factor(), 1.5);
    assert_eq!(
        app.settings.as_ref().unwrap().values.text_size.factor(),
        1.5
    );
    assert_eq!(app.graphics, crate::graphics::Backend::Software);
    assert_eq!(app.preferences.graphics, crate::graphics::Backend::OpenGl);
    assert_eq!(app.settings.as_ref().unwrap().page, SettingsPage::Interface);

    let _ = app.update(Message::SettingsPage(SettingsPage::Categories));
    let _ = app.update(Message::EditCategory(Category::Document));
    let _ = app.update(Message::CategoryFolder("/var/tmp".into()));
    let _ = app.update(Message::CategoryFolder("relative".into()));
    assert_eq!(
        app.settings
            .as_ref()
            .unwrap()
            .values
            .rule(Category::Document)
            .folder,
        "relative"
    );
    assert_eq!(app.preferences.rule(Category::Document).folder, "/var/tmp");
    let _ = app.update(Message::CategoryExtensions("note".into()));
    assert_eq!(app.preferences.rule(Category::Document).extensions, "note");
    let saved = Preferences::load(&profile).unwrap();
    assert_eq!(
        saved.theme,
        Some(match chosen_theme {
            Appearance::Dark => radiance_desktop::theme::ThemeId::dark(),
            Appearance::Light => radiance_desktop::theme::ThemeId::light(),
        })
    );
    assert_eq!(saved.language, Some(chosen_language.id()));
    assert_eq!(saved.max_connections, chosen_limit);
    assert_eq!(saved.units, ByteUnits::Si);
    assert_eq!(saved.graphics, crate::graphics::Backend::OpenGl);
    assert_eq!(saved.text_size, crate::graphics::TextSize::P150);
    assert_eq!(saved.rule(Category::Document).folder, "/var/tmp");
    assert_eq!(saved.rule(Category::Document).extensions, "note");

    let _ = app.update(Message::BrowseCategory);
    assert!(app.picker.is_some());
    let _ = app.update(Message::CloseAdd);
    assert!(app.picker.is_none());
    assert_eq!(
        app.settings.as_ref().unwrap().page,
        SettingsPage::Categories
    );
    let _ = app.update(Message::CloseAdd);
    assert!(app.settings.is_none());
    assert_eq!(app.query, "keep this filter");
    let _ = app.update(Message::Preferences);
    assert!(app.settings.as_ref().unwrap().values == saved);
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn download_user_agent_is_saved_invalid_drafts_do_not_apply_and_blank_restores_default() {
    let root = std::env::temp_dir().join(format!("radiance-settings-agent-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(SettingsPage::Connection));
    assert!(app.preferences.user_agent.is_empty());
    let agent = "Mozilla/5.0 (Example client)".to_owned();
    let _ = app.update(Message::SettingsUserAgent(agent.clone()));
    assert_eq!(Preferences::load(&profile).unwrap().user_agent, agent);

    let _ = app.update(Message::SettingsUserAgent("not\nvalid".into()));
    assert!(!app.settings.as_ref().unwrap().values.valid_user_agent());
    assert_eq!(app.preferences.user_agent, agent);
    assert_eq!(Preferences::load(&profile).unwrap().user_agent, agent);

    let _ = app.update(Message::SettingsUserAgent(String::new()));
    assert!(Preferences::load(&profile).unwrap().user_agent.is_empty());
    assert!(app.settings.as_ref().unwrap().values.valid_user_agent());
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn graphics_restart_notice_only_expires_for_the_current_selection() {
    use crate::graphics::Backend;

    let mut app = App::new(Engine::Demo(crate::runtime::worker::Demo::Complete));
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(SettingsPage::Performance));
    assert!(app.settings.as_ref().unwrap().graphics_notice.is_none());

    let _ = app.update(Message::SettingsGraphics(Backend::OpenGl));
    let first = app.settings.as_ref().unwrap().graphics_notice.unwrap();
    let _ = app.update(Message::SettingsGraphics(Backend::OpenGl));
    assert_eq!(app.settings.as_ref().unwrap().graphics_notice, Some(first));

    let _ = app.update(Message::SettingsGraphics(Backend::Vulkan));
    let current = app.settings.as_ref().unwrap().graphics_notice.unwrap();
    let stale = current - Duration::from_secs(1);
    let _ = app.update(Message::GraphicsNoticeExpired(stale));
    assert_eq!(
        app.settings.as_ref().unwrap().graphics_notice,
        Some(current)
    );
    let _ = app.update(Message::GraphicsNoticeExpired(current));
    assert!(app.settings.as_ref().unwrap().graphics_notice.is_none());

    let _ = app.update(Message::SettingsGraphics(Backend::OpenGl));
    assert!(app.settings.as_ref().unwrap().graphics_notice.is_some());
    let _ = app.update(Message::SettingsGraphics(Backend::Software));
    assert!(app.settings.as_ref().unwrap().graphics_notice.is_none());
    assert_eq!(app.graphics, Backend::Software);
}

#[test]
fn a_settings_write_failure_does_not_apply_the_change() {
    let root = std::env::temp_dir().join(format!(
        "radiance-settings-unwritable-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let obstructing_directory = root.join("categories");
    std::fs::create_dir(&obstructing_directory).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let prior = app.preferences.max_connections;
    let chosen = ConnectionLimit::new(16).unwrap();
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsConnections(chosen));
    assert!(app.settings.as_ref().unwrap().write_error);
    assert_eq!(app.preferences.max_connections, prior);

    std::fs::remove_dir(obstructing_directory).unwrap();
    let _ = app.update(Message::SettingsConnections(chosen));
    assert!(!app.settings.as_ref().unwrap().write_error);
    assert_eq!(Preferences::load(&profile).unwrap().max_connections, chosen);
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn download_file_settings_save_selected_folder_and_support_reset() {
    use radiance_storage::StorageMode;
    let suffix = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "radiance-file-options-{}-{suffix}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    assert!(!app.preferences.preserve_remote_modified);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsStorageMode(StorageMode::Parts));
    assert_eq!(app.preferences.storage_mode, StorageMode::Continuous);
    let _ = app.update(Message::BrowsePartialDirectory);
    assert!(app.picker.is_none());
    let _ = app.update(Message::SettingsPage(SettingsPage::DownloadFiles));
    let _ = app.update(Message::SettingsStorageMode(StorageMode::Parts));
    let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
    let _ = app.update(Message::SettingsPreserveRemoteModified(true));
    let _ = app.update(Message::SettingsPage(SettingsPage::DownloadFiles));
    let _ = app.update(Message::BrowsePartialDirectory);
    assert_eq!(
        app.picker.as_ref().unwrap().purpose,
        Purpose::PartialDirectory
    );
    let path = app.picker.as_ref().unwrap().current.clone();
    app.picker.as_mut().unwrap().finish_test_initial_scan();
    let _ = app.update(Message::Picker(PickerAction::Confirm));
    assert!(app.picker.is_none());
    let saved = Preferences::load(&profile).unwrap();
    assert_eq!(saved.storage_mode, StorageMode::Parts);
    assert!(saved.preserve_remote_modified);
    assert_eq!(saved.partial_directory.as_deref(), Some(path.as_path()));
    let _ = app.update(Message::SettingsResetPartialDirectory);
    let saved = Preferences::load(&profile).unwrap();
    assert_eq!(saved.storage_mode, StorageMode::Parts);
    assert!(saved.preserve_remote_modified);
    assert!(saved.partial_directory.is_none());
    let _ = app.update(Message::SettingsStorageMode(StorageMode::Continuous));
    assert_eq!(
        Preferences::load(&profile).unwrap().storage_mode,
        StorageMode::Continuous
    );
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
