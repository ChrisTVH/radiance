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
        interaction::{Role, Semantic, control, describe},
        style::{control_border, panel_pick_list, panel_pick_menu},
    },
};
use iced::{
    Alignment, Element, Length,
    widget::{Space, column, container, pick_list, row, text},
};
use radiance_browser::{ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};
use std::fmt;

#[cfg(all(feature = "browser", feature = "browser-gpu", target_os = "linux"))]
pub(super) mod gpu;
#[cfg(all(feature = "browser", target_os = "linux"))]
mod security;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub use security::Action as BrowserSecurityAction;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) use security::State as BrowserSecurityState;
#[cfg(all(feature = "browser", target_os = "linux"))]
mod shortcuts;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub use shortcuts::ShortcutEdit;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) use shortcuts::ShortcutEditor;
#[cfg(all(test, feature = "browser", target_os = "linux"))]
pub(super) use shortcuts::{SHORTCUT_SECTION, field_id as shortcut_field_id};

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
    ShowUploads(u64),
    CloseUploads,
    AskClearUploads(u64),
    ConfirmClearUploads(u64),
    CancelClearUploads,
}

pub(crate) const PROFILE_SECTION: &str = "radiance.browser-profile.section";
pub(crate) const PROFILE_EDITOR: &str = "radiance.browser-profile.editor";
pub(crate) const PROFILE_DEFAULT_SELECTOR: &str = "radiance.browser-profile.default";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileFeedback {
    WriteFailed(crate::runtime::browser_issue::BrowserIssue),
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
    pub(crate) writing: bool,
    pub(crate) upload_history: Option<(
        u64,
        Result<Vec<radiance_browser::UploadSelection>, crate::runtime::browser_issue::BrowserIssue>,
    )>,
    pub(crate) upload_clear_confirm: bool,
    /// Only the editor that initiated a pending read/clear may disclose its result.
    pub(crate) upload_request: Option<(u64, u64)>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) security: BrowserSecurityState,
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
    catalog: &Catalog,
    colors: Colors,
    width: f32,
) -> Element<'a, Message> {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    {
        if editor.page == super::Page::BrowserProfiles
            || editor.page == super::Page::BrowserShortcuts
        {
            if !editor.values.browser_enabled {
                return text(catalog.browser_disabled_hint.clone())
                    .size(14)
                    .color(color(colors.muted))
                    .into();
            }
            return if editor.page == super::Page::BrowserProfiles {
                container(browser_profiles(editor, catalog, colors))
                    .id(PROFILE_SECTION)
                    .into()
            } else {
                shortcuts::view(editor, catalog, colors, width)
            };
        }

        let enabled = editor.values.browser_enabled;
        let action = Message::SettingsBrowserEnabled(!enabled);
        let toggle = control(
            super::super::checkbox(
                catalog.browser_enabled.clone(),
                enabled,
                action.clone(),
                colors,
            ),
            Some(action),
            Semantic::new(
                "settings.browser.enabled",
                Role::CheckBox,
                catalog.browser_enabled.as_ref(),
            )
            .checked(enabled),
            colors,
        );
        let mut options = column![
            toggle,
            text(catalog.browser_host_hint.clone())
                .size(13)
                .line_height(iced::Pixels(19.0))
                .color(color(colors.muted)),
            hatched_rule(colors)
        ]
        .spacing(8);
        if enabled {
            options = options
                .push(search_engine(editor, catalog, colors))
                .push(hatched_rule(colors))
                .push(memory_saver(editor, catalog, colors));
            #[cfg(feature = "browser-gpu")]
            {
                let action = Message::SettingsPage(super::Page::Performance);
                options = options.push(hatched_rule(colors)).push(control(
                    item(
                        catalog.ui_settings_open_performance.clone(),
                        false,
                        action.clone(),
                        colors,
                    ),
                    Some(action),
                    Semantic::new(
                        "settings.browser.gpu-link",
                        Role::Button,
                        catalog.ui_settings_open_performance.as_ref(),
                    ),
                    colors,
                ));
            }
        } else {
            options = options.push(
                text(catalog.browser_disabled_hint.clone())
                    .size(13)
                    .line_height(iced::Pixels(19.0))
                    .color(color(colors.muted)),
            );
        }
        options.into()
    }
    #[cfg(not(all(feature = "browser", target_os = "linux")))]
    {
        let _ = width;
        container(browser_profiles(editor, catalog, colors))
            .id(PROFILE_SECTION)
            .into()
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
fn search_engine(editor: &Editor, catalog: &Catalog, colors: Colors) -> Element<'static, Message> {
    use radiance_browser::SearchEngine;

    let mut choices = row![].spacing(5);
    for engine in SearchEngine::ALL {
        let selected = engine == editor.values.browser_search_engine;
        let action = Message::SettingsBrowserSearchEngine(engine);
        choices = choices.push(control(
            item(engine.name(), selected, action.clone(), colors),
            Some(action),
            Semantic::new(
                format!("settings.browser.search-engine.{}", engine.id()),
                Role::RadioButton,
                engine.name(),
            )
            .checked(selected),
            colors,
        ));
    }
    column![
        heading(catalog.browser_search_engine.clone()),
        text(catalog.browser_search_engine_hint.clone())
            .size(13)
            .line_height(iced::Pixels(19.0))
            .color(color(colors.muted)),
        choices.wrap()
    ]
    .spacing(8)
    .into()
}

