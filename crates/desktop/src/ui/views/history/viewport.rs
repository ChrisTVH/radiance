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
    ui::{
        focus::ControlFocus,
        interaction::{Role, Semantic, describe, describe_action},
        style::control_border,
    },
};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        widget::{
            self, Id, Tree,
            operation::{self, Focusable, scrollable::AbsoluteOffset},
            tree,
        },
    },
    keyboard,
    widget::{Space, button, column, container, keyed_column, scrollable},
};
use radiance_core::download::DownloadId;
use radiance_desktop::{i18n::Catalog, theme::Colors};
use std::{sync::Arc, time::Instant};

pub(super) const ROW_STRIDE: f32 = ROW_HEIGHT + 1.0;

const OVERSCAN: usize = 6;
const HISTORY_LIST: &str = "radiance.history.rows";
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
    visible: &Arc<[usize]>,
    scheduled: &[&'a Scheduled],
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
        let values = scheduled_labels(app, job);
        let name = row_name(&values[0], &values[3]);
        let row = button(table_row(values, narrow, app.preferences.history_layout))
            .width(Length::Fill)
            .padding(0)
            .style(move |_, state| history_row_style(colors, state, false));
        let action =
            (!app.has_modal()).then_some(if app.waiting_site_credentials(DownloadId(job.id)) {
                Message::OpenSiteCredentials(DownloadId(job.id))
            } else {
                Message::ShowScheduled
            });
        let row = describe_action(
            row,
            row_semantic(RowKey::Scheduled(job.id), name, false),
            action,
        );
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
        let name = row_name(&values[0], &values[3]);
        let row = button(table_row(values, narrow, app.preferences.history_layout))
            .width(Length::Fill)
            .padding(0)
            .style(move |_, state| history_row_style(colors, state, selected));
        let action = (!app.has_modal()).then_some(if waiting {
            Message::OpenSiteCredentials(id)
        } else {
            Message::Select(id)
        });
        let row = describe_action(row, row_semantic(RowKey::Entry(id), name, selected), action);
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
            column![describe(
                container(short_label(catalog.no_downloads.as_ref()))
                    .style(move |_| container::Style::default().color(color(colors.muted)))
                    .padding([8, 4]),
                Semantic::new(
                    "history.empty",
                    Role::StaticText,
                    catalog.no_downloads.as_ref()
                )
                .parent(HISTORY_LIST),
            )],
        );
    }
    let content = scrollable(rows)
        .id(HISTORY_SCROLL)
        .height(Length::Fill)
        .style(flat_scrollbar(colors));
    let child = content
        .on_scroll(|viewport| Message::HistoryScrolled(viewport.absolute_offset().y))
        .into();
    Element::new(VirtualScroll {
        child,
        app,
        visible: Arc::clone(visible),
        scheduled: scheduled.to_vec(),
        count,
        window: virtualized.then_some(window),
        name: catalog.history.to_string(),
        outline: color(colors.bar),
    })
}

fn row_name(name: &str, status: &str) -> String {
    // Only the already-rendered filename and localized status. Do not collect
    // the description, download URL, destination path or other private fields.
    format!("{name}, {status}")
}

fn row_id(key: RowKey) -> Option<Id> {
    match key {
        RowKey::Entry(id) => Some(Id::from(format!("radiance.history.entry.{}", id.0))),
        RowKey::Scheduled(id) => Some(Id::from(format!("radiance.history.scheduled.{id}"))),
        _ => None,
    }
}

fn row_semantic(key: RowKey, name: String, selected: bool) -> Semantic {
    Semantic::new(row_id(key).expect("a real row"), Role::Row, name)
        .parent(HISTORY_LIST)
        .selected(selected)
}

#[derive(Default)]
struct RowFocus {
    focus: ControlFocus,
    cursor: Option<(usize, RowKey)>,
}

impl Focusable for RowFocus {
    fn is_focused(&self) -> bool {
        self.focus.is_focused()
    }
    fn focus(&mut self) {
        self.focus.focus();
    }
    fn unfocus(&mut self) {
        self.focus.unfocus();
    }
}

// The scrollable itself still handles every wheel/drag step. Only a change
// in the mounted rows needs to reach App::update and rebuild the view.
struct VirtualScroll<'a> {
    child: Element<'a, Message>,
    app: &'a App,
    visible: Arc<[usize]>,
    scheduled: Vec<&'a Scheduled>,
    count: usize,
    window: Option<std::ops::Range<usize>>,
    name: String,
    outline: Color,
}

