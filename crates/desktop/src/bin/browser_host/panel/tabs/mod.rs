//! Browser tabs, including their native widgets, profile selection and lifetime.
mod context_menu;
mod direct_download;
pub(super) mod external;
pub(super) mod hover_card;
mod icon;
mod labels;
mod memory;
mod native_strip;
mod navigation;
mod pinned;
mod recovery;
pub(super) mod sessions;
mod shortcuts;
#[cfg(test)]
mod tests;
use super::{
    Inner,
    chrome::{hint, icon, profile_accent_class},
    downloads,
    home::Home,
    icons::SearchPaintable,
};
use radiance_browser::{
    Browser, ProfileColor, ProfileMode, ProfileStore, SessionProfile, SuspendedTab,
    gtk::{self, gio, prelude::*},
    open_prepared_profile,
    webkit::{self, prelude::*},
};
use radiance_desktop::{
    browser_chrome::tabs::{RestoreDemand, TabEntry, TabReservation, restore_demand},
    i18n::Language,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    root: Option<PathBuf>,
    id: Option<u64>,
    mode: ProfileMode,
}
pub(super) enum WebAction {
    Back,
    Forward,
    Reload,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}
pub(super) struct Tab {
    id: u64,
    identity: Identity,
    page: gtk::Box,
    // Dormant pins and background pages do not allocate a home widget.
    // Keep the draft with the tab, independently of its presentation.
    home: RefCell<Option<Home>>,
    home_draft: RefCell<String>,
    strip_ui: Option<native_strip::NativeStrip>,
    title: RefCell<String>,
    pending_navigation: Cell<Option<u64>>,
    chrome_cache: RefCell<Option<radiance_desktop::browser_bridge::ChromeTab>>,
    icon: icon::TabIcon,
    pin: RefCell<Option<radiance_browser::PinnedTab>>,
    hibernated: Cell<bool>,
    ticket: Cell<u64>,
    pub browser: RefCell<Option<Rc<Browser>>>,
    page_zoom: Cell<f64>,
    source_document: Cell<u64>,
    source_popup: Cell<bool>,
    native_option_menu: RefCell<Option<gtk::glib::WeakRef<webkit::OptionMenu>>>,
    source_anchor: RefCell<Option<String>>,
    pub(super) suspended: RefCell<Option<SuspendedTab>>,
    last_activity: Cell<Instant>,
    interacted: Cell<bool>,
    non_get_navigation: Cell<bool>,
    pin_main_response: Cell<Option<bool>>,
    pin_committed_safe: Cell<bool>,
    popup_opener: RefCell<Option<(u64, String)>>,
}
impl TabEntry for Tab {
    fn id(&self) -> u64 {
        self.id
    }

    fn pin_id(&self) -> Option<u64> {
        self.pin.borrow().as_ref().map(|pin| pin.id)
    }

    fn dormant(&self) -> bool {
        self.hibernated.get()
    }
}

impl Tab {
    /// Invalidate before navigation replaces the document. Stop the old
    /// GTK object's AccessibleId from matching even if the widget is reused.
    fn revoke_source_document(&self, view: &webkit::WebView) {
        self.source_anchor.take();
        self.source_popup.set(false);
        self.native_option_menu.take();
        self.source_document
            .set(self.source_document.get().saturating_add(1));
        if std::env::var_os("GTK_A11Y").is_some_and(|v| v == "atspi") {
            gtk::Builder::new().expose_object("radiance-web-unpublished", view);
        }
    }

    /// The token is bound to this committed document, not any URI/page label.
    fn publish_source_document(&self, view: &webkit::WebView) {
        self.source_anchor.take();
        if gtk::major_version() != 4
            || gtk::minor_version() < 22
            || matches!(self.source_document.get(), 0 | u64::MAX)
            || !std::env::var_os("GTK_A11Y").is_some_and(|v| v == "atspi")
        {
            return;
        }
        let Ok(token) = radiance_platform::browser_source::fresh_view_token() else {
            return;
        };
        gtk::Builder::new().expose_object(&token, view);
        // The native source resolver separately reads AccessibleId via
        // AT-SPI; GTK Buildable identity is not sufficient on its own.
        if view.buildable_id().as_deref() == Some(token.as_str()) {
            self.source_anchor.replace(Some(token));
        }
    }

