//! Private GTK surface for the browser pane. The shared desktop never maps this window.
mod selection;
mod traversal;
use super::EventSink;
use crate::panel::{BrowserPanel, PanelConfig, PanelEvent};
use radiance_browser::gtk::{self, gio, glib, prelude::*};
use radiance_desktop::browser_bridge::{
    BrowserInput, Config, HostCommand, HostEvent, ImeInput, SourceDocument, SourceQuery,
    SourceReply,
};
use radiance_platform::offscreen::{Compositor, ImeInput as NativeIme, Input};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

const VAULT_RETIREMENT_GRACE: Duration = Duration::from_secs(10);

pub(super) struct Host {
    application: gtk::Application,
    window: gtk::ApplicationWindow,
    panel: BrowserPanel,
    compositor: Compositor,
    sink: EventSink,
    selection_last: Cell<u64>,
    selection_ticket: Cell<Option<radiance_desktop::browser_bridge::SelectionTicket>>,
    presented: Cell<bool>,
    enabled_visible: Cell<bool>,
    text_scale: Cell<f32>,
    retired: Cell<bool>,
    storage_idle_since: Cell<Option<Instant>>,
    last_frame_generation: Cell<u64>,
    paint_generation: Cell<Option<u64>>,
    paint_reported: Cell<bool>,
    source_revision: Rc<Cell<u64>>,
    source_tracking: Rc<Cell<bool>>,
    source_last_request: Cell<u64>,
    traversal: traversal::Traversal,
    paint_handler: RefCell<Option<(gtk::gdk::FrameClock, glib::SignalHandlerId)>>,
}
impl Host {
    pub(super) fn new(
        application: &gtk::Application,
        sink: EventSink,
        config: Config,
        compositor: Compositor,
    ) -> Rc<Self> {
        // This helper alone uses a synthetic monitor whose mode follows the
        // pane. Keep WebKit font DPI independent of that changing geometry.
        // Preserve a valid desktop-provided font DPI.
        if let Some(settings) = gtk::Settings::default() {
            if settings.gtk_xft_dpi() <= 0 {
                settings.set_gtk_xft_dpi(96 * 1024);
            }
            // Private GTK seat supports PRIMARY; do not alter desktop settings.
            settings.set_gtk_enable_primary_paste(true);
        }
        let title: &str = config.language.catalog().browser_ui_window_title.as_ref();
        let focus_window: traversal::Window = glib::Object::builder()
            .property("application", application)
            .property("title", title)
            .property("decorated", false)
            .property("default-width", config.size[0].clamp(1, 8192) as i32)
            .property("default-height", config.size[1].clamp(1, 8192) as i32)
            .build();
        let window: gtk::ApplicationWindow = focus_window.clone().upcast();
        let source_revision = Rc::new(Cell::new(1));
        let source_tracking = Rc::new(Cell::new(false));
        let panel = BrowserPanel::new(config.external_chrome, {
            let sink = sink.clone();
            let source_revision = source_revision.clone();
            let source_tracking = source_tracking.clone();
            move |event| {
                sink.emit(match event {
                    PanelEvent::SourceInvalidated => {
                        let revision = bump_source_revision(&source_revision);
                        if !source_tracking.get() {
                            return;
                        }
                        HostEvent::SourceInvalidated(revision)
                    }
                    PanelEvent::ChromeState(state) => HostEvent::ChromeState(state),
                    PanelEvent::ChromeNotice(notice) => HostEvent::ChromeNotice(notice),
                    PanelEvent::WebProcessTerminated { tab, reason } => {
                        HostEvent::WebProcessTerminated { tab, reason }
                    }
                    PanelEvent::ChromeFocusAddress => HostEvent::ChromeFocusAddress,
                    PanelEvent::ChromeReplacementRejected { serial } => {
                        HostEvent::ChromeReplacementRejected { serial }
                    }
                    PanelEvent::Hide => HostEvent::Hide,
                    PanelEvent::LastTabClosed => HostEvent::LastTabClosed,
                    PanelEvent::ExpandToggle => HostEvent::ExpandToggle,
                    PanelEvent::ManageProfiles => HostEvent::ManageProfiles,
                    PanelEvent::DownloadOffer(offer) => HostEvent::DownloadOffer(offer),
                    PanelEvent::NativeDownloadOffer(offer) => HostEvent::NativeDownloadOffer(offer),
                    PanelEvent::NativeDownloadProgress { ticket, received } => {
                        HostEvent::NativeDownloadProgress { ticket, received }
                    }
                    PanelEvent::NativeDownloadFinished { ticket, success } => {
                        HostEvent::NativeDownloadFinished { ticket, success }
                    }
                    PanelEvent::DirectDownloadIntent(intent) => {
                        HostEvent::DirectDownloadIntent(intent)
                    }
                    PanelEvent::ChooseUpload { id, multiple } => {
                        HostEvent::ChooseUpload { id, multiple }
                    }
                    PanelEvent::CancelUpload(id) => HostEvent::CancelUpload(id),
                })
            }
        });
        window.set_child(Some(panel.widget()));
        let quit = gio::SimpleAction::new("radiance-quit", None);
        quit.connect_activate({
            let sink = sink.clone();
            move |_, _| sink.emit(HostEvent::Quit)
        });
        application.add_action(&quit);
        application.set_accels_for_action("app.radiance-quit", &["<Control>q"]);
        window.connect_close_request({
            let sink = sink.clone();
            move |_| {
                sink.emit(HostEvent::Close);
                glib::Propagation::Stop
            }
        });
        let host = Rc::new(Self {
            application: application.clone(),
            window,
            panel,
            compositor,
            sink,
            selection_last: Cell::new(0),
            selection_ticket: Cell::new(None),
            presented: Cell::new(false),
            enabled_visible: Cell::new(false),
            text_scale: Cell::new(1.),
            retired: Cell::new(false),
            storage_idle_since: Cell::new(None),
            last_frame_generation: Cell::new(0),
            paint_generation: Cell::new(None),
            paint_reported: Cell::new(false),
            source_revision,
            source_tracking,
            source_last_request: Cell::new(0),
            traversal: traversal::Traversal::default(),
            paint_handler: RefCell::new(None),
        });
        let weak = Rc::downgrade(&host);
        host.panel.connect_selection_scope(move || {
            if let Some(host) = weak.upgrade() {
                host.revoke_selection(None);
            }
        });
        let weak = Rc::downgrade(&host);
        host.panel.connect_geometry(move || {
            if let Some(host) = weak.upgrade() {
                host.regular_layout();
            }
        });
        let weak = Rc::downgrade(&host);
        host.window.connect_map(move |_| {
            if let Some(host) = weak.upgrade() {
                host.disarm_paint();
                host.paint_reported.set(false);
                host.arm_paint();
            }
        });
        focus_window.observe(&host);
        host.configure(config);
        host
    }
    pub(super) fn ready(&self) {
        self.sink.emit(HostEvent::Ready);
    }
    fn configure(self: &Rc<Self>, c: Config) {
        self.invalidate_source();
        if self.panel.external() != c.external_chrome {
            self.sink
                .fail("Browser presentation mode changed unexpectedly.");
            return;
        }
        let title = c.language.catalog().browser_ui_window_title.as_ref();
        if self.window.title().as_deref() != Some(title) {
            self.window.set_title(Some(title));
        }
        self.text_scale.set(if c.text_scale.is_finite() {
            c.text_scale.clamp(0.5, 4.)
        } else {
            1.
        });
        let visible = c.enabled && c.visible && !c.blocked;
        if !visible {
            // Deliver GtkText's focus-out before hiding its containing widgets.
            self.clear_focus();
            self.compositor.set_visible(false);
        }
        self.enabled_visible.set(visible);
        self.panel.sync(PanelConfig {
            language: c.language,
            filter_region: c.filter_region,
            search_engine: c.search_engine,
            units: c.units,
            text_scale_millis: (self.text_scale.get() * 1000.).round() as u16,
            colors: c.colors,
            catalog_available: c.catalog_available,
            profiles: c.profiles,
            profile_root: c
                .profile_root
                .map(radiance_platform::process::ipc::path_from_bytes),
            enabled: c.enabled,
            memory_saver: c.memory_saver_secs.map(Duration::from_secs),
            expanded: c.expanded,
            blocked: c.blocked,
            visible: c.enabled && c.visible,
        });

        self.sync_visibility();
        if c.visible {
            self.regular_layout();
        }
    }
    fn regular_layout(&self) {
        self.panel
            .set_regular_layout(self.panel.widget().width() as f32 / self.text_scale.get() >= 640.);
    }
    fn clear_focus(&self) {
        self.traversal.clear();
        self.panel.direct_menu_focused(false);
        gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
    }

