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
    filter_fixture::fresh_filter_cache(&root);
    (root, store, profiles, id)
}

const PARALLEL_TEST: &str =
    "persistent_profile_reopens_after_cancelled_handoff_and_notices_keep_geometry";
const PARALLEL_ROOT: &str = "RADIANCE_PARALLEL_PROFILE_FIXTURE_ROOT";

/// Run the encrypted multi-tab scenario in a separate process. Busy WebKit
/// storage may require its child to exit before the parent can safely unmount.
pub(super) fn parallel_fixture() -> Option<(PathBuf, ProfileStore, ProfileCatalog, u64)> {
    keyring::assert_isolated();
    if std::env::var("RADIANCE_PRIVATE_PANE_TEST").as_deref() == Ok(PARALLEL_TEST) {
        let root = PathBuf::from(std::env::var_os(PARALLEL_ROOT).unwrap());
        assert!(root.starts_with(std::env::temp_dir()));
        assert_eq!(
            std::fs::read(root.join("parallel-fixture")).unwrap(),
            b"synthetic"
        );
        let store = ProfileStore::new(&root);
        let profiles = store.load().unwrap();
        let id = profiles.default_id().unwrap();
        return Some((root, store, profiles, id));
    }

    let (root, store, profiles, id) = persistent_fixture();
    std::fs::write(root.join("parallel-fixture"), b"synthetic").unwrap();
    let socket = DisplaySocket::new().unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    configure_test(&mut cmd, &socket);
    let status = cmd
        .env("RADIANCE_PRIVATE_PANE_TEST", PARALLEL_TEST)
        .env(PARALLEL_ROOT, &root)
        .arg("--exact")
        .arg(format!("host::window::smoke::{PARALLEL_TEST}"))
        .args(["--ignored", "--nocapture"])
        .status()
        .unwrap();
    // Only after the child process exits may the owner recover a busy vault.
    // A claimed clean drain must not rely on recovery to pass this assertion.
    if status.success() {
        match std::fs::read(root.join("retirement-outcome"))
            .unwrap()
            .as_slice()
        {
            b"drained" => (),
            b"fallback" => radiance_platform::browser_storage::recover_stale_vaults(&root).unwrap(),
            _ => panic!("invalid retirement outcome"),
        }
    } else {
        // Even a failing isolated child must not leave a synthetic mount behind.
        radiance_platform::browser_storage::recover_stale_vaults(&root).unwrap();
        panic!("isolated parallel profile test failed: {status}");
    }
    assert_profile_unmounted(&root);
    let radiance_browser::SessionProfile::Persistent(lease) = store
        .session(Some(id))
        .expect("profile available after retirement")
    else {
        panic!("expected persistent encrypted profile");
    };
    assert_eq!(
        std::fs::read(lease.data.join("parallel-fixture")).unwrap(),
        b"retained"
    );
    drop(lease);
    radiance_platform::browser_storage::drain_pending_vaults(Duration::from_secs(10)).unwrap();
    assert_profile_unmounted(&root);
    let remaining = store
        .delete(&profiles, id)
        .expect("retired profile is deletable");
    assert!(remaining.get(id).is_none());
    std::fs::remove_dir_all(root).unwrap();
    None
}

