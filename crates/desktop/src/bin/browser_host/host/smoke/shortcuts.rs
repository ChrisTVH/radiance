//! Exercise the native actions selected by the outer keyboard bridge.
use super::*;
use radiance_browser::ShortcutAction as Action;
use radiance_desktop::{i18n::Language, theme::Appearance};

#[test]
#[ignore = "requires private GTK/WebKit display and a loopback server"]
fn configured_shortcuts_use_native_browser_actions() {
    if isolated("shortcuts::configured_shortcuts_use_native_browser_actions") {
        return;
    }
    let size = [1110, 720];
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.ShortcutSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let root = std::path::PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").unwrap())
        .parent()
        .unwrap()
        .join("shortcut-profile");
    std::fs::create_dir(&root).unwrap();
    filter_fixture::fresh_filter_cache(&root);
    let mut config = Config {
        external_chrome: false,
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
    let tabs = || named(&host, "radiance-browser-tab");
    let selected = || {
        tabs()
            .iter()
            .position(|tab| tab.has_css_class("active-tab"))
    };
    let shortcut = |action| host.command(HostCommand::Shortcut(action));
    host.command(HostCommand::Present);
    wait_for("native welcome pane", || {
        host.window.is_mapped() && tabs().len() == 1
    });
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("native focus", || host.window.is_active());

    shortcut(Action::NewTab);
    shortcut(Action::NewTab);
    assert_eq!(tabs().len(), 3);
    assert_eq!(selected(), Some(2));
    shortcut(Action::NextTab);
    assert_eq!(selected(), Some(0));
    shortcut(Action::PreviousTab);
    assert_eq!(selected(), Some(2));
    shortcut(Action::Tab2);
    assert_eq!(selected(), Some(1));
    shortcut(Action::Tab8);
    assert_eq!(selected(), Some(1));
    shortcut(Action::LastTab);
    assert_eq!(selected(), Some(2));
    shortcut(Action::CloseTab);
    assert_eq!(tabs().len(), 2);
    assert_eq!(selected(), Some(1));

    let entry = named(&host, "radiance-browser-new-tab-address")
        .into_iter()
        .find(WidgetExt::is_mapped)
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text("synthetic search");
    shortcut(Action::FocusAddress);
    assert_eq!(entry.selection_bounds(), Some((0, 16)));

    let fixture = Fixture::new();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("local document", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let web = active_web(&host).unwrap();
    let zoom = |action| host.command(HostCommand::PageZoom { tab: 2, action });
    host.command(HostCommand::PageZoom {
        tab: 1,
        action: Action::ZoomIn,
    });
    assert_eq!(
        web.zoom_level(),
        1.0,
        "a stale tab identity must not change the active page"
    );
    let width = javascript(&web, "String(window.innerWidth)")
        .parse::<u32>()
        .unwrap();
    assert_eq!(web.zoom_level(), 1.0);
    zoom(Action::ZoomIn);
    assert_eq!(web.zoom_level(), 1.1);
    wait_for("zoomed document", || {
        javascript(&web, "String(window.innerWidth)")
            .parse::<u32>()
            .unwrap()
            < width
    });
    zoom(Action::ZoomOut);
    assert_eq!(web.zoom_level(), 1.0);
    zoom(Action::ZoomOut);
    assert_eq!(web.zoom_level(), 0.9);
    for _ in 0..20 {
        zoom(Action::ZoomIn);
    }
    assert_eq!(web.zoom_level(), 3.0);
    for _ in 0..20 {
        zoom(Action::ZoomOut);
    }
    assert_eq!(web.zoom_level(), 0.5);
    zoom(Action::ZoomReset);
    assert_eq!(web.zoom_level(), 1.0);
    // An empty tab neither starts navigation nor modifies the other page.
    shortcut(Action::NewTab);
    assert!(active_web(&host).is_none());
    zoom(Action::ZoomIn);
    assert!(active_web(&host).is_none());
    shortcut(Action::CloseTab);
    assert_eq!(web.zoom_level(), 1.0);
    assert_eq!(active_web(&host).as_ref(), Some(&web));
    let address = named(&host, "radiance-browser-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    shortcut(Action::FocusAddress);
    assert_eq!(address.text().as_str(), fixture.url);
    assert_eq!(
        address.selection_bounds(),
        Some((0, fixture.url.chars().count() as i32))
    );

    // The GTK entry's own context menu is not one of the panel's tab/profile
    // menus. It must still own keyboard input until it has actually closed.
    let bounds = address.compute_bounds(&host.window).unwrap();
    host.command(HostCommand::Input(BrowserInput::Pointer(Some([
        bounds.x() + bounds.width() / 2.,
        bounds.y() + bounds.height() / 2.,
    ]))));
    for pressed in [true, false] {
        host.command(HostCommand::Input(BrowserInput::Button {
            button: 3,
            pressed,
        }));
    }
    let open_menu = || {
        let mut widgets = Vec::new();
        descendants(address.upcast_ref(), &mut widgets);
        widgets.into_iter().find_map(|widget| {
            let menu = widget.downcast::<gtk::PopoverMenu>().ok()?;
            menu.is_mapped().then_some(menu)
        })
    };
    wait_for("address context menu", || open_menu().is_some());
    shortcut(Action::CloseTab);
    zoom(Action::ZoomIn);
    assert_eq!(web.zoom_level(), 1.0);
    assert_eq!(tabs().len(), 2, "the menu owns the close-tab chord");
    open_menu().unwrap().popdown();
    wait_for("dismissed address menu", || open_menu().is_none());

    // Use an ordinary top-level navigation rather than a same-document
    // history mutation; WebKit updates its back/forward list asynchronously.
    let second = format!("{}?second", fixture.url);
    address.set_text(&second);
    address.emit_activate();
    wait_for("page history", || {
        !web.is_loading() && web.can_go_back() && web.uri().as_deref() == Some(second.as_str())
    });
    shortcut(Action::Back);
    wait_for("back", || {
        !web.is_loading()
            && web.can_go_forward()
            && web.uri().as_deref() == Some(fixture.url.as_str())
    });
    shortcut(Action::Forward);
    wait_for("forward", || {
        !web.is_loading() && web.uri().as_deref() == Some(second.as_str())
    });
    assert_eq!(
        javascript(&web, "window.reloadProbe = 42; String(window.reloadProbe)"),
        "42"
    );
    let finished = Rc::new(Cell::new(false));
    let seen = finished.clone();
    let handler = web.connect_load_changed(move |_, event| {
        if event == radiance_browser::webkit::LoadEvent::Finished {
            seen.set(true);
        }
    });
    shortcut(Action::Reload);
    wait_for("reloaded document", || finished.get());
    assert_eq!(javascript(&web, "String(window.reloadProbe)"), "undefined");
    web.disconnect(handler);

    shortcut(Action::Expand);
    assert!(sink.shortcut_events().0);
    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    zoom(Action::ZoomIn);
    assert_eq!(web.zoom_level(), 1.0);
    shortcut(Action::NewTab);
    assert_eq!(tabs().len(), 2);
    shortcut(Action::CloseTab);
    assert_eq!(tabs().len(), 2);
    assert_eq!(active_web(&host).as_ref(), Some(&web));
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config)));
    host.command(HostCommand::Conceal);
    shortcut(Action::CloseTab);
    assert_eq!(tabs().len(), 2);
    host.command(HostCommand::Present);
    shortcut(Action::CloseTab);
    shortcut(Action::CloseTab);
    assert!(tabs().is_empty());
    assert!(sink.shortcut_events().1);
    host.retire();
}
