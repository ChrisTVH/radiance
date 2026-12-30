//! Fractional monitor scale and enlarged text through the real GTK/WebKit pane.
use super::*;

const BASE: [u32; 2] = [911, 719];
const RESIZED: [u32; 2] = [913, 721];

#[test]
#[ignore = "requires private GTK WebKit and a loopback server"]
fn fractional_scale_cold_start_125_and_live_150() {
    if isolated("fractional_scale::fractional_scale_cold_start_125_and_live_150") {
        return;
    }
    exercise(
        "cold-125",
        &[(BASE, 1.25, 1.), (RESIZED, 1.5, 1.5), (BASE, 1.25, 2.)],
    );
}

#[test]
#[ignore = "requires private GTK WebKit and a loopback server"]
fn fractional_scale_cold_start_150_and_live_125() {
    if isolated("fractional_scale::fractional_scale_cold_start_150_and_live_125") {
        return;
    }
    exercise(
        "cold-150",
        &[(BASE, 1.5, 1.), (RESIZED, 1.25, 1.5), (BASE, 1.5, 2.)],
    );
}

#[test]
#[ignore = "known WebKit software-rendering defect on integer scale-factor changes; private display"]
fn live_scale_factor_bucket_change_preserves_web_content() {
    if isolated("fractional_scale::live_scale_factor_bucket_change_preserves_web_content") {
        return;
    }
    exercise(
        "scale-bucket-change",
        &[(BASE, 1., 1.), (RESIZED, 1.25, 1.)],
    );
}

#[test]
#[ignore = "WebKit GTK4 device-scale bucket diagnostic; private display"]
fn live_scale_factor_bucket_change_from_150_to_100() {
    if isolated("fractional_scale::live_scale_factor_bucket_change_from_150_to_100") {
        return;
    }
    exercise(
        "scale-bucket-down",
        &[(BASE, 1.5, 1.), (RESIZED, 1., 1.), (BASE, 1.25, 1.)],
    );
}

#[test]
#[ignore = "requires private GTK WebKit and a loopback server"]
fn fractional_scale_preserves_scroll_with_double_text() {
    if isolated("fractional_scale::fractional_scale_preserves_scroll_with_double_text") {
        return;
    }
    exercise_page(
        "scrolled",
        &[(BASE, 1.25, 2.), (RESIZED, 1.5, 2.), (BASE, 1.25, 2.)],
        true,
    );
}

fn exercise(name: &str, steps: &[([u32; 2], f32, f32)]) {
    exercise_page(name, steps, false);
}

