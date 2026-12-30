//! Pinned-page UI and storage through the private native host.
use super::*;

#[test]
#[ignore = "requires a private GTK display and native input"]
fn pinned_tabs_hibernate_restore_and_open_blank() {
    if isolated("pinned::pinned_tabs_hibernate_restore_and_open_blank") {
        return;
    }
    use radiance_browser::{
        PinnedPage, PinnedStore, ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode,
        ProfileStore,
    };
    use radiance_desktop::{i18n::Language, theme::Appearance};

    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1000, 700]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.PinnedTabsSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let root = glib::mkdtemp(std::env::temp_dir().join("radiance-pinned-XXXXXX")).unwrap();
    let store = ProfileStore::new(&root);
    let before = store.load().unwrap();
    let mut profiles = ProfileCatalog::default();
    let profile = profiles
        .upsert(
            None,
            ProfileDraft {
                name: "Pinned profile".into(),
                mode: ProfileMode::Persistent,
                color: radiance_browser::ProfileColor::Purple,
            },
        )
        .unwrap();
    let green = profiles
        .upsert(
            None,
            ProfileDraft {
                name: "Green profile".into(),
                mode: ProfileMode::Ephemeral,
                color: ProfileColor::Green,
            },
        )
        .unwrap();
    profiles.set_default(Some(profile));
    store.replace(&before, &profiles).unwrap();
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
            body += &format!("||blocked-{i}-{n}.fixture.test^\n");
        }
        serde_json::json!({"body":body, "etag":null, "modified":null, "checked_at":now})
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
        profiles,
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1000, 700],
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped startup blank tab", || host.window.is_mapped());
    wait_for("protection preloaded", || {
        host.panel.installed_content_for_test().is_some()
    });
    let fixture = Fixture::new();
    let url = format!("{}tab-icon-page-red", fixture.url);
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&format!("{}middle-test", fixture.url));
    entry.emit_activate();
    wait_for("middle-click fixture mapped and loaded", || {
        active_web(&host).is_some_and(|w| {
            !w.is_loading() && w.title().as_deref() == Some("Middle click fixture")
        })
    });
    let web = active_web(&host).unwrap();
    let tabs = || named(&host, "radiance-browser-tab");
    // Real middle clicks use the native WebKit hit target and keep the
    // current page selected. Test both default and named-window anchors.
    let native_hit = Rc::new(RefCell::new(None));
    let hit = native_hit.clone();
    web.connect_mouse_target_changed(move |_, result, _| {
        hit.replace(result.link_uri().map(|uri| uri.to_string()));
    });
    for target in ["middle-plain", "middle-blank"] {
        let bounds = web.compute_bounds(&host.window).unwrap();
        let rect_script = format!(
            "JSON.stringify(['x','y','width','height'].map(k => document.getElementById('{target}').getBoundingClientRect()[k]))"
        );
        let mut r: Vec<f32> = Vec::new();
        let layout_start = Instant::now();
        wait_for("link is laid out by WebKit", || {
            r = serde_json::from_str(&javascript(&web, &rect_script)).unwrap();
            assert!(
                layout_start.elapsed() < Duration::from_secs(5),
                "link was not laid out: {r:?}, state={}",
                javascript(
                    &web,
                    &format!(
                        "JSON.stringify([document.visibilityState,getComputedStyle(document.getElementById('{target}')).display,document.body.innerHTML])"
                    )
                )
            );
            r[2] > 0. && r[3] > 0.
        });
        let count = tabs().len();
        let original = web.uri();
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused link fixture", || host.window.is_active());
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([
            bounds.x() + r[0] + r[2] / 2.,
            bounds.y() + r[1] + r[3] / 2.,
        ]))));
        let hit_start = Instant::now();
        wait_for("native pointer actually over the link", || {
            assert!(
                hit_start.elapsed() < Duration::from_secs(5),
                "native hit not found for {target}: view={bounds:?}, css={r:?}, hit={:?}",
                native_hit.borrow()
            );
            native_hit
                .borrow()
                .as_ref()
                .is_some_and(|url| url.ends_with(target))
        });
        eprintln!("middle-click target verified by WebKit: {target}");
        for input in [
            BrowserInput::Button {
                button: 2,
                pressed: true,
            },
            BrowserInput::Button {
                button: 2,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
        let click_start = Instant::now();
        wait_for("middle-click opened one background tab", || {
            assert!(
                click_start.elapsed() < Duration::from_secs(5),
                "middle-click did not load {target}: tabs={}, original={:?}, webviews={:?}",
                tabs().len(),
                web.uri(),
                named(&host, "radiance-browser-webview")
                    .iter()
                    .filter_map(|w| w.clone().downcast::<WebView>().ok())
                    .map(|w| (w.uri(), w.is_loading()))
                    .collect::<Vec<_>>()
            );
            tabs().len() == count + 1
                && named(&host, "radiance-browser-webview")
                    .iter()
                    .any(|widget| {
                        widget.clone().downcast::<WebView>().is_ok_and(|w| {
                            !w.is_loading() && w.uri().is_some_and(|url| url.ends_with(target))
                        })
                    })
        });
        assert_eq!(active_web(&host).as_ref(), Some(&web));
        assert_eq!(web.uri(), original);
        // A background popup can already have a WebView without allocating
        // a hidden home card.
        assert_eq!(named(&host, "radiance-browser-home-card").len(), 1);
        assert!(
            tabs()
                .last()
                .unwrap()
                .has_css_class("profile-accent-purple")
        );
        eprintln!("middle-click loaded {target} in the background");
    }
    let settled = Instant::now();
    wait_for("middle-click cards rendered", || {
        settled.elapsed() >= Duration::from_millis(150)
    });
    capture(&host, "middle-click-background-tabs");
    for _ in 0..2 {
        named(&host, "radiance-browser-close-tab")
            .last()
            .unwrap()
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
    }
    wait_for(
        "background tabs closed without replacing their opener",
        || tabs().len() == 1 && active_web(&host).as_ref() == Some(&web),
    );
    web.load_uri(&url);
    wait_for("site and favicon received", || {
        active_web(&host).is_some_and(|w| {
            !w.is_loading() && w.uri().as_deref() == Some(url.as_str()) && w.favicon().is_some()
        })
    });
    // Do not hold the opener alive while testing the release of its profile lease.
    drop(web);

    let open = |tab: &gtk::Widget| {
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("tab shell focused", || host.window.is_active());
        // Match the existing native tab-menu regression: clear the prior
        // popup grab and let its animations/Wayland input settle before the
        // next context click. Wait for the target's menu, never a stale one.
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([5., 150.]))));
        let settled = Instant::now() + Duration::from_millis(250);
        wait_for("previous popup settled", || Instant::now() >= settled);
        let bounds = tab.compute_bounds(&host.window).unwrap();
        for input in [
            BrowserInput::Pointer(Some([
                bounds.x() + bounds.width() / 2.,
                bounds.y() + bounds.height() / 2.,
            ])),
            BrowserInput::Button {
                button: 3,
                pressed: true,
            },
            BrowserInput::Button {
                button: 3,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
        wait_for("target native tab context menu", || {
            named(&host, "radiance-browser-tab-menu")
                .iter()
                .any(|menu| menu.is_mapped() && menu.parent().as_ref() == Some(tab))
        });
    };

    // Pin an inactive tab, preserving the active ordinary blank.
    let site = tabs()[0].clone();
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("second active blank", || {
        tabs().len() == 2 && active_web(&host).is_none()
    });
    let blank = tabs()[1].clone();
    open(&site);
    site.activate_action("tab.pin", None).unwrap();
    wait_for("favicon-only pin", || {
        site.has_css_class("pinned-tab") && site.width() < 60
    });
    assert!(blank.has_css_class("active-tab"));
    assert!(site.width() < 60, "pin width: {}", site.width());
    assert_eq!(tabs()[0], site);
    let records = PinnedStore::new(&root).load().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].page.url, url);
    assert_eq!(records[0].page.profile, Some(profile));
    assert!(records[0].page.icon.is_some());
    let check_separator = |left: usize, right: usize| {
        let tabs = tabs();
        let separators = named(&host, "radiance-browser-tab-separator");
        let before = tabs[left].compute_bounds(&host.window).unwrap();
        let after = tabs[right].compute_bounds(&host.window).unwrap();
        let rule = separators[left].compute_bounds(&host.window).unwrap();
        let left_gap = rule.x() - (before.x() + before.width());
        let right_gap = after.x() - (rule.x() + rule.width());
        assert!(
            left_gap >= 4. && (left_gap - right_gap).abs() <= 1.,
            "asymmetric separator: left={left_gap}, right={right_gap}",
        );
    };
    let pin_pixels = |frame: &BrowserFrame, dormant: bool, light: bool| {
        let icon = named(&host, "radiance-browser-tab-icon")[0].clone();
        let Some(bounds) = icon.compute_bounds(&host.window) else {
            return false;
        };
        let Some(tab) = tabs()[0].compute_bounds(&host.window) else {
            return false;
        };
        let center_x = bounds.x() + bounds.width() / 2.;
        let center_y = bounds.y() + bounds.height() / 2.;
        // The underline occupies the bottom of the strip, so compare the
        // favicon with the tab's horizontal center and content-area center.
        let scale = if light { 1.5 } else { 1. };
        assert!(
            (center_x - (tab.x() + tab.width() / 2.)).abs() <= 0.5,
            "pinned favicon is not horizontally centered: icon={bounds:?}, tab={tab:?}",
        );
        assert!(
            (center_y - (tab.y() + (tab.height() - 2. * scale) / 2.)).abs() <= 0.5,
            "pinned favicon is not vertically centered: icon={bounds:?}, tab={tab:?}",
        );
        let x = center_x as usize;
        let y = center_y as usize;
        if x >= frame.width as usize || y >= frame.height as usize {
            return false;
        }
        let offset = (y * frame.width as usize + x) * 4;
        let colors = if light {
            Appearance::Light.colors()
        } else {
            Appearance::Dark.colors()
        };
        let ink = radiance_browser::ProfileColor::Purple.rgb();
        // Sample the tab itself, away from its favicon. Its panel fill and
        // profile accent must persist while inactive, fading only on sleep.
        let matches_color = |px: usize, py: usize, color: [u8; 3]| {
            let start = (py * frame.width as usize + px) * 4;
            frame.rgba.get(start..start + 3).is_some_and(|rgb| {
                rgb.iter()
                    .zip(color)
                    .zip(colors.background)
                    .all(|((&v, fg), bg)| {
                        let expected = if dormant {
                            (f32::from(fg) * 0.65 + f32::from(bg) * 0.35).round() as u8
                        } else {
                            fg
                        };
                        v.abs_diff(expected) <= 2
                    })
            })
        };
        if !matches_color(x, (tab.y() + 2.) as usize, colors.panel)
            || !matches_color(x, (tab.y() + tab.height() - 1.) as usize, ink)
        {
            return false;
        }
        // Confirm the ordinary tab sits at its new position after the pin
        // shrinks. The favicon alone could match a stale frame.
        let Some(blank_bounds) = tabs()[1].compute_bounds(&host.window) else {
            return false;
        };
        let bx = (blank_bounds.x() + blank_bounds.width() / 2.) as usize;
        let by = (blank_bounds.y() + blank_bounds.height() - 1.) as usize;
        if bx >= frame.width as usize || by >= frame.height as usize {
            return false;
        }
        let underline = (by * frame.width as usize + bx) * 4;
        if frame.rgba.get(underline..underline + 3)
            != Some(radiance_browser::ProfileColor::Purple.rgb().as_slice())
        {
            return false;
        }
        frame.rgba.get(offset..offset + 3).is_some_and(|rgb| {
            if !dormant {
                rgb == [215, 38, 52]
            } else if light {
                rgb[0].saturating_sub(rgb[1]) > 40
            } else {
                rgb[0] < 190 && rgb[0].saturating_sub(rgb[1]) > 40
            }
        })
    };
    capture_when(&host, "pinned-tab-dark", |f| pin_pixels(f, false, false));
    check_separator(0, 1);

    // The retained catalog only authorizes existing session use. Closing a
    // pinned tab normally writes its protected record, which must fail closed;
    // an ordinary blank tab still closes without consulting storage.
    config.catalog_available = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    let select_tab = |index: usize| {
        named(&host, "radiance-browser-select-tab")[index]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
    };
    select_tab(0);
    wait_for("existing pinned view selectable while stale", || {
        active_web(&host).is_some()
    });
    host.command(HostCommand::Shortcut(
        radiance_browser::ShortcutAction::CloseTab,
    ));
    let status = named(&host, "radiance-browser-status")[0]
        .clone()
        .downcast::<gtk::Label>()
        .unwrap();
    wait_for("stale catalog denies pinned close", || {
        status.text().as_str()
            == config
                .language
                .catalog()
                .browser_ui_profile_unavailable
                .as_ref()
    });
    assert_eq!(tabs().len(), 2);
    assert!(site.has_css_class("pinned-tab"));
    assert_eq!(PinnedStore::new(&root).load().unwrap(), records);
    select_tab(1);
    host.command(HostCommand::Shortcut(
        radiance_browser::ShortcutAction::CloseTab,
    ));
    wait_for("ordinary tab closes while catalog stale", || {
        tabs().len() == 1
    });
    assert_eq!(tabs()[0], site);
    config.catalog_available = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("ordinary tab recreated after authenticated refresh", || {
        tabs().len() == 2
    });
    let blank = tabs()[1].clone();

    // Wake the pin then hibernate via its real menu. A blank is selected and
    // the WebView is destroyed instead of keeping a suspended native session.
    let select = named(&host, "radiance-browser-select-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap();
    select.emit_clicked();
    wait_for("pin selected", || active_web(&host).is_some());
    open(&site);
    site.activate_action("tab.hibernate", None).unwrap();
    wait_for("pin hibernated without a webview", || {
        site.has_css_class("hibernated-tab")
            && blank.has_css_class("active-tab")
            && named(&host, "radiance-browser-webview").is_empty()
    });
    wait_for("persistent session lease released", || {
        store.session(Some(profile)).is_ok()
    });
    capture_when(&host, "pinned-tab-hibernated-dark", |f| {
        pin_pixels(f, true, false)
    });

    // Dispose and reconstruct the browser panel using its actual configuration
    // lifecycle; restored pins must never instantiate or load a WebView.
    config.catalog_available = false;
    config.enabled = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    wait_for("browser closed", || tabs().is_empty());
    assert_eq!(PinnedStore::new(&root).load().unwrap().len(), 1);
    config.catalog_available = true;
    config.enabled = true;
    config.size = [520, 700];
    config.text_scale = 1.5;
    config.colors = *Appearance::Light.colors();
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: None,
    });
    wait_for("restored pin and new active blank", || {
        tabs().len() == 2
            && tabs()[0].has_css_class("hibernated-tab")
            && tabs()[1].has_css_class("active-tab")
            && named(&host, "radiance-browser-webview").is_empty()
    });
    assert!(tabs()[0].has_css_class("profile-accent-purple"));
    assert_eq!(named(&host, "radiance-browser-home-card").len(), 1);
    assert_eq!(PinnedStore::new(&root).load().unwrap(), records);
    wait_for("compact restored layout", || {
        host.panel.widget().width() == 520
    });
    capture_when(&host, "pinned-tab-restored-compact-light", |f| {
        pin_pixels(f, true, true)
    });

    check_separator(0, 1);

    // Clicking the restored pin performs the first navigation. Unpinning
    // deletes only its explicit record, returning the title and close button.
    button(&host, "radiance-browser-select-tab").emit_clicked();
    wait_for("restored page selected", || {
        active_web(&host)
            .is_some_and(|w| !w.is_loading() && w.uri().as_deref() == Some(url.as_str()))
    });
    let restored = tabs()[0].clone();
    open(&restored);
    restored.activate_action("tab.pin", None).unwrap();
    wait_for("pin removed", || !restored.has_css_class("pinned-tab"));
    assert!(PinnedStore::new(&root).load().unwrap().is_empty());

    // Reopen a mix of profiles and a profile-less pin. Two stay dormant and
    // the first is restored explicitly, then the blank is selected again.
    config.enabled = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    wait_for("browser closed before multiple pins", || tabs().is_empty());
    let pins = PinnedStore::new(&root);
    pins.insert(records[0].page.clone()).unwrap();
    pins.insert(PinnedPage {
        profile: Some(green),
        mode: ProfileMode::Ephemeral,
        url: format!("{}tab-icon-page-green", fixture.url),
        title: "Green fixture".into(),
        icon: Some([58, 156, 100, 255].repeat(radiance_browser::PIN_ICON_SIZE.pow(2))),
    })
    .unwrap();
    pins.insert(PinnedPage {
        profile: None,
        mode: ProfileMode::Ephemeral,
        url: format!("{}tab-icon-page-none", fixture.url),
        title: "Profile-less fixture".into(),
        icon: None,
    })
    .unwrap();
    config.enabled = true;
    config.size = [1000, 700];
    config.text_scale = 1.;
    config.colors = *Appearance::Dark.colors();
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: None,
    });
    wait_for("three dormant pins and active blank", || {
        tabs().len() == 4
            && tabs()[..3]
                .iter()
                .all(|tab| tab.has_css_class("hibernated-tab"))
            && tabs()[3].has_css_class("active-tab")
    });
    button(&host, "radiance-browser-select-tab").emit_clicked();
    wait_for("first pin loaded", || {
        active_web(&host).is_some_and(|w| !w.is_loading() && w.favicon().is_some())
    });
    named(&host, "radiance-browser-select-tab")[3]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    wait_for("active blank with mixed pin states", || {
        tabs()[3].has_css_class("active-tab")
            && !tabs()[0].has_css_class("hibernated-tab")
            && tabs()[1..3]
                .iter()
                .all(|tab| tab.has_css_class("hibernated-tab"))
    });
    assert!(tabs()[1].has_css_class("profile-accent-green"));
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let check_multiple = || {
        let separators = named(&host, "radiance-browser-tab-separator");
        assert!(!separators[0].is_visible() && !separators[1].is_visible());
        assert!(separators[2].is_visible());
        check_separator(2, 3);
    };
    check_multiple();
    let shot = |name, colors: &radiance_desktop::theme::Colors| {
        capture_when(&host, name, |frame| {
            let current = tabs();
            let pixel = |index: usize, color: [u8; 3], dormant: bool| {
                let b = current[index].compute_bounds(&host.window).unwrap();
                let x = (b.x() + b.width() / 2.) as usize;
                let y = (b.y() + b.height() - 1.) as usize;
                let start = (y * frame.width as usize + x) * 4;
                frame.rgba.get(start..start + 3).is_some_and(|rgb| {
                    rgb.iter()
                        .zip(color)
                        .zip(colors.background)
                        .all(|((&actual, fg), bg)| {
                            let expected = if dormant {
                                (f32::from(fg) * 0.65 + f32::from(bg) * 0.35).round() as u8
                            } else {
                                fg
                            };
                            actual.abs_diff(expected) <= 2
                        })
                })
            };
            pixel(0, ProfileColor::Purple.rgb(), false)
                && pixel(1, ProfileColor::Green.rgb(), true)
                && pixel(2, colors.action, true)
                && pixel(3, ProfileColor::Purple.rgb(), false)
        });
    };
    shot("multiple-pinned-tabs-dark", Appearance::Dark.colors());
    config.size = [520, 700];
    config.colors = *Appearance::Light.colors();
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: None,
    });
    assert_browser_insets(&host, "radiance-browser-home-card", 8., 5., false);
    check_multiple();
    shot(
        "multiple-pinned-tabs-compact-light",
        Appearance::Light.colors(),
    );
    // A committed document can be pinned while slow subresources are
    // still loading. Keep its live view intact; only hibernation stops it.
    let busy_url = format!("{}pin-busy", fixture.url);
    let entry = named(&host, "radiance-browser-new-tab-address")
        .into_iter()
        .find(WidgetExt::is_mapped)
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&busy_url);
    entry.emit_activate();
    wait_for("committed document with pending media", || {
        active_web(&host)
            .is_some_and(|w| w.is_loading() && w.title().as_deref() == Some("Busy pin fixture"))
    });
    let busy = tabs()[3].clone();
    let web = active_web(&host).unwrap();
    open(&busy);
    busy.activate_action("tab.pin", None).unwrap();
    wait_for("busy document pinned without unloading", || {
        busy.has_css_class("pinned-tab")
    });
    assert_eq!(active_web(&host).as_ref(), Some(&web));
    assert!(web.is_loading());
    eprintln!("document successfully pinned while its image is loading");
    assert!(
        pins.load()
            .unwrap()
            .iter()
            .any(|pin| pin.page.url == busy_url)
    );
    wait_for("busy document finishes", || !web.is_loading());
    open(&busy);
    busy.activate_action("tab.pin", None).unwrap();
    wait_for("busy document unpinned", || {
        !busy.has_css_class("pinned-tab")
    });

    // A real main-frame POST remains ineligible for persistent pinning,
    // but a later confirmed GET is safe even in the same view.
    javascript(
        &web,
        "setTimeout(() => document.querySelector('form').submit(), 50); 'submitted'",
    );
    wait_for("POST response committed", || {
        !web.is_loading() && web.title().as_deref() == Some("POST pin fixture")
    });
    open(&busy);
    let _ = busy.activate_action("tab.pin", None);
    assert!(!busy.has_css_class("pinned-tab"));
    assert_eq!(pins.load().unwrap().len(), 3);
    eprintln!("main-frame POST was not pinned");
    for menu in named(&host, "radiance-browser-tab-menu") {
        if let Ok(menu) = menu.downcast::<gtk::PopoverMenu>() {
            menu.popdown();
        }
    }
    web.load_uri(&fixture.url);
    wait_for("later GET committed", || {
        !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
    });
    open(&busy);
    busy.activate_action("tab.pin", None).unwrap();
    wait_for("GET after POST can be pinned", || {
        busy.has_css_class("pinned-tab")
    });
    assert_eq!(pins.load().unwrap().len(), 4);
    open(&busy);
    busy.activate_action("tab.hibernate", None).unwrap();
    wait_for("manual hibernation saves only the later GET", || {
        busy.has_css_class("hibernated-tab")
    });
    assert!(
        pins.load()
            .unwrap()
            .iter()
            .any(|pin| pin.page.url == fixture.url)
    );

    drop(web);

    // A full persisted strip must still start with a single real home card
    // and no WebView. Use profile-less records for the added fixtures;
    // this exercises the same encrypted pin record without mounting vaults.
    config.enabled = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    wait_for("browser closed before full pin strip", || tabs().is_empty());
    let count = pins.load().unwrap().len();
    for index in count..64 {
        pins.insert(PinnedPage {
            profile: None,
            mode: ProfileMode::Ephemeral,
            url: format!("{}lazy-home-{index}", fixture.url),
            title: format!("Dormant fixture {index}"),
            icon: None,
        })
        .unwrap();
    }
    let full_records = pins.load().unwrap();
    config.enabled = true;
    config.text_scale = 2.;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    wait_for("64 dormant pins and active blank", || {
        tabs().len() == 65
            && tabs()[64].has_css_class("active-tab")
            && tabs()[..64]
                .iter()
                .all(|tab| tab.has_css_class("hibernated-tab"))
    });
    assert_eq!(named(&host, "radiance-browser-home-card").len(), 1);
    assert!(named(&host, "radiance-browser-webview").is_empty());

    let active_entry = || {
        named(&host, "radiance-browser-new-tab-address")
            .into_iter()
            .find(WidgetExt::is_mapped)
            .and_then(|widget| widget.downcast::<gtk::Entry>().ok())
            .unwrap()
    };
    let select_tab = |index: usize| {
        named(&host, "radiance-browser-select-tab")[index]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
    };
    let blank_entry = active_entry();
    blank_entry.set_text("draft preserved across tabs");
    blank_entry.select_region(6, 15);

    // Catalog failure prohibits wake/navigation even when a dormant card
    // materializes. The saved URL belongs only to the selected pin.
    config.catalog_available = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    select_tab(0);
    wait_for("stale dormant pin home materialized", || {
        tabs()[0].has_css_class("active-tab")
            && named(&host, "radiance-browser-home-card").len() == 2
            && active_web(&host).is_none()
    });
    let dormant_entry = active_entry();
    assert_eq!(dormant_entry.text().as_str(), full_records[0].page.url);
    dormant_entry.emit_activate();
    assert!(named(&host, "radiance-browser-webview").is_empty());
    select_tab(64);
    assert_eq!(active_entry(), blank_entry);
    assert_eq!(blank_entry.text().as_str(), "draft preserved across tabs");

    // New blank tabs and a change of locale/scale do not merge drafts or
    // allocate all dormant homes. No profile is implicitly awakened.
    config.catalog_available = true;
    config.language = Language::English;
    config.text_scale = 1.;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    button(&host, "radiance-browser-add-tab").emit_clicked();
    let next_entry = active_entry();
    assert!(next_entry.text().is_empty());
    next_entry.set_text("another draft");
    select_tab(64);
    assert_eq!(
        active_entry().text().as_str(),
        "draft preserved across tabs"
    );
    select_tab(65);
    assert_eq!(active_entry().text().as_str(), "another draft");
    assert_eq!(named(&host, "radiance-browser-home-card").len(), 3);
    assert!(named(&host, "radiance-browser-webview").is_empty());
    assert_eq!(pins.load().unwrap(), full_records);

    retire_encrypted_host(&host, &root);
}
