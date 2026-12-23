use super::*;
use std::path::PathBuf;

fn test_entry(transfer: Download, path: Option<PathBuf>) -> Entry {
    Entry {
        transfer,
        name: "example.zip".into(),
        category: Category::Archive,
        description: "preserve the history row".into(),
        path,
        retained: None,
        telemetry: Telemetry::default(),
        category_override: None,
    }
}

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
fn background_notices_respect_focus_preferences_and_demo_mode() {
    use crate::runtime::notifications::NotificationKind as Kind;

    let mut app = App::with_profile(Engine::Real, None);
    assert_eq!(app.preferences.notifications, [true; 4]);
    for kind in Kind::ALL {
        app.notify_background(kind);
    }
    assert!(app.notifications.observed.is_empty());

    let _ = app.update(Message::NotificationFocus(false));
    app.preferences.notifications[Kind::Restarted.index()] = false;
    for kind in Kind::ALL {
        app.notify_background(kind);
    }
    assert_eq!(
        app.notifications.observed,
        [
            Kind::Completed,
            Kind::NetworkFailed,
            Kind::ActionRequired,
            Kind::Started
        ]
    );
    app.preferences.notification_started = false;
    app.notify_background(Kind::Started);
    assert_eq!(app.notifications.observed.len(), 4);

    let _ = app.update(Message::NotificationFocus(true));
    app.notify_background(Kind::Completed);
    assert_eq!(app.notifications.observed.len(), 4);

    let mut demo = App::with_profile(Engine::Demo(crate::runtime::worker::Demo::Complete), None);
    let _ = demo.update(Message::NotificationFocus(false));
    demo.notify_background(Kind::Completed);
    assert!(demo.notifications.observed.is_empty());
}

#[test]
fn background_transfer_notices_match_terminal_events_and_actual_restarts() {
    use crate::runtime::notifications::NotificationKind as Kind;

    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::NotificationFocus(false));
    let now = SystemTime::UNIX_EPOCH;
    for case in 0..3 {
        let id = DownloadId(89 + case);
        let mut download = if case == 0 {
            Download::restore_history(id, 2, Some(4), Some(now), State::Paused(PauseReason::User))
                .unwrap()
        } else {
            Download::new(id)
        };
        let command = if case == 0 {
            Command::Resume
        } else {
            Command::Start
        };
        download.command(command, now).unwrap();
        let attempt = download.active_attempt().unwrap();
        app.entries.push(test_entry(download, None));
        match case {
            0 => {
                // Notify once when a restart really happens, not during a retry prompt.
                for _ in 0..2 {
                    let _ = app.update(Message::Transfer(id, attempt, Notice::Restarted));
                }
                let _ = app.update(Message::Transfer(
                    id,
                    attempt,
                    Notice::Event(Event::Progress {
                        attempt,
                        received: 4,
                        total: Some(4),
                    }),
                ));
                for _ in 0..2 {
                    let _ = app.update(Message::Transfer(
                        id,
                        attempt,
                        Notice::Event(Event::Published(attempt)),
                    ));
                }
            }
            1 => {
                let _ = app.update(Message::Transfer(
                    id,
                    attempt,
                    Notice::Diagnostic(Diagnostic::ConnectionInterrupted),
                ));
                // A retrying row has not failed yet.
                let _ = app.update(Message::Transfer(
                    id,
                    attempt,
                    Notice::Event(Event::Interrupted(attempt)),
                ));
                assert_eq!(app.notifications.observed.len(), 2);
                // Simulate the last attempt of the same download.
                let entry = app.entries.last_mut().unwrap();
                entry
                    .transfer
                    .event(Event::StartRetry(attempt), now)
                    .unwrap();
                let next = entry.transfer.active_attempt().unwrap();
                app.retries.insert(id, MAX_AUTO_RETRIES);
                let _ = app.update(Message::Transfer(
                    id,
                    next,
                    Notice::Event(Event::Interrupted(next)),
                ));
                assert!(
                    app.replacement
                        .as_ref()
                        .is_some_and(|prompt| prompt.id == id)
                );
            }
            _ => {
                let _ = app.update(Message::Transfer(
                    id,
                    attempt,
                    Notice::Diagnostic(Diagnostic::HttpStatus(404)),
                ));
                let _ = app.update(Message::Transfer(
                    id,
                    attempt,
                    Notice::Event(Event::Failed {
                        attempt,
                        reason: Failure::SourceUnavailable,
                    }),
                ));
                // The other failure notifies without replacing the open prompt.
                assert!(
                    app.replacement
                        .as_ref()
                        .is_some_and(|prompt| prompt.id == DownloadId(90))
                );
            }
        }
    }
    assert_eq!(
        app.notifications.observed,
        [
            Kind::Restarted,
            Kind::Completed,
            Kind::NetworkFailed,
            Kind::ActionRequired
        ]
    );
}

#[test]
fn history_actions_do_not_target_a_filtered_out_download() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(42);
    let row =
        Download::restore_history(id, 3, Some(9), None, State::Paused(PauseReason::User)).unwrap();
    app.entries.push(test_entry(row, None));
    for hide in [
        Message::Search("missing".into()),
        Message::Category(Some(Category::Music)),
        Message::Filter(StatusFilter::Finished),
    ] {
        let _ = app.update(Message::Search(String::new()));
        let _ = app.update(Message::Category(None));
        let _ = app.update(Message::Filter(StatusFilter::All));
        let _ = app.update(Message::Select(id));
        assert_eq!(app.progress_entry().unwrap().transfer.id(), id);
        let _ = app.update(Message::CloseAdd);
        assert!(app.can_resume() && app.can_delete());
        let _ = app.update(hide);
        assert!(app.visible_entries().is_empty());
        assert_eq!(app.selected, None);
        assert!(!app.can_resume() && !app.can_delete());
        let _ = app.update(Message::ShowDelete);
        let _ = app.update(Message::ShowProperties);
        assert!(!app.has_modal());
    }
}

#[test]
fn a_second_click_deselects_rows_that_do_not_open_progress() {
    let mut app = App::with_profile(Engine::Real, None);
    let now = SystemTime::UNIX_EPOCH;
    for id in [DownloadId(90), DownloadId(91)] {
        let transfer = Download::restore_history(
            id,
            4,
            Some(10),
            Some(now),
            State::Failed(Failure::TransientNetwork),
        )
        .unwrap();
        app.entries.push(test_entry(transfer, None));
    }
    let _ = app.update(Message::Select(DownloadId(90)));
    assert_eq!(app.selected, Some(DownloadId(90)));
    let _ = app.update(Message::Select(DownloadId(91)));
    assert_eq!(app.selected, Some(DownloadId(91)));
    let _ = app.update(Message::Select(DownloadId(91)));
    assert_eq!(app.selected, None);
    assert!(!app.has_modal());
}

