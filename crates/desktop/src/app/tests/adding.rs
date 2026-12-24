use super::*;

#[test]
fn add_and_replacement_require_a_persistable_source_before_launching() {
    let mut app = App::with_profile(Engine::Real, None);
    for url in [
        "https://example.test/file?part=one\ntwo".to_owned(),
        format!("https://example.test/file?{}", "x".repeat(65_536)),
    ] {
        for destination in ["", "/tmp/fixture.zip"] {
            app.draft = Some(Draft {
                url: url.clone(),
                destination: destination.into(),
                ..Draft::default()
            });
            assert!(!app.draft.as_ref().unwrap().can_submit());
            let _ = app.update(Message::Start);
            assert!(app.draft.is_some() && app.entries.is_empty() && app.picker.is_none());
        }
        app.draft = None;
        app.replacement = Some(ReplacementPrompt {
            id: DownloadId(1),
            name: "fixture.zip".into(),
            url,
            invalid: false,
            connection_problem: true,
            restart_reason: None,
            browser_suggested: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_catalog_unavailable: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_catalog_loading: false,
        });
        let _ = app.update(Message::SubmitReplacement);
        assert!(app.replacement.take().unwrap().invalid);
    }
    assert!(
        Draft {
            url: "  https://example.test/file.zip  ".into(),
            ..Draft::default()
        }
        .can_submit()
    );
}

#[test]
fn add_url_reads_one_link_and_uses_the_same_category_as_manual_input() {
    let mut app = App::with_profile(Engine::Real, None);
    let folder = std::env::temp_dir();
    app.preferences.rule_mut(Category::Archive).folder = folder.to_str().unwrap().into();
    let task = app.update(Message::ShowAdd);
    let request = app.draft.as_ref().unwrap().clipboard_request.unwrap();
    assert_eq!(task.units(), 2); // Focus the form and read the standard clipboard once.
    let url = "https://example.test/file.zip?sig=a%2Bb";
    let response = Message::ClipboardUrlRead(request, Some(format!(" \n{url}\n")));
    assert_eq!(format!("{response:?}"), "ClipboardUrlRead");
    let _ = app.update(response);
    let draft = app.draft.as_ref().unwrap();
    assert_eq!(draft.url, url);
    assert_eq!(Path::new(&draft.destination), folder);
    assert!(draft.can_submit());
    assert!(app.entries.is_empty() && !app.active());
    assert!(draft.clipboard_request.is_none());
}

#[test]
fn clipboard_ignores_nonlinks_and_never_overwrites_a_user_edit_or_new_dialog() {
    let mut app = App::with_profile(Engine::Real, None);
    for value in [
        None,
        Some(" "),
        Some("copy https://example.test/a"),
        Some("https://example.test/a https://example.test/b"),
        Some("https://example.test/a\nhttps://example.test/b"),
        Some("file:///tmp/example"),
        Some("https://user:password@example.test/a"),
        Some("https:example.test/a"),
    ] {
        let _ = app.update(Message::ShowAdd);
        let request = app.draft.as_ref().unwrap().clipboard_request.unwrap();
        let _ = app.update(Message::ClipboardUrlRead(request, value.map(str::to_owned)));
        assert!(app.draft.as_ref().unwrap().url.is_empty());
        let _ = app.update(Message::CloseAdd);
    }

    let _ = app.update(Message::ShowAdd);
    let stale = app.draft.as_ref().unwrap().clipboard_request.unwrap();
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::ShowAdd);
    let current = app.draft.as_ref().unwrap().clipboard_request.unwrap();
    let late_url = Some("https://example.test/late.zip".to_owned());
    let _ = app.update(Message::ClipboardUrlRead(stale, late_url.clone()));
    assert_eq!(app.draft.as_ref().unwrap().clipboard_request, Some(current));
    let _ = app.update(Message::UrlChanged(
        "https://example.test/manual.zip".into(),
    ));
    let _ = app.update(Message::UrlChanged(String::new()));
    let _ = app.update(Message::ClipboardUrlRead(current, late_url));
    assert!(app.draft.as_ref().unwrap().url.is_empty());
}

#[test]
fn late_clipboard_does_not_take_over_after_destination_edit() {
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::ShowAdd);
    let request = app.draft.as_ref().unwrap().clipboard_request.unwrap();
    let _ = app.update(Message::DestinationChanged("/tmp/manual.zip".into()));
    let _ = app.update(Message::ClipboardUrlRead(
        request,
        Some("https://example.test/late.zip".into()),
    ));
    let draft = app.draft.as_ref().unwrap();
    assert!(draft.url.is_empty());
    assert_eq!(draft.destination, "/tmp/manual.zip");
}

