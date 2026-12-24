//! A native placeholder is revealed into the first allocated browser frame.
use iced::{
    Font, Pixels, Point, Rectangle, Renderer,
    advanced::{
        Renderer as _, renderer,
        text::{self, Renderer as _},
    },
    alignment,
};
use radiance_desktop::theme::Colors;
use std::time::{Duration, Instant};

const REVEAL: Duration = Duration::from_millis(180);

pub(super) fn opacity(start: Instant, now: Instant) -> f32 {
    let t =
        (now.saturating_duration_since(start).as_secs_f32() / REVEAL.as_secs_f32()).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) fn draw(
    r: &mut Renderer,
    bounds: Rectangle,
    clip: Rectangle,
    colors: Colors,
    label: &str,
) {
    let margin = (bounds.width * 0.04).clamp(8., 28.);
    let card = Rectangle {
        x: bounds.x + margin,
        y: bounds.y + margin,
        width: (bounds.width - 2. * margin).max(0.),
        height: (bounds.height - 2. * margin).max(0.),
    };
    let Some(visible) = card.intersection(&clip) else {
        return;
    };
    let quad = |bounds| renderer::Quad {
        bounds,
        snap: true,
        ..Default::default()
    };
    r.fill_quad(quad(visible), crate::color(colors.panel));
    if let Some(accent) = (Rectangle { width: 4., ..card }).intersection(&clip) {
        r.fill_quad(quad(accent), crate::color(colors.bar));
    }
    r.fill_text(
        text::Text {
            content: label.to_owned(),
            bounds: card.size(),
            size: Pixels(15.),
            line_height: text::LineHeight::default(),
            font: Font::DEFAULT,
            align_x: alignment::Horizontal::Center.into(),
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::Word,
        },
        Point::new(card.center_x(), card.center_y()),
        crate::color(colors.muted),
        visible,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_begins_transparent_and_settles_without_overshoot() {
        let start = Instant::now();
        assert_eq!(opacity(start, start), 0.);
        assert_eq!(opacity(start, start + REVEAL / 2), 0.5);
        assert_eq!(opacity(start, start + REVEAL), 1.);
        assert_eq!(opacity(start, start + 2 * REVEAL), 1.);
    }
}