#[test]
fn clicking_an_active_row_opens_progress_and_keeps_pause_available() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(90);
    let mut transfer = Download::new(id);
    transfer
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    app.entries.push(test_entry(transfer, None));
    app.selected = Some(id); // A newly started row is selected by the app, not by a click.
    let _ = app.update(Message::Select(id));
    assert!(app.has_modal());
    assert_eq!(app.progress_entry().unwrap().transfer.id(), id);
    assert!(app.can_pause());
    let _ = app.update(Message::ToggleProgressDetails);
    assert!(app.show_progress_details);
    let _ = app.update(Message::Pause);
    assert_eq!(
        app.progress_entry().unwrap().transfer.state(),
        State::Paused(PauseReason::User)
    );
    let _ = app.update(Message::CloseAdd);
    assert!(!app.has_modal());
    assert_eq!(app.selected, Some(id));
    assert!(!app.has_checkpoint(id));
    let _ = app.update(Message::Select(id));
    assert_eq!(app.selected, Some(id));
    assert_eq!(
        app.progress_entry().unwrap().transfer.state(),
        State::Paused(PauseReason::User)
    );
    assert!(!app.active() && app.worker.is_empty());
}

#[test]
fn missing_source_prompts_for_a_new_link_but_throttling_does_not() {
    for (diagnostic, prompts) in [
        (Diagnostic::HttpStatus(404), true),
        (Diagnostic::RequestFailed, true),
        (Diagnostic::InvalidResponse, true),
        (Diagnostic::HttpStatus(429), false),
        (Diagnostic::HttpStatus(503), false),
        (Diagnostic::Storage, false),
    ] {
        let mut app = App::with_profile(Engine::Real, None);
        let id = DownloadId(62);
        let mut transfer = Download::new(id);
        transfer
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        let attempt = transfer.active_attempt().unwrap();
        app.entries
            .push(test_entry(transfer, Some("/tmp/fixture.zip".into())));
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            Notice::Diagnostic(diagnostic),
        ));
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            Notice::Event(Event::Failed {
                attempt,
                reason: Failure::SourceUnavailable,
            }),
        ));
        assert_eq!(app.replacement.is_some(), prompts);
        if prompts {
            let _ = app.update(Message::ReplacementChanged("file:///tmp/private".into()));
            let _ = app.update(Message::SubmitReplacement);
            assert!(app.replacement.as_ref().unwrap().invalid);
            assert!(!app.active());
        }
    }
}

#[test]
fn deleting_a_completed_file_requires_confirmation_and_rejects_replacement() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("radiance-delete-flow-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = root.join("completed.zip");
    fs::write(&path, b"old!").unwrap();
    let id = DownloadId(64);
    let transfer = Download::restore_history(id, 4, Some(4), None, State::Completed).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let entry = test_entry(transfer, Some(path.clone()));
    persist_entry(app.profile.as_ref(), &entry);
    app.entries.push(entry);
    app.selected = Some(id);
    let _ = app.update(Message::ShowDelete);
    assert_eq!(fs::read(&path).unwrap(), b"old!");
    fs::rename(&path, root.join("old-copy.zip")).unwrap();
    fs::write(&path, b"new!").unwrap();
    let _ = app.update(Message::DeleteConfirmed);
    assert!(app.delete_prompt.as_ref().unwrap().error);
    assert_eq!(app.entries.len(), 1);
    assert_eq!(fs::read(&path).unwrap(), b"new!");
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::ShowDelete);
    let _ = app.update(Message::DeleteConfirmed);
    assert!(!path.exists());
    assert_eq!(fs::read(root.join("old-copy.zip")).unwrap(), b"old!");
    assert!(app.entries.is_empty());
    assert!(crate::profile::history::read_all(app.profile.as_ref().unwrap()).is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_completed_history_row_cannot_delete_a_newer_download_at_the_same_path() {
    use std::fs;
    let root =
        std::env::temp_dir().join(format!("radiance-delete-redownload-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let path = root.join("fresh.zip");
    fs::write(&path, b"new artifact").unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let original = DownloadId(71);
    let redownload = DownloadId(72);
    let completed =
        |id| Download::restore_history(id, 12, Some(12), None, State::Completed).unwrap();
    app.entries
        .push(test_entry(completed(original), Some(path.clone())));
    app.selected = Some(original);
    let _ = app.update(Message::ShowDelete);
    assert!(app.delete_prompt.is_some());

    // A previously opened prompt also loses authority when another row now
    // owns this destination, independently of the confirmation snapshot.
    app.entries
        .push(test_entry(completed(redownload), Some(path.clone())));
    let _ = app.update(Message::DeleteConfirmed);
    assert!(app.delete_prompt.as_ref().unwrap().error);
    assert_eq!(app.entries.len(), 2);
    assert_eq!(fs::read(&path).unwrap(), b"new artifact");
    let _ = app.update(Message::CloseAdd);
    assert!(!app.can_delete());
    let _ = app.update(Message::ShowDelete);
    assert!(app.delete_prompt.is_none());

    app.selected = Some(redownload);
    assert!(app.can_delete());
    let _ = app.update(Message::ShowDelete);
    let _ = app.update(Message::DeleteConfirmed);
    assert!(!path.exists());
    assert_eq!(app.entries.len(), 1);
    assert_eq!(app.entries[0].transfer.id(), original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pause_without_checkpoint_restarts_the_same_row_from_zero() {
    let mut app = App::with_profile(Engine::Demo(crate::runtime::worker::Demo::Complete), None);
    let id = DownloadId(65);
    let transfer =
        Download::restore_history(id, 4, Some(9), None, State::Paused(PauseReason::User)).unwrap();
    app.entries.push(test_entry(
        transfer,
        Some("/tmp/radiance-restart-fixture.zip".into()),
    ));
    app.selected = Some(id);
    app.sources
        .insert(id, "http://127.0.0.1/example.zip".into());
    let _ = app.update(Message::Resume);
    assert_eq!(app.entries.len(), 1);
    assert_eq!(app.entries[0].transfer.id(), id);
    assert_eq!(app.entries[0].transfer.progress().received(), 0);
    assert!(app.entries[0].telemetry.restarted);
    assert!(app.active());
}

#[test]
fn quota_warning_does_not_stop_and_reaching_it_keeps_the_checkpoint() {
    let mut app = App::with_profile(Engine::Real, None);
    app.preferences.quota_enabled = true;
    app.preferences.quota_warn = true;
    let id = DownloadId(655);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 45,
                total: Some(100),
            },
            now,
        )
        .unwrap();
    app.entries.push(test_entry(transfer, None));
    app.selected = Some(id);
    let _ = app.update(Message::Transfer(id, attempt, Notice::Recoverable));
    let _ = app.update(Message::Transfer(id, attempt, Notice::Checkpoint(45)));
    app.connection
        .restore_quota(Some(radiance_desktop::QuotaSnapshot {
            started_at: SystemTime::now(),
            bytes: 180_000_000,
            warned: true,
        }));
    let _ = app.update(Message::Transfer(id, attempt, Notice::QuotaWarning));
    assert!(app.active());
    assert_eq!(
        app.entries[0].telemetry.diagnostic,
        Some(Diagnostic::QuotaWarning)
    );

    // A queued warning may be older than the configured limit.
    app.preferences.quota_mb = 300;
    app.configure_connection();
    let _ = app.update(Message::Transfer(id, attempt, Notice::QuotaWarning));
    assert_ne!(
        app.entries[0].telemetry.diagnostic,
        Some(Diagnostic::QuotaWarning)
    );
    app.preferences.quota_mb = 200;
    app.configure_connection();

    let _ = app.update(Message::Transfer(id, attempt, Notice::QuotaReached));
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Paused(PauseReason::User)
    );
    assert_eq!(
        app.entries[0].telemetry.diagnostic,
        Some(Diagnostic::QuotaReached)
    );
    assert_eq!(app.entries[0].telemetry.checkpoint, Some(45));
    assert!(app.retry_at.is_empty() && app.retry_request.is_empty());
    assert!(app.can_resume());

    let _ = app.update(Message::Transfer(id, attempt, Notice::QuotaWarning));
    assert_eq!(
        app.entries[0].telemetry.diagnostic,
        Some(Diagnostic::QuotaReached)
    );
}

#[test]
fn cancelling_an_active_worker_waits_for_its_acknowledgement() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(21);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 4,
                total: Some(9),
            },
            now,
        )
        .unwrap();
    app.entries.push(test_entry(transfer, None));
    app.selected = Some(id);
    let stop = Arc::new(AtomicBool::new(false));
    app.worker.insert(id, stop.clone());

    assert!(app.can_delete());
    let _ = app.request_stop(PauseReason::Cancelled);
    assert!(stop.load(Ordering::Relaxed));
    assert!(app.active());
    assert!(app.cancel_in_progress(id));
    assert!(!app.can_resume());
    let _ = app.update(Message::Transfer(id, attempt, Notice::Paused));
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Paused(PauseReason::Cancelled)
    );
    assert_eq!(app.entries[0].transfer.progress().received(), 4);
    assert!(app.can_delete());
    assert!(!app.has_checkpoint(id)); // Live byte counts are not proof of a checkpoint.
    let _ = app.update(Message::Retry(id, attempt));
    assert!(!app.active());
}

