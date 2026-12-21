use super::{
    super::{history_sort_controls, short_label},
    labels::RowLabels,
};
use crate::{
    app::{App, Message, SortColumn},
    color,
    ui::dialogs,
};
use iced::{
    Element, Length,
    widget::{Row, button, container},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};
use std::sync::Arc;

const ROW_PADDING: u16 = 8;
pub(super) const ROW_HEIGHT: f32 = dialogs::marquee::HISTORY_CELL_HEIGHT + 2.0 * ROW_PADDING as f32;

pub(super) fn has_hidden_sort_column(layout: crate::profile::preferences::HistoryLayout) -> bool {
    SortColumn::BY_HEADER
        .into_iter()
        .enumerate()
        .any(|(index, column)| column.is_some() && !layout.column(index))
}

pub(super) fn search_and_sort<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'a, Message> {
    let search = dialogs::text_context::text_context(
        dialogs::flat_input(catalog.search, &app.query, colors)
            .padding(if narrow { [4, 6] } else { [9, 11] })
            .on_input_maybe((!app.has_modal()).then_some(Message::Search)),
        &app.query,
        app.language,
        colors,
        if app.has_modal() {
            dialogs::text_context::Access::ReadOnly
        } else {
            dialogs::text_context::Access::Editable
        },
    );
    // Compact mode already offers a sort picker above the table. At regular
    // width add it only when a sortable header is no longer available.
    if narrow || !has_hidden_sort_column(app.preferences.history_layout) {
        search
    } else {
        let [order, direction] = history_sort_controls(app, colors);
        iced::widget::row![search, container(order).width(108), direction]
            .spacing(6)
            .align_y(iced::Alignment::Center)
            .into()
    }
}

const FULL_COLUMNS: [(usize, u16); 7] = [(0, 4), (1, 2), (2, 2), (3, 3), (4, 2), (5, 3), (6, 3)];
const NARROW_COLUMNS: [(usize, u16); 2] = [(0, 3), (3, 2)];

pub(super) fn table_columns(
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

pub(super) fn table_header(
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

pub(in crate::ui::views) fn history_row_style(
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

pub(super) fn table_row(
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
