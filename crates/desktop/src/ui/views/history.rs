use super::{HEADING, flat_panel, flat_scrollbar, line, short_label};
use crate::{
    app::{App, Entry, Message, SortColumn},
    color,
    profile::{formats::Category, scheduled::Scheduled},
    ui::{
        components::hatched_rule,
        dialogs,
        presentation::transfer::{status_label, transfer_estimates},
    },
};
use iced::{
    Element, Length, Pixels, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
        widget::{self, Tree},
    },
    widget::{
        Column, Row, Space, button, column, container, keyed_column, responsive, scrollable, text,
    },
};
use radiance_core::download::{DownloadId, Failure, State};
use radiance_desktop::{
    i18n::{ByteUnits, Catalog, Language},
    theme::Colors,
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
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
    Scheduled(u64),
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
    narrow: bool,
) -> Element<'a, Message> {
    let header = table_header(app, catalog, colors, narrow);
    let visible = app.history_order();
    let scheduled = app.scheduled_rows();
    let list = responsive(move |viewport| {
        history_viewport(
            app,
            &visible,
            &scheduled,
            catalog,
            colors,
            viewport.height,
            narrow,
        )
    });
    let title: Element<'_, Message> = if narrow {
        Space::new().height(0).into()
    } else {
        text(catalog.history)
            .font(HEADING)
            .size(30)
            .line_height(Pixels(38.0))
            .color(color(colors.text))
            .into()
    };
    let decoration: Element<'_, Message> = if narrow {
        Space::new().height(0).into()
    } else {
        hatched_rule(colors)
    };
    // Retain the title/decorator placeholders so widget state below them
    // survives a width change even when they have no compact height.
    container(
        Column::from_vec(vec![
            title,
            decoration,
            search_and_sort(app, catalog, colors, narrow),
            header,
            line(colors).into(),
            list.into(),
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(if narrow { 1 } else { 5 }),
    )
    .padding(if narrow { [2, 3] } else { [15, 19] })
    .width(Length::Fill)
    .height(Length::Fill)
    .style(flat_panel(colors))
    .into()
}

fn has_hidden_sort_column(layout: crate::profile::preferences::HistoryLayout) -> bool {
    SortColumn::BY_HEADER
        .into_iter()
        .enumerate()
        .any(|(index, column)| column.is_some() && !layout.column(index))
}

fn search_and_sort<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'a, Message> {
    let search = dialogs::flat_input(catalog.search, &app.query, colors)
        .padding(if narrow { [4, 6] } else { [9, 11] })
        .on_input_maybe((!app.has_modal()).then_some(Message::Search));
    // Compact mode already offers a sort picker above the table. At regular
    // width add it only when a sortable header is no longer available.
    if narrow || !has_hidden_sort_column(app.preferences.history_layout) {
        search.into()
    } else {
        let [order, direction] = super::history_sort_controls(app, colors);
        iced::widget::row![search, container(order).width(108), direction]
            .spacing(6)
            .align_y(iced::Alignment::Center)
            .into()
    }
}

fn scheduled_labels(app: &App, job: &Scheduled) -> RowLabels {
    let language = app.language;
    let status = if let Some(credentials) = app.site_credential_status(DownloadId(job.id)) {
        credentials.label(language)
    } else {
        match (
            language,
            app.schedule_running.contains(&DownloadId(job.id)),
            job.launched,
        ) {
            (Language::Spanish, true, _) => "Iniciando",
            (Language::English, true, _) => "Starting",
            (Language::Spanish, false, true) => "Requiere intervención",
            (Language::English, false, true) => "Needs attention",
            (Language::Spanish, false, false) if job.when == 0 => "En cola",
            (Language::English, false, false) if job.when == 0 => "Queued",
            (Language::Spanish, false, false) => "Programada",
            (Language::English, false, false) => "Scheduled",
        }
    };
    let category = language.catalog().categories[app.scheduled_category(job).index() + 1];
    let description = if job.description.is_empty() {
        "—"
    } else {
        &job.description
    };
    [
        Arc::from(app.scheduled_name(job)),
        Arc::from(category),
        Arc::from("—"),
        Arc::from(status),
        Arc::from("—"),
        Arc::from("—"),
        Arc::from(description),
    ]
}

