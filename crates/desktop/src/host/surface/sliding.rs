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
    fn diff(&self, _: &mut Tree) {
        // Reconcile only if layout will actually visit the child.
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fixed(self.width), Length::Fill, Size::ZERO);
        if size.width == 0. && !self.measure {
            // A fully covered history keeps its widget tree, but its responsive
            // subtree (including row labels) is not constructed or laid out.
            // Transitions still measure at the final width, even at zero extent.
            return layout::Node::new(size);
        }
        // The hidden branch may have skipped reconciliation; compare against
        // the actual retained tree before laying out newly visible content.
        tree.diff_children(std::slice::from_ref(&self.content));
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
        let Some(child) = layout.children().next() else {
            return;
        };
        if self.interactive {
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], child, renderer, operation);
        } else if self.measure {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                child,
                renderer,
                &mut MeasureOnly(operation),
            );
        }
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
        if self.interactive && layout.bounds().width > 0. {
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Font, Pixels, advanced::renderer::Headless, futures::FutureExt};

    struct Probe;
    impl Widget<(), Theme, Renderer> for Probe {
        fn size(&self) -> Size<Length> {
            Size::new(Length::Fill, Length::Fill)
        }
        fn tag(&self) -> tree::Tag {
            tree::Tag::of::<usize>()
        }
        fn state(&self) -> tree::State {
            tree::State::new(0usize)
        }
        fn layout(
            &mut self,
            tree: &mut Tree,
            _: &Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            *tree.state.downcast_mut::<usize>() += 1;
            layout::Node::new(limits.max())
        }
        fn draw(
            &self,
            _: &Tree,
            _: &mut Renderer,
            _: &Theme,
            _: &renderer::Style,
            _: Layout<'_>,
            _: mouse::Cursor,
            _: &Rectangle,
        ) {
        }
    }

    #[test]
    fn fully_hidden_history_defers_layout_without_resetting_child_state() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .unwrap();
        let limits = layout::Limits::new(Size::ZERO, Size::new(1200., 720.));
        let build =
            |width, measure| sliding_history(Element::new(Probe), width, 600., width > 0., measure);
        let mut initial = build(600., true);
        let mut tree = Tree::new(initial.as_widget());
        initial
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(*tree.children[0].state.downcast_ref::<usize>(), 1);
        for _ in 0..8 {
            let mut hidden = build(0., false);
            tree.diff(hidden.as_widget());
            let node = hidden.as_widget_mut().layout(&mut tree, &renderer, &limits);
            assert_eq!(node.size(), Size::new(0., 720.));
            assert!(Layout::new(&node).children().next().is_none());
            assert_eq!(*tree.children[0].state.downcast_ref::<usize>(), 1);
        }
        // During transition, zero visible width still needs the real geometry.
        let mut measuring = build(0., true);
        tree.diff(measuring.as_widget());
        let node = measuring
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(
            Layout::new(&node).children().next().unwrap().bounds().width,
            600.
        );
        assert_eq!(*tree.children[0].state.downcast_ref::<usize>(), 2);
        let mut visible = build(600., true);
        tree.diff(visible.as_widget());
        visible
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(*tree.children[0].state.downcast_ref::<usize>(), 3);
    }
}
