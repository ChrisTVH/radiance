use super::super::picker_icons::Glyph;
use super::{
    NAME_FIELD, NEW_FOLDER_FIELD, confirm_label, file_type, msg, picker_title, problem_text,
    recent_path, surface, viewport::entries_panel,
};
use crate::{
    app::Message,
    color,
    ui::interaction::{Role, Semantic, control},
    ui::picker::{Action, Layout, Picker},
    ui::views::{HEADING, control_style},
};
use iced::{
    Alignment, Color, Element, Length, Pixels, Size,
    widget::{Button, button, container, row, text, tooltip},
};
use radiance_desktop::{i18n::Language, theme::Colors};

pub(super) fn view<'a>(
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
    size: Size,
) -> Element<'a, Message> {
    let mut contents = iced::widget::column![
        toolbar(picker, language, colors),
        location(picker, language, colors)
    ]
    .spacing(4);
    // At the shortest sizes, preserve room for the scrollable entries instead
    // of repeating a title above the already labeled actions.
    if size.height >= 260.0 {
        let title = picker_title(picker.purpose, language);
        contents = iced::widget::column![text(title).font(HEADING).size(22), contents].spacing(4);
    }

    if let Some(name) = &picker.new_folder {
        contents = contents.push(
            row![
                crate::ui::interaction::describe(
                    super::super::text_context::text_context(
                        super::super::flat_input(
                            language.catalog().dialog_picker_folder_name.as_ref(),
                            name,
                            colors
                        )
                        .padding([4, 6])
                        .id(NEW_FOLDER_FIELD)
                        .on_input_maybe(
                            (!picker.busy()).then_some(|value| msg(Action::FolderName(value)))
                        )
                        .on_submit_maybe((!picker.busy()).then_some(msg(Action::Create))),
                        name,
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
                    compact_button(language.catalog().dialog_picker_create.as_ref(), colors)
                        .width(65),
                    (!picker.busy()).then_some(msg(Action::Create)),
                    Semantic::new(
                        "picker.folder.create",
                        Role::Button,
                        language.catalog().dialog_picker_create.as_ref()
                    ),
                    colors
                ),
                control(
                    compact_button(language.catalog().close.as_ref(), colors).width(75),
                    (!picker.busy()).then_some(msg(Action::CancelFolder)),
                    Semantic::new(
                        "picker.folder.cancel",
                        Role::Button,
                        language.catalog().close.as_ref()
                    ),
                    colors
                ),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        );
    } else if picker.purpose.shows_types() {
        contents = contents.push(
            row![
                super::super::described_input(
                    super::super::flat_input(
                        language.catalog().dialog_picker_automatic_name.as_ref(),
                        &picker.filename,
                        colors,
                    )
                    .padding([4, 6])
                    .on_input(|value| msg(Action::Name(value)))
                    .on_submit_maybe(picker.ready().then_some(msg(Action::Confirm))),
                    NAME_FIELD,
                    language.catalog().dialog_picker_file_name.as_ref(),
                    &picker.filename,
                    language.catalog(),
                    colors,
                ),
                container(crate::ui::interaction::describe(
                    file_type(picker, language, colors)
                        .padding([4, 5])
                        .width(Length::Fill),
                    super::file_type_metadata(picker, language),
                ))
                .width(123)
                .clip(true),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        );
    }

    if let Some(problem) = picker.problem {
        let problem = problem_text(problem, language);
        contents = contents.push(
            tooltip(
                container(
                    text(problem)
                        .size(13)
                        .line_height(Pixels(18.0))
                        .wrapping(text::Wrapping::None),
                )
                .width(Length::Fill)
                .height(18)
                .clip(true)
                .style(move |_| container::Style::default().color(color(colors.error))),
                text(problem).size(13),
                tooltip::Position::Bottom,
            )
            .style(move |_| surface(colors)),
        );
    }
    let contents = contents
        .push(entries_panel(picker, language, colors))
        .push(actions(picker, language, colors));
    let panel = container(contents)
        .padding(7)
        .width(Length::Fill)
        .height(Length::Fill)
        .max_width(960)
        .max_height(640)
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            ..surface(colors)
        });
    container(super::super::modal::dialog_panel(
        panel,
        ("dialog.picker", picker_title(picker.purpose, language)),
    ))
    .center(Length::Fill)
    .padding(5)
    .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
    .into()
}

