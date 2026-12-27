//! Add-download form and batch input presentation.

use super::{
    controls::{ACTION_HEIGHT, checkbox, dialog_actions, dialog_button, flat_input},
    marquee,
    modal::{modal_panel_with_insets, modal_with_footer, modal_with_width},
    picker, picker_icons, schedule,
};
use crate::{
    app::{Draft, Message},
    color,
    profile::{formats::Category, preferences::Preferences},
    ui::{
        components::hatched_rule,
        interaction::{Role, Semantic, control},
        views::{HEADING, control_style, flat_scrollbar},
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Space, button, column, container, responsive, row, scrollable, text},
};
use radiance_desktop::{
    i18n::{Catalog, Language},
    theme::Colors,
};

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

fn category_choices(catalog: &Catalog, automatic: Category) -> Vec<CategoryChoice> {
    let title = |category: Category| catalog.categories[category.index() + 1].to_string();
    std::iter::once(CategoryChoice {
        category: None,
        label: format!("{} · {}", catalog.dialog_add_automatic, title(automatic)),
    })
    .chain(Category::ALL.into_iter().map(|category| CategoryChoice {
        category: Some(category),
        label: title(category),
    }))
    .collect()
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
            language.clone(),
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
    let preview = draft.preview(preferences, fallback);
    let category = preview.category;
    let choices = category_choices(catalog, category);
    let selected = choices
        .iter()
        .find(|choice| choice.category == draft.category)
        .cloned();
    let category_value = selected.as_ref().map(|choice| choice.label.clone());
    let categories = crate::ui::interaction::describe(
        iced::widget::pick_list(choices, selected, |choice| {
            Message::DraftCategory(choice.category)
        })
        .id("add.category")
        .handle(picker_icons::handle())
        .width(Length::Fill)
        .text_size(15)
        .style(move |_, status| picker::list_style(colors, status))
        .menu_style(move |_| picker::menu_style(colors)),
        Semantic::new(
            "add.category",
            Role::ComboBox,
            catalog.dialog_add_category.as_ref(),
        )
        .public_value(category_value),
    );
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
        radiance_desktop::i18n::render(
            catalog.dialog_add_queue_count.as_ref(),
            &[("count", &summary.valid.to_string())],
        )
    } else if draft.schedule.is_some() {
        catalog.dialog_add_schedule.to_string()
    } else {
        catalog.dialog_add_start_download.to_string()
    };
    let submit = if short {
        button(
            text(submit_label.clone())
                .size(14)
                .line_height(Pixels(18.0)),
        )
        .padding([5, 8])
        .style(move |_, status| control_style(colors, status, false))
    } else if batch.is_some() {
        button(container(text(submit_label.clone()).size(15)).center_y(Length::Fill))
            .padding([0, 12])
            .width(Length::Shrink)
            .height(ACTION_HEIGHT)
            .style(move |_, status| control_style(colors, status, false))
    } else {
        dialog_button(
            if draft.schedule.is_some() {
                catalog.dialog_add_schedule.clone()
            } else {
                catalog.dialog_add_start_download.clone()
            },
            colors,
        )
    };
    let submit = control(
        submit,
        submit_message.clone(),
        Semantic::new("add.submit", Role::Button, submit_label),
        colors,
    );
    let cancel = if short {
        button(
            text(catalog.close.clone())
                .size(14)
                .line_height(Pixels(18.0)),
        )
        .padding([5, 8])
        .style(move |_, status| control_style(colors, status, false))
    } else {
        dialog_button(catalog.close.clone(), colors)
    };
    let cancel = control(
        cancel,
        Some(Message::CloseAdd),
        Semantic::new("add.cancel", Role::Button, catalog.close.as_ref()),
        colors,
    );
    let hint = if batch.is_some() {
        if destination
            .as_ref()
            .is_some_and(|choice| choice.is_folder())
        {
            catalog.dialog_add_batch_folder_hint.clone()
        } else {
            catalog.dialog_add_batch_folder_required.clone()
        }
    } else {
        match destination.as_ref() {
            Some(choice) if choice.is_folder() => catalog.automatic_filename.clone(),
            Some(_) => catalog.dialog_add_explicit_filename_hint.clone(),
            None if draft.destination.is_empty() => catalog.browse_download_hint.clone(),
            None => catalog.valid_destination.clone(),
        }
    };
    let name = destination
        .and_then(|choice| choice.explicit_file())
        .and_then(std::path::Path::file_name)
        .map_or_else(
            || catalog.dialog_add_automatic_file_name.to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
    let description = super::described_input(
        flat_input(catalog.description.as_ref(), &draft.description, colors)
            .on_input(Message::DescriptionChanged)
            .on_submit_maybe(field_submit.clone()),
        "add-download-description",
        catalog.description.as_ref(),
        &draft.description,
        catalog,
        colors,
    );
    let description = if draft.valid_description() {
        description
    } else {
        column![
            description,
            text(catalog.dialog_add_description_too_long.clone())
                .size(13)
                .color(color(colors.error)),
        ]
        .spacing(3)
        .into()
    };
    let destination_input = marquee::destination_input(
        catalog.destination.as_ref(),
        &draft.destination,
        field_submit.clone(),
        &language,
        colors,
    );
    let browse = control(
        dialog_button(catalog.browse_folder.clone(), colors),
        Some(Message::BrowseDestination),
        Semantic::new(
            "add.destination.browse",
            Role::Button,
            catalog.browse_folder.as_ref(),
        ),
        colors,
    );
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
            (_, Some(Diagnostic::HttpStatus(429))) => catalog.dialog_add_rate_limited.to_string(),
            (_, Some(Diagnostic::HttpStatus(code))) => radiance_desktop::i18n::render(
                catalog.dialog_add_http_status.as_ref(),
                &[("code", &code.to_string())],
            ),
            (_, Some(Diagnostic::QuotaReached)) => catalog.dialog_add_quota_reached.to_string(),
            (_, Some(Diagnostic::BrowserStorage(issue))) => issue.label(catalog).to_owned(),
            (_, Some(Diagnostic::LocalState)) => catalog.dialog_add_local_state_error.to_string(),
            (Failure::DestinationExists, _) => catalog.dialog_add_destination_exists.to_string(),
            (Failure::Storage, _) => catalog.dialog_add_storage_error.to_string(),
            (Failure::TransientNetwork, _) => catalog.dialog_add_network_error.to_string(),
            _ => catalog.dialog_add_invalid_download.to_string(),
        }
    });
    let url = super::described_input(
        flat_input(catalog.url.as_ref(), &draft.url, colors)
            .on_input(Message::UrlChanged)
            .on_submit_maybe(field_submit.clone()),
        URL_FIELD,
        catalog.url.as_ref(),
        &draft.url,
        catalog,
        colors,
    );
    let url_field = if let Some((content, summary)) = &batch {
        let mut counts = radiance_desktop::i18n::render(
            catalog.dialog_add_batch_counts.as_ref(),
            &[
                ("valid", &summary.valid.to_string()),
                ("invalid", &summary.invalid.to_string()),
                ("duplicates", &summary.duplicates.to_string()),
            ],
        );
        if summary.limited > 0 {
            counts.push_str(&radiance_desktop::i18n::render(
                catalog.dialog_add_batch_limit.as_ref(),
                &[("count", &summary.limited.to_string())],
            ));
        }
        let add = control(
            button(text(catalog.dialog_add_add.clone()).size(14))
                .padding([6, 8])
                .style(move |_, status| control_style(colors, status, false)),
            (!content.trim().is_empty()).then_some(Message::BatchAddLink),
            Semantic::new(
                "add.batch.add-link",
                Role::Button,
                catalog.dialog_add_add.as_ref(),
            ),
            colors,
        );
        let paste = control(
            button(text(catalog.dialog_add_paste.clone()).size(14))
                .padding([6, 8])
                .style(move |_, status| control_style(colors, status, false)),
            Some(Message::BatchPaste),
            Semantic::new(
                "add.batch.paste",
                Role::Button,
                catalog.dialog_add_paste.as_ref(),
            ),
            colors,
        );
        let draft_field = flat_input(
            catalog.dialog_add_paste_or_type_links.as_ref(),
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
                crate::ui::interaction::describe(
                    super::text_context::batch_link_context(draft_field, content, catalog, colors),
                    Semantic::new(
                        BATCH_LINK_FIELD,
                        Role::TextInput,
                        catalog.dialog_add_paste_or_type_links.as_ref()
                    ),
                ),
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
                    .map(|(id, url)| (id, batch_link_row(id, url, &language, colors))),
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
        catalog.dialog_add_checking_the_download.to_string()
    } else if draft.direct_busy {
        catalog.dialog_add_single_attempt_busy.to_string()
    } else if draft.native_size().is_some() && initial_error.is_none() {
        catalog.dialog_add_native_transfer_hint.to_string()
    } else if draft.single_attempt && initial_error.is_none() {
        catalog.dialog_add_single_attempt_hint.to_string()
    } else {
        initial_error.clone().unwrap_or_default()
    };
    let status_color = if !checking && (initial_error.is_some() || draft.direct_busy) {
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
    let title = if batch.is_some() {
        catalog.dialog_add_batch_downloads.clone()
    } else if short && !draft.is_browser_offer() {
        catalog.dialog_add_add_url.clone()
    } else {
        catalog.dialog_add_download_information.clone()
    };
    let form = column![
        text(title.clone())
            .font(HEADING)
            .size(if short { 20 } else { 28 })
            .line_height(Pixels(if short { 24.0 } else { 34.0 })),
        hatched_rule(colors),
        draft.batch_available().then(|| add_checkbox(
            "add.batch.toggle",
            catalog.dialog_add_add_multiple_links.clone(),
            batch.is_some(),
            Message::ToggleBatch,
            colors,
        )),
        (!draft.is_browser_offer()).then(|| form_field(
            if batch.is_some() {
                catalog.dialog_add_links.clone()
            } else {
                catalog.dialog_add_url.clone()
            },
            url_field,
            colors,
            compact
        )),
        if draft.direct_locked {
            Some(Element::from(
                text(if draft.native_size().is_some() {
                    catalog.dialog_add_native_transfer.clone()
                } else {
                    catalog.dialog_add_single_attempt.clone()
                })
                .size(13)
                .color(color(colors.muted)),
            ))
        } else if draft.direct_available
            && !draft.is_browser_offer()
            && draft.batch.is_none()
            && draft.schedule.is_none()
        {
            Some(add_checkbox(
                "add.single-attempt",
                catalog.dialog_add_single_attempt.clone(),
                draft.single_attempt,
                Message::ToggleSingleAttempt,
                colors,
            ))
        } else {
            None
        },
        batch.is_none().then_some(status_slot),
        form_field(
            catalog.dialog_add_category.clone(),
            categories,
            colors,
            compact
        ),
        form_field(
            if batch.is_some() {
                catalog.dialog_add_folder.clone()
            } else {
                catalog.dialog_add_save_as.clone()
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
                add_checkbox(
                    "add.remember-category-folder",
                    catalog
                        .dialog_add_remember_this_folder_for_the_category
                        .clone(),
                    draft.remember_category_folder,
                    Message::RememberDraftCategoryFolder,
                    colors,
                ),
            ]
            .spacing(2)
        ]
        .spacing(9),
        form_field(
            catalog.dialog_add_description.clone(),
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
                text(
                    draft
                        .native_size()
                        .map(|size| language.format_byte_size(size, preferences.units))
                        .unwrap_or_else(|| catalog.dialog_add_size_hint.to_string())
                )
                .size(13)
                .color(color(colors.muted)),
            ]
            .spacing(3)
        ]
        .spacing(8)
        .align_y(Alignment::Center)),
        if draft.schedule_available && !draft.single_attempt {
            Some(add_checkbox(
                "add.schedule.toggle",
                catalog.dialog_add_schedule_download.clone(),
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
            .map(|form| schedule::selected(form, &language, colors)),
        (draft.is_browser_offer() && draft.schedule.is_some()).then(|| text(
            catalog.dialog_add_schedule_session_warning.clone()
        )
        .size(13)
        .color(color(colors.muted))),
        draft.schedule_issue.map(|issue| {
            use crate::app::ScheduledIssue;
            text(match issue {
                ScheduledIssue::InvalidTime => catalog.dialog_add_schedule_invalid_time.clone(),
                ScheduledIssue::Storage => catalog.dialog_add_schedule_storage_error.clone(),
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
            ("dialog.add", title.as_ref()),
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
        modal_with_footer(form, actions, colors, 650, ("dialog.add", title.as_ref()))
    } else {
        modal_with_width(
            column![form, actions].spacing(10).into(),
            colors,
            650,
            ("dialog.add", title.as_ref()),
        )
    }
}

fn add_checkbox(
    id: &'static str,
    label: std::borrow::Cow<'static, str>,
    checked: bool,
    action: Message,
    colors: Colors,
) -> Element<'static, Message> {
    control(
        checkbox(label.clone(), checked, action.clone(), colors),
        Some(action),
        Semantic::new(id, Role::CheckBox, label.as_ref()).checked(checked),
        colors,
    )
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
    language: &Language,
    colors: Colors,
) -> Element<'static, Message> {
    use iced::widget::{Tooltip, tooltip};
    let remove = language.catalog().dialog_add_remove_link.clone();
    let remove = Tooltip::new(
        control(
            button(container(text("×").size(16)).center(Length::Fill))
                .width(26)
                .height(26)
                .padding(0)
                .style(move |_, status| control_style(colors, status, false)),
            Some(Message::RemoveBatchLink(id)),
            Semantic::new(
                format!("add.batch.remove-link.{id}"),
                Role::Button,
                remove.as_ref(),
            ),
            colors,
        ),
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
    label: impl Into<std::borrow::Cow<'static, str>>,
    input: Element<'a, Message>,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let label = text(label.into())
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

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::i18n::{LanguageId, LocaleResource};

    #[test]
    fn add_download_uses_localized_categories_without_changing_classification() {
        let mut preferences = Preferences::default();
        let rule = preferences.rule_mut(Category::Archive);
        rule.name = "Legacy category name".into();
        rule.extensions = "fixturepack".into();
        let mut draft = Draft::default();
        draft.url = "https://example.test/sample.fixturepack".into();
        let automatic = draft.preview(&preferences, None).category;
        assert_eq!(automatic, Category::Archive);

        let custom = Language::custom(
            LocaleResource::parse_custom(
                LanguageId::parse("fixture").unwrap(),
                r#"categories = ["All", "Packages", "Documents", "Music", "Programs", "Video", "Other"]"#,
            ).unwrap(),
        );

        for language in [Language::Spanish, Language::English, custom] {
            let catalog = language.catalog();
            let choices = category_choices(catalog, automatic);
            assert_eq!(choices.len(), Category::ALL.len() + 1);
            assert_eq!(choices[0].category, None);
            assert_eq!(
                choices[0].label,
                format!(
                    "{} · {}",
                    catalog.dialog_add_automatic,
                    catalog.categories[automatic.index() + 1]
                ),
            );
            for (category, choice) in Category::ALL.into_iter().zip(&choices[1..]) {
                assert_eq!(choice.category, Some(category));
                assert_eq!(choice.label, catalog.categories[category.index() + 1]);
                assert!(!choice.label.contains("Legacy category name"));
            }
        }
    }
}
