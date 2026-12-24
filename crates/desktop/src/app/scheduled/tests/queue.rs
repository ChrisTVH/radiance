use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self(std::env::temp_dir().join(format!(
            "radiance-scheduled-{name}-{}-{nanos}",
            std::process::id()
        )))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn batch_is_explicit_and_pending_members_survive_reopening() {
    let root = Scratch::new("batch");
    let profile = Profile::open(&root.0).unwrap();
    let output = root.0.join("output");
    fs::create_dir(&output).unwrap();
    {
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        let _ = app.update(Message::ShowAdd);
        let _ = app.update(Message::DestinationChanged(
            output.to_string_lossy().into_owned(),
        ));
        let _ = app.update(Message::ToggleBatch);
        let _ = app.update(Message::BatchChanged("http://127.0.0.1:9/a.zip".into()));
        let _ = app.update(Message::BatchAddLink);
        let remove = app.draft.as_ref().unwrap().batch_links().next().unwrap().0;
        let _ = app.update(Message::RemoveBatchLink(remove));
        let _ = app.update(Message::BatchChanged("http://127.0.0.1:9/a.zip".into()));
        let _ = app.update(Message::BatchAddLink);
        let _ = app.update(Message::BatchChanged("http://127.0.0.1:9/b.zip".into()));
        let _ = app.update(Message::BatchAddLink);
        assert!(app.schedule_queue.is_empty() && !app.active());
        assert_eq!(app.draft.as_ref().unwrap().batch_summary().valid, 2);
        let _ = app.update(Message::RememberDraftCategoryFolder);
        let _ = app.update(Message::Start);
        assert!(app.draft.is_none());
        assert_eq!(app.schedule_queue.len(), 2);
        assert_eq!(app.schedule_name_in_flight, Some(app.schedule_queue[0].id));
        let _ = app.run_scheduled_due_at(now_seconds());
        assert!(!app.active(), "the first GET must wait for its HEAD result");
        assert!(
            app.schedule_queue
                .iter()
                .all(|job| job.when == 0 && !job.launched)
        );
    }
    let app = App::with_profile(Engine::Real, Some(profile));
    assert_eq!(app.scheduled_rows().len(), 2);
    assert_eq!(
        Path::new(&app.preferences.rule(Category::Archive).folder),
        output
    );
    assert_eq!(app.schedule_queue[0].url, "http://127.0.0.1:9/a.zip");
    assert_eq!(app.schedule_queue[1].url, "http://127.0.0.1:9/b.zip");
}

#[test]
fn queue_skips_a_saturated_host_without_exceeding_the_global_limit() {
    let root = Scratch::new("slots");
    let profile = Profile::open(&root.0).unwrap();
    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let same = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = TcpListener::bind("127.0.0.2:0").unwrap();
    let last = TcpListener::bind("127.0.0.3:0").unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile));
    app.preferences.max_active_downloads = 2;
    app.preferences.max_active_per_host = 1;
    let jobs: Vec<_> = [&first, &same, &other, &last]
        .into_iter()
        .enumerate()
        .map(|(offset, origin)| Scheduled {
            id: (offset + 1) as u64,
            when: 0,
            recurrence: Recurrence::Once,
            url: format!("http://{}/file-{offset}", origin.local_addr().unwrap()),
            destination: root
                .0
                .join(format!("file-{offset}"))
                .to_string_lossy()
                .into_owned(),
            description: String::new(),
            category: None,
            configured_destination: false,
            launched: false,
            name_probe: None,
            browser: None,
        })
        .collect();
    assert!(app.write_schedule(jobs));
    app.next_id = 5;
    let _ = app.run_scheduled_due_at(now_seconds());
    let _ = app.run_scheduled_due_at(now_seconds());
    assert_eq!(app.schedule_running, HashSet::from([DownloadId(1)]));
    assert!(app.schedule_queue.iter().skip(1).all(|job| !job.launched));
    app.preferences.max_active_queued = 2;
    let _ = app.run_scheduled_due_at(now_seconds());
    assert_eq!(
        app.schedule_running,
        HashSet::from([DownloadId(1), DownloadId(3)])
    );
    assert!(!app.schedule_queue[1].launched);
    assert!(!app.schedule_queue[3].launched);
    drop(first);
    drop(other);
}

