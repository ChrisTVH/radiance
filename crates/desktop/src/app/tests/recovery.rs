use super::*;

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
        single_attempt: false,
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
        single_attempt: false,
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