    fn sync_visibility(self: &Rc<Self>) {
        let shown = self.presented.get() && self.enabled_visible.get() && !self.retired.get();
        self.panel.direct_menu_presented(shown);
        if !shown && self.window.is_visible() {
            self.clear_focus();
        }
        self.compositor.set_visible(shown);
        if shown && !self.window.is_visible() {
            self.window.present();
        } else if self.retired.get() && self.window.is_visible() {
            self.window.set_visible(false);
        }
        // Concealment stops painting and input but deliberately keeps GTK
        // mapped. Hide the panel's semantic subtree as well, so assistive
        // clients cannot discover controls behind a desktop dialog.
        if shown {
            self.panel
                .widget()
                .reset_state(gtk::AccessibleState::Hidden);
        } else {
            self.panel
                .widget()
                .update_state(&[gtk::accessible::State::Hidden(true)]);
        }
        if shown {
            self.arm_paint();
        } else {
            // Concealed frames cannot complete the fence. Resume will arm a
            // new generation; keep this one dormant until then.
            self.disarm_paint();
            self.paint_reported.set(false);
        }
        // The private toplevel is not a desktop window. Retain its Wayland
        // surface across temporary concealment, pausing compositor frames and
        // keeping the allocated children mapped during floating dialogs. Unmapping it here can leave
        // old GDK frame callbacks outstanding when the same window remaps.
    }
    fn disarm_paint(&self) {
        if let Some((clock, handler)) = self.paint_handler.take() {
            clock.disconnect(handler);
        }
    }

