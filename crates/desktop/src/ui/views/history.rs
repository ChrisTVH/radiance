use super::{HEADING, flat_panel, flat_scrollbar, line};
use crate::{
    app::{App, Entry, Message, SortColumn},
    color,
    profile::formats::Category,
    ui::{
        components::hatched_rule,
        dialogs,
        presentation::transfer::{status_label, transfer_estimates},
    },
};
use iced::{
    Element, Length, Pixels,
    widget::{Row, Space, button, column, container, keyed_column, responsive, scrollable, text},
};
use radiance_core::download::{DownloadId, Failure, State};
use radiance_desktop::{
    i18n::{ByteUnits, Catalog, Language},
    theme::Colors,
};

pub(crate) const HISTORY_SCROLL: &str = "downloads-history";
const ROW_PADDING: u16 = 8;
const ROW_HEIGHT: f32 = dialogs::marquee::HISTORY_CELL_HEIGHT + 2.0 * ROW_PADDING as f32;
const ROW_STRIDE: f32 = ROW_HEIGHT + 1.0;
const OVERSCAN: usize = 6;
const VIRTUALIZE_AFTER: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RowKey {
    Before,
    Entry(DownloadId),
    After,
    Empty,
}

fn window_for(count: usize, offset: f32, viewport: f32) -> std::ops::Range<usize> {
    let viewport = if viewport.is_finite() {
        viewport.max(0.0)
    } else {
        720.0
    };
    let max_offset = (count as f32 * ROW_STRIDE - viewport).max(0.0);
    let offset = if offset.is_finite() {
        offset.clamp(0.0, max_offset)
    } else {
        0.0
    };
    let first = (offset / ROW_STRIDE).floor() as usize;
    let last = ((offset + viewport) / ROW_STRIDE).ceil() as usize;
    first.saturating_sub(OVERSCAN).min(count)..last.saturating_add(OVERSCAN).min(count)
}

pub(super) fn view<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let header = table_header(app, catalog, colors);
    // Sort and filter once per view; build and measure widgets only for the
    // viewport plus a few adjacent rows, not for every saved download.
    let visible = app.visible_entries();
    let list = responsive(move |viewport| {
        history_viewport(app, &visible, catalog, colors, viewport.height)
    });
    container(
        column![
            text(catalog.history)
                .font(HEADING)
                .size(30)
                .line_height(Pixels(38.0))
                .color(color(colors.text)),
            hatched_rule(colors),
            dialogs::flat_input(catalog.search, &app.query, colors)
                .on_input_maybe((!app.has_modal()).then_some(Message::Search)),
            header,
            line(colors),
            list,
        ]
        .spacing(5),
    )
    .padding([15, 19])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(flat_panel(colors))
    .into()
}

