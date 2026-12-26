//! Position, draw and apply context-menu commands.
use super::shortcuts::{PasteClipboard, shortcut_events};
use super::*;
use iced::advanced::{
    Renderer as _,
    text::{Paragraph as _, Renderer as _},
};
pub(super) const MENU_WIDTH: f32 = 213.0;
pub(super) const ROW_HEIGHT: f32 = 30.0;
pub(super) const PAD: f32 = 4.0;
const INSET: f32 = 8.0;
const GAP: f32 = 12.0;

fn text_style(bounds: Size) -> text::Text<(), Font> {
    text::Text {
        content: (),
        bounds,
        size: Pixels(13.0),
        line_height: text::LineHeight::default(),
        font: Font::DEFAULT,
        align_x: alignment::Horizontal::Left.into(),
        align_y: alignment::Vertical::Center,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    }
}

fn natural_width(content: &str) -> f32 {
    type Paragraph = <Renderer as text::Renderer>::Paragraph;
    Paragraph::with_text(text_style(Size::new(f32::INFINITY, f32::INFINITY)).with_content(content))
        .min_width()
        .ceil()
}

fn shortcut(action: Action) -> String {
    let (key, modifier) = action.shortcut();
    format!("{modifier}{key}")
}

pub(super) fn menu_width(labels: &[LocalizedText; 4], available: f32) -> f32 {
    Action::ALL
        .into_iter()
        .fold(MENU_WIDTH, |width, action| {
            width.max(
                2.0 * (PAD + INSET)
                    + natural_width(&labels[action as usize])
                    + GAP
                    + natural_width(&shortcut(action)),
            )
        })
        .min(available)
}

// Keep both clips inside the row even when the window is too narrow for the label.
pub(super) fn text_columns(row: Rectangle, shortcut_width: f32) -> (Rectangle, Rectangle) {
    let inset = INSET.min(row.width / 2.0);
    let inner = (row.width - 2.0 * inset).max(0.0);
    let right = shortcut_width.min(inner);
    let label = Rectangle {
        x: row.x + inset,
        width: (inner - right - GAP).max(0.0),
        ..row
    };
    let shortcut = Rectangle {
        x: row.x + inset + inner - right,
        width: right,
        ..row
    };
    (label, shortcut)
}

pub(super) struct Menu<'a, 'widget, M> {
    pub(super) anchor: Point,
    pub(super) state: &'a mut State,
    pub(super) input: &'a mut dyn Widget<M, Theme, Renderer>,
    pub(super) tree: &'a mut Tree,
    pub(super) input_layout: Layout<'widget>,
    pub(super) input_viewport: Rectangle,
    pub(super) paste: &'a PasteMode<M>,
    pub(super) has_text: bool,
    pub(super) labels: &'a [LocalizedText; 4],
    pub(super) colors: Colors,
}

impl<M> Menu<'_, '_, M> {
    pub(super) fn row_height(bounds: Rectangle) -> f32 {
        ((bounds.height - 2.0 * PAD).max(0.0) / Action::ALL.len() as f32).min(ROW_HEIGHT)
    }

    fn rows(bounds: Rectangle) -> impl Iterator<Item = (Action, Rectangle)> {
        let height = Self::row_height(bounds);
        Action::ALL
            .into_iter()
            .enumerate()
            .map(move |(index, action)| {
                (
                    action,
                    Rectangle {
                        x: bounds.x + PAD,
                        y: bounds.y + PAD + index as f32 * height,
                        width: (bounds.width - 2.0 * PAD).max(0.0),
                        height,
                    },
                )
            })
    }