#[test]
fn a_recurring_occurrence_keeps_the_rule_but_reserves_a_fresh_id() {
    let root = Scratch::new("recur");
    let profile = Profile::open(&root.0).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let due = now_seconds().saturating_sub(120);
    let id = DownloadId(41);
    app.next_id = 42;
    assert!(app.write_schedule(vec![Scheduled {
        id: id.0,
        when: due,
        recurrence: Recurrence::Daily,
        url: "http://127.0.0.1:9/a.zip".to_owned(),
        destination: root.0.to_string_lossy().into_owned(),
        description: String::new(),
        category: None,
        configured_destination: true,
        launched: true,
        name_probe: Some(Some("a.zip".to_owned())),
        browser: None,
    }]));
    app.schedule_running.insert(id);
    app.finish_scheduled(id, true);
    assert!(app.schedule_running.is_empty());
    assert_eq!(app.schedule_queue.len(), 1);
    let next = &app.schedule_queue[0];
    assert_eq!(next.id, 42);
    assert_eq!(next.recurrence, Recurrence::Daily);
    assert!(next.when > now_seconds() && !next.launched);
    assert!(next.name_probe.is_none());
    assert!(scheduled::load(&profile).unwrap() == app.schedule_queue);
}

#[test]
fn scheduled_download_waits_until_due_and_survives_a_restart() {
    let root = Scratch::new("restart");
    let profile = Profile::open(&root.0).unwrap();
    let output = root.0.join("document.bin");
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}/document.bin", server.local_addr().unwrap());
    let when;
    let id;
    {
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        let _ = app.update(Message::ShowAdd);
        let _ = app.update(Message::UrlChanged(url));
        let _ = app.update(Message::DestinationChanged(output.to_str().unwrap().into()));
        let _ = app.update(Message::ToggleSchedule);
        assert!(app.draft.as_ref().unwrap().schedule.is_none());
        assert!(app.schedule_editor.is_some());
        let _ = app.update(Message::Start);
        assert!(app.schedule_queue.is_empty());
        let _ = app.update(Message::ApplyScheduleTime);
        assert!(app.schedule_editor.is_none());
        assert!(app.draft.as_ref().unwrap().schedule.is_some());
        let _ = app.update(Message::Start);
        assert!(!app.active());
        assert!(app.draft.is_none());
        assert_eq!(app.schedule_queue.len(), 1);
        when = app.schedule_queue[0].when;
        id = DownloadId(app.schedule_queue[0].id);
        assert!(!app.schedule_queue[0].launched);
        assert!(app.history_order().is_empty());
    }
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    assert_eq!(app.schedule_queue[0].id, id.0);
    let _ = app.run_scheduled_due_at(when - 1);
    assert!(!app.active());
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    let worker = std::thread::spawn(move || {
        let limit = Instant::now() + Duration::from_secs(3);
        let stream = loop {
            match server.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < limit =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("scheduled fixture: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        assert!(line.starts_with("GET /document.bin HTTP/"));
        while !line.is_empty() && line != "\r\n" {
            line.clear();
            stream.read_line(&mut line).unwrap();
        }
        stream
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
            .unwrap();
    });
    app.selected = Some(DownloadId(900));
    let _task = app.run_scheduled_due_at(when);
    assert_eq!(app.selected, Some(DownloadId(900)));
    assert!(app.schedule_running.contains(&id));
    assert!(app.schedule_queue[0].launched);
    assert!(app.showing_progress.is_none());
    worker.join().unwrap();
    let limit = Instant::now() + Duration::from_secs(3);
    while !output.exists() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fs::read(&output).unwrap(), b"hello");
    // Simulate a close before the UI drains the worker's completion notice.
    // The launch marker must not let a reopening send the same URL again.
    drop(app);
    let mut reopened = App::with_profile(Engine::Real, Some(profile));
    let _ = reopened.run_scheduled_due_at(when + 1);
    assert!(!reopened.active());
    assert!(reopened.schedule_queue.iter().all(|job| job.launched));
}

