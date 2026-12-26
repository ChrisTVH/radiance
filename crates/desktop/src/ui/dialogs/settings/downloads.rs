use super::{
    Editor,
    controls::{heading, item},
};
use crate::{
    app::Message,
    color,
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, dialog_button, flat_input},
        interaction::{Role, Semantic, control},
    },
};
use iced::{
    Element, Length,
    widget::{column, row, text},
};
use radiance_desktop::{
    i18n::{ByteUnits, Catalog},
    theme::Colors,
};
use radiance_storage::StorageMode;

pub(super) fn downloads<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut form = column![
        heading(catalog.download_storage_mode.clone()),
        row![
            storage_choice(editor, StorageMode::Continuous, catalog, colors),
            storage_choice(editor, StorageMode::Parts, catalog, colors),
        ]
        .spacing(5)
        .wrap(),
        text(catalog.download_storage_hint.clone())
            .size(13)
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color(colors.muted)),
        hatched_rule(colors),
        heading(catalog.units.clone()),
        row![
            control(
                item(
                    catalog.units_iec.clone(),
                    editor.values.units == ByteUnits::Iec,
                    Message::SettingsUnits(ByteUnits::Iec),
                    colors
                ),
                Some(Message::SettingsUnits(ByteUnits::Iec)),
                Semantic::new(
                    "settings.units.iec",
                    Role::RadioButton,
                    catalog.units_iec.as_ref()
                )
                .checked(editor.values.units == ByteUnits::Iec),
                colors,
            ),
            control(
                item(
                    catalog.units_si.clone(),
                    editor.values.units == ByteUnits::Si,
                    Message::SettingsUnits(ByteUnits::Si),
                    colors
                ),
                Some(Message::SettingsUnits(ByteUnits::Si)),
                Semantic::new(
                    "settings.units.si",
                    Role::RadioButton,
                    catalog.units_si.as_ref()
                )
                .checked(editor.values.units == ByteUnits::Si),
                colors,
            ),
        ]
        .spacing(5)
        .wrap(),
        hatched_rule(colors),
        control(
            checkbox(
                catalog.remember_folder.clone(),
                editor.values.remember,
                Message::RememberFolder,
                colors
            ),
            Some(Message::RememberFolder),
            Semantic::new(
                "settings.download.remember-folder",
                Role::CheckBox,
                catalog.remember_folder.as_ref()
            )
            .checked(editor.values.remember),
            colors,
        ),
        hatched_rule(colors),
        control(
            checkbox(
                catalog.clipboard_autofill.clone(),
                editor.values.clipboard_autofill,
                Message::SettingsClipboardAutofill(!editor.values.clipboard_autofill),
                colors
            ),
            Some(Message::SettingsClipboardAutofill(
                !editor.values.clipboard_autofill
            )),
            Semantic::new(
                "settings.download.clipboard-autofill",
                Role::CheckBox,
                catalog.clipboard_autofill.as_ref()
            )
            .checked(editor.values.clipboard_autofill),
            colors,
        ),
        hatched_rule(colors),
        heading(catalog.download_user_agent.clone()),
        super::super::described_input(
            flat_input(
                radiance_http::DEFAULT_USER_AGENT,
                &editor.values.user_agent,
                colors
            )
            .width(Length::Fill)
            .on_input(Message::SettingsUserAgent),
            "settings-user-agent",
            catalog.download_user_agent.as_ref(),
            &editor.values.user_agent,
            catalog,
            colors,
        ),
        text(catalog.download_user_agent_hint.clone())
            .size(13)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    if !editor.user_agent_valid {
        form = form.push(
            text(catalog.download_user_agent_invalid.clone())
                .size(14)
                .color(color(colors.error)),
        );
    }
    form = form.push(hatched_rule(colors)).push(control(
        checkbox(
            catalog.preserve_remote_modified.clone(),
            editor.values.preserve_remote_modified,
            Message::SettingsPreserveRemoteModified(!editor.values.preserve_remote_modified),
            colors,
        ),
        Some(Message::SettingsPreserveRemoteModified(
            !editor.values.preserve_remote_modified,
        )),
        Semantic::new(
            "settings.download.preserve-remote-modified",
            Role::CheckBox,
            catalog.preserve_remote_modified.as_ref(),
        )
        .checked(editor.values.preserve_remote_modified),
        colors,
    ));
    let directory = editor.values.partial_directory.as_deref();
    form = form
        .push(hatched_rule(colors))
        .push(heading(catalog.partial_directory.clone()))
        .push(super::super::marquee::ellipsized_label(
            directory.map_or_else(
                || catalog.partial_directory_default.to_string(),
                |path| path.to_string_lossy().into_owned(),
            ),
            14.0,
            22.0,
            None,
        ))
        .push(
            row![
                control(
                    dialog_button(catalog.browse_folder.clone(), colors),
                    Some(Message::BrowsePartialDirectory),
                    Semantic::new(
                        "settings.download.partial-directory.browse",
                        Role::Button,
                        catalog.browse_folder.as_ref()
                    ),
                    colors
                ),
                control(
                    dialog_button(catalog.partial_directory_reset.clone(), colors),
                    directory.map(|_| Message::SettingsResetPartialDirectory),
                    Semantic::new(
                        "settings.download.partial-directory.reset",
                        Role::Button,
                        catalog.partial_directory_reset.as_ref()
                    ),
                    colors
                ),
            ]
            .spacing(8)
            .wrap(),
        )
        .push(
            text(catalog.partial_directory_hint.clone())
                .size(13)
                .color(color(colors.muted)),
        );
    form.into()
}

