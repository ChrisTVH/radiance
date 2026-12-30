use super::*;
use crate::runtime::worker::Demo;

use crate::test_keyring as keyring;

fn open_demo() -> Desktop {
    let app = App::with_profile(Engine::Demo(Demo::Complete), None);
    let (app, _) = app.start_session(false);
    Desktop::new(app)
}

fn mark_native(state: &mut Desktop) {
    use radiance_desktop::browser_bridge::{ChromeSnapshot, ChromeTab};
    state.phase = Phase::Native;
    state.chrome.acknowledged = true;
    state.chrome.measured_page = true;
    state.chrome.snapshot = ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        active: Some(1),
        tabs: vec![ChromeTab {
            id: 1,
            profile_id: None,
            mode: radiance_browser::ProfileMode::Ephemeral,
            pin_id: None,
            dormant: false,
            restorable: false,
            title: "Local fixture".into(),
            uri: "https://fixture.test/page".into(),
            icon: None,
            loading: false,
            has_page: true,
            can_back: false,
            can_forward: false,
            can_pin: false,
            can_hibernate: false,
        }],
    };
    state.chrome.state.sync(&state.chrome.snapshot);
}

fn demand_page(state: &mut Desktop) -> Task<Msg> {
    use radiance_desktop::browser_bridge::ChromeAction;
    let id = state.chrome.snapshot.active.expect("cold tab");
    state.chrome_event(ui_chrome::Event::Action(ChromeAction::Navigate {
        id,
        text: "https://fixture.test/page".into(),
    }))
}

// Real browser handoffs now require authenticated source persistence, even
// without a landing-page origin. Keep the fixture's key and state isolated.
fn open_handoff_fixture(folder: &std::path::Path) -> Desktop {
    keyring::assert_isolated();
    let profile = radiance_desktop::resume::Profile::open(&folder.join("state")).unwrap();
    let app = App::with_profile(Engine::Demo(Demo::Complete), Some(profile));
    let (app, _) = app.start_session(false);
    let mut state = Desktop::new(app);
    state.app.engine = Engine::Real;
    state
}

// A warm Home has no page surface. Demand must wait for its freshly
// measured page slot, and a newer gesture or modal cancels that demand.
fn warm_blank_fixture(state: &mut Desktop) {
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    state.app.browser_temporary_session = true;
    state.temporary_host = true;
    mark_native(state);
    state.chrome.snapshot.tabs[0].has_page = false;
    state.chrome.snapshot.tabs[0].uri.clear();
    state.chrome.snapshot.tabs[0].title.clear();
    state.chrome.measured_page = false;
    state.chrome.state.sync(&state.chrome.snapshot);
    state.last_config = Some(state.config());
}

#[test]
fn host_notice_does_not_convert_home_to_a_native_page() {
    let mut state = open_demo();
    warm_blank_fixture(&mut state);
    assert!(!state.chrome_needs_page());
    let _ = state.native(HostEvent::ChromeNotice(Some("Tab hibernated".into())));
    assert_eq!(state.chrome_notice(), Some("Tab hibernated"));
    assert!(!state.chrome_needs_page());
    let _ = state.native(HostEvent::ChromeNotice(None));
    assert_eq!(state.chrome_notice(), None);
    let _ = state.native(HostEvent::ChromeNotice(Some("Older notice".into())));
    state.reset_chrome_host(false);
    assert_eq!(state.chrome_notice(), None);
}

#[test]
fn a_cold_blank_bootstraps_only_for_a_page_and_sends_the_gesture_once() {
    use radiance_desktop::browser_bridge::ChromeAction;
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    state.app.browser_temporary_session = true;
    let _ = state.reconcile();
    assert!(state.connection.is_none() && !state.can_open());
    let _ = demand_page(&mut state);
    assert!(state.can_open());
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.phase = Phase::Booting;
    state.temporary_host = true;
    let _ = state.reconcile();
    let _ = state.native(HostEvent::Ready);
    let snapshot = state.chrome.snapshot.clone();
    let commands = state.connection.as_ref().unwrap().take_test_commands();
    assert_eq!(
        commands
            .iter()
            .filter(|c| matches!(c, HostCommand::ChromeBootstrap(_)))
            .count(),
        1
    );
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, HostCommand::ChromeAction(_)))
    );
    let _ = state.native(HostEvent::ChromeState(snapshot.clone()));
    assert!(state.chrome.acknowledged);
    assert!(
        !state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::ChromeAction(_)))
    );
    let _ = state.surface(SurfaceEvent::Viewport {
        size: [640, 480],
        history_search: None,
    });
    let _ = state.flush_chrome_demand();
    let _ = state.native(HostEvent::ChromeState(snapshot));
    assert_eq!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .iter()
            .filter(|c| matches!(
                c,
                HostCommand::ChromeAction(radiance_desktop::browser_bridge::ChromeActionRequest {
                    action: ChromeAction::Navigate { .. },
                    ..
                })
            ))
            .count(),
        1
    );
    assert!(state.chrome.pending.is_none());
    // A rejected or revoked command may leave the native inventory exactly
    // unchanged; the cumulative acknowledgement still releases the loading slot.
    let mut rejected = state.chrome.snapshot.clone();
    rejected.revision += 1;
    rejected.last_action_serial = 1;
    let _ = state.native(HostEvent::ChromeState(rejected));
    assert!(state.chrome.page_pending.is_none());
    assert!(!state.chrome_needs_page());
}

#[test]
fn deferred_warm_home_navigation_loses_authority_on_modal_or_newer_gesture() {
    use radiance_desktop::browser_bridge::ChromeAction;
    for modal in [true, false] {
        let mut state = open_demo();
        warm_blank_fixture(&mut state);
        let _ = demand_page(&mut state);
        assert!(state.chrome.pending.is_some());
        assert!(state.chrome.page_pending.is_none());
        assert!(
            !state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .iter()
                .any(|c| matches!(c, HostCommand::ChromeAction(_)))
        );
        if modal {
            let _ = state.message(Message::Preferences);
            let _ = state.message(Message::CloseAdd);
        } else {
            let _ = state.chrome_event(ui_chrome::Event::Action(ChromeAction::Add(None)));
        }
        let _ = state.surface(SurfaceEvent::Viewport {
            size: [640, 480],
            history_search: None,
        });
        let _ = state.flush_chrome_demand();
        assert!(state.chrome.pending.is_none() && state.chrome.page_pending.is_none());
        assert!(!state.chrome_needs_page());
        assert!(
            !state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .iter()
                .any(|c| matches!(
                    c,
                    HostCommand::ChromeAction(
                        radiance_desktop::browser_bridge::ChromeActionRequest {
                            action: ChromeAction::Navigate { .. },
                            ..
                        }
                    )
                ))
        );
    }
}

#[test]
fn transient_catalog_revocation_cannot_revive_an_undispatched_address() {
    use radiance_desktop::browser_bridge::ChromeAction;
    let mut state = open_demo();
    warm_blank_fixture(&mut state);
    state.app.browser_temporary_session = false;
    state.temporary_host = false;
    state.app.install_test_browser_catalog(Default::default());
    state.last_config = Some(state.config());
    let _ = demand_page(&mut state);
    assert!(state.chrome.pending.is_some());
    state.app.browser_profiles = None;
    let _ = state.reconcile();
    assert!(state.chrome.pending.is_none());
    state.app.install_test_browser_catalog(Default::default());
    let _ = state.reconcile();
    let _ = state.surface(SurfaceEvent::Viewport {
        size: [640, 480],
        history_search: None,
    });
    let _ = state.flush_chrome_demand();
    assert!(
        !state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .iter()
            .any(|c| matches!(
                c,
                HostCommand::ChromeAction(radiance_desktop::browser_bridge::ChromeActionRequest {
                    action: ChromeAction::Navigate { .. },
                    ..
                })
            ))
    );
}

#[test]
fn browser_memory_units_follow_settings_and_roundtrip() {
    use radiance_desktop::i18n::ByteUnits;
    let mut state = open_demo();
    state.app.preferences.units = ByteUnits::Si;
    let config = state.config();
    assert_eq!(config.units, ByteUnits::Si);
    let mut wire = Vec::new();
    radiance_desktop::browser_bridge::write_command(
        &mut wire,
        &HostCommand::Configure(Box::new(config.clone())),
    )
    .unwrap();
    let HostCommand::Configure(decoded) =
        radiance_desktop::browser_bridge::read_command(&wire[..]).unwrap()
    else {
        panic!("expected browser configuration");
    };
    assert_eq!(decoded.units, ByteUnits::Si);
    let mut legacy = serde_json::to_value(config).unwrap();
    legacy.as_object_mut().unwrap().remove("units");
    let decoded: Config = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.units, ByteUnits::Iec);
    state.app.preferences.units = ByteUnits::Iec;
    assert_eq!(state.config().units, ByteUnits::Iec);
}

#[test]
fn manage_profiles_event_opens_browser_settings_without_discarding_the_pane() {
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    mark_native(&mut state);
    let _ = state.native(HostEvent::ManageProfiles);
    assert_eq!(
        state.app.settings.as_ref().unwrap().page,
        crate::ui::dialogs::settings::Page::BrowserProfiles
    );
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Split);
    // Repeated requests must not reset a modal already being edited.
    state.app.settings.as_mut().unwrap().page = crate::ui::dialogs::settings::Page::General;
    let _ = state.native(HostEvent::ManageProfiles);
    assert_eq!(
        state.app.settings.as_ref().unwrap().page,
        crate::ui::dialogs::settings::Page::General
    );
}

