//! Shared geometry for Radiance-rendered controls and surfaces.

use crate::color;
use iced::{
    Border, Color, Element, Length, Theme,
    widget::{container, pick_list},
};

use radiance_desktop::theme::Colors;

pub(crate) const CONTROL_RADIUS: f32 = 0.0;

pub(crate) fn control_border(color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: CONTROL_RADIUS.into(),
    }
}

/// Selection controls that sit directly on a Radiance panel.
pub(crate) fn panel_pick_list(colors: Colors, status: pick_list::Status) -> pick_list::Style {
    let (ink, outline) = match status {
        pick_list::Status::Active => (colors.action, colors.rule),
        pick_list::Status::Hovered => (colors.action_hover, colors.rule),
        pick_list::Status::Opened { is_hovered } => (
            if is_hovered {
                colors.action_hover
            } else {
                colors.action
            },
            colors.bar,
        ),
    };
    pick_list::Style {
        text_color: color(ink),
        placeholder_color: color(colors.muted),
        handle_color: color(ink),
        background: color(colors.panel).into(),
        border: control_border(color(outline), 1.0),
    }
}

pub(crate) fn panel_pick_menu(colors: Colors) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: color(colors.background).into(),
        border: control_border(color(colors.rule), 1.0),
        text_color: color(colors.action),
        selected_text_color: color(colors.on_selected),
        selected_background: color(colors.selected).into(),
        shadow: iced::Shadow::default(),
    }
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
