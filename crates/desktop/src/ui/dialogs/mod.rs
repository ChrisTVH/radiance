pub mod management;
pub(crate) mod marquee;
pub mod picker;
pub(crate) mod picker_icons;
pub mod progress;
#[cfg(test)]
mod progress_perf;
pub(crate) mod schedule;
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
    widget::{
        Button, Space, button, column, container, responsive, row, scrollable, text, text_input,
    },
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
    preferences: &'a Preferences,
    fallback: Option<Category>,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    responsive(move |size| {
        add_form(
            draft,
            preferences,
            fallback,
            language,
            colors,
            size.width < 500.0,
        )
    })
    .into()
}

fn add_form<'a>(
    draft: &'a Draft,
    preferences: &Preferences,
    fallback: Option<Category>,
    language: Language,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let catalog = language.catalog();
    let text_for = |en, es| {
        if language == Language::Spanish {
            es
        } else {
            en
        }
    };
    let preview = draft.preview(preferences, fallback);
    let category = preview.category;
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
    let destination = preview.destination;
    let submit_message = (preview.can_submit
        && draft
            .schedule
            .as_ref()
            .is_none_or(|schedule| schedule.valid_fields()))
    .then_some(Message::Start);
    let submit = dialog_button(
        if draft.schedule.is_some() {
            text_for("Schedule", "Programar")
        } else {
            text_for("Start download", "Iniciar descarga")
        },
        colors,
    )
    .on_press_maybe(submit_message.clone());
    let cancel = dialog_button(catalog.close, colors).on_press(Message::CloseAdd);
    let hint = match destination.as_ref() {
        Some(choice) if choice.is_folder() => catalog.automatic_filename,
        Some(_) => text_for(
            "The path includes an explicit file name.",
            "La ruta incluye un nombre de archivo explícito.",
        ),
        None if draft.destination.is_empty() => catalog.browse_download_hint,
        None => catalog.valid_destination,
    };
    let name = destination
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
    let destination_input = marquee::destination_input(
        catalog.destination,
        &draft.destination,
        submit_message.clone(),
        colors,
    );
    let browse = dialog_button(catalog.browse_folder, colors).on_press(Message::BrowseDestination);
    let destination_field: Element<'_, Message> = if compact {
        column![destination_input, browse].spacing(5).into()
    } else {
        row![destination_input, browse]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    };
    let url = flat_input(catalog.url, &draft.url, colors)
        .id(URL_FIELD)
        .on_input(Message::UrlChanged)
        .on_submit_maybe(submit_message.clone());
    let url_field = if let Some((failure, diagnostic)) = draft.initial_issue {
        use crate::runtime::Diagnostic;
        use radiance_core::download::Failure;
        let error = match (failure, diagnostic) {
            (_, Some(Diagnostic::HttpStatus(code))) => format!(
                "{} (HTTP {code}).",
                text_for(
                    "The link did not provide a download",
                    "El enlace no ofreció una descarga"
                )
            ),
            (_, Some(Diagnostic::QuotaReached)) => text_for(
                "The download quota was reached. Try again when it resets.",
                "Se alcanzó la cuota de descarga. Vuelve a intentarlo cuando se renueve.",
            )
            .into(),
            (Failure::DestinationExists, _) => text_for(
                "A file already exists at this destination.",
                "Ya existe un archivo en este destino.",
            )
            .into(),
            (Failure::Storage, _) => text_for(
                "Could not start the download. Check the destination.",
                "No se pudo iniciar la descarga. Comprueba el destino.",
            )
            .into(),
            (Failure::TransientNetwork, _) => text_for(
                "Could not connect. Check your connection and try again.",
                "No se pudo conectar. Comprueba tu conexión e inténtalo de nuevo.",
            )
            .into(),
            _ => text_for(
                "The link did not provide a download. Check it and try again.",
                "El enlace no ofreció una descarga. Revísalo e inténtalo de nuevo.",
            )
            .into(),
        };
        column![url, text(error).size(13).color(color(colors.error))]
            .spacing(4)
            .into()
    } else {
        url.into()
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
        form_field("URL", url_field, colors, compact),
        form_field(
            text_for("Category", "Categoría"),
            categories.into(),
            colors,
            compact
        ),
        form_field(
            text_for("Save as", "Guardar como"),
            destination_field,
            colors,
            compact
        ),
        row![
            Space::new().width(if compact { 0 } else { 105 }),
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
        form_field(
            text_for("Description", "Descripción"),
            description,
            colors,
            compact
        ),
        row![
            picker_icons::Glyph::File
                .text(23.0)
                .color(color(colors.action)),
            column![
                marquee::ellipsized_label(name, 14.0, 20.0, None),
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
        if draft.schedule_available {
            Some(checkbox(
                text_for("Schedule download", "Programar descarga"),
                draft.schedule.is_some(),
                Message::ToggleSchedule,
                colors,
            ))
        } else {
            None
        },
        draft
            .schedule
            .as_ref()
            .map(|form| schedule::selected(form, language, colors)),
        draft.schedule_issue.map(|issue| {
            use crate::app::ScheduledIssue;
            text(match issue {
                ScheduledIssue::InvalidTime => text_for(
                    "Choose a future local time that exists and is not ambiguous.",
                    "Elige una hora local futura que exista y no sea ambigua.",
                ),
                ScheduledIssue::Storage => text_for(
                    "Radiance could not save the scheduled download. Try again.",
                    "Radiance no pudo guardar la descarga programada. Inténtalo de nuevo.",
                ),
            })
            .size(13)
            .color(color(colors.error))
        }),
        dialog_actions([cancel, submit])
    ]
    .spacing(10);

    modal_with_width(form.into(), colors, 650)
}

fn form_field<'a>(
    label: &'static str,
    input: Element<'a, Message>,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let label = text(label)
        .size(14)
        .line_height(Pixels(20.0))
        .color(color(colors.muted));
    let input = container(input).width(Length::Fill);
    if compact {
        column![label, input].spacing(3).into()
    } else {
        row![label.width(105), input]
            .spacing(9)
            .align_y(Alignment::Center)
            .into()
    }
}

pub fn properties(
    entry: &crate::app::Entry,
    can_restart: bool,
    has_checkpoint: bool,
    link: (Option<&'static str>, bool),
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
        content = content.push(property(
            catalog.columns[index],
            &values[index],
            colors,
            index == 6,
        ));
    }
    if let Some(path) = &entry.path {
        content = content.push(property(
            catalog.saved_path,
            &path.to_string_lossy(),
            colors,
            false,
        ));
    }
    if let Some(partial) = &entry.retained {
        content = content.push(property(
            catalog.retained_partial,
            &partial.to_string_lossy(),
            colors,
            false,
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
    if let Some(feedback) = link.0 {
        content = content.push(text(feedback).size(13).color(color(colors.muted)));
    }
    let show_restart = entry.transfer.state()
        == radiance_core::download::State::Failed(radiance_core::download::Failure::SourceChanged);
    content = content.push(properties_actions(
        language,
        colors,
        link.1,
        show_restart,
        can_restart,
    ));
    modal(content.into(), colors)
}

fn properties_actions(
    language: Language,
    colors: Colors,
    can_copy: bool,
    show_restart: bool,
    can_restart: bool,
) -> Element<'static, Message> {
    let catalog = language.catalog();
    let mut buttons = row![
        dialog_button(
            if language == Language::Spanish {
                "Ver progreso"
            } else {
                "View progress"
            },
            colors,
        )
        .on_press(Message::ShowProgress),
        dialog_button(catalog.copy_original_link, colors)
            .on_press_maybe(can_copy.then_some(Message::CopyOriginalLink)),
    ];
    if show_restart {
        buttons = buttons.push(
            dialog_button(catalog.restart, colors)
                .on_press_maybe(can_restart.then_some(Message::RestartChanged)),
        );
    }
    buttons
        .push(dialog_button(catalog.dismiss, colors).on_press(Message::CloseAdd))
        .spacing(5)
        .width(Length::Fill)
        .wrap()
        .align_x(Alignment::End)
        .into()
}

fn property(
    label: &'static str,
    value: &str,
    colors: Colors,
    multiline: bool,
) -> Element<'static, Message> {
    let value = if value.is_empty() { "—" } else { value }.to_owned();
    let value = if multiline {
        text(value).size(15).width(Length::Fill).into()
    } else {
        marquee::ellipsized_label(value, 15.0, 20.0, None)
    };
    row![
        container(text(label).size(13).color(color(colors.muted))).width(Length::Fixed(128.0)),
        value,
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
    modal_panel(
        scrollable(form).style(flat_scrollbar(colors)).into(),
        colors,
        width,
    )
}

/// Reserve room for the modal actions before laying out the scrollable body.
fn modal_with_footer<'a>(
    body: Element<'a, Message>,
    footer: Element<'a, Message>,
    colors: Colors,
    width: u16,
) -> Element<'a, Message> {
    modal_panel(
        container(
            column![
                scrollable(body)
                    .height(Length::Fill)
                    .style(flat_scrollbar(colors)),
                footer
            ]
            .spacing(8),
        )
        .max_height(560)
        .into(),
        colors,
        width,
    )
}

fn modal_panel<'a>(
    content: Element<'a, Message>,
    colors: Colors,
    width: u16,
) -> Element<'a, Message> {
    let panel = container(content)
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

