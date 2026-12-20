use std::time::Instant;

use super::{checkbox, dialog_button, flat_input};
use crate::{
    app::Message,
    color,
    graphics::Backend,
    profile::formats::Category,
    profile::formats::built_in_extensions,
    profile::preferences::Preferences,
    ui::components::hatched_rule,
    ui::views::{HEADING, control_style, flat_panel, flat_scrollbar},
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{Button, button, column, container, row, rule, scrollable, text},
};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, Catalog, Language},
    theme::{Appearance, Colors},
};

#[derive(Clone)]
pub struct Editor {
    pub values: Preferences,
    pub graphics: Backend,
    pub graphics_notice: Option<Instant>,
    pub active: Category,
    pub page: Page,
    pub write_error: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Page {
    #[default]
    General,
    Downloads,
    Theme,
    Graphics,
    Categories,
}

impl Page {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Downloads,
        Self::Theme,
        Self::Graphics,
        Self::Categories,
    ];

    fn label(self, catalog: &'static Catalog) -> &'static str {
        match self {
            Self::General => catalog.settings_general,
            Self::Downloads => catalog.settings_downloads,
            Self::Theme => catalog.theme,
            Self::Graphics => catalog.settings_graphics,
            Self::Categories => catalog.category_settings,
        }
    }
}

pub fn view<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut navigation = column![hatched_rule(colors)].spacing(5);
    for page in Page::ALL {
        navigation = navigation.push(choice(
            page.label(catalog),
            editor.page == page,
            Message::SettingsPage(page),
            colors,
        ));
    }
    let selected = match editor.page {
        Page::General => general(editor, catalog, colors),
        Page::Downloads => downloads(editor, catalog, colors),
        Page::Theme => theme(editor, catalog, colors),
        Page::Graphics => graphics(editor, catalog, colors),
        Page::Categories => categories(editor, catalog, colors),
    };
    let mut options = column![hatched_rule(colors), selected]
        .width(Length::Fill)
        .spacing(10)
        .padding([0, 4]);
    let hint = if editor.write_error {
        Some(catalog.settings_write_error)
    } else if !editor.values.valid_categories() {
        Some(catalog.invalid_category)
    } else {
        None
    };
    if let Some(hint) = hint {
        options = options.push(text(hint).size(14).color(color(colors.error)));
    }
    let body = row![
        scrollable(navigation)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
        scrollable(options)
            .id(OPTIONS_SCROLL)
            .width(Length::FillPortion(2))
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
    ]
    .spacing(22)
    .height(Length::Fill);
    let panel = container(
        column![
            text(catalog.settings)
                .font(HEADING)
                .size(38)
                .line_height(Pixels(47.0)),
            hatched_rule(colors),
            body,
        ]
        .spacing(13),
    )
    .padding([18, 24])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(flat_panel(colors));
    let panel = row![
        rule::vertical(4).style(move |theme| rule::Style {
            color: color(colors.bar),
            snap: true,
            ..rule::default(theme)
        }),
        panel,
    ]
    .height(Length::Fill);
    let back = button(
        text(catalog.settings_back)
            .font(HEADING)
            .size(32)
            .line_height(Pixels(39.0)),
    )
    .padding([3, 10])
    .style(move |_, state| control_style(colors, state, false))
    .on_press(Message::CloseAdd);

    container(column![panel, back].spacing(10))
        .padding([20, 26])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(color(colors.background)))
        .into()
}

pub const OPTIONS_SCROLL: &str = "radiance.settings.options";

fn general<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let language = editor.values.language;
    let options = column![
        choice(
            catalog.system_language,
            language.is_none(),
            Message::SettingsLanguage(None),
            colors,
        ),
        choice(
            "English",
            language == Some(Language::English),
            Message::SettingsLanguage(Some(Language::English)),
            colors,
        ),
        choice(
            "Español",
            language == Some(Language::Spanish),
            Message::SettingsLanguage(Some(Language::Spanish)),
            colors,
        ),
    ]
    .spacing(3);
    column![heading(catalog.language), container(options).max_width(295),]
        .spacing(5)
        .into()
}

fn theme<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let theme = editor.values.theme;
    column![
        heading(catalog.theme),
        checkbox(
            catalog.use_light,
            theme == Appearance::Light,
            Message::SettingsAppearance(Appearance::Light),
            colors,
        ),
        checkbox(
            catalog.use_dark,
            theme == Appearance::Dark,
            Message::SettingsAppearance(Appearance::Dark),
            colors,
        ),
    ]
    .spacing(5)
    .into()
}

fn graphics<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut options = column![].spacing(3);
    for backend in Backend::ALL {
        options = options.push(choice(
            backend.label(catalog),
            editor.values.graphics == backend,
            Message::SettingsGraphics(backend),
            colors,
        ));
    }
    let mut form = column![
        heading(catalog.settings_graphics),
        container(options).max_width(295),
        text(format!(
            "{}: {}",
            catalog.graphics_in_use,
            editor.graphics.label(catalog)
        ))
        .size(14),
        text(catalog.graphics_fallback_hint)
            .size(14)
            .color(color(colors.muted)),
    ]
    .spacing(9);
    if editor.graphics_notice.is_some() {
        form = form.push(
            text(catalog.graphics_restart_hint)
                .size(14)
                .color(color(colors.warning)),
        );
    }
    form.into()
}

