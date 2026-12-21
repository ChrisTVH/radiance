use super::{
    labels::{CachedRow, compact_eta, scheduled_labels},
    table::{has_hidden_sort_column, table_columns},
    viewport::{ROW_STRIDE, VIRTUALIZE_AFTER, history_viewport, window_for},
};
use crate::{
    app::{App, Entry, Message},
    profile::{formats::Category, scheduled::Scheduled},
};
use iced::Pixels;
use radiance_core::download::{DownloadId, State};
use radiance_desktop::i18n::Language;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

#[test]
fn hidden_history_columns_use_the_same_projection_at_regular_and_compact_widths() {
    let mut visible = crate::profile::preferences::HistoryLayout::default();
    assert!(!has_hidden_sort_column(visible));
    visible.set_column(4, false); // ETA has no sorting action.
    assert!(!has_hidden_sort_column(visible));
    visible.set_column(4, true);
    visible.set_column(3, false);
    visible.set_column(5, false);
    assert!(has_hidden_sort_column(visible));
    assert_eq!(
        table_columns(true, visible).collect::<Vec<_>>(),
        vec![(0, 3)]
    );
    assert_eq!(
        table_columns(false, visible)
            .map(|(index, _)| index)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 4, 6]
    );
}

#[test]
fn history_labels_keep_stable_cells_when_visible_progress_changes() {
    use crate::runtime::worker::Engine;
    use radiance_core::download::{Download, PauseReason};
    let app = App::with_profile(Engine::Real, None);
    let now = Instant::now();
    let mut entry = Entry {
        transfer: Download::restore_history(
            DownloadId(1),
            400,
            Some(1000),
            Some(SystemTime::UNIX_EPOCH),
            State::Paused(PauseReason::Shutdown),
        )
        .unwrap(),
        name: "file\nname.zip".into(),
        description: "example".into(),
        category: Category::Archive,
        category_override: None,
        path: None,
        retained: None,
        telemetry: Default::default(),
    };
    let mut cached = CachedRow::default();
    let first = cached.labels(&app, &entry, now);
    assert_eq!(&*first[0], "file name.zip");
    let update = |bytes| {
        Download::restore_history(
            DownloadId(1),
            bytes,
            Some(1000),
            Some(SystemTime::UNIX_EPOCH),
            State::Paused(PauseReason::Shutdown),
        )
        .unwrap()
    };
    entry.transfer = update(401);
    let unchanged = cached.labels(&app, &entry, now);
    assert!(first.iter().zip(unchanged).all(|(a, b)| Arc::ptr_eq(a, &b)));
    entry.transfer = update(410);
    let changed = cached.labels(&app, &entry, now);
    for (index, (before, after)) in first.iter().zip(changed).enumerate() {
        assert_eq!(Arc::ptr_eq(before, &after), index != 3);
    }
}

#[test]
fn compact_eta_does_not_change_the_reported_duration() {
    let language = Language::Spanish;
    for millis in [
        0, 999, 60_000, 3_599_999, 3_600_001, 12_344_567, 86_399_999, 86_420_919,
    ] {
        let duration = Duration::from_millis(millis);
        assert_eq!(
            language.format_history_duration(duration),
            language.format_history_duration(Duration::from_secs(compact_eta(duration))),
        );
    }
}

#[test]
fn window_covers_the_viewport_and_bounds_work_independently_of_history_size() {
    const COUNT: usize = 5_000;
    let viewport = 517.0;
    for offset in [0.0, 0.25, 200.0, 37_891.9, 97_485.0, 175_000.0] {
        let window = window_for(COUNT, offset, viewport);
        let start = offset.min(COUNT as f32 * ROW_STRIDE - viewport);
        let first = (start / ROW_STRIDE).floor() as usize;
        let last = ((start + viewport) / ROW_STRIDE).ceil() as usize;
        assert!(window.start <= first && window.end >= last);
        assert!(window.len() <= 28, "{window:?}");
    }
    assert_eq!(window_for(0, 10_000.0, viewport), 0..0);
    assert_eq!(window_for(2, 10_000.0, viewport), 0..2);
    assert_eq!(
        window_for(COUNT, f32::NAN, viewport),
        window_for(COUNT, 0.0, viewport)
    );
}

