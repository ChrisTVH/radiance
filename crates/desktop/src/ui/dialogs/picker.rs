use super::picker_icons::{self, Glyph};
use crate::{
    app::Message,
    color,
    profile::formats::Category,
    ui::components::hatched_rule,
    ui::picker::{Action, Entry, Hint, Layout, Picker, Problem, Purpose, display},
    ui::views::{HEADING, control_style, flat_scrollbar},
};
use iced::{
    Alignment, Border, Element, Event, Length, Pixels, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout as WidgetLayout, Shell, Widget, layout, mouse, renderer,
        widget::{self, Tree},
    },
    widget::{
        Column, Row, Space, button, column, container, mouse_area, pick_list, row, scrollable, text,
    },
};
use radiance_desktop::{i18n::Language, theme::Colors};
use std::{fmt, path::PathBuf};

pub const NAME_FIELD: &str = "destination-picker-filename";
pub const NEW_FOLDER_FIELD: &str = "destination-picker-new-folder";
pub const SCROLL: &str = "destination-picker-entries";

fn localized(language: Language, en: &'static str, es: &'static str) -> &'static str {
    match language {
        Language::English => en,
        Language::Spanish => es,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Place(PathBuf);

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&display(self.0.as_os_str()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileType {
    category: Option<Category>,
    label: &'static str,
}

impl fmt::Display for FileType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label)
    }
}

