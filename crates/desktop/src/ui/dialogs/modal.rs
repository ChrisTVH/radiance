//! Modal frames and scrollable body or footer layout.

use crate::{app::Message, color, ui::views::flat_scrollbar};
use iced::{
    Border, Color, Element, Length,
    widget::{column, container, scrollable},
};
use radiance_desktop::theme::Colors;

pub(super) fn modal<'a>(form: Element<'a, Message>, colors: Colors) -> Element<'a, Message> {
    modal_with_width(form, colors, 570)
}

pub(super) fn modal_with_width<'a>(
    form: Element<'a, Message>,
    colors: Colors,
    width: u16,
) -> Element<'a, Message> {
    modal_panel(
        scrollable(form)
            .spacing(4)
            .style(flat_scrollbar(colors))
            .into(),
        colors,
        width,
    )
}

/// Reserve room for the modal actions before laying out the scrollable body.
pub(super) fn modal_with_footer<'a>(
    body: Element<'a, Message>,
    footer: Element<'a, Message>,
    colors: Colors,
    width: u16,
) -> Element<'a, Message> {
    modal_panel(
        container(
            column![
                scrollable(body)
                    .height(Length::Fill)
                    .spacing(4)
                    .style(flat_scrollbar(colors)),
                footer
            ]
            .spacing(8),
        )
        .max_height(560)
        .into(),
        colors,
        width,
    )
}

pub(super) fn modal_panel<'a>(
    content: Element<'a, Message>,
    colors: Colors,
    width: u16,
) -> Element<'a, Message> {
    modal_panel_with_insets(content, colors, width, 22, 16)
}

pub(super) fn modal_panel_with_insets<'a>(
    content: Element<'a, Message>,
    colors: Colors,
    width: u16,
    panel_padding: u16,
    window_padding: u16,
) -> Element<'a, Message> {
    let panel = container(content)
        .padding(panel_padding)
        .width(Length::Fill)
        .max_width(f32::from(width))
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            border: Border {
                color: color(colors.rule),
                width: 1.0,
                radius: 0.0.into(),
            },
            snap: true,
            ..container::Style::default()
        });

    container(panel)
        .center(Length::Fill)
        .padding(window_padding)
        .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
        .into()
}

pub(super) fn picker_modal<'a>(form: Element<'a, Message>, colors: Colors) -> Element<'a, Message> {
    let panel = container(form)
        .padding(18)
        .width(Length::Fill)
        .height(Length::Fill)
        .max_width(960)
        .max_height(640)
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            border: Border {
                color: color(colors.rule),
                width: 1.0,
                radius: 0.0.into(),
            },
            snap: true,
            ..container::Style::default()
        });
    container(panel)
        .center(Length::Fill)
        .padding(16)
        .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
        .into()
}
