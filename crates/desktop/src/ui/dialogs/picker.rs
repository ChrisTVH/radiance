mod compact;
mod label;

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
        Row, Space, button, column, container, keyed_column, mouse_area, pick_list, responsive,
        row, scrollable, text,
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
    responsive(move |size| {
        if size.width < 550.0 || size.height < 350.0 {
            compact::view(picker, language, colors, size)
        } else {
            roomy_view(picker, language, colors)
        }
    })
    .into()
}

fn roomy_view(picker: &Picker, language: Language, colors: Colors) -> Element<'_, Message> {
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

    contents = contents.push(entries_panel(picker, language, colors));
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
        let explanation = problem_text(problem, language);
        contents = contents.push(text(explanation).size(14).color(color(colors.error)));
    }

    contents = contents.push(
        responsive(move |size| footer(picker, language, colors, size.width < 720.0))
            .height(Length::Shrink),
    );
    super::picker_modal(contents.into(), colors)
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

fn recent_path(
    picker: &Picker,
    colors: Colors,
) -> pick_list::PickList<'static, Place, Vec<Place>, Place, Message> {
    pick_list(
        picker.known.iter().cloned().map(Place).collect::<Vec<_>>(),
        None::<Place>,
        |place| msg(Action::Recent(place.0)),
    )
    .placeholder(display(picker.current.as_os_str()))
    .handle(picker_icons::handle())
    .text_size(14)
    .width(Length::Fill)
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors))
}

fn file_type(
    picker: &Picker,
    language: Language,
    colors: Colors,
) -> pick_list::PickList<'static, FileType, Vec<FileType>, FileType, Message> {
    let label = |en, es| localized(language, en, es);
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
    pick_list(options, selected, |choice| {
        msg(Action::Filter(choice.category))
    })
    .text_size(14)
    .handle(picker_icons::handle())
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors))
}

fn entries_panel<'a>(
    picker: &'a Picker,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    container(responsive(move |size| {
        entry_viewport(picker, language, colors, size)
    }))
    .width(Length::Fill)
    .height(Length::Fill)
    // The scroll rail is painted after the panel; keep it and the entries
    // inside the one-pixel frame, including at the top and bottom.
    .padding(Pixels(border(colors.rule).width))
    .clip(true)
    .style(move |_| surface(colors))
    .into()
}

fn problem_text(problem: Problem, language: Language) -> &'static str {
    let label = |en, es| localized(language, en, es);
    match problem {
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
    }
}

fn msg(action: Action) -> Message {
    Message::Picker(action)
}

const TILE_GAP: f32 = 4.0;
const OVERSCAN: usize = 2;

#[derive(Clone, Copy, Debug)]
struct Grid {
    columns: usize,
    rows: usize,
    stride: f32,
    gap: f32,
    pad_x: f32,
    pad_y: f32,
    viewport_height: f32,
}

impl Grid {
    fn new(layout: Layout, count: usize, viewport: Size) -> Self {
        let pad_x = 6.0;
        let (width, height, gap, pad_y) = match layout {
            Layout::List => (None, 30.0, 0.0, 5.0),
            Layout::Small => (Some(110.0), 60.0, TILE_GAP, 6.0),
            Layout::Large => (Some(128.0), 103.0, TILE_GAP, 6.0),
        };
        let columns = width.map_or(1, |width| {
            (((viewport.width - 2.0 * pad_x + gap) / (width + gap)).floor() as usize)
                .clamp(1, count.max(1))
        });
        Self {
            columns,
            rows: count.div_ceil(columns),
            stride: height + gap,
            gap,
            pad_x,
            pad_y,
            viewport_height: viewport.height,
        }
    }

    fn height(self) -> f32 {
        2.0 * self.pad_y + (self.rows as f32 * self.stride - self.gap).max(0.0)
    }

    fn window(self, offset: f32) -> std::ops::Range<usize> {
        let offset = offset.clamp(0.0, (self.height() - self.viewport_height).max(0.0));
        let first = ((offset - self.pad_y) / self.stride).floor() as usize;
        let last = ((offset + self.viewport_height - self.pad_y) / self.stride).ceil() as usize;
        first.saturating_sub(OVERSCAN).min(self.rows)..last.saturating_add(OVERSCAN).min(self.rows)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum GridRow {
    Before,
    Entry(u64, usize, usize),
    After,
}

fn entry_viewport<'a>(
    picker: &'a Picker,
    language: Language,
    colors: Colors,
    size: Size,
) -> Element<'a, Message> {
    let grid = Grid::new(picker.layout, picker.page_len(), size);
    let window = grid.window(picker.scroll_y.get());
    let entry_hint = matches!(picker.hint, Some(Hint::Entry(_)));
    let content = entries(picker, language, colors, grid, window.clone());
    let scroll = scrollable(Element::new(EntryEvents {
        child: content,
        filter: EventFilter::Tiles,
    }))
    .id(SCROLL)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(flat_scrollbar(colors));
    let generation = picker.listing_generation;
    let scroll = if grid.height() > size.height || entry_hint {
        scroll.on_scroll(move |viewport| {
            let offset = viewport.absolute_offset().y;
            // Track the true viewport independently of publishing an app message.
            // Resize/layout can then use the precise offset after a quiet scroll.
            picker.scroll_y.set(offset);
            msg(Action::Scrolled { generation, offset })
        })
    } else {
        scroll
    };
    Element::new(EntryEvents {
        child: scroll.into(),
        filter: EventFilter::Scroll {
            grid,
            window,
            entry_hint,
        },
    })
}