fn toolbar<'a>(picker: &Picker, language: &'a Language, colors: Colors) -> Element<'a, Message> {
    let glyph = if picker.hidden {
        Glyph::Checked
    } else {
        Glyph::Unchecked
    };
    row![
        icon(
            "picker.back",
            Glyph::Back,
            language.catalog().dialog_picker_back.as_ref(),
            picker.can_back().then_some(Action::Back),
            false,
            colors
        ),
        icon(
            "picker.forward",
            Glyph::Forward,
            language.catalog().dialog_picker_forward.as_ref(),
            picker.can_forward().then_some(Action::Forward),
            false,
            colors
        ),
        icon(
            "picker.up",
            Glyph::Up,
            language.catalog().dialog_picker_parent_folder.as_ref(),
            (!picker.busy() && picker.current.parent().is_some()).then_some(Action::Up),
            false,
            colors
        ),
        icon(
            "picker.new-folder",
            Glyph::NewFolder,
            language.catalog().dialog_picker_new_folder.as_ref(),
            picker.can_create_folder().then_some(Action::NewFolder),
            false,
            colors
        ),
        icon(
            "picker.layout.list",
            Glyph::List,
            language.catalog().dialog_picker_list.as_ref(),
            Some(Action::View(Layout::List)),
            picker.layout == Layout::List,
            colors
        ),
        icon(
            "picker.layout.small",
            Glyph::Small,
            language.catalog().dialog_picker_small_icons.as_ref(),
            Some(Action::View(Layout::Small)),
            picker.layout == Layout::Small,
            colors
        ),
        icon(
            "picker.layout.large",
            Glyph::Large,
            language.catalog().dialog_picker_large_icons.as_ref(),
            Some(Action::View(Layout::Large)),
            picker.layout == Layout::Large,
            colors
        ),
        icon(
            "picker.refresh",
            Glyph::Refresh,
            language.catalog().dialog_picker_refresh.as_ref(),
            (!picker.busy()).then_some(Action::Refresh),
            false,
            colors
        ),
        icon(
            "picker.hidden",
            glyph,
            language.catalog().dialog_picker_show_hidden.as_ref(),
            Some(Action::Hidden),
            false,
            colors
        ),
    ]
    .width(Length::Fill)
    .spacing(2)
    .into()
}

fn location<'a>(picker: &Picker, language: &'a Language, colors: Colors) -> Element<'a, Message> {
    let path = container(crate::ui::interaction::describe(
        recent_path(picker, colors).padding([4, 7]),
        super::recent_metadata(language),
    ))
    .clip(true)
    .width(Length::Fill);
    let mut location = row![path].spacing(4).align_y(Alignment::Center);
    if picker.purpose.uploads() {
        location = location.push(text(super::upload_count(picker, language)).size(13));
    }
    let pages = picker.pages();
    if pages > 1 {
        let page = |id, glyph, title, action| {
            container(icon(id, glyph, title, action, false, colors)).width(30)
        };
        location = location
            .push(page(
                "picker.page.previous",
                Glyph::Back,
                language.catalog().dialog_picker_previous_page.as_ref(),
                (picker.page > 0).then_some(Action::Page(false)),
            ))
            .push(text(format!("{} / {pages}", picker.page + 1)).size(13))
            .push(page(
                "picker.page.next",
                Glyph::Forward,
                language.catalog().dialog_picker_next_page.as_ref(),
                (picker.page + 1 < pages).then_some(Action::Page(true)),
            ));
    }
    location.into()
}

