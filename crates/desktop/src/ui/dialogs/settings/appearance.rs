use super::{
    Editor,
    controls::{choice, focusable_button, heading, step_button},
};
use crate::{
    app::Message,
    color,
    graphics::{Backend, TextSize},
    ui::{components::hatched_rule, dialogs::checkbox, views::control_style},
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{button, column, container, row, text},
};
use radiance_desktop::{
    i18n::Catalog,
    theme::{Appearance, Colors},
};

pub(super) fn theme<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let theme = editor.values.theme;
    column![
        heading(catalog.theme),
        checkbox(
            catalog.use_light,
            theme == Appearance::Light,
            Message::SettingsAppearance(Appearance::Light),
            colors,
        ),
        checkbox(
            catalog.use_dark,
            theme == Appearance::Dark,
            Message::SettingsAppearance(Appearance::Dark),
            colors,
        ),
    ]
    .spacing(5)
    .into()
}

pub(super) fn graphics<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let mut options = column![].spacing(3);
    for backend in Backend::ALL {
        options = options.push(choice(
            backend.label(catalog),
            editor.values.graphics == backend,
            Message::SettingsGraphics(backend),
            colors,
        ));
    }
    let mut form = column![].spacing(9);
    if !compact {
        form = form
            .push(text_size_controls(editor, catalog, colors, false))
            .push(hatched_rule(colors));
    }
    form = form
        .push(heading(catalog.settings_graphics))
        .push(container(options).max_width(295))
        .push(
            text(format!(
                "{}: {}",
                catalog.graphics_in_use,
                editor.graphics.label(catalog)
            ))
            .size(14)
            .wrapping(text::Wrapping::WordOrGlyph),
        )
        .push(
            text(catalog.graphics_fallback_hint)
                .size(14)
                .wrapping(text::Wrapping::WordOrGlyph)
                .color(color(colors.muted)),
        );
    if editor.graphics_notice.is_some() {
        form = form.push(
            text(catalog.graphics_restart_hint)
                .size(14)
                .color(color(colors.warning)),
        );
    }
    form.into()
}

pub(super) fn text_size_controls(
    editor: &Editor,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    let selected = editor.values.text_size;
    let choices: Element<'static, Message> = if compact {
        let index = TextSize::ALL
            .iter()
            .position(|&size| size == selected)
            .unwrap_or_default();
        let previous = index
            .checked_sub(1)
            .map(|index| Message::SettingsTextSize(TextSize::ALL[index]));
        let next = TextSize::ALL
            .get(index + 1)
            .copied()
            .map(Message::SettingsTextSize);
        row![
            step_button("−", previous, colors),
            text(selected.label(catalog))
                .size(15)
                .line_height(Pixels(18.0))
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .align_x(Alignment::Center),
            step_button("+", next, colors),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        let mut choices = row![].spacing(3);
        for size in TextSize::ALL {
            let action = Message::SettingsTextSize(size);
            choices = choices.push(focusable_button(
                button(
                    text(size.label(catalog))
                        .size(15)
                        .line_height(Pixels(20.0))
                        .wrapping(text::Wrapping::WordOrGlyph),
                )
                .padding([4, 8])
                .style(move |_, state| control_style(colors, state, size == selected))
                .on_press(action.clone()),
                Some(action),
                colors,
            ));
        }
        choices.wrap().into()
    };
    column![
        heading(catalog.text_size)
            .size(if compact { 19 } else { 24 })
            .line_height(Pixels(if compact { 23.0 } else { 31.0 })),
        text(catalog.text_size_hint)
            .size(13)
            .line_height(Pixels(16.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color(colors.muted)),
        choices,
    ]
    .spacing(4)
    .into()
}