fn entries<'a>(
    picker: &'a Picker,
    language: Language,
    colors: Colors,
    grid: Grid,
    window: std::ops::Range<usize>,
) -> Element<'a, Message> {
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
    // Use one keyed row per grid row so rebinding a row never mixes up its
    // MouseArea state. Every keyed child uses the same ordinary Column root.
    let mut rows = keyed_column(std::iter::empty::<(GridRow, Element<'a, Message>)>())
        .padding([grid.pad_y, grid.pad_x])
        .width(Length::Fill);
    if window.start > 0 {
        rows = rows.push(
            GridRow::Before,
            column![Space::new().height(window.start as f32 * grid.stride)],
        );
    }
    for row_index in window.clone() {
        let from = row_index * grid.columns;
        let to = (from + grid.columns).min(picker.page_len());
        let children = picker
            .page_slice(from..to)
            .map(|entry| tile(entry, picker, language, colors));
        let row = Row::with_children(children)
            .width(Length::Fill)
            .spacing(grid.gap);
        let gap = if row_index + 1 == grid.rows {
            0.0
        } else {
            grid.gap
        };
        rows = rows.push(
            GridRow::Entry(picker.listing_generation, grid.columns, row_index),
            column![row, Space::new().height(gap)],
        );
    }
    if window.end < grid.rows {
        let omitted = (grid.rows - window.end) as f32 * grid.stride - grid.gap;
        rows = rows.push(GridRow::After, column![Space::new().height(omitted)]);
    }
    rows.into()
}

// The entries contain only mouse areas and passive presentation widgets.
// Let Scrollable handle wheel/touch motion and frames without forwarding
// these to every tile's hover state. Real cursor moves and selection still
// use the native MouseArea, including its existing double-click behavior.
struct EntryEvents<'a> {
    child: Element<'a, Message>,
    filter: EventFilter,
}

