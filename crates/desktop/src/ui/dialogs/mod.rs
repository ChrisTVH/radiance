pub mod management;
pub(crate) mod marquee;
pub mod picker;
pub(crate) mod picker_icons;
pub mod progress;
#[cfg(test)]
mod progress_perf;
pub mod settings;

use crate::{
    app::{Draft, Message},
    color,
    profile::formats::Category,
    profile::preferences::Preferences,
    ui::components::hatched_rule,
    ui::views::{HEADING, control_style, flat_scrollbar},
};
use iced::{
    Alignment, Border, Color, Element, Length, Pixels,
    widget::{Button, Space, button, column, container, row, scrollable, text, text_input},
};
use radiance_desktop::{
    i18n::{ByteUnits, Language},
    theme::Colors,
};

pub const URL_FIELD: &str = "add-download-url";
const ACTION_WIDTH: f32 = 132.0;
const ACTION_HEIGHT: f32 = 38.0;
const CHECKBOX_SIZE: f32 = 12.0;
const CHECKBOX_MARK: f32 = 6.0;

#[derive(Clone, Debug, Eq, PartialEq)]
struct CategoryChoice {
    category: Option<Category>,
    label: String,
}

impl std::fmt::Display for CategoryChoice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label)
    }
}

pub fn add<'a>(
    draft: &'a Draft,
    preferences: &Preferences,
    fallback: Option<Category>,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    let catalog = language.catalog();
    let text_for = |en, es| {
        if language == Language::Spanish {
            es
        } else {
            en
        }
    };
    let category = draft.preview_category(preferences, fallback);
    let title = |category: Category| {
        let custom = &preferences.rule(category).name;
        if custom.is_empty() {
            catalog.categories[category.index() + 1].to_owned()
        } else {
            custom.clone()
        }
    };
    let choices = std::iter::once(CategoryChoice {
        category: None,
        label: format!(
            "{} · {}",
            text_for("Automatic", "Automática"),
            title(category)
        ),
    })
    .chain(Category::ALL.into_iter().map(|category| CategoryChoice {
        category: Some(category),
        label: title(category),
    }))
    .collect::<Vec<_>>();
    let selected = choices
        .iter()
        .find(|choice| choice.category == draft.category)
        .cloned();
    let categories = iced::widget::pick_list(choices, selected, |choice| {
        Message::DraftCategory(choice.category)
    })
    .handle(picker_icons::handle())
    .width(Length::Fill)
    .text_size(15)
    .style(move |_, status| picker::list_style(colors, status))
    .menu_style(move |_| picker::menu_style(colors));
    let destination = draft.destination();
    let submit_message = draft.can_submit().then_some(Message::Start);
    let submit = dialog_button(text_for("Start download", "Iniciar descarga"), colors)
        .on_press_maybe(submit_message.clone());
    let cancel = dialog_button(catalog.close, colors).on_press(Message::CloseAdd);
    let hint = match destination.as_ref() {
        Some(choice) if choice.explicit_file().is_none() => catalog.automatic_filename,
        Some(_) => text_for(
            "The path includes an explicit file name.",
            "La ruta incluye un nombre de archivo explícito.",
        ),
        None if draft.destination.is_empty() => catalog.browse_download_hint,
        None => catalog.valid_destination,
    };
    let name = destination
        .as_ref()
        .and_then(|choice| choice.explicit_file())
        .and_then(std::path::Path::file_name)
        .map_or_else(
            || text_for("Automatic file name", "Nombre de archivo automático").to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    let description = flat_input(catalog.description, &draft.description, colors)
        .on_input(Message::DescriptionChanged)
        .on_submit_maybe(submit_message.clone());
    let description = if draft.valid_description() {
        description.into()
    } else {
        column![
            description,
            text(text_for(
                "Shorten the description to 64 KiB or less to save it in history.",
                "Acorta la descripción a 64 KiB o menos para guardarla en el historial."
            ))
            .size(13)
            .color(color(colors.error)),
        ]
        .spacing(3)
        .into()
    };
    let form = column![
        text(text_for(
            "Download information",
            "Información de la descarga"
        ))
        .font(HEADING)
        .size(28)
        .line_height(Pixels(34.0)),
        hatched_rule(colors),
        form_field(
            "URL",
            flat_input(catalog.url, &draft.url, colors)
                .id(URL_FIELD)
                .on_input(Message::UrlChanged)
                .on_submit_maybe(submit_message.clone())
                .into(),
            colors
        ),
        form_field(text_for("Category", "Categoría"), categories.into(), colors),
        form_field(
            text_for("Save as", "Guardar como"),
            row![
                marquee::destination_input(
                    catalog.destination,
                    &draft.destination,
                    submit_message.clone(),
                    colors
                ),
                dialog_button(catalog.browse_folder, colors).on_press(Message::BrowseDestination),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
            colors
        ),
        row![
            Space::new().width(105),
            column![
                text(hint)
                    .size(13)
                    .line_height(Pixels(18.0))
                    .color(color(colors.muted)),
                checkbox(
                    text_for(
                        "Remember this folder for the category",
                        "Recordar esta carpeta para la categoría"
                    ),
                    draft.remember_category_folder,
                    Message::RememberDraftCategoryFolder,
                    colors,
                ),
            ]
            .spacing(2)
        ]
        .spacing(9),
        form_field(text_for("Description", "Descripción"), description, colors),
        row![
            picker_icons::Glyph::File
                .text(23.0)
                .color(color(colors.action)),
            column![
                text(name).size(14),
                text(text_for(
                    "Size available once the download starts",
                    "El tamaño se consulta al iniciar la descarga"
                ))
                .size(13)
                .color(color(colors.muted)),
            ]
            .spacing(3)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![Space::new().width(Length::Fill), cancel, submit]
            .spacing(8)
            .align_y(Alignment::Center)
    ]
    .spacing(10);

    modal_with_width(form.into(), colors, 650)
}

fn form_field<'a>(
    label: &'static str,
    input: Element<'a, Message>,
    colors: Colors,
) -> Element<'a, Message> {
    row![
        text(label)
            .size(14)
            .line_height(Pixels(20.0))
            .color(color(colors.muted))
            .width(105),
        container(input).width(Length::Fill)
    ]
    .spacing(9)
    .align_y(Alignment::Center)
    .into()
}