impl VirtualScroll<'_> {
    fn key_at(&self, index: usize) -> Option<RowKey> {
        if index < self.scheduled.len() {
            return Some(RowKey::Scheduled(self.scheduled[index].id));
        }
        self.visible
            .get(index - self.scheduled.len())
            .and_then(|i| self.app.entries.get(*i))
            .map(|entry| RowKey::Entry(entry.transfer.id()))
    }

    fn action(&self, key: RowKey) -> Option<Message> {
        if self.app.has_modal() {
            return None;
        }
        match key {
            RowKey::Entry(id) => Some(if self.app.waiting_site_credentials(id) {
                Message::OpenSiteCredentials(id)
            } else {
                Message::Select(id)
            }),
            RowKey::Scheduled(id) => Some(if self.app.waiting_site_credentials(DownloadId(id)) {
                Message::OpenSiteCredentials(DownloadId(id))
            } else {
                Message::ShowScheduled
            }),
            _ => None,
        }
    }

    fn revalidate_cursor(&self, focus: &mut RowFocus) {
        if let Some((index, key)) = focus.cursor
            && self.key_at(index) != Some(key)
        {
            // A sort or filter can move the same identity. Never adopt a
            // different record merely because its index matches.
            focus.cursor = (0..self.count)
                .find(|index| self.key_at(*index) == Some(key))
                .map(|index| (index, key));
        }
        if self.count == 0 || self.app.has_modal() {
            focus.unfocus();
        }
    }

    fn offset(&self, height: f32) -> f32 {
        self.app
            .history_scroll_y
            .get()
            .clamp(0.0, (self.count as f32 * ROW_STRIDE - height).max(0.0))
    }

    fn first_visible(&self, height: f32) -> usize {
        ((self.offset(height) / ROW_STRIDE).floor() as usize).min(self.count.saturating_sub(1))
    }

    fn reveal(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        index: usize,
    ) {
        let height = layout.bounds().height;
        let old = self.offset(height);
        let top = index as f32 * ROW_STRIDE;
        let bottom = top + ROW_HEIGHT;
        let offset = if top < old || height < ROW_HEIGHT {
            top
        } else if bottom > old + height {
            bottom - height
        } else {
            old
        };
        let offset = offset.clamp(0.0, (self.count as f32 * ROW_STRIDE - height).max(0.0));
        if offset != old {
            let mut scroll = operation::scrollable::scroll_to::<()>(
                Id::new(HISTORY_SCROLL),
                AbsoluteOffset {
                    x: None,
                    y: Some(offset),
                },
            );
            self.child
                .as_widget_mut()
                .operate(tree, layout, renderer, &mut scroll);
            self.app.history_scroll_y.set(offset);
            if self
                .window
                .as_ref()
                .is_some_and(|window| window_for(self.count, offset, height) != *window)
            {
                shell.publish(Message::HistoryScrolled(offset));
            }
        }
        shell.request_redraw();
    }
}

