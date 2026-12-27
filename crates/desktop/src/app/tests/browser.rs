#![cfg(all(feature = "browser", target_os = "linux"))]

use super::*;
use std::time::UNIX_EPOCH;

#[cfg(all(feature = "browser", target_os = "linux"))]
use crate::app::browser_security::{drive_catalog_message, drive_catalog_task};
#[cfg(all(feature = "browser", target_os = "linux"))]
use crate::test_keyring as keyring;

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
#[ignore = "requires isolated Secret Service and FUSE fixture"]
fn browser_profiles_are_editable_and_deletion_requires_confirmation() {
    keyring::assert_isolated();
    use crate::ui::dialogs::settings::ProfileAction;
    use radiance_browser::{ProfileColor, ProfileMode, ProfileStore};
    use radiance_platform::browser_storage::ProfileStorage;

    let root = std::env::temp_dir().join(format!(
        "radiance-browser-settings-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let action = Message::SettingsBrowserProfile;
    let _ = app.update(Message::Preferences);
    // Profile actions outside their settings page have no effect.
    let _ = app.update(action(ProfileAction::New));
    assert!(
        app.settings
            .as_ref()
            .unwrap()
            .browser_profiles
            .draft
            .is_none()
    );

    drive_catalog_message(
        &mut app,
        Message::SettingsPage(SettingsPage::BrowserProfiles),
    );
    let _ = app.update(action(ProfileAction::New));
    let _ = app.update(action(ProfileAction::Name("Games".into())));
    let _ = app.update(action(ProfileAction::Mode(ProfileMode::Persistent)));
    let _ = app.update(action(ProfileAction::Color(ProfileColor::Purple)));
    drive_catalog_message(&mut app, action(ProfileAction::Save));
    let first = app.browser_profiles.as_ref().unwrap().profiles()[0].id();

    let _ = app.update(action(ProfileAction::New));
    let _ = app.update(action(ProfileAction::Name("Research".into())));
    drive_catalog_message(&mut app, action(ProfileAction::Save));
    let second = app.browser_profiles.as_ref().unwrap().profiles()[1].id();

    drive_catalog_message(&mut app, action(ProfileAction::Default(Some(first))));
    let _ = app.update(action(ProfileAction::Edit(first)));
    let _ = app.update(action(ProfileAction::Name("Games and downloads".into())));
    drive_catalog_message(&mut app, action(ProfileAction::Save));
    let saved = ProfileStore::new(profile.directory()).load().unwrap();
    assert_eq!(saved.default_id(), Some(first));
    assert_eq!(saved.get(first).unwrap().name(), "Games and downloads");
    assert_eq!(saved.get(first).unwrap().mode(), ProfileMode::Persistent);
    assert_eq!(saved.get(first).unwrap().color(), ProfileColor::Purple);
    assert_eq!(saved.get(second).unwrap().mode(), ProfileMode::Ephemeral);

    // A concurrent change must not leave the editor permanently stale or discard a draft.
    let store = ProfileStore::new(profile.directory());
    let _ = app.update(action(ProfileAction::Edit(first)));
    let _ = app.update(action(ProfileAction::Name("Games revised".into())));
    let mut external = saved.clone();
    let mut changed = saved.get(first).unwrap().draft();
    changed.color = ProfileColor::Green;
    external.upsert(Some(first), changed).unwrap();
    store.replace(&saved, &external).unwrap();
    drive_catalog_message(&mut app, action(ProfileAction::Save));
    let editor = &app.settings.as_ref().unwrap().browser_profiles;
    assert_eq!(
        editor.feedback,
        Some(crate::ui::dialogs::settings::ProfileFeedback::Changed)
    );
    let (_, draft) = editor.draft.as_ref().unwrap();
    assert_eq!(draft.name, "Games revised");
    assert_eq!(draft.color, ProfileColor::Green);
    assert_eq!(store.load().unwrap(), external);
    drive_catalog_message(&mut app, action(ProfileAction::Save));
    assert_eq!(
        store.load().unwrap().get(first).unwrap().name(),
        "Games revised"
    );

    let lease = ProfileStorage::new(profile.directory(), first)
        .open()
        .unwrap();
    let data = lease.data.clone();
    std::fs::write(data.join("test"), b"synthetic profile data").unwrap();
    let _ = app.update(action(ProfileAction::Delete(first)));
    assert!(data.exists());
    assert!(app.browser_profiles.as_ref().unwrap().get(first).is_some());
    let _ = app.update(action(ProfileAction::CancelDelete));
    let _ = app.update(action(ProfileAction::ConfirmDelete(first)));
    assert!(data.exists());
    let _ = app.update(action(ProfileAction::Delete(first)));
    let job = app
        .update_browser_profiles(ProfileAction::ConfirmDelete(first))
        .expect("confirmed deletion");
    assert!(app.settings.as_ref().unwrap().browser_profiles.busy);
    assert!(
        app.update_browser_profiles(ProfileAction::ConfirmDelete(first))
            .is_none()
    );
    let _ = app.update(job.execute());
    let editor = &app.settings.as_ref().unwrap().browser_profiles;
    assert!(!editor.busy);
    assert!(editor.feedback.is_some());
    assert_eq!(editor.pending_delete, Some(first));
    assert!(data.exists());
    drop(lease);
    // An unmounted private filesystem intentionally no longer has a visible
    // data directory. Check the sealed directory and reopen for the content.
    let vault = root
        .join("browser-profiles")
        .join(first.to_string())
        .join("ciphertext");
    assert!(vault.is_dir());
    {
        let recovered = ProfileStorage::new(profile.directory(), first)
            .open()
            .unwrap();
        assert_eq!(
            std::fs::read(recovered.data.join("test")).unwrap(),
            b"synthetic profile data"
        );
    }

    // A renamed profile invalidates any confirmation that described its old identity.
    let old = store.load().unwrap();
    let mut changed = old.clone();
    let mut replacement = old.get(first).unwrap().draft();
    replacement.name = "Other name".into();
    changed.upsert(Some(first), replacement).unwrap();
    store.replace(&old, &changed).unwrap();
    let job = app
        .update_browser_profiles(ProfileAction::ConfirmDelete(first))
        .expect("previous confirmation");
    let _ = app.update(job.execute());
    assert_eq!(
        app.settings
            .as_ref()
            .unwrap()
            .browser_profiles
            .pending_delete,
        None
    );
    assert!(
        app.update_browser_profiles(ProfileAction::ConfirmDelete(first))
            .is_none()
    );
    assert!(vault.is_dir());
    let _ = app.update(action(ProfileAction::Delete(first)));
    let job = app
        .update_browser_profiles(ProfileAction::ConfirmDelete(first))
        .expect("new confirmation");
    let _ = app.update(job.execute());
    assert!(
        !root
            .join("browser-profiles")
            .join(first.to_string())
            .exists()
    );
    let saved = ProfileStore::new(profile.directory()).load().unwrap();
    assert!(saved.get(first).is_none());
    assert!(saved.get(second).is_some());
    assert_eq!(saved.default_id(), None);

    let _ = app.update(Message::CloseAdd);
    let mut reloaded = App::with_profile(Engine::Real, Some(profile));
    assert!(reloaded.browser_profiles.is_none());
    assert!(!reloaded.browser_access.requested());
    drive_catalog_message(
        &mut reloaded,
        Message::PreferencesPage(SettingsPage::BrowserProfiles),
    );
    assert_eq!(reloaded.browser_profiles.as_ref(), Some(&saved));
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn the_browser_setting_immediately_hides_the_panel_and_blocks_reopening() {
    use crate::ui::dialogs::settings::ProfileAction;

    let root =
        std::env::temp_dir().join(format!("radiance-browser-disabled-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let demo = Engine::Demo(crate::runtime::worker::Demo::Complete);
    let mut app = App::with_profile(demo, Some(profile.clone()));
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    let _ = app.update(Message::ExpandBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Expanded);

    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsBrowserEnabled(false));
    assert!(
        app.browser_enabled(),
        "settings action must be scoped to the browser page"
    );
    drive_catalog_message(&mut app, Message::SettingsPage(SettingsPage::Browser));
    let _ = app.update(Message::SettingsBrowserEnabled(false));
    assert!(!app.browser_enabled());
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    let _ = app.update(Message::SettingsBrowserProfile(ProfileAction::New));
    assert!(
        app.settings
            .as_ref()
            .unwrap()
            .browser_profiles
            .draft
            .is_none()
    );
    let _ = app.update(Message::CloseAdd);
    for message in [Message::ToggleBrowser, Message::ExpandBrowser] {
        let _ = app.update(message);
        assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    }

    let mut reopened = App::with_profile(demo, Some(profile));
    assert!(!reopened.browser_enabled());
    assert!(!reopened.browser_access.requested());
    let _ = reopened.update(Message::Preferences);
    drive_catalog_message(&mut reopened, Message::SettingsPage(SettingsPage::Browser));
    assert!(!reopened.browser_access.requested());
    assert!(reopened.browser_profiles.is_none());
    drive_catalog_message(&mut reopened, Message::SettingsBrowserEnabled(true));
    assert!(reopened.browser_access.requested());
    assert!(reopened.browser_profiles.is_some());
    assert!(reopened.browser_enabled());
    assert_eq!(reopened.browser_panel, BrowserPanelMode::Hidden);
    let _ = reopened.update(Message::CloseAdd);
    drive_catalog_message(&mut reopened, Message::ToggleBrowser);
    assert_eq!(reopened.browser_panel, BrowserPanelMode::Split);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn profile_form_scope_binds_current_opaque_target_not_private_name() {
    use radiance_browser::ProfileDraft;
    let mut app = App::with_profile(Engine::Demo(crate::runtime::worker::Demo::Complete), None);
    let mut settings = Editor::new(app.preferences.clone(), app.graphics, Category::Archive);
    settings.page = SettingsPage::BrowserProfiles;
    app.settings = Some(settings);
    let base = app.accessibility_scope();
    let draft = |id| Some((id, ProfileDraft::default()));
    app.settings.as_mut().unwrap().browser_profiles.draft = draft(None);
    let new = app.accessibility_scope();
    app.settings.as_mut().unwrap().browser_profiles.draft = draft(Some(7));
    let first = app.accessibility_scope();
    app.settings
        .as_mut()
        .unwrap()
        .browser_profiles
        .draft
        .as_mut()
        .unwrap()
        .1
        .name = "Private fixture name".into();
    assert_eq!(first, app.accessibility_scope());
    app.settings.as_mut().unwrap().browser_profiles.draft = draft(Some(8));
    let second = app.accessibility_scope();
    {
        let editor = &mut app.settings.as_mut().unwrap().browser_profiles;
        editor.draft = None;
        editor.pending_delete = Some(7);
    }
    let delete_first = app.accessibility_scope();
    app.settings
        .as_mut()
        .unwrap()
        .browser_profiles
        .pending_delete = Some(8);
    let delete_second = app.accessibility_scope();
    let scopes = [base, new, first, second, delete_first, delete_second];
    assert_eq!(
        scopes
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        scopes.len()
    );
    app.settings.as_mut().unwrap().page = SettingsPage::General;
    let general = app.accessibility_scope();
    app.settings
        .as_mut()
        .unwrap()
        .browser_profiles
        .pending_delete = None;
    assert_eq!(general, app.accessibility_scope());
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn browser_memory_saver_applies_immediately_and_remembers_its_level() {
    use crate::profile::preferences::BrowserMemoryMode;

    let minutes = |minutes: u64| std::time::Duration::from_secs(minutes * 60);
    let mut app = App::with_profile(Engine::Demo(crate::runtime::worker::Demo::Complete), None);
    assert_eq!(app.browser_memory_saver(), Some(minutes(10)));
    let _ = app.update(Message::SettingsBrowserMemorySaver(false));
    assert_eq!(app.browser_memory_saver(), Some(minutes(10)));
    let _ = app.update(Message::Preferences);
    drive_catalog_message(&mut app, Message::SettingsPage(SettingsPage::Browser));
    for (mode, timeout) in [
        (BrowserMemoryMode::Moderate, 30),
        (BrowserMemoryMode::Balanced, 10),
        (BrowserMemoryMode::Maximum, 3),
    ] {
        let _ = app.update(Message::SettingsBrowserMemoryMode(mode));
        assert_eq!(app.browser_memory_saver(), Some(minutes(timeout)));
    }
    let _ = app.update(Message::SettingsBrowserMemorySaver(false));
    assert_eq!(app.browser_memory_saver(), None);
    let _ = app.update(Message::SettingsBrowserMemoryMode(
        BrowserMemoryMode::Moderate,
    ));
    let _ = app.update(Message::SettingsBrowserMemorySaver(true));
    assert_eq!(app.browser_memory_saver(), Some(minutes(3)));
    let _ = app.update(Message::SettingsBrowserEnabled(false));
    assert_eq!(app.browser_memory_saver(), None);
    let _ = app.update(Message::SettingsBrowserEnabled(true));
    assert_eq!(app.browser_memory_saver(), Some(minutes(3)));
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn browser_panel_transitions_respect_modal_input() {
    let mut app = App::with_profile(Engine::Demo(crate::runtime::worker::Demo::Complete), None);
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    for (message, expected) in [
        (Message::ExpandBrowser, BrowserPanelMode::Hidden),
        (Message::ToggleBrowser, BrowserPanelMode::Split),
        (Message::ExpandBrowser, BrowserPanelMode::Expanded),
        (Message::ExpandBrowser, BrowserPanelMode::Split),
        (Message::HideBrowser, BrowserPanelMode::Hidden),
        (Message::HideBrowser, BrowserPanelMode::Hidden),
        (Message::ToggleBrowser, BrowserPanelMode::Split),
        (Message::ExpandBrowser, BrowserPanelMode::Expanded),
        (Message::ToggleBrowser, BrowserPanelMode::Hidden),
        (Message::ToggleBrowser, BrowserPanelMode::Split),
        (Message::ToggleBrowser, BrowserPanelMode::Hidden),
    ] {
        let _ = app.update(message);
        assert_eq!(app.browser_panel, expected);
    }
    app.draft = Some(Draft::default());
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    app.browser_panel = BrowserPanelMode::Split;
    for message in [
        Message::ToggleBrowser,
        Message::HideBrowser,
        Message::ExpandBrowser,
    ] {
        let _ = app.update(message);
        assert_eq!(app.browser_panel, BrowserPanelMode::Split);
    }
    app.draft = None;
    let _ = app.update(Message::ExpandBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Expanded);
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn browser_security_rejects_unencrypted_catalog_and_allows_explicit_temporary_session() {
    use crate::ui::dialogs::settings::BrowserSecurityAction as Action;
    let root = std::env::temp_dir().join(format!(
        "radiance-legacy-catalog-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let legacy = root.join("browser-profiles.json");
    let bytes = b"synthetic legacy catalog";
    use std::io::Write;
    radiance_platform::fs::create_new_private(&legacy)
        .unwrap()
        .write_all(bytes)
        .unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    assert!(app.browser_profiles.is_none());
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    assert_eq!(
        app.settings.as_ref().unwrap().page,
        SettingsPage::BrowserProfiles
    );
    let retry = app
        .update_browser_security(Action::Retry)
        .expect("explicit retry");
    assert!(app.browser_access.busy());
    assert!(app.update_browser_security(Action::Temporary).is_none());
    let _ = app.update(retry.execute());
    assert!(!app.browser_access.busy());
    assert!(
        app.settings
            .as_ref()
            .unwrap()
            .browser_profiles
            .security
            .failed
    );
    assert!(!root.join("browser-profiles.sealed").exists());
    assert_eq!(std::fs::read(&legacy).unwrap(), bytes);
    let _ = app.update_browser_security(Action::Temporary);
    assert_eq!(app.browser_panel, BrowserPanelMode::Split);
    assert!(app.browser_profiles.is_none());
    assert!(app.settings.is_none());
    assert!(!root.join("browser-profiles.sealed").exists());
    assert_eq!(std::fs::read(&legacy).unwrap(), bytes);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn encrypted_catalog_retry_restores_profiles_without_a_migration_flow() {
    keyring::assert_isolated();
    use crate::ui::dialogs::settings::BrowserSecurityAction as Action;
    use radiance_browser::{ProfileCatalog, ProfileDraft, ProfileStore};
    let root = std::env::temp_dir().join(format!(
        "radiance-encrypted-retry-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let store = ProfileStore::new(&root);
    let mut catalog = ProfileCatalog::default();
    let id = catalog
        .upsert(
            None,
            ProfileDraft {
                name: "Synthetic secure profile".into(),
                ..Default::default()
            },
        )
        .unwrap();
    store.replace(&ProfileCatalog::default(), &catalog).unwrap();
    let sealed = root.join("browser-profiles.sealed");
    let ciphertext = std::fs::read(&sealed).unwrap();
    let mut damaged = ciphertext.clone();
    damaged[8] ^= 1;
    std::fs::write(&sealed, damaged).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    assert!(app.browser_profiles.is_none());
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    std::fs::write(&sealed, &ciphertext).unwrap();
    let retry = app.update_browser_security(Action::Retry).expect("retry");
    let _ = app.update(retry.execute());
    assert!(!app.browser_access.busy());
    assert_eq!(
        app.browser_profiles.as_ref().unwrap().get(id),
        catalog.get(id)
    );
    let editor = &app.settings.as_ref().unwrap().browser_profiles;
    assert!(!editor.security.busy && !editor.security.failed);
    assert_eq!(editor.catalog.as_ref(), Some(&catalog));
    assert_eq!(std::fs::read(&sealed).unwrap(), ciphertext);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(feature = "browser", target_os = "linux"))]
mod shortcuts;

#[cfg(all(feature = "browser", feature = "browser-gpu", target_os = "linux"))]
mod gpu;

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn browser_catalog_is_not_loaded_until_requested() {
    let root = std::env::temp_dir().join(format!(
        "radiance-lazy-catalog-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    assert!(app.browser_profiles.is_none());
    assert!(!app.browser_access.requested());

    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(SettingsPage::Interface));
    assert!(!app.browser_access.requested());
    assert!(app.browser_profiles.is_none());
    let _ = app.update(Message::CloseAdd);
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Split);
    assert!(app.browser_access.requested());
    assert!(app.browser_profiles.is_some());
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn canceled_catalog_open_never_reopens_after_completion() {
    let root = std::env::temp_dir().join(format!(
        "radiance-catalog-cancel-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let task = app.update(Message::ToggleBrowser);
    assert!(app.browser_catalog_opening());
    assert!(!app.browser_catalog_available());
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);

    // A completion for an unrelated serial does not unlock or launch anything.
    let _ = app.update(Message::BrowserSecurityFinished(
        u64::MAX,
        Box::new(Ok(Default::default())),
    ));
    assert!(app.browser_catalog_opening());
    assert!(!app.browser_catalog_available());

    let _ = app.update(Message::ToggleBrowser);
    assert!(!app.browser_catalog_opening());
    assert!(
        app.browser_catalog_loading(),
        "cancellation doesn't pretend the worker exited"
    );
    drive_catalog_task(&mut app, task);
    assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
    assert!(app.settings.is_none());
    assert!(app.browser_catalog_available());
    // A subsequent distinct click uses the authenticated snapshot.
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    assert_eq!(app.browser_panel, BrowserPanelMode::Split);
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn failed_refresh_keeps_authenticated_snapshot_without_permission_to_create_sessions() {
    let root = std::env::temp_dir().join(format!(
        "radiance-catalog-refresh-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    drive_catalog_message(&mut app, Message::ToggleBrowser);
    let old = app.browser_profiles.clone();
    assert!(app.browser_catalog_available());
    app.browser_has_protected_host = true;

    let legacy = root.join("browser-profiles.json");
    std::fs::write(&legacy, b"unreadable legacy catalog").unwrap();
    let task = app.update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
    assert!(app.browser_catalog_loading());
    assert!(!app.browser_catalog_available());
    assert_eq!(app.browser_profiles, old);
    assert!(
        app.settings
            .as_ref()
            .unwrap()
            .browser_profiles
            .catalog
            .is_none()
    );
    drive_catalog_task(&mut app, task);
    assert_eq!(app.browser_panel, BrowserPanelMode::Split);
    assert_eq!(app.browser_profiles, old);
    assert!(!app.browser_catalog_available());
    let state = &app.settings.as_ref().unwrap().browser_profiles;
    assert!(state.catalog.is_none() && state.security.failed);
    assert!(!state.security.temporary_allowed);
    let _ =
        app.update_browser_security(crate::ui::dialogs::settings::BrowserSecurityAction::Temporary);
    assert!(app.settings.is_some());
    assert!(!app.browser_temporary_session);

    std::fs::remove_file(&legacy).unwrap();
    drive_catalog_message(
        &mut app,
        Message::SettingsBrowserSecurity(
            crate::ui::dialogs::settings::BrowserSecurityAction::Retry,
        ),
    );
    assert!(app.browser_catalog_available());
    assert_eq!(app.browser_panel, BrowserPanelMode::Split);
    assert_eq!(app.browser_profiles, old);
    assert!(
        app.settings
            .as_ref()
            .unwrap()
            .browser_profiles
            .catalog
            .is_some()
    );
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
