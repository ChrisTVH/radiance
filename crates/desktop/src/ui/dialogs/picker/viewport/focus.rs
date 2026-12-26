//! One keyboard entry point for the virtualized file chooser.
use super::{Grid, SCROLL, msg};
use crate::{
    app::Message,
    color,
    ui::{
        focus::ControlFocus,
        interaction::{Role, Semantic},
        picker::{Action, Entry, Hint, Layout, Picker},
        style::control_border,
    },
};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout as WidgetLayout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        widget::{
            Id, Operation, Tree,
            operation::{self, Focusable, scrollable::AbsoluteOffset},
            tree,
        },
    },
    keyboard,
};
use radiance_desktop::{i18n::Language, theme::Colors};

pub(super) const ENTRIES: &str = "picker.entries";

pub(super) fn entry_id(generation: u64, index: usize) -> Id {
    // Unlike a path or filename this is an opaque listing-local identity.
    Id::from(format!("picker.entry.{generation}.{index}"))
}

pub(super) fn wrap<'a>(
    child: Element<'a, Message>,
    picker: &'a Picker,
    grid: Grid,
    window: std::ops::Range<usize>,
    language: &Language,
    colors: Colors,
) -> Element<'a, Message> {
    Element::new(FocusEntries {
        child,
        picker,
        grid,
        window,
        name: super::super::picker_title(picker.purpose, language).to_owned(),
        outline: color(colors.bar),
    })
}

struct FocusEntries<'a> {
    child: Element<'a, Message>,
    picker: &'a Picker,
    grid: Grid,
    window: std::ops::Range<usize>,
    name: String,
    outline: Color,
}

struct State {
    generation: u64,
    focus: ControlFocus,
    index: Option<usize>,
}
impl Focusable for State {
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

impl FocusEntries<'_> {
    fn enabled(&self) -> bool {
        self.picker.ready() && self.picker.page_len() != 0
    }

    fn offset(&self) -> f32 {
        self.picker.scroll_y.get().clamp(
            0.0,
            (self.grid.height() - self.grid.viewport_height).max(0.0),
        )
    }

    fn first_visible(&self) -> usize {
        let row = ((self.offset() - self.grid.pad_y) / self.grid.stride)
            .floor()
            .max(0.0) as usize;
        row.saturating_mul(self.grid.columns)
            .min(self.picker.page_len().saturating_sub(1))
    }

    fn entry(&self, index: usize) -> Option<&Entry> {
        (index < self.picker.page_len())
            .then(|| self.picker.page_slice(index..index + 1).next())
            .flatten()
    }

    fn visible(&self, index: usize) -> bool {
        if self.entry(index).is_none() {
            return false;
        }
        let row = index / self.grid.columns;
        let top = self.grid.pad_y + row as f32 * self.grid.stride;
        let bottom = top + self.grid.stride - self.grid.gap;
        let offset = self.offset();
        self.window.contains(&row) && top < offset + self.grid.viewport_height && bottom > offset
    }

    fn tile_width(&self, layout: WidgetLayout<'_>) -> f32 {
        match self.picker.layout {
            Layout::List => {
                let content = layout
                    .children()
                    .next()
                    .map_or(layout.bounds().width, |child| child.bounds().width);
                (content - 2.0 * self.grid.pad_x).max(0.0)
            }
            Layout::Small => 110.0,
            Layout::Large => 128.0,
        }
    }

    fn tile_rect(&self, index: usize, layout: WidgetLayout<'_>) -> Rectangle {
        let bounds = layout.bounds();
        let width = self.tile_width(layout);
        Rectangle {
            x: bounds.x
                + self.grid.pad_x
                + (index % self.grid.columns) as f32 * (width + self.grid.gap),
            y: bounds.y + self.grid.pad_y + (index / self.grid.columns) as f32 * self.grid.stride
                - self.offset(),
            width,
            height: self.grid.stride - self.grid.gap,
        }
    }

    fn hit(&self, position: Point, layout: WidgetLayout<'_>) -> Option<usize> {
        let bounds = layout.bounds();
        let x = position.x - bounds.x - self.grid.pad_x;
        let y = position.y - bounds.y - self.grid.pad_y + self.offset();
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let column = (x / (self.tile_width(layout) + self.grid.gap)).floor() as usize;
        let row = (y / self.grid.stride).floor() as usize;
        if column >= self.grid.columns || row >= self.grid.rows {
            return None;
        }
        let index = row * self.grid.columns + column;
        (self.visible(index) && self.tile_rect(index, layout).contains(position)).then_some(index)
    }

    fn reveal(
        &mut self,
        child: &mut Tree,
        layout: WidgetLayout<'_>,
        renderer: &Renderer,
        index: usize,
        shell: &mut Shell<'_, Message>,
    ) {
        let row = index / self.grid.columns;
        let top = self.grid.pad_y + row as f32 * self.grid.stride;
        let bottom = top + self.grid.stride - self.grid.gap;
        let height = self.grid.viewport_height;
        let current = self.offset();
        let next = if top < current || height < self.grid.stride - self.grid.gap {
            top
        } else if bottom > current + height {
            bottom - height
        } else {
            current
        };
        let next = next.clamp(0.0, (self.grid.height() - height).max(0.0));
        if next != current {
            let mut scroll = operation::scrollable::scroll_to::<()>(
                Id::new(SCROLL),
                AbsoluteOffset {
                    x: None,
                    y: Some(next),
                },
            );
            self.child
                .as_widget_mut()
                .operate(child, layout, renderer, &mut scroll);
            self.picker.scroll_y.set(next);
            if self.grid.window(next) != self.window
                || matches!(self.picker.hint, Some(Hint::Entry(_)))
            {
                shell.publish(msg(Action::Scrolled {
                    generation: self.picker.listing_generation,
                    offset: next,
                }));
            }
        }
        shell.request_redraw();
    }
}