pub fn properties(
    entry: &crate::app::Entry,
    can_restart: bool,
    has_checkpoint: bool,
    language: Language,
    units: ByteUnits,
    colors: Colors,
) -> Element<'static, Message> {
    let catalog = language.catalog();
    let values = crate::ui::views::cells(entry, language, units);
    let mut content = column![
        text(catalog.properties)
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
    ]
    .spacing(12);
    for index in [0, 1, 2, 3, 5, 6] {
        content = content.push(property(catalog.columns[index], &values[index], colors));
    }
    if let Some(path) = &entry.path {
        content = content.push(property(
            catalog.saved_path,
            &path.to_string_lossy(),
            colors,
        ));
    }
    if let Some(partial) = &entry.retained {
        content = content.push(property(
            catalog.retained_partial,
            &partial.to_string_lossy(),
            colors,
        ));
    }
    let hint =
        match entry.transfer.state() {
            radiance_core::download::State::Failed(
                radiance_core::download::Failure::SourceUnavailable,
            ) => Some(catalog.unavailable_hint),
            radiance_core::download::State::Paused(
                radiance_core::download::PauseReason::Cancelled,
            ) if !has_checkpoint => Some(catalog.cancelled_without_checkpoint),
            _ => None,
        };
    if let Some(hint) = hint {
        content = content.push(text(hint).size(14).color(color(colors.muted)));
    }
    let mut buttons = row![
        dialog_button(
            if language == Language::Spanish {
                "Ver progreso"
            } else {
                "View progress"
            },
            colors
        )
        .on_press(Message::ShowProgress),
        Space::new().width(Length::Fill)
    ];
    if entry.transfer.state()
        == radiance_core::download::State::Failed(radiance_core::download::Failure::SourceChanged)
    {
        buttons = buttons.push(
            dialog_button(catalog.restart, colors)
                .on_press_maybe(can_restart.then_some(Message::RestartChanged)),
        );
    }
    content = content
        .push(buttons.push(dialog_button(catalog.dismiss, colors).on_press(Message::CloseAdd)));
    modal(content.into(), colors)
}

fn property(label: &'static str, value: &str, colors: Colors) -> Element<'static, Message> {
    row![
        container(text(label).size(13).color(color(colors.muted))).width(Length::Fixed(128.0)),
        text(if value.is_empty() {
            "—".to_owned()
        } else {
            value.to_owned()
        })
        .size(15),
    ]
    .spacing(8)
    .into()
}

fn checkbox(
    label: &'static str,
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
            border: Border {
                color: color(colors.action),
                width: 1.0,
                radius: 0.0.into(),
            },
            snap: true,
            ..container::Style::default()
        });
    button(
        row![mark, text(label).size(14).line_height(Pixels(20.0))]
            .spacing(9)
            .align_y(Alignment::Center),
    )
    .padding([5, 2])
    .style(move |_, state| control_style(colors, state, false))
    .on_press(action)
}

fn modal<'a>(form: Element<'a, Message>, colors: Colors) -> Element<'a, Message> {
    modal_with_width(form, colors, 570)
}

fn modal_with_width<'a>(
    form: Element<'a, Message>,
    colors: Colors,
    width: u16,
) -> Element<'a, Message> {
    let panel = container(scrollable(form).style(flat_scrollbar(colors)))
        .padding(22)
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
        .padding(16)
        .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
        .into()
}

fn picker_modal<'a>(form: Element<'a, Message>, colors: Colors) -> Element<'a, Message> {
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

fn dialog_button(label: &'static str, colors: Colors) -> Button<'static, Message> {
    button(container(text(label).size(15).line_height(Pixels(20.0))).center(Length::Fill))
        .width(ACTION_WIDTH)
        .height(ACTION_HEIGHT)
        .padding(0)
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
            style.border.radius = 0.0.into();
            style.border.color = color(match state {
                text_input::Status::Focused { .. } => colors.bar,
                text_input::Status::Hovered => colors.muted,
                _ => colors.rule,
            });
            style.placeholder = color(colors.muted);
            style.value = color(colors.text);
            style
        })
}