pub fn view(picker: &Picker, language: Language, colors: Colors) -> Element<'_, Message> {
    let label = |en, es| localized(language, en, es);
    let saving = picker.purpose.shows_types();
    let title = if saving {
        label("Save download", "Guardar descarga")
    } else {
        label("Choose folder", "Seleccionar carpeta")
    };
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
            picker.ready().then_some(Action::NewFolder),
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

    let place_label = display(picker.current.as_os_str());
    let path = pick_list(
        picker.known.iter().cloned().map(Place).collect::<Vec<_>>(),
        None::<Place>,
        |place| msg(Action::Recent(place.0)),
    )
    .placeholder(&place_label)
    .handle(picker_icons::handle())
    .text_size(14)
    .width(Length::Fill)
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors));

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
                super::flat_input(label("Folder name", "Nombre de la carpeta"), value, colors)
                    .id(NEW_FOLDER_FIELD)
                    .width(290)
                    .on_input_maybe(
                        (!picker.busy()).then_some(|value| msg(Action::FolderName(value)))
                    )
                    .on_submit_maybe((!picker.busy()).then_some(msg(Action::Create))),
                super::dialog_button(label("Create", "Crear"), colors)
                    .on_press_maybe((!picker.busy()).then_some(msg(Action::Create))),
                super::dialog_button(label("Cancel", "Cancelar"), colors)
                    .on_press_maybe((!picker.busy()).then_some(msg(Action::CancelFolder))),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }

    let content = entries(picker, language, colors);
    let mut scroll = scrollable(Element::new(EntryEvents(content)))
        .id(SCROLL)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(flat_scrollbar(colors));
    if let Some(hint @ Hint::Entry(_)) = picker.hint.clone() {
        // Clear a visible name once as its tile scrolls away, rather than
        // changing the hint and rebuilding the dialog at every scroll position.
        scroll = scroll.on_scroll(move |_| msg(Action::Hover(hint.clone(), false)));
    }
    contents = contents.push(
        container(scroll)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| surface(colors)),
    );
    // Keep hover descriptions in the panel, outside the clipped and scrolling entries.
    let hint = match &picker.hint {
        Some(Hint::Tool(label)) => (*label).to_owned(),
        Some(Hint::Entry(path)) => display(path.file_name().unwrap_or_default()),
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
                super::flat_input(
                    label("Automatic name", "Nombre automático"),
                    &picker.filename,
                    colors
                )
                .id(NAME_FIELD)
                .on_input(|value| msg(Action::Name(value)))
                .on_submit_maybe(picker.ready().then_some(msg(Action::Confirm))),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    if let Some(problem) = picker.problem {
        let explanation = match problem {
            Problem::Missing => label(
                "The folder is no longer available.",
                "La carpeta ya no está disponible.",
            ),
            Problem::Permission => label(
                "You do not have permission to access this location.",
                "No tienes permiso para acceder a esta ubicación.",
            ),
            Problem::Exists => label(
                "That name already exists. Choose a different name.",
                "Ese nombre ya existe. Elige otro.",
            ),
            Problem::InvalidName => label(
                "Enter a single name, without slashes.",
                "Escribe un solo nombre, sin barras.",
            ),
            Problem::UnsupportedPath => label(
                "This path contains characters Radiance cannot save.",
                "La ruta contiene caracteres que Radiance no puede guardar.",
            ),
            Problem::Read => label(
                "Could not read this folder.",
                "No se pudo leer esta carpeta.",
            ),
            Problem::Create => label(
                "Could not create the folder.",
                "No se pudo crear la carpeta.",
            ),
        };
        contents = contents.push(text(explanation).size(14).color(color(colors.error)));
    }

    let mut footer: Row<'_, Message> = row![].spacing(7).align_y(Alignment::Center);
    if saving {
        let labels = language.catalog().categories;
        let options = [FileType {
            category: None,
            label: label("All formats", "Todos los formatos"),
        }]
        .into_iter()
        .chain(Category::ALL.into_iter().map(|category| FileType {
            category: Some(category),
            label: labels[category.index() + 1],
        }))
        .collect::<Vec<_>>();
        let selected = options
            .iter()
            .find(|item| item.category == picker.filter)
            .copied();
        footer = footer.push(
            row![
                text(label("File type", "Tipo de archivo")).size(14),
                pick_list(options, selected, |choice| msg(Action::Filter(
                    choice.category
                )))
                .text_size(14)
                .handle(picker_icons::handle())
                .style(move |_, status| list_style(colors, status))
                .menu_style(move |_| menu_style(colors)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let selection = picker.selection().filter(|entry| entry.directory);
    let controls = row![]
        .spacing(7)
        .push(
            super::dialog_button(label("Open folder", "Abrir carpeta"), colors).on_press_maybe(
                selection
                    .filter(|_| picker.ready())
                    .map(|entry| msg(Action::Enter(entry.path.clone()))),
            ),
        )
        .push(super::dialog_button(label("Cancel", "Cancelar"), colors).on_press(Message::CloseAdd))
        .push(
            super::dialog_button(
                match picker.purpose {
                    Purpose::Save { .. } => label("Save here", "Guardar aquí"),
                    _ => label("Choose", "Elegir"),
                },
                colors,
            )
            .on_press_maybe(picker.ready().then_some(msg(Action::Confirm))),
        );
    contents = contents.push(
        footer
            .push(Space::new().width(Length::Fill))
            .push(controls.wrap()),
    );
    super::picker_modal(contents.into(), colors)
}

fn msg(action: Action) -> Message {
    Message::Picker(action)
}

fn entries(picker: &Picker, language: Language, colors: Colors) -> Element<'_, Message> {
    let label = |en, es| localized(language, en, es);
    if picker.busy() || picker.is_empty() {
        let status = if picker.busy() {
            label("Loading folder…", "Cargando carpeta…")
        } else {
            label("No visible items.", "No hay elementos visibles.")
        };
        return container(text(status).size(15).color(color(colors.muted)))
            .padding(12)
            .into();
    }
    if picker.layout == Layout::List {
        return Column::with_children(
            picker
                .page_entries()
                .map(|entry| tile(entry, picker, language, colors)),
        )
        .padding([5, 6])
        .spacing(0)
        .width(Length::Fill)
        .into();
    }
    Row::with_children(
        picker
            .page_entries()
            .map(|entry| tile(entry, picker, language, colors)),
    )
    .padding(6)
    .spacing(4)
    .width(Length::Fill)
    .wrap()
    .into()
}

// The entries contain only mouse areas and passive presentation widgets.
// Let Scrollable handle wheel/touch motion and frames without forwarding
// these to every tile's hover state. Real cursor moves and selection still
// use the native MouseArea, including its existing double-click behavior.
struct EntryEvents<'a>(Element<'a, Message>);

fn dispatch_to_entries(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(
            mouse::Event::CursorEntered
                | mouse::Event::CursorLeft
                | mouse::Event::CursorMoved { .. }
                | mouse::Event::ButtonPressed(_)
        ) | Event::Touch(iced::touch::Event::FingerPressed { .. })
    )
}

impl Widget<Message, Theme, Renderer> for EntryEvents<'_> {
    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.0.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.0));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.0
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: WidgetLayout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.0
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: WidgetLayout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if dispatch_to_entries(event) {
            self.0.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: WidgetLayout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.0
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: WidgetLayout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.0.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

fn tile<'a>(
    entry: &'a Entry,
    picker: &'a Picker,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    let kind = if entry.directory {
        localized(language, "Folder", "Carpeta")
    } else {
        localized(language, "File", "Archivo")
    };
    let selected = picker
        .selection()
        .is_some_and(|selected| std::ptr::eq(selected, entry));
    let hint = Hint::Entry(entry.path.clone());
    let hovered = picker.hint.as_ref() == Some(&hint);
    let text_color = color(if selected {
        colors.on_selected
    } else if hovered {
        colors.action_hover
    } else {
        colors.text
    });
    let name = text(entry.label())
        .size(14)
        .line_height(Pixels(18.0))
        .wrapping(text::Wrapping::None);
    let kind = text(kind)
        .size(12)
        .line_height(Pixels(18.0))
        .wrapping(text::Wrapping::None)
        .color(if selected || hovered {
            text_color
        } else {
            color(colors.muted)
        });

    let glyph = if entry.directory {
        Glyph::Folder
    } else {
        Glyph::File
    };
    let mark_color = color(if selected {
        colors.on_selected
    } else {
        colors.action
    });
    let item = match picker.layout {
        Layout::List => container(
            row![
                container(glyph.text(18.0).color(mark_color)).center_x(22),
                container(name.width(Length::Fill))
                    .width(Length::Fill)
                    .clip(true),
                kind.width(78)
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        )
        .width(Length::Fill)
        .height(30)
        .align_y(Alignment::Center)
        .padding([0, 9]),
        Layout::Small => container(
            column![glyph.text(26.0).color(mark_color), name]
                .spacing(4)
                .align_x(Alignment::Center),
        )
        .center_x(110)
        .height(60)
        .align_y(Alignment::Center),
        Layout::Large => container(
            column![glyph.text(50.0).color(mark_color), name]
                .spacing(8)
                .align_x(Alignment::Center),
        )
        .center_x(128)
        .height(103)
        .align_y(Alignment::Center),
    };
    let item = item.clip(true).style(move |_| container::Style {
        background: selected.then_some(color(colors.selected).into()),
        text_color: Some(text_color),
        snap: true,
        ..container::Style::default()
    });
    let area = mouse_area(item)
        .interaction(iced::mouse::Interaction::Pointer)
        .on_enter(msg(Action::Hover(hint.clone(), true)))
        .on_exit(msg(Action::Hover(hint.clone(), false)))
        .on_press(msg(Action::Select(entry.path.clone())));
    let area = if hovered {
        area
    } else {
        // After scrolling clears the old hint, moving inside the same tile
        // must bring it back even without crossing the tile's edges.
        area.on_move(move |_| msg(Action::Hover(hint.clone(), true)))
    };
    let area = if entry.directory {
        area.on_double_click(msg(Action::Enter(entry.path.clone())))
    } else {
        area
    };
    area.into()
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

fn border(rgb: radiance_desktop::theme::Rgb) -> Border {
    Border {
        color: color(rgb),
        width: 1.0,
        radius: 0.0.into(),
    }
}

fn surface(colors: Colors) -> container::Style {
    container::Style {
        background: Some(color(colors.background).into()),
        border: border(colors.rule),
        snap: true,
        ..container::Style::default()
    }
}

pub(super) fn list_style(colors: Colors, status: pick_list::Status) -> pick_list::Style {
    pick_list::Style {
        text_color: color(colors.text),
        placeholder_color: color(colors.text),
        handle_color: color(colors.action),
        background: color(colors.background).into(),
        border: border(match status {
            pick_list::Status::Active => colors.rule,
            _ => colors.bar,
        }),
    }
}

pub(super) fn menu_style(colors: Colors) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: color(colors.background).into(),
        border: border(colors.rule),
        text_color: color(colors.text),
        selected_text_color: color(colors.on_selected),
        selected_background: color(colors.selected).into(),
        shadow: iced::Shadow::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Point, window};

    #[test]
    fn scrolling_and_redraws_do_not_dispatch_to_the_tile_tree() {
        for delta in [
            mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
            mouse::ScrollDelta::Pixels { x: 0.0, y: 2.0 },
        ] {
            assert!(!dispatch_to_entries(&Event::Mouse(
                mouse::Event::WheelScrolled { delta }
            )));
        }
        assert!(!dispatch_to_entries(&Event::Window(
            window::Event::RedrawRequested(std::time::Instant::now())
        )));
        assert!(dispatch_to_entries(&Event::Mouse(
            mouse::Event::CursorMoved {
                position: Point::ORIGIN
            }
        )));
        assert!(dispatch_to_entries(&Event::Mouse(
            mouse::Event::ButtonPressed(mouse::Button::Left)
        )));
        assert!(dispatch_to_entries(&Event::Mouse(mouse::Event::CursorLeft)));
    }
}
