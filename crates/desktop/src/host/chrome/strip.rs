//! Tab strip, noninteractive hover cards, and scoped tab/profile menus.
use super::*;
use crate::ui::{dialogs::picker_icons::Glyph, interaction::control};
use iced::widget::column;
use iced::widget::{Row, image, scrollable, tooltip};
use radiance_desktop::browser_chrome::labels::{document_title, domain, safe_label};
use radiance_desktop::i18n::render;
use radiance_platform::browser_client::BrowserMemory;
use state::Menu;

pub(super) const ADD_TAB: &str = "radiance-browser-add-tab";
const TAB_LIST: &str = "radiance-browser-tab-list";

pub(super) fn tab_id(id: u64) -> String {
    format!("radiance-browser-tab-{id}")
}

pub(super) fn header<'a>(state: &'a State, v: View<'a>) -> Element<'a, Event> {
    let c = v.colors;
    let l = v.language.catalog();
    responsive(move |size| {
        let tabs = &v.snapshot.tabs;
        let pins = tabs.iter().filter(|t| t.pin_id.is_some()).count();
        let ordinary = tabs.len() - pins;
        let slot =
            ((size.width - 161. - pins as f32 * 44.) / (ordinary.max(1) as f32)).clamp(96., 192.);
        let mut strip = Row::new().spacing(3).align_y(Alignment::Center);
        for (i, t) in tabs.iter().enumerate() {
            strip = strip.push(tab_button(state, v, t, slot));
            if !(t.pin_id.is_some() && tabs.get(i + 1).is_some_and(|next| next.pin_id.is_some())) {
                let ink = if v.snapshot.active == Some(t.id) {
                    c.background
                } else {
                    c.rule
                };
                strip = strip.push(container(controls::swatch(ink, 1., 20.)).padding([0, 3]));
            }
        }
        if v.awaiting_inventory() {
            strip = strip.push(placeholder(v, slot));
            strip = strip.push(container(controls::swatch(c.background, 1., 20.)).padding([0, 3]));
        }
        let add = controls::square(
            Glyph::BrowserPlus.text(24.),
            36.,
            (!v.blocked
                && v.ready
                && v.catalog_available
                && tabs.len() < radiance_desktop::browser_bridge::CHROME_TAB_LIMIT)
                .then_some(Event::Action(ChromeAction::Add(v.profiles.default_id()))),
            Semantic::new(ADD_TAB, Role::Button, l.browser_ui_new_tab.as_ref())
                .expanded(state.menu == Some(Menu::Profiles)),
            c,
        );
        let add: Element<_> = if v.blocked {
            add
        } else {
            mouse_area(add)
                .on_right_press(Event::Menu(Menu::Profiles))
                .into()
        };
        strip = strip.push(controls::hint(add, l.browser_ui_new_tab_hint.as_ref(), c));
        let tabs = describe(
            scrollable(strip)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(3).scroller_width(3),
                ))
                .width(Length::Fill),
            Semantic::new(TAB_LIST, Role::TabList, l.browser_ui_navigation.as_ref()),
        );
        let expand_label = if v.expanded {
            l.browser_ui_exit_full_view.as_ref()
        } else {
            l.browser_ui_open_full_view.as_ref()
        };
        let expand = controls::hint(
            controls::square(
                (if v.expanded {
                    Glyph::Restore
                } else {
                    Glyph::Expand
                })
                .text(24.),
                34.,
                (!v.blocked).then_some(Event::ToggleExpanded),
                Semantic::new("radiance-browser-expand", Role::Button, expand_label)
                    .expanded(v.expanded),
                c,
            ),
            expand_label,
            c,
        );
        let close = controls::hint(
            controls::square(
                Glyph::Sidebar.text(24.),
                34.,
                (!v.blocked).then_some(Event::Hide),
                Semantic::new(
                    "radiance-browser-hide",
                    Role::Button,
                    l.browser_ui_hide_browser.as_ref(),
                ),
                c,
            ),
            l.browser_ui_hide_browser.as_ref(),
            c,
        );
        let mode_label = if !v.native_available {
            l.browser_ui_native_mode_unavailable.as_ref()
        } else if v.native_mode {
            l.browser_ui_native_mode_disable.as_ref()
        } else {
            l.browser_ui_native_mode_enable.as_ref()
        };
        let mode = controls::hint(
            controls::square(
                Glyph::PointerDown.text(24.).color(color(if v.native_mode {
                    c.error
                } else {
                    c.success
                })),
                34.,
                (!v.blocked && v.native_available).then_some(Event::ToggleNativeMode),
                Semantic::new("radiance-browser-download-mode", Role::Button, mode_label),
                c,
            ),
            mode_label,
            c,
        );
        row![tabs, mode, expand, close]
            .spacing(2)
            .align_y(Alignment::Center)
            .height(u32::from(geometry::HEADER_HEIGHT))
            .into()
    })
    .height(u32::from(geometry::HEADER_HEIGHT))
    .into()
}
// Render the normal selected-tab geometry without manufacturing a tab ID,
// dispatching an action, or exposing the protected inventory prematurely.
fn placeholder<'a>(v: View<'a>, width: f32) -> Element<'a, Event> {
    let c = v.colors;
    let l = v.language.catalog();
    let title = l.browser_ui_new_tab.as_ref();
    let label =
        ui::dialogs::marquee::ellipsized_label(title.to_owned(), 13., 18., Some(color(c.text)))
            .map(|_| Event::Dismiss);
    let line = row![Glyph::Globe.text(16.).color(color(c.text)), label]
        .spacing(6)
        .align_y(Alignment::Center);
    let select = tab_select(
        line,
        None,
        Semantic::new("radiance-browser-pending-tab", Role::Tab, title)
            .parent(TAB_LIST)
            .selected(true),
        c,
    );
    let close = controls::square(
        text("×").size(16),
        34.,
        None,
        Semantic::new(
            "radiance-browser-pending-close",
            Role::Button,
            format!("{}: {title}", l.browser_ui_close_tab.as_ref()),
        ),
        c,
    );
    let body = row![select, close].align_y(Alignment::Center);
    tab_shell(body, ordinary_width(width, title), c.panel, c.action).into()
}

