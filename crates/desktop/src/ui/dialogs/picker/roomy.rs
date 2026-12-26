use super::super::{dialog_button, flat_input, picker_icons::Glyph, picker_modal};
use super::{
    NAME_FIELD, NEW_FOLDER_FIELD, confirm_label, file_type, msg, picker_title, problem_text,
    recent_path, viewport::entries_panel,
};
use crate::{
    app::Message,
    color,
    ui::components::hatched_rule,
    ui::interaction::{Role, Semantic, control},
    ui::picker::{Action, Hint, Layout, Picker, display},
    ui::views::{HEADING, control_style},
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Row, Space, button, column, container, mouse_area, responsive, row, text},
};
use radiance_desktop::{i18n::Language, theme::Colors};

pub(super) fn view<'a>(
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
) -> Element<'a, Message> {
    let saving = picker.purpose.shows_types();
    let title = picker_title(picker.purpose, language);
    let toolbar = row![
        tool(
            "picker.back",
            Glyph::Back,
            language.catalog().dialog_picker_back.as_ref(),
            picker.can_back().then_some(Action::Back),
            false,
            colors
        ),
        tool(
            "picker.forward",
            Glyph::Forward,
            language.catalog().dialog_picker_forward.as_ref(),
            picker.can_forward().then_some(Action::Forward),
            false,
            colors
        ),
        tool(
            "picker.up",
            Glyph::Up,
            language.catalog().dialog_picker_parent_folder.as_ref(),
            (!picker.busy() && picker.current.parent().is_some()).then_some(Action::Up),
            false,
            colors
        ),
        tool(
            "picker.new-folder",
            Glyph::NewFolder,
            language.catalog().dialog_picker_new_folder.as_ref(),
            picker.can_create_folder().then_some(Action::NewFolder),
            false,
            colors
        ),
        Space::new().width(4),
        tool(
            "picker.layout.list",
            Glyph::List,
            language.catalog().dialog_picker_list.as_ref(),
            Some(Action::View(Layout::List)),
            picker.layout == Layout::List,
            colors
        ),
        tool(
            "picker.layout.small",
            Glyph::Small,
            language.catalog().dialog_picker_small_icons.as_ref(),
            Some(Action::View(Layout::Small)),
            picker.layout == Layout::Small,
            colors
        ),
        tool(
            "picker.layout.large",
            Glyph::Large,
            language.catalog().dialog_picker_large_icons.as_ref(),
            Some(Action::View(Layout::Large)),
            picker.layout == Layout::Large,
            colors
        ),
    ]
    .spacing(3)
    .align_y(Alignment::Center);

    let path = crate::ui::interaction::describe(
        recent_path(picker, colors),
        super::recent_metadata(language),
    );

    let bar = row![
        toolbar,
        container(path).width(435),
        tool(
            "picker.refresh",
            Glyph::Refresh,
            language.catalog().dialog_picker_refresh.as_ref(),
            (!picker.busy()).then_some(Action::Refresh),
            false,
            colors
        ),
        hidden_toggle(
            language.catalog().dialog_picker_show_hidden.as_ref(),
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
                crate::ui::interaction::describe(
                    super::super::text_context::text_context(
                        flat_input(
                            language.catalog().dialog_picker_folder_name_roomy.as_ref(),
                            value,
                            colors
                        )
                        .id(NEW_FOLDER_FIELD)
                        .width(290)
                        .on_input_maybe(
                            (!picker.busy()).then_some(|value| msg(Action::FolderName(value)))
                        )
                        .on_submit_maybe((!picker.busy()).then_some(msg(Action::Create))),
                        value,
                        language.catalog(),
                        colors,
                        if picker.busy() {
                            super::super::text_context::Access::ReadOnly
                        } else {
                            super::super::text_context::Access::Editable
                        },
                    ),
                    crate::ui::interaction::Semantic::new(
                        NEW_FOLDER_FIELD,
                        crate::ui::interaction::Role::TextInput,
                        language.catalog().dialog_picker_folder_name.as_ref()
                    ),
                ),
                control(
                    dialog_button(language.catalog().dialog_picker_create.clone(), colors),
                    (!picker.busy()).then_some(msg(Action::Create)),
                    Semantic::new(
                        "picker.folder.create",
                        Role::Button,
                        language.catalog().dialog_picker_create.as_ref()
                    ),
                    colors
                ),
                control(
                    dialog_button(language.catalog().close.clone(), colors),
                    (!picker.busy()).then_some(msg(Action::CancelFolder)),
                    Semantic::new(
                        "picker.folder.cancel",
                        Role::Button,
                        language.catalog().close.as_ref()
                    ),
                    colors
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }

    contents = contents.push(entries_panel(picker, language, colors));
    // Keep hover descriptions in the panel, outside the clipped and scrolling entries.
    let hint = match &picker.hint {
        Some(Hint::Tool(label)) => label.clone(),
        Some(Hint::Entry(path)) => display(path.file_name().unwrap_or_default()),
        None if picker.purpose.uploads() => format!(
            "{} · {}",
            super::upload_count(picker, language),
            if matches!(
                picker.purpose,
                crate::ui::picker::Purpose::Upload { multiple: true, .. }
            ) {
                language
                    .catalog()
                    .dialog_picker_click_a_file_to_select_or_deselect_it
                    .as_ref()
            } else {
                language.catalog().dialog_picker_select_a_file.as_ref()
            }
        ),
        None if picker.purpose.chooses_sound() => language
            .catalog()
            .dialog_picker_select_a_wav_file_to_use_for_this_event
            .as_ref()
            .to_owned(),
        None => language
            .catalog()
            .dialog_picker_double_click_a_folder_to_open_it
            .as_ref()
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
                    "picker.page.previous",
                    Glyph::Back,
                    language.catalog().dialog_picker_previous_page.as_ref(),
                    (picker.page > 0).then_some(Action::Page(false)),
                    false,
                    colors
                ),
                text(format!("{} / {pages}", picker.page + 1))
                    .size(13)
                    .color(color(colors.muted)),
                tool(
                    "picker.page.next",
                    Glyph::Forward,
                    language.catalog().dialog_picker_next_page.as_ref(),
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
                text(language.catalog().dialog_picker_file_name.as_ref())
                    .size(14)
                    .wrapping(text::Wrapping::None)
                    .width(142),
                super::super::described_input(
                    flat_input(
                        language.catalog().dialog_picker_automatic_name.as_ref(),
                        &picker.filename,
                        colors
                    )
                    .on_input(|value| msg(Action::Name(value)))
                    .on_submit_maybe(picker.ready().then_some(msg(Action::Confirm))),
                    NAME_FIELD,
                    language.catalog().dialog_picker_file_name.as_ref(),
                    &picker.filename,
                    language.catalog(),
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
    picker_modal(contents.into(), colors, ("dialog.picker", title))
}

fn footer<'a>(
    picker: &Picker,
    language: &'a Language,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let saving = picker.purpose.shows_types();
    let mut footer: Row<'_, Message> = row![].spacing(7).align_y(Alignment::Center);
    if saving {
        footer = footer.push(
            row![
                text(language.catalog().dialog_picker_file_type.as_ref()).size(14),
                crate::ui::interaction::describe(
                    file_type(picker, language, colors),
                    super::file_type_metadata(picker, language)
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let selection = picker.selection().filter(|entry| entry.directory);
    let controls = row![]
        .spacing(7)
        .push(control(
            dialog_button(language.catalog().dialog_picker_open_folder.clone(), colors),
            selection
                .filter(|_| picker.ready())
                .map(|entry| msg(Action::Enter(entry.path.clone()))),
            Semantic::new(
                "picker.open",
                Role::Button,
                language.catalog().dialog_picker_open_folder.as_ref(),
            ),
            colors,
        ))
        .push(control(
            dialog_button(language.catalog().close.clone(), colors),
            Some(Message::CloseAdd),
            Semantic::new(
                "picker.close",
                Role::Button,
                language.catalog().close.as_ref(),
            ),
            colors,
        ))
        .push(control(
            dialog_button(confirm_label(picker.purpose, language).to_owned(), colors),
            picker.can_confirm().then_some(msg(Action::Confirm)),
            Semantic::new(
                "picker.confirm",
                Role::Button,
                confirm_label(picker.purpose, language),
            ),
            colors,
        ));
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
    id: &'static str,
    glyph: Glyph,
    label: &str,
    action: Option<Action>,
    active: bool,
    colors: Colors,
) -> Element<'static, Message> {
    let semantic = if id.starts_with("picker.layout.") {
        Semantic::new(id, Role::RadioButton, label).checked(active)
    } else {
        Semantic::new(id, Role::Button, label)
    };
    mouse_area(control(
        button(container(glyph.text(19.0)).center(Length::Fill))
            .width(33)
            .height(32)
            .padding(0)
            .style(move |_, status| control_style(colors, status, active)),
        action.map(msg),
        semantic,
        colors,
    ))
    .on_enter(msg(Action::Hover(Hint::Tool(label.to_owned()), true)))
    .on_exit(msg(Action::Hover(Hint::Tool(label.to_owned()), false)))
    .into()
}

fn hidden_toggle<'a>(label: &'a str, checked: bool, colors: Colors) -> Element<'a, Message> {
    let glyph = if checked {
        Glyph::Checked
    } else {
        Glyph::Unchecked
    };
    control(
        button(
            row![
                glyph.text(16.0),
                text(label).size(14).line_height(Pixels(20.0))
            ]
            .spacing(7)
            .align_y(Alignment::Center),
        )
        .padding([5, 2])
        .style(move |_, status| control_style(colors, status, false)),
        Some(msg(Action::Hidden)),
        Semantic::new("picker.hidden", Role::CheckBox, label).checked(checked),
        colors,
    )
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
        let language = Language::Spanish;
        let mut footer = footer(&picker, &language, colors, true);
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
