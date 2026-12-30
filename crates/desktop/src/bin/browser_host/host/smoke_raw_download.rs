//! Non-renderable top-level responses without an attachment header.
use super::*;

#[test]
#[ignore = "requires private GTK WebKit and a loopback server"]
fn raw_octet_stream_link_offers_download_without_attachment_header() {
    if isolated("raw_download::raw_octet_stream_link_offers_download_without_attachment_header") {
        return;
    }
    let fixture = Fixture::new();
    let landing = format!("{}raw-download-page", fixture.url);
    let (sink, _) = EventSink::new();
    let size = [1100, 760];
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.RawDownloadSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let host = Host::new(
        &application,
        sink.clone(),
        Config {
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
        },
        compositor,
    );
    host.command(HostCommand::Present);
    wait_for("mapped raw download pane", || host.window.is_mapped());
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&landing);
    entry.emit_activate();
    wait_for(
        "renderable landing document and embedded unsupported response",
        || {
            active_web(&host).is_some_and(|w| {
                !w.is_loading() && w.title().as_deref() == Some("Raw binary download fixture")
            }) && fixture.raw_subframe_requests.load(Ordering::SeqCst) > 0
        },
    );
    assert_eq!(
        sink.offered_download_count(),
        0,
        "embedded response must not become a download"
    );
    let web = active_web(&host).unwrap();
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("focused raw download pane", || host.window.is_active());
    let mut center = None;
    wait_for("visible download link in WebKit viewport", || {
        let value = javascript(
            &web,
            r#"(() => { const e=document.getElementById('raw-download');const r=e.getBoundingClientRect(); const x=r.x+r.width/2,y=r.y+r.height/2; return JSON.stringify(r.width>0 && r.height>0 && document.elementFromPoint(x,y)===e ? [x,y] : null); })()"#,
        );
        center = serde_json::from_str::<Option<[f32; 2]>>(&value).unwrap();
        center.is_some()
    });
    capture(&host, "raw-download-link");
    let center = center.unwrap();
    let bounds = web.compute_bounds(&host.window).unwrap();
    host.command(HostCommand::Input(BrowserInput::Pointer(Some([
        bounds.x() + center[0],
        bounds.y() + center[1],
    ]))));
    let moved = Instant::now();
    wait_for("pointer reached link", || {
        moved.elapsed() >= Duration::from_millis(100)
    });
    for pressed in [true, false] {
        host.command(HostCommand::Input(BrowserInput::Button {
            button: 1,
            pressed,
        }));
    }
    wait_for("binary response offered to download manager", || {
        sink.offered_download().is_some()
    });
    let offer = sink.offered_download().unwrap();
    assert_eq!(offer.url, format!("{}raw-sdk.tar.bz2", fixture.url));
    assert_eq!(offer.suggested, "raw-sdk.tar.bz2");
    assert_eq!(offer.origin.as_ref().unwrap().page, landing);
    assert_eq!(offer.referer.as_deref(), Some(landing.as_str()));
    assert_eq!(sink.offered_download_count(), 1);
    wait_for("native transfer cancelled after handoff", || {
        !radiance_browser::Browser::has_active_downloads()
    });
    // Keep a native view alive past the tab that owned it, as a pending
    // response can. A fresh binary response must not start a detached transfer.
    button(&host, "radiance-browser-add-tab").emit_clicked();
    named(&host, "radiance-browser-close-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    assert!(web.parent().is_none());
    let started = Rc::new(Cell::new(false));
    let seen = started.clone();
    let session = web.network_session().unwrap();
    let on_download = session.connect_download_started(move |_, _| seen.set(true));
    let denied = host.panel.detached_navigation_denials_for_test();
    let before = fixture.raw_main_requests.load(Ordering::SeqCst);
    assert_eq!(before, 1, "original binary offer sent one request");
    web.load_uri(&format!("{}raw-sdk.tar.bz2", fixture.url));
    // A rejected NavigationAction never reaches the loading lifecycle or
    // emits Finished. Observe the stale-owner policy directly instead.
    wait_for("detached navigation denied before request", || {
        host.panel.detached_navigation_denials_for_test() > denied
    });
    // Dispatch any already queued WebKit/session notifications after denial.
    let settled = Instant::now();
    wait_for("queued detached events settled", || {
        settled.elapsed() >= Duration::from_millis(250)
    });
    assert_eq!(
        fixture.raw_main_requests.load(Ordering::SeqCst),
        before,
        "closed tab must not send a new HTTP request"
    );
    assert!(!started.get(), "closed tab started a native transfer");
    assert_eq!(sink.offered_download_count(), 1);
    session.disconnect(on_download);
    drop(session);
    drop(web);
    host.retire();
    wait_for("retired raw download host drained", || sink.drained());
    wait_for("raw download helper exits", || webkit_children().is_empty());
}