fn storage_choice(
    editor: &Editor,
    mode: StorageMode,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let label = match mode {
        StorageMode::Continuous => &catalog.download_storage_continuous,
        StorageMode::Parts => &catalog.download_storage_parts,
    };
    let action = Message::SettingsStorageMode(mode);
    control(
        item(
            label.clone(),
            editor.values.storage_mode == mode,
            action.clone(),
            colors,
        ),
        Some(action),
        Semantic::new(
            match mode {
                StorageMode::Continuous => "settings.download.storage-mode.continuous",
                StorageMode::Parts => "settings.download.storage-mode.parts",
            },
            Role::RadioButton,
            label.as_ref(),
        )
        .checked(editor.values.storage_mode == mode),
        colors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        graphics::Backend,
        profile::{formats::Category, preferences::Preferences},
        ui::interaction::Activation,
    };
    use iced::{
        Font, Pixels, Rectangle, Renderer, Size,
        advanced::{
            Layout, layout,
            renderer::Headless,
            widget::{Id, Operation, Tree},
        },
        futures::FutureExt,
    };
    use radiance_desktop::{i18n::Language, theme::Appearance};

    #[derive(Default)]
    struct Controls {
        semantics: Vec<Semantic>,
        modes: Vec<StorageMode>,
    }

    impl Operation for Controls {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn custom(&mut self, _: Option<&Id>, _: Rectangle, payload: &mut dyn std::any::Any) {
            if let Some(semantic) = payload.downcast_ref::<Semantic>() {
                self.semantics.push(semantic.clone());
            }
            if let Some(Activation(Message::SettingsStorageMode(mode))) =
                payload.downcast_ref::<Activation<Message>>()
            {
                self.modes.push(*mode);
            }
        }
    }

    #[test]
    fn both_storage_modes_have_real_actions_and_a_single_checked_radio() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let mut editor = Editor::new(Preferences::default(), Backend::Vulkan, Category::Archive);
        let catalog = Language::Spanish.catalog();
        let colors = *Appearance::Dark.colors();
        for selected in [StorageMode::Continuous, StorageMode::Parts] {
            editor.values.storage_mode = selected;
            let mut row: Element<'_, Message> = row![
                storage_choice(&editor, StorageMode::Continuous, catalog, colors),
                storage_choice(&editor, StorageMode::Parts, catalog, colors),
            ]
            .into();
            let mut tree = Tree::new(row.as_widget());
            let widget = row.as_widget_mut();
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(440.0, 100.0)),
            );
            let mut rendered = Controls::default();
            widget.operate(&mut tree, Layout::new(&node), &renderer, &mut rendered);
            assert_eq!(
                rendered.modes,
                vec![StorageMode::Continuous, StorageMode::Parts]
            );
            assert_eq!(rendered.semantics.len(), 2);
            for (semantic, mode) in rendered.semantics.iter().zip(rendered.modes) {
                assert_eq!(semantic.role, Role::RadioButton);
                assert_eq!(semantic.checked, Some(mode == selected));
                assert!(!semantic.disabled);
            }
        }
    }
}