    pub(super) fn cancel_pending_navigation(&self) {
        if self.pending_navigation.take().is_some() {
            self.ticket.set(self.ticket.get().wrapping_add(1));
            self.chrome_cache.take();
        }
    }
    fn set_title(&self, title: &str) {
        if self.title.borrow().as_str() != title {
            self.title.replace(title.to_owned());
            self.chrome_cache.take();
            if let Some(strip) = &self.strip_ui {
                strip.title.set_text(title);
            }
        }
    }
    fn native(&self) -> &native_strip::NativeStrip {
        self.strip_ui.as_ref().expect("native tab controls")
    }
    fn set_profile_accent(&self, _name: &str, color: ProfileColor) {
        let Some(strip) = &self.strip_ui else { return };
        for choice in ProfileColor::ALL {
            strip.strip.remove_css_class(profile_accent_class(choice));
        }
        strip.strip.add_css_class(profile_accent_class(color));
    }

    fn home_search(&self) -> Option<gtk::Entry> {
        self.home.borrow().as_ref().map(|home| home.search.clone())
    }

    fn set_home_draft(&self, draft: &str) {
        self.home_draft.replace(draft.to_owned());
        self.chrome_cache.take();
        // The changed signal may run synchronously; no model borrow survives
        // the GTK call.
        if let Some(search) = self.home_search() {
            search.set_text(draft);
        }
    }

    pub(super) fn set_home_width(&self, width: i32) {
        if let Some(home) = self.home.borrow().as_ref() {
            home.layout.set_preferred_width(width);
        }
    }

    pub(super) fn set_search_color(&self, color: [u8; 3]) {
        if let Some(search) = self.home_search() {
            let icon = SearchPaintable::new(color);
            search.set_icon_from_paintable(gtk::EntryIconPosition::Primary, Some(&icon));
        }
    }

    pub(super) fn scale_home(&self, scale: u16) {
        if let Some(home) = self.home.borrow().as_ref() {
            home.scale(scale);
        }
        self.icon.scale(scale, self.is_pinned());
    }

    fn label_home(&self, lang: &Language, ready: bool) {
        if let Some(home) = self.home.borrow().as_ref() {
            home.labels(lang, ready);
            let prompt = lang.catalog().browser_ui_address_prompt.as_ref();
            home.search.set_placeholder_text(Some(prompt));
            hint(&home.search, prompt);
        }
    }

    pub fn labels(&self, lang: &Language, ready: bool) {
        self.label_home(lang, ready);
        let new = lang.catalog().browser_ui_new_tab.as_ref();
        if let Some(strip) = &self.strip_ui {
            hint(&strip.close, lang.catalog().browser_ui_close_tab.as_ref());
        }
        if let Some(browser) = self.browser.borrow().as_ref() {
            // Recompute only the display title; neither navigation nor the
            // underlying WebView is altered when a locale is reloaded.
            let title = labels::document_title(
                browser.widget().title().as_deref(),
                browser.widget().uri().as_deref(),
                new,
            );
            self.set_title(&title);
        } else if self.suspended.borrow().is_none() && !self.is_pinned() {
            self.set_title(new);
        }
    }
}

impl Inner {
    pub(super) fn download_origin(
        &self,
        download: &radiance_browser::Download,
        suggested: &str,
        target: &str,
    ) -> Option<radiance_desktop::browser_bridge::BrowserOrigin> {
        let view = download.web_view()?;
        let uri = view.uri()?;
        let page = uri.split('#').next()?.to_owned();
        if page == target {
            return None;
        }
        let tabs = self.tabs.entries();
        let tab = tabs.iter().find(|tab| {
            tab.browser
                .borrow()
                .as_ref()
                .is_some_and(|browser| browser.widget() == &view)
        })?;
        let origin = radiance_desktop::browser_bridge::BrowserOrigin {
            page,
            suggested: suggested.to_owned(),
            profile_id: tab.identity.id,
            profile_mode: tab.identity.mode,
        };
        origin.valid().then_some(origin)
    }

