//! Clip the history at its final width instead of reflowing it on every frame.
use super::*;
use iced::advanced::Renderer as _;

pub(crate) fn sliding_history<'a, M: 'a>(
    content: Element<'a, M>,
    width: f32,
    full_width: f32,
    interactive: bool,
    measure: bool,
) -> Element<'a, M> {
    Element::new(SlidingHistory {
        content,
        width,
        full_width,
        interactive,
        measure,
    })
}
struct SlidingHistory<'a, M> {
    content: Element<'a, M>,
    width: f32,
    full_width: f32,
    interactive: bool,
    measure: bool,
}
impl<M> Widget<M, Theme, Renderer> for SlidingHistory<'_, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fill)
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.content.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fixed(self.width), Length::Fill, Size::ZERO);
        let full = Size::new(self.full_width, size.height);
        let child = self
            .content
            .as_widget_mut()
            .layout(
                &mut tree.children[0],
                renderer,
                &layout::Limits::new(full, full),
            )
            .move_to(Point::new(size.width - self.full_width, 0.));
        layout::Node::with_children(size, vec![child])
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
        if let Some(clip) = layout.bounds().intersection(viewport) {
            renderer.with_layer(clip, |r| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    r,
                    theme,
                    style,
                    layout.children().next().expect("history"),
                    if self.interactive {
                        cursor
                    } else {
                        mouse::Cursor::Unavailable
                    },
                    &clip,
                )
            });
        }
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.measure {
            return;
        }
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout.children().next().expect("history"),
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if self.interactive
            && let Some(clip) = layout.bounds().intersection(viewport)
        {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.children().next().expect("history"),
                cursor,
                renderer,
                clipboard,
                shell,
                &clip,
            );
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
        if self.interactive
            && let Some(clip) = layout.bounds().intersection(viewport)
        {
            self.content.as_widget().mouse_interaction(
                &tree.children[0],
                layout.children().next().expect("history"),
                cursor,
                &clip,
                renderer,
            )
        } else {
            mouse::Interaction::None
        }
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'a, M, Theme, Renderer>> {
        if self.interactive {
            self.content.as_widget_mut().overlay(
                &mut tree.children[0],
                layout.children().next().expect("history"),
                renderer,
                viewport,
                translation,
            )
        } else {
            None
        }
    }
}

pub(crate) fn transition_divider<'a>(
    width: f32,
    scale: f32,
    colors: Colors,
) -> Element<'a, SurfaceEvent> {
    Element::new(TransitionDivider {
        width,
        scale,
        colors,
    })
}
struct TransitionDivider {
    width: f32,
    scale: f32,
    colors: Colors,
}
impl Widget<SurfaceEvent, Theme, Renderer> for TransitionDivider {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fill)
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fixed(self.width), Length::Fill, Size::ZERO))
    }
    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let b = layout.bounds();
        let width = (1. / self.scale).min(b.width);
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: b.center_x() - width / 2.,
                    y: b.y,
                    width,
                    height: b.height,
                },
                snap: true,
                ..Default::default()
            },
            crate::color(self.colors.rule),
        );
    }
}
