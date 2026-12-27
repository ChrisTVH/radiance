use super::{
    Editor, Page,
    appearance::{interface, performance, text_size_controls},
    browser::browser,
    categories::categories,
    connection::connection,
    controls::back_button,
    downloads::{downloads, files},
    general::general,
    notifications::notifications,
};
use crate::{
    app::Message,
    color,
    ui::views::{HEADING, control_style, flat_panel, flat_scrollbar},
    ui::{
        components::hatched_rule,
        interaction::{Role, Semantic, control, describe},
    },
};
use iced::{
    Alignment, Element, Font, Length, Pixels,
    font::Weight,
    widget::{
        Button, button, column, container, opaque, responsive, row, rule, scrollable, stack, text,
    },
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

pub(crate) fn view<'a>(
    editor: &'a Editor,
    catalog: &'a Catalog,
    colors: Colors,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
) -> Element<'a, Message> {
    responsive(move |size| {
        let settings = if size.width < 620.0 || size.height < 400.0 {
            compact(
                editor,
                catalog,
                colors,
                site_rules,
                (size.width - 36.0).max(0.0),
                size.height,
            )
        } else {
            wide(
                editor,
                catalog,
                colors,
                site_rules,
                size.height < 500.0,
                size.width,
            )
        };
        let authentication = editor.proxy_draft.authentication.as_ref();
        // Keep the settings as the same first child while the modal opens and
        // closes, so Iced retains the options scroller's widget state.
        let layers = stack![super::super::background(settings, authentication.is_some())];
        if let Some((slot, draft)) = authentication {
            layers.push(opaque(super::proxy::dialog(*slot, draft, catalog, colors)))
        } else {
            layers
        }
        .into()
    })
    .into()
}

fn wide<'a>(
    editor: &'a Editor,
    catalog: &'a Catalog,
    colors: Colors,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
    tight: bool,
    width: f32,
) -> Element<'a, Message> {
    let sidebar_width = (width * 0.23).clamp(154.0, 220.0);
    let content_width = (width - sidebar_width - 148.0).max(0.0);
    let navigation = navigation(editor, catalog, colors, tight);
    let fixed = !tight && header_fits(editor.page, catalog, content_width);
    let options = options_panel(
        editor,
        catalog,
        colors,
        false,
        site_rules,
        content_width,
        fixed,
    );
    let mut right = column![]
        .spacing(8)
        .width(Length::Fill)
        .height(Length::Fill);
    if fixed {
        right = right.push(page_header(editor.page, catalog, colors, true));
    }
    right = right.push(
        options_scroll(options, editor.page)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
    );
    let body = row![
        scrollable(navigation)
            .width(sidebar_width)
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
        rule::vertical(1).style(move |theme| rule::Style {
            color: color(colors.rule),
            snap: true,
            ..rule::default(theme)
        }),
        right,
    ]
    .spacing(16)
    .height(Length::Fill);
    let panel = container(
        column![
            text(catalog.settings.clone())
                .font(HEADING)
                .size(if tight { 30 } else { 38 })
                .line_height(Pixels(if tight { 38.0 } else { 47.0 })),
            hatched_rule(colors),
            body,
        ]
        .spacing(if tight { 10 } else { 13 }),
    )
    .padding([if tight { 14 } else { 18 }, 24])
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
    let back = back_button(catalog, colors, false);
    container(column![panel, back].spacing(10))
        .padding([if tight { 14 } else { 20 }, 26])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(color(colors.background)))
        .into()
}

fn compact<'a>(
    editor: &'a Editor,
    catalog: &'a Catalog,
    colors: Colors,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    let index = editor.compact_index && editor.proxy_draft.authentication.is_none();
    let content = if index {
        column![
            text(catalog.settings.clone()).font(HEADING).size(26),
            hatched_rule(colors),
            scrollable(navigation(editor, catalog, colors, false))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(flat_scrollbar(colors)),
            back_button(catalog, colors, true),
        ]
        .spacing(6)
    } else {
        let action = Message::SettingsIndex;
        let index_button = control(
            button(
                text(catalog.settings.clone())
                    .size(16)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .padding([3, 8])
            .style(move |_, status| control_style(colors, status, false)),
            Some(action),
            Semantic::new(
                "settings.index",
                Role::Button,
                catalog.ui_settings_index.as_ref(),
            ),
            colors,
        );
        let header = row![
            index_button,
            text(editor.page.root().label(catalog))
                .size(16)
                .line_height(Pixels(19.0))
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .align_x(Alignment::Center),
            back_button(catalog, colors, true),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let mut content = column![header].spacing(6);
        if editor.page == Page::Interface {
            // A large scale must always be reversible without scrolling.
            content = content.push(text_size_controls(editor, catalog, colors, true));
        }
        let fixed = height >= 360.0 && header_fits(editor.page, catalog, width);
        if fixed {
            content = content.push(page_header(editor.page, catalog, colors, false));
        }
        content.push(
            options_scroll(
                options_panel(editor, catalog, colors, true, site_rules, width, fixed),
                editor.page,
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
        )
    };
    container(content)
        .padding(8)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(flat_panel(colors))
        .into()
}

fn navigation<'a>(
    editor: &Editor,
    catalog: &Catalog,
    colors: Colors,
    tight: bool,
) -> iced::widget::Column<'a, Message> {
    let names = [
        ("settings.group.application", &catalog.ui_settings_group_app),
        (
            "settings.group.transfers",
            &catalog.ui_settings_group_transfer,
        ),
        (
            "settings.group.navigation",
            &catalog.ui_settings_group_navigation,
        ),
    ];
    let mut navigation = column![].spacing(if tight { 1 } else { 2 });
    for (index, (pages, (id, name))) in Page::GROUPS.into_iter().zip(names).enumerate() {
        if index != 0 {
            navigation = navigation.push(iced::widget::Space::new().height(7));
        }
        navigation = navigation.push(describe(
            text(name.clone())
                .size(16)
                .line_height(Pixels(22.0))
                .font(Font {
                    weight: Weight::Semibold,
                    ..Font::DEFAULT
                })
                .color(color(colors.text))
                .wrapping(text::Wrapping::WordOrGlyph),
            Semantic::new(id, Role::StaticText, name.as_ref()),
        ));
        for &page in pages {
            let selected = editor.page.root() == page;
            navigation = navigation.push(control(
                navigation_button(page, selected, catalog, colors, tight),
                Some(Message::SettingsPage(page)),
                Semantic::new(
                    format!("settings.page.{page:?}"),
                    Role::Button,
                    page.label(catalog).as_ref(),
                )
                .selected(selected),
                colors,
            ));
        }
    }
    navigation
}