#[test]
fn switching_history_filters_between_rows_and_empty_reuses_a_safe_widget_tree() {
    use crate::{
        app::StatusFilter,
        runtime::worker::{Demo, Engine},
        ui::telemetry::Telemetry,
    };
    use iced::{
        Color, Font, Rectangle, Renderer, Size, Theme,
        advanced::{
            Layout, Renderer as _, layout, mouse, renderer, renderer::Headless, widget::Tree,
        },
        futures::FutureExt,
    };
    use radiance_core::download::{Download, PauseReason};

    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    let size = Size::new(1110.0, 720.0);
    let viewport = Rectangle::with_size(size);
    let limits = layout::Limits::new(Size::ZERO, size);

    for count in [1_u64, 80] {
        let mut app = App::new(Engine::Demo(Demo::Complete));
        app.entries.extend((1..=count).map(|id| {
            Entry {
                transfer: Download::restore_history(
                    DownloadId(id),
                    8,
                    Some(8),
                    None,
                    State::Completed,
                )
                .unwrap(),
                name: format!("fixture-{id}.zip"),
                category: Category::Archive,
                description: String::new(),
                path: None,
                retained: None,
                telemetry: Telemetry::default(),
                category_override: None,
            }
        }));

        let mut tree = Tree::empty();
        let mut render = |app: &App| {
            let mut ui = super::super::view(app);
            tree.diff(ui.as_widget());
            let widget = ui.as_widget_mut();
            let geometry = widget.layout(&mut tree, &renderer, &limits);
            renderer.reset(viewport);
            widget.draw(
                &tree,
                &mut renderer,
                &Theme::Dark,
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                Layout::new(&geometry),
                mouse::Cursor::Unavailable,
                &viewport,
            );
        };
        render(&app);
        if count > VIRTUALIZE_AFTER as u64 {
            let _ = app.update(Message::HistoryScrolled(520.0));
            render(&app);
        }
        let _ = app.update(Message::Filter(StatusFilter::Unfinished));
        assert!(app.visible_entries().is_empty());
        assert_eq!(app.history_scroll_y.get(), 0.0);
        render(&app);

        app.entries[0].transfer = Download::restore_history(
            DownloadId(1),
            4,
            Some(8),
            None,
            State::Paused(PauseReason::Shutdown),
        )
        .unwrap();
        assert_eq!(app.visible_entries().len(), 1);
        render(&app);
        let _ = app.update(Message::Filter(StatusFilter::Finished));
        assert_eq!(app.visible_entries().len(), count as usize - 1);
        render(&app);
        let _ = app.update(Message::Filter(StatusFilter::All));
        assert_eq!(app.visible_entries().len(), count as usize);
        render(&app);

        let _ = app.update(Message::Search("does not match".into()));
        assert!(app.visible_entries().is_empty());
        render(&app);
        let _ = app.update(Message::Search(String::new()));
        render(&app);

        let _ = app.update(Message::Category(Some(Category::Music)));
        assert!(app.visible_entries().is_empty());
        render(&app);
        let _ = app.update(Message::Category(Some(Category::Archive)));
        assert_eq!(app.visible_entries().len(), count as usize);
        render(&app);
    }
}

#[test]
fn wheel_scroll_keeps_the_full_extent_of_a_virtualized_history() {
    use crate::{runtime::worker::Engine, ui::telemetry::Telemetry};
    use iced::{
        Event, Font, Point, Rectangle, Renderer, Size,
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    use radiance_core::download::Download;

    let mut app = App::new(Engine::Demo(crate::runtime::worker::Demo::Complete));
    let count = 500_u64;
    app.entries.extend((0..count).map(|index| {
        Entry {
            transfer: Download::restore_history(
                DownloadId(index + 1),
                8,
                Some(8),
                None,
                State::Completed,
            )
            .unwrap(),
            name: format!("fixture-{index:03}.zip"),
            category: Category::Archive,
            description: "Synthetic history entry".into(),
            path: None,
            retained: None,
            telemetry: Telemetry::default(),
            category_override: None,
        }
    }));
    let pending = Scheduled {
        recurrence: crate::app::schedule_time::Recurrence::Once,
        id: 9001,
        when: 1_800_000_000,
        url: "https://example.invalid/pendiente.zip".into(),
        destination: "/tmp".into(),
        description: String::new(),
        category: Some(Category::Archive),
        configured_destination: false,
        launched: false,
        name_probe: None,
    };
    let labels = scheduled_labels(&app, &pending);
    assert_eq!(&*labels[5], "—", "a queued job has no previous attempt");
    let queued = [&pending];
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    let size = Size::new(850.0, 517.0);
    let mut messages = Vec::new();
    let mut tree = {
        let visible = app.history_order();
        let mut element = history_viewport(
            &app,
            &visible,
            &queued,
            app.language.catalog(),
            app.appearance.palette(),
            size.height,
            false,
        );
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let geometry = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        assert_eq!(
            geometry.children()[0].size().height,
            (count + 1) as f32 * ROW_STRIDE
        );
        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -1.0 },
        });
        let mut shell = Shell::new(&mut messages);
        shell.capture_event();
        widget.update(
            &mut tree,
            &wheel,
            Layout::new(&geometry),
            mouse::Cursor::Available(Point::new(80.0, 150.0)),
            &renderer,
            &mut clipboard::Null,
            &mut shell,
            &Rectangle::with_size(size),
        );
        assert!(shell.is_empty());
        assert_eq!(app.history_scroll_y.get(), 0.0);

        let mut shell = Shell::new(&mut messages);
        widget.update(
            &mut tree,
            &wheel,
            Layout::new(&geometry),
            mouse::Cursor::Available(Point::new(80.0, 150.0)),
            &renderer,
            &mut clipboard::Null,
            &mut shell,
            &Rectangle::with_size(size),
        );
        assert!(shell.is_empty(), "same window must not reach App::update");
        assert_eq!(
            shell.redraw_request(),
            iced::window::RedrawRequest::NextFrame
        );
        assert_eq!(app.history_scroll_y.get(), 1.0);
        widget.update(
            &mut tree,
            &Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -720.0 },
            }),
            Layout::new(&geometry),
            mouse::Cursor::Available(Point::new(80.0, 150.0)),
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &Rectangle::with_size(size),
        );
        tree
    };
    assert_eq!(messages.len(), 1);
    for message in messages {
        let _ = app.update(message);
    }
    assert!(app.history_scroll_y.get() > 500.0);
    assert!(window_for(count as usize, app.history_scroll_y.get(), size.height).start > 0);
    let visible = app.history_order();
    let mut element = history_viewport(
        &app,
        &visible,
        &queued,
        app.language.catalog(),
        app.appearance.palette(),
        size.height,
        false,
    );
    let widget = element.as_widget_mut();
    tree.diff(&*widget);
    let geometry = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
    assert_eq!(
        geometry.children()[0].size().height,
        (count + 1) as f32 * ROW_STRIDE
    );
}
