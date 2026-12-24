//! End-to-end native test. No desktop window, network, or permanent profile.
use super::{Compositor, DisplaySocket, Event, ImeInput, Input};
use std::{
    fs, io,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
const CHILD: &str = "RADIANCE_OFFSCREEN_TEST_CHILD";
struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
#[ignore = "private WebKitGTK display; run from an isolated D-Bus session"]
fn private_webkit_input_and_resume() {
    let socket = DisplaySocket::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let (popup_tx, popup_rx) = mpsc::channel();
    let (ime_tx, ime_rx) = mpsc::channel();
    let (clipboard_tx, clipboard_rx) = mpsc::channel();
    let (keymap_tx, keymap_rx) = mpsc::channel();
    let server = Compositor::start(socket.path(), [640, 480], move |event| {
        match event {
            Event::KeymapReady { token, success } => {
                let _ = keymap_tx.send((token, success));
            }
            Event::Ime(spec) => {
                let _ = ime_tx.send(spec);
            }
            Event::Clipboard(text) => {
                let _ = clipboard_tx.send(text);
            }
            Event::Failed(e) => {
                let _ = tx.send(Err(e));
            }
            Event::Frame {
                generation,
                seq,
                width,
                height,
                rgba,
            } => {
                // Sampling a known page pixel distinguishes real web content from a mapped window.
                let mut area = (0_u64, 0_u64, 0_u64);
                for (n, _) in rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p[..3] == [255, 0, 255])
                {
                    area.0 += (n as u32 % width) as u64;
                    area.1 += (n as u32 / width) as u64;
                    area.2 += 1;
                }
                if area.2 > 64 {
                    let _ = popup_tx.send([(area.0 / area.2) as f32, (area.1 / area.2) as f32]);
                }
                let idx = ((height / 2 * width + width / 2) * 4) as usize;
                let _ = tx.send(Ok((
                    generation,
                    seq,
                    width,
                    height,
                    <[u8; 3]>::try_from(&rgba[idx..idx + 3]).unwrap(),
                )));
            }
            _ => {}
        }
    })
    .unwrap();
    let status = dir.path().join("title");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--ignored",
            "--exact",
            "linux::browser::offscreen::smoke::webkit_fixture_process",
            "--nocapture",
        ])
        .env(CHILD, &status)
        .env("WAYLAND_DISPLAY", socket.path())
        .env("GDK_BACKEND", "wayland")
        .env("GTK_IM_MODULE", "wayland")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env("GSK_RENDERER", "cairo")
        .env("WEBKIT_DISABLE_DMABUF_RENDERER", "1")
        .env("GTK_A11Y", "none")
        .env("HOME", dir.path());
    for (key, name) in [
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
    ] {
        let path = dir.path().join(name);
        fs::create_dir(&path).unwrap();
        command.env(key, path);
    }
    let mut fixture = Fixture(command.stdin(Stdio::null()).spawn().unwrap());
    let until = |width, height, color| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let (_, _, w, h, pixel) = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("private WebKit frame")
                .expect("private compositor");
            if (w, h, pixel) == (width, height, color) {
                break;
            }
        }
    };
    let mut assert_title = |expected: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while fs::read_to_string(&status).as_deref().ok() != Some(expected) {
            assert!(
                Instant::now() < deadline,
                "expected synthetic title {expected:?}, got {:?}",
                fs::read_to_string(&status).ok()
            );
            assert!(fixture.0.try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    until(640, 480, [24, 32, 48]);
    server.input(Input::Focus(true));
    server.input(Input::Pointer(Some([150., 155.])));
    for pressed in [true, false] {
        server.input(Input::Button { button: 1, pressed });
    }
    // The browser process acknowledges focus asynchronously after the GTK click.
    // Do not type into an as-yet-unfocused document in this synthetic test.
    assert_title("editable-ready");
    let deadline = Instant::now() + Duration::from_secs(5);
    let first_ime = loop {
        if let Some(spec) = ime_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("editable IME focus after click")
        {
            break spec;
        }
    };
    for (code, expected) in [(30, "a"), (48, "ab"), (46, "abc")] {
        for pressed in [true, false] {
            server.input(Input::Key { code, pressed });
        }
        assert_title(expected);
    }
    until(640, 480, [32, 80, 32]);
    use smithay::input::keyboard::xkb;
    let xkb = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let es = xkb::Keymap::new_from_names(
        &xkb,
        "",
        "pc105",
        "es",
        "",
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .unwrap();
    server.input(Input::InstallKeymap {
        token: 1,
        map: String::new(),
    });
    assert_eq!(
        keymap_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        (1, false)
    );
    server.input(Input::InstallKeymap {
        token: 2,
        map: es.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1),
    });
    assert_eq!(
        keymap_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        (2, true)
    );
    for pressed in [true, false] {
        server.input(Input::Key { code: 39, pressed });
    }
    assert_title("abcñ");
    let mut generation = first_ime.generation;
    for spec in ime_rx.try_iter().flatten() {
        generation = spec.generation;
    }
    server.input(Input::Ime {
        generation: generation.wrapping_sub(1),
        input: ImeInput::Commit("stale".into()),
    });
    server.input(Input::Ime {
        generation,
        input: ImeInput::Preedit("字".into(), Some((1, 3))),
    });
    server.input(Input::Ime {
        generation,
        input: ImeInput::Commit("字".into()),
    });
    assert_title("abcñ字");
    server.input(Input::Clipboard("acción".into()));
    let shortcut = |code| {
        for (key, pressed) in [(29, true), (code, true), (code, false), (29, false)] {
            server.input(Input::Key { code: key, pressed });
        }
    };
    shortcut(47);
    assert_title("abcñ字acción");
    shortcut(30);
    shortcut(46);
    assert_eq!(
        clipboard_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        "abcñ字acción"
    );
    let click = |point| {
        server.input(Input::Pointer(Some(point)));
        for pressed in [true, false] {
            server.input(Input::Button { button: 1, pressed });
        }
    };
    // A delayed composition from the previous ordinary field must never
    // reach a password input on the same Wayland surface.
    click([45., 292.]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let secure = loop {
        if let Some(spec) = ime_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("password text-input purpose")
            && spec.secure
        {
            break spec;
        }
    };
    assert_ne!(secure.generation, generation);
    server.input(Input::Ime {
        generation,
        input: ImeInput::Commit("stale".into()),
    });
    server.input(Input::Ime {
        generation: secure.generation,
        input: ImeInput::Commit("x".into()),
    });
    for pressed in [true, false] {
        server.input(Input::Key { code: 30, pressed });
    }
    // The key release is ordered after both rejected external commits.
    assert_title("password-keyup-1");
    click([25., 15.]);
    let point = popup_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("visible GTK popover");
    click(point);
    assert_title("popup-click");
    server.set_visible(false);
    server.set_visible(true);
    until(640, 480, [32, 80, 32]);
    server.resize([360, 240], 1.5);
    until(540, 360, [32, 80, 32]);

    // Exercise the credited transport with the real native compositor. Hold
    // two frames across viewport epochs; a superseded epoch must not free credit.
    let next_credited = || {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let frame = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("credited private frame")
                .expect("private compositor");
            if frame.0 != 0 {
                break frame;
            }
        }
    };
    server.frame_generation(1);
    let first = next_credited();
    assert_eq!(first.0, 1);
    server.frame_generation(2);
    // Native GTK may already have produced a second frame in generation 1.
    // Either epoch must consume the remaining slot.
    let second = next_credited();
    assert!(matches!(second.0, 1 | 2));
    assert!(second.1 > first.1);
    server.frame_generation(3);
    server.frame_release(first.0 + 100, first.1);
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(250)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));

    // No page update is requested here. Returning a valid old credit must
    // publish the latest pending canvas even if GTK is otherwise idle.
    server.frame_release(first.0, first.1);
    let third = next_credited();
    assert_eq!(third.0, 3);
    assert!(third.1 > second.1);
    assert_eq!((third.2, third.3, third.4), (540, 360, [32, 80, 32]));
    server.frame_release(second.0, second.1);
    server.frame_release(third.0, third.1);
}
#[test]
#[ignore = "child process entry point for the private WebKit test"]
fn webkit_fixture_process() {
    let Some(marker) = std::env::var_os(CHILD) else {
        return;
    };
    use webkit6::{NetworkSession, WebView, glib, gtk, prelude::*};
    gtk::init().unwrap();
    let w = gtk::Window::builder()
        .decorated(false)
        .default_width(640)
        .default_height(480)
        .build();
    let view = WebView::builder()
        .network_session(&NetworkSession::new_ephemeral())
        .build();
    let popup_marker = marker.clone();
    view.connect_title_notify(move |view| {
        if let Some(s) = view.title()
            && !s.is_empty()
        {
            let _: io::Result<()> = fs::write(Path::new(&marker), s.as_bytes());
        }
    });
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&view));
    let menu = gtk::MenuButton::builder()
        .label("Menu")
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .build();
    let popover = gtk::Popover::new();
    let row = gtk::Button::builder()
        .width_request(100)
        .height_request(32)
        .build();
    row.set_widget_name("popup-fixture");
    let provider = gtk::CssProvider::new();
    provider
        .load_from_data("#popup-fixture { background-image: none; background-color: #ff00ff; }");
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(&w),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let weak = popover.downgrade();
    row.connect_clicked(move |_| {
        fs::write(Path::new(&popup_marker), "popup-click").unwrap();
        if let Some(p) = weak.upgrade() {
            p.popdown();
        }
    });
    popover.set_child(Some(&row));
    menu.set_popover(Some(&popover));
    overlay.add_overlay(&menu);
    w.set_child(Some(&overlay));
    view.load_html(r##"<!doctype html><meta charset=utf-8><style>html,body{background:#182030}input{position:absolute;left:80px;top:130px;width:300px;height:40px}</style><input onfocus="document.title='editable-ready'" oninput="document.documentElement.style.background='#205020';document.body.style.background='#205020';document.title=this.value"><input type="password" style="left:10px;top:275px;width:120px;height:30px" onkeyup="document.title='password-keyup-'+this.value.length">"##,None);
    w.present();
    glib::MainLoop::new(None, false).run();
}
