//! The line is thinner than its target. Dimensions passed by Iced are in
//! viewport units; the minimum usable pane width is an OS logical dimension.
use super::*;
use iced::advanced::Renderer as _;

pub(crate) fn split_width(total: f32, ratio: f32, text_scale: f32) -> f32 {
    if !total.is_finite() || total <= 0.0 {
        return 0.;
    }
    let scale = safe_scale(text_scale);
    let usable = (total - divider_width(scale)).max(0.);
    let ratio = if ratio.is_finite() {
        ratio.clamp(0., 1.)
    } else {
        0.5
    };
    let left = 408. / scale;
    let right = 220. / scale;
    if usable < left + right {
        // Keep both panes usable if the monitor cannot accommodate both minima.
        return usable * (left / (left + right));
    }
    (usable * ratio).clamp(left, usable - right)
}

pub(crate) fn divider<'a>(
    available_width: f32,
    text_scale: f32,
    colors: Colors,
) -> Element<'a, SurfaceEvent> {
    Element::new(Divider {
        total: available_width,
        scale: safe_scale(text_scale),
        colors,
    })
}

struct Divider {
    total: f32,
    scale: f32,
    colors: Colors,
}
#[derive(Default)]
struct Gesture {
    grab_offset: Option<f32>,
    last: Option<mouse::Click>,
}

impl Widget<SurfaceEvent, Theme, Renderer> for Divider {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(divider_width(self.scale)), Length::Fill)
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.size().width, Length::Fill, Size::ZERO))
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Gesture>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Gesture::default())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, SurfaceEvent>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<Gesture>();
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(bounds) =>
            {
                let Some(p) = cursor.position() else { return };
                let click = mouse::Click::new(p, mouse::Button::Left, state.last);
                state.last = Some(click);
                if click.kind() == mouse::click::Kind::Double {
                    shell.publish(SurfaceEvent::Divider(0.5));
                    state.grab_offset = None;
                } else {
                    state.grab_offset = Some(p.x - bounds.x);
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.grab_offset.is_some() => {
                let x = position.x - state.grab_offset.unwrap_or_default();
                let usable = self.total - divider_width(self.scale);
                if usable > 0. {
                    let clamped = split_width(self.total, x / usable, self.scale);
                    shell.publish(SurfaceEvent::Divider(clamped / usable));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.grab_offset.take().is_some() =>
            {
                shell.capture_event()
            }
            Event::Window(window::Event::Unfocused) => {
                state.grab_offset = None;
                state.last = None;
            }
            _ => {}
        }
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
        let width = 1. / self.scale;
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
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<Gesture>().grab_offset.is_some()
            || cursor.is_over(layout.bounds())
        {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn divider_stays_centered_and_respects_limits_in_system_units() {
        assert_eq!(split_width(1110., 0.5, 1.), 552.);
        assert_eq!(split_width(1110., -2., 1.), 408.);
        assert_eq!(split_width(555., -2., 2.) * 2., 408.);
        assert_eq!(split_width(1110., 2., 1.), 884.);
        assert_eq!(split_width(1110., f32::NAN, 1.), 552.);
        for width in [0., 1., 5., 300., 600.] {
            assert!((0.0..=width).contains(&split_width(width, 0.5, 1.)));
        }
    }
}