    pub(super) fn open_replacement(
        self: &Rc<Self>,
        origin: radiance_desktop::browser_bridge::BrowserOrigin,
    ) -> bool {
        if !origin.valid() || !self.enabled() {
            return false;
        }
        let Some(config) = self.current() else {
            return false;
        };
        if !config.catalog_available {
            self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
            return false;
        }
        if origin.profile_id.is_some_and(|id| {
            config
                .profiles
                .get(id)
                .is_none_or(|profile| profile.mode() != origin.profile_mode)
        }) {
            self.notice(|catalog| catalog.browser_ui_original_profile_unavailable.as_ref());
            return false;
        }
        // Reuse a live matching tab, preserving even an ephemeral session.
        let existing =
            self.tabs
                .entries()
                .iter()
                .find(|tab| {
                    tab.identity.id == origin.profile_id
                        && tab.identity.mode == origin.profile_mode
                        && tab.browser.borrow().as_ref().is_some_and(|browser| {
                            browser.widget().uri().as_ref().is_some_and(|uri| {
                                uri.split('#').next() == Some(origin.page.as_str())
                            })
                        })
                })
                .map(|tab| tab.id);
        if let Some(id) = existing {
            self.select(id);
            return true;
        }
        let Some(tab) = self.add_tab(origin.profile_id) else {
            self.notice(|catalog| catalog.browser_ui_session_open_failed.as_ref());
            return false;
        };
        self.navigate(tab.id, &origin.page);
        true
    }
    /// Keyboard traversal is independent of the reader and private AT-SPI source.
    pub(super) fn traversal_view(&self, id: u64) -> Option<webkit::WebView> {
        let config = self.current()?;
        if self.ui.controls.is_some()
            || !config.enabled
            || !config.visible
            || config.blocked
            || self.retiring.get()
            || self.page_dialog.get()
            || self.upload.borrow().is_some()
            || !self.direct_menu_presented.get()
            || !self.direct_menu_focused.get()
            || self.tabs.active() != Some(id)
        {
            return None;
        }
        let tab = self.tab(id)?;
        if tab.source_popup.get()
            || tab
                .native_option_menu
                .borrow()
                .as_ref()
                .and_then(gtk::glib::WeakRef::upgrade)
                .is_some()
            || tab.pending_navigation.get().is_some()
        {
            return None;
        }
        let browser = tab.browser.borrow().clone()?;
        let view = browser.widget();
        (view.is_mapped() && !view.is_loading() && self.owns_view(id, view)).then(|| view.clone())
    }

    pub(super) fn active_source_anchor(
        &self,
        window: &gtk::ApplicationWindow,
    ) -> Option<super::SourceAnchor> {
        let config = self.current()?;
        if !config.enabled
            || !config.visible
            || config.blocked
            || !self.direct_menu_presented.get()
            || self.retiring.get()
            || self.page_dialog.get()
        {
            return None;
        }
        let id = self.tabs.active()?;
        let tab = self.tab(id)?;
        if tab.source_popup.get()
            || tab
                .native_option_menu
                .borrow()
                .as_ref()
                .and_then(gtk::glib::WeakRef::upgrade)
                .is_some()
        {
            return None;
        }
        let token = tab.source_anchor.borrow().clone()?;
        let browser = tab.browser.borrow().clone()?;
        let view = browser.widget();
        if !self.owns_view(id, view)
            || !view.is_mapped()
            || view.buildable_id().as_deref() != Some(token.as_str())
        {
            return None;
        }
        let bounds = view.compute_bounds(window)?;
        let bounds = [bounds.x(), bounds.y(), bounds.width(), bounds.height()];
        if !bounds.into_iter().all(f32::is_finite) || bounds[2] <= 0. || bounds[3] <= 0. {
            return None;
        }
        Some(super::SourceAnchor {
            tab: id,
            document: tab.source_document.get(),
            token,
            bounds,
        })
    }

