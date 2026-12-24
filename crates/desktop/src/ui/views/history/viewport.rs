use super::{
    super::{flat_scrollbar, line, short_label},
    HISTORY_SCROLL,
    labels::scheduled_labels,
    table::{ROW_HEIGHT, history_row_style, table_row},
};
use crate::{
    app::{App, Message},
    color,
    profile::scheduled::Scheduled,
};
use iced::{
    Element, Length, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
        widget::{self, Tree},
    },
    widget::{Space, button, column, container, keyed_column, scrollable},
};
use radiance_core::download::DownloadId;
use radiance_desktop::{i18n::Catalog, theme::Colors};
use std::{sync::Arc, time::Instant};

pub(super) const ROW_STRIDE: f32 = ROW_HEIGHT + 1.0;

const OVERSCAN: usize = 6;
pub(super) const VIRTUALIZE_AFTER: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RowKey {
    Before,
    Entry(DownloadId),
    Scheduled(u64),
    After,
    Empty,
}

pub(super) fn window_for(count: usize, offset: f32, viewport: f32) -> std::ops::Range<usize> {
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

pub(super) fn history_viewport<'a>(
    app: &'a App,
    visible: &[usize],
    scheduled: &[&Scheduled],
    catalog: &Catalog,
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
            values[3] = Arc::from(credentials.label(&app.language));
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
                container(short_label(catalog.no_downloads.as_ref()),)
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
