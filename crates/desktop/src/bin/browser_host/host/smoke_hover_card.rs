// Native hover-card test using the isolated browser compositor.
use super::*;

#[test]
#[ignore = "requires a private GTK display and native pointer input"]
fn tab_hover_card_shows_domain_and_shared_memory_without_restoring_pin() {
    const NAME: &str =
        "hover_card::tab_hover_card_shows_domain_and_shared_memory_without_restoring_pin";
    if isolated(NAME) {
        return;
    }
    use radiance_browser::{PinnedPage, PinnedStore, ProfileMode, gtk::gdk};
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [950, 690]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.HoverCardSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let fixture = Fixture::new();
    let address = format!("{}?signature=synthetic-secret", fixture.url);
    let root = glib::mkdtemp(std::env::temp_dir().join("radiance-hover-card-XXXXXX")).unwrap();
    PinnedStore::new(&root)
        .insert(PinnedPage {
            profile: None,
            mode: ProfileMode::Ephemeral,
            url: address,
            title: "A complete pinned fixture title".into(),
            icon: None,
        })
        .unwrap();

    // Local, freshly checked filter lists; the native test never contacts
    // subscription servers.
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
            "[Adblock Plus 2.0]\n".to_owned()
        } else {
            String::new()
        };
        body += &format!("! Title: {title}\n");
        for n in 0..110 {
            body += &format!("||blocked-hover-{i}-{n}.fixture.test^\n");
        }
        serde_json::json!({"body":body,"etag":null,"modified":null,"checked_at":now})
    })
    .collect();
    std::fs::write(
        cache.join("subscriptions-v1.json"),
        serde_json::to_vec(&lists).unwrap(),
    )
    .unwrap();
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
        text_scale: 1.,
        size: [950, 690],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("blank tab plus dormant pin", || {
        named(&host, "radiance-browser-tab").len() == 2
            && named(&host, "radiance-browser-select-tab")[0].width() > 0
    });
    // Host starts with compact chrome until its mapped width is available.
    // Wait for regular insets before taking the first geometry baseline.
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let hover_widget = |name: &str| {
        gtk::Window::list_toplevels()
            .into_iter()
            .find_map(|window| {
                let mut widgets = Vec::new();
                descendants(&window, &mut widgets);
                widgets
                    .into_iter()
                    .find(|w| w.widget_name() == name && w.is_mapped())
            })
    };
    let hover_text = |name: &str| {
        hover_widget(name)
            .and_then(|w| w.downcast::<gtk::Label>().ok())
            .map(|label| label.text().to_string())
    };
    let hide = || {
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([6., 200.]))));
        wait_for("tooltip dismissed on pointer leave", || {
            hover_widget("radiance-browser-tab-hover-card").is_none()
        });
    };
    let hover_tab = |index: usize| {
        let settled = Instant::now();
        wait_for("tab allocation settled before hover", || {
            settled.elapsed() >= Duration::from_millis(150)
        });
        let before: Vec<_> = named(&host, "radiance-browser-tab")
            .iter()
            .map(|tab| tab.compute_bounds(&host.window).unwrap())
            .collect();
        let tab = named(&host, "radiance-browser-select-tab")[index].clone();
        let bounds = tab.compute_bounds(&host.window).unwrap();
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused pane", || host.window.is_active());
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([
            bounds.x() + bounds.width() / 2.,
            bounds.y() + bounds.height() / 2.,
        ]))));
        wait_for("native hover card mapped", || {
            hover_widget("radiance-browser-tab-hover-card").is_some()
        });
        let after: Vec<_> = named(&host, "radiance-browser-tab")
            .iter()
            .map(|tab| tab.compute_bounds(&host.window).unwrap())
            .collect();
        assert_eq!(before, after, "hover must not alter tab-strip geometry");
    };
    let popup_bounds = || {
        let card = hover_widget("radiance-browser-tab-hover-card")?;
        let native = card.native()?;
        let surface = native.surface()?.downcast::<gdk::Popup>().ok()?;
        Some((
            surface.position_x(),
            surface.position_y(),
            surface.width(),
            surface.height(),
        ))
    };
    let check_anchor = |index: usize, scale: f32, right_clamped: bool| {
        let tab = named(&host, "radiance-browser-tab")[index].clone();
        let bounds = tab.compute_bounds(&host.window).unwrap();
        let gap = (6. * scale).round() as i32;
        if let Some(actual) = popup_bounds() {
            eprintln!(
                "hover anchor: tab={bounds:?}, popup={actual:?}, gap={gap}, right-clamped={right_clamped}"
            );
        }
        wait_for("popup aligned under its tab", || {
            let Some((x, y, width, _)) = popup_bounds() else {
                return false;
            };
            let tab_left = bounds.x().round() as i32;
            let expected_x = tab_left.clamp(gap, (host.window.width() - gap - width).max(gap));
            let expected_y = (bounds.y() + bounds.height()).round() as i32 + gap;
            if right_clamped && expected_x >= tab_left - 3 {
                return false;
            }
            (x - expected_x).abs() <= 3 && (y - expected_y).abs() <= 3
        });
    };
    let capture_popup = |name: &str, ink: [u8; 3]| {
        // A label can have updated before the compositor renders its new
        // glyphs. Allow the asynchronous sample update and native frame to
        // settle. Keep the latest frame in the sink; draining it would make
        // a steady scene depend on a second identical compositor frame.
        let started = Instant::now();
        wait_for("hover card frame settled", || {
            started.elapsed() >= Duration::from_millis(200)
        });
        if let Some(card) = hover_widget("radiance-browser-tab-hover-card") {
            card.queue_draw();
        }
        capture_when(&host, name, |frame| {
            let Some(card) = hover_widget("radiance-browser-tab-hover-card") else {
                return false;
            };
            let Some(native) = card.native() else {
                return false;
            };
            let Some(surface) = native
                .surface()
                .and_then(|s| s.downcast::<gdk::Popup>().ok())
            else {
                return false;
            };
            let widget = native.upcast::<gtk::Widget>();
            let Some(bounds) = card.compute_bounds(&widget) else {
                return false;
            };
            // Sample the panel's upper padding, away from text and the hatch.
            let x = (surface.position_x() as f32 + bounds.x() + bounds.width() / 2.).round() as i32;
            let y = (surface.position_y() as f32 + bounds.y() + 3.).round() as i32;
            if x < 0 || y < 0 || x >= frame.width as i32 || y >= frame.height as i32 {
                return false;
            }
            let offset = (y as usize * frame.width as usize + x as usize) * 4;
            frame.rgba.get(offset..offset + 3) == Some(ink.as_slice())
        });
    };

    // Exercise real pointer timing, not just the GTK widget state. A rapid
    // initial sweep must never map a popup, but a visible card enables fast
    // transfers across the strip and brief excursions outside it.
    let point_at = |index: usize| {
        let tab = named(&host, "radiance-browser-select-tab")[index].clone();
        let bounds = tab.compute_bounds(&host.window).unwrap();
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([
            bounds.x() + bounds.width() / 2.,
            bounds.y() + bounds.height() / 2.,
        ]))));
    };
    let no_card_for = |duration: Duration| {
        let start = Instant::now();
        wait_for("no premature hover card", || {
            assert!(hover_widget("radiance-browser-tab-hover-card").is_none());
            start.elapsed() >= duration
        });
    };
    let fast_card = |index: usize, expected: &str| {
        let start = Instant::now();
        point_at(index);
        wait_for("fast hover transfer with correct content", || {
            let actual = hover_text("radiance-browser-tab-hover-title");
            assert!(
                start.elapsed() < Duration::from_millis(350),
                "hover transfer was not fast: {actual:?}"
            );
            actual.as_deref() == Some(expected)
        });
        eprintln!("hover transfer took {:?}", start.elapsed());
    };
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("focused timing fixture", || host.window.is_active());
    hide();
    no_card_for(Duration::from_millis(350));
    point_at(0);
    no_card_for(Duration::from_millis(100));
    point_at(1);
    no_card_for(Duration::from_millis(100));
    point_at(0);
    no_card_for(Duration::from_millis(100));
    hide();
    no_card_for(Duration::from_millis(500));
    let initial = Instant::now();
    point_at(0);
    no_card_for(Duration::from_millis(300));
    wait_for("first deliberate hover", || {
        hover_text("radiance-browser-tab-hover-title").as_deref()
            == Some("A complete pinned fixture title")
    });
    assert!(initial.elapsed() >= Duration::from_millis(400));
    eprintln!("first deliberate hover took {:?}", initial.elapsed());
    fast_card(1, "Nueva pestaña");
    fast_card(0, "A complete pinned fixture title");
    hide();
    no_card_for(Duration::from_millis(100));
    fast_card(1, "Nueva pestaña");
    hide();
    no_card_for(Duration::from_millis(350));
    point_at(0);
    no_card_for(Duration::from_millis(300));
    wait_for("cold dwell restored after grace expires", || {
        hover_text("radiance-browser-tab-hover-title").as_deref()
            == Some("A complete pinned fixture title")
    });
    assert_eq!(
        hover_text("radiance-browser-tab-hover-title").as_deref(),
        Some("A complete pinned fixture title")
    );
    assert_eq!(
        hover_text("radiance-browser-tab-hover-domain").as_deref(),
        Some("127.0.0.1")
    );
    assert_eq!(
        hover_text("radiance-browser-tab-hover-memory").as_deref(),
        Some("Hibernada · sin WebView")
    );
    assert!(named(&host, "radiance-browser-webview").is_empty() && webkit_children().is_empty());
    check_anchor(0, 1., false);
    capture_popup("tab-hover-hibernated-dark", config.colors.panel);
    hide();
    named(&host, "radiance-browser-select-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    wait_for("local page restored only on selection", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    hover_tab(0);
    wait_for("browser-wide memory sampled on hover", || {
        hover_text("radiance-browser-tab-hover-memory")
            .is_some_and(|text| text.starts_with("Memoria web (total): ") && text.contains("MiB"))
    });
    assert_eq!(
        hover_text("radiance-browser-tab-hover-title").as_deref(),
        Some("Radiance Wayland fixture")
    );
    assert_eq!(
        hover_text("radiance-browser-tab-hover-domain").as_deref(),
        Some("127.0.0.1")
    );
    check_anchor(0, 1., false);
    capture_popup("tab-hover-live-dark", config.colors.panel);
    hide();

    config.size = [520, 690];
    config.units = radiance_desktop::i18n::ByteUnits::Si;
    config.colors = *Appearance::Light.colors();
    config.text_scale = 1.5;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: None,
    });
    wait_for("compact browser", || {
        host.window.width() == 520 && !host.panel.widget().has_css_class("browser-regular")
    });
    assert_browser_insets(&host, "radiance-browser-webview", 12., 7.5, true);
    hover_tab(0);
    wait_for("compact hover memory", || {
        hover_text("radiance-browser-tab-hover-memory")
            .is_some_and(|text| text.contains(" MB") && !text.contains("MiB"))
    });
    let card = hover_widget("radiance-browser-tab-hover-card").unwrap();
    assert!(card.width() <= host.window.width());
    assert!(card.height() < host.window.height());
    check_anchor(0, 1.5, false);
    capture_popup("tab-hover-live-compact-light", config.colors.panel);
    hide();

    // Add a normal tab to the right of the existing pin and blank tab. Use
    // the visible second ordinary tab, whose natural anchor must slide left.
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("third tab laid out", || {
        named(&host, "radiance-browser-select-tab").len() == 3
            && named(&host, "radiance-browser-select-tab")[2].width() > 0
    });
    let mut widgets = Vec::new();
    descendants(host.panel.widget().upcast_ref(), &mut widgets);
    let scroller = widgets
        .into_iter()
        .find(|widget| widget.has_css_class("browser-tab-scroll"))
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let adjustment = scroller.hadjustment();
    adjustment.set_value((adjustment.upper() - adjustment.page_size()).max(0.));
    let settled = Instant::now();
    wait_for("tab scroller settled", || {
        settled.elapsed() >= Duration::from_millis(150)
    });
    let close = named(&host, "radiance-browser-close-tab")[2].clone();
    let close_bounds = close.compute_bounds(&host.window).unwrap();
    host.command(HostCommand::Input(BrowserInput::Pointer(Some([
        close_bounds.x() + close_bounds.width() / 2.,
        close_bounds.y() + close_bounds.height() / 2.,
    ]))));
    let started = Instant::now();
    wait_for("close glyph never raises a second hover card", || {
        assert!(hover_widget("radiance-browser-tab-hover-card").is_none());
        started.elapsed() >= Duration::from_millis(650)
    });
    hover_tab(2);
    check_anchor(2, 1.5, true);
    capture_popup("tab-hover-right-clamped-compact", config.colors.panel);
    hide();
    retire_encrypted_host(&host, &root);
}
