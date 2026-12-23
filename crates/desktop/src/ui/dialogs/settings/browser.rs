//! Named browser profiles, default selection, and an inline profile editor.

use super::{
    Editor,
    controls::{heading, item, label},
};
use crate::{
    app::Message,
    color,
    ui::{
        components::hatched_rule,
        dialogs::{dialog_button, flat_input, picker_icons},
        style::control_border,
    },
};
use iced::{
    Alignment, Element, Length,
    widget::{column, container, pick_list, row, text},
};
use radiance_browser::{ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode};
use radiance_desktop::{i18n::Catalog, theme::Colors};
use std::fmt;

#[derive(Clone, Debug)]
pub enum ProfileAction {
    New,
    Edit(u64),
    Name(String),
    Mode(ProfileMode),
    Color(ProfileColor),
    Save,
    Cancel,
    Default(Option<u64>),
    Delete(u64),
    ConfirmDelete(u64),
    CancelDelete,
}

pub(crate) const PROFILE_EDITOR: &str = "radiance.browser-profile.editor";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileFeedback {
    WriteFailed,
    Changed,
    RemovedDraft,
}

#[derive(Clone, Default)]
pub(crate) struct BrowserEditor {
    pub(crate) catalog: Option<ProfileCatalog>,
    pub(crate) draft: Option<(Option<u64>, ProfileDraft)>,
    pub(crate) pending_delete: Option<u64>,
    pub(crate) feedback: Option<ProfileFeedback>,
    pub(crate) busy: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct DefaultChoice {
    id: Option<u64>,
    label: String,
}

impl fmt::Display for DefaultChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

pub(super) fn browser<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let state = &editor.browser_profiles;
    let action = Message::SettingsBrowserProfile;
    let message = |value| {
        text(value)
            .size(13)
            .line_height(iced::Pixels(19.0))
            .color(color(colors.muted))
    };
    if state.busy {
        return column![
            heading(catalog.browser_profiles),
            message(catalog.browser_profile_deleting)
        ]
        .spacing(8)
        .into();
    }
    let feedback = || {
        state.feedback.map(|status| {
            text(match status {
                ProfileFeedback::WriteFailed => catalog.browser_profile_error,
                ProfileFeedback::Changed => catalog.browser_profile_changed,
                ProfileFeedback::RemovedDraft => catalog.browser_profile_removed_draft,
            })
            .size(13)
            .color(color(colors.error))
        })
    };
    let Some(profiles) = state.catalog.as_ref() else {
        return column![
            heading(catalog.browser_profiles),
            message(catalog.browser_profiles_unavailable)
        ]
        .spacing(8)
        .into();
    };

    let mut choices = vec![DefaultChoice {
        id: None,
        label: catalog.browser_no_profile.to_owned(),
    }];
    choices.extend(profiles.profiles().iter().map(|profile| DefaultChoice {
        id: Some(profile.id()),
        label: profile.name().to_owned(),
    }));
    let selected = choices
        .iter()
        .find(|choice| choice.id == profiles.default_id())
        .cloned();
    let default_selection = pick_list(choices, selected, |choice| {
        Message::SettingsBrowserProfile(ProfileAction::Default(choice.id))
    })
    .width(Length::Fill)
    .text_size(14)
    .text_line_height(iced::Pixels(18.0))
    .padding([7, 8])
    .handle(picker_icons::handle())
    .style(move |_, status| profile_select_style(colors, status))
    .menu_style(move |_| profile_menu_style(colors));
    let mut content = column![
        heading(catalog.browser_profiles),
        message(catalog.browser_profiles_hint),
        hatched_rule(colors),
        label(catalog.browser_default_profile),
        default_selection,
        hatched_rule(colors),
    ]
    .spacing(8)
    .width(Length::Fill);