#[test]
fn resuming_clears_the_interruption_in_the_dialog_and_local_history() {
    use std::fs;
    let root =
        std::env::temp_dir().join(format!("radiance-resume-diagnostic-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let id = DownloadId(93);
    let mut app = App::with_profile(
        Engine::Demo(crate::runtime::worker::Demo::Complete),
        Some(profile),
    );
    let transfer = Download::restore_checkpoint(id, 5, 10, None, false, PauseReason::User).unwrap();
    let mut entry = test_entry(transfer, None);
    entry.telemetry = Telemetry::restored(Some(5), Some(Diagnostic::ConnectionInterrupted));
    persist_entry(app.profile.as_ref(), &entry);
    app.entries.push(entry);
    app.selected = Some(id);
    app.showing_progress = Some(id);
    app.recoverable.insert(id);

    let _ = app.update(Message::Resume);
    let resumed = app.progress_entry().unwrap();
    assert_eq!(resumed.transfer.state(), State::Downloading);
    assert_eq!(resumed.telemetry.checkpoint, Some(5));
    assert_eq!(resumed.telemetry.diagnostic, None);
    // The UI clears the warning synchronously, but the startup persistence
    // now runs on the download worker and must be allowed to catch up.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let history = crate::profile::history::read_all(app.profile.as_ref().unwrap());
        if history
            .first()
            .is_some_and(|(_, row)| row.details.diagnostic.is_none())
        {
            break;
        }
        assert!(Instant::now() < deadline, "startup history was not written");
        std::thread::sleep(Duration::from_millis(5));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn exhausted_retries_offer_a_new_link_without_touching_the_checkpoint() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(39);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer =
        Download::restore_checkpoint(id, 64, 100, Some(now), false, PauseReason::User).unwrap();
    transfer.command(Command::Resume, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    let mut entry = test_entry(transfer, None);
    entry.telemetry.checkpoint = Some(64);
    app.entries.push(entry);
    app.selected = Some(id);
    app.showing_progress = Some(id);
    app.recoverable.insert(id);
    app.retries.insert(id, 3);
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Event(Event::Interrupted(attempt)),
    ));
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Failed(Failure::TransientNetwork)
    );
    let prompt = app.replacement.as_ref().unwrap();
    assert_eq!(prompt.id, id);
    assert!(prompt.connection_problem);
    assert!(prompt.url.is_empty());
    assert_eq!(app.entries[0].telemetry.checkpoint, Some(64));

    let _ = app.update(Message::CloseAdd);
    assert!(app.can_resume());
    assert!(app.can_offer_replacement());
    let _ = app.update(Message::OfferReplacement);
    assert!(app.replacement.is_some());
    assert_eq!(app.entries[0].transfer.progress().received(), 64);
}

#[test]
fn a_temporary_cut_waits_for_the_scheduled_retry_without_opening_a_prompt() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(40);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.selected = Some(id);
    app.recoverable.insert(id);
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Event(Event::Interrupted(attempt)),
    ));
    assert_eq!(app.entries[0].transfer.state(), State::WaitingToRetry);
    assert!(app.replacement.is_none());
}