fn history_viewport<'a>(
    app: &'a App,
    visible: &[usize],
    scheduled: &[&Scheduled],
    catalog: &'static Catalog,
    colors: Colors,
    height: f32,
    narrow: bool,
) -> Element<'a, Message> {
    // Iced 0.14 reconciles keyed children by calling their widget diff directly.
    // Keep every child rooted in a Column so its nested widgets are type-checked
    // when a row is replaced by an empty message or a virtual scroll spacer.
    let mut rows =
        keyed_column(std::iter::empty::<(RowKey, Element<'static, Message>)>()).width(Length::Fill);
    // Small histories can let Scrollable handle wheel motion entirely within
    // the widget without publishing viewport messages to the application.
    let count = visible.len() + scheduled.len();
    let virtualized = count > VIRTUALIZE_AFTER;
    let window = if virtualized {
        window_for(count, app.history_scroll_y.get(), height)
    } else {
        0..count
    };
    if window.start != 0 {
        rows = rows.push(
            RowKey::Before,
            column![Space::new().height(window.start as f32 * ROW_STRIDE)],
        );
    }
    // Pending jobs are pinned above the transfer history, with virtual
    // indices shared by both groups. Only mounted jobs get labels.
    for job in &scheduled[window.start.min(scheduled.len())..window.end.min(scheduled.len())] {
        let row = button(table_row(
            scheduled_labels(app, job),
            narrow,
            app.preferences.history_layout,
        ))
        .width(Length::Fill)
        .padding(0)
        .style(move |_, state| history_row_style(colors, state, false))
        .on_press_maybe((!app.has_modal()).then_some(
            if app.waiting_site_credentials(DownloadId(job.id)) {
                Message::OpenSiteCredentials(DownloadId(job.id))
            } else {
                Message::ShowScheduled
            },
        ));
        rows = rows.push(RowKey::Scheduled(job.id), column![row, line(colors)]);
    }
    let now = Instant::now();
    let mut labels = app.history_labels.borrow_mut();
    labels.generation = labels.generation.wrapping_add(1);
    let generation = labels.generation;
    for &index in &visible
        [window.start.saturating_sub(scheduled.len())..window.end.saturating_sub(scheduled.len())]
    {
        let entry = &app.entries[index];
        let id = entry.transfer.id();
        let selected = app.selected == Some(id);
        let cached = labels.rows.entry(id).or_default();
        cached.generation = generation;
        let mut values = cached.labels(app, entry, now);
        let waiting = app.waiting_site_credentials(id);
        if let Some(credentials) = app.site_credential_status(id) {
            values[3] = Arc::from(credentials.label(app.language));
            values[4] = Arc::from("—");
        }
        let row = button(table_row(values, narrow, app.preferences.history_layout))
            .width(Length::Fill)
            .padding(0)
            .style(move |_, state| history_row_style(colors, state, selected))
            .on_press_maybe((!app.has_modal()).then_some(if waiting {
                Message::OpenSiteCredentials(id)
            } else {
                Message::Select(id)
            }));
        rows = rows.push(RowKey::Entry(id), column![row, line(colors)]);
    }
    labels.rows.retain(|_, row| row.generation == generation);
    let remaining = count - window.end;
    if remaining != 0 {
        rows = rows.push(
            RowKey::After,
            column![Space::new().height(remaining as f32 * ROW_STRIDE)],
        );
    }
    if count == 0 {
        rows = rows.push(
            RowKey::Empty,
            column![
                container(short_label(catalog.no_downloads),)
                    .style(move |_| container::Style::default().color(color(colors.muted)))
                    .padding([8, 4])
            ],
        );
    }
    let content = scrollable(rows)
        .id(HISTORY_SCROLL)
        .height(Length::Fill)
        .style(flat_scrollbar(colors));
    let child = if virtualized {
        content
            .on_scroll(|viewport| Message::HistoryScrolled(viewport.absolute_offset().y))
            .into()
    } else {
        content.into()
    };
    Element::new(VirtualScroll {
        child,
        offset: &app.history_scroll_y,
        count,
        window: virtualized.then_some(window),
    })
}

// The scrollable itself still handles every wheel/drag step. Only a change
// in the mounted rows needs to reach App::update and rebuild the view.
struct VirtualScroll<'a> {
    child: Element<'a, Message>,
    offset: &'a std::cell::Cell<f32>,
    count: usize,
    window: Option<std::ops::Range<usize>>,
}

