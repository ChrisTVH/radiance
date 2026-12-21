use super::Grid;
use crate::{app::Message, ui::picker::Action};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout as WidgetLayout, Shell, Widget, layout, mouse, renderer,
        widget::{self, Tree},
    },
};

// The entries contain only mouse areas and passive presentation widgets.
// Let Scrollable handle wheel/touch motion and frames without forwarding
// these to every tile's hover state. Real cursor moves and selection still
// use the native MouseArea, including its existing double-click behavior.
pub(super) struct EntryEvents<'a> {
    child: Element<'a, Message>,
    filter: EventFilter,
}

impl<'a> EntryEvents<'a> {
    pub(super) fn tiles(child: Element<'a, Message>) -> Element<'a, Message> {
        Element::new(Self {
            child,
            filter: EventFilter::Tiles,
        })
    }

    pub(super) fn scroll(
        child: Element<'a, Message>,
        grid: Grid,
        window: std::ops::Range<usize>,
        entry_hint: bool,
    ) -> Element<'a, Message> {
        Element::new(Self {
            child,
            filter: EventFilter::Scroll {
                grid,
                window,
                entry_hint,
            },
        })
    }
}

enum EventFilter {
    Tiles,
    Scroll {
        grid: Grid,
        window: std::ops::Range<usize>,
        entry_hint: bool,
    },
}

fn dispatch_to_entries(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(
            mouse::Event::CursorEntered
                | mouse::Event::CursorLeft
                | mouse::Event::CursorMoved { .. }
                | mouse::Event::ButtonPressed(_)
        ) | Event::Touch(iced::touch::Event::FingerPressed { .. })
    )
}

impl Widget<Message, Theme, Renderer> for EntryEvents<'_> {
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
        layout: WidgetLayout<'_>,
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
        event: &Event,
        layout: WidgetLayout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        match &self.filter {
            EventFilter::Tiles if !dispatch_to_entries(event) => (),
            EventFilter::Tiles => self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            ),
            EventFilter::Scroll {
                grid,
                window,
                entry_hint,
            } => {
                let mut messages = Vec::new();
                let mut filtered = Shell::new(&mut messages);
                if shell.is_event_captured() {
                    filtered.capture_event();
                }
                self.child.as_widget_mut().update(
                    &mut tree.children[0],
                    event,
                    layout,
                    cursor,
                    renderer,
                    clipboard,
                    &mut filtered,
                    viewport,
                );
                // Preserve redraws/capture even when the native scroll stays
                // within the rows already mounted. Only a changed window or
                // clearing a real hover needs a message to the application.
                shell.request_redraw_at(filtered.redraw_request());
                if filtered.is_event_captured() {
                    shell.capture_event();
                }
                if filtered.is_layout_invalid() {
                    shell.invalidate_layout();
                }
                if filtered.are_widgets_invalid() {
                    shell.invalidate_widgets();
                }
                shell.request_input_method(filtered.input_method());
                for message in messages {
                    if !matches!(&message, Message::Picker(Action::Scrolled { offset, .. })
                        if !entry_hint && &grid.window(*offset) == window)
                    {
                        shell.publish(message);
                    } else {
                        // Native scrolling moved the content without sending
                        // App a new model value; still present that motion.
                        shell.request_redraw();
                    }
                }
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Point, window};

    #[test]
    fn scrolling_and_redraws_do_not_dispatch_to_the_tile_tree() {
        for delta in [
            mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
            mouse::ScrollDelta::Pixels { x: 0.0, y: 2.0 },
        ] {
            assert!(!dispatch_to_entries(&Event::Mouse(
                mouse::Event::WheelScrolled { delta }
            )));
        }
        assert!(!dispatch_to_entries(&Event::Window(
            window::Event::RedrawRequested(std::time::Instant::now())
        )));
        assert!(dispatch_to_entries(&Event::Mouse(
            mouse::Event::CursorMoved {
                position: Point::ORIGIN
            }
        )));
        assert!(dispatch_to_entries(&Event::Mouse(
            mouse::Event::ButtonPressed(mouse::Button::Left)
        )));
        assert!(dispatch_to_entries(&Event::Mouse(mouse::Event::CursorLeft)));
    }
}
