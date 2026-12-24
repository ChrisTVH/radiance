use super::super::{dialog_button, flat_input, picker_icons::Glyph, picker_modal};
use super::{
    NAME_FIELD, NEW_FOLDER_FIELD, confirm_label, file_type, localized, msg, picker_title,
    problem_text, recent_path, viewport::entries_panel,
};
use crate::{
    app::Message,
    color,
    ui::components::hatched_rule,
    ui::picker::{Action, Hint, Layout, Picker, display},
    ui::views::{HEADING, control_style},
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Row, Space, button, column, container, mouse_area, responsive, row, text},
};
use radiance_desktop::{i18n::Language, theme::Colors};

pub(super) fn view(picker: &Picker, language: Language, colors: Colors) -> Element<'_, Message> {
    let label = |en, es| localized(language, en, es);
    let saving = picker.purpose.shows_types();
    let title = picker_title(picker.purpose, language);
    let toolbar = row![
        tool(
            Glyph::Back,
            label("Back", "Retroceder"),
            picker.can_back().then_some(Action::Back),
            false,
            colors
        ),
        tool(
            Glyph::Forward,
            label("Forward", "Avanzar"),
            picker.can_forward().then_some(Action::Forward),
            false,
            colors
        ),
        tool(
            Glyph::Up,
            label("Parent folder", "Carpeta superior"),
            (!picker.busy() && picker.current.parent().is_some()).then_some(Action::Up),
            false,
            colors
        ),
        tool(
            Glyph::NewFolder,
            label("New folder", "Nueva carpeta"),
            picker.can_create_folder().then_some(Action::NewFolder),
            false,
            colors
        ),
        Space::new().width(4),
        tool(
            Glyph::List,
            label("List", "Vista de lista"),
            Some(Action::View(Layout::List)),
            picker.layout == Layout::List,
            colors
        ),
        tool(
            Glyph::Small,
            label("Small icons", "Iconos pequeños"),
            Some(Action::View(Layout::Small)),
            picker.layout == Layout::Small,
            colors
        ),
        tool(
            Glyph::Large,
            label("Large icons", "Iconos grandes"),
            Some(Action::View(Layout::Large)),
            picker.layout == Layout::Large,
            colors
        ),
    ]
    .spacing(3)
    .align_y(Alignment::Center);

    let path = recent_path(picker, colors);

    let bar = row![
        toolbar,
        container(path).width(435),
        tool(
            Glyph::Refresh,
            label("Refresh", "Actualizar"),
            (!picker.busy()).then_some(Action::Refresh),
            false,
            colors
        ),
        hidden_toggle(
            label("Show hidden", "Mostrar ocultos"),
            picker.hidden,
            colors
        ),
    ]
    .spacing(9)
    .align_y(Alignment::Center)
    .wrap();

    let pages = picker.pages();
    let mut contents = column![
        text(title).font(HEADING).size(28).line_height(Pixels(34.0)),
        hatched_rule(colors),
        bar,
    ]
    .spacing(10);

    if let Some(value) = &picker.new_folder {
        contents = contents.push(
            row![
                super::super::text_context::text_context(
                    flat_input(label("Folder name", "Nombre de la carpeta"), value, colors)
                        .id(NEW_FOLDER_FIELD)
                        .width(290)
                        .on_input_maybe(
                            (!picker.busy()).then_some(|value| msg(Action::FolderName(value)))
                        )
                        .on_submit_maybe((!picker.busy()).then_some(msg(Action::Create))),
                    value,
                    language,
                    colors,
                    if picker.busy() {
                        super::super::text_context::Access::ReadOnly
                    } else {
                        super::super::text_context::Access::Editable
                    },
                ),
                dialog_button(label("Create", "Crear"), colors)
                    .on_press_maybe((!picker.busy()).then_some(msg(Action::Create))),
                dialog_button(label("Cancel", "Cancelar"), colors)
                    .on_press_maybe((!picker.busy()).then_some(msg(Action::CancelFolder))),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }

    contents = contents.push(entries_panel(picker, language, colors));
    // Keep hover descriptions in the panel, outside the clipped and scrolling entries.
    let hint = match &picker.hint {
        Some(Hint::Tool(label)) => (*label).to_owned(),
        Some(Hint::Entry(path)) => display(path.file_name().unwrap_or_default()),
        None if picker.purpose.uploads() => format!(
            "{} · {}",
            super::upload_count(picker, language),
            if matches!(
                picker.purpose,
                crate::ui::picker::Purpose::Upload { multiple: true, .. }
            ) {
                label(
                    "Click a file to select or deselect it.",
                    "Haz clic en un archivo para seleccionarlo o desmarcarlo.",
                )
            } else {
                label("Select a file.", "Selecciona un archivo.")
            }
        ),
        None if picker.purpose.chooses_sound() => label(
            "Select a WAV file to use for this event.",
            "Selecciona un archivo WAV para este evento.",
        )
        .to_owned(),
        None => label(
            "Double-click a folder to open it.",
            "Haz doble clic para abrir una carpeta.",
        )
        .to_owned(),
    };
    contents = contents.push(
        container(
            text(hint)
                .size(13)
                .line_height(Pixels(18.0))
                .wrapping(text::Wrapping::None)
                .width(Length::Fill)
                .color(color(colors.muted)),
        )
        .width(Length::Fill)
        .height(18)
        .clip(true),
    );
    if pages > 1 {
        contents = contents.push(
            row![
                tool(
                    Glyph::Back,
                    label("Previous page", "Página anterior"),
                    (picker.page > 0).then_some(Action::Page(false)),
                    false,
                    colors
                ),
                text(format!("{} / {pages}", picker.page + 1))
                    .size(13)
                    .color(color(colors.muted)),
                tool(
                    Glyph::Forward,
                    label("Next page", "Página siguiente"),
                    (picker.page + 1 < pages).then_some(Action::Page(true)),
                    false,
                    colors
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    if saving {
        contents = contents.push(
            row![
                text(label("File name", "Nombre de archivo"))
                    .size(14)
                    .wrapping(text::Wrapping::None)
                    .width(142),
                super::super::editable_text(
                    flat_input(
                        label("Automatic name", "Nombre automático"),
                        &picker.filename,
                        colors
                    )
                    .id(NAME_FIELD)
                    .on_input(|value| msg(Action::Name(value)))
                    .on_submit_maybe(picker.ready().then_some(msg(Action::Confirm))),
                    &picker.filename,
                    language,
                    colors,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    if let Some(problem) = picker.problem {
        let explanation = problem_text(problem, language);
        contents = contents.push(text(explanation).size(14).color(color(colors.error)));
    }

    contents = contents.push(
        responsive(move |size| footer(picker, language, colors, size.width < 720.0))
            .height(Length::Shrink),
    );
    picker_modal(contents.into(), colors)
}

fn footer(
    picker: &Picker,
    language: Language,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    let label = |en, es| localized(language, en, es);
    let saving = picker.purpose.shows_types();
    let mut footer: Row<'_, Message> = row![].spacing(7).align_y(Alignment::Center);
    if saving {
        footer = footer.push(
            row![
                text(label("File type", "Tipo de archivo")).size(14),
                file_type(picker, language, colors),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let selection = picker.selection().filter(|entry| entry.directory);
    let controls = row![]
        .spacing(7)
        .push(
            dialog_button(label("Open folder", "Abrir carpeta"), colors).on_press_maybe(
                selection
                    .filter(|_| picker.ready())
                    .map(|entry| msg(Action::Enter(entry.path.clone()))),
            ),
        )
        .push(dialog_button(label("Cancel", "Cancelar"), colors).on_press(Message::CloseAdd))
        .push(
            dialog_button(confirm_label(picker.purpose, language), colors)
                .on_press_maybe(picker.can_confirm().then_some(msg(Action::Confirm))),
        );
    if compact && saving {
        // The controls need the full line width, not the small remainder
        // left by the filename type picker.
        column![footer, controls.wrap().vertical_spacing(2)]
            .spacing(4)
            .into()
    } else {
        footer
            .push(Space::new().width(Length::Fill))
            .push(controls.wrap())
            .into()
    }
}

fn tool(
    glyph: Glyph,
    label: &'static str,
    action: Option<Action>,
    active: bool,
    colors: Colors,
) -> Element<'static, Message> {
    mouse_area(
        button(container(glyph.text(19.0)).center(Length::Fill))
            .width(33)
            .height(32)
            .padding(0)
            .on_press_maybe(action.map(msg))
            .style(move |_, status| control_style(colors, status, active)),
    )
    .on_enter(msg(Action::Hover(Hint::Tool(label), true)))
    .on_exit(msg(Action::Hover(Hint::Tool(label), false)))
    .into()
}

fn hidden_toggle(label: &'static str, checked: bool, colors: Colors) -> Element<'static, Message> {
    let glyph = if checked {
        Glyph::Checked
    } else {
        Glyph::Unchecked
    };
    button(
        row![
            glyph.text(16.0),
            text(label).size(14).line_height(Pixels(20.0))
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([5, 2])
    .on_press(msg(Action::Hidden))
    .style(move |_, status| control_style(colors, status, false))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::picker::Purpose;
    use iced::{
        Renderer, Size,
        advanced::{layout, widget::Tree},
    };

    #[test]
    fn save_picker_footer_buttons_share_one_line_when_that_line_fits() {
        use iced::{Font, advanced::renderer::Headless, futures::FutureExt};
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let colors = *radiance_desktop::theme::Appearance::Dark.colors();
        let mut picker = Picker::with_test_entries(10);
        picker.purpose = Purpose::Save { start_after: false };
        let mut footer = footer(&picker, Language::Spanish, colors, true);
        let mut tree = Tree::new(footer.as_widget());
        let geometry = footer.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(472.0, 220.0)),
        );
        let buttons = geometry.children()[1].children();
        assert_eq!(buttons.len(), 3);
        assert!(
            buttons
                .iter()
                .all(|button| button.bounds().y == 0.0 && button.size().width == 132.0)
        );
    }
}