impl Widget<Message, Theme, Renderer> for VirtualScroll<'_> {
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Some(window) = &self.window else {
            self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            return;
        };
        let mut messages = Vec::new();
        {
            let mut local = Shell::new(&mut messages);
            if shell.is_event_captured() {
                local.capture_event();
            }
            self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                &mut local,
                viewport,
            );
            if local.is_event_captured() {
                shell.capture_event();
            }
            shell.request_redraw_at(local.redraw_request());
            shell.request_input_method(local.input_method());
            if local.is_layout_invalid() {
                shell.invalidate_layout();
            }
            if local.are_widgets_invalid() {
                shell.invalidate_widgets();
            }
        }
        for message in messages {
            if let Message::HistoryScrolled(offset) = message {
                let offset = offset.max(0.0);
                self.offset.set(offset);
                if &window_for(self.count, offset, layout.bounds().height) == window {
                    continue;
                }
            }
            shell.publish(message);
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
}

const FULL_COLUMNS: [(usize, u16); 7] = [(0, 4), (1, 2), (2, 2), (3, 3), (4, 2), (5, 3), (6, 3)];
const NARROW_COLUMNS: [(usize, u16); 2] = [(0, 3), (3, 2)];

fn table_columns(
    narrow: bool,
    visible: crate::profile::preferences::HistoryLayout,
) -> impl Iterator<Item = (usize, u16)> {
    let columns: &[(usize, u16)] = if narrow {
        &NARROW_COLUMNS
    } else {
        &FULL_COLUMNS
    };
    columns
        .iter()
        .copied()
        .filter(move |(index, _)| visible.column(*index))
}

