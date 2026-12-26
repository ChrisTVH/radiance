mod events;
mod focus;

#[cfg(test)]
mod tests;

use super::super::picker_icons::Glyph;
use super::{SCROLL, border, label, msg, surface};
use crate::{
    app::Message,
    color,
    ui::interaction::{Role, Semantic, describe, describe_element_action},
    ui::picker::{Action, Entry, Hint, Layout, Picker},
    ui::views::flat_scrollbar,
};
use events::EntryEvents;
use iced::{
    Alignment, Element, Length, Pixels, Size,
    widget::{
        Row, Space, column, container, keyed_column, mouse_area, responsive, row, scrollable, text,
    },
};
use radiance_desktop::{i18n::Language, theme::Colors};

pub(super) fn entries_panel<'a>(
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
) -> Element<'a, Message> {
    container(responsive(move |size| {
        entry_viewport(picker, language, colors, size)
    }))
    .width(Length::Fill)
    .height(Length::Fill)
    // The scroll rail is painted after the panel; keep it and the entries
    // inside the one-pixel frame, including at the top and bottom.
    .padding(Pixels(border(colors.rule).width))
    .clip(true)
    .style(move |_| surface(colors))
    .into()
}

const TILE_GAP: f32 = 4.0;
const OVERSCAN: usize = 2;

#[derive(Clone, Copy, Debug)]
struct Grid {
    columns: usize,
    rows: usize,
    stride: f32,
    gap: f32,
    pad_x: f32,
    pad_y: f32,
    viewport_height: f32,
}

impl Grid {
    fn new(layout: Layout, count: usize, viewport: Size) -> Self {
        let pad_x = 6.0;
        let (width, height, gap, pad_y) = match layout {
            Layout::List => (None, 30.0, 0.0, 5.0),
            Layout::Small => (Some(110.0), 60.0, TILE_GAP, 6.0),
            Layout::Large => (Some(128.0), 103.0, TILE_GAP, 6.0),
        };
        let columns = width.map_or(1, |width| {
            (((viewport.width - 2.0 * pad_x + gap) / (width + gap)).floor() as usize)
                .clamp(1, count.max(1))
        });
        Self {
            columns,
            rows: count.div_ceil(columns),
            stride: height + gap,
            gap,
            pad_x,
            pad_y,
            viewport_height: viewport.height,
        }
    }

    fn height(self) -> f32 {
        2.0 * self.pad_y + (self.rows as f32 * self.stride - self.gap).max(0.0)
    }

    fn window(self, offset: f32) -> std::ops::Range<usize> {
        let offset = offset.clamp(0.0, (self.height() - self.viewport_height).max(0.0));
        let first = ((offset - self.pad_y) / self.stride).floor() as usize;
        let last = ((offset + self.viewport_height - self.pad_y) / self.stride).ceil() as usize;
        first.saturating_sub(OVERSCAN).min(self.rows)..last.saturating_add(OVERSCAN).min(self.rows)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum GridRow {
    Before,
    Entry(u64, usize, usize),
    After,
}

fn entry_viewport<'a>(
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
    size: Size,
) -> Element<'a, Message> {
    let grid = Grid::new(picker.layout, picker.page_len(), size);
    let window = grid.window(picker.scroll_y.get());
    let entry_hint = matches!(picker.hint, Some(Hint::Entry(_)));
    let content = entries(picker, language, colors, grid, window.clone());
    let scroll = scrollable(EntryEvents::tiles(content))
        .id(SCROLL)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(flat_scrollbar(colors));
    let generation = picker.listing_generation;
    let scroll = if grid.height() > size.height || entry_hint {
        scroll.on_scroll(move |viewport| {
            let offset = viewport.absolute_offset().y;
            // Track the true viewport independently of publishing an app message.
            // Resize/layout can then use the precise offset after a quiet scroll.
            picker.scroll_y.set(offset);
            msg(Action::Scrolled { generation, offset })
        })
    } else {
        scroll
    };
    let inner = EntryEvents::scroll(scroll.into(), grid, window.clone(), entry_hint);
    focus::wrap(inner, picker, grid, window, language, colors)
}

