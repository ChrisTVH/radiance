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
    let catalog = language.catalog();
    let mut form = column![
        text(catalog.dialog_manage_delete_download.clone())
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
        ellipsized_label(display_text(name), 16.0, 20.0, None),
    ]
    .spacing(10);
    if let Some(path) = path {
        form = form.push(ellipsized_label(
            radiance_desktop::i18n::render(
                catalog.dialog_manage_destination_label.as_ref(),
                &[("path", &display_text(&path.to_string_lossy()))],
            ),
            13.0,
            18.0,
            Some(color(colors.muted)),
        ));
    }
    form = form.push(
        text(catalog.dialog_manage_delete_warning.clone())
            .size(14)
            .line_height(Pixels(20.0)),
    );
    if error {
        form = form.push(
            text(catalog.dialog_manage_delete_failed.clone())
                .size(14)
                .color(color(colors.error)),
        );
    }
    modal(
        form.push(dialog_actions([
            dialog_button(language.catalog().close.clone(), colors)
                .on_press_maybe((!busy).then_some(Message::CloseAdd)),
            dialog_button(
                if busy {
                    catalog.dialog_manage_deleting.clone()
                } else {
                    catalog.dialog_manage_delete.clone()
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
            &language,
            colors,
            browser_enabled,
            size.height < 430.0,
        )
    })
    .into()
}

fn replacement_view<'a>(
    prompt: &'a ReplacementPrompt,
    language: &Language,
    colors: Colors,
    browser_enabled: bool,
    short_window: bool,
) -> Element<'a, Message> {
    let catalog = language.catalog();
    let submit = (!prompt.url.trim().is_empty()).then_some(Message::SubmitReplacement);
    let restart = prompt.restart_reason;
    let captured = prompt.browser_suggested.is_some() && restart.is_none();
    let mut form = column![
        text(if restart.is_some() {
            catalog.dialog_manage_restart_title.clone()
        } else if captured {
            catalog.dialog_manage_new_link_captured.clone()
        } else {
            catalog.dialog_manage_update_download_link.clone()
        })
        .font(HEADING)
        .size(if short_window { 22 } else { 28 })
        .line_height(Pixels(if short_window { 28.0 } else { 34.0 })),
        hatched_rule(colors),
        ellipsized_label(display_text(&prompt.name), 16.0, 20.0, None),
        text(match restart {
            Some(RestartReason::MissingVersionValidator) =>
                catalog.dialog_manage_missing_version_validator.clone(),
            Some(RestartReason::UnverifiedPartial) =>
                catalog.dialog_manage_unverified_partial.clone(),
            None if captured => catalog.dialog_manage_captured_link_hint.clone(),
            None => catalog.dialog_manage_replacement_hint.clone(),
        })
        .size(14)
        .line_height(Pixels(20.0)),
        super::editable_text(
            flat_input(
                catalog.dialog_manage_new_download_link.as_ref(),
                &prompt.url,
                colors
            )
            .id(REPLACEMENT_FIELD)
            .on_input(Message::ReplacementChanged)
            .on_submit_maybe(if restart.is_some() {
                None
            } else {
                submit.clone()
            }),
            &prompt.url,
            catalog,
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
            text(catalog.dialog_manage_connection_problem_hint.clone())
                .size(13)
                .line_height(Pixels(18.0))
                .color(color(colors.muted)),
        );
    }
    if prompt.invalid {
        form = form.push(
            text(catalog.dialog_manage_invalid_link.clone())
                .size(14)
                .color(color(colors.error)),
        );
    }
    if restart.is_some() {
        form = form.push(
            text(catalog.dialog_manage_restart_warning.clone())
                .size(13)
                .line_height(Pixels(18.0))
                .color(color(colors.muted)),
        );
    }
    #[cfg(all(feature = "browser", target_os = "linux"))]
    if browser_enabled && restart.is_none() && prompt.browser_suggested.is_none() {
        if prompt.browser_catalog_loading {
            form = form.push(
                text(catalog.browser_security_working.clone())
                    .size(13)
                    .line_height(Pixels(18.0))
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .color(color(colors.muted)),
            );
        } else if prompt.browser_catalog_unavailable {
            form = form.push(
                text(catalog.browser_security_failed.clone())
                    .size(13)
                    .line_height(Pixels(18.0))
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .color(color(colors.error)),
            );
        }
        form = form.push(
            fitted_dialog_button(
                catalog.dialog_manage_find_new_link_in_browser.clone(),
                colors,
            )
            .on_press_maybe(
                (!prompt.browser_catalog_loading).then_some(Message::BrowseReplacement),
            ),
        );
    }
    let _ = browser_enabled;
    let actions = dialog_actions([
        fitted_dialog_button(
            if restart.is_some() {
                catalog.dialog_manage_keep_progress.clone()
            } else {
                language.catalog().close.clone()
            },
            colors,
        )
        .on_press(Message::CloseAdd),
        fitted_dialog_button(
            if restart.is_some() {
                catalog.dialog_manage_restart_action.clone()
            } else {
                catalog.dialog_manage_continue.clone()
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