#[cfg(all(feature = "browser", target_os = "linux"))]
fn memory_saver(editor: &Editor, catalog: &Catalog, colors: Colors) -> Element<'static, Message> {
    use crate::profile::preferences::BrowserMemoryMode;

    let enabled = editor.values.browser_memory_saver;
    let mut controls = column![
        control(
            super::super::checkbox(
                catalog.browser_memory_saver.clone(),
                enabled,
                Message::SettingsBrowserMemorySaver(!enabled),
                colors
            ),
            Some(Message::SettingsBrowserMemorySaver(!enabled)),
            Semantic::new(
                "settings.browser.memory.enabled",
                Role::CheckBox,
                catalog.browser_memory_saver.as_ref()
            )
            .checked(enabled),
            colors,
        ),
        text(catalog.browser_memory_saver_hint.clone())
            .size(13)
            .line_height(iced::Pixels(19.0))
            .color(color(colors.muted)),
    ]
    .spacing(8);
    if enabled {
        let mut modes = row![].spacing(5);
        for (mode, name) in [
            (
                BrowserMemoryMode::Moderate,
                catalog.browser_memory_moderate.clone(),
            ),
            (
                BrowserMemoryMode::Balanced,
                catalog.browser_memory_balanced.clone(),
            ),
            (
                BrowserMemoryMode::Maximum,
                catalog.browser_memory_maximum.clone(),
            ),
        ] {
            let action = Message::SettingsBrowserMemoryMode(mode);
            let selected = mode == editor.values.browser_memory_mode;
            modes = modes.push(control(
                item(name.clone(), selected, action.clone(), colors),
                Some(action),
                Semantic::new(
                    format!("settings.browser.memory.{mode:?}"),
                    Role::RadioButton,
                    name.as_ref(),
                )
                .checked(selected),
                colors,
            ));
        }
        controls = controls.push(modes.wrap());
    }
    controls.into()
}

