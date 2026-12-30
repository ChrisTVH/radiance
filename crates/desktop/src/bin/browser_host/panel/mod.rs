//! A native WebKit panel embedded alongside the Iced download manager.
mod address_bar;
mod chrome;
mod context_style;
mod downloads;
mod emoji_style;
mod home;
mod home_footer_layout;
mod home_layout;
mod icons;
mod native_downloads;
mod page_dialogs;
mod profile_menu;
mod rules;
mod scrollbar_style;
mod tabs;

use chrome::Chrome;
use radiance_browser::{
    ProfileCatalog,
    gtk::{self, prelude::*},
};
use radiance_desktop::{
    browser_bridge::FilterRegion,
    browser_chrome::tabs::TabInventory,
    i18n::{Catalog, Language},
    theme::Colors,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tabs::Tab;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PanelConfig {
    pub language: Language,
    pub filter_region: FilterRegion,
    pub search_engine: radiance_browser::SearchEngine,
    pub units: radiance_desktop::i18n::ByteUnits,
    /// Additional UI scale in thousandths. Never used as a website zoom.
    pub text_scale_millis: u16,
    pub colors: Colors,
    pub profile_root: Option<PathBuf>,
    pub catalog_available: bool,
    pub profiles: ProfileCatalog,
    pub enabled: bool,
    pub memory_saver: Option<std::time::Duration>,
    pub expanded: bool,
    pub blocked: bool,
    pub visible: bool,
}

#[derive(Debug)]
pub(crate) enum PanelEvent {
    SourceInvalidated,
    Hide,
    LastTabClosed,
    ChromeState(radiance_desktop::browser_bridge::ChromeSnapshot),
    ChromeNotice(Option<String>),
    WebProcessTerminated {
        tab: u64,
        reason: radiance_desktop::browser_bridge::WebProcessExit,
    },
    ChromeFocusAddress,
    ChromeReplacementRejected {
        serial: u64,
    },
    DownloadOffer(radiance_desktop::browser_bridge::DownloadOffer),
    NativeDownloadOffer(radiance_desktop::browser_bridge::NativeDownloadOffer),
    NativeDownloadProgress {
        ticket: u64,
        received: u64,
    },
    NativeDownloadFinished {
        ticket: u64,
        success: bool,
    },
    DirectDownloadIntent(radiance_desktop::browser_bridge::DirectDownloadIntent),
    ChooseUpload {
        id: u64,
        multiple: bool,
    },
    CancelUpload(u64),
    ExpandToggle,
    ManageProfiles,
}

/// A private source anchor; this type must not be logged or publicly
/// serialized. Parent wire generation and broker publication epoch are
/// separate from the document identity.
pub(crate) struct SourceAnchor {
    pub tab: u64,
    pub document: u64,
    pub token: String,
    pub bounds: [f32; 4],
}

pub(crate) struct BrowserPanel(Rc<Inner>);
struct Inner {
    ui: Chrome,
    chrome_state: tabs::external::Publisher,
    config: RefCell<Option<PanelConfig>>,
    tabs: TabInventory<Tab>,
    sessions: tabs::sessions::NamedSessions,
    hover_session: tabs::hover_card::HoverSession,
    pins_loaded_root: RefCell<Option<PathBuf>>,
    closing_last: Cell<bool>,
    retiring: Cell<bool>,
    search_width: Cell<i32>,
    gate: iced::futures::lock::Mutex<()>,
    ready: RefCell<Option<rules::Ready>>,
    filter_cancel: RefCell<Arc<AtomicBool>>,
    generation: Cell<u64>,
    catalog_epoch: Cell<u64>,
    direct_menu_epoch: Cell<u64>,
    #[cfg(test)]
    detached_navigation_denials: Cell<u64>,
    selection_scope_changed: RefCell<Option<Box<dyn Fn()>>>,
    direct_menu_presented: Cell<bool>,
    direct_menu_focused: Cell<bool>,
    next_direct_intent: Cell<u64>,
    work: RefCell<Vec<gtk::glib::JoinHandle<()>>>,
    refresh_timer: RefCell<Option<gtk::glib::SourceId>>,
    memory_timer: RefCell<Option<gtk::glib::SourceId>>,
    capture: RefCell<Option<(u64, radiance_browser::Download)>>,
    native_downloads: native_downloads::NativeDownloads,
    next_capture: Cell<u64>,
    owner_gone: Cell<bool>,
    page_dialog: Cell<bool>,
    upload: RefCell<Option<page_dialogs::PendingUpload>>,
    next_upload: Cell<u64>,
    upload_writer:
        RefCell<Option<iced::futures::channel::mpsc::Sender<radiance_browser::UploadHistoryJob>>>,
    on_event: Box<dyn Fn(PanelEvent)>,
}
impl BrowserPanel {
    pub(crate) fn traversal_view(&self, tab: u64) -> Option<radiance_browser::webkit::WebView> {
        self.0.traversal_view(tab)
    }

    pub(crate) fn source_anchor(&self, window: &gtk::ApplicationWindow) -> Option<SourceAnchor> {
        self.0.active_source_anchor(window)
    }

    pub(crate) fn open_replacement(&self, origin: radiance_desktop::browser_bridge::BrowserOrigin) {
        // The unnumbered command belongs only to legacy diagnostic chrome.
        if self.0.ui.controls.is_some() {
            self.0.open_replacement(origin);
        }
    }

    pub(crate) fn new(external: bool, on_event: impl Fn(PanelEvent) + 'static) -> Self {
        let panel = Rc::new_cyclic(|weak| Inner {
            ui: Chrome::new(external),
            chrome_state: tabs::external::Publisher::new(weak.clone()),
            config: Default::default(),
            tabs: Default::default(),
            sessions: Default::default(),
            hover_session: Default::default(),
            pins_loaded_root: Default::default(),
            closing_last: Cell::new(false),
            retiring: Cell::new(false),
            search_width: Cell::new(home_layout::DEFAULT_WIDTH),
            gate: iced::futures::lock::Mutex::new(()),
            ready: Default::default(),
            filter_cancel: RefCell::new(Arc::new(AtomicBool::new(false))),
            generation: Cell::new(0),
            catalog_epoch: Cell::new(0),
            direct_menu_epoch: Cell::new(0),
            #[cfg(test)]
            detached_navigation_denials: Cell::new(0),
            selection_scope_changed: RefCell::new(None),
            direct_menu_presented: Cell::new(false),
            direct_menu_focused: Cell::new(false),
            next_direct_intent: Cell::new(1),
            work: Default::default(),
            refresh_timer: Default::default(),
            memory_timer: Default::default(),
            capture: Default::default(),
            native_downloads: Default::default(),
            next_capture: Cell::new(1),
            owner_gone: Cell::new(false),
            page_dialog: Cell::new(false),
            upload: Default::default(),
            next_upload: Cell::new(1),
            upload_writer: Default::default(),
            on_event: Box::new(on_event),
        });
        if external {
            let weak = Rc::downgrade(&panel);
            panel.ui.status.connect_visible_notify(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.publish_chrome_notice();
                }
            });
            let weak = Rc::downgrade(&panel);
            panel.ui.status.connect_label_notify(move |label| {
                if label.is_visible()
                    && let Some(p) = weak.upgrade()
                {
                    p.publish_chrome_notice();
                }
            });
            return Self(panel);
        }
        let native = panel.ui.controls.as_ref().expect("native controls");
        let bind = |button: &gtk::Button, f: fn(&Rc<Inner>)| {
            let weak = Rc::downgrade(&panel);
            button.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade()
                    && p.enabled()
                {
                    f(&p);
                }
            });
        };
        bind(&native.add, |p| {
            if let Some(c) = p.current() {
                p.add_tab(c.profiles.default_id());
            }
        });
        panel.bind_profile_menu();
        bind(&native.hide, |p| (p.on_event)(PanelEvent::Hide));
        bind(&native.resize, |p| (p.on_event)(PanelEvent::ExpandToggle));
        bind(&native.back, |p| p.web_action(tabs::WebAction::Back));
        bind(&native.forward, |p| p.web_action(tabs::WebAction::Forward));
        bind(&native.reload, |p| p.web_action(tabs::WebAction::Reload));
        let weak = Rc::downgrade(&panel);
        native.address.entry.connect_activate(move |entry| {
            if let Some(p) = weak.upgrade()
                && let Some(id) = p.tabs.active()
            {
                p.navigate(id, entry.text().as_str());
            }
        });
        Self(panel)
    }
    pub(crate) fn direct_menu_presented(&self, presented: bool) {
        if self.0.direct_menu_presented.replace(presented) != presented {
            self.0.invalidate_direct_menu();
        }
        if !presented {
            self.direct_menu_focused(false);
        }
    }

    pub(crate) fn direct_menu_focused(&self, focused: bool) {
        if self.0.direct_menu_focused.replace(focused) != focused || !focused {
            self.0.invalidate_direct_menu();
        }
    }

    pub(crate) fn shortcut(&self, action: radiance_browser::ShortcutAction) {
        // Only the legacy native-chrome diagnostic path can zoom without a
        // tab identity. The parent-integrated browser must target its page.
        if self.0.ui.controls.is_some() || (self.0.chrome_state.ready() && !action.is_page_zoom()) {
            self.0.shortcut(action);
        }
    }

    pub(crate) fn page_zoom(&self, tab: u64, action: radiance_browser::ShortcutAction) {
        if action.is_page_zoom()
            && self.0.tabs.active() == Some(tab)
            && (self.0.ui.controls.is_some() || self.0.chrome_state.ready())
        {
            self.0.shortcut(action);
        }
    }

    pub(crate) fn retire(&self) {
        self.0.retiring.set(true);
        self.0.cancel_native(true);
        self.0.closing_last.set(true);
        self.0.close_all();
    }
    pub(crate) fn finish_upload(
        &self,
        id: u64,
        files: radiance_desktop::browser_bridge::UploadFiles,
    ) {
        self.0.finish_upload(id, files);
    }
    pub(crate) fn owner_gone(&self) {
        self.0.cancel_upload(None);
        self.0.owner_gone.set(true);
        self.0.cancel_native(false);
        let offered = self.0.capture.take();
        if let Some((_, download)) = offered {
            download.cancel();
        }
    }
    pub(crate) fn is_drained(&self) -> bool {
        self.0.capture.borrow().is_none()
            && !self.0.native_held()
            && !radiance_browser::Browser::has_active_downloads()
    }
    pub(crate) fn widget(&self) -> &gtk::Box {
        &self.0.ui.root
    }
    pub(crate) fn connect_selection_scope(&self, callback: impl Fn() + 'static) {
        self.0
            .selection_scope_changed
            .replace(Some(Box::new(callback)));
    }
    pub(crate) fn selection_ready(&self) -> bool {
        self.0.enabled()
            && !self.0.retiring.get()
            && !self.0.owner_gone.get()
            && !self.0.page_dialog.get()
            && self.0.direct_menu_presented.get()
            && self.0.direct_menu_focused.get()
            && self.0.tabs.active().is_some()
    }
    pub(crate) fn connect_geometry(&self, on_resize: impl Fn() + 'static) {
        // The full-width hatch also observes browser-only resizes, when the
        // Iced pane is hidden and its allocation cannot notify the host.
        if let Some(native) = &self.0.ui.controls {
            native.hatch.connect_resize(move |_, _, _| on_resize());
        }
    }
    pub(crate) fn set_regular_layout(&self, regular: bool) {
        let ui = &self.0.ui;
        if ui.root.has_css_class("browser-regular") != regular {
            if regular {
                ui.root.add_css_class("browser-regular");
            } else {
                ui.root.remove_css_class("browser-regular");
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn refresh_filters_for_test(&self) {
        self.0.refresh_filters_for_test();
    }
    #[cfg(test)]
    pub(crate) fn detached_navigation_denials_for_test(&self) -> u64 {
        self.0.detached_navigation_denials.get()
    }
    #[cfg(test)]
    pub(crate) fn installed_content_for_test(&self) -> Option<radiance_browser::FilterContentKey> {
        self.0.installed_content_for_test()
    }

    #[cfg(test)]
    pub(crate) fn filter_cancel_for_test(&self) -> Arc<AtomicBool> {
        self.0.filter_cancel.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn history_search_width(&self) -> i32 {
        self.0.search_width.get()
    }

    #[cfg(test)]
    pub(crate) fn sweep_memory_for_test(&self, elapsed: std::time::Duration) -> usize {
        self.0.sweep_memory(std::time::Instant::now() + elapsed)
    }

    pub(crate) fn set_history_search_geometry(&self, width: i32, compact: bool) {
        let panel = &self.0;
        if width > 0 && panel.search_width.replace(width) != width {
            for tab in panel.tabs.entries().iter() {
                tab.set_home_width(width);
            }
        }
        for (class, enabled) in [
            ("history-search-compact", compact),
            ("history-search-regular", !compact),
        ] {
            if panel.ui.root.has_css_class(class) != enabled {
                if enabled {
                    panel.ui.root.add_css_class(class);
                } else {
                    panel.ui.root.remove_css_class(class);
                }
            }
        }
    }
    pub(crate) fn sync(&self, mut config: PanelConfig) {
        let panel = &self.0;
        {
            let previous = panel.config.borrow();
            // A failed refresh is not an authoritative deletion of any profile.
            // Retain the last validated identity and session lanes.
            if !config.catalog_available
                && let Some(old) = previous.as_ref()
            {
                config.profile_root = old.profile_root.clone();
                config.profiles = old.profiles.clone();
            }
            if previous.as_ref() == Some(&config) {
                return;
            }
        }
        let previous = panel.config.replace(Some(config.clone()));
        // A concealed or newly blocked pane cannot retain a frozen menu
        // action and later revive it when the same WebView becomes interactive.
        if previous.as_ref().is_none_or(|old| {
            old.enabled != config.enabled
                || old.visible != config.visible
                || old.blocked != config.blocked
                || old.catalog_available != config.catalog_available
        }) {
            panel.invalidate_direct_menu();
        }
        // Revocation is a transition, not just a sampled state: an old
        // queued page request cannot wake up again after a brief modal.
        if panel.ui.controls.is_none()
            && (!config.enabled || !config.visible || config.blocked || !config.catalog_available)
        {
            for tab in panel.tabs.entries().iter() {
                tab.cancel_pending_navigation();
            }
        }
        let previous_generation = panel.generation.get();
        if previous.as_ref().is_none_or(|old| {
            old.catalog_available != config.catalog_available
                || old.profile_root != config.profile_root
                || old.profiles != config.profiles
        }) {
            // A stale→ready transition must not revive a pending navigation
            // which was authorized by a different catalog snapshot.
            panel
                .catalog_epoch
                .set(panel.catalog_epoch.get().wrapping_add(1));
            panel.invalidate_selection();
        }
        // A snapshot may change while its resource ID remains the same.
        let language_changed = previous
            .as_ref()
            .is_none_or(|old| old.language != config.language);
        if previous.as_ref().is_some_and(|old| {
            old.filter_region != config.filter_region
                || old.profile_root != config.profile_root
                || (old.enabled && !config.enabled)
                || (old.visible && !config.visible)
        }) {
            panel.cancel_filter_work();
        }
        if !config.enabled
            || !config.visible
            || config.blocked
            || !config.catalog_available
            || language_changed
        {
            panel.ui.hide_status();
        }
        if !config.enabled || !config.visible {
            panel.cancel_upload(None);
            panel.closing_last.set(false);
        }
        if config.expanded || !config.visible {
            panel.ui.root.remove_css_class("history-search-compact");
            panel.ui.root.remove_css_class("history-search-regular");
        }
        panel.ui.root.set_visible(config.enabled && config.visible);
        // The host and parent block input separately. Do not change GTK sensitivity
        // or unmap the layout while a floating dialog covers an allocated pane.
        panel.ui.root.set_sensitive(config.enabled);
        panel.retiring.set(!config.enabled);
        if !config.enabled {
            panel.close_all();
        }
        let scale_changed = previous
            .as_ref()
            .is_none_or(|c| c.text_scale_millis != config.text_scale_millis);
        if scale_changed {
            let old = previous
                .as_ref()
                .map_or(1000, |c| c.text_scale_millis)
                .max(1);
            let preferred = (f64::from(panel.search_width.get())
                * f64::from(config.text_scale_millis)
                / f64::from(old))
            .round() as i32;
            panel.search_width.set(preferred);
            for tab in panel.tabs.entries().iter() {
                tab.set_home_width(preferred);
                tab.scale_home(config.text_scale_millis);
            }
            panel.ui.scale(config.text_scale_millis);
        }
        if scale_changed || previous.as_ref().is_none_or(|c| c.colors != config.colors) {
            panel.ui.colors(config.colors, config.text_scale_millis);
            for tab in panel.tabs.entries().iter() {
                tab.set_search_color(config.colors.muted);
            }
        }
        if language_changed {
            // These popovers capture localized labels when opened. Dismiss
            // rather than leaving a mixed-language card or stale menu.
            panel.hover_session.dismiss_visible();
            for tab in panel.tabs.entries().iter() {
                tab.dismiss_menu();
            }
        }
        if language_changed
            || previous
                .as_ref()
                .is_none_or(|c| c.expanded != config.expanded)
        {
            panel.ui.labels(&config.language, config.expanded);
            for tab in panel.tabs.entries().iter() {
                tab.labels(&config.language, panel.ready.borrow().is_some());
            }
        }
        if (scale_changed
            || config.blocked
            || !config.enabled
            || !config.visible
            || !config.catalog_available
            || previous
                .as_ref()
                .is_none_or(|c| c.profiles != config.profiles || c.language != config.language))
            && let Some(native) = &panel.ui.controls
        {
            native.profile_menu.popdown();
        }
        if previous
            .as_ref()
            .is_some_and(|c| c.profile_root != config.profile_root)
        {
            panel.pins_loaded_root.take();
        }
        if config.catalog_available
            && previous.as_ref().is_some_and(|c| {
                c.profiles != config.profiles || c.profile_root != config.profile_root
            })
        {
            panel.reconcile_profiles(&config);
        }
        panel.sync_memory_timer();
        if panel.ui.controls.is_some() && panel.enabled() && config.catalog_available {
            panel.restore_pins();
        }
        if panel.ui.controls.is_some()
            && panel.enabled()
            && config.catalog_available
            && panel.tabs.active().is_none()
        {
            panel.add_tab(config.profiles.default_id());
        }
        panel.chrome_changed();
        // Prepare the first filter group as soon as the browser becomes
        // available, without creating a WebView for the blank home tab.
        // Appearance, geometry and unrelated profile changes must not queue
        // duplicate preparations while the initial worker is still running.
        if panel.ui.controls.is_some()
            && (previous.as_ref().is_none_or(|old| {
                !old.enabled
                    || !old.visible
                    || old.blocked
                    || old.filter_region != config.filter_region
                    || old.profile_root != config.profile_root
            }) || previous_generation != panel.generation.get())
        {
            panel.preload_protection();
        }
    }
}
impl Drop for BrowserPanel {
    fn drop(&mut self) {
        self.0.close_all();
    }
}

impl Inner {
    fn preload_protection(self: &Rc<Self>) {
        let Some(key) = self.filter_key() else {
            return;
        };
        if self
            .ready
            .borrow()
            .as_ref()
            .is_some_and(|ready| ready.key == key)
        {
            return;
        }
        let generation = self.generation.get();
        let cancel = self.filter_cancel.borrow().clone();
        let weak = Rc::downgrade(self);
        self.spawn_work(async move {
            let Some(panel) = weak.upgrade() else {
                return;
            };
            // A navigation initiated before preloading finishes uses the same
            // gate and reuses the prepared filter instead of recompiling it.
            let _guard = panel.gate.lock().await;
            let current =
                || panel.work_is_current(generation, &key) && !cancel.load(Ordering::Relaxed);
            if !current()
                || panel
                    .ready
                    .borrow()
                    .as_ref()
                    .is_some_and(|ready| ready.key == key)
            {
                return;
            }
            if panel.protection(&key, generation).await.is_err() && current() {
                if panel.ready.borrow().is_some() {
                    panel.notice(|catalog| catalog.browser_ui_protection_update_failed.as_ref());
                } else {
                    panel.notice(|catalog| catalog.browser_ui_protection_prepare_failed.as_ref());
                }
            }
        });
    }

    fn spawn_work(&self, future: impl std::future::Future<Output = ()> + 'static) {
        let mut work = self.work.borrow_mut();
        work.retain(|task| !task.source().is_destroyed());
        work.push(gtk::glib::spawn_future_local(future));
    }

    fn cancel_filter_work(&self) {
        self.filter_cancel
            .replace(Arc::new(AtomicBool::new(false)))
            .store(true, Ordering::Relaxed);
    }

    fn release_resources(&self) {
        self.cancel_filter_work();
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(timer) = self.refresh_timer.borrow_mut().take() {
            timer.remove();
        }
        for task in self.work.borrow_mut().drain(..) {
            task.abort();
        }
        if let Some(timer) = self.memory_timer.borrow_mut().take() {
            timer.remove();
        }
        self.sessions.clear();
        self.ready.replace(None);
        self.ui.set_web_view_visible(false);
        self.ui.hide_status();
        if let Some(native) = &self.ui.controls {
            native.address.set_uri(None, "");
        }
    }

    fn source_invalidated(&self) {
        (self.on_event)(PanelEvent::SourceInvalidated);
    }

    fn invalidate_selection(&self) {
        if let Some(callback) = self.selection_scope_changed.borrow().as_ref() {
            callback();
        }
    }
    fn invalidate_direct_menu(&self) {
        self.invalidate_selection();
        self.direct_menu_epoch
            .set(self.direct_menu_epoch.get().saturating_add(1));
    }

    fn current(&self) -> Option<PanelConfig> {
        self.config.borrow().clone()
    }
    fn enabled(&self) -> bool {
        !self.closing_last.get()
            && self
                .config
                .borrow()
                .as_ref()
                .is_some_and(|c| c.enabled && c.visible && !c.blocked)
    }
    fn catalog_available(&self) -> bool {
        self.config
            .borrow()
            .as_ref()
            .is_some_and(|c| c.catalog_available)
    }

    fn publish_chrome_notice(&self) {
        if !self.chrome_state.ready() || self.retiring.get() || self.owner_gone.get() {
            return;
        }
        let notice = self.ui.status.is_visible().then(|| {
            let mut text = self.ui.status.label().to_string();
            text.truncate(
                text.floor_char_boundary(radiance_desktop::browser_bridge::CHROME_NOTICE_LIMIT),
            );
            text
        });
        (self.on_event)(PanelEvent::ChromeNotice(
            notice.filter(|text| !text.is_empty()),
        ));
    }

    fn pending_notice(&self, text: fn(&Catalog) -> &str) {
        if let Some(c) = self.config.borrow().as_ref() {
            self.ui.show_status(text(c.language.catalog()), false);
        }
    }

    fn notice(&self, text: fn(&Catalog) -> &str) {
        if let Some(c) = self.config.borrow().as_ref() {
            self.ui.show_status(text(c.language.catalog()), true);
        }
    }
}