    fn paint_visible(&self) -> bool {
        self.window.is_mapped()
            && self.presented.get()
            && self.enabled_visible.get()
            && !self.retired.get()
    }

    fn arm_paint(self: &Rc<Self>) {
        let Some(generation) = self.paint_generation.get() else {
            return;
        };
        if !self.paint_visible()
            || self.paint_reported.get()
            || self.paint_handler.borrow().is_some()
        {
            return;
        }
        let Some(clock) = self.window.frame_clock() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let handler = clock.connect_after_paint(move |_| {
            let Some(host) = weak.upgrade() else { return };
            host.disarm_paint();
            let weak = Rc::downgrade(&host);
            // Let all toolkit after-paint handlers finish their commits
            // before asking the compositor for an ordered configure fence.
            glib::idle_add_local_once(move || {
                if let Some(host) = weak.upgrade()
                    && host.paint_generation.get() == Some(generation)
                    && host.paint_visible()
                    && !host.paint_reported.replace(true)
                {
                    host.compositor.frame_painted(generation);
                }
            });
        });
        self.paint_handler.replace(Some((clock, handler)));
        self.window.queue_draw();
    }

    /// Used by the jointly versioned, future anchor query after a fresh
    /// presentation fence. Never expose a previous-frame layout.
    pub(super) fn source_anchor(&self, generation: u64) -> Option<crate::panel::SourceAnchor> {
        if !self.paint_visible()
            || self.last_frame_generation.get() != generation
            || self
                .paint_generation
                .get()
                .is_some_and(|g| g != generation || !self.paint_reported.get())
        {
            return None;
        }
        self.panel.source_anchor(&self.window)
    }
    fn invalidate_source(&self) {
        self.traversal.cancel();
        let revision = bump_source_revision(&self.source_revision);
        if self.source_tracking.get() {
            self.sink.emit(HostEvent::SourceInvalidated(revision));
        }
    }