fn options_scroll(
    options: iced::widget::Column<'_, Message>,
    page: Page,
) -> iced::widget::Scrollable<'_, Message> {
    let pane = if page == Page::Notifications {
        // A rail appearing under an expanded event must not shift its toggle.
        const RAIL_WIDTH: f32 = 10.0;
        let rail = scrollable::Scrollbar::new()
            .width(RAIL_WIDTH)
            .scroller_width(RAIL_WIDTH);
        scrollable(container(options).padding(iced::Padding {
            right: RAIL_WIDTH + OPTIONS_SCROLL_GAP,
            ..iced::Padding::ZERO
        }))
        .direction(scrollable::Direction::Vertical(rail))
    } else {
        scrollable(options).spacing(OPTIONS_SCROLL_GAP)
    };
    pane.id(OPTIONS_SCROLL)
}

fn options_panel<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
    compact: bool,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
    width: f32,
    fixed_header: bool,
) -> iced::widget::Column<'a, Message> {
    let selected = match editor.page {
        Page::General => general(editor, catalog, colors, width),
        Page::Downloads => downloads(editor, catalog, colors),
        Page::DownloadFiles => files(editor, catalog, colors),
        Page::Connection => connection(editor, catalog, colors),
        Page::Proxy => super::proxy::view(editor, catalog, colors),
        Page::Credentials => {
            super::super::credentials::settings(site_rules.0, site_rules.1, catalog, colors)
        }
        Page::Browser | Page::BrowserProfiles | Page::BrowserShortcuts => {
            browser(editor, catalog, colors, width)
        }
        Page::Notifications => notifications(editor, catalog, colors, compact),
        Page::Interface => interface(editor, catalog, colors, width, compact),
        Page::Performance => performance(editor, catalog, colors),
        Page::Categories => categories(editor, catalog, colors),
    };
    let mut options = column![].width(Length::Fill).spacing(10).padding([0, 4]);
    if !fixed_header {
        options = options.push(page_header(editor.page, catalog, colors, !compact));
    }
    options = options.push(selected);
    let hint = if editor.write_error {
        Some(catalog.settings_write_error.clone())
    } else if !editor.categories_valid {
        Some(catalog.invalid_category.clone())
    } else {
        None
    };
    if let Some(hint) = hint {
        options = options.push(text(hint).size(14).color(color(colors.error)));
    }
    options
}

// A translated title or tab set that cannot comfortably fit must stay
// scrollable rather than consuming the options viewport.
fn header_fits(page: Page, catalog: &Catalog, width: f32) -> bool {
    let total = page
        .tabs()
        .iter()
        .map(|p| p.tab_label(catalog).chars().count() * 9 + 24)
        .sum::<usize>();
    page.root().label(catalog).chars().count() as f32 * 16.0 < width && total as f32 <= width
}

fn page_header<'a>(
    route: Page,
    catalog: &Catalog,
    colors: Colors,
    title: bool,
) -> iced::widget::Column<'a, Message> {
    let mut options = column![].width(Length::Fill).spacing(8).padding([0, 4]);
    if title {
        options = options.push(
            text(route.root().label(catalog))
                .font(HEADING)
                .size(29)
                .line_height(Pixels(36.0))
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    let tabs = route.tabs();
    if !tabs.is_empty() {
        let mut links = row![].spacing(4);
        for &page in tabs {
            let label = page.tab_label(catalog);
            let current = route == page;
            let action = Message::SettingsPage(page);
            links = links.push(control(
                button(
                    text(label.clone())
                        .size(14)
                        .wrapping(text::Wrapping::WordOrGlyph),
                )
                .padding([5, 9])
                .style(move |_, status| control_style(colors, status, current)),
                Some(action),
                Semantic::new(format!("settings.tab.{page:?}"), Role::Tab, label.as_ref())
                    .parent("settings.tabs")
                    .selected(current),
                colors,
            ));
        }
        options = options.push(describe(
            links.wrap(),
            Semantic::new(
                "settings.tabs",
                Role::TabList,
                route.root().label(catalog).as_ref(),
            ),
        ));
    }
    options = options.push(hatched_rule(colors));
    options
}

pub(super) fn navigation_button(
    page: Page,
    selected: bool,
    catalog: &Catalog,
    colors: Colors,
    tight: bool,
) -> Button<'static, Message> {
    button(
        text(page.label(catalog))
            .size(if tight { 16 } else { 17 })
            .line_height(Pixels(if tight { 20.0 } else { 23.0 }))
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .padding([if tight { 1 } else { 2 }, 15])
    .style(move |_, state| control_style(colors, state, selected))
    .on_press(Message::SettingsPage(page))
}

pub const OPTIONS_SCROLL: &str = "radiance.settings.options";
const OPTIONS_SCROLL_GAP: f32 = 4.0;