fn actions<'a>(picker: &Picker, language: &'a Language, colors: Colors) -> Element<'a, Message> {
    let open = picker
        .selection()
        .filter(|entry| entry.directory && picker.ready())
        .map(|entry| msg(Action::Enter(entry.path.clone())));
    let confirm = confirm_label(picker.purpose, language);
    row![
        control(
            compact_button(language.catalog().dialog_picker_open.as_ref(), colors),
            open,
            Semantic::new(
                "picker.open",
                Role::Button,
                language.catalog().dialog_picker_open.as_ref()
            ),
            colors
        ),
        control(
            compact_button(language.catalog().close.as_ref(), colors),
            Some(Message::CloseAdd),
            Semantic::new(
                "picker.close",
                Role::Button,
                language.catalog().close.as_ref()
            ),
            colors
        ),
        control(
            compact_button(confirm, colors),
            picker.can_confirm().then_some(msg(Action::Confirm)),
            Semantic::new("picker.confirm", Role::Button, confirm),
            colors
        ),
    ]
    .width(Length::Fill)
    .spacing(4)
    .into()
}

fn compact_button<'a>(label: &'a str, colors: Colors) -> Button<'a, Message> {
    button(
        container(text(label).size(14).wrapping(text::Wrapping::None))
            .center(Length::Fill)
            .clip(true),
    )
    .width(Length::Fill)
    .height(30)
    .padding(0)
    .style(move |_, status| control_style(colors, status, false))
}