#[test]
fn enabling_browser_does_not_start_a_host() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    let _ = state.reconcile();
    assert_eq!(state.phase, Phase::Light);
    assert!(state.connection.is_none() && state.presentation.frame().is_none());
}

#[test]
fn stale_catalog_keeps_existing_helper_identity_but_cannot_start_a_new_one() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let mut accepted = state.config();
    accepted.profile_root = Some(b"/synthetic/profile".to_vec());
    let id = accepted
        .profiles
        .upsert(
            None,
            radiance_browser::ProfileDraft {
                name: "Retained".into(),
                mode: radiance_browser::ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(accepted.profiles.set_default(Some(id)));
    state.last_config = Some(accepted.clone());
    state.app.browser_profiles = None;
    mark_native(&mut state);
    let stale = state.config();
    assert!(!stale.catalog_available);
    assert_eq!(stale.profile_root, accepted.profile_root);
    assert_eq!(stale.profiles, accepted.profiles);
    state.phase = Phase::Light;
    state.last_config = None;
    assert!(!state.can_open());
    state.app.browser_temporary_session = true;
    let _ = state.reconcile();
    assert!(!state.can_open(), "temporary Home does not launch a helper");
    let _ = demand_page(&mut state);
    assert!(state.can_open());
    state.temporary_host = true;
    let temporary = state.config();
    assert!(temporary.catalog_available);
    assert!(temporary.profile_root.is_none());
    assert!(temporary.profiles.profiles().is_empty());
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn vault_recovery_is_scoped_to_the_retired_helpers_actual_storage() {
    let folder = std::env::temp_dir().join(format!(
        "radiance-vault-recovery-scope-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let mut state = open_handoff_fixture(&folder);
    let root = state
        .app
        .browser_profile_root()
        .expect("real fixture storage root");

    state.app.browser_has_protected_host = true;
    assert_eq!(state.vault_recovery_root(false).as_ref(), Some(&root));
    assert_eq!(state.vault_recovery_root(true), None);

    // No protected filesystem recovery after a temporary helper failure,
    // even if a protected catalog was loaded while it was alive.
    state.temporary_host = true;
    state.app.browser_has_temporary_host = true;
    state.app.browser_has_protected_host = false;
    assert_eq!(state.vault_recovery_root(false), None);

    // Defensive precedence if an inconsistent host flag were retained.
    state.app.browser_has_protected_host = true;
    assert_eq!(state.vault_recovery_root(false), None);

    state.temporary_host = false;
    state.app.browser_has_temporary_host = false;
    state.app.browser_has_protected_host = false;
    assert_eq!(state.vault_recovery_root(false), None);
    drop(state);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn stale_start_and_frame_do_not_reopen_a_cancelled_session() {
    let mut state = open_demo();
    state.phase = Phase::Booting;
    let old = state.gen_id;
    state.app.browser_panel = BrowserPanelMode::Hidden;
    let _ = state.reconcile();
    let _ = state.update(Msg::Deadline(old));
    let _ = state.update(Msg::Input(old, Incoming::FrameAvailable));
    assert_eq!(state.phase, Phase::Light);
    assert!(state.connection.is_none());
}

#[test]
fn failed_start_and_retirement_keep_window_id_and_model() {
    let mut state = open_demo();
    let original = state.app.presentation_window();
    state.app.query = "preserve my filter".into();
    state.phase = Phase::Booting;
    let _ = state.disconnected();
    assert!(state.app.browser_host_failed);
    assert_eq!(state.app.presentation_window(), original);
    state.phase = Phase::Retiring;
    let _ = state.restore(false, false);
    assert_eq!(state.app.presentation_window(), original);
    assert_eq!(state.app.query, "preserve my filter");
    assert!(!state.app.browser_host_failed);
}

#[test]
fn retired_browser_does_not_unhide_background_window() {
    let app = App::with_profile(Engine::Demo(Demo::Complete), None);
    let mut state = Desktop::new(app);
    state.phase = Phase::Retiring;
    let _ = state.restore(false, false);
    assert!(state.app.presentation_window().is_none());
}
#[test]
fn spontaneous_retirement_preserves_the_existing_window() {
    let mut state = open_demo();
    let before = state.app.presentation_window();
    mark_native(&mut state);
    state.app.browser_panel = BrowserPanelMode::Split;
    state.app.query = "ongoing transfer".to_owned();
    let _ = state.native(HostEvent::Retired);
    assert_eq!(state.phase, Phase::Light);
    assert_eq!(before, state.app.presentation_window());
    assert_eq!(state.app.query, "ongoing transfer");
    assert!(state.app.browser_host_failed);
}

#[test]
fn reopen_waits_for_drain_and_process_exit_then_requests_one_new_host() {
    use iced::futures::StreamExt;
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    mark_native(&mut state);
    let generation = state.gen_id;
    let _ = state.native(HostEvent::LastTabClosed);
    state.app.browser_panel = BrowserPanelMode::Split; // reopen before Retired
    let _ = state.native(HostEvent::Retired);
    assert_eq!(state.phase, Phase::Draining);
    assert!(state.visible() && !state.can_open());
    assert_eq!(
        state.browser_status(),
        state.app.language.catalog().browser_waiting_for_exit
    );
    let _ = state.update(Msg::OpenBrowser(generation));
    assert_eq!(state.gen_id, generation);
    let wait = state.update(Msg::Input(generation, Incoming::Event(HostEvent::Drained)));
    assert_eq!(state.phase, Phase::Reaping);
    let _ = state.update(Msg::Input(generation, Incoming::Disconnected));
    let _ = state.update(Msg::Reaped(generation.wrapping_sub(1), ReapOutcome::Exited));
    assert!(!state.can_open());
    let mut stream = iced_runtime::task::into_stream(wait).unwrap();
    let Some(iced_runtime::Action::Output(exited)) = crate::host::block_on(stream.next()) else {
        panic!("missing process exit");
    };
    let _resume = state.update(exited);
    assert!(!state.can_open(), "reopened Home stays cold after reaping");
    let demand = demand_page(&mut state);
    assert!(state.can_open());
    let mut stream = iced_runtime::task::into_stream(demand).unwrap();
    let mut opens = 0;
    while let Some(action) = crate::host::block_on(stream.next()) {
        if matches!(action, iced_runtime::Action::Output(Msg::OpenBrowser(g)) if g == generation) {
            opens += 1;
        }
    }
    assert_eq!(opens, 1);
    // A user cancellation before launch must win even over a queued open.
    let _ = state.message(Message::HideBrowser);
    let _ = state.update(Msg::OpenBrowser(generation));
    assert_eq!(state.phase, Phase::Light);
    assert_eq!(state.gen_id, generation);
}

#[test]
fn slow_retirement_preserves_pending_offer_and_cancellation_never_restarts() {
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    mark_native(&mut state);
    let generation = state.gen_id;
    let _ = state.native(HostEvent::LastTabClosed);
    state.app.browser_panel = BrowserPanelMode::Split;
    let _ = state.update(Msg::RetireTimeout(generation));
    let _ = state.update(Msg::RetireTimeout(generation));
    assert_eq!(state.phase, Phase::Draining);
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Split);
    let offer = DownloadOffer {
        url: "https://example.test/file.zip".into(),
        suggested: "file.zip".into(),
        origin: None,
        user_agent: None,
        referer: None,
        cookie: None,
    };
    let _ = state.update(Msg::Input(
        generation,
        Incoming::Event(HostEvent::DownloadOffer(offer)),
    ));
    assert!(
        state
            .app
            .draft
            .as_ref()
            .is_some_and(|draft| draft.is_browser_offer())
    );
    let _ = state.message(Message::CloseAdd);
    let _ = state.message(Message::HideBrowser);
    let _ = state.update(Msg::Input(generation, Incoming::Disconnected));
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert_eq!(state.phase, Phase::Light);
    assert!(!state.can_open());
    assert_eq!(state.gen_id, generation);
}

#[test]
fn ctrl_q_waits_for_confirmed_browser_exit_even_after_drained() {
    use iced::futures::StreamExt;
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    mark_native(&mut state);
    let generation = state.gen_id;
    let _ = state.update(Msg::App(Message::Quit));
    assert!(state.app.shutdown_ready());
    assert!(!state.shutdown_ready());
    assert_eq!(state.phase, Phase::Retiring);
    assert!(matches!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .as_slice(),
        [HostCommand::Retire]
    ));
    let _ = state.update(Msg::Input(generation, Incoming::Event(HostEvent::Retired)));
    assert_eq!(state.phase, Phase::Draining);
    assert!(!state.shutdown_ready());
    let pending_exit = state.update(Msg::Input(generation, Incoming::Event(HostEvent::Drained)));
    assert_eq!(state.phase, Phase::Reaping);
    assert!(!state.shutdown_ready());
    let mut stream = iced_runtime::task::into_stream(pending_exit).unwrap();
    let Some(iced_runtime::Action::Output(exited)) = crate::host::block_on(stream.next()) else {
        panic!("main attempted to exit before receiving helper process acknowledgement");
    };
    let task = state.update(exited);
    assert!(state.shutdown_ready());
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    assert!(matches!(
        crate::host::block_on(stream.next()),
        Some(iced_runtime::Action::Exit)
    ));
}

#[test]
fn cancelling_shutdown_preserves_offer_but_never_restarts_retiring_browser() {
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    mark_native(&mut state);
    let generation = state.gen_id;
    let _ = state.update(Msg::App(Message::Quit));
    let _ = state.update(Msg::Input(generation, Incoming::Event(HostEvent::Retired)));
    let _ = state.update(Msg::Input(
        generation,
        Incoming::Event(HostEvent::DownloadOffer(DownloadOffer {
            url: "https://example.test/file.zip".into(),
            suggested: "file.zip".into(),
            origin: None,
            user_agent: None,
            referer: None,
            cookie: None,
        })),
    ));
    assert_eq!(state.download_queue.len(), 1);
    assert!(state.app.draft.is_none());
    let _ = state.update(Msg::CancelShutdown);
    assert!(!state.app.shutdown_requested);
    assert_eq!(state.phase, Phase::Draining);
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Hidden);
    assert!(
        state
            .app
            .draft
            .as_ref()
            .is_some_and(|draft| draft.is_browser_offer())
    );
    let _ = state.update(Msg::Input(generation, Incoming::Disconnected));
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert_eq!(state.phase, Phase::Light);
    assert!(!state.shutdown_ready() && !state.can_open());
}

// Task::batch always constructs a stream, even when its branches produce no
// actions. Check the runtime action, not the stream's mere existence.
fn emits_exit(task: Task<Msg>) -> bool {
    use iced::futures::StreamExt;
    let Some(mut stream) = iced_runtime::task::into_stream(task) else {
        return false;
    };
    crate::host::block_on(async move {
        while let Some(action) = stream.next().await {
            if matches!(action, iced_runtime::Action::Exit) {
                return true;
            }
        }
        false
    })
}

#[test]
fn shutdown_without_browser_is_immediate_and_uncertain_exit_stays_guarded() {
    let mut state = open_demo();
    let task = state.update(Msg::App(Message::Quit));
    assert!(state.shutdown_ready());
    assert!(emits_exit(task));

    for outcome in [ReapOutcome::Unconfirmed, ReapOutcome::CleanupFailed] {
        let mut state = open_demo();
        let generation = state.gen_id;
        state.phase = Phase::Reaping;
        state.app.shutdown_requested = true;
        let task = state.update(Msg::Reaped(generation, outcome));
        assert!(!state.shutdown_ready());
        assert!(!emits_exit(task));
        let task = state.update(Msg::ExitAfterCleanupFailure);
        if outcome == ReapOutcome::CleanupFailed {
            assert!(emits_exit(task));
        } else {
            assert!(!emits_exit(task));
        }
    }
}

#[test]
fn shutdown_waits_for_transfer_when_browser_exits_first() {
    use crate::{app::Entry, profile::formats::Category, runtime::worker::Notice};
    use radiance_core::download::{Command, Download, DownloadId};
    let mut state = open_demo();
    let id = DownloadId(777);
    let mut transfer = Download::new(id);
    transfer
        .command(Command::Start, std::time::SystemTime::now())
        .unwrap();
    let attempt = transfer.active_attempt().unwrap();
    state.app.entries.push(Entry {
        transfer,
        name: "synthetic.zip".into(),
        category: Category::Archive,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: Default::default(),
        single_attempt: false,
        category_override: None,
    });
    // The app has requested that a worker stop but has not received its final notice.
    state.app.shutdown_requested = true;
    state.phase = Phase::Reaping;
    let generation = state.gen_id;
    let task = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert_eq!(state.phase, Phase::Light);
    assert!(!state.shutdown_ready());
    assert!(!emits_exit(task));
    let task = state.update(Msg::App(Message::Transfer(id, attempt, Notice::Paused)));
    assert!(state.shutdown_ready());
    assert!(emits_exit(task));
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn confirmed_browser_offer_runs_the_real_manager_after_browser_exit() {
    use iced::futures::StreamExt;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant, SystemTime},
    };
    let folder = std::env::temp_dir().join(format!(
        "radiance-handoff-parent-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://{}/file?token=fixture",
        listener.local_addr().unwrap()
    );
    // Create a window identity without starting the user's real tray service.
    let mut state = open_handoff_fixture(&folder);
    let category = state
        .app
        .preferences
        .classify(std::path::Path::new("fixture.bin"));
    state.app.preferences.rule_mut(category).folder = folder.to_str().unwrap().into();
    let _ = state.queue_download(DownloadOffer {
        url: url.clone(),
        suggested: "fixture.bin".into(),
        origin: None,
        user_agent: Some("SyntheticBrowser/1".into()),
        referer: Some("http://example.test/page".into()),
        cookie: Some("sid=fixture".into()),
    });
    let draft = state.app.draft.as_ref().unwrap();
    assert!(draft.is_browser_offer());
    assert!(!draft.batch_available());
    assert_eq!(draft.url, url);
    assert_eq!(
        std::path::Path::new(&draft.destination),
        folder.join("fixture.bin")
    );
    assert!(state.app.picker.is_none());
    assert!(state.app.entries.is_empty());
    // Hidden URL and batch actions cannot modify the captured request.
    let _ = state.message(Message::UrlChanged("https://example.test/other".into()));
    let _ = state.message(Message::ToggleBatch);
    assert_eq!(state.app.draft.as_ref().unwrap().url, url);
    assert!(state.app.draft.as_ref().unwrap().batch.is_none());
    assert!(
        listener
            .accept()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    );
    // The child can retire before confirmation; the URL is already owned by Iced.
    let _ = state.restore(false, false);
    assert!(
        state
            .app
            .draft
            .as_ref()
            .is_some_and(|draft| draft.is_browser_offer())
    );
    let server = std::thread::spawn(move || {
        let start = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(10) =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("No Radiance request: {e}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
        }
        let request = String::from_utf8(bytes).unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /file?token=fixture http/1.1"));
        assert!(request.contains("\r\ncookie: sid=fixture\r\n"));
        assert!(request.contains("\r\nreferer: http://example.test/page\r\n"));
        assert!(request.contains("\r\nuser-agent: syntheticbrowser/1\r\n"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
            .unwrap();
    });
    let task = state.message(Message::Start);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    crate::host::block_on(async {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(msg) = action {
                let _ = state.update(msg);
            }
        }
    });
    server.join().unwrap();
    assert_eq!(std::fs::read(folder.join("fixture.bin")).unwrap(), b"hello");
    assert_eq!(state.app.entries.len(), 1);
    assert_eq!(
        state.app.entries[0].transfer.state(),
        radiance_core::download::State::Completed
    );
    assert!(!state.app.active());
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn floating_dialog_preserves_split_geometry_and_browser_pixels_and_blocks_focus() {
    use iced::{
        Color, Font, Pixels, Rectangle, Renderer, Size,
        advanced::Renderer as _,
        advanced::{
            Layout,
            image::Renderer as _,
            layout, mouse,
            renderer::{Headless, Style},
            widget::{Id, Operation, Tree, operation::TextInput},
        },
        futures::FutureExt,
        widget::image::Handle,
    };

    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    state.browser_focused = true;
    state.last_config = Some(state.config());
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let allocation = renderer
        .load_image(&Handle::from_rgba(
            600,
            720,
            [60u8, 164, 100, 255].repeat(600 * 720),
        ))
        .unwrap();
    let handle = allocation.handle().id();
    state.presentation.install_test_frame(allocation);
    let pixels = Size::new(1200, 720);
    let id = state.app.presentation_window().unwrap();
    #[derive(Default)]
    struct FieldBounds {
        search: Option<Rectangle>,
        url: Option<Rectangle>,
    }
    impl Operation for FieldBounds {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn TextInput) {
            if id == Some(&Id::new(ui::views::HISTORY_SEARCH)) {
                self.search = Some(bounds);
            }
            if id == Some(&Id::new(ui::dialogs::URL_FIELD)) {
                self.url = Some(bounds);
            }
        }
    }
    let draw = |state: &Desktop, renderer: &mut Renderer| {
        let size = Size::new(pixels.width as f32, pixels.height as f32);
        let bounds = Rectangle::with_size(size);
        let mut element = view(state, id);
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, renderer, &layout::Limits::new(Size::ZERO, size));
        let mut fields = FieldBounds::default();
        widget.operate(&mut tree, Layout::new(&node), renderer, &mut fields);
        renderer.reset(bounds);
        let theme = state.app.appearance.iced_theme();
        widget.draw(
            &tree,
            renderer,
            &theme,
            &Style {
                text_color: crate::color(state.app.appearance.palette().text),
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &bounds,
        );
        (renderer.screenshot(pixels, 1., Color::TRANSPARENT), fields)
    };
    let (before, fields) = draw(&state, &mut renderer);
    assert!(fields.search.is_some());
    let previous_epoch = state.surface_epoch;
    let _ = state.message(Message::ShowAdd);
    assert_eq!(state.display_mode(), BrowserPanelMode::Split);
    assert!(!state.visible() && !state.browser_focused);
    assert_ne!(previous_epoch, state.surface_epoch);
    assert_eq!(state.presentation.frame().unwrap().handle().id(), handle);
    let commands = state.connection.as_ref().unwrap().take_test_commands();
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, HostCommand::Input(BrowserInput::Focus(false))))
    );
    assert!(
        commands.iter().any(
            |c| matches!(c, HostCommand::Configure(config) if config.blocked && config.visible)
        )
    );
    let (during, fields) = draw(&state, &mut renderer);
    assert!(
        fields.search.is_none(),
        "background search must not receive focus"
    );
    let url = fields.url.expect("modal URL field");
    assert!(url.x + url.width > 600., "dialog must span the full window");
    let i = (250usize * 1200 + 1100) * 4;
    let a = &before[i..i + 3];
    let b = &during[i..i + 3];
    assert!(
        a[1] > a[0] + 40,
        "browser pane must be visible before modal"
    );
    assert!(
        b[1] > b[0] + 15 && b[1] < a[1],
        "browser pane must remain visible and dimmed: {a:?} -> {b:?}"
    );
    let _ = state.update(Msg::Surface(previous_epoch, SurfaceEvent::Divider(0.1)));
    assert!((state.divider_ratio - 0.5).abs() < f32::EPSILON);
    let _ = state.message(Message::CloseAdd);
    assert!(state.visible());
    assert_eq!(state.presentation.frame().unwrap().handle().id(), handle);
    if let Some(dir) = std::env::var_os("RADIANCE_MODAL_AUDIT_DIR") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::write(dir.join("split-before.rgba"), before).unwrap();
        std::fs::write(dir.join("split-modal.rgba"), during).unwrap();
    }
}

