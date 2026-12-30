//! A physical context-menu selection publishes only a URL, without loading it.
use super::*;
use radiance_desktop::{i18n::Language, theme::Appearance};

#[test]
#[ignore = "private GTK WebKit and a loopback server"]
fn direct_link_context_menu_does_not_send_request() {
    if isolated("direct_download::direct_link_context_menu_does_not_send_request") {
        return;
    }
    let root = glib::mkdtemp(std::env::temp_dir().join("radiance-direct-menu-XXXXXX")).unwrap();
    filter_fixture::fresh_filter_cache(&root);
    let fixture = Fixture::new();
    let direct_url = fixture
        .file_url
        .replace("signature=fixture", "signature=direct-fixture");
    let (text_scale, size, capture_name) =
        match std::env::var("RADIANCE_DIRECT_MENU_SCALE").as_deref() {
            Ok("200") => (2., [1440, 1200], "direct-menu-200"),
            Ok("100") | Err(std::env::VarError::NotPresent) => (1., [1110, 720], "direct-menu-100"),
            _ => panic!("invalid direct menu capture scale"),
        };
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.DirectDownloadSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: Some(ipc::path_bytes(&root)),
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale,
        size,
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("local landing document", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let web = active_web(&host).unwrap();
    javascript(
        &web,
        &format!(
            "const a = document.getElementById('handoff'); a.href = '{}'; 'ready'",
            direct_url
        ),
    );
    let point = || {
        let local: [f32; 2] = serde_json::from_str(&javascript(
            &web,
            "(()=>{const r=document.getElementById('handoff').getBoundingClientRect();return JSON.stringify([r.x+r.width/2,r.y+r.height/2])})()",
        ))
        .unwrap();
        let bounds = web.compute_bounds(&host.window).unwrap();
        [bounds.x() + local[0], bounds.y() + local[1]]
    };
    let settle = || {
        let started = Instant::now();
        wait_for("menu input settles", || {
            started.elapsed() >= Duration::from_millis(250)
        });
    };
    let click = |position: [f32; 2], button: u16| {
        host.command(HostCommand::Input(BrowserInput::Pointer(Some(position))));
        settle();
        for pressed in [true, false] {
            host.command(HostCommand::Input(BrowserInput::Button { button, pressed }));
        }
    };
    let normal_navigation = || {
        javascript(
            &web,
            "document.getElementById('handoff').href='/profile-upload'; 'ready'",
        );
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused pane for ordinary link", || host.window.is_active());
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([5., 150.]))));
        settle();
        click(point(), 1);
        wait_for("ordinary link navigates to local document", || {
            !web.is_loading() && web.title().as_deref() == Some("Profile upload fixture")
        });
        web.go_back();
        wait_for("ordinary navigation returns to landing page", || {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        });
        javascript(
            &web,
            &format!(
                "document.getElementById('handoff').href='{}'; 'ready'",
                direct_url
            ),
        );
    };
    // Establish a normal physical navigation before showing any context menu.
    normal_navigation();
    assert!(sink.direct_download_intents().is_empty());
    assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 0);

    let menu_item = || {
        let mut widgets = Vec::new();
        descendants(web.upcast_ref(), &mut widgets);
        let expected = Language::Spanish
            .catalog()
            .browser_ui_download_link_radiance
            .as_ref();
        widgets.into_iter().find_map(|w| {
            let label = w.downcast::<gtk::Label>().ok()?;
            if !label.is_mapped() || label.text() != expected {
                return None;
            }
            let mut parent = label.parent();
            while let Some(widget) = parent {
                if let Ok(popover) = widget.clone().downcast::<gtk::PopoverMenu>()
                    && popover.is_mapped()
                {
                    return Some((popover, label));
                }
                parent = widget.parent();
            }
            None
        })
    };
    // Hold an old GAction only in the fixture, to prove that even if GTK
    // retains it after concealment or focus loss it cannot emit an intent.
    let observed = Rc::new(RefCell::new(None::<gio::Action>));
    let observer = web.connect_context_menu({
        let observed = Rc::clone(&observed);
        move |_, menu, _| {
            observed.replace(menu.items().iter().find_map(|item| {
                item.gaction()
                    .filter(|action| action.name() == "radiance-direct-download")
            }));
            false
        }
    });
    let open = || {
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused native pane", || host.window.is_active());
        click(point(), 3);
        wait_for("mapped native action", || menu_item().is_some());
        settle();
        menu_item().unwrap()
    };
    let (menu, _) = open();
    assert!(sink.direct_download_intents().is_empty());
    assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 0);
    menu.popdown();
    wait_for("cancelled native action", || !menu.is_mapped());
    settle();
    assert!(sink.direct_download_intents().is_empty());
    assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 0);
    drop(menu);
    observed.borrow_mut().take();

    for conceal in [true, false] {
        let (menu, _) = open();
        let old = observed
            .borrow_mut()
            .take()
            .expect("test action from real menu");
        if conceal {
            host.command(HostCommand::Conceal);
            assert!(web.is_mapped(), "concealment retains the native surface");
            host.command(HostCommand::Present);
        } else {
            host.command(HostCommand::Input(BrowserInput::Focus(false)));
        }
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        settle();
        old.activate(None);
        settle();
        assert!(
            sink.direct_download_intents().is_empty(),
            "stale menu action was accepted"
        );
        assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 0);
        if menu.is_mapped() {
            menu.popdown();
            wait_for("stale native menu dismissed", || !menu.is_mapped());
            settle();
        }
    }

    let (menu, label) = open();
    let popup = menu
        .surface()
        .unwrap()
        .downcast::<gtk::gdk::Popup>()
        .unwrap();
    let bounds = label.compute_bounds(&menu).unwrap();
    if std::env::var_os("RADIANCE_GTK_SMOKE_SNAPSHOT").is_some() {
        // The actual custom-action label is mapped in a separate native popup.
        // Reject stale pre-menu frames by checking its foreground/background
        // pixels in the composited image instead of merely saving the page.
        let left = (popup.position_x() as f32 + bounds.x()).floor().max(0.) as usize;
        let top = (popup.position_y() as f32 + bounds.y()).floor().max(0.) as usize;
        let right = (left as f32 + bounds.width()).ceil() as usize;
        let bottom = (top as f32 + bounds.height()).ceil() as usize;
        capture_when(&host, capture_name, |frame| {
            if right > frame.width as usize || bottom > frame.height as usize {
                return false;
            }
            let mut dark = 0;
            let mut light = 0;
            for y in top..bottom {
                for x in left..right {
                    let offset = (y * frame.width as usize + x) * 4;
                    let rgb = &frame.rgba[offset..offset + 3];
                    dark += usize::from(rgb.iter().all(|c| *c < 100));
                    light += usize::from(rgb.iter().all(|c| *c > 150));
                }
            }
            dark > (right - left) * (bottom - top) / 4 && light > 10
        });
    }
    click(
        [
            popup.position_x() as f32 + bounds.x() + bounds.width() / 2.,
            popup.position_y() as f32 + bounds.y() + bounds.height() / 2.,
        ],
        1,
    );
    wait_for("explicit link selected", || {
        sink.direct_download_intents().len() == 1
    });
    assert_eq!(sink.direct_download_intents()[0].url, direct_url);
    assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 0);
    assert_eq!(sink.offered_download_count(), 0);
    assert_eq!(web.uri().as_deref(), Some(fixture.url.as_str()));
    wait_for("menu dismissed after activation", || !menu.is_mapped());
    settle();
    assert_eq!(sink.direct_download_intents().len(), 1);

    // The real manager temporarily covers the native pane with its form.
    // Reproduce the Focus(false)/Configure(blocked)/uncover transition before
    // verifying subsequent ordinary browsing, not a click behind a modal.
    host.command(HostCommand::Input(BrowserInput::Focus(false)));
    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    settle();
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    settle();
    normal_navigation();
    assert_eq!(sink.direct_download_intents().len(), 1);
    assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 0);

    // A normal click on the download link belongs to WebKit, rather than
    // the new action. This public endpoint is independent of cookies.
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("native pane focused after menu dismissal", || {
        host.window.is_active()
    });
    host.command(HostCommand::Input(BrowserInput::Pointer(Some([5., 150.]))));
    settle();
    click(point(), 1);
    wait_for("ordinary link reached loopback server", || {
        fixture.file_requests.load(Ordering::SeqCst) == 1
    });
    wait_for("ordinary native download offered", || {
        sink.offered_download_count() == 1
    });
    assert_eq!(fixture.file_requests.load(Ordering::SeqCst), 1);
    assert_eq!(sink.direct_download_intents().len(), 1);
    web.disconnect(observer);
    observed.borrow_mut().take();
    drop(label);
    drop(popup);
    drop(menu);
    drop(web);
    host.retire();
    wait_for("native host drained", || sink.drained());
    wait_for("native children exited", || webkit_children().is_empty());
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}
