mod labels;
mod table;
mod viewport;

#[cfg(test)]
mod viewport_tests;

pub(crate) use labels::{HistoryLabels, cells};
#[cfg(test)]
pub(super) use table::history_row_style;

use super::{HEADING, flat_panel, line};
use crate::{
    app::{App, Message},
    color,
    ui::components::hatched_rule,
};
use iced::{
    Element, Length, Pixels,
    widget::{Column, Space, container, responsive, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};
use table::{search_and_sort, table_header};
use viewport::history_viewport;

#[cfg(test)]
use crate::app::Entry;
#[cfg(test)]
use radiance_desktop::i18n::{ByteUnits, Language};

pub(crate) const HISTORY_SCROLL: &str = "downloads-history";

pub(super) fn view<'a>(
    app: &'a App,
    catalog: &'a Catalog,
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
        text(catalog.history.clone())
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

#[cfg(test)]
pub(super) fn history_cells(
    entry: &Entry,
    language: Language,
    units: ByteUnits,
    remaining: Option<std::time::Duration>,
) -> [String; 7] {
    let mut values = cells(entry, &language, units);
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