    fn source_policy(&self, active: bool) {
        if self.source_tracking.replace(active) != active && active {
            self.sink
                .emit(HostEvent::SourceInvalidated(self.source_revision.get()));
        }
    }

    fn reply_source(&self, query: SourceQuery) {
        let revision = self.source_revision.get();
        let document = if query.valid() && query.request > self.source_last_request.get() {
            self.source_last_request.set(query.request);
            if self.source_tracking.get() && query.revision == revision && revision != u64::MAX {
                self.source_anchor(query.frame)
                    .filter(|anchor| anchor.tab == query.tab)
                    .map(|anchor| SourceDocument {
                        document: anchor.document,
                        token: anchor.token,
                        bounds: anchor.bounds,
                    })
                    .filter(SourceDocument::valid)
            } else {
                None
            }
        } else {
            None
        };
        self.sink.emit(HostEvent::SourceReply(SourceReply {
            query,
            revision,
            document,
        }));
    }

    pub(super) fn command(self: &Rc<Self>, cmd: HostCommand) {
        match cmd {
            HostCommand::Stop => self.owner_gone(),
            HostCommand::NativeDownloadCancel(ticket) => self.panel.cancel_native_download(ticket),
            _ if self.retired.get() => {}
            HostCommand::FocusTraversal(travel) => self.offer_travel(travel),
            HostCommand::FocusEnter(travel) => self.enter_travel(travel),
            HostCommand::SourcePolicy(active) => self.source_policy(active),
            HostCommand::SourceQuery(query) => self.reply_source(query),
            HostCommand::NativeDownloadPolicy(enabled) => {
                self.panel.native_download_policy(enabled)
            }
            HostCommand::NativeDownloadGrant(grant) => self.panel.grant_native_download(grant),
            HostCommand::ChromeBootstrap(seed) => {
                let sink = self.sink.clone();
                if !self.panel.bootstrap(seed, move || sink.inventory_failed()) {
                    self.sink.inventory_failed();
                }
            }
            HostCommand::ChromeAction(request) => {
                if !self.panel.chrome_action(request) {
                    self.sink.fail("Invalid browser chrome action sequence.");
                }
            }
            HostCommand::ChromeReplacement { serial, origin } => {
                if !self.panel.chrome_replacement(serial, origin) {
                    self.sink.fail("Invalid browser chrome action sequence.");
                }
            }
            HostCommand::Configure(c) => self.configure(*c),
            HostCommand::Present | HostCommand::Conceal => {
                let shown = matches!(cmd, HostCommand::Present);
                if self.presented.replace(shown) != shown {
                    self.invalidate_source();
                }
                self.sync_visibility();
            }
            HostCommand::Viewport {
                size,
                scale,
                history_search,
            } => {
                if size.contains(&0)
                    || size.iter().any(|&n| n > 8192)
                    || !scale.is_finite()
                    || !(0.25..=16.).contains(&scale)
                {
                    return;
                }
                self.invalidate_source();
                self.compositor.resize(size, scale);
                if !self.window.is_mapped() {
                    self.window.set_default_size(size[0] as i32, size[1] as i32);
                }
                if let Some((w, compact)) = history_search {
                    self.panel.set_history_search_geometry(w, compact);
                }
            }
            HostCommand::FrameGeneration(generation) => {
                if generation <= self.last_frame_generation.get() {
                    return;
                }
                self.invalidate_source();
                self.last_frame_generation.set(generation);
                self.disarm_paint();
                self.paint_generation.set(None);
                self.compositor.frame_generation(generation);
            }
            HostCommand::FramePaintGeneration(generation) => {
                if generation <= self.last_frame_generation.get() {
                    return;
                }
                self.invalidate_source();
                self.last_frame_generation.set(generation);
                self.disarm_paint();
                self.paint_generation.set(Some(generation));
                self.paint_reported.set(false);
                self.compositor.frame_paint_generation(generation);
                self.arm_paint();
            }
            HostCommand::FrameTransport(offer) => {
                if !offer.valid() {
                    return;
                }
                let caps = match offer.mode {
                    radiance_desktop::browser_bridge::FrameTransport::Rgba => None,
                    radiance_desktop::browser_bridge::FrameTransport::Dmabuf(caps) => {
                        Some((caps.device_id, caps.modifiers))
                    }
                };
                self.compositor.frame_transport(offer.request, caps);
            }
            HostCommand::AbandonGpuFrame { generation, seq } => {
                self.compositor.abandon_gpu_frame(generation, seq);
            }
            HostCommand::FrameRelease { generation, seq } => {
                self.compositor.frame_release(generation, seq)
            }
            HostCommand::Input(ev) => {
                self.note_traversal_input(&ev);
                if let BrowserInput::SelectionCancel { nonce } = &ev {
                    self.revoke_selection(Some(*nonce));
                    return;
                }
                // Focus loss revokes a previously selected menu even when GTK
                // remains mapped underneath a concealed or covered pane.
                if matches!(
                    &ev,
                    BrowserInput::Focus(false) | BrowserInput::RawKeyboardRevoked
                ) {
                    self.panel.direct_menu_focused(false);
                }
                // Install the system keymap even before the first frame or while hidden.
                if !(self.presented.get() && self.enabled_visible.get())
                    && !matches!(
                        &ev,
                        BrowserInput::Keymap(_) | BrowserInput::InstallKeymap { .. }
                    )
                {
                    return;
                }
                if matches!(&ev, BrowserInput::Focus(true)) {
                    self.panel.direct_menu_focused(true);
                }
                if matches!(
                    &ev,
                    BrowserInput::RawKey { pressed: true, .. }
                        | BrowserInput::Button { pressed: true, .. }
                        | BrowserInput::Key { pressed: true, .. }
                        | BrowserInput::InstallRawKeymap { .. }
                        | BrowserInput::RawKeyboardRevoked
                        | BrowserInput::Focus(false)
                ) {
                    self.revoke_selection(None);
                }
                self.compositor.input(match ev {
                    BrowserInput::SelectionPress {
                        nonce,
                        scope,
                        kind,
                        input,
                    } => {
                        self.selection_press(nonce, scope, kind, input);
                        return;
                    }
                    BrowserInput::SelectionReply { ticket, text } => {
                        self.selection_reply(ticket, text);
                        return;
                    }
                    BrowserInput::SelectionCancel { .. } => return,
                    BrowserInput::Ime { generation, input } => Input::Ime {
                        generation,
                        input: match input {
                            ImeInput::Batch {
                                authority,
                                preedit,
                                selection,
                                commit,
                            } => NativeIme::Batch {
                                authority: Some(authority),
                                preedit,
                                selection,
                                commit,
                            },
                            ImeInput::Preedit(text, selection) => {
                                NativeIme::Preedit(text, selection)
                            }
                            ImeInput::Commit(text) => NativeIme::Commit(text),
                            ImeInput::Closed => NativeIme::Closed,
                        },
                    },
                    BrowserInput::Keymap(map) => Input::Keymap(map),
                    BrowserInput::InstallKeymap { token, map } => {
                        Input::InstallKeymap { token, map }
                    }
                    BrowserInput::Pointer(p) => Input::Pointer(p),
                    BrowserInput::Button { button, pressed } => Input::Button { button, pressed },
                    BrowserInput::Scroll { x, y, lines } => Input::Scroll { x, y, lines },
                    BrowserInput::Key { code, pressed } => Input::Key { code, pressed },
                    BrowserInput::InstallRawKeymap {
                        token,
                        identity,
                        sequence,
                        map,
                        masks,
                        repeat,
                    } => Input::InstallRawKeymap {
                        token,
                        map,
                        state: radiance_platform::offscreen::RawKeyboardState {
                            identity,
                            sequence,
                            masks,
                            repeat,
                        },
                    },
                    BrowserInput::RawKeyboardState {
                        identity,
                        sequence,
                        masks,
                        repeat,
                    } => Input::RawKeyboardState(radiance_platform::offscreen::RawKeyboardState {
                        identity,
                        sequence,
                        masks,
                        repeat,
                    }),
                    BrowserInput::RawKey {
                        code,
                        pressed,
                        identity,
                        sequence,
                        masks,
                    } => Input::RawKey(radiance_platform::offscreen::RawKey {
                        code,
                        pressed,
                        identity,
                        sequence,
                        masks,
                    }),
                    BrowserInput::RawKeyboardRevoked => Input::RawKeyboardRevoked,
                    BrowserInput::Focus(value) => Input::Focus(value),
                    BrowserInput::Clipboard(s) => Input::Clipboard(s),
                });
            }
            HostCommand::Shortcut(action) => {
                self.revoke_selection(None);
                if self.presented.get() && self.enabled_visible.get() {
                    self.panel.shortcut(action);
                }
            }
            HostCommand::PageZoom { tab, action } => {
                self.revoke_selection(None);
                if self.presented.get() && self.enabled_visible.get() {
                    self.panel.page_zoom(tab, action);
                }
            }
            HostCommand::UploadResult { id, files } => self.panel.finish_upload(id, files),
            HostCommand::OpenReplacement(origin) => self.panel.open_replacement(origin),
            HostCommand::Retire => self.retire(),
        }
    }
    pub(super) fn owner_gone(self: &Rc<Self>) {
        self.panel.owner_gone();
        self.retire();
    }
    pub(super) fn retire(self: &Rc<Self>) {
        if self.retired.replace(true) {
            return;
        }
        self.invalidate_source();
        self.paint_generation.set(None);
        self.sync_visibility();
        self.panel.retire();
        // The command reader's hold can disappear at EOF. Keep dispatching
        // GTK after destroying the last window until all transfers and vaults
        // have actually closed, including when the desktop itself exits.
        let drain_hold = self.application.hold();
        // Retirement is final. Unroot GTK's presentation, including transient
        // input/focus state, before waiting for native storage to drain.
        self.window.set_child(None::<&gtk::Widget>);
        self.window.destroy();
        self.sink.emit(HostEvent::Retired);
        if self.finish_if_drained() {
            return;
        }
        let host = self.clone();
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let _hold = &drain_hold;
            if host.finish_if_drained() {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
    fn finish_if_drained(&self) -> bool {
        use radiance_platform::browser_storage::{
            quiesce_vaults_for_process_exit, vault_operations_idle, vaults_drained,
        };
        // Aborting a GTK future does not cancel its blocking keyring or
        // profile-open worker. Accepted transfers and opening workers must
        // finish even if the owner disconnected.
        if !self.panel.is_drained() || !vault_operations_idle() {
            self.storage_idle_since.set(None);
            return false;
        }
        if vaults_drained() {
            self.sink.emit(HostEvent::Drained);
            self.application.quit();
            return true;
        }
        let now = Instant::now();
        let idle = self.storage_idle_since.get().unwrap_or(now);
        self.storage_idle_since.set(Some(idle));
        if now.saturating_duration_since(idle) >= VAULT_RETIREMENT_GRACE
            && quiesce_vaults_for_process_exit()
        {
            // A retired WebKit process can retain an otherwise idle native
            // session indefinitely. Exit through GTK so the OS closes its
            // handles. Never report Drained or force/detach the mount:
            // recovery after process exit must take its lock and unmount
            // it normally after the native children close.
            eprintln!(
                "Radiance: retired browser storage is still closing; normal vault recovery will follow process exit."
            );
            self.application.quit();
            return true;
        }
        false
    }
}
fn bump_source_revision(revision: &Cell<u64>) -> u64 {
    let next = revision.get().saturating_add(1);
    revision.set(next);
    next
}
#[cfg(test)]
#[path = "smoke.rs"]
mod smoke;
