use super::*;
use crate::runtime::worker::Demo;

use crate::test_keyring as keyring;

fn open_demo() -> Desktop {
    let app = App::with_profile(Engine::Demo(Demo::Complete), None);
    let (app, _) = app.start_session(false);
    Desktop::new(app)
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
    state.phase = Phase::Native;
    let _ = state.native(HostEvent::ManageProfiles);
    assert_eq!(
        state.app.settings.as_ref().unwrap().page,
        crate::ui::dialogs::settings::Page::Browser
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
    state.phase = Phase::Native;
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
    state.phase = Phase::Native;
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
    let _ = state.update(Msg::Reaped(generation.wrapping_sub(1), true));
    assert!(!state.can_open());
    let mut stream = iced_runtime::task::into_stream(wait).unwrap();
    let Some(iced_runtime::Action::Output(exited)) = crate::host::block_on(stream.next()) else {
        panic!("missing process exit");
    };
    let resume = state.update(exited);
    assert!(state.can_open());
    let mut stream = iced_runtime::task::into_stream(resume).unwrap();
    assert!(
        matches!(crate::host::block_on(stream.next()), Some(iced_runtime::Action::Output(Msg::OpenBrowser(g))) if g == generation)
    );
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
    state.phase = Phase::Native;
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
    let _ = state.update(Msg::Reaped(generation, true));
    assert_eq!(state.phase, Phase::Light);
    assert!(!state.can_open());
    assert_eq!(state.gen_id, generation);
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
    state.phase = Phase::Native;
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
    state.phase = Phase::Native;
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
            widget::Tree,
        },
        futures::FutureExt,
        widget::image::Handle,
    };
    use radiance_desktop::browser_bridge::BrowserFrame;
    use std::time::{Duration, Instant};
    let mut state = open_demo();
    let (connection, _peer) = Connection::test_connection().unwrap();
    state.connection = Some(connection);
    state.phase = Phase::Native;
    state.app.preferences.browser_enabled = true;
    state.app.browser_panel = BrowserPanelMode::Split;
    state.viewport.size = [597, 720];
    state.last_viewport = Some(state.viewport);
    state.last_config = Some(state.config());
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let pixels = Size::new(1200, 720);
    let id = state.app.presentation_window().unwrap();
    let picture = |r: &mut Renderer, width, color: [u8; 4]| {
        r.load_image(&Handle::from_rgba(
            width,
            720,
            color.repeat(width as usize * 720),
        ))
        .unwrap()
    };
    let old = picture(&mut renderer, 597, [60, 164, 100, 255]);
    state.presentation.install_test_frame(old.clone());
    let draw = |state: &Desktop, renderer: &mut Renderer| {
        let size = Size::new(pixels.width as f32, pixels.height as f32);
        let bounds = Rectangle::with_size(size);
        let mut element = view(state, id);
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, renderer, &layout::Limits::new(Size::ZERO, size));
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
        )
    };
    for (direction, original_width, target_width, from_extent, to_extent, target_color) in [
        ("expand", 597, 1200, 603., 0., [30, 120, 220, 255]),
        ("collapse", 1200, 597, 0., 603., [60, 164, 100, 255]),
    ] {
        let from = state.presentation.frame().unwrap().clone();
        let _ = state.message(Message::ExpandBrowser);
        assert!(state.transition.as_ref().is_some_and(|t| !t.animating()));
        assert_eq!(state.transition.as_ref().unwrap().extent(603.), from_extent);
        assert_eq!(state.presentation.frame(), Some(&from));
        // Let the real surface widget measure its target rather than injecting
        // the dimensions the test expects to see.
        let (_, messages) = draw(&state, &mut renderer);
        assert!(messages.iter().any(|m| matches!(m, Msg::Surface(_, SurfaceEvent::Viewport { size, .. }) if *size == [target_width,720])));
        for msg in messages {
            let _ = state.update(msg);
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
            commands.iter().any(
                |c| matches!(c, HostCommand::Viewport{size,..} if *size == [target_width,720])
            )
        );
        let _ = state.presentation.submit(BrowserFrame {
            width: original_width,
            height: 720,
            rgba: vec![0; original_width as usize * 720 * 4],
        });
        assert!(state.presentation.pending_ticket().is_none());
        let _ = state.presentation.submit(BrowserFrame {
            width: target_width,
            height: 720,
            rgba: vec![0; target_width as usize * 720 * 4],
        });
        let ticket = state.presentation.pending_ticket().unwrap();
        let target = picture(&mut renderer, target_width, target_color);
        let _ = state.update(Msg::FrameAllocated(ticket, Ok(target)));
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
            let (rgba, messages) = draw(&state, &mut renderer);
            for msg in messages {
                let _ = state.update(msg);
            }
            // Sample each visible pane, including its moving left edge.
            for x in [(extent.ceil() as usize + 3).min(1197), 1197] {
                let pixel = (400 * 1200 + x) * 4;
                assert!(
                    rgba[pixel + 1] > 80 && rgba[pixel + 3] == 255,
                    "blank {direction} frame at {x}, extent {extent}"
                );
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
    state.phase = Phase::Native;
    let _first = state.refresh_keymap();
    let old = state.gen_id;
    state.gen_id += 1;
    for _ in 0..20 {
        assert!(iced_runtime::task::into_stream(state.refresh_keymap()).is_none());
    }
    let _next = state.complete_keymap(old, Some("old".into()));
    let connection = state.connection.as_ref().unwrap();
    assert!(connection.take_test_commands().is_empty());
    let _ = state.complete_keymap(state.gen_id, Some("current".into()));
    assert!(matches!(
        state.connection.as_ref().unwrap().take_test_commands().as_slice(),
        [HostCommand::Input(BrowserInput::Keymap(map))] if map == "current"
    ));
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
    state.phase = Phase::Native;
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
            HostCommand::Viewport { .. }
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