pub(super) fn finish_parallel_retirement(
    host: &Rc<Host>,
    sink: &EventSink,
    root: &std::path::Path,
) {
    host.retire();
    // The test pumps GTK manually instead of running GApplication's main
    // loop. Its quit request is a decision to exit, not a process exit here.
    wait_for("worker profile may exit", || {
        sink.drained() || host.finish_if_drained()
    });
    let outcome: &[u8] = if sink.drained() {
        assert_profile_unmounted(root);
        wait_for("retired host released WebKit children", || {
            webkit_children().is_empty()
        });
        b"drained"
    } else {
        // Do not wait for vaults_drained here: fallback deliberately retains
        // ownership until this process exits. Parent will recover and reopen.
        assert!(host.panel.is_drained());
        b"fallback"
    };
    std::fs::write(root.join("retirement-outcome"), outcome).unwrap();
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

pub(super) fn exercise_parallel(host: &Rc<Host>, fixture: &Fixture) {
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
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        profile_root: Some(ipc::path_bytes(&root)),
        catalog_available: true,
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
    // A selection is recorded only after the native chooser receives a real
    // confirmed regular file. Reading a file in the page still does not prove
    // an HTTP upload; only the selected basename is expected in history.
    let synthetic =
        glib::mkdtemp(std::env::temp_dir().join("radiance-upload-history-XXXXXX")).unwrap();
    let selected = synthetic.join("selected.txt");
    std::fs::write(&selected, b"synthetic chooser bytes").unwrap();
    let accepted = chooser(&host, &sink, &web, first);
    host.command(HostCommand::UploadResult {
        id: accepted,
        files: bridge::UploadFiles(vec![selected.to_str().unwrap().to_owned()]),
    });
    wait_for("persistent chooser accepts synthetic file", || {
        javascript(
            &web,
            "String(document.getElementById('single').files[0]?.name)",
        ) == "selected.txt"
    });
    javascript(&web, "document.getElementById('single').value = ''; ''");
    let second_file = synthetic.join("second.txt");
    std::fs::write(&second_file, b"second synthetic selection").unwrap();
    let second = chooser(&host, &sink, &web, accepted);
    host.command(HostCommand::UploadResult {
        id: second,
        files: bridge::UploadFiles(vec![second_file.to_str().unwrap().to_owned()]),
    });
    wait_for("second selection was accepted", || {
        javascript(
            &web,
            "String(document.getElementById('single').files[0]?.name)",
        ) == "second.txt"
    });
    javascript(&web, "document.getElementById('single').value = ''; ''");
    let cancel = chooser(&host, &sink, &web, second);
    host.command(HostCommand::UploadResult {
        id: cancel,
        files: bridge::UploadFiles(vec![]),
    });
    // A failed catalog refresh is not profile deletion. Keep the mounted
    // WebView, its real session and the original upload result while stale.
    let mut stale = config.clone();
    stale.catalog_available = false;
    stale.profile_root = None;
    stale.profiles = ProfileCatalog::default();
    host.command(HostCommand::Configure(Box::new(stale.clone())));
    wait_for("existing persistent view survives stale catalog", || {
        active_web(&host).is_some_and(|active| active == web && active.is_mapped())
    });
    assert!(!web.network_session().unwrap().is_ephemeral());
    assert_eq!(
        javascript(
            &web,
            "String(document.getElementById('single').files.length)"
        ),
        "0"
    );
    let count = named(&host, "radiance-browser-select-tab").len();
    button(&host, "radiance-browser-add-tab").emit_clicked();
    assert_eq!(named(&host, "radiance-browser-select-tab").len(), count);
    host.command(HostCommand::Configure(Box::new(config.clone())));
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("new blank tab before stale refresh", || {
        named(&host, "radiance-browser-select-tab").len() == count + 1
            && active_web(&host).is_none()
    });
    host.command(HostCommand::Configure(Box::new(stale)));
    let blank = named(&host, "radiance-browser-new-tab-address")
        .into_iter()
        .find(WidgetExt::is_mapped)
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
    blank.set_text(&fixture.url);
    blank.emit_activate();
    let status = named(&host, "radiance-browser-status")[0]
        .clone()
        .downcast::<gtk::Label>()
        .unwrap();
    wait_for("stale catalog rejects new view", || {
        status.text().as_str()
            == config
                .language
                .catalog()
                .browser_ui_profile_unavailable
                .as_ref()
    });
    assert_eq!(named(&host, "radiance-browser-webview").len(), 1);
    named(&host, "radiance-browser-select-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    wait_for("existing named page selectable while stale", || {
        active_web(&host).is_some_and(|active| active == web)
    });
    host.command(HostCommand::Configure(Box::new(config.clone())));
    named(&host, "radiance-browser-close-tab")[1]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    assert_eq!(named(&host, "radiance-browser-select-tab").len(), count);
    eprintln!("Profile release: stale catalog retained original session and blocked new views");
    let pending = chooser(&host, &sink, &web, cancel);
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
    let history = store
        .upload_selections(id)
        .expect("read encrypted selection history");
    assert_eq!(
        history
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["selected.txt", "second.txt"],
    );
    assert!(history.iter().all(|row| row.selected_at > 0));
    wait_for(
        "history read released vault",
        radiance_platform::browser_storage::vaults_drained,
    );
    store.clear_upload_selections(id).unwrap();
    assert!(
        selected.exists(),
        "clearing history must not delete the local file"
    );
    wait_for(
        "history clear released vault",
        radiance_platform::browser_storage::vaults_drained,
    );
    assert!(store.upload_selections(id).unwrap().is_empty());
    wait_for(
        "empty history read released vault",
        radiance_platform::browser_storage::vaults_drained,
    );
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
    std::fs::remove_file(selected).unwrap();
    std::fs::remove_file(second_file).unwrap();
    std::fs::remove_dir(synthetic).unwrap();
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
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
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
