use iced::{
    Color, Degrees, Element, Event, Length, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer, widget::Tree,
    },
    gradient,
};

use crate::{app::Message, color};
use radiance_desktop::theme::Colors;

/// Request the next redraw only while an animation is present in the view.
pub fn animation_frames(active: bool) -> Element<'static, Message> {
    Element::new(FramePump(active))
}

struct FramePump(bool);

impl Widget<Message, Theme, Renderer> for FramePump {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if self.0
            && matches!(
                event,
                Event::Window(iced::window::Event::RedrawRequested(_))
            )
        {
            shell.request_redraw();
        }
    }
}

pub(crate) const HATCH_HEIGHT: u32 = 5;
const PERIOD: u32 = 6;
const WEIGHT: u32 = 2;

pub fn hatched_rule(colors: Colors) -> Element<'static, Message> {
    Element::new(Hatch(color(colors.rule)))
}

struct Hatch(Color);

impl Widget<Message, Theme, Renderer> for Hatch {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(HATCH_HEIGHT as f32))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(HATCH_HEIGHT as f32))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let first = ((visible.x - bounds.x).floor() as u32 / PERIOD) * PERIOD;
        let last = (visible.x + visible.width - bounds.x).ceil() as u32;
        let height = (bounds.height.ceil() as u32).min(HATCH_HEIGHT);
        for tile in (first..last).step_by(PERIOD as usize) {
            let tile = tile as f32;
            let motif = Rectangle {
                x: bounds.x + tile + (HATCH_HEIGHT - 1) as f32 - height as f32,
                y: bounds.y,
                width: height as f32 + WEIGHT as f32 + 1.0,
                height: height as f32,
            };
            let Some(clip) = motif.intersection(&visible) else {
                continue;
            };
            let center = clip.center();
            let projection = (center.x - bounds.x) + (center.y - bounds.y);
            let span = clip.width.max(clip.height);
            let midpoint = tile + HATCH_HEIGHT as f32 + (WEIGHT as f32 - 1.0) / 2.0;
            let seam = 0.5 + (midpoint - projection) / span;
            let half_width = WEIGHT as f32 / (2.0 * span);
            let edge = 0.04 / span;
            let offset_left = seam - half_width;
            let offset_right = seam + half_width;
            if offset_left >= edge && offset_right + edge <= 1.0 {
                let clear = Color { a: 0.0, ..self.0 };
                let ink = gradient::Linear::new(Degrees(135.0))
                    .add_stop(offset_left - edge, clear)
                    .add_stop(offset_left + edge, self.0)
                    .add_stop(offset_right - edge, self.0)
                    .add_stop(offset_right + edge, clear);
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: clip,
                        snap: true,
                        ..renderer::Quad::default()
                    },
                    iced::Gradient::Linear(ink),
                );
            } else {
                // Keep the exact phase at cropped ends, where a gradient's
                // finite projection may not contain both transitions.
                for row in 0..height {
                    let strut = Rectangle {
                        x: bounds.x + tile + (HATCH_HEIGHT - 1 - row) as f32,
                        y: bounds.y + row as f32,
                        width: WEIGHT as f32,
                        height: 1.0,
                    };
                    if let Some(bounds) = strut.intersection(&visible) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds,
                                snap: true,
                                ..renderer::Quad::default()
                            },
                            self.0,
                        );
                    }
                }
            }
        }
    }
}

// Reference pattern for the renderer tests.
#[cfg(test)]
fn hatch_runs(row: u32, first_tile: u32, end: u32) -> impl Iterator<Item = (u32, u32)> {
    let phase = HATCH_HEIGHT - 1 - row;
    (first_tile..end)
        .step_by(PERIOD as usize)
        .map(move |tile| tile + phase)
        .take_while(move |&x| x < end)
        .map(move |x| (x, WEIGHT.min(end - x)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hatched_header_keeps_its_spacing_and_clipping_in_the_software_renderer() {
        use iced::{Font, Pixels, advanced::renderer::Headless, futures::FutureExt};
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("software renderer");
        let mut element = Element::new(Hatch(Color::WHITE));
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let size = Size::new(93, HATCH_HEIGHT);
        let logical = Size::new(size.width as f32, size.height as f32);
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, logical),
        );
        let viewport = Rectangle {
            x: 13.0,
            width: 73.0,
            ..Rectangle::with_size(logical)
        };
        renderer.reset(Rectangle::with_size(logical));
        widget.draw(
            &tree,
            &mut renderer,
            &Theme::Dark,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let rgba = renderer.screenshot(size, 1.0, Color::BLACK);
        for y in 0..HATCH_HEIGHT {
            let runs: Vec<_> = hatch_runs(y, 0, size.width).collect();
            for x in 0..size.width {
                let drawn = (13..86).contains(&x)
                    && runs
                        .iter()
                        .any(|&(left, span)| (left..left + span).contains(&x));
                let index = ((y * size.width + x) * 4) as usize;
                assert_eq!(rgba[index], if drawn { 255 } else { 0 }, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn stripes_repeat_without_stretching_and_clip_at_the_right_edge() {
        assert_eq!(hatch_runs(0, 0, 11).collect::<Vec<_>>(), [(4, 2), (10, 1)]);
        assert_eq!(
            hatch_runs(4, 0, 15).collect::<Vec<_>>(),
            [(0, 2), (6, 2), (12, 2)]
        );
        assert_eq!(hatch_runs(4, 6, 15).collect::<Vec<_>>(), [(6, 2), (12, 2)]);
        assert_eq!(hatch_runs(0, 0, 1).count(), 0);
    }
}