#[test]
fn upload_confirmation_is_routed_to_the_origin_and_cancel_clears_modal() {
    use crate::ui::picker::{Action, Picker, Purpose};
    use std::time::{SystemTime, UNIX_EPOCH};
    let folder = std::env::temp_dir().join(format!(
        "radiance-upload-parent-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("selected.txt");
    std::fs::write(&file, b"synthetic").unwrap();
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let (picker, _) = Picker::open(
        Purpose::Upload {
            id: 7,
            multiple: false,
        },
        folder.clone(),
        vec![folder.clone()],
    );
    state.app.picker = Some(picker);
    state.upload_request = Some((state.gen_id, 7));
    let picker = state.app.picker.as_mut().unwrap();
    picker.finish_test_initial_scan();
    let _ = picker.apply(Action::Select(file.clone()));
    let _ = state.message(Message::Picker(Action::Confirm));
    assert!(state.app.picker.is_none() && state.upload_request.is_none());
    let commands = state.connection.as_ref().unwrap().take_test_commands();
    assert!(commands.iter().any(|c| matches!(c, HostCommand::UploadResult { id: 7, files } if files.0 == [file.to_str().unwrap()])));
    let (picker, _) = Picker::open(
        Purpose::Upload {
            id: 8,
            multiple: true,
        },
        folder.clone(),
        vec![folder.clone()],
    );
    state.app.picker = Some(picker);
    state.upload_request = Some((state.gen_id, 8));
    let _ = state.cancel_upload_from_host(7);
    assert!(state.app.picker.is_some());
    let _ = state.message(Message::CloseAdd);
    let commands = state.connection.as_ref().unwrap().take_test_commands();
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, HostCommand::UploadResult { id: 8, files } if files.0.is_empty()))
    );
    assert!(state.app.picker.is_none());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn existing_destination_returns_error_in_same_download_form() {
    use iced::futures::StreamExt;
    use std::{
        net::TcpListener,
        time::{SystemTime, UNIX_EPOCH},
    };
    let folder = std::env::temp_dir().join(format!(
        "radiance-conflict-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("fixture.bin");
    std::fs::write(&path, b"existing data").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let mut state = open_handoff_fixture(&folder);
    let category = state.app.preferences.classify(&path);
    state.app.preferences.rule_mut(category).folder = folder.to_str().unwrap().into();
    let _ = state.queue_download(DownloadOffer {
        url,
        suggested: "fixture.bin".into(),
        origin: None,
        user_agent: None,
        referer: None,
        cookie: None,
    });
    assert!(
        state
            .app
            .dialog_draft()
            .is_some_and(|(_, checking)| !checking)
    );
    let task = state.message(Message::Start);
    assert!(
        state
            .app
            .dialog_draft()
            .is_some_and(|(_, checking)| checking)
    );
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    crate::host::block_on(async {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(msg) = action {
                let _ = state.update(msg);
            }
        }
    });
    let (draft, checking) = state
        .app
        .dialog_draft()
        .expect("same form after a rejected source");
    assert!(!checking);
    assert_eq!(
        draft.initial_issue.unwrap().0,
        radiance_core::download::Failure::DestinationExists
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"existing data");
    assert!(
        listener
            .accept()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn full_view_resizes_once_then_animates_allocated_frames_without_blank_edges() {
    use iced::{
        Color, Event, Font, Pixels, Rectangle, Renderer, Size,
        advanced::{
            Layout, Renderer as _, Shell, clipboard,
            image::Renderer as _,
            layout, mouse,
            renderer::{Headless, Style},
            widget::{Id, Operation, Tree},
        },
        futures::FutureExt,
        widget::image::Handle,
    };
    use radiance_desktop::browser_bridge::BrowserFrame;
    use std::time::{Duration, Instant};
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let split_page = ui_chrome::page_size(Size::new(597., 720.), true);
    let expanded_page = ui_chrome::page_size(Size::new(1200., 720.), true);
    let dimensions = |size: Size| [size.width as u32, size.height as u32];
    let split_page = dimensions(split_page);
    let expanded_page = dimensions(expanded_page);
    assert_eq!(split_page, [561, 592]);
    assert_eq!(expanded_page, [1106, 514]);
    state.viewport.size = split_page;
    state.last_viewport = Some(state.viewport);
    state.last_config = Some(state.config());
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let pixels = Size::new(1200, 720);
    let id = state.app.presentation_window().unwrap();
    let picture = |r: &mut Renderer, [width, height]: [u32; 2], color: [u8; 4]| {
        r.load_image(&Handle::from_rgba(
            width,
            height,
            color.repeat(width as usize * height as usize),
        ))
        .unwrap()
    };
    let old = picture(&mut renderer, split_page, [60, 164, 100, 255]);
    state.presentation.install_test_frame(old.clone());
    state.browser_focused = true;
    #[derive(Default)]
    struct PageBounds(Option<Rectangle>);
    impl Operation for PageBounds {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn container(&mut self, id: Option<&Id>, rect: Rectangle) {
            if id == Some(&Id::new(ui_chrome::PAGE)) {
                self.0 = Some(rect);
            }
        }
    }
    let draw = |state: &Desktop, renderer: &mut Renderer| {
        let size = Size::new(pixels.width as f32, pixels.height as f32);
        let bounds = Rectangle::with_size(size);
        let mut element = view(state, id);
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, renderer, &layout::Limits::new(Size::ZERO, size));
        let mut page = PageBounds::default();
        widget.operate(&mut tree, Layout::new(&node), renderer, &mut page);
        let mut messages = Vec::new();
        widget.update(
            &mut tree,
            &Event::Window(window::Event::RedrawRequested(Instant::now())),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &bounds,
        );
        renderer.reset(bounds);
        widget.draw(
            &tree,
            renderer,
            &state.app.appearance.iced_theme(),
            &Style {
                text_color: crate::color(state.app.appearance.palette().text),
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &bounds,
        );
        (
            renderer.screenshot(pixels, 1., Color::TRANSPARENT),
            messages,
            page.0.expect("real page slot"),
        )
    };
    for (direction, original, target, from_extent, to_extent, target_color) in [
        (
            "expand",
            split_page,
            expanded_page,
            603.,
            0.,
            [30, 120, 220, 255],
        ),
        (
            "collapse",
            expanded_page,
            split_page,
            0.,
            603.,
            [60, 164, 100, 255],
        ),
    ] {
        let from = state.presentation.frame().unwrap().clone();
        let _ = state.message(Message::ExpandBrowser);
        assert!(state.transition.as_ref().is_some_and(|t| !t.animating()));
        assert!(state.focus_after_transition && !state.browser_focused);
        assert_eq!(state.transition.as_ref().unwrap().extent(603.), from_extent);
        assert_eq!(state.presentation.frame(), Some(&from));
        // Let the real surface widget measure its target rather than injecting
        // the dimensions the test expects to see.
        let (_, messages, page) = draw(&state, &mut renderer);
        assert_eq!(dimensions(page.size()), original);
        assert!(messages.iter().any(
            |m| matches!(m, Msg::Surface(_, SurfaceEvent::Viewport { size, .. }) if *size == target)
        ));
        for msg in messages {
            let _ = state.update(msg);
        }
        // Complete the companion layout queries. The late split search
        // measurement changes only Iced chrome, not the native page.
        let seq = state.viewport_seq;
        let _ = state.update(Msg::Scale(state.gen_id, seq, state.viewport.scale));
        if direction == "collapse" {
            let _ = state.update(Msg::HistorySearch(state.gen_id, seq, Some((420, true))));
            assert_eq!(state.chrome.state.history_search(), Some((420, true)));
        }
        let commands = state.connection.as_ref().unwrap().take_test_commands();
        assert_eq!(
            commands
                .iter()
                .filter(|c| matches!(c, HostCommand::Viewport { .. }))
                .count(),
            1
        );
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, HostCommand::Viewport{size,..} if *size == target))
        );
        let _ = state.presentation.submit(BrowserFrame {
            generation: 0,
            seq: 0,
            width: original[0],
            height: original[1],
            rgba: vec![0; original[0] as usize * original[1] as usize * 4],
        });
        assert!(state.presentation.pending_ticket().is_none());
        let _ = state.presentation.submit(BrowserFrame {
            generation: state.frame_generation,
            seq: 1,
            width: target[0],
            height: target[1],
            rgba: vec![0; target[0] as usize * target[1] as usize * 4],
        });
        let ticket = state.presentation.pending_ticket().unwrap();
        let image = picture(&mut renderer, target, target_color);
        let _ = state.update(Msg::FrameAllocated(ticket, Ok(image)));
        assert!(state.transition.as_ref().is_some_and(|t| t.animating()));
        let start = Instant::now();
        let mut previous = from_extent;
        for i in 0..=15 {
            let _ = state.update(Msg::TransitionFrame(start + Duration::from_millis(i * 16)));
            let extent = state
                .transition
                .as_ref()
                .map_or(to_extent, |t| t.extent(603.));
            assert!(if from_extent > to_extent {
                extent <= previous
            } else {
                extent >= previous
            });
            previous = extent;
            let (rgba, messages, page) = draw(&state, &mut renderer);
            for msg in messages {
                let _ = state.update(msg);
            }
            // Sample all edges and the center of the actual moving page slot,
            // including when both margin sets change at the breakpoint.
            for x in [
                page.x.ceil() as usize + 3,
                page.center_x() as usize,
                (page.x + page.width).floor() as usize - 3,
            ] {
                for y in [
                    page.y.ceil() as usize + 3,
                    page.center_y() as usize,
                    (page.y + page.height).floor() as usize - 3,
                ] {
                    let pixel = (y * 1200 + x) * 4;
                    assert!(
                        rgba[pixel + 1] > 80 && rgba[pixel + 3] == 255,
                        "blank {direction} frame at ({x}, {y}), extent {extent}, slot {page:?}"
                    );
                }
            }
            if state.transition.is_none() {
                assert_eq!(dimensions(page.size()), target);
            }
            if let Some(dir) = std::env::var_os("RADIANCE_TRANSITION_AUDIT_DIR") {
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("{direction}-{i:02}.rgba")),
                    rgba,
                )
                .unwrap();
            }
        }
        assert!(state.transition.is_none());
        assert!(state.browser_focused && !state.focus_after_transition);
        assert_eq!(
            state.app.browser_panel,
            if direction == "expand" {
                BrowserPanelMode::Expanded
            } else {
                BrowserPanelMode::Split
            }
        );
        assert!(
            !state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .iter()
                .any(|c| matches!(c, HostCommand::Viewport { .. }))
        );
    }
}