#[test]
fn initial_and_unverified_link_failures_use_the_same_bounded_budget() {
    for replacement in [false, true] {
        let mut app = App::with_profile(Engine::Real, None);
        let id = DownloadId(48);
        let now = SystemTime::UNIX_EPOCH;
        let url = "http://127.0.0.1/retry";
        let path = PathBuf::from("/tmp/unrequested-radiance-retry.zip");
        let mut transfer = Download::new(id);
        transfer.command(Command::Start, now).unwrap();
        if replacement {
            app.recoverable.insert(id);
            app.replacement_attempt.insert(id, url.into());
        }
        let request = if replacement {
            Request::Replace {
                journal: PathBuf::from("/tmp/unrequested-radiance-retry.resume"),
                url: url.into(),
            }
        } else {
            Request::New {
                url: url.into(),
                destination: resolve_destination(url, path.to_str().unwrap()).unwrap(),
                journal: None,
            }
        };
        app.retry_request.insert(id, request);
        app.entries.push(test_entry(transfer, Some(path)));
        app.selected = Some(id);
        for n in 1..=MAX_AUTO_RETRIES {
            let attempt = app.entries[0].transfer.active_attempt().unwrap();
            let _ = app.on_transfer(id, attempt, Notice::Event(Event::Interrupted(attempt)));
            assert_eq!(app.retry_feedback(id).unwrap().0, n);
            assert!(app.replacement.is_none());
            match app.next_retry_request(id).unwrap() {
                Request::Replace { url: candidate, .. } if replacement => {
                    assert_eq!(candidate, url)
                }
                Request::New { url: candidate, .. } if !replacement => {
                    assert_eq!(candidate, url)
                }
                _ => panic!("retried with the wrong request"),
            }
            app.entries[0]
                .transfer
                .event(Event::StartRetry(attempt), now)
                .unwrap();
        }
        let attempt = app.entries[0].transfer.active_attempt().unwrap();
        let _ = app.on_transfer(id, attempt, Notice::Event(Event::Interrupted(attempt)));
        assert!(
            app.replacement
                .as_ref()
                .is_some_and(|prompt| prompt.id == id)
        );
        assert!(app.retry_feedback(id).is_none());
        assert!(app.next_retry_request(id).is_none());
    }
}

#[test]
fn a_failed_replacement_keeps_progress_and_asks_before_restarting() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(90);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 75,
                total: Some(100),
            },
            now,
        )
        .unwrap();
    app.entries.push(test_entry(transfer, None));
    app.resuming_attempt.insert(id);
    let candidate = "http://example.test/new";
    app.replacement_attempt.insert(id, candidate.into());
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Event(Event::Failed {
            attempt,
            reason: Failure::SourceChanged,
        }),
    ));
    let prompt = app.replacement.as_ref().unwrap();
    assert_eq!(
        prompt.restart_reason,
        Some(RestartReason::UnverifiedPartial)
    );
    assert_eq!(prompt.url, candidate);
    assert!(!app.active());
    assert_eq!(app.entries[0].transfer.progress().received(), 75);
    let _ = app.update(Message::ReplacementChanged(
        "http://example.test/alternate".into(),
    ));
    assert_eq!(app.replacement.as_ref().unwrap().restart_reason, None);
    let _ = app.update(Message::CloseAdd);
    assert_eq!(app.entries[0].transfer.progress().received(), 75);
}

#[test]
fn a_terminal_timeout_without_a_retry_also_offers_a_new_link() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(41);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Diagnostic(Diagnostic::Timeout),
    ));
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Event(Event::Failed {
            attempt,
            reason: Failure::TransientNetwork,
        }),
    ));
    assert!(
        app.replacement
            .as_ref()
            .is_some_and(|prompt| prompt.connection_problem)
    );
}

#[test]
fn cancelled_and_unavailable_rows_reopen_with_only_the_verified_offset() {
    use std::{fs, io::Write};
    let root = std::env::temp_dir().join(format!("radiance-cancel-history-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let now = SystemTime::UNIX_EPOCH;
    for id in [DownloadId(21), DownloadId(22), DownloadId(23)] {
        let profile = app.profile.as_ref().unwrap();
        let destination = root.join(format!("file-{}.zip", id.0));
        if id.0 != 23 {
            let mut partial = radiance_storage::PartialFile::create(&destination)
                .unwrap()
                .enroll(
                    &profile.journal(id.0),
                    "http://127.0.0.1/example",
                    "\"fixture\"",
                    9,
                )
                .unwrap();
            partial.write_all(b"abcd").unwrap();
            assert_eq!(partial.checkpoint().unwrap(), 4);
        }
        let mut transfer = Download::new(id);
        transfer.command(Command::Start, now).unwrap();
        let attempt = transfer.active_attempt().unwrap();
        transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 6,
                    total: Some(9),
                },
                now,
            )
            .unwrap();
        if id.0 == 22 {
            transfer
                .event(
                    Event::Failed {
                        attempt,
                        reason: Failure::SourceUnavailable,
                    },
                    now,
                )
                .unwrap();
        } else {
            transfer.command(Command::Cancel, now).unwrap();
        }
        let entry = test_entry(transfer, Some(destination));
        persist_entry(Some(profile), &entry);
    }
    let profile = app.profile.take().unwrap();
    let mut reopened = App::with_profile(Engine::Real, Some(profile));
    assert_eq!(reopened.entries.len(), 3);
    for (id, received, state, can_resume) in [
        (21, 4, State::Paused(PauseReason::Cancelled), true),
        (22, 4, State::Failed(Failure::SourceUnavailable), true),
        (23, 6, State::Paused(PauseReason::Cancelled), true),
    ] {
        reopened.selected = Some(DownloadId(id));
        let entry = reopened.selected_entry().unwrap();
        assert_eq!(entry.transfer.state(), state);
        assert_eq!(entry.transfer.progress().received(), received);
        assert!(!entry.path.as_ref().unwrap().exists());
        assert_eq!(reopened.can_resume(), can_resume);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn paused_history_click_reopens_the_durable_progress_without_starting_work() {
    use std::{fs, io::Write};
    let root = std::env::temp_dir().join(format!(
        "radiance-paused-progress-history-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let id = DownloadId(87);
    let destination = root.join("paused.zip");
    let mut partial = radiance_storage::PartialFile::create(&destination)
        .unwrap()
        .enroll(
            &profile.journal(id.0),
            "http://127.0.0.1/fixture",
            "\"fixture\"",
            10,
        )
        .unwrap();
    partial.write_all(b"four").unwrap();
    assert_eq!(partial.checkpoint().unwrap(), 4);
    partial.write_all(b"xx").unwrap();
    drop(partial);

    let mut app = App::with_profile(Engine::Real, Some(profile));
    assert!(app.has_checkpoint(id));
    for _ in 0..2 {
        let _ = app.update(Message::Select(id));
        let entry = app.progress_entry().unwrap();
        assert_eq!(entry.transfer.id(), id);
        assert!(matches!(entry.transfer.state(), State::Paused(_)));
        assert_eq!(entry.transfer.progress().received(), 4);
        assert_eq!(entry.telemetry.checkpoint, Some(4));
        assert!(entry.telemetry.display_lanes().iter().all(Option::is_none));
        assert!(app.can_resume());
        assert!(!app.active() && app.worker.is_empty());
        let _ = app.update(Message::CloseAdd);
        assert_eq!(app.selected, Some(id));
        assert!(app.progress_entry().is_none());
    }
    drop(app);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resumed_worker_can_rebase_to_the_durable_offset() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(6);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 10,
                total: Some(10),
            },
            now,
        )
        .unwrap();
    transfer.command(Command::Pause, now).unwrap();
    transfer.command(Command::Resume, now).unwrap();
    let resumed = transfer.active_attempt().unwrap();
    app.entries.push(Entry {
        transfer,
        name: "example.zip".into(),
        category: Category::Archive,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: Telemetry::default(),
        category_override: None,
    });

    let _ = app.update(Message::Transfer(
        id,
        resumed,
        Notice::DurableOffset {
            received: 9,
            total: 10,
        },
    ));
    assert_eq!(app.entries[0].transfer.progress().received(), 9);
    let _ = app.update(Message::Transfer(
        id,
        resumed,
        Notice::Event(Event::Progress {
            attempt: resumed,
            received: 10,
            total: Some(10),
        }),
    ));
    let _ = app.update(Message::Transfer(
        id,
        resumed,
        Notice::Event(Event::Published(resumed)),
    ));
    assert_eq!(app.entries[0].transfer.state(), State::Completed);
}

#[test]
fn manual_pause_rejects_a_previously_scheduled_retry() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(3);
    let now = SystemTime::UNIX_EPOCH;
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer.event(Event::Interrupted(attempt), now).unwrap();
    app.entries.push(Entry {
        transfer,
        name: "example.zip".into(),
        category: Category::Archive,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: Telemetry::default(),
        category_override: None,
    });
    app.selected = Some(id);
    app.recoverable.insert(id);
    let _ = app.update(Message::Pause);
    let _ = app.update(Message::Retry(id, attempt));
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Paused(radiance_core::download::PauseReason::User)
    );
    assert!(!app.active());
}

