//! Pointer and keyboard activation resolve the same capability-checked menu entries.
use super::*;
use iced::widget::{Column, scrollable};
use radiance_desktop::{browser_bridge::CHROME_TAB_LIMIT, browser_chrome::labels::safe_label};
use state::Menu;

pub(super) fn actions(
    menu: Menu,
    s: &ChromeSnapshot,
    p: &ProfileCatalog,
    available: bool,
) -> Vec<Option<Effect>> {
    match menu {
        Menu::Tab(id) => {
            let Some(tab) = s.tabs.iter().find(|t| t.id == id) else {
                return vec![];
            };
            let mut a = vec![
                Some(ChromeAction::Close(id)),
                (s.tabs.len() > 1).then_some(ChromeAction::CloseOthers(id)),
                if tab.pin_id.is_some() {
                    Some(ChromeAction::Unpin(id))
                } else {
                    tab.can_pin.then_some(ChromeAction::Pin(id))
                },
            ];
            if tab.pin_id.is_some() {
                a.push(tab.can_hibernate.then_some(ChromeAction::Hibernate(id)));
            }
            a.into_iter()
                .map(|action| action.map(Effect::Action))
                .collect()
        }
        Menu::Profiles => {
            let enabled = available && s.tabs.len() < CHROME_TAB_LIMIT;
            std::iter::once(None)
                .chain(p.profiles().iter().map(|p| Some(p.id())))
                .map(|id| enabled.then_some(Effect::Action(ChromeAction::Add(id))))
                .chain(std::iter::once(Some(Effect::ManageProfiles)))
                .collect()
        }
    }
}
pub(super) fn step(actions: &[Option<Effect>], current: Option<usize>, by: i8) -> Option<usize> {
    let len = actions.len();
    if len == 0 {
        return None;
    }
    let from = current.map_or(if by < 0 { 0 } else { len - 1 }, |i| i.min(len - 1));
    (1..=len)
        .map(|n| {
            if by < 0 {
                (from + len - n) % len
            } else {
                (from + n) % len
            }
        })
        .find(|&i| actions[i].is_some())
}
pub(super) fn view<'a>(
    menu: Menu,
    choice: Option<usize>,
    v: View<'a>,
    width: f32,
    height: f32,
) -> Element<'a, Event> {
    let c = v.colors;
    let l = v.language.catalog();
    let actions = actions(menu, v.snapshot, v.profiles, v.catalog_available);
    let item = |idx: usize, el: Element<'a, Event>| -> Element<'a, Event> {
        let action = actions[idx].as_ref().and_then(|e| match e {
            Effect::Action(a) => Some(Event::Action(a.clone())),
            Effect::ManageProfiles => Some(Event::ManageProfiles),
            _ => None,
        });
        button(el)
            .padding([5, 8])
            .width(Length::Fill)
            .on_press_maybe(action)
            .style(move |_, s| ui::views::control_style(c, s, choice == Some(idx)))
            .into()
    };
    let mut rows = Column::new().spacing(2);
    match menu {
        Menu::Tab(id) => {
            if let Some(tab) = v.snapshot.tabs.iter().find(|t| t.id == id) {
                let labels = [
                    l.browser_ui_close_tab.as_ref(),
                    l.browser_ui_close_other_tabs.as_ref(),
                    if tab.pin_id.is_some() {
                        l.browser_ui_unpin_tab.as_ref()
                    } else {
                        l.browser_ui_pin_tab.as_ref()
                    },
                    l.browser_ui_hibernate_tab.as_ref(),
                ];
                for (idx, label) in labels.into_iter().take(actions.len()).enumerate() {
                    rows = rows.push(item(idx, text(label).size(13).into()));
                }
            }
        }
        Menu::Profiles => {
            let choices =
                std::iter::once((None, l.browser_ui_temporary_profile.as_ref(), c.action)).chain(
                    v.profiles
                        .profiles()
                        .iter()
                        .map(|p| (Some(p.id()), p.name(), p.color().rgb())),
                );
            for (idx, (id, name, accent)) in choices.enumerate() {
                let label = row![
                    controls::swatch(accent, 6., 14.),
                    text(safe_label(name)).size(13),
                    Space::new().width(Length::Fill),
                    text(if id == v.profiles.default_id() {
                        "✓"
                    } else {
                        ""
                    })
                    .size(13)
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                rows = rows.push(item(idx, label.into()));
            }
            rows = rows
                .push(
                    container(Space::new())
                        .width(Length::Fill)
                        .height(1)
                        .style(move |_| container::Style::default().background(color(c.rule))),
                )
                .push(item(
                    actions.len() - 1,
                    text(l.browser_ui_manage_profiles.as_ref()).size(13).into(),
                ));
        }
    }
    container(scrollable(rows).style(ui::views::flat_scrollbar(c)))
        .max_height(height.min(300.))
        .width(width)
        .padding(4)
        .style(move |_| controls::card(c))
        .into()
}