#[test]
fn repeated_focus_probes_coalesce_and_cannot_install_a_retired_layout() {
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    let _first = state.refresh_keymap();
    let old = state.keymap_probe.active.unwrap();
    state.gen_id += 1;
    for _ in 0..20 {
        let _ = state.refresh_keymap();
        assert_eq!(state.keymap_probe.active, Some(old));
    }
    let _next = state.complete_keymap(old, Some("old".into()));
    let connection = state.connection.as_ref().unwrap();
    assert!(connection.take_test_commands().is_empty());
    let request = state.keymap_probe.active.unwrap();
    assert_ne!(request.token, old.token);
    let _ = state.complete_keymap(request, Some("current".into()));
    assert!(matches!(
        state.connection.as_ref().unwrap().take_test_commands().as_slice(),
        [HostCommand::Input(BrowserInput::InstallKeymap { token, map })]
            if *token == request.token && map == "current"
    ));
    // A stale ACK is not authority to complete the current request.
    let _ = state.native(HostEvent::KeymapReady {
        token: old.token,
        success: true,
    });
    assert_eq!(state.keymap_probe.wanted, Some(request));
    let _ = state.native(HostEvent::KeymapReady {
        token: request.token,
        success: true,
    });
    assert!(state.keymap_probe.wanted.is_none());
}