#[test]
fn search_and_sort_compose_with_category_and_state_filters() {
    let mut app = App::with_profile(Engine::Demo(crate::runtime::worker::Demo::Complete), None);
    for (id, (name, description, total, complete)) in [
        ("B.txt", "Café", 20, true),
        ("a.txt", "café", 10, true),
        ("c.zip", "café", 30, true),
        ("d.txt", "café", 40, false),
    ]
    .into_iter()
    .enumerate()
    {
        app.entries.push(Entry {
            transfer: Download::restore(
                DownloadId(id as u64),
                if complete { total } else { 0 },
                total,
                None,
                complete,
            )
            .unwrap(),
            category: crate::profile::formats::category(Path::new(name)),
            name: name.to_owned(),
            description: description.to_owned(),
            path: None,
            retained: None,
            telemetry: Telemetry::default(),
            category_override: None,
        });
    }
    let _ = app.update(Message::Search("  CAFÉ ".into()));
    let _ = app.update(Message::Category(Some(Category::Document)));
    let _ = app.update(Message::Filter(StatusFilter::Finished));
    let _ = app.update(Message::Sort(SortColumn::Size));
    let names = |app: &App| {
        app.visible_entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&app), ["a.txt", "B.txt"]);
    let _ = app.update(Message::Sort(SortColumn::Size));
    assert_eq!(names(&app), ["B.txt", "a.txt"]);
}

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
    let _ = app.update(Message::SettingsPage(SettingsPage::Theme));
    let _ = app.update(Message::SettingsAppearance(chosen_theme));
    assert_eq!(app.appearance.target(), chosen_theme);
    let _ = app.update(Message::SettingsPage(SettingsPage::General));
    let _ = app.update(Message::SettingsLanguage(Some(chosen_language)));
    assert_eq!(app.language, chosen_language);
    let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
    let _ = app.update(Message::SettingsConnections(chosen_limit));
    assert_eq!(app.preferences.max_connections, chosen_limit);
    let _ = app.update(Message::SettingsUnits(ByteUnits::Si));
    assert_eq!(app.preferences.units, ByteUnits::Si);
    assert_eq!(app.settings.as_ref().unwrap().page, SettingsPage::Downloads);

    let _ = app.update(Message::SettingsPage(SettingsPage::Graphics));
    let _ = app.update(Message::SettingsGraphics(crate::graphics::Backend::OpenGl));
    let _ = app.update(Message::SettingsTextSize(crate::graphics::TextSize::P150));
    assert_eq!(app.preferences.text_size.factor(), 1.5);
    assert_eq!(
        app.settings.as_ref().unwrap().values.text_size.factor(),
        1.5
    );
    assert_eq!(app.graphics, crate::graphics::Backend::Software);
    assert_eq!(app.preferences.graphics, crate::graphics::Backend::OpenGl);
    assert_eq!(app.settings.as_ref().unwrap().page, SettingsPage::Graphics);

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
    assert_eq!(saved.theme, chosen_theme);
    assert_eq!(saved.language, Some(chosen_language));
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
    let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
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
    let _ = app.update(Message::SettingsPage(SettingsPage::Graphics));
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
fn add_dialog_blocks_background_actions_and_cancel_discards_the_form() {
    let mut app = App::with_profile(Engine::Real, None);
    let language = app.language;
    let appearance = app.appearance.palette();
    let appearance_target = app.appearance.target();
    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::UrlChanged("https://example.test/file".into()));
    let _ = app.update(Message::ShowAdd);
    let _ = app.update(Message::Filter(StatusFilter::Finished));
    let _ = app.update(Message::Category(Some(Category::Archive)));
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsLanguage(Some(language.switch())));
    let _ = app.update(Message::SettingsAppearance(appearance_target.toggle()));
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
fn stale_worker_cannot_rename_or_complete_a_new_attempt() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(7);
    let mut transfer = Download::new(id);
    let now = SystemTime::UNIX_EPOCH;
    transfer.command(Command::Start, now).unwrap();
    let first = transfer.active_attempt().unwrap();
    transfer.command(Command::Pause, now).unwrap();
    transfer.command(Command::Resume, now).unwrap();
    let second = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt: second,
                received: 3,
                total: Some(10),
            },
            now,
        )
        .unwrap();
    app.entries.push(Entry {
        transfer,
        name: "selected".into(),
        category: Category::Other,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: Telemetry::default(),
        category_override: None,
    });
    let _ = app.update(Message::Transfer(
        id,
        first,
        Notice::Destination(PathBuf::from("/tmp/old.pdf")),
    ));
    let _ = app.update(Message::Transfer(
        id,
        first,
        Notice::Event(Event::Published(first)),
    ));
    assert_eq!(app.entries[0].name, "selected");
    assert_eq!(app.entries[0].transfer.active_attempt(), Some(second));
    let _ = app.update(Message::Transfer(
        id,
        second,
        Notice::Event(Event::Progress {
            attempt: second,
            received: 2,
            total: Some(2),
        }),
    ));
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Failed(Failure::InvalidResponse)
    );
}

