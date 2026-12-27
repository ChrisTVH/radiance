static SPANISH: radiance_desktop::i18n::Language = radiance_desktop::i18n::Language::Spanish;
use super::{
    labels::{CachedRow, compact_eta, scheduled_labels},
    table::{has_hidden_sort_column, table_columns, table_header, table_row},
    viewport::{ROW_STRIDE, VIRTUALIZE_AFTER, history_viewport, window_for},
};
use crate::{
    app::{App, Entry, Message, SortColumn},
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
    assert_eq!(table_columns(true, visible).collect::<Vec<_>>(), vec![0]);
    assert_eq!(
        table_columns(false, visible).collect::<Vec<_>>(),
        vec![0, 1, 2, 4, 6]
    );
}

#[test]
fn header_and_body_share_column_geometry_without_wasting_label_space() {
    use crate::runtime::worker::{Demo, Engine};
    use iced::{
        Element, Font, Rectangle, Renderer, Size,
        advanced::{
            Layout, layout,
            renderer::Headless,
            text::{self, Paragraph as _, Renderer as _},
            widget::Tree,
        },
        futures::FutureExt,
    };

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    let mut app = App::new(Engine::Demo(Demo::Complete));
    let colors = app.appearance.palette();
    let bounds = |mut element: Element<'static, Message>, width: f32| {
        let mut tree = Tree::new(element.as_widget());
        let limits = layout::Limits::new(Size::ZERO, Size::new(width, 100.0));
        let node = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        Layout::new(&node)
            .child(0)
            .children()
            .map(|child| child.bounds())
            .collect::<Vec<Rectangle>>()
    };

    let mut overflow = Vec::new();
    for language in [Language::English, Language::Spanish] {
        let catalog = language.catalog();
        for narrow in [false, true] {
            for hidden in [false, true] {
                let mut preferences = crate::profile::preferences::HistoryLayout::default();
                if hidden {
                    preferences.set_column(2, false);
                    preferences.set_column(3, false);
                }
                app.preferences.history_layout = preferences;
                let width = if narrow { 240.0 } else { 805.0 };
                let header = bounds(table_header(&app, catalog, colors, narrow), width);
                let body = bounds(
                    table_row(
                        std::array::from_fn(|_| Arc::from("Example")),
                        narrow,
                        preferences,
                    ),
                    width,
                );
                assert_eq!(header.len(), table_columns(narrow, preferences).count());
                assert_eq!(header.len(), body.len());
                for (head, cell) in header.iter().zip(&body) {
                    assert!((head.x - cell.x).abs() < 0.01);
                    assert!((head.width - cell.width).abs() < 0.01);
                }
                for pair in header.windows(2) {
                    assert!((pair[1].x - pair[0].x - pair[0].width - 10.0).abs() < 0.01);
                }
                assert!((header[0].x - 4.0).abs() < 0.01);
                let last = header.last().unwrap();
                assert!((last.x + last.width - (width - 4.0)).abs() < 0.01);

                // Reserve space for either sort arrow. Check the actual shaped
                // heading rather than assuming equal widths are readable.
                for (index, cell) in table_columns(narrow, preferences).zip(&header) {
                    let mut label = catalog.columns[index].to_string();
                    if index == 5 {
                        label.push_str(" (UTC)");
                    }
                    if SortColumn::BY_HEADER[index].is_some() {
                        label.push_str(" ↓");
                    }
                    let paragraph =
                        <<Renderer as text::Renderer>::Paragraph>::with_text(text::Text {
                            content: &label,
                            bounds: Size::new(f32::INFINITY, 18.0),
                            size: Pixels(13.0),
                            line_height: Pixels(18.0).into(),
                            font: renderer.default_font(),
                            align_x: text::Alignment::Default,
                            align_y: iced::alignment::Vertical::Center,
                            shaping: text::Shaping::Advanced,
                            wrapping: text::Wrapping::None,
                        });
                    if cell.width < paragraph.min_width() {
                        overflow.push(format!(
                            "{label:?} at {width} px requires {} px but has {} px",
                            paragraph.min_width(),
                            cell.width,
                        ));
                    }
                }
                if !narrow && !hidden {
                    assert!(header[0].width > header[1].width);
                    assert!(header[5].width > header[3].width);
                }
            }
        }
    }
    assert!(
        overflow.is_empty(),
        "History headings exceed their allocated width:\n{}",
        overflow.join("\n")
    );
}