fn downloads<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut limits = row![].spacing(5);
    for limit in ConnectionLimit::OPTIONS {
        limits = limits.push(
            item(
                limit.get().to_string(),
                editor.values.max_connections == limit,
                Message::SettingsConnections(limit),
                colors,
            )
            .width(42),
        );
    }
    let mut form = column![
        heading(catalog.max_connections),
        text(catalog.max_connections_hint)
            .size(13)
            .color(color(colors.muted)),
        limits.wrap(),
        hatched_rule(colors),
        heading(catalog.units),
        row![
            item(
                catalog.units_iec,
                editor.values.units == ByteUnits::Iec,
                Message::SettingsUnits(ByteUnits::Iec),
                colors,
            ),
            item(
                catalog.units_si,
                editor.values.units == ByteUnits::Si,
                Message::SettingsUnits(ByteUnits::Si),
                colors,
            ),
        ]
        .spacing(5)
        .wrap(),
        hatched_rule(colors),
        checkbox(
            catalog.remember_folder,
            editor.values.remember,
            Message::RememberFolder,
            colors
        ),
        hatched_rule(colors),
        heading(catalog.download_user_agent),
        flat_input(
            radiance_http::DEFAULT_USER_AGENT,
            &editor.values.user_agent,
            colors
        )
        .width(Length::Fill)
        .on_input(Message::SettingsUserAgent),
        text(catalog.download_user_agent_hint)
            .size(13)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    if !editor.values.valid_user_agent() {
        form = form.push(
            text(catalog.download_user_agent_invalid)
                .size(14)
                .color(color(colors.error)),
        );
    }
    form.into()
}

fn categories<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut categories = row![].spacing(3);
    for category in Category::ALL {
        categories = categories.push(item(
            catalog.categories[category.index() + 1],
            category == editor.active,
            Message::EditCategory(category),
            colors,
        ));
    }
    let rule = editor.values.rule(editor.active);
    column![
        heading(catalog.category_settings),
        categories.wrap(),
        hatched_rule(colors),
        label(catalog.category_name),
        flat_input(catalog.category_name, &rule.name, colors).on_input(Message::CategoryName),
        label(catalog.built_in_extensions),
        text(built_in_extensions(editor.active).join(", "))
            .size(13)
            .line_height(Pixels(19.0))
            .color(color(colors.muted)),
        label(catalog.category_extensions),
        flat_input(catalog.extensions_hint, &rule.extensions, colors)
            .on_input(Message::CategoryExtensions),
        label(catalog.category_folder),
        row![
            flat_input(catalog.category_folder, &rule.folder, colors)
                .on_input(Message::CategoryFolder),
            dialog_button(catalog.browse_folder, colors).on_press(Message::BrowseCategory),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        checkbox(
            catalog.category_default,
            editor.values.default == editor.active,
            Message::CategoryDefault,
            colors
        ),
    ]
    .spacing(7)
    .into()
}

fn heading(value: &'static str) -> iced::widget::Text<'static> {
    text(value).font(HEADING).size(24).line_height(Pixels(31.0))
}

fn label(value: &'static str) -> iced::widget::Text<'static> {
    text(value).size(14).line_height(Pixels(20.0))
}

fn choice(
    label: &'static str,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(label).size(21).line_height(Pixels(26.0))).center_y(35))
        .width(Length::Fill)
        .padding([0, 15])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

fn item(
    value: impl Into<String>,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(value.into()).size(13).line_height(Pixels(18.0))).center_y(27))
        .padding([0, 9])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::FutureExt;
    use iced::{
        Color, Event, Font, Rectangle, Renderer, Size, Theme,
        advanced::{
            Layout, Renderer as _, Shell, clipboard, layout, mouse,
            renderer::{Headless, Style},
            widget::Tree,
        },
    };

    #[test]
    fn settings_screen_renders_the_selected_sidebar_at_normal_and_compact_widths() {
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("the software renderer does not require asynchronous initialization");
        for (size, appearance) in [
            (Size::new(1110, 720), Appearance::Dark),
            (Size::new(660, 440), Appearance::Light),
        ] {
            let colors = *appearance.colors();
            let dimensions = Size::new(size.width as f32, size.height as f32);
            let bounds = Rectangle::with_size(dimensions);
            let mut previous_selection = 0;
            for page in Page::ALL {
                let editor = Editor {
                    values: Preferences {
                        theme: appearance,
                        ..Preferences::default()
                    },
                    active: Category::Document,
                    graphics: Backend::OpenGl,
                    graphics_notice: (page == Page::Graphics).then(Instant::now),
                    page,
                    write_error: false,
                };
                let mut element = view(&editor, Language::Spanish.catalog(), colors);
                let widget = element.as_widget_mut();
                let mut tree = Tree::new(&*widget);
                let node = widget.layout(
                    &mut tree,
                    &renderer,
                    &layout::Limits::new(Size::ZERO, dimensions),
                );
                assert_eq!(node.size(), dimensions);
                widget.update(
                    &mut tree,
                    &Event::Window(iced::window::Event::RedrawRequested(
                        iced::time::Instant::now(),
                    )),
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut Vec::new()),
                    &bounds,
                );
                renderer.reset(bounds);
                widget.draw(
                    &tree,
                    &mut renderer,
                    &Theme::Dark,
                    &Style {
                        text_color: color(colors.text),
                    },
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &bounds,
                );
                let screenshot = renderer.screenshot(size, 1.0, Color::TRANSPARENT);
                if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                    let path = std::path::PathBuf::from(folder)
                        .join(format!("settings-{}-{page:?}.rgba", size.width));
                    std::fs::write(path, &screenshot).unwrap();
                }
                let pixel = |x: u32, y: u32| {
                    let offset = ((y * size.width + x) * 4) as usize;
                    &screenshot[offset..offset + 3]
                };
                assert_eq!(pixel(6, size.height / 2), colors.background);
                assert_eq!(pixel(27, size.height / 2), colors.bar);
                let selected = (65..size.height - 64)
                    .find(|y| pixel(58, *y) == colors.selected)
                    .expect("selected section is rendered on the left");
                assert!(selected > previous_selection);
                previous_selection = selected;
            }
        }
    }
}
