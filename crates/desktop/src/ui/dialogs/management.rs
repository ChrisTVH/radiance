use super::modal::modal_with_footer;
use super::{
    controls::fitted_dialog_button, dialog_actions, dialog_button, flat_input,
    marquee::ellipsized_label, modal,
};
use crate::{
    app::{Message, ReplacementPrompt, RestartReason},
    color,
    ui::components::hatched_rule,
    ui::views::HEADING,
};
use iced::{
    Element, Pixels,
    widget::{column, responsive, text},
};
use radiance_desktop::{i18n::Language, theme::Colors};
use std::path::Path;

pub const REPLACEMENT_FIELD: &str = "replacement-download-url";

pub fn delete<'a>(
    name: &'a str,
    path: Option<&'a Path>,
    error: bool,
    busy: bool,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    let tr = |en, es| translated(language, en, es);
    let mut form = column![
        text(tr("Delete download?", "¿Eliminar la descarga?"))
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
        ellipsized_label(display_text(name), 16.0, 20.0, None),
    ]
    .spacing(10);
    if let Some(path) = path {
        form = form.push(ellipsized_label(
            format!(
                "{} {}",
                tr("Destination:", "Destino:"),
                display_text(&path.to_string_lossy())
            ),
            13.0,
            18.0,
            Some(color(colors.muted)),
        ));
    }
    form = form.push(
        text(tr(
            "This permanently deletes the matching file and partial data, if present, and removes the download from history.",
            "Esto elimina de forma permanente el archivo y los datos parciales que correspondan, si existen, y quita la descarga del historial.",
        ))
        .size(14)
        .line_height(Pixels(20.0)),
    );
    if error {
        form = form.push(
            text(tr(
                "Radiance could not finish deleting the download.",
                "Radiance no pudo completar la eliminación de la descarga.",
            ))
            .size(14)
            .color(color(colors.error)),
        );
    }
    modal(
        form.push(dialog_actions([
            dialog_button(language.catalog().close, colors)
                .on_press_maybe((!busy).then_some(Message::CloseAdd)),
            dialog_button(
                if busy {
                    tr("Deleting…", "Eliminando…")
                } else {
                    tr("Delete", "Eliminar")
                },
                colors,
            )
            .on_press_maybe((!busy).then_some(Message::DeleteConfirmed)),
        ]))
        .into(),
        colors,
    )
}

pub fn replacement<'a>(
    prompt: &'a ReplacementPrompt,
    language: Language,
    colors: Colors,
    browser_enabled: bool,
) -> Element<'a, Message> {
    responsive(move |size| {
        replacement_view(
            prompt,
            language,
            colors,
            browser_enabled,
            size.height < 430.0,
        )
    })
    .into()
}