    if state.draft.is_none() && state.pending_delete.is_none() {
        content = content.extend(feedback().map(Into::into));
    }
    for profile in profiles.profiles() {
        let id = profile.id();
        let title = row![
            text("●").size(17).color(color(profile.color().rgb())),
            text(profile.name())
                .size(18)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let mode = match profile.mode() {
            ProfileMode::Ephemeral => catalog.browser_ephemeral,
            ProfileMode::Persistent => catalog.browser_persistent,
        };
        let summary = column![title, message(mode)].spacing(3).width(Length::Fill);
        let mut profile_row = column![].spacing(5).width(Length::Fill);
        if state.pending_delete == Some(id) {
            profile_row = profile_row
                .push(summary)
                .push(message(catalog.browser_delete_hint))
                .extend(feedback().map(Into::into))
                .push(
                    row![
                        item(
                            catalog.close,
                            false,
                            action(ProfileAction::CancelDelete),
                            colors
                        ),
                        item(
                            catalog.browser_delete_profile,
                            false,
                            action(ProfileAction::ConfirmDelete(id)),
                            colors
                        ),
                    ]
                    .spacing(4)
                    .wrap(),
                );
        } else {
            profile_row = profile_row.push(
                row![
                    summary,
                    item(
                        catalog.browser_edit_profile,
                        false,
                        action(ProfileAction::Edit(id)),
                        colors
                    ),
                    item(
                        catalog.browser_delete_profile,
                        false,
                        action(ProfileAction::Delete(id)),
                        colors
                    ),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .wrap(),
            );
        }
        content = content.push(container(profile_row).padding(7).width(Length::Fill).style(
            move |_| iced::widget::container::Style {
                border: crate::ui::style::control_border(color(colors.rule), 1.0),
                snap: true,
                ..iced::widget::container::Style::default()
            },
        ));
    }

    if let Some((id, draft)) = &state.draft {
        let name = super::super::editable_text(
            flat_input(catalog.browser_profile_name, &draft.name, colors)
                .on_input(|name| Message::SettingsBrowserProfile(ProfileAction::Name(name))),
            &draft.name,
            super::super::menu_language(catalog),
            colors,
        );
        let modes = row(ProfileMode::ALL.into_iter().map(|mode| {
            item(
                match mode {
                    ProfileMode::Ephemeral => catalog.browser_ephemeral,
                    ProfileMode::Persistent => catalog.browser_persistent,
                },
                draft.mode == mode,
                action(ProfileAction::Mode(mode)),
                colors,
            )
            .into()
        }))
        .spacing(5)
        .wrap();
        let color_options = row(ProfileColor::ALL
            .into_iter()
            .zip(catalog.browser_profile_colors)
            .map(|(value, name)| {
                let selected = draft.color == value;
                let button = iced::widget::button(
                    row![
                        text("●").color(color(value.rgb())).size(14),
                        text(name).size(13)
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([5, 7])
                .style(move |_, state| profile_color_style(colors, state, selected))
                .on_press(action(ProfileAction::Color(value)));
                button.into()
            }))
        .spacing(4)
        .wrap();
        let save = dialog_button(catalog.browser_save_profile, colors).on_press_maybe(
            profiles
                .valid_draft(*id, draft)
                .then_some(action(ProfileAction::Save)),
        );
        let mut form = column![
            hatched_rule(colors),
            text(catalog.browser_profile_name)
                .size(14)
                .line_height(iced::Pixels(20.0))
        ]
        .spacing(8)
        .width(Length::Fill)
        .push(name)
        .push(
            text(catalog.browser_profile_mode)
                .size(14)
                .line_height(iced::Pixels(20.0)),
        )
        .push(modes)
        .push(message(match draft.mode {
            ProfileMode::Ephemeral => catalog.browser_ephemeral_hint,
            ProfileMode::Persistent => catalog.browser_persistent_hint,
        }))
        .push(
            text(catalog.browser_profile_color)
                .size(14)
                .line_height(iced::Pixels(20.0)),
        )
        .push(color_options)
        .push(
            row![
                dialog_button(catalog.close, colors).on_press(action(ProfileAction::Cancel)),
                save
            ]
            .spacing(5)
            .wrap(),
        );
        form = form.extend(feedback().map(Into::into));
        if !draft.name.trim().is_empty() && !profiles.valid_draft(*id, draft) {
            form = form.push(
                text(catalog.browser_invalid_profile)
                    .size(13)
                    .color(color(colors.error)),
            );
        }
        content = content.push(container(form).id(PROFILE_EDITOR));
    } else {
        let add: Element<'static, Message> = dialog_button(catalog.browser_add_profile, colors)
            .on_press(action(ProfileAction::New))
            .into();
        content = content.push(add);
    }
    content.into()
}

fn profile_color_style(
    colors: Colors,
    status: iced::widget::button::Status,
    selected: bool,
) -> iced::widget::button::Style {
    let mut style = crate::ui::views::control_style(colors, status, false);
    style.border = control_border(
        if selected {
            color(colors.bar)
        } else {
            iced::Color::TRANSPARENT
        },
        1.0,
    );
    style
}

fn profile_select_style(colors: Colors, status: pick_list::Status) -> pick_list::Style {
    let (ink, border) = match status {
        pick_list::Status::Active => (colors.action, colors.rule),
        pick_list::Status::Hovered => (colors.action_hover, colors.rule),
        pick_list::Status::Opened { is_hovered } => (
            if is_hovered {
                colors.action_hover
            } else {
                colors.action
            },
            colors.bar,
        ),
    };
    pick_list::Style {
        text_color: color(ink),
        placeholder_color: color(colors.muted),
        handle_color: color(ink),
        background: color(colors.panel).into(),
        border: control_border(color(border), 1.0),
    }
}

fn profile_menu_style(colors: Colors) -> iced::overlay::menu::Style {
    let mut style = super::super::picker::menu_style(colors);
    style.text_color = color(colors.action);
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::theme::Appearance;

    #[test]
    fn color_selection_is_an_outline_without_a_fill() {
        use iced::widget::button::Status;
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            for status in [
                Status::Active,
                Status::Hovered,
                Status::Pressed,
                Status::Disabled,
            ] {
                let normal = profile_color_style(colors, status, false);
                let selected = profile_color_style(colors, status, true);
                assert_eq!(normal.background, None);
                assert_eq!(selected.background, None);
                assert_eq!(selected.text_color, normal.text_color);
                assert_eq!(selected.border, control_border(color(colors.bar), 1.0));
                assert_eq!(normal.border, control_border(iced::Color::TRANSPARENT, 1.0));
            }
        }
    }

    #[test]
    fn profile_selector_follows_the_application_palette() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            let active = profile_select_style(colors, pick_list::Status::Active);
            assert_eq!(active.background, color(colors.panel).into());
            assert_eq!(active.text_color, color(colors.action));
            assert_eq!(active.handle_color, color(colors.action));
            assert_eq!(active.border, control_border(color(colors.rule), 1.0));
            let hovered = profile_select_style(colors, pick_list::Status::Hovered);
            assert_eq!(hovered.text_color, color(colors.action_hover));
            assert_eq!(hovered.background, active.background);
            let opened =
                profile_select_style(colors, pick_list::Status::Opened { is_hovered: false });
            assert_eq!(opened.border, control_border(color(colors.bar), 1.0));
            let menu = profile_menu_style(colors);
            assert_eq!(menu.border, control_border(color(colors.rule), 1.0));
            assert_eq!(menu.background, color(colors.background).into());
            assert_eq!(menu.text_color, color(colors.action));
            assert_eq!(menu.selected_background, color(colors.selected).into());
            assert_eq!(menu.selected_text_color, color(colors.on_selected));
        }
    }
}
