//! Persistent native tabs must share a session without depending on a live page.
use super::*;
use radiance_browser::{ProfileCatalog, ProfileDraft, ProfileMode, ProfileStore};
use std::path::PathBuf;

pub(super) fn persistent_fixture() -> (PathBuf, ProfileStore, ProfileCatalog, u64) {
    let root = glib::mkdtemp(std::env::temp_dir().join("radiance-profile-retry-XXXXXX")).unwrap();
    let store = ProfileStore::new(&root);
    let before = store.load().unwrap();
    let mut profiles = ProfileCatalog::default();
    let id = profiles
        .upsert(
            None,
            ProfileDraft {
                name: "Test".into(),
                mode: ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(profiles.set_default(Some(id)));
    store.replace(&before, &profiles).unwrap();
    // A fresh local snapshot keeps the test independent of subscription servers.
    let cache = root.join("browser-filters");
    std::fs::create_dir(&cache).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let lists: Vec<_> = [
        "EasyList",
        "EasyPrivacy",
        "EasyList Spanish",
        "uBlock filters",
        "uBlock filters – Badware risks",
        "uBlock filters – Privacy",
        "uBlock filters – Unbreak",
        "uBlock filters – Quick fixes",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, title)| {
        let mut body = if i < 3 {
            "[Adblock Plus 2.0]
"
            .to_owned()
        } else {
            String::new()
        };
        body += &format!(
            "! Title: {title}
"
        );
        for n in 0..110 {
            body += &format!(
                "||blocked-{i}-{n}.fixture.test^
"
            );
        }
        serde_json::json!({"body":body, "etag":null,"modified":null,"checked_at":now})
    })
    .collect();
    std::fs::write(
        cache.join("subscriptions-v1.json"),
        serde_json::to_vec(&lists).unwrap(),
    )
    .unwrap();
    (root, store, profiles, id)
}

fn chooser(host: &Rc<Host>, sink: &EventSink, web: &WebView, previous: u64) -> u64 {
    eprintln!("Profile release: opening chooser after request {previous}");
    // Use the same actual HTML file input and native pointer path as the
    // standalone upload smoke test, not a fixed coordinate on a mutated page.
    wait_for("mapped encrypted upload page", || {
        web.is_mapped()
            && !web.is_loading()
            && web.title().as_deref() == Some("Profile upload fixture")
    });
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("focused encrypted upload page", || host.window.is_active());
    // The load-finished signal can precede native allocation and the
    // first WebKit frame, especially when a shared session gets a new view.
    let deadline = Instant::now() + Duration::from_secs(8);
    let rect = loop {
        let location = javascript(
            web,
            r#"(() => {const e=document.getElementById('single');const r=e.getBoundingClientRect();const s=getComputedStyle(e); return JSON.stringify({rect:[r.x,r.y,r.width,r.height],display:s.display,visibility:s.visibility,viewport:[innerWidth,innerHeight],body:document.body.getBoundingClientRect().toJSON()});})()"#,
        );
        let geometry: serde_json::Value = serde_json::from_str(&location).unwrap();
        let rect: [f32; 4] = serde_json::from_value(geometry["rect"].clone()).unwrap();
        if rect[2] > 30.
            && rect[3] > 0.
            && geometry["display"] == "block"
            && geometry["visibility"] == "visible"
        {
            eprintln!("Profile release: synthetic input geometry {location}");
            break rect;
        }
        assert!(
            Instant::now() < deadline,
            "synthetic file input has no layout: {location}; GTK mapped={}, visible={}, active={}, bounds={:?}",
            web.is_mapped(),
            web.is_visible(),
            active_web(host).as_ref() == Some(web),
            web.compute_bounds(&host.window)
        );
        host.panel.widget().queue_draw();
        web.queue_draw();
        let next = Instant::now() + Duration::from_millis(100);
        wait_for("allow reopened native layout", || Instant::now() >= next);
    };
    let offset = [rect[0] + 30., rect[1] + rect[3] / 2.];
    capture_when(
        host,
        if previous == 0 {
            "persistent-upload-first"
        } else {
            "persistent-upload-reopened"
        },
        |frame| {
            let Some(bounds) = web.compute_bounds(&host.window) else {
                return false;
            };
            let x = (bounds.x() + bounds.width() / 2.) as usize;
            let y = (bounds.y() + bounds.height() / 2.) as usize;
            x < frame.width as usize
                && y < frame.height as usize
                && frame
                    .rgba
                    .get((y * frame.width as usize + x) * 4..(y * frame.width as usize + x) * 4 + 3)
                    == Some(&[237, 243, 246])
        },
    );
    let bounds = web.compute_bounds(&host.window).unwrap();
    let point = [bounds.x() + offset[0], bounds.y() + offset[1]];
    eprintln!("Profile release: chooser click at {point:?}, page bounds {bounds:?}");
    host.command(HostCommand::Input(BrowserInput::Pointer(Some(point))));
    let moved = Instant::now();
    wait_for("pointer reached encrypted upload page", || {
        moved.elapsed() >= Duration::from_millis(100)
    });
    for pressed in [true, false] {
        host.command(HostCommand::Input(BrowserInput::Button {
            button: 1,
            pressed,
        }));
    }
    wait_for("native upload chooser on encrypted profile", || {
        sink.offered_upload().is_some_and(|(id, _)| id > previous)
    });
    let id = sink.offered_upload().unwrap().0;
    eprintln!("Profile release: chooser {id} opened");
    id
}

pub(super) fn exercise_parallel(host: &Rc<Host>, sink: &EventSink, fixture: &Fixture) {
    let web = active_web(host).unwrap();
    let session = web.network_session().unwrap().downgrade();
    javascript(
        &web,
        "localStorage.fixture = 'retained'; navigator.serviceWorker.register('/profile-worker.js').then(() => navigator.serviceWorker.ready).then(() => window.workerReady = true); 'started'",
    );
    wait_for("service worker registered in persistent storage", || {
        javascript(&web, "String(window.workerReady === true)") == "true"
    });
    eprintln!("Profile release: service worker active");
    drop(web);

    let add = button(host, "radiance-browser-add-tab");
    add.emit_clicked();
    let closer = || {
        named(host, "radiance-browser-close-tab")[0]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
    };
    closer().emit_clicked();
    assert!(active_web(host).is_none());
    let start = Instant::now();
    wait_for("blank tab keeps its named session", || {
        start.elapsed() >= Duration::from_millis(2250)
    });
    assert!(session.upgrade().is_some());
    let visit = || {
        let entry = named(host, "radiance-browser-new-tab-address")
            .into_iter()
            .find(WidgetExt::is_mapped)
            .unwrap()
            .downcast::<gtk::Entry>()
            .unwrap();
        entry.set_text(&fixture.url);
        entry.emit_activate();
    };
    visit();
    add.emit_clicked();
    visit();
    wait_for("both parallel tabs reach the same local page", || {
        let pages = named(host, "radiance-browser-webview");
        pages.len() == 2
            && pages.into_iter().all(|w| {
                let web = w.downcast::<WebView>().unwrap();
                !web.is_loading()
                    && web.title().as_deref() == Some("Radiance Wayland fixture")
                    && web.network_session() == session.upgrade()
            })
    });
    let web = active_web(host).unwrap();
    assert_eq!(javascript(&web, "localStorage.fixture"), "retained");
    eprintln!("Profile release: parallel same-profile tabs loaded and shared storage verified");
    drop(web);
    host.retire();
    wait_for("worker profile drains", || sink.drained());
    eprintln!("Profile release: Service Worker host reported Drained");
}

#[test]
#[ignore = "requires a private GTK display and encrypted profile"]
fn native_persistent_upload_chooser_releases_profile() {
    if isolated("profile_release::native_persistent_upload_chooser_releases_profile") {
        return;
    }
    let fixture = Fixture::new();
    let (sink, _) = EventSink::new();
    let size = [1100, 760];
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.PersistentUploadSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let (root, store, profiles, id) = persistent_fixture();
    let mut config = Config {
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        units: Default::default(),
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        profile_root: Some(ipc::path_bytes(&root)),
        profiles,
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size,
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped persistent upload pane", || host.window.is_mapped());
    let visit = || {
        let entry = named(&host, "radiance-browser-new-tab-address")
            .into_iter()
            .find(WidgetExt::is_mapped)
            .unwrap()
            .downcast::<gtk::Entry>()
            .unwrap();
        entry.set_text(&format!("{}profile-upload", fixture.url));
        entry.emit_activate();
        wait_for("persistent upload input page", || {
            active_web(&host).is_some_and(|w| {
                !w.is_loading() && w.title().as_deref() == Some("Profile upload fixture")
            })
        });
        active_web(&host).unwrap()
    };
    let web = visit();
    assert!(!web.network_session().unwrap().is_ephemeral());
    let first = chooser(&host, &sink, &web, 0);
    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::UploadResult {
        id: first,
        files: bridge::UploadFiles(vec![]),
    });
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    assert_eq!(
        javascript(
            &web,
            "String(document.getElementById('single').files.length)"
        ),
        "0"
    );
    eprintln!("Profile release: first chooser cancelled without files");
    let pending = chooser(&host, &sink, &web, first);
    drop(web);
    eprintln!("Profile release: retiring with chooser {pending} pending");
    host.retire();
    host.command(HostCommand::UploadResult {
        id: pending,
        files: bridge::UploadFiles(vec![]),
    });
    wait_for(
        "native retirement drains after cancelling pending chooser",
        || sink.drained(),
    );
    retire_encrypted_host(&host, &root);
    wait_for("retired upload host released WebKit children", || {
        webkit_children().is_empty()
    });
    let lease = store
        .session(Some(id))
        .expect("profile available after upload retirement");
    drop(lease);
    wait_for(
        "upload profile reopens and closes normally",
        radiance_platform::browser_storage::vaults_drained,
    );
    assert!(
        store
            .delete(&config.profiles, id)
            .unwrap()
            .get(id)
            .is_none()
    );
    eprintln!(
        "Profile release: pending chooser host reported Drained, profile reopened and deleted"
    );
}

// The native viewport is independent of persistent lease retirement. Keep
// this reproducer opt-in and separate from successful profile drain checks.
#[test]
#[ignore = "WebKitGTK 2.54.5 reopened-view viewport diagnostic"]
fn native_reopened_viewport_diagnostic() {
    if isolated("profile_release::native_reopened_viewport_diagnostic") {
        return;
    }
    let fixture = Fixture::new();
    let (sink, _) = EventSink::new();
    let size = [1100, 760];
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.ViewportDiagnostic"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let config = Config {
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        units: Default::default(),
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        profile_root: None,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size,
    };
    let host = Host::new(&application, sink.clone(), config, compositor);
    host.command(HostCommand::Present);
    wait_for("mapped ephemeral viewport pane", || host.window.is_mapped());
    let visit = || {
        let entry = named(&host, "radiance-browser-new-tab-address")
            .into_iter()
            .find(WidgetExt::is_mapped)
            .unwrap()
            .downcast::<gtk::Entry>()
            .unwrap();
        entry.set_text(&format!("{}profile-upload", fixture.url));
        entry.emit_activate();
        wait_for("viewport test input page", || {
            active_web(&host).is_some_and(|w| {
                !w.is_loading() && w.title().as_deref() == Some("Profile upload fixture")
            })
        });
        active_web(&host).unwrap()
    };
    let viewport = |web: &WebView| -> [u32; 2] {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let dimensions = serde_json::from_str::<[u32; 2]>(&javascript(
                web,
                "JSON.stringify([innerWidth,innerHeight])",
            ))
            .unwrap();
            if !dimensions.contains(&0) || Instant::now() >= deadline {
                return dimensions;
            }
            web.queue_draw();
            let delay = Instant::now() + Duration::from_millis(100);
            wait_for("viewport settled", || Instant::now() >= delay);
        }
    };
    let web = visit();
    let initial = viewport(&web);
    drop(web);
    button(&host, "radiance-browser-add-tab").emit_clicked();
    // Control: a second tab while the first remains alive.
    let web = visit();
    let parallel = viewport(&web);
    drop(web);
    named(&host, "radiance-browser-close-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    button(&host, "radiance-browser-add-tab").emit_clicked();
    named(&host, "radiance-browser-close-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    let web = visit();
    let reopened = viewport(&web);
    host.command(HostCommand::Viewport {
        size: [size[0] - 10, size[1]],
        scale: 1.,
        history_search: None,
    });
    wait_for("diagnostic pane resized", || {
        host.window.width() == (size[0] - 10) as i32
    });
    let resized = viewport(&web);
    drop(web);
    host.retire();
    wait_for("diagnostic host drained", || sink.drained());
    eprintln!(
        "Native viewport diagnostic: initial={initial:?}, parallel={parallel:?}, reopened={reopened:?}, resized={resized:?}"
    );
    assert!(
        !initial.contains(&0) && !parallel.contains(&0) && !reopened.contains(&0),
        "native reopened viewport remains zero"
    );
}