fn replacement_view<'a>(
    prompt: &'a ReplacementPrompt,
    language: Language,
    colors: Colors,
    browser_enabled: bool,
    short_window: bool,
) -> Element<'a, Message> {
    let tr = |en, es| translated(language, en, es);
    let submit = (!prompt.url.trim().is_empty()).then_some(Message::SubmitReplacement);
    let restart = prompt.restart_reason;
    let captured = prompt.browser_suggested.is_some() && restart.is_none();
    let mut form = column![
        text(if restart.is_some() {
            tr("Restart from zero?", "¿Reiniciar desde cero?")
        } else if captured {
            tr("New link captured", "Nuevo enlace capturado")
        } else {
            tr("Update download link", "Actualizar enlace de descarga")
        })
            .font(HEADING)
            .size(if short_window { 22 } else { 28 })
            .line_height(Pixels(if short_window { 28.0 } else { 34.0 })),
        hatched_rule(colors),
        ellipsized_label(display_text(&prompt.name), 16.0, 20.0, None),
        text(match restart {
            Some(RestartReason::MissingVersionValidator) => tr(
                "Radiance has no usable version identifier (strong ETag) for this link. It cannot verify that the remaining bytes belong to the same version of the file.",
                "Radiance no tiene un identificador de versión utilizable (ETag fuerte) para este enlace. No puede verificar que los bytes restantes pertenezcan a la misma versión del archivo.",
            ),
            Some(RestartReason::UnverifiedPartial) => tr(
                "Radiance could not verify that the saved bytes match the file at this link.",
                "Radiance no pudo verificar que el avance guardado corresponda al archivo de este enlace.",
            ),
            None if captured => tr(
                "The filename matches. Radiance will verify the saved data before resuming.",
                "El nombre coincide. Radiance verificará el avance guardado antes de reanudar.",
            ),
            None => tr(
                "Paste a new HTTP or HTTPS link. Radiance will check whether it can reuse the saved data.",
                "Pega un enlace HTTP o HTTPS nuevo. Radiance comprobará si puede reutilizar los datos guardados.",
            ),
        })
        .size(14)
        .line_height(Pixels(20.0)),
        super::editable_text(
            flat_input(tr("New download link", "Nuevo enlace de descarga"), &prompt.url, colors)
                .id(REPLACEMENT_FIELD)
                .on_input(Message::ReplacementChanged)
                .on_submit_maybe(if restart.is_some() { None } else { submit.clone() }),
            &prompt.url,
            language,
            colors,
        ),
    ]
    .spacing(10);
    if captured
        && let Some(suggested) = &prompt.browser_suggested
        && suggested != &prompt.name
    {
        form = form.push(ellipsized_label(display_text(suggested), 14.0, 18.0, None));
    }
    if prompt.connection_problem && !captured {
        form = form.push(
            text(tr(
                "The transfer could not complete. If the connection is back, close this dialog and choose Resume to retry the current link.",
                "No se pudo completar la transferencia. Si la conexión volvió, cierra este cuadro y pulsa Reanudar para intentar con el enlace actual.",
            )).size(13).line_height(Pixels(18.0)).color(color(colors.muted)),
        );
    }
    if prompt.invalid {
        form = form.push(
            text(tr(
                "Enter a valid HTTP or HTTPS download link.",
                "Escribe un enlace de descarga HTTP o HTTPS válido.",
            ))
            .size(14)
            .color(color(colors.error)),
        );
    }
    if restart.is_some() {
        form = form.push(
            text(tr(
                "You can keep the saved data or edit the link to try another source. Restarting discards the saved data.",
                "Puedes conservar el avance o editar el enlace para probar otra fuente. Si reinicias, se descartará el avance.",
            ))
            .size(13)
            .line_height(Pixels(18.0))
            .color(color(colors.muted)),
        );
    }
    #[cfg(all(feature = "browser", target_os = "linux"))]
    if browser_enabled && restart.is_none() && prompt.browser_suggested.is_none() {
        form = form.push(
            fitted_dialog_button(
                tr(
                    "Find new link in browser",
                    "Buscar nuevo enlace en el navegador",
                ),
                colors,
            )
            .on_press(Message::BrowseReplacement),
        );
    }
    let _ = browser_enabled;
    let actions = dialog_actions([
        fitted_dialog_button(
            if restart.is_some() {
                tr("Keep progress", "Conservar avance")
            } else {
                language.catalog().close
            },
            colors,
        )
        .on_press(Message::CloseAdd),
        fitted_dialog_button(
            if restart.is_some() {
                tr("Restart from zero", "Reiniciar desde cero")
            } else {
                tr("Continue", "Continuar")
            },
            colors,
        )
        .on_press_maybe(submit),
    ]);
    if short_window {
        modal_with_footer(form.into(), actions, colors, 570)
    } else {
        modal(form.push(actions).into(), colors)
    }
}

fn translated(language: Language, en: &'static str, es: &'static str) -> &'static str {
    match language {
        Language::English => en,
        Language::Spanish => es,
    }
}

fn display_text(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
            {
                '�'
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_keeps_readable_text_and_replaces_layout_controls() {
        assert_eq!(
            display_text("/tmp/café\ncarpeta/álbum.zip"),
            "/tmp/café�carpeta/álbum.zip"
        );
    }
}