#[test]
fn completed_download_records_published_size() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(4);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    app.entries.push(Entry {
        transfer,
        name: "sample".into(),
        category: Category::Other,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: Telemetry::default(),
        category_override: None,
    });
    let attempt = app.entries[0].transfer.active_attempt().unwrap();
    let _ = app.on_transfer(
        id,
        attempt,
        Notice::Destination(PathBuf::from("/tmp/report.pdf")),
    );
    let _ = app.on_transfer(
        id,
        attempt,
        Notice::Event(Event::Progress {
            attempt,
            received: 42,
            total: Some(42),
        }),
    );
    let _ = app.on_transfer(id, attempt, Notice::Event(Event::Published(attempt)));
    assert_eq!(app.entries[0].name, "report.pdf");
    assert_eq!(app.entries[0].category, Category::Document);
    assert_eq!(app.entries[0].transfer.state(), State::Completed);
    assert_eq!(app.entries[0].transfer.progress().total(), Some(42));
}

#[test]
fn restart_from_properties_also_requires_confirmation_to_discard_progress() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(151);
    let transfer = Download::restore_history(
        id,
        4,
        Some(10),
        Some(SystemTime::UNIX_EPOCH),
        State::Failed(Failure::SourceChanged),
    )
    .unwrap();
    // No destination: even before the fix this fixture cannot start a worker.
    app.entries.push(test_entry(transfer, None));
    app.selected = Some(id);
    app.showing_properties = true;
    app.remember_source(id, "https://example.test/file");

    let _ = app.update(Message::RestartChanged);
    let prompt = app.replacement.as_ref().expect("restart confirmation");
    assert_eq!(
        prompt.restart_reason,
        Some(RestartReason::UnverifiedPartial)
    );
    assert_eq!(prompt.id, id);
    let _ = app.update(Message::CloseAdd);
    assert!(!app.active());
    assert_eq!(app.entries[0].transfer.progress().received(), 4);
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Failed(Failure::SourceChanged)
    );
}

#[test]
fn missing_resume_validator_is_only_attributed_to_the_observed_link() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(152);
    let mut transfer = Download::new(id);
    transfer
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.selected = Some(id);
    let source = "https://example.test/file";
    app.remember_source(id, source);
    let _ = app.update(Message::TransferBatch(
        id,
        attempt,
        vec![
            Notice::Event(Event::Progress {
                attempt,
                received: 44,
                total: Some(100),
            }),
            Notice::RetainedPartial(crate::runtime::worker::RetainedPartial {
                path: PathBuf::from("/fixture/retained.part"),
                missing_resume_validator: true,
            }),
            Notice::QuotaReached,
        ],
    ));
    assert_eq!(
        app.entries[0].telemetry.diagnostic,
        Some(Diagnostic::QuotaReached)
    );
    let _ = app.update(Message::Resume);
    assert_eq!(
        app.replacement.as_ref().unwrap().restart_reason,
        Some(RestartReason::MissingVersionValidator)
    );
    assert!(app.worker.is_empty());
    assert_eq!(app.entries[0].transfer.progress().received(), 44);

    let candidate = "https://other.example.test/file";
    let _ = app.update(Message::ReplacementChanged(candidate.into()));
    assert_eq!(app.replacement.as_ref().unwrap().restart_reason, None);
    let _ = app.update(Message::SubmitReplacement);
    assert_eq!(
        app.replacement.as_ref().unwrap().restart_reason,
        Some(RestartReason::UnverifiedPartial)
    );
    let _ = app.update(Message::CloseAdd);
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Paused(PauseReason::User)
    );
    assert_eq!(app.entries[0].transfer.progress().received(), 44);
}

#[test]
fn retained_data_requires_confirmation_even_when_the_last_progress_sample_was_zero() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(153);
    let transfer =
        Download::restore_history(id, 0, Some(10), None, State::Paused(PauseReason::User)).unwrap();
    let mut entry = test_entry(transfer, None);
    entry.retained = Some(PathBuf::from("/fixture/retained.part"));
    app.entries.push(entry);
    app.selected = Some(id);
    app.remember_source(id, "https://example.test/file");
    let _ = app.update(Message::Resume);
    assert_eq!(
        app.replacement.as_ref().unwrap().restart_reason,
        Some(RestartReason::UnverifiedPartial)
    );
    let _ = app.update(Message::CloseAdd);
    assert!(app.worker.is_empty());
    assert!(app.entries[0].retained.is_some());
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

