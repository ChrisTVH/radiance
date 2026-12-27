//! Only ephemeral UI state: identities, sessions and page capabilities belong to the controller.
use super::*;
use iced::widget::{image, operation};
use radiance_platform::browser_client::{BrowserMemory, BrowserMemorySource};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::host) enum Menu {
    Tab(u64),
    Profiles,
}

#[derive(Clone)]
pub(in crate::host) enum Event {
    Edit(u64, String),
    Submit(u64),
    Action(ChromeAction),
    ToggleExpanded,
    ToggleNativeMode,
    Hide,
    ManageProfiles,
    Menu(Menu),
    KeyboardMenu(Menu, f32, bool),
    FocusTab(u64),
    MenuStep(i8, bool),
    MenuChoose(bool),
    Anchor(f32),
    Dismiss,
    Shortcut(ShortcutAction),
    Enter(u64),
    Leave(u64),
    Hover(u64, u64),
    Memory(u64, Option<BrowserMemory>),
}
impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Browser chrome event")
    }
}
#[derive(Debug, Clone)]
pub(in crate::host) enum Effect {
    Action(ChromeAction),
    ToggleExpanded,
    ToggleNativeMode,
    Hide,
    ManageProfiles,
}

struct Draft {
    text: String,
    origin: String,
    submitted: bool,
}
#[derive(Default)]
pub(in crate::host) struct State {
    drafts: HashMap<u64, Draft>,
    restored: HashMap<u64, String>,
    pub(super) choice: Option<usize>,
    menu_return: bool,
    icons: HashMap<u64, (Vec<u8>, image::Handle)>,
    pub(super) menu: Option<Menu>,
    pub(super) anchor: f32,
    over: Option<u64>,
    pub(super) hovered: Option<u64>,
    ticket: u64,
    warm: Option<Instant>,
    pub(super) memory: Option<Option<BrowserMemory>>,
    history_search: Option<(i32, bool)>,
}
pub(super) fn input_id(id: u64) -> String {
    format!("radiance-browser-address-{id}")
}
impl State {
    /// Keep the last valid split search geometry when the history is hidden.
    /// The viewport transport uses text-scaled pixels; Iced lays widgets out
    /// in unscaled logical pixels.
    pub(in crate::host) fn measure_history_search(
        &mut self,
        search: Option<(i32, bool)>,
        text_scale: f32,
    ) {
        if let Some((width, compact)) = search
            && width > 0
            && text_scale.is_finite()
            && text_scale > 0.
        {
            self.history_search = Some((
                (width as f32 / text_scale).round().clamp(1., 8192.) as i32,
                compact,
            ));
        }
    }
    pub(in crate::host) fn history_search(&self) -> Option<(i32, bool)> {
        self.history_search
    }
    pub(in crate::host) fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
    pub(in crate::host) fn sync(&mut self, snapshot: &ChromeSnapshot) {
        let has = |id: u64| snapshot.tabs.iter().any(|t| t.id == id);
        self.drafts.retain(|id, _| has(*id));
        self.restored.retain(|id, _| has(*id));
        self.icons.retain(|id, _| has(*id));
        for tab in &snapshot.tabs {
            if tab.has_page
                && !tab.uri.is_empty()
                && self.drafts.get(&tab.id).is_some_and(|draft| {
                    draft.origin != tab.uri || (draft.submitted && draft.text == tab.uri)
                })
            {
                self.drafts.remove(&tab.id);
            }
            if tab.has_page || tab.restorable || tab.pin_id.is_some() {
                self.restored.remove(&tab.id);
            } else if !tab.uri.is_empty() {
                // Unpinning a cold record produces a local editable address.
                // Never send it through the bootstrap or navigate automatically.
                self.restored.insert(tab.id, tab.uri.clone());
            }
            if let Some(rgba) = tab.icon.as_ref().filter(|b| b.len() == 16 * 16 * 4) {
                if self.icons.get(&tab.id).is_none_or(|(old, _)| old != rgba) {
                    self.icons.insert(
                        tab.id,
                        (rgba.clone(), image::Handle::from_rgba(16, 16, rgba.clone())),
                    );
                }
            } else {
                self.icons.remove(&tab.id);
            }
        }
        if self.over.is_some_and(|id| !has(id)) {
            self.hide_hover();
        }
        if matches!(self.menu,Some(Menu::Tab(id)) if !has(id)) {
            self.menu = None;
            self.choice = None;
            self.menu_return = false;
        }
    }
    pub(super) fn icon(&self, id: u64) -> Option<image::Handle> {
        self.icons.get(&id).map(|(_, handle)| handle.clone())
    }
    pub(super) fn draft<'a>(&'a self, t: &'a ChromeTab) -> &'a str {
        self.drafts
            .get(&t.id)
            .map(|draft| draft.text.as_str())
            .or_else(|| self.restored.get(&t.id).map(String::as_str))
            .unwrap_or(&t.uri)
    }
    fn hide_hover(&mut self) {
        if self.hovered.take().is_some() {
            self.warm = Some(Instant::now());
        }
        self.over = None;
        self.ticket = self
            .ticket
            .checked_add(1)
            .expect("hover generation exhausted");
        self.memory = None;
    }
    /// Retire UI values and all pending work without reusing hover identities.
    /// Tab IDs can be reused by a later workspace, so an old timer or memory
    /// sample must also carry a retired generation before it reaches update.
    pub(in crate::host) fn reset(&mut self) {
        let ticket = self
            .ticket
            .checked_add(1)
            .expect("hover generation exhausted");
        *self = Self {
            ticket,
            history_search: self.history_search,
            ..Self::default()
        };
    }
    pub(in crate::host) fn dismiss(&mut self) {
        self.menu = None;
        self.choice = None;
        self.menu_return = false;
        self.hide_hover();
        self.warm = None;
    }
    pub(in crate::host) fn update(
        &mut self,
        event: Event,
        s: &ChromeSnapshot,
        p: &ProfileCatalog,
        memory_source: Option<BrowserMemorySource>,
    ) -> (Option<Effect>, Task<Event>) {
        let find = |id| s.tabs.iter().find(|t| t.id == id);
        let effect = match event {
            Event::Edit(id, value) => {
                if Some(id) == s.active
                    && value.len() <= radiance_desktop::browser_bridge::CHROME_ADDRESS_LIMIT
                    && !value.chars().any(char::is_control)
                    && let Some(tab) = find(id)
                {
                    let draft = self.drafts.entry(id).or_insert_with(|| Draft {
                        text: String::new(),
                        origin: tab.uri.clone(),
                        submitted: false,
                    });
                    draft.text = value;
                    draft.submitted = false;
                }
                None
            }
            Event::Submit(id) => find(id).filter(|_| Some(id) == s.active).and_then(|tab| {
                let action = ChromeAction::Navigate {
                    id,
                    text: self.draft(tab).trim().to_owned(),
                };
                if !action.valid() {
                    return None;
                }
                // A rejected URL or failed native start must leave the editable
                // text intact. Only a subsequent committed page clears it.
                let draft = self.drafts.entry(id).or_insert_with(|| Draft {
                    text: self.restored.get(&id).unwrap_or(&tab.uri).clone(),
                    origin: tab.uri.clone(),
                    submitted: false,
                });
                draft.submitted = true;
                Some(Effect::Action(action))
            }),
            Event::Action(a) => {
                self.dismiss();
                Some(Effect::Action(a))
            }
            Event::ToggleExpanded => {
                self.dismiss();
                Some(Effect::ToggleExpanded)
            }
            Event::ToggleNativeMode => {
                self.dismiss();
                Some(Effect::ToggleNativeMode)
            }
            Event::Hide => {
                self.dismiss();
                Some(Effect::Hide)
            }
            Event::ManageProfiles => {
                self.dismiss();
                Some(Effect::ManageProfiles)
            }
            Event::Menu(m) => {
                self.hide_hover();
                self.menu = Some(m);
                self.choice = None;
                self.menu_return = false;
                None
            }
            Event::KeyboardMenu(menu, anchor, available) => {
                let actions = menus::actions(menu, s, p, available);
                if let Some(index) = menus::step(&actions, None, 1) {
                    self.hide_hover();
                    self.menu = Some(menu);
                    self.anchor = anchor;
                    self.choice = Some(index);
                    self.menu_return = true;
                    return (None, ui::focus::target(menus::item_id(menu, index, s, p)));
                }
                None
            }
            Event::FocusTab(id) if self.menu.is_none() && find(id).is_some() => {
                // Manual tab activation: traversing the strip never wakes a
                // suspended page or starts a cold WebKit session.
                return (None, ui::focus::target(strip::tab_id(id)));
            }
            Event::MenuStep(step, available) => {
                if let Some(menu) = self.menu {
                    let actions = menus::actions(menu, s, p, available);
                    self.choice = menus::step(&actions, self.choice, step);
                    if let Some(index) = self.choice {
                        return (None, ui::focus::target(menus::item_id(menu, index, s, p)));
                    }
                }
                None
            }
            Event::MenuChoose(available) => {
                if let (Some(menu), Some(i)) = (self.menu, self.choice)
                    && let Some(Some(effect)) =
                        menus::actions(menu, s, p, available).get(i).cloned()
                {
                    self.dismiss();
                    Some(effect)
                } else {
                    None
                }
            }
            Event::Anchor(x) => {
                self.anchor = x;
                None
            }
            Event::Dismiss => {
                let restore = if self.menu_return {
                    self.menu.map(|menu| match menu {
                        Menu::Tab(id) => strip::tab_id(id),
                        Menu::Profiles => strip::ADD_TAB.to_owned(),
                    })
                } else {
                    None
                };
                self.dismiss();
                if let Some(target) = restore {
                    return (None, ui::focus::target(target));
                }
                None
            }
            Event::Shortcut(a) => return self.shortcut(a, s, p),
            Event::Enter(id) if self.menu.is_none() && find(id).is_some() => {
                self.hide_hover();
                self.over = Some(id);
                let ticket = self.ticket;
                let delay = if self
                    .warm
                    .is_some_and(|i| i.elapsed() <= Duration::from_millis(300))
                {
                    Duration::ZERO
                } else {
                    Duration::from_millis(450)
                };
                return (
                    None,
                    Task::perform(async move { tokio::time::sleep(delay).await }, move |_| {
                        Event::Hover(id, ticket)
                    }),
                );
            }
            Event::Leave(id) if self.over == Some(id) => {
                self.hide_hover();
                None
            }
            Event::Hover(id, ticket) if self.over == Some(id) && self.ticket == ticket => {
                self.hovered = Some(id);
                if find(id).is_some_and(|t| t.has_page && !t.dormant) {
                    let Some(source) = memory_source else {
                        self.memory = Some(None);
                        return (None, Task::none());
                    };
                    return (
                        None,
                        Task::perform(
                            async move {
                                tokio::task::spawn_blocking(move || source.sample())
                                    .await
                                    .ok()
                                    .flatten()
                            },
                            move |sample| Event::Memory(ticket, sample),
                        ),
                    );
                }
                None
            }
            Event::Memory(ticket, sample) if self.ticket == ticket => {
                self.memory = Some(sample);
                None
            }
            _ => None,
        };
        (effect, Task::none())
    }
    pub(in crate::host) fn focus_address(s: &ChromeSnapshot) -> Task<Event> {
        if let Some(id) = s.active.filter(|id| s.tabs.iter().any(|t| t.id == *id)) {
            let id = input_id(id);
            ui::focus::target(id.clone()).chain(operation::select_all(id))
        } else {
            Task::none()
        }
    }
    pub(in crate::host) fn shortcut(
        &mut self,
        a: ShortcutAction,
        s: &ChromeSnapshot,
        p: &ProfileCatalog,
    ) -> (Option<Effect>, Task<Event>) {
        if self.menu_open() {
            return (None, Task::none());
        }
        let tab = s.tabs.iter().find(|t| Some(t.id) == s.active);
        use ShortcutAction::*;
        let effect = match a {
            NewTab => Some(Effect::Action(ChromeAction::Add(p.default_id()))),
            Expand => Some(Effect::ToggleExpanded),
            FocusAddress => return (None, Self::focus_address(s)),
            Reload => tab
                .filter(|t| t.has_page)
                .map(|t| Effect::Action(ChromeAction::Reload(t.id))),
            Back => tab
                .filter(|t| t.can_back)
                .map(|t| Effect::Action(ChromeAction::Back(t.id))),
            Forward => tab
                .filter(|t| t.can_forward)
                .map(|t| Effect::Action(ChromeAction::Forward(t.id))),
            CloseTab => tab.map(|t| Effect::Action(ChromeAction::Close(t.id))),
            ZoomIn | ZoomOut | ZoomReset => tab
                .filter(|t| t.has_page && !t.dormant && !t.restorable)
                .map(|t| {
                    Effect::Action(match a {
                        ZoomIn => ChromeAction::ZoomIn(t.id),
                        ZoomOut => ChromeAction::ZoomOut(t.id),
                        ZoomReset => ChromeAction::ZoomReset(t.id),
                        _ => unreachable!("page zoom action"),
                    })
                }),
            other => {
                let n = s.tabs.len();
                if n == 0 {
                    return (None, Task::none());
                }
                let pos = s.tabs.iter().position(|t| Some(t.id) == s.active);
                let index = match other {
                    NextTab => Some(pos.map_or(0, |i| (i + 1) % n)),
                    PreviousTab => Some(pos.map_or(n - 1, |i| (i + n - 1) % n)),
                    LastTab => Some(n - 1),
                    a => a.tab_position(),
                };
                index
                    .and_then(|i| s.tabs.get(i))
                    .map(|t| Effect::Action(ChromeAction::Select(t.id)))
            }
        };
        (effect, Task::none())
    }
}
