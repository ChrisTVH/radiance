//! Download properties and the actions shown with them.

use super::{controls::dialog_button, marquee, modal::modal};
use crate::{
    app::{Entry, Message},
    color,
    ui::{
        components::hatched_rule,
        interaction::{Role, Semantic, control},
        views::HEADING,
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{column, container, row, text},
};
use radiance_desktop::{
    i18n::{ByteUnits, Language},
    theme::Colors,
};

pub fn properties(
    entry: &Entry,
    can_restart: bool,
    has_checkpoint: bool,
    feedback: (Option<&str>, bool, Option<&str>, bool),
    language: Language,
    units: ByteUnits,
    colors: Colors,
) -> Element<'static, Message> {
    let catalog = language.catalog();
    let values = crate::ui::views::cells(entry, &language, units);
    let mut content = column![
        text(catalog.properties.clone())
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
    ]
    .spacing(12);
    for index in [0, 1, 2, 3, 5, 6] {
        content = content.push(property(
            catalog.columns[index].clone(),
            &values[index],
            colors,
            index == 6,
        ));
    }
    if let Some(path) = &entry.path {
        content = content.push(property(
            catalog.saved_path.clone(),
            &path.to_string_lossy(),
            colors,
            false,
        ));
    }
    if let Some(partial) = &entry.retained {
        content = content.push(property(
            catalog.retained_partial.clone(),
            &partial.to_string_lossy(),
            colors,
            false,
        ));
    }
    let hint =
        match entry.transfer.state() {
            radiance_core::download::State::Failed(
                radiance_core::download::Failure::SourceUnavailable,
            ) => Some(catalog.unavailable_hint.clone()),
            radiance_core::download::State::Paused(
                radiance_core::download::PauseReason::Cancelled,
            ) if !has_checkpoint => Some(catalog.cancelled_without_checkpoint.clone()),
            _ => None,
        };
    if let Some(hint) = hint {
        content = content.push(text(hint).size(14).color(color(colors.muted)));
    }
    if let Some(feedback) = feedback.0.or(feedback.2) {
        content = content.push(
            text(feedback.to_owned())
                .size(13)
                .color(color(colors.muted)),
        );
    }
    let show_restart = entry.transfer.state()
        == radiance_core::download::State::Failed(radiance_core::download::Failure::SourceChanged);
    let title = catalog.properties.clone();
    content = content.push(properties_actions(
        language,
        colors,
        feedback.1,
        show_restart,
        can_restart,
        entry.transfer.state() == radiance_core::download::State::Completed && entry.path.is_some(),
        feedback.3,
    ));
    modal(
        content.into(),
        colors,
        ("dialog.properties", title.as_ref()),
    )
}

pub(super) fn properties_actions(
    language: Language,
    colors: Colors,
    can_copy: bool,
    show_restart: bool,
    can_restart: bool,
    show_location: bool,
    can_location: bool,
) -> Element<'static, Message> {
    let catalog = language.catalog();
    let mut buttons = row![
        control(
            dialog_button(catalog.dialog_properties_view_progress.clone(), colors),
            Some(Message::ShowProgress),
            Semantic::new(
                "properties.progress",
                Role::Button,
                catalog.dialog_properties_view_progress.as_ref()
            ),
            colors
        ),
        control(
            dialog_button(catalog.copy_original_link.clone(), colors),
            can_copy.then_some(Message::CopyOriginalLink),
            Semantic::new(
                "properties.copy-source",
                Role::Button,
                catalog.copy_original_link.as_ref()
            ),
            colors
        ),
    ];
    if show_location {
        buttons = buttons.push(control(
            dialog_button(catalog.open_download_location.clone(), colors),
            can_location.then_some(Message::OpenDownloadLocation),
            Semantic::new(
                "properties.location",
                Role::Button,
                catalog.open_download_location.as_ref(),
            ),
            colors,
        ));
    }
    if show_restart {
        buttons = buttons.push(control(
            dialog_button(catalog.restart.clone(), colors),
            can_restart.then_some(Message::RestartChanged),
            Semantic::new("properties.restart", Role::Button, catalog.restart.as_ref()),
            colors,
        ));
    }
    buttons
        .push(control(
            dialog_button(catalog.dismiss.clone(), colors),
            Some(Message::CloseAdd),
            Semantic::new("properties.close", Role::Button, catalog.dismiss.as_ref()),
            colors,
        ))
        .spacing(5)
        .width(Length::Fill)
        .wrap()
        .align_x(Alignment::End)
        .into()
}

fn property(
    label: std::borrow::Cow<'static, str>,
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