#[test]
fn missing_http_source_stays_out_of_history_and_returns_to_add() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let root = std::env::temp_dir().join(format!("radiance-initial-http-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let target = root.join("missing.bin");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/missing.bin", listener.local_addr().unwrap());
    let origin = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("test origin: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut stream = BufReader::new(stream);
        let mut first = String::new();
        stream.read_line(&mut first).unwrap();
        assert!(first.starts_with("GET /missing.bin HTTP/"));
        loop {
            let mut header = String::new();
            stream.read_line(&mut header).unwrap();
            if header == "\r\n" || header.is_empty() {
                break;
            }
        }
        stream
            .get_mut()
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let id = DownloadId(500);
    let draft = Draft {
        url: url.clone(),
        destination: target.to_string_lossy().into_owned(),
        ..Draft::default()
    };
    let destination = draft.destination().unwrap();
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, Some(target.clone())));
    app.selected = Some(id);
    app.showing_progress = Some(id);
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft,
            remember_folder: true,
        },
    );
    assert!(app.history_order().is_empty());

    Engine::Real.run(
        Request::New {
            url: url.clone(),
            destination,
            journal: Some(profile.journal(id.0)),
        },
        attempt,
        &AtomicBool::new(false),
        &radiance_desktop::TransferOptions::default(),
        |notice| {
            let _ = app.on_transfer(id, attempt, notice);
        },
    );
    origin.join().unwrap();
    assert!(!target.exists());
    assert!(app.history_order().is_empty());
    assert!(crate::profile::history::read_all(&profile).is_empty());
    assert!(
        crate::profile::sources::load(&profile, id)
            .unwrap()
            .is_none()
    );
    assert!(!app.active());
    assert!(app.replacement.is_none());
    let draft = app.draft.as_ref().unwrap();
    assert_eq!(draft.url, url);
    assert_eq!(
        draft.initial_issue,
        Some((
            Failure::SourceUnavailable,
            Some(Diagnostic::HttpStatus(404))
        ))
    );
    let _ = app.update(Message::UrlChanged("http://example.test/other".into()));
    assert!(app.draft.as_ref().unwrap().initial_issue.is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_accepted_empty_file_enters_history_even_without_progress_bytes() {
    let mut app = App::with_profile(Engine::Real, None);
    app.notification_focus(false);
    let id = DownloadId(501);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft: Draft::default(),
            remember_folder: true,
        },
    );
    assert!(app.history_order().is_empty());

    let _ = app.on_transfer(
        id,
        attempt,
        Notice::Event(Event::Progress {
            attempt,
            received: 0,
            total: Some(0),
        }),
    );
    assert!(app.awaiting_source(id));
    assert!(app.history_order().is_empty());
    let _ = app.on_transfer(id, attempt, Notice::Event(Event::Published(attempt)));
    assert!(!app.awaiting_source(id));
    assert_eq!(&*app.history_order(), &[0]);
    assert_eq!(app.entries[0].transfer.state(), State::Completed);
    assert_eq!(
        app.notifications.observed,
        [crate::runtime::notifications::NotificationKind::Completed]
    );
}

#[test]
fn headers_followed_by_an_empty_truncated_body_do_not_create_history() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(502);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft: Draft::default(),
            remember_folder: true,
        },
    );
    app.showing_progress = Some(id);
    let _ = app.on_transfer(id, attempt, Notice::Recoverable);
    let _ = app.on_transfer(
        id,
        attempt,
        Notice::Event(Event::Progress {
            attempt,
            received: 0,
            total: Some(17),
        }),
    );
    let _ = app.on_transfer(id, attempt, Notice::Checkpoint(0));
    assert!(app.history_order().is_empty());
    app.retries.insert(id, MAX_AUTO_RETRIES);
    let _ = app.on_transfer(id, attempt, Notice::Event(Event::Interrupted(attempt)));
    assert!(app.entries.is_empty());
    assert!(!app.recoverable.contains(&id));
    assert!(app.draft.as_ref().unwrap().initial_issue.is_some());
}

#[test]
fn startup_does_not_restore_a_provisional_empty_checkpoint_as_history() {
    let root = std::env::temp_dir().join(format!(
        "radiance-unadmitted-checkpoint-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let profile = Profile::open(&root).unwrap();
    let target = root.join("truncated.zip");
    let journal = profile.journal(75);
    drop(
        radiance_storage::PartialFile::create(&target)
            .unwrap()
            .enroll(
                &journal,
                "https://example.test/truncated.zip",
                "\"fixture\"",
                10,
            )
            .unwrap(),
    );
    let app = App::with_profile(Engine::Real, Some(profile));
    assert!(app.entries.is_empty());
    assert!(!app.has_checkpoint(DownloadId(75)));
    assert!(
        journal.is_file(),
        "startup does not discard another process's retries"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn download_file_settings_save_selected_folder_and_support_reset() {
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
    let _ = app.update(Message::BrowsePartialDirectory);
    assert!(app.picker.is_none());
    let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
    let _ = app.update(Message::SettingsPreserveRemoteModified(true));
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
    assert!(saved.preserve_remote_modified);
    assert_eq!(saved.partial_directory.as_deref(), Some(path.as_path()));
    let _ = app.update(Message::SettingsResetPartialDirectory);
    let saved = Preferences::load(&profile).unwrap();
    assert!(saved.preserve_remote_modified);
    assert!(saved.partial_directory.is_none());
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn started_notice_only_fires_once_when_a_new_transfer_receives_data() {
    use crate::runtime::notifications::NotificationKind as Kind;
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::NotificationFocus(false));
    let id = DownloadId(9_101);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft: Draft::default(),
            remember_folder: false,
        },
    );

    for notice in [
        Notice::Recoverable,
        Notice::Destination(PathBuf::from("/tmp/radiance-start-fixture")),
        Notice::Event(Event::Progress {
            attempt,
            received: 0,
            total: Some(3),
        }),
    ] {
        let _ = app.on_transfer(id, attempt, notice);
    }
    assert!(app.notifications.observed.is_empty());

    for received in [1, 2, 3] {
        let _ = app.on_transfer(
            id,
            attempt,
            Notice::Event(Event::Progress {
                attempt,
                received,
                total: Some(3),
            }),
        );
    }
    assert_eq!(app.notifications.observed, [Kind::Started]);
    let _ = app.on_transfer(id, attempt, Notice::Event(Event::Published(attempt)));
    assert_eq!(app.notifications.observed, [Kind::Started, Kind::Completed]);
}

#[test]
fn independent_transfers_count_servers_and_ignore_stale_stop_notices() {
    let mut app = App::with_profile(Engine::Real, None);
    app.preferences.max_active_downloads = 2;
    app.preferences.max_active_per_host = 1;
    let first = DownloadId(600);
    let second = DownloadId(601);
    let a = Arc::new(AtomicBool::new(false));
    let b = Arc::new(AtomicBool::new(false));
    for (id, url, stop) in [
        (first, "https://EXAMPLE.test:8443/first.zip", a.clone()),
        (second, "https://elsewhere.test/second.zip", b.clone()),
    ] {
        if id == second {
            assert!(!app.has_transfer_slot("http://example.test./different.zip"));
            assert!(app.has_transfer_slot(url));
        }
        let mut transfer = Download::new(id);
        transfer.command(Command::Start, SystemTime::now()).unwrap();
        app.entries.push(test_entry(transfer, None));
        app.remember_source(id, url);
        app.worker.insert(id, stop);
    }
    assert!(!app.has_transfer_slot("https://another.test/third.zip"));
    let first_attempt = app.entries[0].transfer.active_attempt().unwrap();
    let second_attempt = app.entries[1].transfer.active_attempt().unwrap();
    app.selected = Some(first);
    let _ = app.request_stop(PauseReason::User);
    assert!(a.load(Ordering::Relaxed));
    assert!(!b.load(Ordering::Relaxed));
    let mut later = Download::new(first);
    later.command(Command::Start, SystemTime::now()).unwrap();
    later.command(Command::Pause, SystemTime::now()).unwrap();
    later.command(Command::Resume, SystemTime::now()).unwrap();
    let _ = app.on_transfer(first, later.active_attempt().unwrap(), Notice::Paused);
    assert_eq!(app.requested_stop.get(&first), Some(&PauseReason::User));
    assert!(!app.requested_stop.contains_key(&second));
    let _ = app.on_transfer(first, first_attempt, Notice::Paused);
    assert!(!app.worker.contains_key(&first));
    assert!(app.worker.contains_key(&second));
    assert!(app.has_transfer_slot("https://example.test/first.zip"));

    let _ = app.request_shutdown();
    assert!(b.load(Ordering::Relaxed));
    assert_eq!(
        app.requested_stop.get(&second),
        Some(&PauseReason::Shutdown)
    );
    assert!(!app.has_transfer_slot("https://another.test/third.zip"));
    let _ = app.on_transfer(second, second_attempt, Notice::Paused);
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Paused(PauseReason::User)
    );
    assert_eq!(
        app.entries[1].transfer.state(),
        State::Paused(PauseReason::Shutdown)
    );
    assert!(!app.active());
}

#[test]
fn invalid_durable_offset_keeps_worker_slot_until_acknowledged() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(607);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    let stop = Arc::new(AtomicBool::new(false));
    app.worker.insert(id, stop.clone());
    app.schedule_running.insert(id);
    let _ = app.on_transfer(
        id,
        attempt,
        Notice::DurableOffset {
            received: 5,
            total: 4,
        },
    );
    assert!(app.active() && app.worker.contains_key(&id));
    assert!(app.schedule_running.contains(&id));
    assert!(stop.load(Ordering::Relaxed));
    let _ = app.on_transfer(id, attempt, Notice::Paused);
    assert!(!app.active() && !app.worker.contains_key(&id));
    assert!(!app.schedule_running.contains(&id));
    assert_eq!(
        app.entries[0].transfer.state(),
        State::Failed(Failure::InvalidResponse)
    );
}

