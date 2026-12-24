use super::{
    Editor,
    controls::{
        ResourceGroups, choice, focusable_button, heading, item, resource_order, step_button,
    },
};
use crate::{
    app::Message,
    color,
    graphics::{Backend, TextSize},
    ui::{components::hatched_rule, views::control_style},
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{button, column, container, row, text},
};
use radiance_desktop::{
    i18n::Catalog,
    theme::{Colors, ThemeId},
};

pub(super) fn theme_options(editor: &Editor, catalog: &Catalog) -> ResourceGroups {
    let mut themes = editor
        .available_themes
        .iter()
        .map(|theme| {
            let name = if theme.id == ThemeId::dark() {
                catalog.use_dark.clone()
            } else if theme.id == ThemeId::light() {
                catalog.use_light.clone()
            } else {
                theme.name.clone().into()
            };
            (theme, name)
        })
        .collect::<Vec<_>>();
    themes.sort_by_cached_key(|(theme, name)| {
        resource_order(theme.id.clone(), theme.id.is_builtin(), name.as_ref())
    });
    let mut options = ResourceGroups::new((
        catalog.ui_settings_system_theme.clone(),
        editor.values.theme.is_none(),
        Message::SettingsTheme(None),
    ));
    for (theme, name) in themes {
        options.push(
            (
                name,
                editor.values.theme.as_ref() == Some(&theme.id),
                Message::SettingsTheme(Some(theme.id.clone())),
            ),
            theme.id.is_builtin(),
        );
    }
    options
}

pub(super) fn theme<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
    width: f32,
) -> Element<'a, Message> {
    column![
        heading(catalog.theme.clone()),
        theme_options(editor, catalog).view(width, colors),
        item(
            catalog.ui_settings_refresh_presentation.clone(),
            false,
            Message::RefreshPresentation,
            colors
        ),
    ]
    .spacing(5)
    .into()
}

pub(super) fn graphics<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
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
        .push(heading(catalog.settings_graphics.clone()))
        .push(container(options).max_width(295))
        .push(
            text(radiance_desktop::i18n::render(
                catalog.ui_settings_graphics_in_use.as_ref(),
                &[
                    ("label", catalog.graphics_in_use.as_ref()),
                    ("backend", editor.graphics.label(catalog).as_ref()),
                ],
            ))
            .size(14)
            .wrapping(text::Wrapping::WordOrGlyph),
        )
        .push(
            text(catalog.graphics_fallback_hint.clone())
                .size(14)
                .wrapping(text::Wrapping::WordOrGlyph)
                .color(color(colors.muted)),
        );
    if editor.graphics_notice.is_some() {
        form = form.push(
            text(catalog.graphics_restart_hint.clone())
                .size(14)
                .color(color(colors.warning)),
        );
    }
    form.into()
}

pub(super) fn text_size_controls(
    editor: &Editor,
    catalog: &Catalog,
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
        heading(catalog.text_size.clone())
            .size(if compact { 19 } else { 24 })
            .line_height(Pixels(if compact { 23.0 } else { 31.0 })),
        text(catalog.text_size_hint.clone())
            .size(13)
            .line_height(Pixels(16.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color(colors.muted)),
        choices,
    ]
    .spacing(4)
    .into()
}