#[test]
fn first_click_and_key_wait_for_install_ack_and_blur_cancels_pending_input() {
    use iced::{
        Font, Pixels, Renderer,
        advanced::{image::Renderer as _, renderer::Headless},
        futures::FutureExt,
        widget::image::Handle,
    };
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    state.presentation.install_test_frame(
        renderer
            .load_image(&Handle::from_rgba(1, 1, vec![42; 4]))
            .unwrap(),
    );
    let first = [
        BrowserInput::Focus(true),
        BrowserInput::Pointer(Some([10., 10.])),
        BrowserInput::Button {
            button: 1,
            pressed: true,
        },
        BrowserInput::Button {
            button: 1,
            pressed: false,
        },
        BrowserInput::Key {
            code: 39,
            pressed: true,
        },
        BrowserInput::Key {
            code: 39,
            pressed: false,
        },
    ];
    for event in first.clone() {
        let _ = state.surface(SurfaceEvent::Input(event));
    }
    // Composition cannot cross a pending keymap ACK or an unknown field.
    let _ = state.surface(SurfaceEvent::Input(BrowserInput::Ime {
        generation: 3,
        input: radiance_desktop::browser_bridge::ImeInput::Batch {
            authority: [1, 2, 3],
            preedit: String::new(),
            selection: None,
            commit: Some("ñ".into()),
        },
    }));
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
    let request = state.keymap_probe.active.unwrap();
    let _ = state.complete_keymap(request, Some("map".into()));
    assert!(
        matches!(state.connection.as_ref().unwrap().take_test_commands().as_slice(),
        [HostCommand::Input(BrowserInput::InstallKeymap { token, .. })] if *token == request.token)
    );
    let _ = state.native(HostEvent::KeymapReady {
        token: request.token + 1,
        success: true,
    });
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
    let _ = state.native(HostEvent::KeymapReady {
        token: request.token,
        success: true,
    });
    let delivered: Vec<_> = state
        .connection
        .as_ref()
        .unwrap()
        .take_test_commands()
        .into_iter()
        .map(|cmd| match cmd {
            HostCommand::Input(input) => input,
            _ => panic!("unexpected command"),
        })
        .collect();
    assert_eq!(delivered, first);

    let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(false)));
    let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(true)));
    let request = state.keymap_probe.active.unwrap();
    let _ = state.surface(SurfaceEvent::Input(BrowserInput::Key {
        code: 39,
        pressed: true,
    }));
    let _ = state.complete_keymap(request, Some("map".into()));
    let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(false)));
    let _ = state.connection.as_ref().unwrap().take_test_commands();
    let _ = state.native(HostEvent::KeymapReady {
        token: request.token,
        success: true,
    });
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );

    let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(true)));
    let request = state.keymap_probe.active.unwrap();
    let _ = state.complete_keymap(request, Some("map".into()));
    let _ = state.connection.as_ref().unwrap().take_test_commands();
    let _ = state.keymap_deadline(request);
    assert!(state.keymap_probe.failed);
    assert!(!state.browser_focused);
    assert!(matches!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .as_slice(),
        [HostCommand::Input(BrowserInput::Focus(false))]
    ));
    let _ = state.native(HostEvent::KeymapReady {
        token: request.token,
        success: true,
    });
    assert!(state.keymap_probe.failed);
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
}

#[test]
fn resized_pane_keeps_old_pixels_but_rejects_input_until_the_new_frame_arrives() {
    use iced::{
        Font, Pixels, Renderer,
        advanced::{image::Renderer as _, renderer::Headless},
        futures::FutureExt,
        widget::image::Handle,
    };

    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    state.browser_focused = true;
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let frame = |width| {
        renderer
            .load_image(&Handle::from_rgba(width, 1, vec![42; width as usize * 4]))
            .unwrap()
    };
    state.presentation.install_test_frame(frame(2));
    state.viewport.size = [3, 1];
    let _ = state.sync_viewport();
    assert!(state.presentation.frame().is_some());
    assert!(!state.browser_focused);
    let click = || {
        SurfaceEvent::Input(BrowserInput::Button {
            button: 1,
            pressed: true,
        })
    };
    let _ = state.surface(click());
    let commands = state.connection.as_ref().unwrap().take_test_commands();
    assert!(matches!(
        commands.as_slice(),
        [
            HostCommand::Input(BrowserInput::Focus(false)),
            HostCommand::Viewport { .. },
            HostCommand::FrameGeneration(_)
        ]
    ));
    state.presentation.install_test_frame(frame(3));
    let _ = state.surface(click());
    assert!(matches!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .as_slice(),
        [HostCommand::Input(BrowserInput::Button {
            pressed: true,
            ..
        })]
    ));
}

#[test]
fn expanded_keymap_failure_has_retry_and_escape_without_retiring_the_host() {
    use iced::{
        Event, Font, Pixels, Point, Rectangle, Renderer, Size,
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    use radiance_desktop::i18n::Language;

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Expanded;
    state.keymap_probe.failed = true;
    state.last_config = Some(state.config());
    let logical = Size::new(550., 360.);
    let viewport = Rectangle::with_size(logical);
    let mut hide = None;
    for language in [Language::English, Language::Spanish] {
        state.app.language = language;
        let mut element = keymap_failure_view(&state);
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, logical),
        );
        let root = Layout::new(&node);
        let content = root.child(0);
        assert_eq!(content.children().count(), 3);
        for (index, control) in content.children().skip(1).enumerate() {
            let bounds = control.bounds();
            assert!(bounds.width >= 24. && bounds.height >= 24.);
            assert!(viewport.intersection(&bounds).is_some_and(|visible| {
                visible.width >= bounds.width - 0.1 && visible.height >= bounds.height - 0.1
            }));
            let point = Point::new(bounds.center_x(), bounds.center_y());
            let mut messages = Vec::new();
            for event in [
                Event::Mouse(mouse::Event::CursorMoved { position: point }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ] {
                widget.update(
                    &mut tree,
                    &event,
                    root,
                    mouse::Cursor::Available(point),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
            }
            if index == 0 {
                assert!(messages.iter().any(|msg| matches!(msg, Msg::RetryKeymap)));
            } else {
                hide = messages
                    .into_iter()
                    .find(|msg| matches!(msg, Msg::App(Message::HideBrowser)));
                assert!(hide.is_some());
            }
        }
    }
    let _ = state.update_event(hide.expect("hide button dispatched"));
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Hidden);
    assert!(state.connection.is_some());
    assert_eq!(state.phase, Phase::Native);
    assert!(!state.keymap_probe.failed);
}

