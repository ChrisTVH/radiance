//! Persistent browser controls owned by Iced. Only the page slot is native.
mod address_preview;
mod controls;
mod geometry;
pub(super) use geometry::{page_size, regular};
pub(super) use scope::PAGE;
mod home;
mod menus;
mod scope;
mod state;
mod strip;
#[cfg(test)]
mod tests;

use crate::{
    color,
    ui::{
        self,
        interaction::{Role, Semantic, describe},
    },
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{
        Space, button, column, container, mouse_area, opaque, pin, responsive, row, stack, text,
    },
};
use radiance_browser::{ProfileCatalog, ShortcutAction, ShortcutSet};
use radiance_desktop::{
    browser_bridge::{ChromeAction, ChromeSnapshot, ChromeTab},
    i18n::{ByteUnits, Language},
    theme::Colors,
};
pub(super) use state::{Effect, Event, State};

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub snapshot: &'a ChromeSnapshot,
    pub profiles: &'a ProfileCatalog,
    pub language: &'a Language,
    pub colors: Colors,
    pub expanded: bool,
    pub native_mode: bool,
    pub native_available: bool,
    /// Match the original browser's 640 logical-pixel responsive breakpoint.
    pub regular: bool,
    pub blocked: bool,
    pub ready: bool,
    pub catalog_available: bool,
    pub notice: Option<&'a str>,
    pub shortcuts: &'a ShortcutSet,
    pub units: ByteUnits,
    pub history_search: Option<(i32, bool)>,
}

impl<'a> View<'a> {
    // A visual-only empty tab keeps the chrome stable while its protected
    // inventory is being loaded. It is not a navigable or persisted tab.
    fn awaiting_inventory(self) -> bool {
        !self.ready && self.snapshot.tabs.is_empty()
    }

    fn active(self) -> Option<&'a ChromeTab> {
        self.snapshot
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == self.snapshot.active)
    }
}

pub(super) fn view<'a, M: 'a>(
    state: &'a State,
    v: View<'a>,
    page: Option<Element<'a, M>>,
    emit: fn(Event) -> M,
) -> Element<'a, M> {
    let native = page.is_some();
    let metrics = geometry::Metrics::new(v.regular);
    let header = column![strip::header(state, v), controls::hatch(v.colors)]
        .spacing(u32::from(metrics.hatch_gap));
    let inner: Element<'a, M> = if let Some(page) = page {
        // This is the Iced-owned region only. WebKit's document has its own
        // semantic source and is not represented by this frame widget.
        let page = describe(
            page,
            Semantic::new(
                crate::host::surface::PAGE_FOCUS,
                Role::Region,
                v.language.catalog().browser_ui_window_title.as_ref(),
            ),
        );
        let page = container(page)
            .id(scope::PAGE)
            .width(Length::Fill)
            .height(Length::Fill);
        let mut viewer = iced::widget::Column::new().spacing(u32::from(geometry::VIEWER_GAP));
        if let Some(tab) = v.active() {
            viewer = viewer
                .push(controls::toolbar(state, v, tab).map(emit))
                .push(controls::hatch(v.colors).map(emit));
        }
        container(viewer.push(page))
            .padding(metrics.web_padding)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style::default().background(color(v.colors.panel)))
            .into()
    } else {
        home::view(state, v).map(emit)
    };
    let accent = container(Space::new())
        .width(u32::from(geometry::ACCENT_WIDTH))
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(color(v.colors.bar)));
    let mut content = stack![row![accent, inner]]
        .width(Length::Fill)
        .height(Length::Fill);
    if let Some(notice) = v.notice.filter(|s| !s.is_empty()) {
        content = content.push(
            container(
                container(text(notice).size(13).color(color(v.colors.text)))
                    .max_width(315)
                    .padding([7, 10])
                    .style(move |_| controls::card(v.colors)),
            )
            .padding(8)
            .align_right(Length::Fill)
            .align_bottom(Length::Fill),
        );
    }
    let pane = column![Element::from(header).map(emit), content]
        .spacing(u32::from(metrics.hatch_gap))
        .width(Length::Fill)
        .height(Length::Fill);
    let mut layers = stack![scope::wrap(pane.into(), v, native, state.menu_open(), emit)];
    if let Some(menu) = state.menu.filter(|_| !v.blocked) {
        let backdrop = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
            .on_press(Event::Dismiss)
            .on_middle_press(Event::Dismiss)
            .on_right_press(Event::Dismiss);
        let menus = responsive(move |size| {
            let width = size.width.min(232.);
            let left = state.anchor.clamp(0., (size.width - width).max(0.));
            let top = 38f32.min((size.height - 28.).max(0.));
            let menu = menus::view(menu, state.choice, v, width, (size.height - top).max(1.));
            pin(opaque(menu)).position([left, top]).into()
        });
        layers = layers.push(opaque(stack![backdrop, menus]).map(emit));
    }
    container(layers)
        .padding(metrics.body_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(color(v.colors.background)))
        .into()
}
