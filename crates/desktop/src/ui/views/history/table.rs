use super::{
    super::{history_sort_controls, labeled_control, short_label},
    labels::RowLabels,
};
use crate::{
    app::{App, Message, SortColumn},
    color,
    ui::{
        dialogs,
        interaction::{Role, Semantic, control, describe},
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Row, button, container, text, tooltip},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};
use std::sync::Arc;

const ROW_PADDING: u16 = 8;
const COLUMN_SPACING: u32 = 10;
const CELL_PADDING_X: u16 = 4;
pub(super) const ROW_HEIGHT: f32 = dialogs::marquee::HISTORY_CELL_HEIGHT + 2.0 * ROW_PADDING as f32;

pub(super) fn has_hidden_sort_column(layout: crate::profile::preferences::HistoryLayout) -> bool {
    SortColumn::BY_HEADER
        .into_iter()
        .enumerate()
        .any(|(index, column)| column.is_some() && !layout.column(index))
}

pub(super) fn search_and_sort<'a>(
    app: &'a App,
    catalog: &Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'a, Message> {
    let search = dialogs::text_context::text_context(
        dialogs::flat_input(catalog.search.as_ref(), &app.query, colors)
            .id(iced::widget::Id::new(super::super::HISTORY_SEARCH))
            .icon(dialogs::picker_icons::search_icon())
            .padding(if narrow { [4, 6] } else { [9, 11] })
            .on_input_maybe((!app.has_modal()).then_some(Message::Search)),
        &app.query,
        catalog,
        colors,
        if app.has_modal() {
            dialogs::text_context::Access::ReadOnly
        } else {
            dialogs::text_context::Access::Editable
        },
    );
    let mut metadata = Semantic::new(
        super::super::HISTORY_SEARCH,
        Role::SearchInput,
        catalog.search.as_ref(),
    );
    metadata.disabled = app.has_modal();
    let search = describe(search, metadata);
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

const FULL_COLUMNS: [usize; 7] = [0, 1, 2, 3, 4, 5, 6];
const NARROW_COLUMNS: [usize; 2] = [0, 3];
// Reserve room for the localized headings and typical values instead of
// spending the same width on short status/type labels and long filenames.
// Give the localized date (with UTC and the sort indicator) extra space.
const FULL_COLUMN_WEIGHTS: [u16; 7] = [36, 18, 18, 21, 26, 38, 23];

fn column_width(index: usize, narrow: bool) -> Length {
    let weight = if narrow {
        if index == 0 { 13 } else { 7 }
    } else {
        FULL_COLUMN_WEIGHTS[index]
    };
    Length::FillPortion(weight)
}

pub(super) fn table_columns(
    narrow: bool,
    visible: crate::profile::preferences::HistoryLayout,
) -> impl Iterator<Item = usize> {
    let columns: &[usize] = if narrow {
        &NARROW_COLUMNS
    } else {
        &FULL_COLUMNS
    };
    columns
        .iter()
        .copied()
        .filter(move |index| visible.column(*index))
}

pub(super) fn table_header(
    app: &App,
    catalog: &Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'static, Message> {
    let mut row = Row::new().spacing(COLUMN_SPACING).width(Length::Fill);
    for index in table_columns(narrow, app.preferences.history_layout) {
        let label = catalog.columns[index].as_ref();
        let key = SortColumn::BY_HEADER[index];
        let label = if key == Some(SortColumn::LastAttempt) {
            radiance_desktop::i18n::render(
                catalog.ui_views_utc_heading.as_ref(),
                &[("label", label)],
            )
        } else {
            label.to_owned()
        };
        // The direction is an independent slot: an ellipsized label must
        // never hide the active sort direction on an intermediate-width table.
        let mut title = Row::new()
            .align_y(Alignment::Center)
            .spacing(2)
            .push(short_label(&label));
        if key == Some(app.sort) {
            title = title.push(
                text(if app.descending { "↓" } else { "↑" })
                    .size(13)
                    .line_height(Pixels(dialogs::marquee::HISTORY_CELL_HEIGHT)),
            );
        }
        let cell = button(title)
            .padding(0)
            .width(Length::Fill)
            .style(move |_, state| button::Style {
                text_color: color(if state == button::Status::Hovered {
                    colors.action_hover
                } else {
                    colors.muted
                }),
                ..button::Style::default()
            });
        let id = format!("history.header.{index}");
        let heading = if key.is_some() {
            let action = key.filter(|_| !app.has_modal()).map(Message::Sort);
            let semantic = Semantic::new(id, Role::ColumnHeader, label.as_str())
                .selected(key == Some(app.sort));
            labeled_control(
                control(cell, action, semantic, colors),
                label,
                tooltip::Position::Bottom,
                colors,
            )
        } else {
            let metadata = Semantic::new(id, Role::ColumnHeader, label.as_str());
            labeled_control(
                describe(cell, metadata),
                label,
                tooltip::Position::Bottom,
                colors,
            )
        };
        row = row.push(container(heading).width(column_width(index, narrow)));
    }
    container(row)
        .padding(if narrow {
            [1, CELL_PADDING_X]
        } else {
            [9, CELL_PADDING_X]
        })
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
    let mut row = Row::new().spacing(COLUMN_SPACING).width(Length::Fill);
    for index in table_columns(narrow, layout) {
        row = row.push(
            container(dialogs::marquee::history_cell(Arc::clone(&values[index])))
                .width(column_width(index, narrow))
                .clip(true),
        );
    }
    container(row)
        .padding([ROW_PADDING, CELL_PADDING_X])
        .height(ROW_HEIGHT)
        .width(Length::Fill)
        .into()
}