#[test]
fn shutdown_screen_controls_fit_at_two_hundred_percent() {
    use iced::{
        Event, Font, Pixels, Point, Rectangle, Renderer, Size,
        advanced::{
            Layout, Renderer as _, Shell, clipboard, layout, mouse,
            renderer::{Headless, Style},
            widget::Tree,
        },
        futures::FutureExt,
    };
    use radiance_desktop::i18n::Language;

    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let mut state = open_demo();
    state.app.shutdown_requested = true;
    let logical = Size::new(550., 360.);
    let viewport = Rectangle::with_size(logical);
    for language in [Language::English, Language::Spanish] {
        state.app.language = language.clone();
        for phase in [
            Phase::Draining,
            Phase::ExitUnconfirmed,
            Phase::CleanupFailed,
        ] {
            state.phase = phase;
            let mut element = view(&state, state.app.presentation_window().unwrap());
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, logical),
            );
            let root = Layout::new(&node);
            let content = root.child(0);
            assert_eq!(content.children().count(), 3);
            for child in content.children() {
                let bounds = child.bounds();
                assert!(
                    viewport.intersection(&bounds).is_some_and(|visible| {
                        visible.width >= bounds.width - 0.1 && visible.height >= bounds.height - 0.1
                    }),
                    "clipped shutdown content {language:?} {phase:?}: {bounds:?}"
                );
            }
            let controls = content.child(2);
            let expected = if phase == Phase::CleanupFailed { 3 } else { 1 };
            assert_eq!(controls.children().count(), expected);
            renderer.reset(viewport);
            let colors = state.app.appearance.palette();
            widget.draw(
                &tree,
                &mut renderer,
                &state.app.appearance.iced_theme(),
                &Style {
                    text_color: crate::color(colors.text),
                },
                root,
                mouse::Cursor::Unavailable,
                &viewport,
            );
            let physical = Size::new(1100, 720);
            let rgba = renderer.screenshot(physical, 2., crate::color(colors.background));
            assert_eq!(rgba.len(), 1100 * 720 * 4);
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[..3] != colors.background)
            );
            if let Some(dir) = std::env::var_os("RADIANCE_SHUTDOWN_AUDIT_DIR") {
                let name = format!("shutdown-{language:?}-{phase:?}.rgba");
                std::fs::write(std::path::PathBuf::from(dir).join(name), rgba).unwrap();
            }
            for (index, control) in controls.children().enumerate() {
                let bounds = control.bounds();
                assert!(bounds.width >= 24. && bounds.height >= 24.);
                assert!(viewport.intersection(&bounds).is_some_and(|visible| {
                    visible.width >= bounds.width - 0.1 && visible.height >= bounds.height - 0.1
                }));
                let point = Point::new(bounds.center_x(), bounds.center_y());
                let mut messages = Vec::new();
                for event in [
                    Event::Mouse(mouse::Event::CursorMoved { position: point }),
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ] {
                    widget.update(
                        &mut tree,
                        &event,
                        root,
                        mouse::Cursor::Available(point),
                        &renderer,
                        &mut clipboard::Null,
                        &mut Shell::new(&mut messages),
                        &viewport,
                    );
                }
                assert!(
                    messages.iter().any(|msg| match (phase, index, msg) {
                        (Phase::CleanupFailed, 0, Msg::RetryCleanup)
                        | (Phase::CleanupFailed, 1, Msg::ExitAfterCleanupFailure)
                        | (Phase::CleanupFailed, 2, Msg::CancelShutdown) => true,
                        (p, 0, Msg::CancelShutdown) if p != Phase::CleanupFailed => true,
                        _ => false,
                    }),
                    "shutdown control {phase:?}/{index} did not dispatch"
                );
            }
        }
    }
}

#[test]
fn shortcuts_are_forwarded_only_with_an_interactive_focused_browser() {
    use iced::{
        Font, Pixels, Renderer,
        advanced::{image::Renderer as _, renderer::Headless},
        futures::FutureExt,
        widget::image::Handle,
    };
    use radiance_browser::ShortcutAction;
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    state.presentation.expect_size([2, 1]);
    state.presentation.install_test_frame(
        renderer
            .load_image(&Handle::from_rgba(2, 1, vec![42; 8]))
            .unwrap(),
    );
    let shortcut = || SurfaceEvent::Shortcut(ShortcutAction::NewTab);
    let _ = state.surface(shortcut());
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
    state.browser_focused = true;
    let _ = state.surface(shortcut());
    assert!(matches!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .as_slice(),
        [HostCommand::Shortcut(ShortcutAction::NewTab)]
    ));
    let previous_generation = state.frame_generation;
    let _ = state.surface(SurfaceEvent::Shortcut(ShortcutAction::ZoomIn));
    assert!(matches!(
        state.connection.as_ref().unwrap().take_test_commands().as_slice(),
        [HostCommand::PageZoom { tab: 1, action: ShortcutAction::ZoomIn }, HostCommand::FramePaintGeneration(generation)]
            if *generation == previous_generation + 1
    ));
    assert!(state.browser_focused);
    assert!(!state.presentation.matches_viewport());
    let _ = state.surface(SurfaceEvent::Shortcut(ShortcutAction::ZoomOut));
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
    let _ = state.message(Message::Preferences);
    let _ = state.connection.as_ref().unwrap().take_test_commands();
    let _ = state.surface(shortcut());
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
}

#[test]
fn only_blurring_the_current_window_cancels_pending_browser_refocus() {
    let mut state = open_demo();
    let current = state.app.presentation_window().unwrap();
    let epoch = state.surface_epoch;
    state.focus_after_transition = true;
    let _ = state.message(Message::TrayWindow(
        window::Id::unique(),
        window::Event::Unfocused,
    ));
    assert!(state.focus_after_transition);
    assert_eq!(state.surface_epoch, epoch);

    let _ = state.message(Message::TrayWindow(current, window::Event::Unfocused));
    assert!(!state.focus_after_transition && !state.browser_focused);
    assert_ne!(state.surface_epoch, epoch);
    let _ = state.update(Msg::Surface(
        epoch,
        SurfaceEvent::Input(BrowserInput::Focus(true)),
    ));
    assert!(!state.browser_focused);
}

#[test]
fn gpu_startup_failure_reopens_once_only_after_confirmed_cleanup() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.preferences.browser_gpu = true;
    state.app.browser_panel = BrowserPanelMode::Expanded;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.phase = Phase::Booting;
    state.gpu_active = true;
    let generation = state.gen_id;
    let origin = radiance_desktop::browser_bridge::BrowserOrigin {
        page: "https://fixture.test/landing".into(),
        suggested: "test.zip".into(),
        profile_id: None,
        profile_mode: radiance_browser::ProfileMode::Ephemeral,
    };
    state.replacement_navigation = Some(origin.clone());
    let _ = state.native(HostEvent::RendererFailed);
    assert_eq!(state.phase, Phase::Reaping);
    assert!(state.gpu_failed && !state.gpu_active);
    assert!(!state.app.browser_gpu_fallback && !state.app.browser_host_failed);
    assert!(state.app.preferences.browser_gpu);
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Expanded);
    assert!(state.replacement_navigation.as_ref() == Some(&origin));
    assert!(!state.can_open());

    let _ = state.update(Msg::Reaped(generation.wrapping_sub(1), ReapOutcome::Exited));
    assert!(!state.can_open());
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::CleanupFailed));
    assert_eq!(state.phase, Phase::CleanupFailed);
    assert!(!state.can_open());

    // A successful explicit cleanup retry permits the software helper.
    state.phase = Phase::Reaping;
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert!(state.can_open());
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.phase = Phase::Booting;
    let _ = state.native(HostEvent::Ready);
    assert!(state.app.browser_gpu_fallback);
    let _ = state.disconnected();
    assert!(state.app.browser_host_failed);
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Hidden);
}

#[test]
fn gpu_runtime_failure_drains_before_software_and_respects_closing_pane() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.preferences.browser_gpu = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.gpu_active = true;
    state.gpu_retry_spent = true;
    let generation = state.gen_id;
    let _ = state.transport_failure();
    assert_eq!(state.phase, Phase::Retiring);
    assert!(state.gpu_failed);
    assert_eq!(state.app.browser_panel, BrowserPanelMode::Split);
    let _ = state.native(HostEvent::Retired);
    assert_eq!(state.phase, Phase::Draining);
    assert!(state.connection.as_ref().unwrap().accepted);
    assert!(!state.can_open());
    let _ = state.message(Message::HideBrowser);
    let _ = state.native(HostEvent::Drained);
    assert_eq!(state.phase, Phase::Reaping);
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert_eq!(state.phase, Phase::Light);
    assert!(!state.can_open());
    assert!(state.app.preferences.browser_gpu);
}

#[test]
fn runtime_transport_failure_allows_one_gpu_retry_without_replaying_a_page() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.preferences.browser_gpu = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    state.app.browser_temporary_session = true;
    state.temporary_host = true;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.gpu_active = true;
    let generation = state.gen_id;
    let _ = state.transport_failure();
    assert_eq!(state.phase, Phase::Retiring);
    assert_eq!(state.recovery_plan, Some(Recovery::RetryGpu));
    assert!(state.gpu_retry_spent && !state.gpu_failed);
    let _ = state.native(HostEvent::Retired);
    let _ = state.native(HostEvent::Drained);
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert_eq!(state.phase, Phase::Light);
    assert!(state.app.preferences.browser_gpu && !state.gpu_failed);
    assert!(!state.app.browser_gpu_fallback);
    assert!(!state.can_open(), "never replay a dispatched document");
    let _ = demand_page(&mut state);
    assert!(
        state.can_open(),
        "explicit navigation authorizes a GPU retry"
    );
}