#[test]
fn missing_configured_folder_cannot_be_used_as_an_implicit_file() {
    let folder = std::env::temp_dir().join(format!(
        "radiance-missing-configured-folder-{}",
        std::process::id(),
    ));
    std::fs::create_dir(&folder).unwrap();
    let mut app = App::with_profile(Engine::Real, None);
    app.preferences.rule_mut(Category::Archive).folder = folder.to_str().unwrap().into();
    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::UrlChanged("https://example.test/file.zip".into()));
    let draft = app.draft.as_ref().unwrap();
    assert!(draft.configured_destination);
    assert!(draft.destination().unwrap().explicit_file().is_none());
    std::fs::remove_dir(&folder).unwrap();
    assert!(app.draft.as_ref().unwrap().destination().is_none());
    let _ = app.update(Message::Start);
    assert!(app.entries.is_empty() && app.picker.is_some());
}

#[test]
fn clipboard_setting_applies_immediately_and_is_persisted() {
    let root = std::env::temp_dir().join(format!(
        "radiance-settings-clipboard-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    assert!(app.preferences.clipboard_autofill);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
    let _ = app.update(Message::SettingsClipboardAutofill(false));
    assert!(!Preferences::load(&profile).unwrap().clipboard_autofill);
    let _ = app.update(Message::CloseAdd);
    assert_eq!(app.update(Message::ShowAdd).units(), 1); // Focus only.
    assert!(app.draft.as_ref().unwrap().clipboard_request.is_none());
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsClipboardAutofill(true));
    assert!(Preferences::load(&profile).unwrap().clipboard_autofill);
    let _ = app.update(Message::CloseAdd);
    assert_eq!(app.update(Message::ShowAdd).units(), 2);
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn add_dialog_blocks_background_actions_and_cancel_discards_the_form() {
    let mut app = App::with_profile(Engine::Real, None);
    let language = app.language.clone();
    let appearance = app.appearance.palette();
    let appearance_target = app.appearance.target();
    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::UrlChanged("https://example.test/file".into()));
    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::Filter(StatusFilter::Finished));
    let _ = app.update(Message::Category(Some(Category::Archive)));
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsLanguage(Some(language.switch().id())));
    let _ = app.update(Message::SettingsTheme(Some(
        radiance_desktop::theme::ThemeResource::builtin(appearance_target.toggle()).id,
    )));
    assert_eq!(app.draft.as_ref().unwrap().url, "https://example.test/file");
    assert_eq!(app.filter, StatusFilter::All);
    assert_eq!(app.category, None);
    assert_eq!(app.language, language);
    assert_eq!(app.appearance.palette(), appearance);
    let _ = app.update(Message::CloseAdd);
    assert!(app.draft.is_none());
    assert!(app.entries.is_empty());
    let _ = app.update(Message::Filter(StatusFilter::Finished));
    assert_eq!(app.filter, StatusFilter::Finished);
}

#[test]
fn a_blank_download_destination_opens_save_mode_but_category_browses_folders() {
    let mut app = App::new(Engine::Demo(crate::runtime::worker::Demo::Complete));
    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::UrlChanged(
        "https://example.test/document.odt".into(),
    ));
    assert!(app.draft.as_ref().unwrap().can_submit());
    let _ = app.update(Message::Start);
    assert_eq!(
        app.picker.as_ref().unwrap().purpose,
        Purpose::Save { start_after: true }
    );
    assert!(app.entries.is_empty());
    let _ = app.update(Message::CloseAdd);
    assert!(app.draft.is_some());
    assert!(app.picker.is_none());
    let _ = app.update(Message::DestinationChanged("/tmp/document.odt".into()));
    let _ = app.update(Message::BrowseDestination);
    assert!(!app.picker.as_ref().unwrap().purpose.shows_types());
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::BrowseCategory);
    let picker = app.picker.as_ref().unwrap();
    assert_eq!(picker.purpose, Purpose::Category);
    assert_eq!(Some(&picker.current), picker.known.first());
}