fn table_header(
    app: &App,
    catalog: &'static Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'static, Message> {
    let mut row = Row::new().spacing(10).width(Length::Fill);
    for (index, portions) in table_columns(narrow, app.preferences.history_layout) {
        let label = catalog.columns[index];
        let key = SortColumn::BY_HEADER[index];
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
        let cell = button(short_label(&title))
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
    container(row)
        .padding(if narrow { [1, 4] } else { [9, 4] })
        .width(Length::Fill)
        .into()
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

fn table_row(
    values: RowLabels,
    narrow: bool,
    layout: crate::profile::preferences::HistoryLayout,
) -> Element<'static, Message> {
    let mut row = Row::new().spacing(10).width(Length::Fill);
    for (index, portions) in table_columns(narrow, layout) {
        row = row.push(
            container(dialogs::marquee::history_cell(Arc::clone(&values[index])))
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

#[derive(Default)]
pub(crate) struct HistoryLabels {
    generation: u64,
    rows: HashMap<DownloadId, CachedRow>,
}

#[derive(Default)]
struct CachedRow {
    generation: u64,
    name: CellLabel<String>,
    description: CellLabel<String>,
    category: CellLabel<&'static str>,
    size: CellLabel<(Language, ByteUnits, Option<u64>)>,
    date: CellLabel<(Language, Option<SystemTime>)>,
    status: CellLabel<(Language, ByteUnits, &'static str, StatusDetail)>,
    eta: CellLabel<(Language, Option<u64>)>,
}

type RowLabels = [Arc<str>; 7];

struct CellLabel<Key> {
    key: Option<Key>,
    text: Arc<str>,
}

impl<Key> Default for CellLabel<Key> {
    fn default() -> Self {
        Self {
            key: None,
            text: Arc::from(""),
        }
    }
}

impl<Key: Eq> CellLabel<Key> {
    fn label(&mut self, key: Key, format: impl FnOnce(&Key) -> String) -> Arc<str> {
        if self.key.as_ref() != Some(&key) {
            self.text = Arc::from(format(&key));
            self.key = Some(key);
        }
        Arc::clone(&self.text)
    }
}

impl CellLabel<String> {
    fn text_label(&mut self, raw: &str) -> Arc<str> {
        if self.key.as_deref() != Some(raw) {
            self.text = dialogs::marquee::history_cell_text(raw);
            self.key = Some(raw.to_owned());
        }
        Arc::clone(&self.text)
    }
}

fn compact_eta(duration: Duration) -> u64 {
    let seconds = duration
        .as_secs()
        .saturating_add(u64::from(duration.subsec_nanos() > 0));
    // The compact formatter shows only the top two magnitudes. Do not
    // reformat due to changes below the smallest printed magnitude.
    let precision = if seconds >= 86_400 {
        3_600
    } else if seconds >= 3_600 {
        60
    } else {
        1
    };
    seconds / precision * precision
}

impl CachedRow {
    fn labels(&mut self, app: &App, entry: &Entry, now: Instant) -> RowLabels {
        let language = app.language;
        let units = app.preferences.units;
        let total = entry.transfer.progress().total();
        let last = entry.transfer.last_attempt();
        let eta = transfer_estimates(app, entry, now).1.map(compact_eta);
        let (status, detail) = if let Some(warning) = app.completed_file_warning(entry) {
            (warning, StatusDetail::None)
        } else if app.cancel_in_progress(entry.transfer.id()) {
            (
                if language == Language::Spanish {
                    "Deteniendo para eliminar…"
                } else {
                    "Stopping to delete…"
                },
                StatusDetail::None,
            )
        } else {
            status_parts(entry, language)
        };
        [
            self.name.text_label(&entry.name),
            self.category
                .label(category_label(entry, language), |label| (*label).to_owned()),
            self.size
                .label((language, units, total), |&(language, units, total)| {
                    total.map_or_else(no_history_value, |size| {
                        language.format_byte_size(size, units)
                    })
                }),
            self.status.label(
                (language, units, status, detail),
                |&(language, units, status, detail)| detail.format(status, language, units),
            ),
            self.eta.label((language, eta), |&(language, eta)| {
                eta.map_or_else(no_history_value, |seconds| {
                    language.format_history_duration(Duration::from_secs(seconds))
                })
            }),
            self.date.label((language, last), |&(language, last)| {
                last.and_then(|time| language.format_history_date(time))
                    .unwrap_or_else(no_history_value)
            }),
            self.description.text_label(&entry.description),
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StatusDetail {
    None,
    Percent(u64),
    Bytes(u64),
}

impl StatusDetail {
    fn format(self, status: &str, language: Language, units: ByteUnits) -> String {
        match self {
            Self::None => status.to_owned(),
            Self::Percent(percent) => format!("{status} · {}%", language.format_number(percent)),
            Self::Bytes(bytes) => format!("{status} · {}", language.format_byte_size(bytes, units)),
        }
    }
}

fn status_parts(entry: &Entry, language: Language) -> (&'static str, StatusDetail) {
    let state = entry.transfer.state();
    let progress = entry.transfer.progress();
    let received = entry
        .telemetry
        .display_received(progress.received(), state == State::Downloading);
    let detail = if matches!(
        state,
        State::Downloading
            | State::WaitingToRetry
            | State::Paused(_)
            | State::Failed(Failure::TransientNetwork | Failure::SourceUnavailable)
    ) && received > 0
    {
        if let Some(total) = progress.total().filter(|&total| total > 0) {
            StatusDetail::Percent((u128::from(received) * 100 / u128::from(total)) as u64)
        } else {
            StatusDetail::Bytes(received)
        }
    } else {
        StatusDetail::None
    };
    (status_label(state, language.catalog()), detail)
}

fn category_label(entry: &Entry, language: Language) -> &'static str {
    let category = Category::ALL
        .iter()
        .position(|category| *category == entry.category)
        .map_or(6, |index| index + 1);
    language.catalog().categories[category]
}

fn no_history_value() -> String {
    "—".into()
}

#[cfg(test)]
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
    let (status, detail) = status_parts(entry, language);
    [
        entry.name.clone(),
        category_label(entry, language).to_owned(),
        entry
            .transfer
            .progress()
            .total()
            .map_or_else(no_history_value, |size| {
                language.format_byte_size(size, units)
            }),
        detail.format(status, language, units),
        no_history_value(),
        entry
            .transfer
            .last_attempt()
            .and_then(|time| language.format_date(time))
            .unwrap_or_else(no_history_value),
        entry.description.clone(),
    ]
}

#[cfg(test)]
mod viewport_tests {
    use super::*;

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
            let geometry =
                widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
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
}
