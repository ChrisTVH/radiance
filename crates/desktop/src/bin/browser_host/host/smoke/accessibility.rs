//! Concealed GTK widgets must not remain exposed through accessibility.
use super::*;

#[test]
#[ignore = "requires private GTK and its test accessibility backend"]
fn concealed_pane_hides_semantics_without_unmapping() {
    if isolated("accessibility::concealed_pane_hides_semantics_without_unmapping") {
        return;
    }
    use radiance_desktop::{i18n::Language, theme::Appearance};

    let size = [720, 600];
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.AccessibilitySmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::English,
        filter_region: bridge::FilterRegion::English,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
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
    let host = Host::new(&application, sink, config.clone(), compositor);
    let root = host.panel.widget();
    let hidden = || gtk::test_accessible_has_state(root, gtk::AccessibleState::Hidden);
    host.command(HostCommand::Present);
    wait_for("mapped browser pane", || root.is_mapped());

    let list = &named(&host, "radiance-browser-tab-list")[0];
    assert!(gtk::test_accessible_has_role(
        list,
        gtk::AccessibleRole::TabList
    ));
    let tab = &named(&host, "radiance-browser-select-tab")[0];
    assert!(gtk::test_accessible_has_role(tab, gtk::AccessibleRole::Tab));
    assert!(gtk::test_accessible_has_relation(
        tab,
        gtk::AccessibleRelation::Controls
    ));
    assert!(gtk::test_accessible_has_state(
        tab,
        gtk::AccessibleState::Selected
    ));

    // The root remains mapped even when the compositor stops painting,
    // but its explicit Hidden state must follow the presentation lifecycle.
    for _ in 0..2 {
        host.command(HostCommand::Conceal);
        assert!(root.is_mapped() && hidden());
        host.command(HostCommand::Conceal);
        assert!(root.is_mapped() && hidden());
        host.command(HostCommand::Present);
        assert!(root.is_mapped() && !hidden());
    }

    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    assert!(root.is_mapped() && hidden());
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config)));
    assert!(root.is_mapped() && !hidden());

    // Releasing the hidden override also leaves real, keyboard-focusable
    // native controls available again.
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("active browser pane", || host.window.is_active());
    let search = named(&host, "radiance-browser-new-tab-address")[0].clone();
    assert!(search.grab_focus());

    host.retire();
}
