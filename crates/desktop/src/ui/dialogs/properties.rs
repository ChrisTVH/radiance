//! Download properties and the actions shown with them.

use super::{controls::dialog_button, marquee, modal::modal};
use crate::{
    app::{Entry, Message},
    color,
    ui::{components::hatched_rule, views::HEADING},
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

pub(super) fn properties_actions(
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