    pub(super) fn owns_view(&self, id: u64, view: &webkit::WebView) -> bool {
        self.tab(id).is_some_and(|tab| {
            tab.browser
                .borrow()
                .as_ref()
                .is_some_and(|browser| browser.widget() == view)
        })
    }

    pub(super) fn tab(&self, id: u64) -> Option<Rc<Tab>> {
        self.tabs.get(id)
    }
    pub fn add_tab(self: &Rc<Self>, profile_id: Option<u64>) -> Option<Rc<Tab>> {
        if !self.enabled() || !self.room_for_tab() {
            return None;
        }
        let config = self.current()?;
        if !config.catalog_available {
            self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
            return None;
        }
        let profile = profile_id.and_then(|id| config.profiles.get(id));
        if profile_id.is_some() && profile.is_none() {
            return None;
        }
        let identity = Identity {
            id: profile_id,
            mode: profile.map_or(ProfileMode::Ephemeral, |p| p.mode()),
            root: config.profile_root,
        };
        Some(self.make_tab(
            identity,
            profile.map(|p| (p.name(), p.color())),
            &config.language,
            true,
        ))
    }
    fn make_tab(
        self: &Rc<Self>,
        identity: Identity,
        profile: Option<(&str, ProfileColor)>,
        language: &Language,
        select: bool,
    ) -> Rc<Tab> {
        self.make_reserved_tab(self.tabs.reserve(), identity, profile, language, select)
    }

