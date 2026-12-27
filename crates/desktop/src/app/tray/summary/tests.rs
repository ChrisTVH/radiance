use super::*;
use crate::app::{Category, Download, DownloadId, Engine, Message, Telemetry};
use crate::profile::scheduled::Scheduled;
use radiance_core::download::{Command, Event};
use radiance_desktop::i18n::ByteUnits;
use std::time::SystemTime;

fn app() -> App {
    let mut app = App::with_profile(Engine::Real, None);
    app.language = Language::Spanish;
    app.preferences.units = ByteUnits::Si;
    app.preferences.notifications = [false; 4];
    app.preferences.notification_started = false;
    app
}

fn row(transfer: Download) -> Entry {
    Entry {
        transfer,
        name: "private-file.zip".into(),
        category: Category::Archive,
        description: "secret-description".into(),
        path: Some("/private/secret-file".into()),
        retained: None,
        telemetry: Telemetry::default(),
        category_override: None,
        single_attempt: false,
    }
}

fn live(id: u64, received: u64, total: Option<u64>, now: Instant) -> Entry {
    let mut transfer = Download::new(DownloadId(id));
    transfer
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received,
                total,
            },
            SystemTime::UNIX_EPOCH,
        )
        .unwrap();
    let mut entry = row(transfer);
    entry.telemetry.connections = 1;
    entry
        .telemetry
        .sample(now - Duration::from_secs(1), received.saturating_sub(1000));
    entry.telemetry.sample(now, received);
    entry
}

fn restored(id: u64, state: State, diagnostic: Option<Diagnostic>) -> Entry {
    let mut entry =
        row(Download::restore_history(DownloadId(id), 10, Some(10), None, state).unwrap());
    entry.telemetry.diagnostic = diagnostic;
    entry
}

fn describe_now(app: &App, now: Instant) -> (String, bool) {
    describe(app, &app.tray.summary, now, 100)
}

fn scheduled(id: u64, when: u64, launched: bool) -> Scheduled {
    Scheduled {
        id,
        when,
        recurrence: crate::app::schedule_time::Recurrence::Once,
        url: "https://private.example/signed?token=secret".into(),
        destination: "/private/path".into(),
        description: "secret-description".into(),
        category: None,
        configured_destination: false,
        launched,
        name_probe: None,
        browser: None,
    }
}

#[test]
fn idle_and_completed_session_are_independent_of_notifications_and_old_history() {
    let mut app = app();
    let now = Instant::now();
    app.entries.push(restored(1, State::Completed, None));
    assert_eq!(
        describe_now(&app, now),
        ("Sin descargas en curso".into(), false)
    );
    let _ = app.update(Message::NotificationFocus(false));
    app.notify_background(crate::runtime::notifications::NotificationKind::Completed);
    assert_eq!(app.tray.pending.count([true; 5]), 0);
    assert_eq!(
        describe_now(&app, now),
        ("Completadas en esta sesión: 1".into(), false)
    );
    let _ = app.update(Message::NotificationFocus(true));
    assert!(
        describe_now(&app, now)
            .0
            .contains("Completadas en esta sesión: 1")
    );
}

#[test]
fn aggregate_progress_is_weighted_and_speed_expires_without_network_messages() {
    let mut app = app();
    let now = Instant::now();
    app.entries.push(live(1, 1000, Some(2000), now));
    app.entries.push(live(2, 3000, Some(8000), now));
    app.schedule_queue.push(scheduled(1, 0, true)); // same active download
    let (text, timed) = describe_now(&app, now);
    assert!(text.contains("En curso: 2 · 40 %"), "{text}");
    assert!(text.contains("Velocidad: 2,0 kB/s"), "{text}");
    assert!(text.contains("Restante: 5 s"), "{text}");
    assert!(!text.contains("En cola"));
    assert!(timed);
    let (text, timed) = describe_now(&app, now + Duration::from_secs(2));
    assert!(text.contains("En curso: 2 · 40 %"));
    assert!(!text.contains("Velocidad"));
    assert!(!text.contains("Restante"));
    assert!(!timed);

    app.entries.push(live(3, 1000, None, now));
    let (text, _) = describe_now(&app, now);
    assert!(text.contains("En curso: 3 · 5,0 kB recibidos"), "{text}");
    assert!(!text.contains('%'));
    assert!(!text.contains("Restante"));
    app.preferences.units = ByteUnits::Iec;
    assert!(describe_now(&app, now).0.contains("4,9 KiB recibidos"));
    for secret in ["private", "secret", "https://"] {
        assert!(!text.contains(secret));
    }
}

