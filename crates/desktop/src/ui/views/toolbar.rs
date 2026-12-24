use super::*;
use iced::widget::column;
pub(crate) fn toolbar_labels(catalog: &Catalog) -> [&'static str; 4] {
    [
        catalog.pause,
        catalog.resume,
        if std::ptr::eq(catalog, Language::Spanish.catalog()) {
            "Eliminar"
        } else {
            "Delete"
        },
        catalog.properties,
    ]
}

fn toolbar_message(index: usize, app: &App) -> Option<Message> {
    match index {
        0 if app.can_pause() => Some(Message::Pause),
        1 if app.can_resume() => Some(Message::Resume),
        2 if app.can_delete() => Some(Message::ShowDelete),
        3 if !app.has_modal() && app.selected_entry().is_some() => Some(Message::ShowProperties),
        _ => None,
    }
}

fn toolbar_actions(
    app: &App,
    catalog: &Catalog,
    colors: Colors,
    narrow: bool,
) -> Vec<Element<'static, Message>> {
    let labels = toolbar_labels(catalog);
    let layout = app.preferences.history_layout;
    let mut buttons = Vec::with_capacity(4);
    let mut hidden = Vec::new();
    for (index, label) in labels.into_iter().enumerate() {
        let message = toolbar_message(index, app);
        if layout.action(index) {
            let button = if narrow {
                // Preserve room for history at compact widths even when
                // the system font makes a translated action label wider.
                button(short_label(label))
                    .width(Length::FillPortion(1))
                    .height(24)
                    .padding([2, 5])
                    .style(move |_, state| control_style(colors, state, false))
            } else {
                action(label, colors, false)
            };
            buttons.push(button.on_press_maybe(message).into());
        } else if message.is_some() {
            hidden.push(CompactChoice(index, label));
        }
    }
    if !hidden.is_empty() {
        buttons.push(
            pick_list(
                hidden,
                None::<CompactChoice<usize, &'static str>>,
                |choice| match choice.0 {
                    0 => Message::Pause,
                    1 => Message::Resume,
                    2 => Message::ShowDelete,
                    _ => Message::ShowProperties,
                },
            )
            .placeholder(if app.language == Language::Spanish {
                "Más"
            } else {
                "More"
            })
            .text_size(15)
            .style(move |_, status| panel_pick_list(colors, status))
            .menu_style(move |_| panel_pick_menu(colors))
            .handle(picker_icons::handle())
            .padding([2, 5])
            .width(if narrow {
                Length::FillPortion(1)
            } else {
                Length::Shrink
            })
            .into(),
        );
    }
    buttons
}

pub(super) fn download_toolbar<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let brand = row![
        text("Radiance")
            .font(HEADING)
            .size(42)
            .line_height(Pixels(52.0))
            .color(color(colors.text)),
        container(
            text(radiance_http::BUILD_VERSION)
                .size(13)
                .line_height(Pixels(16.0))
                .color(color(colors.muted)),
        )
        .padding(iced::Padding {
            bottom: 7.0,
            ..iced::Padding::ZERO
        }),
    ]
    .spacing(9)
    .align_y(Alignment::End);
    let mut actions = toolbar_actions(app, catalog, colors, false);
    actions.push(icon_control(
        Glyph::LinkAdd,
        catalog.add_url.to_owned(),
        (!app.has_modal()).then_some(Message::ShowAdd),
        false,
        colors,
        IconPlacement::Toolbar { narrow: false },
    ));
    #[cfg(all(feature = "browser", target_os = "linux"))]
    if browser_button_visible(app) {
        actions.push(browser_control(app, catalog, colors, false));
    }
    if compact {
        column![brand, row(actions).spacing(4).wrap().vertical_spacing(2)]
            .spacing(3)
            .into()
    } else {
        row![brand, Space::new().width(Length::Fill)]
            .extend(actions)
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
    }
}

pub(super) fn narrow_toolbar(
    app: &App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let heading = row![
        text("Radiance")
            .font(HEADING)
            .size(23)
            .line_height(Pixels(28.0))
            .color(color(colors.text)),
        container(short_label(radiance_http::BUILD_VERSION))
            .width(Length::Fill)
            .style(move |_| container::Style::default().color(color(colors.muted))),
        icon_control(
            Glyph::LinkAdd,
            catalog.add_url.to_owned(),
            (!app.has_modal()).then_some(Message::ShowAdd),
            false,
            colors,
            IconPlacement::Toolbar { narrow: true },
        ),
    ]
    .align_y(Alignment::Center)
    .spacing(6);

    #[cfg(all(feature = "browser", target_os = "linux"))]
    let heading = if browser_button_visible(app) {
        heading.push(browser_control(app, catalog, colors, true))
    } else {
        heading
    };

    let actions = row(toolbar_actions(app, catalog, colors, true)).spacing(3);
    column![heading, actions].spacing(1).into()
}

pub(super) fn browser_button_visible(app: &App) -> bool {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    {
        app.browser_enabled() && app.browser_panel == crate::app::BrowserPanelMode::Hidden
    }
    #[cfg(not(all(feature = "browser", target_os = "linux")))]
    {
        let _ = app;
        false
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
fn browser_control(
    app: &App,
    catalog: &Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'static, Message> {
    icon_control(
        Glyph::Browser,
        catalog.integrated_browser.to_owned(),
        (!app.has_modal()).then_some(Message::ToggleBrowser),
        false,
        colors,
        IconPlacement::Toolbar { narrow },
    )
}