    fn active_row(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Action> {
        let position = cursor.position()?;
        Self::rows(bounds).find_map(|(action, row)| {
            (self.state.actions.enabled(action) && row.contains(position)).then_some(action)
        })
    }

    fn dispatch(
        &mut self,
        action: Action,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        if matches!(action, Action::Paste) {
            // The system clipboard may have changed since the menu opened.
            // Pass the exact value just validated to the editor; a second OS
            // read could be empty and Iced would delete the current selection.
            let Some(content) = self.paste.read(clipboard) else {
                return;
            };
            if let PasteMode::BatchLinks(on_batch) = self.paste {
                shell.publish(on_batch(content));
            } else {
                self.edit(action, renderer, &mut PasteClipboard(content), shell);
            }
        } else {
            self.edit(action, renderer, clipboard, shell);
        }
    }

    fn edit(
        &mut self,
        action: Action,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        let Some(editor) = editor_state_mut(self.tree) else {
            return;
        };
        let selection = editor_cursor(editor, self.has_text);
        // Iced deletes a grapheme on Cut without a selection. Check again
        // here instead of assuming the state still matches the open menu.
        if matches!(action, Action::Cut | Action::Copy)
            && !matches!(selection, cursor::State::Selection { .. })
        {
            return;
        }
        let temporary_focus = !editor.is_focused();
        if temporary_focus {
            // Iced's focus() moves the caret to the end. Restore the native
            // position and selection (including its direction) before editing.
            editor.focus();
            match selection {
                cursor::State::Index(index) => editor.move_cursor_to(index),
                cursor::State::Selection { start, end } => editor.select_range(start, end),
            }
        }
        for event in shortcut_events(action, self.state.modifiers) {
            self.input.update(
                self.tree,
                &Event::Keyboard(event),
                self.input_layout,
                mouse::Cursor::Unavailable,
                renderer,
                clipboard,
                shell,
                &self.input_viewport,
            );
        }

        if temporary_focus && let Some(editor) = editor_state_mut(self.tree) {
            editor.unfocus();
        }
    }
}

impl<M> overlay::Overlay<M, Theme, Renderer> for Menu<'_, '_, M> {
    fn layout(&mut self, _: &Renderer, available: Size) -> layout::Node {
        let size = Size::new(
            menu_width(self.labels, available.width),
            (2.0 * PAD + ROW_HEIGHT * Action::ALL.len() as f32).min(available.height),
        );
        let x = self
            .anchor
            .x
            .clamp(0.0, (available.width - size.width).max(0.0));
        let y = if self.anchor.y + size.height > available.height {
            (self.anchor.y - size.height).max(0.0)
        } else {
            self.anchor.y.max(0.0)
        };
        layout::Node::new(size).move_to(Point::new(x, y))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        // Fill two rectangles so the software renderer does not soften
        // the corners when stroking a one-pixel border.
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                snap: true,
                ..renderer::Quad::default()
            },
            color(self.colors.rule),
        );
        let panel = bounds.shrink(1.0);
        if panel.width > 0.0 && panel.height > 0.0 {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: panel,
                    snap: true,
                    ..renderer::Quad::default()
                },
                color(self.colors.panel),
            );
        }
        let active = self
            .state
            .keyboard_choice
            .or_else(|| self.active_row(bounds, cursor));
        for (action, row) in Self::rows(bounds) {
            let height = row.height;
            let enabled = self.state.actions.enabled(action);
            let hovered = Some(action) == active;
            if hovered {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: row,
                        ..renderer::Quad::default()
                    },
                    color(self.colors.selected),
                );
            }
            let ink = color(if hovered {
                self.colors.on_selected
            } else if enabled {
                self.colors.text
            } else {
                self.colors.muted
            });
            let label = &self.labels[action as usize];
            let shortcut = shortcut(action);
            let (left, right) = text_columns(row, natural_width(&shortcut));
            draw_text(
                renderer,
                label.to_string(),
                Point::new(left.x, row.y + height / 2.0),
                left,
                ink,
                alignment::Horizontal::Left,
            );
            draw_text(
                renderer,
                shortcut,
                Point::new(right.x + right.width, row.y + height / 2.0),
                right,
                ink,
                alignment::Horizontal::Right,
            );
        }
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        // An event batch can retain this overlay briefly after it closes.
        if self.state.anchor.is_none() {
            return;
        }
        match event {
            Event::Mouse(
                mouse::Event::CursorMoved { .. }
                | mouse::Event::CursorEntered
                | mouse::Event::CursorLeft,
            ) => {
                let row = if matches!(event, Event::Mouse(mouse::Event::CursorLeft)) {
                    None
                } else {
                    self.active_row(layout.bounds(), cursor)
                };
                if self.state.hovered != row || self.state.keyboard_choice.take().is_some() {
                    self.state.hovered = row;
                    self.state.keyboard_choice = None;
                    shell.request_redraw();
                }
                return;
            }
            Event::Window(iced::window::Event::RedrawRequested(_)) => {
                self.state.hovered = self.active_row(layout.bounds(), cursor);
                return;
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(action) = self.active_row(layout.bounds(), cursor) {
                    self.dispatch(action, renderer, clipboard, shell);
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Mouse(mouse::Event::WheelScrolled { .. })
            | Event::Window(iced::window::Event::Unfocused) => {}
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.state.modifiers = *modifiers;
                return;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                repeat,
                ..
            }) => {
                use keyboard::{Key, Modifiers, key::Named};
                // The visible menu owns keyboard navigation. Do not let Tab,
                // unbound keys or accelerators reach another control.
                shell.capture_event();
                match (key, *modifiers) {
                    (Key::Named(Named::Escape), mods) if mods.is_empty() => {}
                    (Key::Named(Named::ArrowDown | Named::ArrowUp | Named::Tab), mods)
                        if mods.is_empty()
                            || (key == &Key::Named(Named::Tab) && mods == Modifiers::SHIFT) =>
                    {
                        let previous = key == &Key::Named(Named::ArrowUp) || mods.shift();
                        self.state.keyboard_choice = self
                            .state
                            .actions
                            .next(self.state.keyboard_choice.or(self.state.hovered), previous);
                        shell.request_redraw();
                        return;
                    }
                    (Key::Named(Named::Home | Named::End), mods) if mods.is_empty() => {
                        self.state.keyboard_choice = self
                            .state
                            .actions
                            .next(None, key == &Key::Named(Named::End));
                        shell.request_redraw();
                        return;
                    }
                    (Key::Named(Named::Enter | Named::Space), mods)
                        if mods.is_empty() && !repeat =>
                    {
                        if let Some(action) = self.state.keyboard_choice.or(self.state.hovered)
                            && self.state.actions.enabled(action)
                        {
                            self.dispatch(action, renderer, clipboard, shell);
                        } else {
                            return;
                        }
                    }
                    _ => return,
                }
            }
            Event::Keyboard(_) | Event::InputMethod(_) => {
                shell.capture_event();
                return;
            }
            _ => return,
        }
        self.state.anchor = None;
        self.state.hovered = None;
        self.state.keyboard_choice = None;
        shell.request_redraw();
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
    ) -> mouse::Interaction {
        if self.state.anchor.is_none() || !cursor.is_over(layout.bounds()) {
            mouse::Interaction::None
        } else if self.active_row(layout.bounds(), cursor).is_some() {
            mouse::Interaction::Pointer
        } else {
            // A disabled row or padding still belongs to the opaque menu.
            mouse::Interaction::Idle
        }
    }
}

fn draw_text(
    renderer: &mut Renderer,
    content: String,
    position: Point,
    bounds: Rectangle,
    ink: Color,
    align_x: alignment::Horizontal,
) {
    let mut style = text_style(bounds.size()).with_content(content);
    style.align_x = align_x.into();
    renderer.fill_text(style, position, ink, bounds);
}