#[test]
fn terminated_web_process_does_not_degrade_the_renderer() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.preferences.browser_gpu = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.gpu_active = true;
    let _ = state.native(HostEvent::WebProcessTerminated {
        tab: 1,
        reason: radiance_desktop::browser_bridge::WebProcessExit::Crash,
    });
    assert_eq!(state.phase, Phase::Native);
    assert!(state.gpu_active && !state.gpu_failed && !state.gpu_retry_spent);
    assert!(
        !state.chrome_needs_page(),
        "dead page cannot accept old frames"
    );
    assert!(state.chrome.crashed_tab == Some(1));
    assert!(state.connection.is_some());
}

#[test]
fn software_host_reprobes_gpu_only_after_confirmed_normal_cleanup() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.preferences.browser_gpu = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.gpu_failed = true;
    let generation = state.gen_id;
    let _ = state.retire();
    assert!(state.gpu_reprobe_pending && state.gpu_failed);
    let _ = state.native(HostEvent::Retired);
    let _ = state.native(HostEvent::Drained);
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::CleanupFailed));
    assert!(state.gpu_failed && state.gpu_reprobe_pending && !state.can_open());
    state.phase = Phase::Reaping;
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert!(state.gpu_reprobe_spent && !state.gpu_failed && !state.gpu_reprobe_pending);
    assert!(state.gpu_retry_spent && !state.can_open());
    assert!(state.app.preferences.browser_gpu);
}

#[test]
fn inventory_authorization_is_not_a_render_failure() {
    let mut state = open_demo();
    warm_blank_fixture(&mut state);
    state.gpu_active = true;
    let generation = state.gen_id;
    state.chrome.snapshot.tabs[0].loading = true;
    assert!(state.chrome_needs_page() && !state.chrome.active_page());
    let _ = state.update(Msg::Deadline(generation));
    let _ = state.update(Msg::FirstFrameDeadline(generation, 1));
    let _ = state.update(Msg::InventoryDeadline(generation)); // old stage, already acknowledged
    assert!(state.phase == Phase::Native && !state.gpu_retry_spent);
    state.chrome.acknowledged = false;
    let _ = state.native(HostEvent::InventoryUnavailable);
    assert_eq!(state.recovery_plan, Some(Recovery::Stop));
    assert!(state.phase == Phase::Retiring && !state.gpu_retry_spent && !state.gpu_failed);
}

#[test]
fn cancelling_gpu_startup_does_not_latch_failure() {
    let mut state = open_demo();
    state.app.preferences.browser_enabled = true;
    state.app.preferences.browser_gpu = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.phase = Phase::Booting;
    state.gpu_active = true;
    let generation = state.gen_id;
    let _ = state.message(Message::HideBrowser);
    assert_eq!(state.phase, Phase::Reaping);
    let _ = state.update(Msg::Deadline(generation));
    let _ = state.update(Msg::Reaped(generation, ReapOutcome::Exited));
    assert!(!state.can_open() && !state.gpu_failed);
    assert!(state.app.preferences.browser_gpu);
}

