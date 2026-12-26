use std::sync::LazyLock;

use super::{
    Editor,
    controls::{heading, item, label},
};
use crate::{
    app::Message,
    color,
    profile::formats::{Category, built_in_extensions},
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, dialog_button, flat_input},
        interaction::{Role, Semantic, control},
    },
};
use iced::{
    Alignment, Element, Pixels,
    widget::{column, row, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

static BUILT_IN_LABELS: LazyLock<[String; Category::ALL.len()]> =
    LazyLock::new(|| Category::ALL.map(|category| built_in_extensions(category).join(", ")));

pub(super) fn categories<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut categories = row![].spacing(3);
    for category in Category::ALL {
        let label = &catalog.categories[category.index() + 1];
        let selected = category == editor.active;
        let action = Message::EditCategory(category);
        categories = categories.push(control(
            item(label.clone(), selected, action.clone(), colors),
            Some(action),
            Semantic::new(
                format!("settings.category.{}", category.index()),
                Role::RadioButton,
                label.as_ref(),
            )
            .checked(selected),
            colors,
        ));
    }
    let rule = editor.values.rule(editor.active);
    column![
        heading(catalog.category_settings.clone()),
        categories.wrap(),
        hatched_rule(colors),
        label(catalog.built_in_extensions.clone()),
        text(BUILT_IN_LABELS[editor.active.index()].as_str())
            .size(13)
            .line_height(Pixels(19.0))
            .color(color(colors.muted)),
        label(catalog.category_extensions.clone()),
        super::super::described_input(
            flat_input(catalog.extensions_hint.as_ref(), &rule.extensions, colors)
                .on_input(Message::CategoryExtensions),
            "settings-category-extensions",
            catalog.category_extensions.as_ref(),
            &rule.extensions,
            catalog,
            colors
        ),
        label(catalog.category_folder.clone()),
        row![
            super::super::described_input(
                flat_input(catalog.category_folder.as_ref(), &rule.folder, colors)
                    .on_input(Message::CategoryFolder),
                "settings-category-folder",
                catalog.category_folder.as_ref(),
                &rule.folder,
                catalog,
                colors
            ),
            control(
                dialog_button(catalog.browse_folder.clone(), colors),
                Some(Message::BrowseCategory),
                Semantic::new(
                    "settings.category.browse",
                    Role::Button,
                    catalog.browse_folder.as_ref()
                ),
                colors
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        control(
            checkbox(
                catalog.category_default.clone(),
                editor.values.default == editor.active,
                Message::CategoryDefault,
                colors
            ),
            Some(Message::CategoryDefault),
            Semantic::new(
                "settings.category.default",
                Role::CheckBox,
                catalog.category_default.as_ref()
            )
            .checked(editor.values.default == editor.active),
            colors,
        ),
    ]
    .spacing(7)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{graphics::Backend, profile::preferences::Preferences};
    use iced::{
        Font, Rectangle, Renderer, Size, Theme,
        advanced::{
            Layout, Renderer as _, layout, mouse,
            renderer::{Headless, Style},
            widget::{Id, Operation, Tree, operation::TextInput},
        },
        futures::FutureExt,
    };
    use radiance_desktop::{i18n::Language, theme::Appearance};

    #[test]
    fn category_settings_expose_only_extensions_and_folder_fields() {
        #[derive(Default)]
        struct Fields(Vec<Rectangle>);
        impl Operation for Fields {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }

            fn text_input(&mut self, _: Option<&Id>, bounds: Rectangle, _: &mut dyn TextInput) {
                self.0.push(bounds);
            }
        }

        let mut preferences = Preferences::default();
        let rule = preferences.rule_mut(Category::Archive);
        rule.name = "Legacy obsolete category name".into();
        rule.extensions = "fixturepack".into();
        rule.folder = "/tmp/archives".into();
        let editor = Editor::new(preferences, Backend::Vulkan, Category::Archive);
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .unwrap();
        for language in [Language::Spanish, Language::English] {
            for (width, scale, appearance) in
                [(680., 1., Appearance::Dark), (330., 2., Appearance::Light)]
            {
                let colors = *appearance.colors();
                let mut element = categories(&editor, language.catalog(), colors);
                let mut tree = Tree::new(element.as_widget());
                let widget = element.as_widget_mut();
                let size = Size::new(width, 640.);
                let node =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let layout = Layout::new(&node);
                let mut fields = Fields::default();
                widget.operate(&mut tree, layout, &renderer, &mut fields);
                assert_eq!(fields.0.len(), 2, "extensions and directory");
                assert!(fields.0[0].y < fields.0[1].y);
                assert!(
                    fields
                        .0
                        .iter()
                        .all(|field| { field.x >= 0. && field.x + field.width <= width + 0.5 })
                );

                if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                    let height = node.size().height;
                    let viewport = Rectangle::with_size(Size::new(width, height));
                    renderer.reset(viewport);
                    widget.draw(
                        &tree,
                        &mut renderer,
                        &if appearance == Appearance::Dark {
                            Theme::Dark
                        } else {
                            Theme::Light
                        },
                        &Style {
                            text_color: color(colors.text),
                        },
                        layout,
                        mouse::Cursor::Unavailable,
                        &viewport,
                    );
                    let pixels = Size::new((width * scale) as u32, (height * scale).ceil() as u32);
                    let image = renderer.screenshot(pixels, scale, color(colors.background));
                    std::fs::write(
                        std::path::PathBuf::from(folder).join(format!(
                            "settings-categories-{}-{}-{}x{}.rgba",
                            language.id(),
                            (scale * 100.) as u32,
                            pixels.width,
                            pixels.height
                        )),
                        &image,
                    )
                    .unwrap();
                }
            }
        }
    }
}