#[test]
fn intermediate_headers_keep_sort_direction_and_accept_clicks() {
    use crate::runtime::worker::{Demo, Engine};
    use iced::{
        Event, Font, Point, Rectangle, Renderer, Size, Vector,
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
    app.sort = SortColumn::LastAttempt;
    // Table widths at 640, 740 and 900 logical window pixels, after the
    // outer padding (52), rail and divider (66), and table padding (38).
    for width in [484.0, 584.0, 744.0] {
        let viewport = Rectangle::with_size(Size::new(width, 250.0));
        let mut header = table_header(&app, SPANISH.catalog(), app.appearance.palette(), false);
        let widget = header.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        let cell = layout.child(0).child(5);
        let title = cell.child(0).child(0);
        let name = title.child(0).bounds();
        let marker = title.child(1).bounds();
        assert!(name.width > 0.0 && marker.width >= 5.0);
        assert!(marker.x >= name.x + name.width - 0.01);
        assert!(marker.x + marker.width <= cell.bounds().x + cell.bounds().width + 0.01);
        let cursor = mouse::Cursor::Available(Point::new(marker.center_x(), marker.center_y()));
        let mut messages = Vec::new();
        for event in [
            Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            widget.update(
                &mut tree,
                &event,
                layout,
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        assert!(matches!(
            messages.as_slice(),
            [Message::Sort(SortColumn::LastAttempt)]
        ));
        assert!(
            widget
                .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
                .is_some()
        );
    }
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
        single_attempt: false,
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
                single_attempt: false,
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
            single_attempt: false,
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
        browser: None,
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

#[test]
fn keyboard_history_reveals_a_virtual_row_without_selecting_until_activation() {
    use crate::{
        runtime::worker::{Demo, Engine},
        ui::{
            interaction::{Role, Semantic},
            telemetry::Telemetry,
        },
    };
    use iced::{
        Event, Font, Rectangle, Renderer, Size,
        advanced::{
            Layout, Shell, clipboard, layout, mouse,
            renderer::Headless,
            widget::{Id, Operation, Tree, operation::Focusable},
        },
        futures::FutureExt,
        keyboard,
    };
    use radiance_core::download::Download;

    #[derive(Default)]
    struct FocusRows {
        focus: usize,
        rows: usize,
    }
    impl Operation for FocusRows {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            assert_eq!(id, Some(&Id::new("radiance.history.rows")));
            self.focus += 1;
            state.focus();
        }
        fn custom(&mut self, _: Option<&Id>, _: Rectangle, value: &mut dyn std::any::Any) {
            if value
                .downcast_ref::<Semantic>()
                .is_some_and(|s| s.role == Role::Row)
            {
                self.rows += 1;
            }
        }
    }

    let press = |key, code| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            wayland_keyboard: None,
            key: keyboard::Key::Named(key),
            modified_key: keyboard::Key::Named(key),
            physical_key: keyboard::key::Physical::Code(code),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    };
    let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
    app.entries.extend((1..=200).map(|id| Entry {
        transfer:
            Download::restore_history(DownloadId(id), 8, Some(8), None, State::Completed).unwrap(),
        name: format!("fixture-{id:03}.zip"),
        category: Category::Archive,
        description: "Not an accessible filename".into(),
        path: None,
        retained: None,
        telemetry: Telemetry::default(),
        single_attempt: false,
        category_override: None,
    }));
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    let size = Size::new(850.0, 517.0);
    let viewport = Rectangle::with_size(size);
    let limits = layout::Limits::new(Size::ZERO, size);
    let mut tree = Tree::empty();
    let mut messages = Vec::new();
    let visible = app.history_order();
    let final_id = app.entries[*visible.last().unwrap()].transfer.id();
    {
        let mut element = history_viewport(
            &app,
            &visible,
            &[],
            app.language.catalog(),
            app.appearance.palette(),
            size.height,
            false,
        );
        tree.diff(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &limits);
        let mut inspect = FocusRows::default();
        widget.operate(&mut tree, Layout::new(&node), &renderer, &mut inspect);
        assert_eq!(inspect.focus, 1, "only the list is a Tab stop");
        assert!(inspect.rows < VIRTUALIZE_AFTER);
        widget.update(
            &mut tree,
            &press(keyboard::key::Named::End, keyboard::key::Code::End),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        assert!(app.history_scroll_y.get() > ROW_STRIDE * 100.0);
        assert!(app.selected.is_none());
        assert!(
            messages
                .iter()
                .all(|message| matches!(message, Message::HistoryScrolled(_)))
        );
        assert!(!messages.is_empty());
    }
    for message in messages.drain(..) {
        let _ = app.update(message);
    }
    {
        let visible = app.history_order();
        let mut element = history_viewport(
            &app,
            &visible,
            &[],
            app.language.catalog(),
            app.appearance.palette(),
            size.height,
            false,
        );
        tree.diff(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &limits);
        let mut inspect = FocusRows::default();
        widget.operate(&mut tree, Layout::new(&node), &renderer, &mut inspect);
        assert_eq!(inspect.focus, 1);
        assert!(inspect.rows < VIRTUALIZE_AFTER);
        widget.update(
            &mut tree,
            &press(keyboard::key::Named::Enter, keyboard::key::Code::Enter),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        assert!(matches!(&messages[..], [Message::Select(id)] if *id == final_id));
    }
}