enum EventFilter {
    Tiles,
    Scroll {
        grid: Grid,
        window: std::ops::Range<usize>,
        entry_hint: bool,
    },
}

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
        self.child.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.child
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
        self.child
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
        match &self.filter {
            EventFilter::Tiles if !dispatch_to_entries(event) => (),
            EventFilter::Tiles => self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            ),
            EventFilter::Scroll {
                grid,
                window,
                entry_hint,
            } => {
                let mut messages = Vec::new();
                let mut filtered = Shell::new(&mut messages);
                if shell.is_event_captured() {
                    filtered.capture_event();
                }
                self.child.as_widget_mut().update(
                    &mut tree.children[0],
                    event,
                    layout,
                    cursor,
                    renderer,
                    clipboard,
                    &mut filtered,
                    viewport,
                );
                // Preserve redraws/capture even when the native scroll stays
                // within the rows already mounted. Only a changed window or
                // clearing a real hover needs a message to the application.
                shell.request_redraw_at(filtered.redraw_request());
                if filtered.is_event_captured() {
                    shell.capture_event();
                }
                if filtered.is_layout_invalid() {
                    shell.invalidate_layout();
                }
                if filtered.are_widgets_invalid() {
                    shell.invalidate_widgets();
                }
                shell.request_input_method(filtered.input_method());
                for message in messages {
                    if !matches!(&message, Message::Picker(Action::Scrolled { offset, .. })
                        if !entry_hint && &grid.window(*offset) == window)
                    {
                        shell.publish(message);
                    } else {
                        // Native scrolling moved the content without sending
                        // App a new model value; still present that motion.
                        shell.request_redraw();
                    }
                }
            }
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
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        self.child.as_widget().draw(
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
    let name = label::name(entry.label(), picker.layout);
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
                name,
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
            column![
                glyph.text(20.0).color(mark_color),
                container(name).padding([0, 4]),
            ]
            .spacing(1)
            .align_x(Alignment::Center),
        )
        .center_x(110)
        .height(60)
        .align_y(Alignment::Center),
        Layout::Large => container(
            column![
                glyph.text(48.0).color(mark_color),
                container(name).padding([0, 4]),
            ]
            .spacing(6)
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

    #[test]
    fn scroll_rail_and_entries_do_not_cover_the_picker_frame() {
        use iced::{
            Color, Font,
            advanced::{
                Renderer as _, clipboard,
                renderer::{Headless, Style},
            },
            futures::FutureExt,
        };
        use radiance_desktop::theme::Appearance;

        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("headless software renderer");
        for (width, height, appearance, layout) in [
            (540, 201, Appearance::Dark, Layout::Large),
            (290, 141, Appearance::Light, Layout::List),
        ] {
            let size = Size::new(width as f32, height as f32);
            let bounds = Rectangle::with_size(size);
            let colors = *appearance.colors();
            let mut picker = Picker::with_test_entries(168);
            picker.layout = layout;
            let mut panel = entries_panel(&picker, Language::Spanish, colors);
            let mut tree = Tree::new(panel.as_widget());
            let widget = panel.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let cursor = mouse::Cursor::Available(Point::new(30.0, 30.0));
            let mut messages = Vec::new();
            widget.update(
                &mut tree,
                &Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -18.0 },
                }),
                WidgetLayout::new(&node),
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &bounds,
            );
            assert_eq!(picker.scroll_y.get(), 18.0);
            renderer.reset(bounds);
            widget.draw(
                &tree,
                &mut renderer,
                &Theme::Dark,
                &Style {
                    text_color: color(colors.text),
                },
                WidgetLayout::new(&node),
                cursor,
                &bounds,
            );

            for scale in [1, 2] {
                let w = width * scale;
                let h = height * scale;
                let pixels = renderer.screenshot(Size::new(w, h), scale as f32, Color::TRANSPARENT);
                let pixel = |x, y| {
                    let offset = ((y * w + x) * 4) as usize;
                    &pixels[offset..offset + 3]
                };
                // Tiny-skia blends the two strokes at the exact corner.
                for x in (w - 12 * scale)..(w - scale) {
                    assert_eq!(pixel(x, 0), colors.rule, "top edge at x={x}, scale={scale}");
                    assert_eq!(
                        pixel(x, h - 1),
                        colors.rule,
                        "bottom edge at x={x}, scale={scale}"
                    );
                }
                for y in scale..(h - scale) {
                    assert_eq!(
                        pixel(w - 1, y),
                        colors.rule,
                        "right edge at y={y}, scale={scale}"
                    );
                }
            }
        }
    }

    #[test]
    fn picker_windows_cover_the_page_without_mounting_out_of_view_rows() {
        let viewport = Size::new(540.0, 201.0);
        for layout in [Layout::List, Layout::Small, Layout::Large] {
            let grid = Grid::new(layout, 168, viewport);
            let top = grid.window(0.0);
            let bottom = grid.window(f32::MAX);
            assert_eq!(top.start, 0);
            assert_eq!(bottom.end, grid.rows);
            assert!(top.end < grid.rows);
            assert_eq!(grid.window(0.5), top);
            assert!(bottom.start > top.start);
        }
        let large = Grid::new(Layout::Large, 168, viewport);
        assert_eq!(large.columns, 4);
        assert_eq!(
            Grid::new(Layout::Large, 168, Size::new(260.0, viewport.height)).columns,
            1
        );
    }

    #[test]
    fn small_wheel_motion_draws_without_rebuilding_picker_entries() {
        use iced::advanced::{clipboard, renderer::Headless};
        use iced::futures::FutureExt;
        use iced::{Font, Point};

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless software renderer");
        let size = Size::new(540.0, 201.0);
        let bounds = Rectangle::with_size(size);
        let picker = Picker::with_test_entries(168);
        let colors = *radiance_desktop::theme::Appearance::Dark.colors();
        let mut element = entry_viewport(&picker, Language::Spanish, colors, size);
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        let wheel = |y| {
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y },
            })
        };
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            &mut tree,
            &wheel(-1.0),
            WidgetLayout::new(&node),
            mouse::Cursor::Available(Point::new(20.0, 20.0)),
            &renderer,
            &mut clipboard::Null,
            &mut shell,
            &bounds,
        );
        assert!(shell.is_empty());
        assert!(shell.is_event_captured());
        assert_eq!(picker.scroll_y.get(), 1.0);
        assert_eq!(
            shell.redraw_request(),
            iced::window::RedrawRequest::NextFrame
        );
        let mut shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            &mut tree,
            &wheel(-510.0),
            WidgetLayout::new(&node),
            mouse::Cursor::Available(Point::new(20.0, 20.0)),
            &renderer,
            &mut clipboard::Null,
            &mut shell,
            &bounds,
        );
        assert!(
            matches!(messages.as_slice(), [Message::Picker(Action::Scrolled { offset, .. })]
            if *offset > 500.0)
        );
    }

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
