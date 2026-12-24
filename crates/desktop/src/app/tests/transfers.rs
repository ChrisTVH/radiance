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