fn entries<'a>(
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
    grid: Grid,
    window: std::ops::Range<usize>,
) -> Element<'a, Message> {
    if picker.busy() || picker.is_empty() {
        let status = if picker.busy() {
            language.catalog().dialog_picker_loading_folder.as_ref()
        } else {
            language.catalog().dialog_picker_no_visible_items.as_ref()
        };
        return describe(
            container(text(status).size(15).color(color(colors.muted))).padding(12),
            Semantic::new("picker.entries.status", Role::StaticText, status).parent(focus::ENTRIES),
        );
    }
    // Use one keyed row per grid row so rebinding a row never mixes up its
    // MouseArea state. Every keyed child uses the same ordinary Column root.
    let mut rows = keyed_column(std::iter::empty::<(GridRow, Element<'a, Message>)>())
        .padding([grid.pad_y, grid.pad_x])
        .width(Length::Fill);
    if window.start > 0 {
        rows = rows.push(
            GridRow::Before,
            column![Space::new().height(window.start as f32 * grid.stride)],
        );
    }
    for row_index in window.clone() {
        let from = row_index * grid.columns;
        let to = (from + grid.columns).min(picker.page_len());
        let children = picker
            .page_slice(from..to)
            .enumerate()
            .map(|(index, entry)| tile(entry, from + index, picker, language, colors));
        let row = Row::with_children(children)
            .width(Length::Fill)
            .spacing(grid.gap);
        let gap = if row_index + 1 == grid.rows {
            0.0
        } else {
            grid.gap
        };
        rows = rows.push(
            GridRow::Entry(picker.listing_generation, grid.columns, row_index),
            column![row, Space::new().height(gap)],
        );
    }
    if window.end < grid.rows {
        let omitted = (grid.rows - window.end) as f32 * grid.stride - grid.gap;
        rows = rows.push(GridRow::After, column![Space::new().height(omitted)]);
    }
    rows.into()
}

fn tile<'a>(
    entry: &'a Entry,
    index: usize,
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
) -> Element<'a, Message> {
    let kind = if entry.directory {
        language.catalog().dialog_picker_folder.as_ref()
    } else {
        language.catalog().dialog_picker_file.as_ref()
    };
    let public_name = format!("{}, {kind}", entry.label());
    let selected = picker.is_selected(entry);
    let hint = Hint::Entry(entry.path.clone());
    let hovered = picker.hint.as_ref() == Some(&hint);
    let text_color = color(if selected {
        colors.on_selected
    } else if hovered {
        colors.action_hover
    } else {
        colors.text
    });
    let name = label::name(entry.label(), picker.layout);
    let kind = text(kind)
        .size(12)
        .line_height(Pixels(18.0))
        .wrapping(text::Wrapping::None)
        .color(if selected || hovered {
            text_color
        } else {
            color(colors.muted)
        });

    let glyph = if entry.directory {
        Glyph::Folder
    } else {
        Glyph::File
    };
    let mark_color = color(if selected {
        colors.on_selected
    } else {
        colors.action
    });
    let item = match picker.layout {
        Layout::List => container(
            row![
                container(glyph.text(18.0).color(mark_color)).center_x(22),
                name,
                kind.width(78)
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        )
        .width(Length::Fill)
        .height(30)
        .align_y(Alignment::Center)
        .padding([0, 9]),
        Layout::Small => container(
            column![
                glyph.text(20.0).color(mark_color),
                container(name).padding([0, 4]),
            ]
            .spacing(1)
            .align_x(Alignment::Center),
        )
        .center_x(110)
        .height(60)
        .align_y(Alignment::Center),
        Layout::Large => container(
            column![
                glyph.text(48.0).color(mark_color),
                container(name).padding([0, 4]),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .center_x(128)
        .height(103)
        .align_y(Alignment::Center),
    };
    let item = item.clip(true).style(move |_| container::Style {
        background: selected.then_some(color(colors.selected).into()),
        text_color: Some(text_color),
        snap: true,
        ..container::Style::default()
    });
    let area = mouse_area(item)
        .interaction(iced::mouse::Interaction::Pointer)
        .on_enter(msg(Action::Hover(hint.clone(), true)))
        .on_exit(msg(Action::Hover(hint.clone(), false)))
        .on_press(msg(Action::Select(entry.path.clone())));
    let area = if hovered {
        area
    } else {
        // After scrolling clears the old hint, moving inside the same tile
        // must bring it back even without crossing the tile's edges.
        area.on_move(move |_| msg(Action::Hover(hint.clone(), true)))
    };
    let area = if entry.directory {
        area.on_double_click(msg(Action::Enter(entry.path.clone())))
    } else {
        area
    };
    describe_element_action(
        area,
        Semantic::new(
            focus::entry_id(picker.listing_generation, index),
            Role::ListBoxOption,
            public_name,
        )
        .parent(focus::ENTRIES)
        .selected(selected),
        picker
            .ready()
            .then(|| msg(Action::Select(entry.path.clone()))),
    )
}
