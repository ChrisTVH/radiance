//! Add-download form and batch input presentation.

use super::{
    controls::{ACTION_HEIGHT, checkbox, dialog_actions, dialog_button, flat_input},
    editable_text, marquee,
    modal::{modal_panel_with_insets, modal_with_footer, modal_with_width},
    picker, picker_icons, schedule,
};
use crate::{
    app::{Draft, Message},
    color,
    profile::{formats::Category, preferences::Preferences},
    ui::{
        components::hatched_rule,
        views::{HEADING, control_style, flat_scrollbar},
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Space, button, column, container, responsive, row, scrollable, text},
};
use radiance_desktop::{i18n::Language, theme::Colors};

pub const URL_FIELD: &str = "add-download-url";
pub(crate) const DESTINATION_FIELD: &str = "add-download-destination";
pub(crate) const BATCH_LINK_FIELD: &str = "add-batch-url";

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
    checking: bool,
) -> Element<'a, Message> {
    responsive(move |size| {
        add_form(
            draft,
            preferences,
            fallback,
            language,
            colors,
            size.width < 500.0,
            size.height,
            checking,
        )
    })
    .into()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn add_form<'a>(
    draft: &'a Draft,
    preferences: &Preferences,
    fallback: Option<Category>,
    language: Language,
    colors: Colors,
    compact: bool,
    viewport_height: f32,
    checking: bool,
) -> Element<'a, Message> {
    let catalog = language.catalog();
    let short = compact && viewport_height < 360.0;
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
    let batch = draft
        .batch
        .as_ref()
        .map(|content| (content, draft.batch_summary()));
    let submit_message = (!checking
        && batch.as_ref().map_or(preview.can_submit, |(_, summary)| {
            draft.schedule_available
                && summary.valid > 0
                && draft.valid_description()
                && destination
                    .as_ref()
                    .is_some_and(|choice| choice.is_folder())
        })
        && draft
            .schedule
            .as_ref()
            .is_none_or(|schedule| schedule.valid_fields()))
    .then_some(Message::Start);
    // Only the dedicated queue button may submit a batch. Enter in the
    // batch link field only adds a row; destination and description do not submit.
    let field_submit = if batch.is_some() {
        None
    } else {
        submit_message.clone()
    };
    let submit_label = if let Some((_, summary)) = &batch {
        if language == Language::Spanish {
            format!("Añadir {} a la cola", summary.valid)
        } else {
            format!("Add {} to queue", summary.valid)
        }
    } else if draft.schedule.is_some() {
        text_for("Schedule", "Programar").to_owned()
    } else {
        text_for("Start download", "Iniciar descarga").to_owned()
    };
    let submit = if short {
        button(text(submit_label).size(14).line_height(Pixels(18.0)))
            .padding([5, 8])
            .style(move |_, status| control_style(colors, status, false))
    } else if batch.is_some() {
        button(container(text(submit_label).size(15)).center_y(Length::Fill))
            .padding([0, 12])
            .width(Length::Shrink)
            .height(ACTION_HEIGHT)
            .style(move |_, status| control_style(colors, status, false))
    } else {
        dialog_button(
            if draft.schedule.is_some() {
                text_for("Schedule", "Programar")
            } else {
                text_for("Start download", "Iniciar descarga")
            },
            colors,
        )
    }
    .on_press_maybe(submit_message.clone());
    let cancel = if short {
        button(text(catalog.close).size(14).line_height(Pixels(18.0)))
            .padding([5, 8])
            .style(move |_, status| control_style(colors, status, false))
    } else {
        dialog_button(catalog.close, colors)
    }
    .on_press(Message::CloseAdd);
    let hint = if batch.is_some() {
        if destination
            .as_ref()
            .is_some_and(|choice| choice.is_folder())
        {
            text_for(
                "All links use this folder.",
                "Todos los enlaces usan esta carpeta.",
            )
        } else {
            text_for(
                "Choose a folder, not a file.",
                "Elige una carpeta, no un archivo.",
            )
        }
    } else {
        match destination.as_ref() {
            Some(choice) if choice.is_folder() => catalog.automatic_filename,
            Some(_) => text_for(
                "The path includes an explicit file name.",
                "La ruta incluye un nombre de archivo explícito.",
            ),
            None if draft.destination.is_empty() => catalog.browse_download_hint,
            None => catalog.valid_destination,
        }
    };
    let name = destination
        .and_then(|choice| choice.explicit_file())
        .and_then(std::path::Path::file_name)
        .map_or_else(
            || text_for("Automatic file name", "Nombre de archivo automático").to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    let description = editable_text(
        flat_input(catalog.description, &draft.description, colors)
            .on_input(Message::DescriptionChanged)
            .on_submit_maybe(field_submit.clone()),
        &draft.description,
        language,
        colors,
    );
    let description = if draft.valid_description() {
        description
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
        field_submit.clone(),
        language,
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
    let initial_error = draft.initial_issue.map(|(failure, diagnostic)| {
        use crate::runtime::Diagnostic;
        use radiance_core::download::Failure;
        match (failure, diagnostic) {
            (_, Some(Diagnostic::HttpStatus(429))) => text_for(
                "Provider rate limited requests (HTTP 429). Wait before retrying.",
                "El proveedor limitó solicitudes (HTTP 429). Espera antes de reintentar.",
            )
            .into(),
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
        }
    });
    let url = editable_text(
        flat_input(catalog.url, &draft.url, colors)
            .id(URL_FIELD)
            .on_input(Message::UrlChanged)
            .on_submit_maybe(field_submit.clone()),
        &draft.url,
        language,
        colors,
    );
    let url_field = if let Some((content, summary)) = &batch {
        let mut counts = if language == Language::Spanish {
            format!(
                "Válidos: {} · No válidos: {} · Duplicados: {}",
                summary.valid, summary.invalid, summary.duplicates
            )
        } else {
            format!(
                "Valid: {} · Invalid: {} · Duplicates: {}",
                summary.valid, summary.invalid, summary.duplicates
            )
        };
        if summary.limited > 0 {
            counts.push_str(&format!(
                " · {}: {}",
                text_for("Over the limit", "Exceden el límite"),
                summary.limited
            ));
        }
        let add = button(text(text_for("Add", "Añadir")).size(14))
            .padding([6, 8])
            .style(move |_, status| control_style(colors, status, false))
            .on_press_maybe((!content.trim().is_empty()).then_some(Message::BatchAddLink));
        let paste = button(text(text_for("Paste", "Pegar")).size(14))
            .padding([6, 8])
            .style(move |_, status| control_style(colors, status, false))
            .on_press(Message::BatchPaste);
        let draft_field = flat_input(
            text_for("Paste or type links", "Pega o escribe enlaces"),
            content,
            colors,
        )
        .id(BATCH_LINK_FIELD)
        .padding([6, 8])
        .on_input(Message::BatchChanged)
        .on_paste(|_| Message::BatchPaste)
        .on_submit_maybe((!content.trim().is_empty()).then_some(Message::BatchAddLink));
        let mut fields = column![
            row![
                super::text_context::batch_link_context(draft_field, content, language, colors),
                paste,
                add
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text(counts).size(13).color(color(colors.muted)),
        ]
        .spacing(5);
        if summary.valid > 0 {
            let rows = iced::widget::keyed_column(
                draft
                    .batch_links()
                    .map(|(id, url)| (id, batch_link_row(id, url, language, colors))),
            )
            .width(Length::Fill)
            .spacing(2);
            let rows_height = summary.valid.min(if compact { 3 } else { 4 }) as f32 * 28.0;
            fields = fields.push(
                scrollable(rows)
                    .height(rows_height)
                    .style(flat_scrollbar(colors)),
            );
        }
        fields.into()
    } else {
        url
    };
    let status_message = if checking {
        text_for("Checking the download…", "Comprobando la descarga…").to_owned()
    } else {
        initial_error.clone().unwrap_or_default()
    };
    let status_color = if !checking && initial_error.is_some() {
        colors.error
    } else {
        colors.muted
    };
    // Reserve enough room for a wrapped message on compact windows, so neither
    // a new diagnostic nor a retry changes the form's position.
    let status_slot = container(
        text(status_message)
            .size(13)
            .line_height(Pixels(18.0))
            .color(color(status_color)),
    )
    .width(Length::Fill)
    .height(Length::Fixed(if compact { 36. } else { 18. }));
    let form = column![
        text(if batch.is_some() {
            text_for("Batch downloads", "Descargas por lote")
        } else if short && !draft.is_browser_offer() {
            text_for("Add URL", "Agregar URL")
        } else {
            text_for("Download information", "Información de la descarga")
        })
        .font(HEADING)
        .size(if short { 20 } else { 28 })
        .line_height(Pixels(if short { 24.0 } else { 34.0 })),
        hatched_rule(colors),
        draft.batch_available().then(|| checkbox(
            text_for("Add multiple links", "Agregar varios enlaces"),
            batch.is_some(),
            Message::ToggleBatch,
            colors,
        )),
        (!draft.is_browser_offer()).then(|| form_field(
            if batch.is_some() {
                text_for("Links", "Enlaces")
            } else {
                "URL"
            },
            url_field,
            colors,
            compact
        )),
        batch.is_none().then_some(status_slot),
        form_field(
            text_for("Category", "Categoría"),
            categories.into(),
            colors,
            compact
        ),
        form_field(
            if batch.is_some() {
                text_for("Folder", "Carpeta")
            } else {
                text_for("Save as", "Guardar como")
            },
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
        batch.is_none().then(|| row![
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
        .align_y(Alignment::Center)),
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
        (draft.is_browser_offer() && draft.schedule.is_some()).then(|| text(text_for(
            "Radiance loses the session when it exits. The provider may invalidate the link before the scheduled time.",
            "Radiance pierde la sesión al salir. El proveedor puede invalidar el enlace antes de la hora programada.",
        ))
        .size(13)
        .color(color(colors.muted))),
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
        })
    ]
    .spacing(if short { 5 } else { 10 });

    let actions = dialog_actions([cancel, submit]);
    let form = super::background(form.into(), checking);
    if short {
        // Keep both the initial URL field and the actions within reach at
        // the smallest supported logical viewport.
        return modal_panel_with_insets(
            container(
                column![
                    scrollable(form)
                        .height(Length::Fill)
                        .spacing(4)
                        .style(flat_scrollbar(colors)),
                    actions,
                ]
                .spacing(5),
            )
            .into(),
            colors,
            650,
            10,
            8,
        );
    }
    // The row list's measured maximum, stacked fields and optional schedule
    // each add height. Reserve an always-visible footer when they'll compete
    // with the window height; otherwise let the modal shrink to its content.
    let pinned_footer = batch.as_ref().is_some_and(|(_, summary)| {
        let rows = summary.valid.min(if compact { 3 } else { 4 }) as f32;
        let compact_fields = if compact { 65.0 } else { 0.0 };
        let schedule = if draft.schedule.is_some() { 58.0 } else { 0.0 };
        let error = if draft.schedule_issue.is_some() {
            46.0
        } else {
            0.0
        };
        viewport_height < 500.0 + rows * 28.0 + compact_fields + schedule + error
    });
    if pinned_footer {
        modal_with_footer(form, actions, colors, 650)
    } else {
        modal_with_width(column![form, actions].spacing(10).into(), colors, 650)
    }
}

/// Keep the request URL intact, but omit credentials, query and fragment in
/// the compact label. A signed URL should not be exposed in a screenshot.
pub(super) fn batch_link_label(url: &str) -> String {
    let bare = url.split(['?', '#']).next().unwrap_or(url);
    let Some((scheme, rest)) = bare.split_once("://") else {
        return crate::ui::picker::display(bare.as_ref());
    };
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    crate::ui::picker::display(format!("{scheme}://{host}{path}").as_ref())
}

fn batch_link_row(
    id: u64,
    url: &str,
    language: Language,
    colors: Colors,
) -> Element<'static, Message> {
    use iced::widget::{Tooltip, tooltip};
    let remove = if language == Language::Spanish {
        "Quitar enlace"
    } else {
        "Remove link"
    };
    let remove = Tooltip::new(
        button(container(text("×").size(16)).center(Length::Fill))
            .width(26)
            .height(26)
            .padding(0)
            .style(move |_, status| control_style(colors, status, false))
            .on_press(Message::RemoveBatchLink(id)),
        container(text(remove).size(13)).padding([3, 6]),
        tooltip::Position::Top,
    );
    row![
        container(marquee::ellipsized_label(
            batch_link_label(url),
            13.0,
            19.0,
            None
        ))
        .width(Length::Fill),
        remove,
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

pub(super) fn form_field<'a>(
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