#[test]
fn invalid_initial_progress_keeps_a_queue_slot_without_admitting_the_row() {
    let mut app = App::with_profile(Engine::Real, None);
    app.notification_focus(false);
    app.preferences.max_active_downloads = 1;
    let id = DownloadId(608);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft: Draft::default(),
            remember_folder: false,
        },
    );
    let stop = Arc::new(AtomicBool::new(false));
    app.worker.insert(id, stop.clone());
    app.schedule_running.insert(id);
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Event(Event::Progress {
            attempt,
            received: 5,
            total: Some(4),
        }),
    ));
    assert!(stop.load(Ordering::Relaxed));
    assert!(app.history_order().is_empty());
    assert!(!app.has_transfer_slot("https://example.test/next"));
    let _ = app.update(Message::Transfer(id, attempt, Notice::Paused));
    assert!(app.has_transfer_slot("https://example.test/next"));
    assert!(app.entries.is_empty() && app.notifications.observed.is_empty());
}

#[test]
fn queued_network_failure_before_first_byte_notifies_only_once_without_history() {
    let mut app = App::with_profile(Engine::Real, None);
    app.notification_focus(false);
    let id = DownloadId(609);
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(test_entry(transfer, None));
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft: Draft::default(),
            remember_folder: false,
        },
    );
    app.schedule_running.insert(id);
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        Notice::Diagnostic(Diagnostic::Timeout),
    ));
    app.retries.insert(id, MAX_AUTO_RETRIES);
    for _ in 0..2 {
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            Notice::Event(Event::Interrupted(attempt)),
        ));
    }
    assert!(app.history_order().is_empty());
    assert_eq!(
        app.notifications.observed,
        [crate::runtime::notifications::NotificationKind::NetworkFailed]
    );
}

#[test]
fn browser_profiles_are_editable_and_deletion_requires_confirmation() {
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

    let _ = app.update(Message::SettingsPage(SettingsPage::Browser));
    let _ = app.update(action(ProfileAction::New));
    let _ = app.update(action(ProfileAction::Name("Games".into())));
    let _ = app.update(action(ProfileAction::Mode(ProfileMode::Persistent)));
    let _ = app.update(action(ProfileAction::Color(ProfileColor::Purple)));
    let _ = app.update(action(ProfileAction::Save));
    let first = app.browser_profiles.as_ref().unwrap().profiles()[0].id();

    let _ = app.update(action(ProfileAction::New));
    let _ = app.update(action(ProfileAction::Name("Research".into())));
    let _ = app.update(action(ProfileAction::Save));
    let second = app.browser_profiles.as_ref().unwrap().profiles()[1].id();

    let _ = app.update(action(ProfileAction::Default(Some(first))));
    let _ = app.update(action(ProfileAction::Edit(first)));
    let _ = app.update(action(ProfileAction::Name("Games and downloads".into())));
    let _ = app.update(action(ProfileAction::Save));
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
    let _ = app.update(action(ProfileAction::Save));
    let editor = &app.settings.as_ref().unwrap().browser_profiles;
    assert_eq!(
        editor.feedback,
        Some(crate::ui::dialogs::settings::ProfileFeedback::Changed)
    );
    let (_, draft) = editor.draft.as_ref().unwrap();
    assert_eq!(draft.name, "Games revised");
    assert_eq!(draft.color, ProfileColor::Green);
    assert_eq!(store.load().unwrap(), external);
    let _ = app.update(action(ProfileAction::Save));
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
    assert!(data.exists());
    let _ = app.update(action(ProfileAction::Delete(first)));
    let job = app
        .update_browser_profiles(ProfileAction::ConfirmDelete(first))
        .expect("new confirmation");
    let _ = app.update(job.execute());
    assert!(!data.exists());
    let saved = ProfileStore::new(profile.directory()).load().unwrap();
    assert!(saved.get(first).is_none());
    assert!(saved.get(second).is_some());
    assert_eq!(saved.default_id(), None);

    let _ = app.update(Message::CloseAdd);
    let reloaded = App::with_profile(Engine::Real, Some(profile));
    assert_eq!(reloaded.browser_profiles.as_ref(), Some(&saved));
    std::fs::remove_dir_all(root).unwrap();
}
