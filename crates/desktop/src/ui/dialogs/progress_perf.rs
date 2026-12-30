use super::progress::{Mode, Snapshot, view};
use crate::ui::telemetry::LaneSample;
use iced::{
    Color, Font, Pixels, Rectangle, Renderer, Size, Theme,
    advanced::{Layout, Renderer as _, layout, mouse, renderer, renderer::Headless, widget::Tree},
    futures::FutureExt,
};
use radiance_desktop::{
    ConnectionPhase, ConnectionProgress, MAX_CONNECTIONS,
    i18n::{ByteUnits, Language},
    theme::Appearance,
};
use std::{
    hint::black_box,
    time::{Duration, Instant},
};

// Reproduce the expanded 59% progress dialog without a display, network or user profile.
// Run with: cargo test -p radiance-desktop --bin radiance progress_dialog_cpu -- --ignored --nocapture
#[test]
#[ignore = "manual software-renderer benchmark; timing depends on the machine"]
fn progress_dialog_cpu() {
    const SIZE: Size<u32> = Size::new(1110, 720);
    const WARMUP: usize = 6;
    const FRAMES: usize = 31;
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer must initialize without a display");
    let logical_size = Size::new(SIZE.width as f32, SIZE.height as f32);
    let viewport = Rectangle::with_size(logical_size);
    let colors = *Appearance::Dark.colors();
    let theme = Theme::Dark;
    let style = renderer::Style {
        text_color: crate::color(colors.text),
    };

    for connections in [4, MAX_CONNECTIONS as u8] {
        let total = 4_000_000_000;
        let lane_bytes = 80_000_000;
        let snapshot = Snapshot {
            name: "radiance-render-fixture.iso",
            status: "Descargando",
            received: total * 59 / 100,
            units: ByteUnits::Iec,
            connections,
            lanes: Some(std::array::from_fn(|index| {
                (index < usize::from(connections)).then(|| {
                    let start = index as u64 * lane_bytes;
                    LaneSample {
                        progress: ConnectionProgress {
                            index: index as u8,
                            start,
                            end: start + lane_bytes,
                            received: lane_bytes * (30 + (index as u64 % 4) * 15) / 100,
                            phase: ConnectionPhase::Receiving,
                        },
                        previous_attempt: false,
                    }
                })
            })),
            total: Some(total),
            checkpoint: Some(total * 55 / 100),
            segmented: false,
            speed: Some(18_000_000),
            remaining: Some(Duration::from_secs(91)),
            diagnostic: None,
            diagnostic_is_warning: false,
            mode: Mode::Receiving,
            show_details: true,
            can_pause: true,
            cancel_only: false,
            can_resume: false,
            can_change_link: false,
            can_cancel: true,
            show_redownload: false,
            can_redownload: false,
            show_location: false,
            can_location: false,
            location_feedback: None,
        };
        let mut element = view(snapshot, Language::Spanish, colors);
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let geometry = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, logical_size),
        );

        let mut render_frame = || {
            renderer.reset(viewport);
            widget.draw(
                &tree,
                &mut renderer,
                &theme,
                &style,
                Layout::new(&geometry),
                mouse::Cursor::Unavailable,
                &viewport,
            );
            <Renderer as Headless>::screenshot(&mut renderer, SIZE, 1.0, Color::BLACK)
        };
        let expected = render_frame();
        assert_eq!(
            expected.len(),
            SIZE.width as usize * SIZE.height as usize * 4
        );
        for _ in 0..WARMUP {
            black_box(render_frame());
        }

        let mut timings: Vec<_> = (0..FRAMES)
            .map(|_| {
                let started = Instant::now();
                let frame = black_box(render_frame());
                let elapsed = started.elapsed();
                assert_eq!(
                    frame, expected,
                    "every measured frame must render identically"
                );
                elapsed
            })
            .collect();
        timings.sort_unstable();
        println!(
            "tiny-skia, {connections} connections, {FRAMES} frames: median {:.2?}, p90 {:.2?}",
            timings[FRAMES / 2],
            timings[FRAMES * 9 / 10],
        );
    }
}

// Run with: cargo test -p radiance-desktop --bin radiance history_view_cpu -- --ignored --nocapture
#[test]
#[ignore = "manual software-renderer benchmark; timing depends on the machine"]
fn history_view_cpu() {
    use crate::{
        app::{App, Entry},
        profile::formats::Category,
        runtime::worker::Engine,
        ui::telemetry::Telemetry,
    };
    use radiance_core::download::{Command, Download, DownloadId, PauseReason, State};
    use std::time::SystemTime;

    const SIZE: Size<u32> = Size::new(1110, 720);
    const WARMUP: usize = 3;
    const FRAMES: usize = 9;
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer must initialize without a display");
    let logical_size = Size::new(SIZE.width as f32, SIZE.height as f32);
    let viewport = Rectangle::with_size(logical_size);
    let theme = Theme::Dark;

    for (rows, live) in [(1, false), (40, false), (1, true)] {
        let mut app = App::with_profile(Engine::Real, None);
        app.language = Language::Spanish;
        let style = renderer::Style {
            text_color: crate::color(app.appearance.palette().text),
        };
        app.entries.extend((0..rows).map(|index| {
            let state = match index % 3 {
                0 if !live => State::Completed,
                _ => State::Paused(PauseReason::Shutdown),
            };
            let total = 400_000_000;
            let received = if state == State::Completed {
                total
            } else {
                total * 59 / 100
            };
            let mut transfer = Download::restore_history(
                DownloadId(index + 1),
                received,
                Some(total),
                Some(SystemTime::UNIX_EPOCH + Duration::from_secs(index)),
                state,
            ).expect("valid synthetic history state");
            if live {
                transfer.command(Command::Resume, SystemTime::UNIX_EPOCH).unwrap();
            }
            Entry {
                transfer,
                name: format!(
                    "radiance-render-history-fixture-{index:02}-long-file-name-for-a-narrow-cell.iso"
                ),
                category: Category::Archive,
                description: "Synthetic rendering benchmark".to_owned(),
                path: None,
                retained: None,
                telemetry: Telemetry::default(),
                single_attempt: false,
                category_override: None,
            }
        }));
        let mut element = crate::ui::views::view(&app);
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let geometry = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, logical_size),
        );
        let mut render_frame = || {
            renderer.reset(viewport);
            widget.draw(
                &tree,
                &mut renderer,
                &theme,
                &style,
                Layout::new(&geometry),
                mouse::Cursor::Unavailable,
                &viewport,
            );
            <Renderer as Headless>::screenshot(&mut renderer, SIZE, 1.0, Color::BLACK)
        };
        let expected = render_frame();
        assert_eq!(
            expected.len(),
            SIZE.width as usize * SIZE.height as usize * 4
        );
        for _ in 0..WARMUP {
            black_box(render_frame());
        }

        let mut timings: Vec<_> = (0..FRAMES)
            .map(|_| {
                let started = Instant::now();
                let frame = black_box(render_frame());
                let elapsed = started.elapsed();
                assert_eq!(
                    frame, expected,
                    "every measured frame must render identically"
                );
                elapsed
            })
            .collect();
        timings.sort_unstable();
        println!(
            "tiny-skia history, {rows} rows (active={live}), {FRAMES} frames: median {:.2?}, p90 {:.2?}",
            timings[FRAMES / 2],
            timings[FRAMES * 9 / 10],
        );
    }
}
