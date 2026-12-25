use super::*;

#[test]
fn scheduled_row_stays_visible_until_the_normal_history_row_is_admitted() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = DownloadId(41);
    app.schedule_queue.push(Scheduled {
        recurrence: Recurrence::Once,
        id: id.0,
        when: 123,
        url: "https://example.test/manual.pdf".into(),
        destination: "/downloads".into(),
        description: "Reference".into(),
        category: Some(Category::Document),
        configured_destination: true,
        launched: false,
        name_probe: Some(Some("manual.pdf".into())),
        browser: None,
    });
    assert_eq!(app.scheduled_rows().len(), 1);
    assert!(app.history_order().is_empty());
    app.category = Some(Category::Music);
    assert!(app.scheduled_rows().is_empty());
    app.category = Some(Category::Document);
    app.query = "MANUAL".into();
    assert_eq!(app.scheduled_rows().len(), 1);
    app.query = "reference".into();
    assert_eq!(app.scheduled_rows().len(), 1);
    app.filter = StatusFilter::Finished;
    assert!(app.scheduled_rows().is_empty());
    app.filter = StatusFilter::Unfinished;

    app.schedule_queue[0].launched = true;
    app.schedule_running.insert(id);
    app.pending_source.insert(
        id,
        PendingSource {
            id,
            draft: Draft::default(),
            remember_folder: false,
        },
    );
    let mut transfer = Download::new(id);
    transfer.command(Command::Start, SystemTime::now()).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    app.entries.push(Entry {
        transfer,
        name: "manual.pdf".into(),
        category: Category::Document,
        description: "Reference".into(),
        path: None,
        retained: None,
        telemetry: Telemetry::default(),
        single_attempt: false,
        category_override: Some(Category::Document),
    });
    assert_eq!(app.scheduled_rows().len(), 1);
    assert!(app.history_order().is_empty());
    assert_eq!(app.scheduled_name(app.scheduled_rows()[0]), "manual.pdf");
    let _ = app.on_transfer(
        id,
        attempt,
        Notice::Destination(PathBuf::from("/downloads/chosen (2).pdf")),
    );
    app.query = "chosen".into();
    assert_eq!(app.scheduled_rows().len(), 1);
    assert_eq!(
        app.scheduled_name(app.scheduled_rows()[0]),
        "chosen (2).pdf"
    );
    assert!(app.history_order().is_empty());
    app.query = "reference".into();
    let _ = app.on_transfer(
        id,
        attempt,
        Notice::Event(Event::Progress {
            attempt,
            received: 1,
            total: Some(2),
        }),
    );
    assert!(app.scheduled_rows().is_empty());
    assert_eq!(app.history_order().len(), 1);
    assert_eq!(app.filter, StatusFilter::Unfinished);
    assert_eq!(app.category, Some(Category::Document));
}