impl Widget<Message, Theme, Renderer> for FocusEntries<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            generation: self.picker.listing_generation,
            focus: ControlFocus::default(),
            index: None,
        })
    }
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
        let state = tree.state.downcast_mut::<State>();
        if state.generation != self.picker.listing_generation || !self.enabled() {
            state.index = None;
            state.generation = self.picker.listing_generation;
            state.unfocus();
        }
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
        layout: WidgetLayout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if self.enabled() {
            let was_focused = state.is_focused();
            operation.focusable(Some(&Id::new(ENTRIES)), layout.bounds(), state);
            if !was_focused && state.is_focused() {
                state.index = Some(self.first_visible());
            }
        }
        let mut semantic = Semantic::new(ENTRIES, Role::ListBox, self.name.as_str());
        semantic.disabled = !self.enabled();
        semantic.focused = self.enabled() && state.is_focused();
        if semantic.focused
            && let Some(index) = state.index.filter(|i| self.visible(*i))
        {
            semantic.active_descendant = Some(entry_id(self.picker.listing_generation, index));
        }
        operation.custom(Some(&Id::new(ENTRIES)), layout.bounds(), &mut semantic);
        operation.traverse(&mut |operation| {
            self.child
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation)
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: WidgetLayout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if state.focus.hide_on_pointer(event) {
            shell.request_redraw();
        }
        let pointer = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => cursor.position(),
            Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => None,
        };
        if let Some(position) = pointer {
            let hit = if self.enabled() && !shell.is_event_captured() && viewport.contains(position)
            {
                self.hit(position, layout)
            } else {
                None
            };
            let focused = hit.is_some();
            if state.focus.pointer(focused) || (focused && state.index != hit) {
                shell.request_redraw();
            }
            if hit.is_some() {
                state.index = hit;
            }
        }
        if state.is_focused()
            && state.generation == self.picker.listing_generation
            && self.enabled()
            && !shell.is_event_captured()
            && viewport.intersects(&layout.bounds())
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
            let count = self.picker.page_len();
            let columns = self.grid.columns;
            let page = (self.grid.viewport_height / self.grid.stride)
                .floor()
                .max(1.0) as usize
                * columns;
            let first = self.first_visible();
            let index = state.index;
            let next = match key {
                Named::ArrowLeft => Some(index.map_or(first, |i| i.saturating_sub(1))),
                Named::ArrowRight => Some(index.map_or(first, |i| (i + 1).min(count - 1))),
                Named::ArrowUp => Some(index.map_or(first, |i| i.saturating_sub(columns))),
                Named::ArrowDown => {
                    Some(index.map_or(first, |i| i.saturating_add(columns).min(count - 1)))
                }
                Named::Home => Some(0),
                Named::End => Some(count - 1),
                Named::PageUp => Some(index.map_or(first, |i| i.saturating_sub(page))),
                Named::PageDown => {
                    Some(index.map_or(first, |i| i.saturating_add(page).min(count - 1)))
                }
                _ => None,
            };
            if let Some(index) = next {
                state.index = Some(index);
                self.reveal(&mut tree.children[0], layout, renderer, index, shell);
                shell.capture_event();
                return;
            }
            if matches!(key, Named::Enter | Named::Space) {
                if !repeat
                    && let Some(index) = state.index
                    && let Some(entry) = self.entry(index)
                {
                    if !self.visible(index) {
                        self.reveal(&mut tree.children[0], layout, renderer, index, shell);
                    } else {
                        // Return opens directories, like double-click. Space
                        // uses the ordinary selection action (including upload
                        // toggling). Return on a file selects but never
                        // implicitly confirms a destination or upload.
                        let action = match key {
                            Named::Enter if entry.directory => {
                                Some(Action::Enter(entry.path.clone()))
                            }
                            Named::Enter if self.picker.is_selected(entry) => None,
                            _ => Some(Action::Select(entry.path.clone())),
                        };
                        if let Some(action) = action {
                            shell.publish(msg(action));
                        }
                    }
                }
                shell.capture_event();
                return;
            }
        }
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
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: WidgetLayout<'_>,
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
        let state = tree.state.downcast_ref::<State>();
        if state.focus.visible()
            && let Some(index) = state.index.filter(|i| self.visible(*i))
        {
            let tile = self.tile_rect(index, layout);
            if let Some(clip) = layout
                .bounds()
                .intersection(viewport)
                .and_then(|rect| rect.intersection(&tile))
            {
                renderer.with_layer(clip, |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: tile,
                            border: control_border(self.outline, 1.0),
                            snap: true,
                            ..renderer::Quad::default()
                        },
                        Color::TRANSPARENT,
                    )
                });
            }
        }
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: WidgetLayout<'_>,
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