    fn make_reserved_tab(
        self: &Rc<Self>,
        reservation: TabReservation<'_, Tab>,
        identity: Identity,
        profile: Option<(&str, ProfileColor)>,
        language: &Language,
        select: bool,
    ) -> Rc<Tab> {
        self.sessions.reuse_for_blank(&identity);
        let id = reservation.id();
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        // Clip old WebKit buffers during allocation changes to preserve the
        // shared browser gutters while the replacement frame arrives.
        page.set_overflow(gtk::Overflow::Hidden);
        let tab_icon = icon::TabIcon::new(self.ui.controls.is_some());
        let strip_ui = self
            .ui
            .controls
            .as_ref()
            .map(|_| native_strip::NativeStrip::new(&tab_icon));
        let tab = Rc::new(Tab {
            id,
            identity,
            page,
            home: Default::default(),
            home_draft: Default::default(),
            strip_ui,
            title: Default::default(),
            pending_navigation: Cell::new(None),
            chrome_cache: Default::default(),
            icon: tab_icon,
            pin: Default::default(),
            hibernated: Default::default(),
            ticket: Cell::new(0),
            browser: Default::default(),
            page_zoom: Cell::new(1.0),
            source_document: Cell::new(0),
            source_popup: Cell::new(false),
            native_option_menu: Default::default(),
            source_anchor: Default::default(),
            suspended: Default::default(),
            last_activity: Cell::new(Instant::now()),
            interacted: Cell::new(false),
            non_get_navigation: Cell::new(false),
            pin_main_response: Cell::new(None),
            pin_committed_safe: Cell::new(false),
            popup_opener: RefCell::new(None),
        });
        if let Some((name, color)) = profile {
            tab.set_profile_accent(name, color);
        }
        if let Some(config) = self.current() {
            tab.set_search_color(config.colors.muted);
            tab.scale_home(config.text_scale_millis);
        }
        tab.labels(language, self.ready.borrow().is_some());
        let page = self.ui.content.add_named(&tab.page, Some(&id.to_string()));
        if let (Some(native), Some(strip)) = (&self.ui.controls, &tab.strip_ui) {
            self.bind_tab_context_menu(&tab);
            self.bind_tab_hover_card(&tab);
            let weak = Rc::downgrade(self);
            strip.activate.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade()
                    && p.enabled()
                {
                    p.select(id);
                }
            });
            let weak = Rc::downgrade(self);
            strip.close.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade()
                    && p.enabled()
                {
                    p.close(id, true);
                }
            });
            native.tabs.append(&strip.segment);
            strip
                .activate
                .update_relation(&[gtk::accessible::Relation::Controls(&[page.upcast_ref()])]);
        }
        reservation.insert(Rc::clone(&tab));
        if select {
            self.select(id);
        }
        tab
    }

    /// Materialize at most once for a tab, immediately before its blank view
    /// is needed. A previously materialized entry remains owned by that tab
    /// (including cursor/selection, IME state and pending signal callbacks).
    fn ensure_home(self: &Rc<Self>, tab: &Rc<Tab>) -> Option<gtk::Entry> {
        self.ui.controls.as_ref()?;
        let existing = tab
            .home
            .borrow()
            .as_ref()
            .map(|home| (home.widget.clone(), home.search.clone()));
        if let Some((widget, search)) = existing {
            widget.set_visible(true);
            return Some(search);
        }
        let config = self.current()?;
        let home = Home::new(self.search_width.get());
        let search = home.search.clone();
        search.set_text(&tab.home_draft.borrow());
        let weak_tab = Rc::downgrade(tab);
        search.connect_changed(move |entry| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.home_draft.replace(entry.text().to_string());
            }
        });
        let id = tab.id;
        let weak = Rc::downgrade(self);
        search.connect_activate(move |entry| {
            if let Some(panel) = weak.upgrade() {
                panel.navigate(id, entry.text().as_str());
            }
        });
        let widget = home.widget.clone();
        tab.home.replace(Some(home));
        tab.set_search_color(config.colors.muted);
        tab.scale_home(config.text_scale_millis);
        tab.label_home(&config.language, self.ready.borrow().is_some());
        tab.page.append(&widget);
        Some(search)
    }

    fn select(self: &Rc<Self>, id: u64) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if self.tabs.active() != Some(id) {
            self.source_invalidated();
            self.ui.hide_status();
            self.cancel_upload(None);
        }
        let now = Instant::now();
        if let Some(previous) = self.tabs.active().and_then(|id| self.tab(id)) {
            previous.last_activity.set(now);
            if previous.id != id
                && let Some(strip) = &previous.strip_ui
            {
                strip
                    .activate
                    .update_state(&[gtk::accessible::State::Selected(Some(false))]);
            }
        }
        tab.last_activity.set(now);
        let Some(changed) = self.tabs.activate(id) else {
            return;
        };
        if changed {
            self.invalidate_selection();
            if let Some(strip) = &tab.strip_ui {
                strip
                    .activate
                    .update_state(&[gtk::accessible::State::Selected(Some(true))]);
            }
        }
        if tab.browser.borrow().is_none() && tab.suspended.borrow().is_none() {
            // A dormant pin may be selected even while the profile catalog
            // is unavailable. Show its saved draft without starting a view.
            let _ = self.ensure_home(&tab);
        }
        self.ui.content.set_visible_child(&tab.page);
        for t in self.tabs.entries().iter() {
            let Some(strip) = &t.strip_ui else { continue };
            if t.id == id {
                strip.strip.add_css_class("active-tab");
            } else {
                strip.strip.remove_css_class("active-tab");
            }
        }
        self.sync_tab_separators();
        let demand = restore_demand(
            tab.hibernated.get(),
            tab.pin.borrow().is_some(),
            tab.suspended.borrow().is_some(),
            self.catalog_available(),
        );
        match demand {
            RestoreDemand::CatalogUnavailable => {
                self.update_view(&tab, true);
                self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
                return;
            }
            RestoreDemand::PinnedPage => {
                let url = tab.pin.borrow().as_ref().map(|pin| pin.page.url.clone());
                if let Some(url) = url {
                    self.update_view(&tab, true);
                    self.navigate(id, &url);
                }
                return;
            }
            RestoreDemand::SuspendedPage => {
                self.restore_suspended(&tab);
                return;
            }
            RestoreDemand::None => {}
        }
        self.update_view(&tab, true);
        if self.ui.controls.is_none()
            && let Some(browser) = tab.browser.borrow().as_ref()
        {
            browser.widget().grab_focus();
        }
        if tab.browser.borrow().is_none()
            && let Some(search) = tab.home_search()
        {
            search.grab_focus();
        }
    }
    pub(super) fn reconcile_profiles(self: &Rc<Self>, config: &super::PanelConfig) {
        self.sessions.reconcile(config);
        let tabs = self.tabs.entries().clone();
        for tab in tabs {
            if tab.identity.root != config.profile_root {
                self.close_internal(tab.id, false);
            } else if let Some(id) = tab.identity.id {
                match config.profiles.get(id) {
                    Some(profile) if profile.mode() == tab.identity.mode => {
                        tab.set_profile_accent(profile.name(), profile.color())
                    }
                    _ => self.close_internal(tab.id, false),
                }
            }
        }
    }

    fn detach_tab(&self, tab: &Tab) {
        tab.dismiss_menu();
        self.cancel_upload(Some(tab.id));
        if let Some(root) = tab.page.root()
            && let Some(focus) = root.focus()
            && (focus.is_ancestor(&tab.page)
                || tab
                    .strip_ui
                    .as_ref()
                    .is_some_and(|ui| focus.is_ancestor(&ui.strip)))
        {
            // Remove focus while the text or WebKit widget is still rooted.
            root.set_focus(None::<&gtk::Widget>);
        }
        tab.suspended.take();
        if let Some(browser) = tab.browser.borrow_mut().take() {
            tab.page.remove(browser.widget());
        }
        self.ui.content.remove(&tab.page);
        if let (Some(native), Some(strip)) = (&self.ui.controls, &tab.strip_ui) {
            native.tabs.remove(&strip.segment);
        }
    }

    pub(super) fn close_all(&self) {
        self.source_invalidated();
        self.invalidate_selection();
        self.cancel_upload(None);
        self.pins_loaded_root.take();
        let tabs = self.tabs.drain();
        for tab in tabs {
            self.detach_tab(&tab);
        }
        self.release_resources();
    }

    fn close(self: &Rc<Self>, id: u64, hide_if_last: bool) {
        if self.tabs.active() == Some(id) {
            self.invalidate_selection();
        }
        let Some(tab) = self.tab(id) else {
            return;
        };
        if !self.forget_pin(&tab) {
            return;
        }
        self.close_internal(id, hide_if_last);
    }

    fn close_internal(self: &Rc<Self>, id: u64, hide_if_last: bool) {
        if self.tabs.active() == Some(id) {
            self.source_invalidated();
        }
        let Some(removed) = self.tabs.remove(id) else {
            return;
        };
        let tab = removed.entry;
        let neighbor = removed.neighbor;
        self.detach_tab(&tab);
        self.park_idle_session(&tab.identity, true);
        self.sync_tab_separators();
        self.chrome_changed();
        if neighbor.is_none() && self.tabs.entries().is_empty() {
            self.release_resources();
        }
        let another_active = self.tabs.active().is_some();
        if hide_if_last && neighbor.is_none() && !another_active {
            self.closing_last.set(true);
            (self.on_event)(super::PanelEvent::LastTabClosed);
            return;
        }
        if removed.was_active && !another_active {
            if let Some(next) = neighbor {
                self.select(next);
            } else if hide_if_last {
                self.closing_last.set(true);
                (self.on_event)(super::PanelEvent::LastTabClosed);
            } else if self.enabled()
                && let Some(c) = self.current()
            {
                self.add_tab(c.profiles.default_id());
            }
        }
    }
}
