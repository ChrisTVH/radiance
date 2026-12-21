//! Shared geometry for Radiance-rendered controls and surfaces.

use iced::{
    Border, Color, Element, Length, Theme,
    widget::{container, pick_list},
};

pub(crate) const CONTROL_RADIUS: f32 = 0.0;

pub(crate) fn control_border(color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: CONTROL_RADIUS.into(),
    }
}

pub(crate) fn flat_pick_list(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let mut style = pick_list::default(theme, status);
    style.border.radius = CONTROL_RADIUS.into();
    style
}

/// Two snapped fills keep the corners crisp even on software renderers.
pub(crate) fn control_frame<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    background: Color,
    outline: Color,
) -> container::Container<'a, Message> {
    let surface = |color: Color| {
        move |_: &Theme| container::Style {
            background: Some(color.into()),
            snap: true,
            ..container::Style::default()
        }
    };
    container(
        container(content)
            .width(Length::Fill)
            .style(surface(background)),
    )
    .width(Length::Fill)
    .padding(1)
    .style(surface(outline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_border_preserves_color_and_width_and_has_four_square_corners() {
        let color = Color::from_rgb(0.3, 0.4, 0.5);
        let border = control_border(color, 1.0);
        assert_eq!(border.color, color);
        assert_eq!(border.width, 1.0);
        assert_eq!(border.radius, 0.0.into());
    }
}