#[test]
fn settings_preserves_the_native_pane_and_commits_only_the_restored_geometry() {
    use iced::{
        Event, Font, Pixels, Rectangle, Renderer, Size,
        advanced::{
            Layout, Shell, clipboard, image::Renderer as _, layout, mouse, renderer::Headless,
            widget::Tree,
        },
        futures::FutureExt,
        widget::image::Handle,
    };

    // Test both a unchanged compact pane and a real window resize while it
    // is covered by Settings. The real Iced widget measures each layout.
    for resized in [false, true] {
        let mut state = open_demo();
        let (connection, _peer) = Connection::test_connection().unwrap();
        state.connection = Some(connection);
        mark_native(&mut state);
        state.app.preferences.browser_enabled = true;
        state.app.browser_panel = BrowserPanelMode::Split;
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .unwrap();
        let id = state.app.presentation_window().unwrap();
        let measure = |state: &Desktop, size: Size| {
            let bounds = Rectangle::with_size(size);
            let mut element = view(state, id);
            let widget = element.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let mut messages = Vec::new();
            widget.update(
                &mut tree,
                &Event::Window(window::Event::RedrawRequested(std::time::Instant::now())),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &bounds,
            );
            messages
        };
        let before_window = Size::new(1200., 720.);
        let after_window = if resized {
            Size::new(1440., 810.)
        } else {
            before_window
        };
        let initial = measure(&state, before_window)
            .into_iter()
            .find_map(|m| match m {
                Msg::Surface(_, SurfaceEvent::Viewport { size, .. }) => Some(size),
                _ => None,
            })
            .expect("original browser pane measurement");
        let original = Viewport {
            size: initial,
            scale: 1.,
            history_search: Some((380, true)),
        };
        state.viewport = original;
        state.last_viewport = Some(original);
        state.last_config = Some(state.config());
        state.presentation.expect_size(initial);
        state.presentation.install_test_frame(
            renderer
                .load_image(&Handle::from_rgba(
                    initial[0],
                    initial[1],
                    vec![42; initial[0] as usize * initial[1] as usize * 4],
                ))
                .unwrap(),
        );
        let original_frame = state.presentation.frame().unwrap().clone();
        state.browser_focused = true;
        state.ime = Some(ImeSpec {
            generation: 1,
            secure: false,
            clipboard_scope: Some(1),
            cursor: [2, 3, 4, 5],
        });
        let old_seq = state.viewport_seq;
        let old_epoch = state.surface_epoch;
        let _ = state.message(Message::Preferences);
        assert_eq!(state.display_mode(), BrowserPanelMode::Hidden);
        assert!(!state.visible() && !state.browser_focused && state.ime.is_none());
        assert_eq!(state.presentation.frame(), Some(&original_frame));
        assert!(matches!(
            state.connection.as_ref().unwrap().take_test_commands().as_slice(),
            [HostCommand::Input(BrowserInput::Focus(false)), HostCommand::Configure(c)] if c.visible && c.blocked
        ));
        // No resize or stale scale/history measurement while Settings owns
        // the entire window, even when the OS window itself is resized.
        assert!(
            measure(&state, after_window)
                .iter()
                .all(|m| !matches!(m, Msg::Surface(_, SurfaceEvent::Viewport { .. })))
        );
        let _ = state.update(Msg::Scale(state.gen_id, old_seq, 4.));
        let _ = state.update(Msg::HistorySearch(state.gen_id, old_seq, Some((10, false))));
        let _ = state.update(Msg::Surface(
            old_epoch,
            SurfaceEvent::Viewport {
                size: [31, 29],
                history_search: None,
            },
        ));
        assert_eq!(state.viewport, original);
        assert!(
            state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .is_empty()
        );

        let _ = state.message(Message::CloseAdd);
        assert!(state.visible() && state.resume_geometry.is_some());
        assert_eq!(state.phase, Phase::Native);
        assert!(
            state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .is_empty()
        );

        // A second cover before the resumed widget has published its
        // first measurement must still invalidate that widget's generation,
        // even though the native configuration was already blocked.
        let return_epoch = state.surface_epoch;
        let _ = state.message(Message::Preferences);
        let _ = state.message(Message::CloseAdd);
        assert_ne!(state.surface_epoch, return_epoch);
        let _ = state.update(Msg::Surface(
            return_epoch,
            SurfaceEvent::Viewport {
                size: [7, 9],
                history_search: None,
            },
        ));
        assert_eq!(state.viewport, original);
        assert!(
            state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .is_empty()
        );

        let msgs = measure(&state, after_window);
        let final_size = msgs
            .iter()
            .find_map(|m| match m {
                Msg::Surface(_, SurfaceEvent::Viewport { size, .. }) => Some(*size),
                _ => None,
            })
            .expect("fresh geometry on return from Settings");
        assert_eq!(final_size != initial, resized);
        for msg in msgs {
            let _ = state.update(msg);
        }
        assert_eq!(state.viewport, original);
        let seq = state.viewport_seq;
        let final_scale = if resized { 1.5 } else { original.scale };
        let final_search = if resized {
            Some((440, false))
        } else {
            original.history_search
        };
        let _ = state.update(Msg::HistorySearch(state.gen_id, old_seq, Some((2, false))));
        let _ = state.update(Msg::Scale(state.gen_id, seq, final_scale));
        let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(true)));
        assert!(
            state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .is_empty()
        );
        assert_eq!(state.viewport, original);
        let _ = state.update(Msg::HistorySearch(state.gen_id, seq, final_search));
        assert!(state.resume_geometry.is_none() && !state.browser_focused);
        assert_eq!(state.presentation.frame(), Some(&original_frame));
        let final_viewport = Viewport {
            size: final_size,
            scale: final_scale,
            history_search: final_search,
        };
        assert_eq!(state.viewport, final_viewport);
        assert_eq!(state.last_viewport, Some(final_viewport));
        let commands = state.connection.as_ref().unwrap().take_test_commands();
        if resized {
            assert!(matches!(commands.as_slice(),
                [HostCommand::Viewport { size, scale, history_search }, HostCommand::FrameGeneration(_), HostCommand::Configure(c), HostCommand::FramePaintGeneration(generation)] if *generation == state.frame_generation && *size == final_size && *scale == final_scale && *history_search == final_search && c.visible && !c.blocked
            ));
            assert!(!state.presentation.matches_viewport());
        } else {
            assert!(
                matches!(commands.as_slice(), [HostCommand::Configure(c), HostCommand::FramePaintGeneration(generation)] if c.visible && !c.blocked && *generation == state.frame_generation)
            );
            assert!(!state.presentation.matches_viewport());
        }
        assert!(state.presentation.requires_fresh_frame());
        let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(true)));
        assert!(!state.browser_focused);
        assert!(
            state
                .connection
                .as_ref()
                .unwrap()
                .take_test_commands()
                .is_empty()
        );

        // Only a replacement allocation, not the old dimension-matching
        // backdrop, may restore native interaction.
        let [width, height] =
            radiance_platform::browser_client::frame_size(final_size, final_scale);
        let rgba = vec![63; width as usize * height as usize * 4];
        let _ = state
            .presentation
            .submit(radiance_desktop::browser_bridge::BrowserFrame {
                generation: state.frame_generation - 1,
                seq: 1,
                width,
                height,
                rgba: rgba.clone(),
            });
        assert!(state.presentation.pending_ticket().is_none());
        let _ = state
            .presentation
            .submit(radiance_desktop::browser_bridge::BrowserFrame {
                generation: state.frame_generation,
                seq: 2,
                width,
                height,
                rgba: rgba.clone(),
            });
        let ticket = state.presentation.pending_ticket().unwrap();
        let frame = renderer
            .load_image(&Handle::from_rgba(width, height, rgba))
            .unwrap();
        let _ = state.update(Msg::FrameAllocated(ticket, Ok(frame)));
        assert!(!state.presentation.requires_fresh_frame());
        assert!(state.presentation.matches_viewport());
        let _ = state.surface(SurfaceEvent::Input(BrowserInput::Focus(true)));
        assert!(state.browser_focused);
    }
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn direct_link_event_only_opens_a_current_focused_download_form() {
    use radiance_desktop::browser_bridge::DirectDownloadIntent;
    use std::net::TcpListener;

    let folder = std::env::temp_dir().join(format!(
        "radiance-direct-intent-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://{}/download?token=fixture",
        listener.local_addr().unwrap()
    );
    let mut state = open_handoff_fixture(&folder);
    state.app.install_test_browser_catalog(Default::default());
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    mark_native(&mut state);
    state.browser_focused = true;
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    let generation = state.gen_id;
    let event = |g, serial, url: &str| {
        Msg::Input(
            g,
            Incoming::Event(HostEvent::DirectDownloadIntent(DirectDownloadIntent {
                serial,
                url: url.into(),
            })),
        )
    };

    let _ = state.update(event(generation.wrapping_add(1), u64::MAX, &url));
    let _ = state.update(event(generation, u64::MAX, "javascript:alert(1)"));
    assert!(state.app.draft.is_none());
    state.browser_focused = false;
    let _ = state.update(event(generation, 1, &url));
    assert!(state.app.draft.is_none());
    state.browser_focused = true;
    state.temporary_host = true;
    let _ = state.update(event(generation, 2, &url));
    assert!(state.app.draft.is_none());
    state.temporary_host = false;
    state.phase = Phase::Retiring;
    let _ = state.update(event(generation, 3, &url));
    assert!(state.app.draft.is_none());
    mark_native(&mut state);
    let _ = state.update(event(generation, 3, &url));
    assert!(
        state.app.draft.is_none(),
        "rejected serial cannot be replayed"
    );
    let _ = state.update(event(generation, 4, &url));
    let draft = state.app.draft.as_ref().expect("direct download form");
    assert_eq!(draft.url, url);
    assert!(draft.single_attempt && draft.direct_locked);
    assert!(!draft.is_browser_offer());
    let _ = state.update(event(generation, 5, "https://example.test/replacement"));
    assert_eq!(state.app.draft.as_ref().unwrap().url, url);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let _ = state.message(Message::CloseAdd);
    assert!(state.app.draft.is_none());
    // Simulate the completed geometry/focus transition after the modal.
    state.browser_focused = true;
    state.resume_geometry = None;
    state.transition = None;
    assert!(state.visible() && state.native_input_ready());
    for serial in [4, 5] {
        let _ = state.update(event(generation, serial, &url));
        assert!(
            state.app.draft.is_none(),
            "closed or rejected intent was replayed"
        );
    }
    let _ = state.update(event(generation, 6, &url));
    assert_eq!(state.app.draft.as_ref().unwrap().url, url);
    let _ = state.message(Message::CloseAdd);
    assert!(state.app.draft.is_none());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(state);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn raw_map_ack_is_bound_to_the_current_grant_and_live_changes_cannot_overtake_input() {
    use iced::{
        Font, Pixels, Renderer,
        advanced::{image::Renderer as _, renderer::Headless},
        futures::FutureExt,
        widget::image::Handle,
    };
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    mark_native(&mut state);
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    state.presentation.install_test_frame(
        renderer
            .load_image(&Handle::from_rgba(1, 1, vec![42; 4]))
            .unwrap(),
    );
    let _ = state.install_raw_keyboard([1, 2, 3], 1, "map".into(), [0; 4], [25, 200]);
    let request = state.keymap_probe.wanted.unwrap();
    assert_eq!(state.acknowledged_ime_authority(), None);
    assert!(
        matches!(state.connection.as_ref().unwrap().take_test_commands().as_slice(),
        [HostCommand::Input(BrowserInput::InstallRawKeymap {token, ..})] if *token == request.token)
    );
    let focus = BrowserInput::Focus(true);
    let press = BrowserInput::RawKey {
        code: 39,
        pressed: true,
        identity: [1, 2, 3],
        sequence: 2,
        masks: [0; 4],
    };
    for input in [focus.clone(), press.clone()] {
        let _ = state.surface(SurfaceEvent::Input(input));
    }
    let _ = state.acknowledge_keymap(request.token + 1, true);
    assert_eq!(state.acknowledged_ime_authority(), None);
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
    let _ = state.acknowledge_keymap(request.token, true);
    assert_eq!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .len(),
        2
    );
    assert_eq!(state.keymap_probe.raw_token, Some(request.token));
    assert_eq!(state.acknowledged_ime_authority(), Some([1, 2, 3]));

    let _ = state.install_raw_keyboard([1, 2, 4], 3, "map-b".into(), [0; 4], [25, 200]);
    let live = state.keymap_probe.wanted.unwrap();
    assert_eq!(state.acknowledged_ime_authority(), None);
    let _ = state.ordered_input(HostCommand::Input(BrowserInput::RawKeyboardState {
        identity: [1, 2, 4],
        sequence: 4,
        masks: [0, 0, 1, 0],
        repeat: [25, 200],
    }));
    // A second map while this barrier is active cannot replace the queue.
    let _ = state.install_raw_keyboard([1, 2, 5], 5, "map-c".into(), [0; 4], [25, 200]);
    assert!(state.keymap_probe.failed);
    assert_eq!(state.acknowledged_ime_authority(), None);
    assert!(!state.browser_focused);
    assert!(
        matches!(state.connection.as_ref().unwrap().take_test_commands().as_slice(),
        [HostCommand::Input(BrowserInput::InstallRawKeymap {token, ..}), HostCommand::Input(BrowserInput::RawKeyboardRevoked)] if *token == live.token)
    );
    let _ = state.acknowledge_keymap(live.token, true);
    assert!(
        state
            .connection
            .as_ref()
            .unwrap()
            .take_test_commands()
            .is_empty()
    );
}

#[test]
fn cancelled_background_launch_reaps_without_configuring_or_replacing_profile() {
    let mut state = open_demo();
    state.phase = Phase::Booting;
    state.opening = true;
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Hidden;
    let _ = state.reconcile();
    assert!(state.opening_cancelled);
    assert_eq!(state.phase, Phase::Booting);
    let (connection, _peer) = Connection::test_connection().unwrap();
    let (_send, events) = iced::futures::channel::mpsc::channel(1);
    let _ = state.finish_open(Ok((connection, events)));
    assert!(!state.opening);
    assert!(!state.app.browser_has_protected_host);
    assert!(!state.app.browser_has_temporary_host);
    assert!(state.connection.is_none());
}

#[test]
fn missing_browser_prerequisite_never_falls_back_to_software_or_replays_navigation() {
    use crate::runtime::browser_issue::BrowserIssue;
    use radiance_platform::browser_storage::KeyringError;
    for issue in [
        BrowserIssue::Keyring(KeyringError::ServiceMissing),
        BrowserIssue::Helper,
        BrowserIssue::Sandbox,
    ] {
        let mut state = open_demo();
        state.app.preferences.browser_enabled = true;
        state.app.preferences.browser_gpu = true;
        state.app.browser_panel = BrowserPanelMode::Split;
        state.app.browser_temporary_session = true;
        let _ = state.reconcile();
        let _ = demand_page(&mut state);
        assert!(state.can_open());
        state.temporary_host = true;
        state.phase = Phase::Booting;
        state.opening = true;
        state.gpu_active = true;
        state.replacement_navigation = Some(radiance_desktop::browser_bridge::BrowserOrigin {
            page: "https://fixture.test/page".into(),
            suggested: "file.zip".into(),
            profile_id: None,
            profile_mode: radiance_browser::ProfileMode::Ephemeral,
        });
        let _ = state.finish_open(Err(connection::OpenFailure::Prerequisite(issue)));
        assert_eq!(state.phase, Phase::Light);
        assert_eq!(state.app.browser_panel, BrowserPanelMode::Hidden);
        assert_eq!(state.app.browser_access_issue(), Some(issue));
        assert!(!state.gpu_failed && !state.gpu_retry_spent && !state.app.browser_gpu_fallback);
        assert!(!state.can_open() && state.connection.is_none());
        assert!(state.replacement_navigation.is_none());
    }
}

#[test]
fn browser_search_engine_is_in_live_host_configuration() {
    use radiance_browser::SearchEngine;
    let mut state = open_demo();
    assert_eq!(state.config().search_engine, SearchEngine::Startpage);
    for engine in SearchEngine::ALL {
        state.app.preferences.browser_search_engine = engine;
        assert_eq!(state.config().search_engine, engine);
    }
    assert_eq!(state.phase, Phase::Light);
    assert!(state.connection.is_none());
}
