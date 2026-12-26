use super::*;
use crate::ui::interaction::{Role, Semantic};
pub(in crate::ui) fn short_label(value: &str) -> Element<'static, Message> {
    dialogs::marquee::history_cell(dialogs::marquee::history_cell_text(value))
}

pub fn action(
    label: impl Into<radiance_desktop::i18n::LocalizedText>,
    colors: Colors,
    primary: bool,
) -> Button<'static, Message> {
    button(
        text(label.into())
            .size(if primary { 21 } else { 15 })
            .line_height(Pixels(if primary { 26.0 } else { 20.0 })),
    )
    .padding([6, 10])
    .style(move |_, state| control_style(colors, state, false))
}

pub(crate) fn control_style(
    colors: Colors,
    state: button::Status,
    selected: bool,
) -> button::Style {
    let (text_color, background) = match (selected, state) {
        // Selection is persistent state, not an interaction state. A disabled
        // control must still identify the current choice (e.g. beneath a modal).
        (false, button::Status::Disabled) => (colors.muted, None),
        (true, button::Status::Hovered | button::Status::Pressed) => {
            (colors.on_selected, Some(colors.selected_hover))
        }
        (true, button::Status::Active | button::Status::Disabled) => {
            (colors.on_selected, Some(colors.selected))
        }
        (false, button::Status::Hovered | button::Status::Pressed) => (colors.action_hover, None),
        (false, button::Status::Active) => (colors.action, None),
    };
    button::Style {
        text_color: color(text_color),
        background: background.map(|rgb| color(rgb).into()),
        border: control_border(iced::Color::TRANSPARENT, 0.0),
        snap: true,
        ..button::Style::default()
    }
}

pub fn flat_panel(colors: Colors) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color(colors.panel).into()),
        snap: true,
        ..container::Style::default()
    }
}

pub fn flat_scrollbar(colors: Colors) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |theme, status| {
        let mut style = scrollable::default(theme, status);
        for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
            rail.border.radius = CONTROL_RADIUS.into();
            rail.scroller.border.radius = CONTROL_RADIUS.into();
            rail.background = Some(color(colors.background).into());
            let highlighted = matches!(
                status,
                scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
            );
            rail.scroller.background =
                color(if highlighted { colors.bar } else { colors.rule }).into();
        }
        style.auto_scroll.border.radius = CONTROL_RADIUS.into();
        style.auto_scroll.shadow = iced::Shadow::default();
        style
    }
}

pub fn line(colors: Colors) -> rule::Rule<'static> {
    rule::horizontal(1).style(move |theme| rule::Style {
        color: color(colors.rule),
        snap: true,
        ..rule::default(theme)
    })
}

#[derive(Clone, Copy)]
pub(super) enum IconPlacement {
    Toolbar { narrow: bool },
    Rail,
}

pub(super) fn icon_control(
    glyph: Glyph,
    label: String,
    message: Option<Message>,
    selected: bool,
    colors: Colors,
    placement: IconPlacement,
) -> Element<'static, Message> {
    let (width, height, size, position) = match placement {
        IconPlacement::Toolbar { narrow: false } => (48, 40, 24.0, tooltip::Position::Bottom),
        IconPlacement::Toolbar { narrow: true } => (48, 28, 20.0, tooltip::Position::Bottom),
        IconPlacement::Rail => (38, 34, 22.0, tooltip::Position::Right),
    };
    let control = button(container(glyph.text(size)).center(Length::Fill))
        .width(width)
        .height(height)
        .padding(0)
        .style(move |_, state| control_style(colors, state, selected));
    let mut semantic = Semantic::new(
        format!("history.icon.{}", glyph as u8),
        Role::Button,
        label.as_str(),
    );
    if matches!(placement, IconPlacement::Rail) {
        semantic.selected = Some(selected);
    }
    labeled_control(
        crate::ui::interaction::control(control, message, semantic, colors),
        label,
        position,
        colors,
    )
}

pub(super) fn labeled_control(
    control: impl Into<Element<'static, Message>>,
    label: String,
    position: tooltip::Position,
    colors: Colors,
) -> Element<'static, Message> {
    tooltip(
        control,
        text(label).size(13).color(color(colors.text)),
        position,
    )
    .gap(5)
    .padding(6)
    .style(move |_| container::Style {
        background: Some(color(colors.background).into()),
        border: control_border(color(colors.rule), 1.0),
        snap: true,
        ..container::Style::default()
    })
    .into()
}
