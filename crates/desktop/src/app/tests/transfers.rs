use super::*;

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
        single_attempt: false,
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
        single_attempt: false,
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
fn unknown_checkpoint_hosts_reserve_capacity_conservatively() {
    let mut app = App::with_profile(Engine::Real, None);
    app.preferences.max_active_downloads = 4;
    app.preferences.max_active_per_host = 2;
    let known = DownloadId(911);
    let unknown = DownloadId(912);
    for id in [known, unknown] {
        let mut transfer = Download::new(id);
        transfer.command(Command::Start, SystemTime::now()).unwrap();
        app.entries.push(test_entry(transfer, None));
    }
    app.transfer_hosts.insert(known, "example.test".into());
    app.remember_source(unknown, "https://stale.test/prior");
    app.retry_request.insert(
        unknown,
        Request::Resume(PathBuf::from("/tmp/unread-protected.resume")),
    );

    // The unresolved protected resume might target example.test too. Its stale
    // URL cache cannot reduce the number of reserved slots.
    assert!(!app.has_capacity_for(Some("example.test")));
    assert!(app.has_capacity_for(Some("elsewhere.test")));
    assert!(!app.has_capacity_for(None));

    app.preferences.max_active_per_host = 3;
    assert!(app.has_capacity_for(None));
    app.preferences.max_active_downloads = 2;
    assert!(!app.has_capacity_for(None));
    assert!(!app.has_capacity_for(Some("elsewhere.test")));
}

#[cfg(all(feature = "browser", target_os = "linux"))]
use crate::test_keyring as direct_keyring;

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn single_attempt_form_has_one_get_and_cannot_replay_after_restart() {
    use iced::futures::StreamExt;
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        os::unix::fs::DirBuilderExt,
        sync::atomic::AtomicUsize,
        thread,
        time::Duration,
    };
    direct_keyring::assert_isolated();
    let root = std::env::temp_dir().join(format!("radiance-direct-form-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _scratch = Scratch(root.clone());
    let profile = Profile::open(&root.join("profile")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://{}/file?token=direct-private",
        listener.local_addr().unwrap()
    );
    let hits = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let count = hits.clone();
    let stop = done.clone();
    let server = thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            count.fetch_add(1, Ordering::Relaxed);
            let mut reader = BufReader::new(&mut stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            assert_eq!(first, "GET /file?token=direct-private HTTP/1.1\r\n");
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let line = line.to_ascii_lowercase();
                assert!(!line.starts_with("range:"));
                assert!(!line.starts_with("cookie:"));
                assert!(!line.starts_with("authorization:"));
                assert!(!line.starts_with("referer:"));
            }
            // Large enough to trigger parallel admission with a normal strong
            // validator and 32 lanes.
            let block = [7u8; 32 * 1024];
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"one\"\r\nConnection: close\r\n\r\n", block.len() * 256).unwrap();
            for _ in 0..256 {
                stream.write_all(&block).unwrap();
            }
        }
    });

    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    app.preferences.proxy = crate::profile::proxy::ProxySettings::Direct;
    app.preferences.max_connections = radiance_desktop::ConnectionLimit::new(32).unwrap();
    let prepare = |app: &mut App| {
        let _ = app.update(Message::ShowAdd);
        let _ = app.update(Message::ToggleSingleAttempt);
        let _ = app.update(Message::UrlChanged(url.clone()));
        let _ = app.update(Message::DestinationChanged(
            root.join("file.bin").to_string_lossy().into_owned(),
        ));
        assert!(app.draft.as_ref().unwrap().single_attempt);
    };
    prepare(&mut app);
    let _ = app.update(Message::CloseAdd);
    assert_eq!(hits.load(Ordering::Relaxed), 0);
    prepare(&mut app);
    assert_eq!(hits.load(Ordering::Relaxed), 0);

    let task = app.update(Message::Start);
    let id = app.entries[0].transfer.id();
    assert!(!app.retry_request.contains_key(&id));
    assert!(!app.sources.contains_key(&id));
    assert!(!app.original_sources.contains_key(&id));
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    crate::host::block_on(async {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                let _ = app.update(message);
            }
        }
    });
    assert_eq!(app.entries[0].transfer.state(), State::Completed);
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    assert_eq!(
        fs::read(root.join("file.bin")).unwrap(),
        vec![7u8; 8 * 1024 * 1024]
    );
    assert!(!profile.journal(id.0).exists());
    assert!(
        crate::profile::sources::load_original(&profile, id)
            .unwrap()
            .is_none()
    );
    assert!(crate::profile::sources::claim_single_attempt(&profile, id, "invalid").is_err());
    drop(app);
    let mut restored = App::with_profile(Engine::Real, Some(profile));
    restored.selected = Some(id);
    assert!(restored.entries[0].single_attempt);
    assert!(!restored.can_resume());
    assert!(restored.source_for(id).is_none());
    assert_eq!(restored.resume(id).units(), 0);
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    done.store(true, Ordering::Relaxed);
    server.join().unwrap();
}

#[test]
fn single_attempt_admission_failure_does_not_overwrite_existing_history() {
    use std::fs;
    let root =
        std::env::temp_dir().join(format!("radiance-direct-collision-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let id = DownloadId(9);
    let mut winner = Download::new(id);
    winner
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    let winner_attempt = winner.active_attempt().unwrap();
    winner
        .event(
            Event::Progress {
                attempt: winner_attempt,
                received: 2,
                total: Some(2),
            },
            SystemTime::UNIX_EPOCH,
        )
        .unwrap();
    winner
        .event(Event::Published(winner_attempt), SystemTime::UNIX_EPOCH)
        .unwrap();
    let existing = test_entry(winner, Some(root.join("winner.bin")));
    persist_entry(Some(&profile), &existing);
    let history = root.join("9.history");
    let before = fs::read(&history).unwrap();

    let mut app = App::with_profile(Engine::Real, None);
    app.profile = Some(profile);
    let mut loser = Download::new(id);
    loser
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    let attempt = loser.active_attempt().unwrap();
    let mut row = test_entry(loser, Some(root.join("other.bin")));
    row.single_attempt = true;
    app.entries.push(row);
    app.worker.insert(id, Arc::new(AtomicBool::new(false)));
    let _ = app.on_transfer(id, attempt, Notice::SingleAttemptAdmissionFailed);
    assert!(app.entries.is_empty());
    assert!(app.worker.is_empty());
    assert_eq!(fs::read(history).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn single_attempt_interrupted_publication_is_uncertain_not_resumable() {
    use std::fs;
    let root = std::env::temp_dir().join(format!(
        "radiance-direct-interrupted-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let id = DownloadId(10);
    let path = root.join("published.bin");
    fs::write(&path, b"published but no final history event").unwrap();
    let mut transfer = Download::new(id);
    transfer
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    let mut row = test_entry(transfer, Some(path.clone()));
    row.single_attempt = true;
    persist_entry(Some(&profile), &row);
    let mut restored = App::with_profile(Engine::Real, Some(profile));
    restored.selected = Some(id);
    assert_eq!(
        restored.entries[0].transfer.state(),
        State::Failed(Failure::Storage)
    );
    assert!(restored.entries[0].single_attempt);
    assert!(restored.entries[0].path.is_none());
    assert!(!restored.can_resume());
    assert_eq!(restored.resume(id).units(), 0);
    assert_eq!(
        fs::read(path).unwrap(),
        b"published but no final history event"
    );
    drop(restored);
    fs::remove_dir_all(root).unwrap();
}
