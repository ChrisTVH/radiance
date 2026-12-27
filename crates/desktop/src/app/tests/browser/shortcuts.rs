//! Settings-level shortcut validation, publication, and recovery.
use super::*;
use crate::ui::dialogs::settings::ShortcutEdit;
use radiance_browser::{ShortcutAction, ShortcutSet};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new(case: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "radiance-shortcuts-{case}-{}-{nonce}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn browser_shortcut_drafts_apply_atomically_and_restore_defaults() {
    let fixture = Fixture::new("apply");
    let profile = Profile::open(&fixture.0).unwrap();
    let demo = Engine::Demo(crate::runtime::worker::Demo::Complete);
    let defaults = ShortcutSet::default();
    let mut app = App::with_profile(demo, Some(profile.clone()));
    let action = Message::SettingsBrowserShortcut;
    let binding = |key, value: &str| action(ShortcutEdit::Binding(key, value.into()));

    let _ = app.update(Message::Preferences);
    let _ = app.update(binding(ShortcutAction::NewTab, ""));
    let _ = app.update(action(ShortcutEdit::Apply));
    assert_eq!(app.preferences.browser_shortcuts, defaults);
    let _ = app.update(Message::SettingsPage(SettingsPage::BrowserShortcuts));
    assert_eq!(
        app.settings
            .as_ref()
            .unwrap()
            .shortcut_draft
            .binding(ShortcutAction::NewTab),
        defaults.binding(ShortcutAction::NewTab)
    );

    for invalid in ["Ctrl+W", "Ctrl+Q", "Ctrl+V", "Ctrl+"] {
        let _ = app.update(binding(ShortcutAction::NewTab, invalid));
        assert!(
            app.settings
                .as_ref()
                .unwrap()
                .shortcut_draft
                .candidate()
                .is_none()
        );
        let _ = app.update(action(ShortcutEdit::Apply));
        assert_eq!(app.preferences.browser_shortcuts, defaults);
    }

    let _ = app.update(binding(ShortcutAction::NewTab, "shift+f6, ctrl+n"));
    let _ = app.update(binding(ShortcutAction::Tab8, ""));
    assert_eq!(app.preferences.browser_shortcuts, defaults);
    let _ = app.update(action(ShortcutEdit::Apply));
    let saved = app.preferences.browser_shortcuts.clone();
    assert_eq!(saved.binding(ShortcutAction::NewTab), "Shift+F6, Ctrl+N");
    assert!(saved.binding(ShortcutAction::Tab8).is_empty());
    assert_eq!(
        Preferences::load(&profile).unwrap().browser_shortcuts,
        saved
    );
    assert!(!app.settings.as_ref().unwrap().shortcut_draft.dirty(&saved));
    // Closing the dialog discards unsaved edits, even if another preference was saved.
    let _ = app.update(binding(ShortcutAction::NewTab, "F7"));
    let _ = app.update(Message::SettingsBrowserMemorySaver(false));
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::PreferencesPage(SettingsPage::BrowserShortcuts));
    assert_eq!(
        app.settings.as_ref().unwrap().shortcut_draft.candidate(),
        Some(saved.clone())
    );
    let _ = app.update(Message::CloseAdd);
    let mut reopened = App::with_profile(demo, Some(profile.clone()));
    let _ = reopened.update(Message::Preferences);
    let _ = reopened.update(Message::SettingsPage(SettingsPage::BrowserShortcuts));
    assert_eq!(reopened.preferences.browser_shortcuts, saved);
    assert_eq!(
        reopened
            .settings
            .as_ref()
            .unwrap()
            .shortcut_draft
            .candidate(),
        Some(saved.clone())
    );

    let _ = reopened.update(Message::SettingsPage(SettingsPage::Browser));
    let _ = reopened.update(Message::SettingsBrowserEnabled(false));
    let _ = reopened.update(Message::SettingsPage(SettingsPage::BrowserShortcuts));
    let _ = reopened.update(action(ShortcutEdit::Defaults));
    let _ = reopened.update(action(ShortcutEdit::Apply));
    assert_eq!(reopened.preferences.browser_shortcuts, saved);
    let _ = reopened.update(Message::SettingsPage(SettingsPage::Browser));
    let _ = reopened.update(Message::SettingsBrowserEnabled(true));
    let _ = reopened.update(Message::SettingsPage(SettingsPage::BrowserShortcuts));
    let _ = reopened.update(action(ShortcutEdit::Defaults));
    assert_eq!(reopened.preferences.browser_shortcuts, saved);
    assert_eq!(
        reopened
            .settings
            .as_ref()
            .unwrap()
            .shortcut_draft
            .candidate(),
        Some(defaults.clone())
    );
    let _ = reopened.update(action(ShortcutEdit::Apply));
    assert_eq!(reopened.preferences.browser_shortcuts, defaults);
    assert_eq!(
        Preferences::load(&profile).unwrap().browser_shortcuts,
        defaults
    );
    drop(app);
    drop(reopened);
}

#[test]
fn browser_shortcut_write_failure_preserves_active_bindings_and_retryable_draft() {
    let fixture = Fixture::new("retry");
    let profile = Profile::open(&fixture.0).unwrap();
    let mut app = App::with_profile(
        Engine::Demo(crate::runtime::worker::Demo::Complete),
        Some(profile.clone()),
    );
    let defaults = ShortcutSet::default();
    let obstruction = fixture.0.join("categories");
    std::fs::create_dir(&obstruction).unwrap();
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(SettingsPage::BrowserShortcuts));
    let _ = app.update(Message::SettingsBrowserShortcut(ShortcutEdit::Binding(
        ShortcutAction::Reload,
        "F6".into(),
    )));
    let _ = app.update(Message::SettingsBrowserShortcut(ShortcutEdit::Apply));
    let editor = app.settings.as_ref().unwrap();
    assert!(editor.write_error);
    assert_eq!(app.preferences.browser_shortcuts, defaults);
    assert_eq!(editor.values.browser_shortcuts, defaults);
    assert_eq!(editor.shortcut_draft.binding(ShortcutAction::Reload), "F6");
    assert!(editor.shortcut_draft.candidate().is_some());

    std::fs::remove_dir(obstruction).unwrap();
    let _ = app.update(Message::SettingsBrowserShortcut(ShortcutEdit::Apply));
    assert!(!app.settings.as_ref().unwrap().write_error);
    assert_eq!(
        app.preferences
            .browser_shortcuts
            .binding(ShortcutAction::Reload),
        "F6"
    );
    assert_eq!(
        Preferences::load(&profile).unwrap().browser_shortcuts,
        app.preferences.browser_shortcuts
    );
    drop(app);
}