fn tab_select<'a>(
    line: Row<'a, Event>,
    action: Option<Event>,
    semantic: Semantic,
    c: Colors,
) -> Element<'a, Event> {
    control(
        button(container(line).center(Length::Fill))
            .padding([0, 6])
            .width(Length::Fill)
            .height(u32::from(geometry::TOOLBAR_HEIGHT))
            .clip(true)
            .style(move |_, s| ui::views::control_style(c, s, false)),
        action,
        semantic,
        c,
    )
}

fn tab_shell<'a>(
    body: Row<'a, Event>,
    width: f32,
    background: [u8; 3],
    accent: [u8; 3],
) -> iced::widget::Container<'a, Event> {
    let bar = container(Space::new())
        .height(2)
        .width(Length::Fill)
        .style(move |_| container::Style::default().background(color(accent)));
    container(column![body, bar])
        .width(width)
        .style(move |_| container::Style::default().background(color(background)))
}

fn ordinary_width(width: f32, title: &str) -> f32 {
    width.min((title.chars().count().min(15) as f32 * 8. + 72.).clamp(96., 192.))
}

fn tab_button<'a>(
    state: &'a State,
    v: View<'a>,
    t: &'a ChromeTab,
    width: f32,
) -> Element<'a, Event> {
    let c = v.colors;
    let l = v.language.catalog();
    let selected = v.snapshot.active == Some(t.id);
    let accent = t
        .profile_id
        .and_then(|id| v.profiles.get(id))
        .map_or(c.action, |p| p.color().rgb());
    let pinned = t.pin_id.is_some();
    let title = document_title(Some(&t.title), Some(&t.uri), l.browser_ui_new_tab.as_ref());
    let icon: Element<_> = if let Some(h) = state.icon(t.id) {
        image(h)
            .width(16)
            .height(16)
            .opacity(if t.dormant { 0.5_f32 } else { 1.0_f32 })
            .into()
    } else {
        (if t.loading {
            Glyph::Refresh
        } else {
            Glyph::Globe
        })
        .text(16.)
        .color(color(if !t.dormant && (selected || pinned) {
            c.text
        } else {
            c.muted
        }))
        .into()
    };
    let mut line = Row::new().spacing(6).align_y(Alignment::Center).push(icon);
    if !pinned {
        line = line.push(
            ui::dialogs::marquee::ellipsized_label(
                title.clone(),
                13.,
                18.,
                Some(color(if selected && !t.dormant {
                    c.text
                } else {
                    c.muted
                })),
            )
            .map(|_| Event::Dismiss),
        );
    }
    let select = tab_select(
        line,
        (!v.blocked).then_some(Event::Action(ChromeAction::Select(t.id))),
        Semantic::new(tab_id(t.id), Role::Tab, title.clone())
            .parent(TAB_LIST)
            .selected(selected),
        c,
    );
    let mut body = row![select].align_y(Alignment::Center);
    if !pinned {
        body = body.push(controls::square(
            text("×").size(16),
            34.,
            (!v.blocked).then_some(Event::Action(ChromeAction::Close(t.id))),
            Semantic::new(
                format!("radiance-browser-close-tab-{}", t.id),
                Role::Button,
                format!("{}: {title}", l.browser_ui_close_tab.as_ref()),
            ),
            c,
        ));
    }
    let bar_color = if !selected && !pinned {
        c.background
    } else if t.dormant {
        Colors {
            action: c.muted,
            ..c
        }
        .blend(
            Colors {
                action: accent,
                ..c
            },
            0.4,
        )
        .action
    } else {
        accent
    };
    let control = tab_shell(
        body,
        if pinned {
            40.
        } else {
            ordinary_width(width, &title)
        },
        if selected || pinned {
            c.panel
        } else {
            c.background
        },
        bar_color,
    );
    if v.blocked {
        return control.into();
    }
    let control = mouse_area(control)
        .on_right_press(Event::Menu(Menu::Tab(t.id)))
        .on_middle_press(Event::Action(ChromeAction::Close(t.id)))
        .on_enter(Event::Enter(t.id))
        .on_exit(Event::Leave(t.id));
    let open = state.hovered == Some(t.id) && !state.menu_open();
    let card: Element<'a, Event> = if open {
        hover(state, v, t, title)
    } else {
        Space::new().into()
    };
    // Preserve mouse-area and tooltip state across timer completion; replacing the
    // widget tree under a stationary cursor would repeatedly restart the delay.
    tooltip(control, card, tooltip::Position::Bottom)
        .gap(6)
        .padding(6)
        .delay(if open {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_secs(86400)
        })
        .style(move |_| controls::card(c))
        .into()
}
fn hover<'a>(state: &State, v: View<'a>, t: &ChromeTab, title: String) -> Element<'a, Event> {
    let c = v.colors;
    let l = v.language.catalog();
    let mut rows = column![text(title).size(13).color(color(c.text))].spacing(3);
    if let Some(host) = domain(&t.uri) {
        rows = rows.push(text(host).size(12).color(color(c.muted)));
    }
    if let Some(p) = t.profile_id.and_then(|id| v.profiles.get(id)) {
        rows = rows.push(
            text(render(
                l.browser_ui_profile_label.as_ref(),
                &[("name", &safe_label(p.name()))],
            ))
            .size(12),
        );
    }
    let memory = if t.dormant {
        l.browser_ui_memory_hibernated.to_string()
    } else if t.restorable {
        l.browser_ui_memory_suspended.to_string()
    } else if !t.has_page {
        l.browser_ui_memory_unloaded.to_string()
    } else {
        match state.memory {
            None => l.browser_ui_web_memory_measuring.to_string(),
            Some(None) => l.browser_ui_web_memory_unavailable.to_string(),
            Some(Some(sample)) => {
                let (kib, metric) = match sample {
                    BrowserMemory::PssKiB(n) => (n, "PSS"),
                    BrowserMemory::RssKiB(n) => (n, "RSS"),
                };
                render(
                    l.browser_ui_web_memory_total.as_ref(),
                    &[
                        (
                            "size",
                            &v.language
                                .format_byte_size(kib.saturating_mul(1024), v.units),
                        ),
                        ("metric", metric),
                    ],
                )
            }
        }
    };
    container(rows.push(text(memory).size(12)))
        .max_width(268)
        .into()
}