#[test]
fn add_url_remembers_only_a_confirmed_folder_and_respects_category_overrides() {
    let unique = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "radiance-destination-{}-{unique}",
        std::process::id()
    ));
    let selected = root.join("confirmed");
    let ignored = selected.join("dismissed");
    let category_folder = root.join("archives");
    std::fs::create_dir_all(&ignored).unwrap();
    std::fs::create_dir(&category_folder).unwrap();
    let profile_root = root.join("profile");
    let profile = Profile::open(&profile_root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));

    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::DestinationChanged(
        root.to_str().unwrap().to_owned(),
    ));
    let _ = app.update(Message::BrowseDestination);
    let picker = app.picker.as_mut().unwrap();
    assert_eq!(picker.current, root);
    picker.finish_test_initial_scan();
    let _ = app.update(Message::Picker(PickerAction::Select(selected.clone())));
    let _ = app.update(Message::Picker(PickerAction::Confirm));
    assert!(app.entries.is_empty());
    assert_eq!(
        app.preferences.remembered_folder(),
        Some(selected.as_path())
    );
    let _ = app.update(Message::CloseAdd);
    drop(app);

    let profile = Profile::open(&profile_root).unwrap();
    let mut saved = Preferences::load(&profile).unwrap();
    saved.rule_mut(Category::Archive).folder = category_folder.to_str().unwrap().to_owned();
    saved.save(&profile).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let _ = app.update(Message::ShowAdd);
    assert_eq!(
        Path::new(&app.draft.as_ref().unwrap().destination),
        selected
    );
    let _ = app.update(Message::BrowseDestination);
    let picker = app.picker.as_mut().unwrap();
    assert_eq!(picker.current, selected);
    picker.finish_test_initial_scan();
    let _ = app.update(Message::Picker(PickerAction::Select(ignored)));
    let _ = app.update(Message::CloseAdd);
    assert_eq!(
        app.preferences.remembered_folder(),
        Some(selected.as_path())
    );
    let _ = app.update(Message::UrlChanged(
        "https://example.test/object.zip".into(),
    ));
    assert_eq!(
        Path::new(&app.draft.as_ref().unwrap().destination),
        category_folder
    );
    drop(app);

    let reopened = Profile::open(&profile_root).unwrap();
    assert_eq!(
        Preferences::load(&reopened).unwrap().remembered_folder(),
        Some(selected.as_path())
    );
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn accepts_explicit_http_destination_and_rejects_ambiguous_paths() {
    let mut draft = Draft {
        url: "https://example.com/object".into(),
        destination: "/tmp/object.zip".into(),
        ..Draft::default()
    };
    assert!(draft.destination().is_some());
    draft.destination = "relative.bin".into();
    assert!(draft.destination().is_none());
    draft.destination = "/tmp/".into();
    let folder = draft.destination().unwrap();
    assert_eq!(folder.explicit_file(), None);
    assert_eq!(folder.preview(), PathBuf::from("/tmp/object"));
    draft.destination = "/tmp/object.zip".into();
    draft.url = "ftp://example.com/object".into();
    assert!(draft.destination().is_none());
}

#[test]
fn matches_categories_without_changing_the_filename() {
    assert_eq!(
        crate::profile::formats::category(Path::new("Document.PDF")),
        Category::Document
    );
    assert_eq!(
        crate::profile::formats::category(Path::new("binary")),
        Category::Other
    );
    assert!(StatusFilter::Unfinished.matches(State::Failed(Failure::Storage)));
    assert!(StatusFilter::Finished.matches(State::Completed));
}

#[test]
fn debug_does_not_print_signed_url() {
    assert_eq!(
        format!("{:?}", Message::UrlChanged("secret".into())),
        "UrlChanged"
    );
}
#[test]
fn a_pasted_description_stays_in_the_history_record_budget() {
    let mut app = App::with_profile(Engine::Real, None);
    app.draft = Some(Draft {
        url: "https://example.test/file".into(),
        ..Draft::default()
    });
    let limit = crate::profile::history::MAX_DESCRIPTION_BYTES;
    let description = "á".repeat(limit / 2 + 1);
    let _ = app.update(Message::DescriptionChanged(description.clone()));
    assert_eq!(app.draft.as_ref().unwrap().description, description);
    assert!(!app.draft.as_ref().unwrap().can_submit());
    let _ = app.update(Message::Start);
    assert!(app.picker.is_none());
    assert!(app.entries.is_empty());

    let _ = app.update(Message::DescriptionChanged("á".repeat(limit / 2)));
    let draft = app.draft.unwrap();
    assert!(draft.can_submit());

    let transfer = Download::new(DownloadId(152));
    let data = crate::profile::history::encode_for_save(
        &transfer,
        "example.zip",
        &draft.description,
        None,
        None,
        crate::profile::history::Details::default(),
    );
    assert!(data.ends_with(&draft.description));
    assert!(data.len() < 128 * 1024);
}