fn icon(
    id: &'static str,
    glyph: Glyph,
    label: &str,
    action: Option<Action>,
    active: bool,
    colors: Colors,
) -> Element<'static, Message> {
    let semantic = if id.starts_with("picker.layout.") {
        Semantic::new(id, Role::RadioButton, label).checked(active)
    } else if id == "picker.hidden" {
        Semantic::new(id, Role::CheckBox, label).checked(matches!(glyph, Glyph::Checked))
    } else {
        Semantic::new(id, Role::Button, label)
    };
    tooltip(
        control(
            button(container(glyph.text(18.0)).center(Length::Fill))
                .width(Length::Fill)
                .height(28)
                .padding(0)
                .style(move |_, status| control_style(colors, status, active)),
            action.map(msg),
            semantic,
            colors,
        ),
        text(label.to_owned()).size(13),
        tooltip::Position::Bottom,
    )
    .style(move |_| surface(colors))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::picker::Problem;
    use crate::ui::picker::Purpose;
    use iced::{
        Event, Font, Point, Rectangle, Renderer,
        advanced::{
            Layout as WidgetLayout, Shell, clipboard, layout, mouse, renderer::Headless,
            widget::Tree,
        },
        futures::FutureExt,
    };
    use radiance_desktop::theme::Appearance;

    const SIZE: Size = Size::new(330.0, 220.0);

    fn laid_out<'a>(
        picker: &'a Picker,
        language: &'a Language,
        renderer: &Renderer,
    ) -> (Element<'a, Message>, Tree, layout::Node) {
        let mut view =
            crate::ui::dialogs::picker::view(picker, language, *Appearance::Dark.colors());
        let mut tree = Tree::new(view.as_widget());
        let geometry = view.as_widget_mut().layout(
            &mut tree,
            renderer,
            &layout::Limits::new(Size::ZERO, SIZE),
        );
        (view, tree, geometry)
    }

    fn rows(node: &layout::Node) -> Vec<WidgetLayout<'_>> {
        let mut contents = WidgetLayout::new(node);
        for _ in 0..3 {
            contents = contents.children().next().unwrap();
        }
        contents.children().collect()
    }

    fn renderer() -> Renderer {
        <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer must initialize without a display")
    }

    #[test]
    fn compact_picker_leaves_room_for_entries_and_separate_buttons() {
        let renderer = renderer();
        let bounds = Rectangle::with_size(SIZE);
        for language in [Language::English, Language::Spanish] {
            for purpose in [
                Purpose::Destination,
                Purpose::Save { start_after: true },
                Purpose::NotificationSound(
                    crate::runtime::notifications::NotificationKind::Completed,
                ),
            ] {
                for editing_folder in [false, true] {
                    if purpose.chooses_sound() && editing_folder {
                        continue;
                    }
                    let mut fixture = Picker::with_test_entries(200);
                    fixture.purpose = purpose;
                    fixture.layout = Layout::List;
                    fixture.new_folder = editing_folder.then(|| String::from("Example folder"));
                    fixture.problem = Some(Problem::Permission);
                    let (_, _, node) = laid_out(&fixture, &language, &renderer);
                    let rows = rows(&node);
                    assert!(rows.windows(2).all(|pair| {
                        let first = pair[0].bounds();
                        first.y + first.height <= pair[1].bounds().y
                    }));
                    assert!(
                        rows.iter()
                            .all(|row| bounds.intersection(&row.bounds()) == Some(row.bounds()))
                    );
                    let toolbar: Vec<_> = rows[0].children().map(|item| item.bounds()).collect();
                    assert_eq!(toolbar.len(), 9);
                    assert!(
                        toolbar
                            .iter()
                            .all(|bounds| bounds.width >= 29.0 && bounds.height == 28.0)
                    );
                    assert!(
                        toolbar
                            .windows(2)
                            .all(|pair| pair[0].x + pair[0].width <= pair[1].x)
                    );
                    let path = rows[1].children().next().unwrap().bounds();
                    assert!(path.width >= 170.0 && path.height >= 24.0);
                    let entries = rows[rows.len() - 2].bounds();
                    assert!(entries.height >= 30.0, "{entries:?}");
                    let action_bounds: Vec<_> = rows
                        .last()
                        .unwrap()
                        .children()
                        .map(|item| item.bounds())
                        .collect();
                    assert_eq!(action_bounds.len(), 3);
                    assert!(
                        action_bounds
                            .iter()
                            .all(|bounds| bounds.width >= 95.0 && bounds.height == 30.0)
                    );
                }
            }
        }
    }

    #[test]
    fn compact_picker_wires_navigation_path_and_all_footer_buttons() {
        let mut fixture = Picker::with_test_entries(200);
        fixture.known.push(fixture.current.clone());
        let selected = fixture.page_entries().next().unwrap().path.clone();
        let _ = fixture.apply(Action::Select(selected.clone()));
        let renderer = renderer();
        let language = Language::Spanish;
        let (mut view, mut tree, node) = laid_out(&fixture, &language, &renderer);
        let rows = rows(&node);
        let bounds = Rectangle::with_size(SIZE);
        let mut click = |target: Point| {
            let mut messages = Vec::new();
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                view.as_widget_mut().update(
                    &mut tree,
                    &Event::Mouse(event),
                    WidgetLayout::new(&node),
                    mouse::Cursor::Available(target),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &bounds,
                );
            }
            messages
        };
        let toolbar: Vec<_> = rows[0].children().collect();
        let location: Vec<_> = rows[1].children().collect();
        let actions: Vec<_> = rows.last().unwrap().children().collect();
        assert!(matches!(
            click(toolbar[2].bounds().center()).as_slice(),
            [Message::Picker(Action::Up)]
        ));
        assert!(matches!(
            click(toolbar[8].bounds().center()).as_slice(),
            [Message::Picker(Action::Hidden)]
        ));
        assert!(matches!(
            click(location[3].bounds().center()).as_slice(),
            [Message::Picker(Action::Page(true))]
        ));
        assert!(
            matches!(click(actions[0].bounds().center()).as_slice(), [Message::Picker(Action::Enter(path))] if path == &selected)
        );
        assert!(matches!(
            click(actions[1].bounds().center()).as_slice(),
            [Message::CloseAdd]
        ));
        assert!(matches!(
            click(actions[2].bounds().center()).as_slice(),
            [Message::Picker(Action::Confirm)]
        ));
        click(location[0].bounds().center());
        assert!(
            view.as_widget_mut()
                .overlay(
                    &mut tree,
                    WidgetLayout::new(&node),
                    &renderer,
                    &bounds,
                    iced::Vector::ZERO,
                )
                .is_some()
        );
    }
}
