use super::*;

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
            single_attempt: false,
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
fn a_missing_completed_file_and_directory_can_be_removed_from_history() {
    use std::{fs, io::Write};
    let root = MissingHistoryFixture::new();
    let profile = Profile::open(&root.path().join("profile")).unwrap();
    let destination_dir = root.path().join("downloads");
    fs::create_dir(&destination_dir).unwrap();
    let path = destination_dir.join("completed.zip");
    let id = DownloadId(164);
    let journal = profile.journal(id.0);
    let mut part = radiance_storage::PartialFile::create(&path)
        .unwrap()
        .enroll(&journal, "https://example.test/file", r#""etag""#, 4)
        .unwrap();
    part.write_all(b"done").unwrap();
    part.publish().unwrap();
    let transfer = Download::restore_history(id, 4, Some(4), None, State::Completed).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let entry = test_entry(transfer, Some(path.clone()));
    // A live application may already have restored the journal on startup.
    app.entries.retain(|entry| entry.transfer.id() != id);
    persist_entry(app.profile.as_ref(), &entry);
    app.entries.push(entry);
    app.selected = Some(id);
    let moved = root.path().join("moved.zip");
    fs::rename(&path, &moved).unwrap();
    let _ = app.update(Message::ShowDelete);
    assert!(app.delete_prompt.as_ref().unwrap().missing_file);

    fs::write(&path, b"replacement").unwrap();
    let _ = app.update(Message::DeleteConfirmed);
    assert!(app.delete_prompt.as_ref().unwrap().error);
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
    assert!(journal.is_file());
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&destination_dir).unwrap();
    let _ = app.update(Message::DeleteConfirmed);
    assert!(app.delete_prompt.is_none());
    assert!(app.entries.is_empty());
    assert!(!journal.exists());
    assert!(crate::profile::history::read_all(app.profile.as_ref().unwrap()).is_empty());
    assert_eq!(fs::read(&moved).unwrap(), b"done");
    let restored = App::with_profile(Engine::Real, app.profile.take());
    assert!(restored.entries.is_empty());
}

#[test]
fn a_missing_completed_confirmation_cannot_remove_partial_or_unreadable_paths() {
    use std::{fs, io::Write};
    let root = MissingHistoryFixture::new();
    let target = root.path().join("completed.zip");
    let id = DownloadId(165);
    let mut app = App::with_profile(Engine::Real, None);
    let transfer = Download::restore_history(id, 4, Some(4), None, State::Completed).unwrap();
    let mut entry = test_entry(transfer, Some(target.clone()));
    let retained = root.path().join(".radiance-fixture.part");
    fs::File::create(&retained)
        .unwrap()
        .write_all(b"keep")
        .unwrap();
    entry.retained = Some(retained.clone());
    app.entries.push(entry);
    app.selected = Some(id);
    let _ = app.update(Message::ShowDelete);
    assert!(app.delete_prompt.as_ref().unwrap().missing_file);
    let _ = app.update(Message::DeleteConfirmed);
    assert!(app.delete_prompt.as_ref().unwrap().error);
    assert_eq!(fs::read(&retained).unwrap(), b"keep");
    assert_eq!(app.entries.len(), 1);

    let _ = app.update(Message::CloseAdd);
    // ENOTDIR differs from ENOENT even if neither path is a usable file.
    app.entries[0].path = Some(retained.join("child.zip"));
    let _ = app.update(Message::ShowDelete);
    let prompt = app.delete_prompt.as_ref().unwrap();
    assert!(prompt.capture_failed && prompt.error && !prompt.missing_file);
    let _ = app.update(Message::DeleteConfirmed);
    assert_eq!(app.entries.len(), 1);
    assert_eq!(fs::read(&retained).unwrap(), b"keep");
}

struct MissingHistoryFixture(PathBuf);

impl MissingHistoryFixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "radiance-missing-history-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for MissingHistoryFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