fn exercise_page(name: &str, steps: &[([u32; 2], f32, f32)], scrolled: bool) {
    use radiance_desktop::{i18n::Language, theme::Appearance};

    let (size, initial_scale, initial_text) = steps[0];
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, size).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.FractionalScaleSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let display = std::path::PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").unwrap());
    let root = display.parent().unwrap().join("scale-profile");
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
        text_scale: initial_text,
        size,
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Viewport {
        size,
        scale: initial_scale,
        history_search: None,
    });
    host.command(HostCommand::Present);
    let initial_pixels = radiance_platform::offscreen::frame_size(size, initial_scale);
    // A mapped GTK window can precede the asynchronous fractional-scale
    // configure. Do not create the WebView until the native client has
    // adopted the requested monitor scale and rendered the welcome pane.
    wait_for("initial fractional-scale welcome frame", || {
        if !host.window.is_mapped() || host.window.scale_factor() != initial_scale.ceil() as i32 {
            host.panel.widget().queue_draw();
            return false;
        }
        let ready = host.sink.take_frame().is_some_and(|frame| {
            [frame.width, frame.height] == initial_pixels
                && frame
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p != &frame.rgba[..4])
        });
        if !ready {
            host.panel.widget().queue_draw();
        }
        ready
    });

    let fixture = Fixture::new();
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("local scale fixture", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let web = active_web(&host).unwrap();
    assert_eq!(
        javascript(
            &web,
            r#"(() => {
                const marker = document.querySelector('.marker');
                marker.id = 'scale-probe';
                // Leave the native scrollbar visible while sampling an
                // unobstructed part of the page, even with enlarged chrome.
                marker.style.right = '40px';
                window.scaleClicks = 0;
                const input = document.createElement('input');
                input.id = 'scale-form-state';
                input.value = 'unsaved synthetic field';
                input.style.position = 'fixed';
                // Keep the preservation probe clear of the lower-right
                // marker sampled for pixels and native pointer input.
                input.style.bottom = '10px';
                input.style.left = '10px';
                input.style.width = '160px';
                document.body.appendChild(input);
                window.scaleDocument = performance.timeOrigin;
                marker.onclick = () => {
                    window.scaleClicks++;
                    marker.style.background =
                        marker.style.background === 'rgb(25, 160, 76)' ? '#d12f85' : '#19a04c';
                };
                return 'ready';
            })()"#,
        ),
        "ready"
    );

    // Keep the original fixed marker and exercise a second marker attached
    // to the document. Set scroll only once, before any scale transitions.
    if scrolled {
        assert_eq!(
            javascript(
                &web,
                r#"(() => {
                    const anchor = document.createElement('div');
                    anchor.style.cssText = 'position:absolute;top:928px;left:256px;width:36px;height:28px;background:#7342bf';
                    document.body.appendChild(anchor);
                    window.scrollTo(0, 800);
                    return String(window.scrollY);
                })()"#
            ),
            "800"
        );
    }

    let document_nonce = javascript(&web, "String(window.scaleDocument)");
    let initial_dpr: f64 = javascript(&web, "String(window.devicePixelRatio)")
        .parse()
        .unwrap();
    let original_uri = web.uri();
    let initial_zoom = web.zoom_level();

    // Odd logical dimensions exercise protocol rounding; text enlargement is
    // independent of the monitor's scale in both the desktop and the pane.
    for (index, (size, scale, text_scale)) in steps.iter().copied().enumerate() {
        config.size = size;
        config.text_scale = text_scale;
        host.command(HostCommand::Configure(Box::new(config.clone())));
        host.command(HostCommand::Viewport {
            size,
            scale,
            history_search: None,
        });
        wait_for("logical pane size", || {
            host.window.width() == size[0] as i32 && host.window.height() == size[1] as i32
        });
        let expected = radiance_platform::offscreen::frame_size(size, scale);
        assert_eq!(expected, size.map(|n| (n as f32 * scale).floor() as u32));
        let ratio = f64::from(scale.ceil()) / f64::from(initial_scale.ceil());
        let expected_dpr = initial_dpr * ratio;
        let check_state = || {
            assert_eq!(active_web(&host).as_ref(), Some(&web));
            assert_eq!(web.uri(), original_uri);
            assert_eq!(web.zoom_level(), initial_zoom);
            assert_eq!(
                javascript(&web, "String(window.scaleDocument)"),
                document_nonce
            );
            assert_eq!(
                javascript(&web, "document.getElementById('scale-form-state').value"),
                "unsaved synthetic field"
            );
            assert_eq!(
                javascript(&web, "JSON.stringify([scrollX,scrollY])"),
                if scrolled { "[0,800]" } else { "[0,0]" }
            );
        };
        wait_for("GTK and WebKit adopt actual integer scale", || {
            check_state();
            let dpr: f64 = javascript(&web, "String(window.devicePixelRatio)")
                .parse()
                .unwrap();
            web.scale_factor() == scale.ceil() as i32 && (dpr - expected_dpr).abs() <= 0.01
        });
        eprintln!(
            "scale probe {name}/{index}: logical {size:?}, target pixels {expected:?}, GTK scale {}, WebKit DPR {}",
            web.scale_factor(),
            javascript(&web, "String(window.devicePixelRatio)")
        );

        // Resolve the marker's current position because WebKit can commit a
        // new allocation after GTK finishes resizing or applying text scale.
        let marker = || -> [f32; 2] {
            let center: [f32; 2] = serde_json::from_str(&javascript(
                &web,
                r#"(() => {
                    const r = document.getElementById('scale-probe').getBoundingClientRect();
                    return JSON.stringify([r.x+r.width/2, r.y+r.height/2]);
                })()"#,
            ))
            .unwrap();
            let bounds = web.compute_bounds(&host.window).unwrap();
            [bounds.x() + center[0], bounds.y() + center[1]]
        };
        let mut point = [0.; 2];
        let mut frame = None;
        let mut wait_frame = |color: [u8; 3], snapshot: &str| {
            let label = format!("{name} step {index}: composited marker {color:?}");
            wait_for(&label, || {
                let expected_center = marker().map(|c| c * scale);
                let Some(candidate) = host.sink.take_frame() else {
                    host.panel.widget().queue_draw();
                    return false;
                };
                if [candidate.width, candidate.height] != expected {
                    return false;
                }
                // Inspect the actual marker pixels and their extent, not a
                // particular card gutter (which varies with text size).
                // Require both logical position and physical size to agree.
                let Some(center) = marker_center(&candidate, color, expected_center, scale) else {
                    host.panel.widget().queue_draw();
                    return false;
                };
                if scrolled {
                    let bounds = web.compute_bounds(&host.window).unwrap();
                    // The center is at (256 + 18, 928 - 800 + 14) CSS px.
                    let anchor = [(bounds.x() + 274.) * scale, (bounds.y() + 142.) * scale];
                    if marker_center(&candidate, [115, 66, 191], anchor, scale).is_none() {
                        host.panel.widget().queue_draw();
                        return false;
                    }
                }
                // Click the visible point rather than replaying JavaScript's
                // coordinates; the native input path must agree with it.
                point = center.map(|c| c / scale);
                frame = Some(candidate);
                true
            });
            let frame = frame.take().unwrap();
            if let Some(dir) = std::env::var_os("RADIANCE_GTK_SMOKE_SNAPSHOT") {
                gtk::gdk::MemoryTexture::new(
                    frame.width as i32,
                    frame.height as i32,
                    gtk::gdk::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(frame.rgba),
                    frame.width as usize * 4,
                )
                .save_to_png(std::path::PathBuf::from(dir).join(snapshot))
                .unwrap();
            }
            point
        };

        let before = if index % 2 == 0 {
            [209, 47, 133]
        } else {
            [25, 160, 76]
        };
        let after = if index % 2 == 0 {
            [25, 160, 76]
        } else {
            [209, 47, 133]
        };
        let position = wait_frame(
            before,
            &format!("radiance-fractional-{name}-{index}-before.png"),
        );
        check_state();
        // Hit the same spot through real private Wayland pointer events, not
        // a JavaScript click; the physical buffer is scaled only for display.
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused scale fixture", || host.window.is_active());
        host.command(HostCommand::Input(BrowserInput::Pointer(Some(position))));
        for pressed in [true, false] {
            host.command(HostCommand::Input(BrowserInput::Button {
                button: 1,
                pressed,
            }));
        }
        wait_for("scaled pointer click reaches marker once", || {
            javascript(&web, "String(window.scaleClicks)") == (index + 1).to_string()
        });
        wait_frame(
            after,
            &format!("radiance-fractional-{name}-{index}-after.png"),
        );
        check_state();
        assert_eq!(
            javascript(&web, "String(window.scaleClicks)"),
            (index + 1).to_string()
        );
    }
    host.retire();
}

