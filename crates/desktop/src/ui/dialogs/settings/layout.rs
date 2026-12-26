use super::{
    Editor, Page,
    appearance::{graphics, text_size_controls, theme},
    browser::browser,
    categories::categories,
    connection::connection,
    controls::{back_button, named_step_button},
    downloads::downloads,
    general::general,
    notifications::notifications,
};
use crate::{
    app::Message,
    color,
    ui::views::{HEADING, control_style, flat_panel, flat_scrollbar},
    ui::{
        components::hatched_rule,
        interaction::{Role, Semantic, control},
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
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
            )
        } else {
            wide(
                editor,
                catalog,
                colors,
                site_rules,
                size.height < 500.0,
                ((size.width - 130.0).max(0.0) * 2.0 / 3.0 - 24.0).max(0.0),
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
    let mut navigation = column![hatched_rule(colors)].spacing(if tight { 1 } else { 2 });
    for page in Page::ALL {
        navigation = navigation.push(control(
            navigation_button(page, editor.page == page, catalog, colors, tight),
            Some(Message::SettingsPage(page)),
            Semantic::new(
                format!("settings.page.{page:?}"),
                Role::Button,
                page.label(catalog).as_ref(),
            )
            .selected(editor.page == page),
            colors,
        ));
    }
    let options = options_panel(editor, catalog, colors, false, site_rules, width);
    let body = row![
        scrollable(navigation)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
        options_scroll(options, editor.page)
            .width(Length::FillPortion(2))
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
    ]
    .spacing(22)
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
) -> Element<'a, Message> {
    let current = Page::ALL
        .iter()
        .position(|&page| page == editor.page)
        .unwrap_or_default();
    let direction = |label, id, delta: usize| {
        let index = (current + delta) % Page::ALL.len();
        named_step_button(
            label,
            Page::ALL[index].label(catalog).as_ref(),
            id,
            Some(Message::SettingsPage(Page::ALL[index])),
            colors,
        )
    };
    let navigation = row![
        back_button(catalog, colors, true),
        direction("‹", "settings.page.previous", Page::ALL.len() - 1),
        text(editor.page.label(catalog))
            .size(16)
            .line_height(Pixels(19.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill)
            .align_x(Alignment::Center),
        direction("›", "settings.page.next", 1),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let mut content = column![navigation].spacing(6);
    if editor.page == Page::Graphics {
        // Keep the control needed to undo a large scale outside the scroll pane.
        content = content.push(text_size_controls(editor, catalog, colors, true));
    }
    content = content.push(
        options_scroll(
            options_panel(editor, catalog, colors, true, site_rules, width),
            editor.page,
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(flat_scrollbar(colors)),
    );
    container(content)
        .padding(8)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(flat_panel(colors))
        .into()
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
) -> iced::widget::Column<'a, Message> {
    let selected = match editor.page {
        Page::General => general(editor, catalog, colors, width),
        Page::Downloads => downloads(editor, catalog, colors),
        Page::Connection => connection(editor, catalog, colors),
        Page::Credentials => {
            super::super::credentials::settings(site_rules.0, site_rules.1, catalog, colors)
        }
        Page::Browser => browser(editor, catalog, colors, width),
        Page::Notifications => notifications(editor, catalog, colors, compact),
        Page::Theme => theme(editor, catalog, colors, width),
        Page::Graphics => graphics(editor, catalog, colors, compact),
        Page::Categories => categories(editor, catalog, colors),
    };
    let mut options = column![hatched_rule(colors), selected]
        .width(Length::Fill)
        .spacing(10)
        .padding([0, 4]);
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

pub(super) fn navigation_button(
    page: Page,
    selected: bool,
    catalog: &Catalog,
    colors: Colors,
    tight: bool,
) -> Button<'static, Message> {
    button(
        text(page.label(catalog))
            .size(if tight { 17 } else { 20 })
            .line_height(Pixels(if tight { 21.0 } else { 25.0 }))
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .padding([if tight { 1 } else { 2 }, 15])
    .style(move |_, state| control_style(colors, state, selected))
    .on_press(Message::SettingsPage(page))
}

pub const OPTIONS_SCROLL: &str = "radiance.settings.options";
const OPTIONS_SCROLL_GAP: f32 = 4.0;