fn dialog_actions<'a>(
    actions: impl IntoIterator<Item = Button<'a, Message>>,
) -> Element<'a, Message> {
    row(actions.into_iter().map(Element::from))
        .spacing(8)
        .width(Length::Fill)
        .wrap()
        .align_x(Alignment::End)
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Renderer, Size,
        advanced::{layout, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    use radiance_desktop::theme::Appearance;

    #[test]
    fn compact_form_fields_give_the_entire_width_to_the_input() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        for compact in [false, true] {
            let mut field = form_field(
                "Descripción",
                Space::new().height(38).into(),
                *Appearance::Dark.colors(),
                compact,
            );
            let mut tree = Tree::new(field.as_widget());
            let node = field.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(250.0, 200.0)),
            );
            let input = node.children()[1].bounds();
            if compact {
                assert_eq!(input.width, 250.0);
                assert!(input.y >= node.children()[0].bounds().height);
            } else {
                assert_eq!(input.x, 114.0);
            }
        }
    }

    #[test]
    fn properties_keeps_all_four_actions_reachable_at_the_panel_width() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer must initialize without a display");
        for language in [Language::Spanish, Language::English] {
            // The properties panel is 570 px wide including 22 px padding
            // on each side, even when the application has ample room.
            for width in [526.0, 300.0, 250.0] {
                let mut footer =
                    properties_actions(language, *Appearance::Dark.colors(), true, true, true);
                let mut tree = Tree::new(footer.as_widget());
                let node = footer.as_widget_mut().layout(
                    &mut tree,
                    &renderer,
                    &layout::Limits::new(Size::ZERO, Size::new(width, 400.0)),
                );
                assert_eq!(node.children().len(), 4);
                assert!(node.size().height > ACTION_HEIGHT);
                for button in node.children() {
                    let bounds = button.bounds();
                    assert_eq!(bounds.width, ACTION_WIDTH);
                    assert_eq!(bounds.height, ACTION_HEIGHT);
                    assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= width);
                    assert!(bounds.y >= 0.0 && bounds.y + bounds.height <= node.size().height);
                }
            }
        }
    }

    #[test]
    fn modal_actions_wrap_at_200_percent_without_shrinking_buttons() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        for (width, expected_rows) in [(250.0, 2.0), (475.0, 1.0)] {
            let mut footer = dialog_actions([
                dialog_button("Cerrar", *Appearance::Dark.colors()),
                dialog_button("Iniciar descarga", *Appearance::Dark.colors()),
            ]);
            let mut tree = Tree::new(footer.as_widget());
            let node = footer.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 150.0)),
            );
            assert_eq!(
                node.size().height,
                ACTION_HEIGHT * expected_rows + 8.0 * (expected_rows - 1.0)
            );
            assert_eq!(node.children().len(), 2);
            for button in node.children() {
                let bounds = button.bounds();
                assert_eq!(bounds.width, ACTION_WIDTH);
                assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= width);
                assert!(bounds.y + bounds.height <= node.size().height);
            }
        }
    }

    #[test]
    fn copy_link_button_label_fits_in_one_line_with_the_software_renderer() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer must initialize without a display");
        for (language, expected) in [
            (Language::Spanish, "Copiar enlace"),
            (Language::English, "Copy link"),
        ] {
            let label = language.catalog().copy_original_link;
            assert_eq!(label, expected);
            for width in [112.0, ACTION_WIDTH] {
                let mut element: Element<'_, Message> =
                    dialog_button(label, *Appearance::Dark.colors()).into();
                let widget = element.as_widget_mut();
                let node = widget.layout(
                    &mut Tree::new(&*widget),
                    &renderer,
                    &layout::Limits::new(Size::ZERO, Size::new(width, ACTION_HEIGHT)),
                );
                let mut content = &node;
                while let Some(first) = content.children().first() {
                    content = first;
                }
                assert!(
                    content.size().height <= 20.0,
                    "button label wrapped at {width}px: {label}: {:?}",
                    content.size()
                );
            }
        }
    }
}