fn marker_center(
    candidate: &BrowserFrame,
    color: [u8; 3],
    expected_center: [f32; 2],
    scale: f32,
) -> Option<[f32; 2]> {
    let w = candidate.width as usize;
    let h = candidate.height as usize;
    let mut extent = [w, h, 0, 0];
    for (offset, pixel) in candidate.rgba.as_chunks::<4>().0.iter().enumerate() {
        if pixel[..3] == color && pixel[3] == 255 {
            let (x, y) = (offset % w, offset / w);
            extent[0] = extent[0].min(x);
            extent[1] = extent[1].min(y);
            extent[2] = extent[2].max(x + 1);
            extent[3] = extent[3].max(y + 1);
        }
    }
    let center = [
        (extent[2] + extent[0]) as f32 / 2.,
        (extent[3] + extent[1]) as f32 / 2.,
    ];
    if extent[2] <= extent[0]
        || extent[3] <= extent[1]
        || ((extent[2] - extent[0]) as f32 - 36. * scale).abs() > 3.
        || ((extent[3] - extent[1]) as f32 - 28. * scale).abs() > 3.
        || (center[0] - expected_center[0]).abs() > 3.
        || (center[1] - expected_center[1]).abs() > 3.
    {
        return None;
    }
    Some(center)
}
