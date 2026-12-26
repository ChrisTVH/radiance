//! Shared controls and styling for desktop dialogs.

use crate::{
    app::Message,
    color,
    ui::{
        style::{CONTROL_RADIUS, control_border},
        views::control_style,
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Button, Space, button, container, row, text, text_input},
};
use radiance_desktop::theme::Colors;

pub(super) const ACTION_WIDTH: f32 = 132.0;
pub(super) const ACTION_HEIGHT: f32 = 38.0;
const CHECKBOX_SIZE: f32 = 12.0;
const CHECKBOX_MARK: f32 = 6.0;

pub(super) fn checkbox(
    label: impl Into<std::borrow::Cow<'static, str>>,
    checked: bool,
    action: Message,
    colors: Colors,
) -> Button<'static, Message> {
    let fill =
        container(Space::new().width(CHECKBOX_MARK).height(CHECKBOX_MARK)).style(move |_| {
            container::Style {
                background: checked.then_some(color(colors.action).into()),
                snap: true,
                ..container::Style::default()
            }
        });
    let mark = container(fill)
        .center(CHECKBOX_SIZE)
        .style(move |_| container::Style {
            border: control_border(color(colors.action), 1.0),
            snap: true,
            ..container::Style::default()
        });
    button(
        row![mark, text(label.into()).size(14).line_height(Pixels(20.0))]
            .spacing(9)
            .align_y(Alignment::Center),
    )
    .padding([5, 2])
    .style(move |_, state| control_style(colors, state, false))
    .on_press(action)
}

pub(super) fn dialog_actions<'a>(
    actions: impl IntoIterator<Item = impl Into<Element<'a, Message>>>,
) -> Element<'a, Message> {
    row(actions.into_iter().map(Into::into))
        .spacing(8)
        .width(Length::Fill)
        .wrap()
        .align_x(Alignment::End)
        .into()
}

pub(super) fn dialog_button(
    label: impl Into<std::borrow::Cow<'static, str>>,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(label.into()).size(15).line_height(Pixels(20.0))).center(Length::Fill))
        .width(ACTION_WIDTH)
        .height(ACTION_HEIGHT)
        .padding(0)
        .style(move |_, state| control_style(colors, state, false))
}

/// A dialog action sized to its translation instead of the standard width.
pub(super) fn fitted_dialog_button(
    label: impl Into<std::borrow::Cow<'static, str>>,
    colors: Colors,
) -> Button<'static, Message> {
    button(
        container(
            text(label.into())
                .size(15)
                .line_height(Pixels(20.0))
                .wrapping(text::Wrapping::None),
        )
        .center_y(ACTION_HEIGHT),
    )
    .padding([0, 15])
    .height(ACTION_HEIGHT)
    .style(move |_, state| control_style(colors, state, false))
}

pub(crate) fn flat_input<'a>(
    placeholder: &str,
    value: &str,
    colors: Colors,
) -> text_input::TextInput<'a, Message> {
    text_input(placeholder, value)
        .line_height(Pixels(20.0))
        .padding([9, 11])
        .style(move |theme, state| {
            let mut style = text_input::default(theme, state);
            style.background = color(colors.background).into();
            style.border.radius = CONTROL_RADIUS.into();
            style.border.color = color(match state {
                text_input::Status::Focused { .. } => colors.bar,
                text_input::Status::Hovered => colors.muted,
                _ => colors.rule,
            });
            style.placeholder = color(colors.muted);
            style.icon = color(colors.muted);
            style.value = color(colors.text);
            style
        })
}
