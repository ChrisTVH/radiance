use super::{dialog_button, flat_input, modal};
use crate::{
    app::{Message, ReplacementPrompt},
    color,
    ui::components::hatched_rule,
    ui::views::HEADING,
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Space, column, row, text},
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
        text(display_text(name)).size(16),
    ]
    .spacing(10);
    if let Some(path) = path {
        form = form.push(
            text(format!(
                "{} {}",
                tr("Destination:", "Destino:"),
                display_text(&path.to_string_lossy())
            ))
            .size(13)
            .color(color(colors.muted)),
        );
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
        form.push(
            row![
                Space::new().width(Length::Fill),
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
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .into(),
        colors,
    )
}

pub fn replacement<'a>(
    prompt: &'a ReplacementPrompt,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    let tr = |en, es| translated(language, en, es);
    let submit = (!prompt.url.trim().is_empty()).then_some(Message::SubmitReplacement);
    let mut form = column![
        text(if prompt.restart_required {
            tr("Restart from zero?", "¿Reiniciar desde cero?")
        } else {
            tr("Update download link", "Actualizar enlace de descarga")
        })
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
        text(display_text(&prompt.name)).size(16),
        text(if prompt.restart_required {
            tr(
                "Radiance could not reuse the saved data with this link. Your progress is still on disk. Edit the link to try another, or restart to discard the partial download.",
                "Radiance no pudo reutilizar los datos guardados con este enlace. El avance sigue en disco. Edita el enlace para probar otro o reinicia para descartar la descarga parcial.",
            )
        } else {
            tr(
                "Paste a new HTTP or HTTPS link. Radiance will check whether it can reuse the saved data.",
                "Pega un enlace HTTP o HTTPS nuevo. Radiance comprobará si puede reutilizar los datos guardados.",
            )
        })
        .size(14)
        .line_height(Pixels(20.0)),
        flat_input(tr("New download link", "Nuevo enlace de descarga"), &prompt.url, colors)
            .id(REPLACEMENT_FIELD)
            .on_input(Message::ReplacementChanged)
            .on_submit_maybe(if prompt.restart_required { None } else { submit.clone() }),
    ]
    .spacing(10);
    if prompt.connection_problem {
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
    modal(
        form.push(
            row![
                Space::new().width(Length::Fill),
                dialog_button(language.catalog().close, colors).on_press(Message::CloseAdd),
                dialog_button(
                    if prompt.restart_required {
                        tr("Restart from zero", "Reiniciar desde cero")
                    } else {
                        tr("Continue", "Continuar")
                    },
                    colors
                )
                .on_press_maybe(submit),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .into(),
        colors,
    )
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
