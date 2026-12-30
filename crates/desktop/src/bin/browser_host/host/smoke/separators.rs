//! Verify both section separators in the actual GTK/WebKit composition.
use super::*;
use radiance_desktop::{i18n::Language, theme::Appearance};

#[test]
#[ignore = "requires private GTK/WebKit compositor and loopback server"]
fn address_separator_matches_section_hatch() {
    if isolated("separators::address_separator_matches_section_hatch") {
        return;
    }
    let size = [1000, 700];
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let app = gtk::Application::new(
        Some("org.radiance.SeparatorSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    app.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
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
    let host = Host::new(&app, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped home pane", || host.window.is_mapped());
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let fixture = Fixture::new();
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("local document", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });

    // Exercise both palettes, with a larger text scale on the compact pane.
    for (appearance, size, scale, insets, name) in [
        (Appearance::Dark, size, 1., [26., 20.], "separator-dark"),
        (
            Appearance::Light,
            [700, 700],
            2.,
            [16., 10.],
            "separator-light-enlarged",
        ),
    ] {
        config.colors = *appearance.colors();
        config.text_scale = scale;
        config.size = size;
        host.command(HostCommand::Configure(Box::new(config.clone())));
        host.command(HostCommand::Viewport {
            size,
            scale: 1.,
            history_search: None,
        });
        wait_for("resized pane", || host.window.width() == size[0] as i32);
        assert_browser_insets(
            &host,
            "radiance-browser-webview",
            insets[0],
            insets[1],
            true,
        );
        capture_when(&host, name, |frame| {
            ["radiance-browser-hatch", "radiance-browser-toolbar-hatch"]
                .iter()
                .all(|name| {
                    let widget = &named(&host, name)[0];
                    let bounds = widget.compute_bounds(&host.window).unwrap();
                    let x = bounds.x().round().max(0.) as usize;
                    let y = bounds.y().round().max(0.) as usize;
                    let width = frame.width as usize;
                    let height = frame.height as usize;
                    // Sample a short run of actual rendered strokes. Multiple
                    // distinct mixed rows distinguish diagonals from a solid
                    // horizontal border or from a repeated dotted row.
                    let mut seen = None;
                    for row in y..(y + widget.height() as usize).min(height) {
                        let samples: Vec<_> = (x..(x + 60).min(width))
                            .map(|col| {
                                let offset = (row * width + col) * 4;
                                frame.rgba[offset..offset + 3]
                                    .iter()
                                    .zip(config.colors.rule)
                                    .all(|(actual, expected)| actual.abs_diff(expected) <= 4)
                            })
                            .collect();
                        let strokes = samples.iter().filter(|&&matches| matches).count();
                        if strokes < 8 || strokes > samples.len().saturating_sub(8) {
                            continue;
                        }
                        if seen.as_ref().is_some_and(|previous| previous != &samples) {
                            return true;
                        }
                        seen = Some(samples);
                    }
                    false
                })
        });
    }
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("blank tab hides address separator", || {
        !named(&host, "radiance-browser-toolbar-hatch")[0].is_mapped()
    });
    host.retire();
}

#[test]
#[ignore = "requires private GTK compositor"]
fn same_size_paint_fence_orders_actual_palette_change() {
    if isolated("separators::same_size_paint_fence_orders_actual_palette_change") {
        return;
    }
    let size = [1000, 700];
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let app = gtk::Application::new(
        Some("org.radiance.PaintFenceSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    app.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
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
    let host = Host::new(&app, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped home pane", || host.window.is_mapped());
    let hatch_has_color = |frame: &BrowserFrame, color: [u8; 3]| {
        let widget = &named(&host, "radiance-browser-hatch")[0];
        let Some(bounds) = widget.compute_bounds(&host.window) else {
            return false;
        };
        let x = bounds.x().round().max(0.) as usize;
        let y = bounds.y().round().max(0.) as usize;
        let width = frame.width as usize;
        let height = frame.height as usize;
        (y..(y + widget.height() as usize).min(height))
            .flat_map(|row| (x..(x + 60).min(width)).map(move |col| (row * width + col) * 4))
            .filter(|&offset| {
                frame
                    .rgba
                    .get(offset..offset + 3)
                    .is_some_and(|rgb| rgb.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 4))
            })
            .count()
            >= 8
    };
    let dark = config.colors.rule;
    wait_for("old actual palette", || {
        host.sink
            .take_frame()
            .is_some_and(|f| hatch_has_color(&f, dark))
    });
    config.blocked = true;
    config.colors = *Appearance::Light.colors();
    host.command(HostCommand::Configure(Box::new(config.clone())));
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::FramePaintGeneration(1));
    host.command(HostCommand::FramePaintGeneration(2));
    host.command(HostCommand::FramePaintGeneration(1)); // delayed superseded request
    wait_for("fresh same-size fenced frame", || {
        let Some(frame) = host.sink.take_frame() else {
            return false;
        };
        if frame.generation != 0 {
            host.command(HostCommand::FrameRelease {
                generation: frame.generation,
                seq: frame.seq,
            });
        }
        if frame.generation != 2 {
            return false;
        }
        assert_eq!([frame.width, frame.height], size);
        // First permitted frame of the epoch, not a retry until pixels match.
        assert!(hatch_has_color(&frame, config.colors.rule));
        assert!(!hatch_has_color(&frame, dark));
        true
    });
    host.command(HostCommand::FramePaintGeneration(3));
    // Retirement before paint cannot leave the GTK signal or wakeup active.
    host.retire();
}
