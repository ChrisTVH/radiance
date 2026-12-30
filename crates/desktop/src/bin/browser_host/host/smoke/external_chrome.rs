//! Exercise the real GTK page-only host, never the user's profile or display.
use super::*;
use radiance_browser::ProfileMode;
use radiance_desktop::{
    browser_bridge::{
        BrowserOrigin, CHROME_TAB_LIMIT, ChromeAction as Action, ChromeActionRequest,
        ChromeBootstrap, ChromeSeed,
    },
    i18n::Language,
    theme::Appearance,
};
use std::cell::Cell;

fn setup() -> (Rc<Host>, EventSink, Config, Fixture, std::path::PathBuf) {
    let size = [825, 565];
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.PageOnlySmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let root = glib::mkdtemp(std::env::temp_dir().join("radiance-page-only-XXXXXX")).unwrap();
    filter_fixture::fresh_filter_cache(&root);
    let fixture = Fixture::new();
    let config = Config {
        external_chrome: true,
        language: Language::English,
        filter_region: bridge::FilterRegion::English,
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
        size,
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    (host, sink, config, fixture, root)
}

fn seed(id: u64) -> ChromeSeed {
    ChromeSeed {
        id,
        profile_id: None,
        mode: ProfileMode::Ephemeral,
        pin_id: None,
    }
}

#[test]
#[ignore = "requires private GTK/WebKit display and a loopback server"]
fn seeded_page_only_host_loads_once_after_explicit_navigation() {
    if isolated("external_chrome::seeded_page_only_host_loads_once_after_explicit_navigation") {
        return;
    }
    let (host, sink, mut config, fixture, root) = setup();
    let serial = Cell::new(0u64);
    let submit = |action| {
        let next = serial.get() + 1;
        serial.set(next);
        host.command(HostCommand::ChromeAction(ChromeActionRequest {
            serial: next,
            action,
        }));
        next
    };
    let bootstrap = ChromeBootstrap {
        tabs: vec![seed(17), seed(3)],
        active: Some(17),
        next_id: 45,
    };
    let mut invalid = bootstrap.clone();
    invalid.tabs[0].pin_id = Some(99);
    let rejected = Rc::new(Cell::new(false));
    let observed = Rc::clone(&rejected);
    assert!(host.panel.bootstrap(invalid, move || observed.set(true)));
    wait_for("absent pin may not be authorized by a seed", || {
        rejected.get()
    });
    host.command(HostCommand::ChromeBootstrap(bootstrap.clone()));
    assert!(
        !host
            .panel
            .bootstrap(bootstrap, || panic!("duplicate bootstrap started a worker")),
        "only one seed inventory per helper"
    );
    let initial = sink.chrome_state().unwrap();
    assert_eq!(initial.active, Some(17));
    assert_eq!(initial.last_action_serial, 0);
    assert_eq!(
        initial.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
        [17, 3]
    );
    assert!(
        initial
            .tabs
            .iter()
            .all(|t| !t.has_page && !t.loading && !t.restorable)
    );
    assert!(host.panel.installed_content_for_test().is_none());
    host.command(HostCommand::Present);
    wait_for("mapped private page-only pane", || host.window.is_mapped());
    for name in [
        "radiance-browser-header",
        "radiance-browser-toolbar",
        "radiance-browser-tab-list",
        "radiance-browser-new-tab-address",
    ] {
        assert!(
            named(&host, name).is_empty(),
            "duplicate native control: {name}"
        );
    }
    let url = format!("{}popup-ad", fixture.url);
    let stale = submit(Action::Navigate {
        id: 3,
        text: url.clone(),
    });
    wait_for("inactive navigation is rejected and acknowledged", || {
        sink.chrome_state()
            .is_some_and(|s| s.last_action_serial == stale && s.tabs == initial.tabs)
    });
    let unknown = submit(Action::Select(999));
    wait_for("unknown exact tab is acknowledged", || {
        sink.chrome_state()
            .is_some_and(|s| s.last_action_serial == unknown && s.active == Some(17))
    });
    // Replayed and skipped serials never execute, including an otherwise
    // valid Add that would have consumed the stable ID high-water mark.
    assert!(host.panel.chrome_action(ChromeActionRequest {
        serial: unknown,
        action: Action::Add(None)
    }));
    assert!(!host.panel.chrome_action(ChromeActionRequest {
        serial: unknown + 2,
        action: Action::Add(None)
    }));
    // The accepted action has not left GTK's queue yet. A modal revoke then
    // immediate uncover must not silently replay it during the next turn.
    submit(Action::Navigate {
        id: 17,
        text: url.clone(),
    });
    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    let denied = submit(Action::Navigate {
        id: 17,
        text: url.clone(),
    });
    wait_for(
        "blocked navigation receives acknowledgement without a page",
        || {
            sink.chrome_state().is_some_and(|s| {
                s.last_action_serial == denied
                    && s.active == Some(17)
                    && s.tabs.iter().all(|t| !t.has_page && !t.loading)
            })
        },
    );
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), 0);
    config.blocked = false;
    config.memory_saver_secs = Some(600);
    host.command(HostCommand::Configure(Box::new(config.clone())));
    submit(Action::Add(None));
    wait_for("new blank uses original high water mark", || {
        sink.chrome_state().is_some_and(|s| s.active == Some(45))
    });
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), 0);
    submit(Action::Navigate {
        id: 45,
        text: url.clone(),
    });
    wait_for(
        "one protected native request with authoritative chrome",
        || {
            active_web(&host).is_some_and(|w| {
                !w.is_loading() && w.title().as_deref() == Some("Radiance Wayland fixture")
            }) && sink.chrome_state().is_some_and(|s| {
                s.tabs.iter().any(|t| {
                    t.id == 45
                        && t.has_page
                        && !t.loading
                        && t.uri == url
                        && t.title == "Radiance Wayland fixture"
                })
            })
        },
    );
    assert!(host.panel.installed_content_for_test().is_some());
    let web = active_web(&host).unwrap();
    assert!(
        gtk::prelude::GtkWindowExt::focus(&host.window)
            .is_some_and(|w| w == *web.upcast_ref::<gtk::Widget>() || w.is_ancestor(&web)),
        "active web page has a private GTK focus target"
    );
    let bounds = web.compute_bounds(&host.window).unwrap();
    assert!(
        bounds.x().abs() < 1.
            && bounds.y().abs() < 1.
            && (bounds.width() - host.window.width() as f32).abs() < 1.
            && (bounds.height() - host.window.height() as f32).abs() < 1.,
        "web page must fill native surface: {bounds:?}"
    );
    submit(Action::Select(17));
    submit(Action::Select(45));
    assert_eq!(
        fixture.popup_requests.load(Ordering::SeqCst),
        1,
        "switching tabs may not replay navigation"
    );
    submit(Action::Select(17));
    assert_eq!(
        host.panel.sweep_memory_for_test(Duration::from_secs(1800)),
        1
    );
    wait_for("suspended document distinct from empty tabs", || {
        sink.chrome_state().is_some_and(|s| {
            s.active == Some(17)
                && s.tabs.iter().any(|t| {
                    t.id == 45 && t.restorable && !t.has_page && !t.dormant && t.uri == url
                })
                && s.tabs
                    .iter()
                    .any(|t| t.id == 3 && !t.restorable && !t.has_page)
        })
    });
    let retained_session = web.network_session().unwrap();
    drop(web);
    submit(Action::Select(45));
    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config)));
    wait_for("revoked restoration has not recreated a view", || {
        sink.chrome_state().is_some_and(|s| {
            s.active == Some(45)
                && s.tabs
                    .iter()
                    .any(|t| t.id == 45 && t.restorable && !t.has_page)
        })
    });
    assert!(active_web(&host).is_none());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), 1);
    submit(Action::Select(45));
    wait_for(
        "selected suspended document retains session and history",
        || {
            active_web(&host).is_some_and(|w| {
                !w.is_loading()
                    && w.uri().as_deref() == Some(url.as_str())
                    && w.network_session().as_ref() == Some(&retained_session)
            }) && sink.chrome_state().is_some_and(|s| {
                s.tabs
                    .iter()
                    .any(|t| t.id == 45 && t.has_page && !t.restorable && !t.loading)
            })
        },
    );
    drop(retained_session);
    submit(Action::CloseOthers(45));
    wait_for("closing others preserves selected document", || {
        sink.chrome_state()
            .is_some_and(|s| s.tabs.len() == 1 && s.active == Some(45))
    });
    submit(Action::Close(45));
    assert!(
        sink.shortcut_events().1,
        "last tab follows normal host retirement"
    );
    host.retire();
    host.window.destroy();
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires private GTK/WebKit display and a loopback server"]
fn terminated_ordinary_page_keeps_its_tab_and_requires_explicit_navigation() {
    if isolated(
        "external_chrome::terminated_ordinary_page_keeps_its_tab_and_requires_explicit_navigation",
    ) {
        return;
    }
    let (host, sink, _, fixture, root) = setup();
    let url = format!("{}popup-ad", fixture.url);
    host.command(HostCommand::ChromeBootstrap(ChromeBootstrap {
        tabs: vec![seed(17), seed(3)],
        active: Some(17),
        next_id: 45,
    }));
    host.command(HostCommand::Present);
    host.command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 1,
        action: Action::Navigate {
            id: 17,
            text: url.clone(),
        },
    }));
    wait_for("ordinary page committed", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let before = fixture.popup_requests.load(Ordering::SeqCst);
    active_web(&host).unwrap().terminate_web_process();
    wait_for("terminated ordinary page returns to local Home", || {
        sink.web_process_exit(17) == Some(bridge::WebProcessExit::Requested)
            && sink.chrome_state().is_some_and(|s| {
                s.active == Some(17)
                    && s.tabs.len() == 2
                    && s.tabs
                        .iter()
                        .any(|t| t.id == 17 && !t.has_page && !t.dormant)
                    && s.tabs.iter().any(|t| t.id == 3 && !t.has_page)
            })
    });
    assert!(active_web(&host).is_none());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), before);
    host.command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 2,
        action: Action::Navigate { id: 17, text: url },
    }));
    wait_for(
        "explicit navigation works after process termination",
        || {
            active_web(&host).is_some_and(|web| {
                !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
            })
        },
    );
    assert_eq!(sink.chrome_state().unwrap().active, Some(17));
    host.retire();
    host.window.destroy();
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires isolated test keyring, private GTK/WebKit and a loopback server"]
fn active_pin_seed_stays_dormant_until_selected() {
    if isolated("external_chrome::active_pin_seed_stays_dormant_until_selected") {
        return;
    }
    use radiance_browser::{PinnedPage, PinnedStore};
    let (host, sink, _, fixture, root) = setup();
    let url = format!("{}popup-ad", fixture.url);
    let pin = PinnedStore::new(&root)
        .insert(PinnedPage {
            profile: None,
            mode: ProfileMode::Ephemeral,
            title: "Dormant pin".into(),
            url: url.clone(),
            icon: None,
        })
        .unwrap();
    let mut row = seed(18);
    row.pin_id = Some(pin.id);
    host.command(HostCommand::ChromeBootstrap(ChromeBootstrap {
        tabs: vec![row, seed(9)],
        active: Some(18),
        next_id: 44,
    }));
    host.command(HostCommand::Present);
    wait_for("mapped with authenticated pin inventory", || {
        host.window.is_mapped() && sink.chrome_state().is_some()
    });
    let seeded = sink.chrome_state().unwrap();
    assert_eq!(seeded.active, Some(18));
    assert!(
        seeded.tabs[0].dormant
            && !seeded.tabs[0].has_page
            && !seeded.tabs[0].loading
            && !seeded.tabs[0].restorable
    );
    assert_eq!(seeded.tabs[0].title, "Dormant pin");
    assert_eq!(seeded.tabs[0].uri, url);
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), 0);
    host.command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 1,
        action: Action::Select(18),
    }));
    let selected = sink
        .chrome_state()
        .expect("explicit pin selection acknowledged");
    assert_eq!(selected.last_action_serial, 1);
    assert!(
        selected.tabs.iter().any(|t| t.id == 18 && t.loading),
        "explicit pin selection did not prepare its saved document; notice = {:?}",
        sink.chrome_notice()
    );
    wait_for("explicit pin selection attaches a WebView", || {
        let attached = active_web(&host).is_some();
        // A settled failure is immediately distinguishable from preparation.
        assert!(
            attached
                || sink
                    .chrome_state()
                    .is_some_and(|s| { s.tabs.iter().any(|t| t.id == 18 && t.loading) }),
            "explicit pin preparation stopped before attachment; notice = {:?}",
            sink.chrome_notice()
        );
        attached
    });
    wait_for(
        "explicitly selected pin commits its fixture document",
        || {
            active_web(&host).is_some_and(|web| {
                !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
            })
        },
    );
    wait_for(
        "explicitly selected pin publishes hibernation metadata",
        || {
            sink.chrome_state().is_some_and(|s| {
                s.tabs
                    .iter()
                    .any(|t| t.id == 18 && !t.dormant && t.can_hibernate && t.uri == url)
            })
        },
    );
    host.command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 2,
        action: Action::Hibernate(18),
    }));
    wait_for("pin hibernates without restoring another page", || {
        sink.chrome_state().is_some_and(|s| {
            s.active == Some(9)
                && s.tabs[0].dormant
                && !s.tabs[0].has_page
                && !s.tabs[0].restorable
                && s.tabs.iter().any(|t| t.id == 9 && !t.has_page)
        }) && sink.chrome_notice().as_deref()
            == Some(
                Language::English
                    .catalog()
                    .browser_ui_tab_hibernated
                    .as_ref(),
            )
    });
    // Terminate an actual private WebKit process after a deliberate restore.
    // No reload or pin rewrite may occur as part of the crash recovery.
    host.command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 3,
        action: Action::Select(18),
    }));
    wait_for("explicitly restored pin", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let before = fixture.popup_requests.load(Ordering::SeqCst);
    let persisted = PinnedStore::new(&root).load().unwrap();
    active_web(&host).unwrap().terminate_web_process();
    wait_for(
        "terminated pin is dormant and the blank tab is active",
        || {
            sink.web_process_exit(18) == Some(bridge::WebProcessExit::Requested)
                && sink.chrome_state().is_some_and(|s| {
                    s.active == Some(9)
                        && s.tabs
                            .iter()
                            .any(|t| t.id == 18 && t.dormant && !t.has_page)
                        && s.tabs.iter().any(|t| t.id == 9 && !t.has_page)
                })
        },
    );
    assert!(active_web(&host).is_none());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), before);
    assert_eq!(PinnedStore::new(&root).load().unwrap(), persisted);
    assert_eq!(
        sink.chrome_notice().as_deref(),
        Some(
            Language::English
                .catalog()
                .browser_web_process_terminated
                .as_ref()
        )
    );
    host.command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 4,
        action: Action::Unpin(18),
    }));
    wait_for(
        "host removes the pin while preserving editable address",
        || {
            sink.chrome_state().is_some_and(|s| {
                s.tabs
                    .iter()
                    .any(|t| t.id == 18 && !t.dormant && t.pin_id.is_none() && t.uri == url)
            })
        },
    );
    assert!(PinnedStore::new(&root).load().unwrap().is_empty());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), before);
    host.retire();
    host.window.destroy();
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires private GTK display and a loopback server"]
fn replacement_at_tab_limit_is_rejected_before_acknowledgement() {
    if isolated("external_chrome::replacement_at_tab_limit_is_rejected_before_acknowledgement") {
        return;
    }
    let (host, sink, _, fixture, root) = setup();
    host.command(HostCommand::ChromeBootstrap(ChromeBootstrap {
        tabs: (1..=CHROME_TAB_LIMIT as u64).map(seed).collect(),
        active: Some(1),
        next_id: CHROME_TAB_LIMIT as u64 + 1,
    }));
    let before = sink.chrome_state().unwrap();
    let origin = BrowserOrigin {
        page: format!("{}popup-ad", fixture.url),
        suggested: "replacement.bin".into(),
        profile_id: None,
        profile_mode: ProfileMode::Ephemeral,
    };
    host.command(HostCommand::ChromeReplacement { serial: 1, origin });
    let after = sink.chrome_state().unwrap();
    assert_eq!(after.last_action_serial, 1);
    assert_eq!(after.active, before.active);
    assert_eq!(after.tabs.len(), CHROME_TAB_LIMIT);
    assert!(sink.replacement_rejected_before_ack(1));
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), 0);
    assert!(host.panel.installed_content_for_test().is_none());
    host.retire();
    host.window.destroy();
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}
