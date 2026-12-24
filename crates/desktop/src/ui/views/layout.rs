use super::*;
use iced::widget::column;
pub(super) fn download_view<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    responsive(move |size| {
        download_layout(
            app,
            catalog,
            colors,
            size.width < 640.0,
            size.height < 240.0,
        )
    })
    .into()
}

pub(super) fn download_layout<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
    narrow: bool,
    short: bool,
) -> Element<'a, Message> {
    let toolbar = if narrow {
        narrow_toolbar(app, catalog, colors)
    } else {
        // Only reserve toolbar space for the browser button when it is visible.
        let compact_width = if browser_button_visible(app) {
            844.0
        } else {
            780.0
        };
        responsive(move |size| download_toolbar(app, catalog, colors, size.width < compact_width))
            .height(Length::Shrink)
            .into()
    };
    let top = column![toolbar, hatched_rule(colors)].spacing(if narrow { 2 } else { 16 });

    let quota_notice = app
        .connection_notice()
        .and_then(|value| quota_label(value, app.language));
    #[cfg(all(feature = "browser", target_os = "linux"))]
    let browser_notice = app
        .browser_host_failed
        .then_some(catalog.browser_host_failed);
    #[cfg(not(all(feature = "browser", target_os = "linux")))]
    let browser_notice: Option<&str> = None;
    // Quota warnings must take precedence over a graphical-host failure.
    let status = quota_notice.or(browser_notice).unwrap_or_else(|| {
        if app.engine != crate::runtime::worker::Engine::Real {
            catalog.demo_session
        } else if app.history_is_local() {
            catalog.local_history
        } else {
            catalog.session
        }
    });
    let scheduled: Element<'static, Message> = if app.schedule_queue.is_empty() {
        Space::new().width(0).into()
    } else {
        action(
            if app.language == Language::Spanish {
                "Cola"
            } else {
                "Queue"
            },
            colors,
            false,
        )
        .padding(if narrow { [2, 4] } else { [6, 10] })
        .on_press_maybe((!app.has_modal()).then_some(Message::ShowScheduled))
        .into()
    };
    #[cfg(all(feature = "browser", target_os = "linux"))]
    let waiting = app.replacement_waiting.is_some();
    #[cfg(all(feature = "browser", target_os = "linux"))]
    let waiting_status = app.replacement_waiting.as_ref().map(|prompt| {
        if app.language == Language::Spanish {
            format!("Esperando nuevo enlace: {}", prompt.name)
        } else {
            format!("Waiting for new link: {}", prompt.name)
        }
    });
    #[cfg(all(feature = "browser", target_os = "linux"))]
    let status = waiting_status.as_deref().unwrap_or(status);
    #[cfg(all(feature = "browser", target_os = "linux"))]
    let cancel: Element<'_, Message> = if waiting {
        action(
            if app.language == Language::Spanish {
                "Cancelar"
            } else {
                "Cancel"
            },
            colors,
            false,
        )
        .padding(if narrow { [2, 4] } else { [6, 10] })
        .on_press_maybe((!app.has_modal()).then_some(Message::CancelBrowserReplacement))
        .into()
    } else {
        Space::new().width(0).into()
    };
    #[cfg(not(all(feature = "browser", target_os = "linux")))]
    let cancel: Element<'_, Message> = Space::new().width(0).into();
    let footer = row![
        container(short_label(status))
            .width(Length::Fill)
            .style(move |_| container::Style {
                text_color: Some(color(
                    if quota_notice.is_some() || browser_notice.is_some() {
                        colors.warning
                    } else {
                        colors.muted
                    }
                )),
                ..container::Style::default()
            }),
        cancel,
        scheduled,
        action(catalog.settings, colors, false)
            .padding(if narrow { [2, 6] } else { [6, 10] })
            .on_press_maybe((!app.has_modal()).then_some(Message::Preferences)),
    ]
    .spacing(if narrow { 3 } else { 12 })
    .align_y(Alignment::Center);

    // Keep the history scroll subtree at a stable index across the breakpoint.
    let sidebar: Element<'_, Message> = if narrow {
        Space::new().width(0).into()
    } else {
        sidebar(app, catalog, colors)
    };
    let divider: Element<'_, Message> = if narrow {
        Space::new().width(0).into()
    } else {
        rule::vertical(4)
            .style(move |theme| rule::Style {
                color: color(colors.bar),
                snap: true,
                ..rule::default(theme)
            })
            .into()
    };
    let filters: Element<'_, Message> = if narrow {
        // Keep compact selectors clear of the toolbar rule and the search field.
        container(compact_filters(app, catalog, colors))
            .padding([3, 0])
            .width(Length::Fill)
            .into()
    } else {
        Space::new().height(0).into()
    };
    // Row::push and Column::push omit zero-sized children. Retain these
    // placeholders explicitly so a compact resize keeps the scroll state.
    let main = Row::from_vec(vec![
        sidebar,
        divider,
        history::view(app, catalog, colors, narrow),
    ])
    .width(Length::Fill)
    .height(Length::Fill);
    let body = Column::from_vec(vec![filters, main.into()])
        .width(Length::Fill)
        .height(Length::Fill);
    container(
        top.push(body)
            .push(footer)
            .spacing(if narrow { 3 } else { 16 }),
    )
    // On exceptionally short compact windows, recover outer whitespace
    // instead of squeezing the filter margins or the history viewport.
    .padding(if narrow {
        [if short { 3 } else { 5 }, 8]
    } else {
        [20, 26]
    })
    .width(Length::Fill)
    .height(Length::Fill)
    // Materialize the backdrop as a full-window primitive. Software renderers
    // must redraw it together with every themed widget, not just damaged rows.
    .style(move |_| container::Style::default().background(color(colors.background)))
    .into()
}