fn history_viewport<'a>(
    app: &'a App,
    visible: &[&Entry],
    catalog: &'static Catalog,
    colors: Colors,
    height: f32,
) -> Element<'a, Message> {
    // Iced 0.14 reconciles keyed children by calling their widget diff directly.
    // Keep every child rooted in a Column so its nested widgets are type-checked
    // when a row is replaced by an empty message or a virtual scroll spacer.
    let mut rows =
        keyed_column(std::iter::empty::<(RowKey, Element<'static, Message>)>()).width(Length::Fill);
    // Small histories can let Scrollable handle wheel motion entirely within
    // the widget without publishing viewport messages to the application.
    let virtualized = visible.len() > VIRTUALIZE_AFTER;
    let window = if virtualized {
        window_for(visible.len(), app.history_scroll_y, height)
    } else {
        0..visible.len()
    };
    if window.start != 0 {
        rows = rows.push(
            RowKey::Before,
            column![Space::new().height(window.start as f32 * ROW_STRIDE)],
        );
    }
    let now = std::time::Instant::now();
    for entry in &visible[window.clone()] {
        let id = entry.transfer.id();
        let selected = app.selected == Some(id);
        let (_, remaining) = transfer_estimates(app, entry, now);
        let mut values = history_cells(entry, app.language, app.preferences.units, remaining);
        if let Some(warning) = app.completed_file_warning(entry) {
            values[3] = warning.into();
        } else if app.cancel_in_progress(id) {
            values[3] = if app.language == Language::Spanish {
                "Deteniendo para eliminar…"
            } else {
                "Stopping to delete…"
            }
            .into();
        }
        let row = button(table_row(values))
            .width(Length::Fill)
            .padding(0)
            .style(move |_, state| history_row_style(colors, state, selected))
            .on_press_maybe((!app.has_modal()).then_some(Message::Select(id)));
        rows = rows.push(RowKey::Entry(id), column![row, line(colors)]);
    }
    let remaining = visible.len() - window.end;
    if remaining != 0 {
        rows = rows.push(
            RowKey::After,
            column![Space::new().height(remaining as f32 * ROW_STRIDE)],
        );
    }
    if visible.is_empty() {
        rows = rows.push(
            RowKey::Empty,
            column![
                container(
                    text(catalog.no_downloads)
                        .size(15)
                        .color(color(colors.muted)),
                )
                .padding([17, 4])
            ],
        );
    }
    let content = scrollable(rows)
        .id(HISTORY_SCROLL)
        .height(Length::Fill)
        .style(flat_scrollbar(colors));
    if virtualized {
        content
            .on_scroll(|viewport| Message::HistoryScrolled(viewport.absolute_offset().y))
            .into()
    } else {
        content.into()
    }
}

fn table_header(app: &App, catalog: &'static Catalog, colors: Colors) -> Element<'static, Message> {
    let mut row = Row::new().spacing(10).width(Length::Fill);
    for ((label, key), portions) in catalog
        .columns
        .into_iter()
        .zip(SortColumn::BY_HEADER)
        .zip([4, 2, 2, 3, 2, 3, 3])
    {
        let label = if key == Some(SortColumn::LastAttempt) {
            format!("{label} (UTC)")
        } else {
            label.to_owned()
        };
        let title = if key == Some(app.sort) {
            format!("{label} {}", if app.descending { "↓" } else { "↑" })
        } else {
            label
        };
        let cell = button(text(title).size(13))
            .padding(0)
            .width(Length::Fill)
            .style(move |_, state| button::Style {
                text_color: color(if state == button::Status::Hovered {
                    colors.action_hover
                } else {
                    colors.muted
                }),
                ..button::Style::default()
            })
            .on_press_maybe(key.filter(|_| !app.has_modal()).map(Message::Sort));
        row = row.push(container(cell).width(Length::FillPortion(portions)));
    }
    container(row).padding([9, 4]).width(Length::Fill).into()
}

pub(super) fn history_row_style(
    colors: Colors,
    state: button::Status,
    selected: bool,
) -> button::Style {
    let ink = match (selected, state) {
        (_, button::Status::Hovered | button::Status::Pressed) => colors.action_hover,
        (true, _) => colors.action,
        _ => colors.text,
    };
    button::Style {
        text_color: color(ink),
        snap: true,
        ..button::Style::default()
    }
}

fn table_row(values: [String; 7]) -> Element<'static, Message> {
    let mut row = Row::new().spacing(10).width(Length::Fill);
    for (value, portions) in values.into_iter().zip([4, 2, 2, 3, 2, 3, 3]) {
        row = row.push(
            container(dialogs::marquee::history_cell(value))
                .width(Length::FillPortion(portions))
                .clip(true),
        );
    }
    container(row)
        .padding([ROW_PADDING, 4])
        .height(ROW_HEIGHT)
        .width(Length::Fill)
        .into()
}

pub(super) fn history_cells(
    entry: &Entry,
    language: Language,
    units: ByteUnits,
    remaining: Option<std::time::Duration>,
) -> [String; 7] {
    let mut values = cells(entry, language, units);
    if let Some(remaining) = remaining {
        values[4] = language.format_history_duration(remaining);
    }
    if let Some(short) = entry
        .transfer
        .last_attempt()
        .and_then(|time| language.format_history_date(time))
    {
        values[5] = short;
    }
    values
}

pub(crate) fn cells(entry: &Entry, language: Language, units: ByteUnits) -> [String; 7] {
    let catalog = language.catalog();
    let value_or_unknown = |value: Option<String>| value.unwrap_or_else(|| "—".into());
    let state = entry.transfer.state();
    let progress = entry.transfer.progress();
    let received = entry
        .telemetry
        .display_received(progress.received(), state == State::Downloading);
    let status = status_label(state, catalog);
    let category = Category::ALL
        .iter()
        .position(|category| *category == entry.category)
        .map_or(6, |index| index + 1);
    let date = entry
        .transfer
        .last_attempt()
        .and_then(|time| language.format_date(time));
    [
        entry.name.clone(),
        catalog.categories[category].to_owned(),
        value_or_unknown(
            entry
                .transfer
                .progress()
                .total()
                .map(|size| language.format_byte_size(size, units)),
        ),
        if matches!(
            state,
            State::Downloading
                | State::WaitingToRetry
                | State::Paused(_)
                | State::Failed(Failure::TransientNetwork | Failure::SourceUnavailable)
        ) && received > 0
        {
            let detail = match progress.total() {
                Some(total) if total > 0 => {
                    let percent = u128::from(received) * 100 / u128::from(total);
                    format!("{}%", language.format_number(percent as u64))
                }
                _ => language.format_byte_size(received, units),
            };
            format!("{status} · {detail}")
        } else {
            status.to_owned()
        },
        "—".to_owned(),
        value_or_unknown(date),
        entry.description.clone(),
    ]
}

#[cfg(test)]
mod viewport_tests {
    use super::*;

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

        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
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
            assert_eq!(app.history_scroll_y, 0.0);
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
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless software renderer");
        let size = Size::new(850.0, 517.0);
        let mut messages = Vec::new();
        let mut tree = {
            let visible = app.visible_entries();
            let mut element = history_viewport(
                &app,
                &visible,
                app.language.catalog(),
                app.appearance.palette(),
                size.height,
            );
            let widget = element.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            let geometry =
                widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            assert_eq!(
                geometry.children()[0].size().height,
                count as f32 * ROW_STRIDE
            );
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
        for message in messages {
            let _ = app.update(message);
        }
        assert!(app.history_scroll_y > 500.0);
        assert!(window_for(count as usize, app.history_scroll_y, size.height).start > 0);
        let visible = app.visible_entries();
        let mut element = history_viewport(
            &app,
            &visible,
            app.language.catalog(),
            app.appearance.palette(),
            size.height,
        );
        let widget = element.as_widget_mut();
        tree.diff(&*widget);
        let geometry = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        assert_eq!(
            geometry.children()[0].size().height,
            count as f32 * ROW_STRIDE
        );
    }
}