#[test]
fn distinguishes_verification_native_receiving_publication_and_retry() {
    let mut app = app();
    let now = Instant::now();
    let mut checking = live(1, 1000, Some(2000), now);
    checking.telemetry.verification = Some((21, 50));
    let mut assembling = live(2, 2000, Some(2000), now);
    assembling.telemetry.assembling = true;
    let mut publishing = live(3, 2000, Some(2000), now);
    publishing.single_attempt = true;
    publishing.telemetry.assembling = true;
    let mut native = live(4, 1000, Some(4000), now);
    native.single_attempt = true;
    native.telemetry.connections = 0;
    let mut connecting = live(5, 0, None, now);
    connecting.telemetry.connections = 0;
    let mut retry = live(6, 1000, Some(4000), now);
    let attempt = retry.transfer.active_attempt().unwrap();
    retry
        .transfer
        .event(Event::Interrupted(attempt), SystemTime::UNIX_EPOCH)
        .unwrap();
    app.retry_at
        .insert(DownloadId(6), now + Duration::from_secs(5));
    app.entries
        .extend([checking, assembling, publishing, native, connecting, retry]);
    let (text, timed) = describe_now(&app, now);
    for expected in [
        "En curso: 1 · 25 %",
        "Comprobando fuente: 1 · 42 %",
        "Ensamblando archivo: 1",
        "Guardando archivo final: 1",
        "Conectando: 1",
        "En espera de reintento: 1 · Próximo reintento en 5 s",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(timed);
}

#[test]
fn maps_unresolved_errors_pauses_quota_and_scheduling_without_leaking_sources() {
    let mut app = app();
    let now = Instant::now();
    let failures = [
        Failure::TransientNetwork,
        Failure::SourceUnavailable,
        Failure::SourceChanged,
        Failure::InvalidResponse,
        Failure::DestinationExists,
        Failure::Storage,
    ];
    for (i, failure) in failures.into_iter().enumerate() {
        app.entries
            .push(restored(i as u64 + 1, State::Failed(failure), None));
    }
    app.entries.push(restored(
        7,
        State::Failed(Failure::SourceUnavailable),
        Some(Diagnostic::HttpStatus(407)),
    ));
    app.entries.push(restored(
        8,
        State::Paused(PauseReason::User),
        Some(Diagnostic::QuotaReached),
    ));
    app.entries
        .push(restored(9, State::Paused(PauseReason::User), None));
    app.entries
        .push(restored(10, State::Paused(PauseReason::Cancelled), None));
    app.entries.push(row(Download::new(DownloadId(11))));
    app.schedule_queue.extend([
        scheduled(12, 0, false),
        scheduled(13, 160, false),
        scheduled(14, 0, true),
    ]);
    let (text, timed) = describe_now(&app, now);
    for expected in [
        "Errores de red: 1",
        "Fuente no disponible: 1",
        "Fuente modificada: 1",
        "Respuesta inválida: 1",
        "Destino existente: 1",
        "Errores de almacenamiento: 1",
        "Proxy requiere intervención: 1",
        "Pausadas o bloqueadas por cuota: 1",
        "Pausadas: 1",
        "Canceladas: 1",
        "En cola: 2",
        "Programadas: 1 · Próxima en 1 min",
        "Programación requiere intervención: 1",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(!timed);
    assert!(!text.contains("secret"));
    assert!(!text.contains("private"));
}

#[test]
fn only_live_or_dirty_summaries_have_a_timer() {
    let now = Instant::now();
    let mut summary = Summary::default();
    assert_eq!(summary.deadline(now), None);
    assert!(summary.refresh("idle".into(), false, now));
    assert_eq!(summary.deadline(now), None);
    summary.invalidate();
    assert_eq!(summary.deadline(now), Some(now + UPDATE_INTERVAL));
    assert!(!summary.due(now));
    assert!(summary.due(now + UPDATE_INTERVAL));
    assert!(!summary.refresh("idle".into(), false, now + UPDATE_INTERVAL));
    assert_eq!(summary.deadline(now), None);
    assert!(summary.refresh("receiving".into(), true, now + UPDATE_INTERVAL));
    assert_eq!(summary.deadline(now), Some(now + UPDATE_INTERVAL * 2));
    assert!(summary.refresh("idle".into(), false, now + UPDATE_INTERVAL * 2));
    assert_eq!(summary.deadline(now), None);
}
