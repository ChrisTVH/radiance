use super::*;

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