impl Widget<Message, Theme, Renderer> for VirtualScroll<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<RowFocus>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(RowFocus::default())
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
        self.revalidate_cursor(tree.state.downcast_mut::<RowFocus>());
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
        let state = tree.state.downcast_mut::<RowFocus>();
        if self.count != 0 && !self.app.has_modal() {
            let was_focused = state.is_focused();
            operation.focusable(Some(&Id::new(HISTORY_LIST)), layout.bounds(), state);
            if !was_focused && state.is_focused() {
                let index = self.first_visible(layout.bounds().height);
                state.cursor = self.key_at(index).map(|key| (index, key));
            }
        }
        let mut semantic = Semantic::new(HISTORY_LIST, Role::Table, self.name.as_str());
        semantic.disabled = self.app.has_modal() || self.count == 0;
        semantic.focused = state.is_focused();
        if state.is_focused() {
            semantic.active_descendant = state.cursor.and_then(|(index, key)| {
                let offset = self.offset(layout.bounds().height);
                let top = index as f32 * ROW_STRIDE;
                (top < offset + layout.bounds().height && top + ROW_HEIGHT > offset)
                    .then(|| row_id(key))
                    .flatten()
            });
        }
        operation.custom(Some(&Id::new(HISTORY_LIST)), layout.bounds(), &mut semantic);
        operation.traverse(&mut |operation| {
            self.child
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation);
        });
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
        let state = tree.state.downcast_mut::<RowFocus>();
        let bounds = layout.bounds();
        if state.focus.hide_on_pointer(event) {
            shell.request_redraw();
        }
        let pointer = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => cursor.position(),
            Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => None,
        };
        if let Some(position) = pointer {
            let focused = !shell.is_event_captured()
                && !self.app.has_modal()
                && self.count != 0
                && bounds.contains(position)
                && viewport.contains(position);
            if state.focus.pointer(focused) {
                shell.request_redraw();
            }
            if focused {
                let index = ((position.y - bounds.y + self.offset(bounds.height)) / ROW_STRIDE)
                    .floor() as usize;
                state.cursor = self.key_at(index).map(|key| (index, key));
                shell.request_redraw();
            }
        }
        if state.is_focused()
            && !self.app.has_modal()
            && self.count != 0
            && !shell.is_event_captured()
            && viewport.intersects(&bounds)
            && let Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key),
                modifiers,
                repeat,
                ..
            }) = event
            && modifiers.is_empty()
        {
            use keyboard::key::Named;
            if state.focus.keyboard() {
                shell.request_redraw();
            }
            let current = state.cursor.map(|(index, _)| index);
            let first = self.first_visible(bounds.height);
            let page = (bounds.height / ROW_STRIDE).floor().max(1.0) as usize;
            let target = match key {
                Named::ArrowUp => Some(current.map_or(first, |i| i.saturating_sub(1))),
                Named::ArrowDown => Some(current.map_or(first, |i| (i + 1).min(self.count - 1))),
                Named::Home => Some(0),
                Named::End => Some(self.count - 1),
                Named::PageUp => Some(current.map_or(first, |i| i.saturating_sub(page))),
                Named::PageDown => {
                    Some(current.map_or(first, |i| i.saturating_add(page).min(self.count - 1)))
                }
                _ => None,
            };
            if let Some(index) = target {
                state.cursor = self.key_at(index).map(|key| (index, key));
                self.reveal(&mut tree.children[0], layout, renderer, shell, index);
                shell.capture_event();
                return;
            }
            if matches!(key, Named::Enter | Named::Space) {
                // A repeated key cannot repeatedly enter a progress dialog.
                // A stale cursor may never activate the new occupant of its index.
                if !repeat
                    && let Some((index, key)) = state.cursor
                    && self.key_at(index) == Some(key)
                {
                    let offset = self.offset(bounds.height);
                    let top = index as f32 * ROW_STRIDE;
                    let mounted = self
                        .window
                        .as_ref()
                        .is_none_or(|window| window.contains(&index));
                    if mounted && top < offset + bounds.height && top + ROW_HEIGHT > offset {
                        if let Some(message) = self.action(key) {
                            shell.publish(message);
                        }
                    } else {
                        // After wheel motion or sorting, first reveal the target.
                        // An invisible or unmounted row cannot activate.
                        self.reveal(&mut tree.children[0], layout, renderer, shell, index);
                    }
                }
                shell.capture_event();
                return;
            }
        }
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
                self.app.history_scroll_y.set(offset);
                if self.window.as_ref().is_none_or(|window| {
                    &window_for(self.count, offset, layout.bounds().height) == window
                }) {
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
        let state = tree.state.downcast_ref::<RowFocus>();
        if state.focus.visible()
            && let Some((index, key)) = state.cursor
            && self.key_at(index) == Some(key)
        {
            let bounds = layout.bounds();
            let row = Rectangle {
                x: bounds.x,
                y: bounds.y + index as f32 * ROW_STRIDE - self.offset(bounds.height),
                width: layout
                    .children()
                    .next()
                    .map_or(bounds.width, |child| child.bounds().width)
                    .min(bounds.width),
                height: ROW_HEIGHT,
            };
            if let Some(clip) = bounds
                .intersection(viewport)
                .and_then(|clip| clip.intersection(&row))
            {
                renderer.with_layer(clip, |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: row,
                            border: control_border(self.outline, 1.0),
                            snap: true,
                            ..renderer::Quad::default()
                        },
                        Color::TRANSPARENT,
                    );
                });
            }
        }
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
