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
        categories = categories.push(item(
            catalog.categories[category.index() + 1].clone(),
            category == editor.active,
            Message::EditCategory(category),
            colors,
        ));
    }
    let rule = editor.values.rule(editor.active);
    column![
        heading(catalog.category_settings.clone()),
        categories.wrap(),
        hatched_rule(colors),
        label(catalog.category_name.clone()),
        super::super::editable_text(
            flat_input(catalog.category_name.as_ref(), &rule.name, colors)
                .on_input(Message::CategoryName),
            &rule.name,
            catalog,
            colors
        ),
        label(catalog.built_in_extensions.clone()),
        text(BUILT_IN_LABELS[editor.active.index()].as_str())
            .size(13)
            .line_height(Pixels(19.0))
            .color(color(colors.muted)),
        label(catalog.category_extensions.clone()),
        super::super::editable_text(
            flat_input(catalog.extensions_hint.as_ref(), &rule.extensions, colors)
                .on_input(Message::CategoryExtensions),
            &rule.extensions,
            catalog,
            colors
        ),
        label(catalog.category_folder.clone()),
        row![
            super::super::editable_text(
                flat_input(catalog.category_folder.as_ref(), &rule.folder, colors)
                    .on_input(Message::CategoryFolder),
                &rule.folder,
                catalog,
                colors
            ),
            dialog_button(catalog.browse_folder.clone(), colors).on_press(Message::BrowseCategory),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        checkbox(
            catalog.category_default.clone(),
            editor.values.default == editor.active,
            Message::CategoryDefault,
            colors
        ),
    ]
    .spacing(7)
    .into()
}