#[test]
fn scheduled_download_does_not_reinterpret_a_destination_that_changed_type() {
    for was_folder in [false, true] {
        let root = Scratch::new("type");
        let profile = Profile::open(&root.0).unwrap();
        let path = root.0.join("target");
        if was_folder {
            fs::create_dir(&path).unwrap();
        }
        let mut app = App::with_profile(Engine::Real, Some(profile));
        app.draft = Some(Draft {
            url: "http://127.0.0.1:9/file".into(),
            destination: path.to_str().unwrap().into(),
            ..Draft::default()
        });
        let _ = app.queue_draft_at(51, 50);
        assert_eq!(app.schedule_queue[0].configured_destination, was_folder);
        if was_folder {
            fs::remove_dir(&path).unwrap();
        } else {
            fs::create_dir(&path).unwrap();
        }
        let _ = app.run_scheduled_due_at(51);
        assert!(!app.active());
        assert!(app.schedule_queue[0].launched);
        let id = app.schedule_queue[0].id;
        let generation = app.schedule_label_generation;
        app.schedule_labels.insert(id, "local".into());
        let _ = app.update(Message::RetryScheduled(id));
        let retry_id = app.schedule_queue[0].id;
        assert_ne!(retry_id, id);
        assert_eq!(
            app.schedule_labels.get(&retry_id).map(String::as_str),
            Some("local")
        );
        let _ = app.update(Message::ScheduleLabels(
            generation,
            vec![(id, "stale".into())],
        ));
        assert!(!app.schedule_labels.contains_key(&id));
        assert_eq!(app.schedule_labels[&retry_id], "local");
        let _ = app.change_scheduled(retry_id, false);
        assert!(app.schedule_queue.is_empty());
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn scheduled_browser_offer_keeps_its_origin_but_not_its_cookie_across_restart() {
    use radiance_desktop::browser_bridge::{BrowserOrigin, DownloadOffer};
    crate::test_keyring::assert_isolated();
    let scratch = Scratch::new("browser-restart");
    let profile = Profile::open(&scratch.0).unwrap();
    let url = "https://example.test/get?signature=synthetic-schedule-token";
    let cookie = "secret=synthetic-session-only";
    let origin = BrowserOrigin {
        page: "https://example.test/share".into(),
        suggested: "synthetic.zip".into(),
        profile_id: None,
        profile_mode: radiance_browser::ProfileMode::Ephemeral,
    };
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let _ = app.open_browser_download(DownloadOffer {
        url: url.into(),
        suggested: origin.suggested.clone(),
        origin: Some(origin.clone()),
        user_agent: None,
        referer: None,
        cookie: Some(cookie.into()),
    });
    let _ = app.update(Message::DestinationChanged(
        scratch.0.join("target.zip").to_string_lossy().into_owned(),
    ));
    let _ = app.queue_draft_at(now_seconds() + 3600, now_seconds());
    assert!(app.draft.is_none());
    let id = DownloadId(app.schedule_queue[0].id);
    assert!(app.browser_contexts.contains_key(&id));
    let sealed = fs::read(scratch.0.join("scheduled-downloads")).unwrap();
    let payload = radiance_platform::browser_storage::open_record(
        "radiance.browser-download-queue.v1",
        &sealed[2..],
    )
    .unwrap();
    assert!(
        !payload
            .windows(cookie.len())
            .any(|part| part == cookie.as_bytes())
    );
    drop(app);
    let mut app = App::with_profile(Engine::Real, Some(profile));
    let queued = &app.schedule_queue[0];
    let metadata = queued.browser.as_ref().unwrap();
    assert_eq!(queued.url, url);
    assert_eq!(metadata.filename, origin.suggested);
    assert_eq!(
        serde_json::from_str::<BrowserOrigin>(metadata.origin.as_ref().unwrap()).unwrap(),
        origin
    );
    assert!(!app.browser_contexts.contains_key(&id));
    // Retrying and recurring events allocate new IDs without losing provenance.
    let mut changed = app.schedule_queue.clone();
    changed[0].launched = true;
    changed[0].recurrence = Recurrence::Daily;
    changed[0].configured_destination = true;
    assert!(app.write_schedule(changed));
    app.showing_scheduled = true;
    let _ = app.change_scheduled(id.0, true);
    let retry = app.schedule_queue[0].clone();
    assert_ne!(retry.id, id.0);
    assert!(retry.browser.is_some());
    app.schedule_running.insert(DownloadId(retry.id));
    app.finish_scheduled(DownloadId(retry.id), true);
    let occurrence = &app.schedule_queue[0];
    assert_ne!(occurrence.id, retry.id);
    assert!(occurrence.browser == retry.browser);
}