fn browser_profiles<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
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
            heading(catalog.browser_profiles.clone()),
            message(if state.writing {
                catalog.pending.clone()
            } else {
                catalog.browser_profile_deleting.clone()
            })
        ]
        .spacing(8)
        .into();
    }
    #[cfg(all(feature = "browser", target_os = "linux"))]
    if state.security.busy {
        // A retained catalog is not authorization to edit while its refresh
        // or encrypted-storage check is pending.
        return column![
            heading(catalog.browser_profiles.clone()),
            message(catalog.browser_security_working.clone())
        ]
        .spacing(8)
        .into();
    }
    let feedback = || {
        state.feedback.map(|status| {
            text(match status {
                ProfileFeedback::WriteFailed(issue) => issue.label(catalog).to_owned().into(),
                ProfileFeedback::Changed => catalog.browser_profile_changed.clone(),
                ProfileFeedback::RemovedDraft => catalog.browser_profile_removed_draft.clone(),
            })
            .size(13)
            .color(color(colors.error))
        })
    };
    let Some(profiles) = state.catalog.as_ref() else {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        return column![
            heading(catalog.browser_profiles.clone()),
            message(catalog.browser_profiles_unavailable.clone()),
            hatched_rule(colors),
            security::view(&state.security, catalog, colors)
        ]
        .spacing(8)
        .into();
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        return column![
            heading(catalog.browser_profiles.clone()),
            message(catalog.browser_profiles_unavailable.clone())
        ]
        .spacing(8)
        .into();
    };

    let mut choices = vec![DefaultChoice {
        id: None,
        label: catalog.browser_no_profile.to_string(),
    }];
    choices.extend(profiles.profiles().iter().map(|profile| DefaultChoice {
        id: Some(profile.id()),
        label: profile.name().to_owned(),
    }));
    let selected = choices
        .iter()
        .find(|choice| choice.id == profiles.default_id())
        .cloned();
    let public_value = profiles
        .default_id()
        .is_none()
        .then(|| catalog.browser_no_profile.to_string());
    let default_selection = describe(
        pick_list(choices, selected, |choice| {
            Message::SettingsBrowserProfile(ProfileAction::Default(choice.id))
        })
        .id(PROFILE_DEFAULT_SELECTOR)
        .width(Length::Fill)
        .text_size(14)
        .text_line_height(iced::Pixels(18.0))
        .padding([7, 8])
        .handle(picker_icons::handle())
        .style(move |_, status| panel_pick_list(colors, status))
        .menu_style(move |_| panel_pick_menu(colors)),
        Semantic::new(
            PROFILE_DEFAULT_SELECTOR,
            Role::ComboBox,
            catalog.browser_default_profile.as_ref(),
        )
        .public_value(public_value),
    );
    let mut content = column![
        heading(catalog.browser_profiles.clone()),
        message(catalog.browser_profiles_hint.clone()),
        hatched_rule(colors),
        label(catalog.browser_default_profile.clone()),
        container(default_selection)
            .width(Length::Fill)
            .id(PROFILE_DEFAULT_SELECTOR),
        hatched_rule(colors),
    ]
    .spacing(8)
    .width(Length::Fill);

    if state.draft.is_none() && state.pending_delete.is_none() {
        content = content.extend(feedback().map(Into::into));
    }
    for (index, profile) in profiles.profiles().iter().enumerate() {
        let id = profile.id();
        let profile_action = |key, label: LocalizedText, message: ProfileAction| {
            // Identify by the profile's opaque numeric ID; announce a
            // localized action and visual ordinal, never a private profile name.
            let message = action(message);
            control(
                item(label.clone(), false, message.clone(), colors),
                Some(message),
                Semantic::new(
                    format!("settings.browser.profile.{id}.{key}"),
                    Role::Button,
                    format!("{} ({})", label.as_ref(), index + 1),
                ),
                colors,
            )
        };
        let title = row![
            profile_swatch(profile.color(), 8),
            text(profile.name())
                .size(18)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let mode = match profile.mode() {
            ProfileMode::Ephemeral => catalog.browser_ephemeral.clone(),
            ProfileMode::Persistent => catalog.browser_persistent.clone(),
        };
        let summary = column![title, message(mode)].spacing(3).width(Length::Fill);
        let mut profile_row = column![].spacing(5).width(Length::Fill);
        if state.pending_delete == Some(id) {
            profile_row = profile_row
                .push(summary)
                .push(message(catalog.browser_delete_hint.clone()))
                .extend(feedback().map(Into::into))
                .push(
                    row![
                        profile_action(
                            "cancel-delete",
                            catalog.close.clone(),
                            ProfileAction::CancelDelete
                        ),
                        profile_action(
                            "confirm-delete",
                            catalog.browser_delete_profile.clone(),
                            ProfileAction::ConfirmDelete(id)
                        ),
                    ]
                    .spacing(4)
                    .wrap(),
                );
        } else {
            profile_row = profile_row.push(
                row![
                    summary,
                    profile_action(
                        "edit",
                        catalog.browser_edit_profile.clone(),
                        ProfileAction::Edit(id)
                    ),
                    profile_action(
                        "delete",
                        catalog.browser_delete_profile.clone(),
                        ProfileAction::Delete(id)
                    ),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .wrap(),
            );
        }
        if profile.mode() == ProfileMode::Persistent && state.pending_delete != Some(id) {
            profile_row = profile_row.push(profile_action(
                "upload-selections",
                catalog.browser_upload_history.clone(),
                ProfileAction::ShowUploads(id),
            ));
            if let Some((selected, result)) = &state.upload_history
                && *selected == id
            {
                profile_row = profile_row
                    .push(hatched_rule(colors))
                    .push(message(catalog.browser_upload_history_hint.clone()));
                match result {
                    Err(issue) => {
                        profile_row = profile_row
                            .push(message(issue.label(catalog).to_owned().into()))
                            .push(message(catalog.browser_upload_history_retry.clone()));
                    }
                    Ok(rows) if rows.is_empty() => {
                        profile_row =
                            profile_row.push(message(catalog.browser_upload_history_empty.clone()));
                    }
                    Ok(rows) => {
                        for entry in rows.iter().rev() {
                            let date = i64::try_from(entry.selected_at)
                                .ok()
                                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
                                .map(|time| time.format("%Y-%m-%d %H:%M UTC").to_string())
                                .unwrap_or_default();
                            // Visible history entries only; never include private
                            // filenames in explicit accessibility control labels.
                            profile_row = profile_row.push(
                                row![
                                    text(&entry.name)
                                        .size(14)
                                        .wrapping(text::Wrapping::WordOrGlyph)
                                        .width(Length::Fill),
                                    text(date).size(12).color(color(colors.muted)),
                                ]
                                .spacing(5)
                                .wrap(),
                            );
                        }
                        if state.upload_clear_confirm {
                            profile_row = profile_row
                                .push(message(catalog.browser_upload_history_clear_hint.clone()))
                                .push(
                                    row![
                                        profile_action(
                                            "cancel-upload-clear",
                                            catalog.close.clone(),
                                            ProfileAction::CancelClearUploads
                                        ),
                                        profile_action(
                                            "confirm-upload-clear",
                                            catalog.browser_upload_history_clear.clone(),
                                            ProfileAction::ConfirmClearUploads(id)
                                        ),
                                    ]
                                    .spacing(4)
                                    .wrap(),
                                );
                        } else {
                            profile_row = profile_row.push(profile_action(
                                "ask-upload-clear",
                                catalog.browser_upload_history_clear.clone(),
                                ProfileAction::AskClearUploads(id),
                            ));
                        }
                    }
                }
                profile_row = profile_row.push(profile_action(
                    "close-uploads",
                    catalog.close.clone(),
                    ProfileAction::CloseUploads,
                ));
            }
        }

        content = content.push(container(profile_row).padding(7).width(Length::Fill).style(
            move |_| iced::widget::container::Style {
                border: control_border(color(colors.rule), 1.0),
                snap: true,
                ..iced::widget::container::Style::default()
            },
        ));
    }

    if let Some((id, draft)) = &state.draft {
        let name = super::super::described_input(
            flat_input(catalog.browser_profile_name.as_ref(), &draft.name, colors)
                .on_input(|name| Message::SettingsBrowserProfile(ProfileAction::Name(name))),
            "settings-browser-profile-name",
            catalog.browser_profile_name.as_ref(),
            &draft.name,
            catalog,
            colors,
        );
        let modes = row(ProfileMode::ALL.into_iter().map(|mode| {
            let label = match mode {
                ProfileMode::Ephemeral => catalog.browser_ephemeral.clone(),
                ProfileMode::Persistent => catalog.browser_persistent.clone(),
            };
            let message = action(ProfileAction::Mode(mode));
            let selected = draft.mode == mode;
            control(
                item(label.clone(), selected, message.clone(), colors),
                Some(message),
                Semantic::new(
                    format!("settings.browser.profile.editor.mode.{mode:?}"),
                    Role::RadioButton,
                    label.as_ref(),
                )
                .checked(selected),
                colors,
            )
        }))
        .spacing(5)
        .wrap();
        let color_options = row(ProfileColor::ALL
            .into_iter()
            .zip(catalog.browser_profile_colors.clone())
            .map(|(value, name)| {
                let selected = draft.color == value;
                let button = iced::widget::button(profile_color_label(value, name.clone()))
                    .padding([5, 7])
                    .style(move |_, state| profile_color_style(colors, state, selected));
                control(
                    button,
                    Some(action(ProfileAction::Color(value))),
                    Semantic::new(
                        format!("settings.browser.profile.editor.color.{value:?}"),
                        Role::RadioButton,
                        name.as_ref(),
                    )
                    .checked(selected),
                    colors,
                )
            }))
        .spacing(4)
        .wrap();
        let save = control(
            dialog_button(catalog.browser_save_profile.clone(), colors),
            profiles
                .valid_draft(*id, draft)
                .then_some(action(ProfileAction::Save)),
            Semantic::new(
                "settings.browser.profile.editor.save",
                Role::Button,
                catalog.browser_save_profile.as_ref(),
            ),
            colors,
        );
        // The default selector already ends with a rule. Only add a second
        // separator when profile rows actually intervene before the editor.
        let mut form = column![].spacing(8).width(Length::Fill);
        if !profiles.profiles().is_empty() {
            form = form.push(hatched_rule(colors));
        }
        let mut form = form
            .push(
                text(catalog.browser_profile_name.clone())
                    .size(14)
                    .line_height(iced::Pixels(20.0)),
            )
            .push(name)
            .push(
                text(catalog.browser_profile_mode.clone())
                    .size(14)
                    .line_height(iced::Pixels(20.0)),
            )
            .push(modes)
            .push(message(match draft.mode {
                ProfileMode::Ephemeral => catalog.browser_ephemeral_hint.clone(),
                ProfileMode::Persistent => catalog.browser_persistent_hint.clone(),
            }))
            .push(
                text(catalog.browser_profile_color.clone())
                    .size(14)
                    .line_height(iced::Pixels(20.0)),
            )
            .push(color_options)
            .push(
                row![
                    control(
                        dialog_button(catalog.close.clone(), colors),
                        Some(action(ProfileAction::Cancel)),
                        Semantic::new(
                            "settings.browser.profile.editor.cancel",
                            Role::Button,
                            catalog.close.as_ref()
                        ),
                        colors
                    ),
                    save
                ]
                .spacing(5)
                .wrap(),
            );
        form = form.extend(feedback().map(Into::into));
        if !draft.name.trim().is_empty() && !profiles.valid_draft(*id, draft) {
            form = form.push(
                text(catalog.browser_invalid_profile.clone())
                    .size(13)
                    .color(color(colors.error)),
            );
        }
        content = content.push(container(form).id(PROFILE_EDITOR));
    } else {
        let add = control(
            dialog_button(catalog.browser_add_profile.clone(), colors),
            Some(action(ProfileAction::New)),
            Semantic::new(
                "settings.browser.profile.new",
                Role::Button,
                catalog.browser_add_profile.as_ref(),
            ),
            colors,
        );
        content = content.push(add);
    }
    content.into()
}

// A geometric circle has no font baseline or bearing to shift it vertically.
fn profile_swatch(value: ProfileColor, diameter: u16) -> Element<'static, Message> {
    container(Space::new())
        .width(u32::from(diameter))
        .height(u32::from(diameter))
        .style(move |_| container::Style {
            background: Some(color(value.rgb()).into()),
            border: iced::Border {
                radius: (f32::from(diameter) / 2.0).into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

fn profile_color_label(
    value: ProfileColor,
    name: impl Into<LocalizedText>,
) -> Element<'static, Message> {
    row![
        profile_swatch(value, 6),
        text(name.into()).size(13).line_height(iced::Pixels(17.0)),
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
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

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::theme::Appearance;

    #[cfg(all(feature = "browser", target_os = "linux"))]
    #[test]
    fn pending_catalog_hides_profile_controls_even_with_cached_data() {
        use crate::{
            graphics::Backend,
            profile::{formats::Category, preferences::Preferences},
        };
        use radiance_desktop::i18n::Language;

        let mut editor = Editor::new(Preferences::default(), Backend::Software, Category::Other);
        editor.browser_profiles.catalog = Some(ProfileCatalog::default());
        editor.browser_profiles.security.busy = true;
        let language = Language::English;
        let catalog = language.catalog();
        let colors = *Appearance::Dark.colors();
        let count = |editor: &Editor| {
            browser_profiles(editor, catalog, colors)
                .as_widget()
                .children()
                .len()
        };
        assert_eq!(count(&editor), 2); // heading and noninteractive status
        editor.browser_profiles.security.busy = false;
        assert!(count(&editor) > 2); // the actual catalog is now editable
        editor.browser_profiles.busy = true;
        editor.browser_profiles.writing = true;
        assert_eq!(count(&editor), 2); // no conflicting mutation controls
    }

    #[test]
    fn profile_color_samples_share_the_label_center() {
        use iced::{
            Color, Font, Pixels, Rectangle, Renderer, Size, Theme,
            advanced::{Layout, Renderer as _, layout, mouse, renderer::Headless, widget::Tree},
            futures::FutureExt,
        };
        use radiance_desktop::i18n::Language;

        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("headless renderer");
        let size = Size::new(120.0, 36.0);
        let viewport = Rectangle::with_size(size);
        for language in [Language::Spanish, Language::English] {
            for (value, name) in ProfileColor::ALL
                .into_iter()
                .zip(language.catalog().browser_profile_colors.clone())
            {
                let mut label = profile_color_label(value, name);
                let mut tree = Tree::new(label.as_widget());
                let widget = label.as_widget_mut();
                let node =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let root = Layout::new(&node);
                let swatch = root.child(0).bounds();
                let text = root.child(1).bounds();
                assert_eq!(swatch.size(), Size::new(6.0, 6.0));
                assert!((swatch.center_y() - text.center_y()).abs() <= 0.5);
                assert_eq!(text.x - (swatch.x + swatch.width), 4.0);

                renderer.reset(viewport);
                widget.draw(
                    &tree,
                    &mut renderer,
                    &Theme::Dark,
                    &iced::advanced::renderer::Style {
                        text_color: Color::WHITE,
                    },
                    root,
                    mouse::Cursor::Unavailable,
                    &viewport,
                );
                let image = renderer.screenshot(Size::new(120, 36), 1.0, Color::TRANSPARENT);
                let center = (swatch.center_y() as usize * 120 + swatch.center_x() as usize) * 4;
                assert_eq!(&image[center..center + 3], &value.rgb());
            }
        }
    }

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
            let active = panel_pick_list(colors, pick_list::Status::Active);
            assert_eq!(active.background, color(colors.panel).into());
            assert_eq!(active.text_color, color(colors.action));
            assert_eq!(active.handle_color, color(colors.action));
            assert_eq!(active.border, control_border(color(colors.rule), 1.0));
            let hovered = panel_pick_list(colors, pick_list::Status::Hovered);
            assert_eq!(hovered.text_color, color(colors.action_hover));
            assert_eq!(hovered.background, active.background);
            let opened = panel_pick_list(colors, pick_list::Status::Opened { is_hovered: false });
            assert_eq!(opened.border, control_border(color(colors.bar), 1.0));
            let menu = panel_pick_menu(colors);
            assert_eq!(menu.border, control_border(color(colors.rule), 1.0));
            assert_eq!(menu.background, color(colors.background).into());
            assert_eq!(menu.text_color, color(colors.action));
            assert_eq!(menu.selected_background, color(colors.selected).into());
            assert_eq!(menu.selected_text_color, color(colors.on_selected));
        }
    }
}
