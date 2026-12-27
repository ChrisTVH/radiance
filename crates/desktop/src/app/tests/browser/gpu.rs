//! Scope, persistence, and live-session invariants of GPU preferences.
use super::*;
use std::os::unix::fs::DirBuilderExt;

#[test]
fn browser_gpu_settings_are_scoped_and_leave_the_open_panel_unchanged() {
    let root = std::env::temp_dir().join(format!(
        "radiance-browser-gpu-setting-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let profile = Profile::open(&root).unwrap();
    let demo = Engine::Demo(crate::runtime::worker::Demo::Complete);
    let mut app = App::with_profile(demo, Some(profile.clone()));
    let graphics = app.preferences.graphics;
    let _ = app.update(Message::SettingsBrowserGpu(false));
    assert!(app.preferences.browser_gpu);
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    let _ = app.update(Message::ExpandBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Expanded);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsBrowserGpu(false));
    assert!(app.preferences.browser_gpu);
    drive_catalog_message(&mut app, Message::SettingsPage(SettingsPage::Performance));

    // Force a publication failure before the effective GPU preference changes.
    let record = profile.directory().join("categories");
    std::fs::create_dir(&record).unwrap();
    let _ = app.update(Message::SettingsBrowserGpu(false));
    assert!(app.preferences.browser_gpu);
    assert!(app.settings.as_ref().unwrap().values.browser_gpu);
    assert!(app.settings.as_ref().unwrap().write_error);
    std::fs::remove_dir(&record).unwrap();

    let _ = app.update(Message::SettingsBrowserGpu(false));
    assert!(!app.preferences.browser_gpu);
    assert!(!app.settings.as_ref().unwrap().values.browser_gpu);
    assert!(!app.settings.as_ref().unwrap().write_error);
    assert_eq!(app.browser_panel, BrowserPanelMode::Expanded);
    assert_eq!(app.preferences.graphics, graphics);
    assert!(!Preferences::load(&profile).unwrap().browser_gpu);

    let _ = app.update(Message::SettingsPage(SettingsPage::Browser));
    let _ = app.update(Message::SettingsBrowserEnabled(false));
    let _ = app.update(Message::SettingsPage(SettingsPage::Performance));
    let _ = app.update(Message::SettingsBrowserGpu(true));
    assert!(!app.preferences.browser_gpu);
    let _ = app.update(Message::SettingsPage(SettingsPage::Browser));
    drive_catalog_message(&mut app, Message::SettingsBrowserEnabled(true));
    let _ = app.update(Message::CloseAdd);
    drop(app);
    let mut reopened = App::with_profile(demo, Some(profile.clone()));
    drive_catalog_message(
        &mut reopened,
        Message::PreferencesPage(SettingsPage::Performance),
    );
    assert!(!reopened.settings.as_ref().unwrap().values.browser_gpu);
    let _ = reopened.update(Message::SettingsBrowserGpu(true));
    assert!(Preferences::load(&profile).unwrap().browser_gpu);
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}
