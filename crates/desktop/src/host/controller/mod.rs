//! The download model and native Iced window do not change ownership.
mod chrome;
mod connection;
mod downloads;
mod events;
mod geometry;
mod keymap;
mod lifecycle;
mod native_download;
mod presentation;
mod selection;
#[cfg(test)]
mod tests;
mod transition;
mod upload;

use self::{
    connection::{Connection, Incoming},
    presentation::Presentation,
    transition::PanelTransition,
};
use crate::{
    app::{App, BrowserPanelMode, Message},
    graphics::Backend,
    host::{
        chrome as ui_chrome,
        surface::{self, SurfaceEvent},
    },
    runtime::worker::Engine,
    ui,
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{Column, Row, Space, button, column, container, responsive, text},
    window,
};
use radiance_desktop::browser_bridge::{
    BrowserInput, Config, DownloadOffer, HostCommand, HostEvent, ImeSpec, UploadFiles,
};
use std::{collections::VecDeque, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Light,
    Booting,
    Native,
    Retiring,
    Draining,
    Reaping,
    ExitUnconfirmed,
    CleanupFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReapOutcome {
    Exited,
    Unconfirmed,
    CleanupFailed,
}

enum Msg {
    App(Message),
    Chrome(ui_chrome::Event),
    ChromeLoaded(u64, Result<Vec<radiance_browser::PinnedTab>, ()>),
    NativePrepared(u64, u64, native_download::Prepared),
    NativePublished(u64, u64, Option<native_download::Published>),
    NativeCleanup,
    ChromePinRemoved(u64, bool),
    RetryChromePins,
    Surface(u64, SurfaceEvent),
    Input(u64, Incoming),
    FrameAllocated(
        u64,
        Result<iced_runtime::image::Allocation, iced_runtime::image::Error>,
    ),
    Deadline(u64),
    OpenBrowser(u64),
    RetireTimeout(u64),
    Reaped(u64, ReapOutcome),
    CancelShutdown,
    ShutdownAttention(u64),
    RetryCleanup,
    ExitAfterCleanupFailure,
    Scale(u64, u64, f32),
    Keymap(keymap::Request, Option<String>),
    KeymapBackend(
        keymap::Request,
        Option<radiance_platform::offscreen::KeymapBackend>,
    ),
    KeymapDeadline(keymap::Request),
    SelectionDeadline(u64),
    SelectionReady(
        radiance_desktop::browser_bridge::SelectionTicket,
        Option<String>,
    ),
    RetryKeymap,
    HistorySearch(u64, u64, Option<(i32, bool)>),
    TransitionFrame(std::time::Instant),
    TransitionDeadline(u64),
}
impl fmt::Debug for Msg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Desktop event")
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Viewport {
    size: [u32; 2],
    scale: f32,
    history_search: Option<(i32, bool)>,
}
impl Default for Viewport {
    fn default() -> Self {
        Self {
            size: [640, 480],
            scale: 1.,
            history_search: None,
        }
    }
}

struct Desktop {
    app: App,
    chrome: chrome::Chrome,
    phase: Phase,
    recovering: bool,
    gpu_active: bool,
    gpu_failed: bool,
    /// The helper's storage identity is fixed during its lifetime.
    temporary_host: bool,
    gen_id: u64,
    surface_epoch: u64,
    frame_generation: u64,
    connection: Option<Connection>,
    presentation: Presentation,
    transition: Option<PanelTransition>,
    cursor: String,
    browser_focused: bool,
    focus_after_transition: bool,
    ime: Option<ImeSpec>,
    last_config: Option<Config>,
    viewport: Viewport,
    last_viewport: Option<Viewport>,
    viewport_seq: u64,
    resume_geometry: Option<geometry::ResumeGeometry>,
    keymap_probe: keymap::Probe,
    selection_bridge: selection::SelectionBridge,
    divider_ratio: f32,
    download_queue: VecDeque<DownloadOffer>,
    native_downloads: native_download::NativeDownloads,
    replacement_navigation: Option<radiance_desktop::browser_bridge::BrowserOrigin>,
    upload_request: Option<(u64, u64)>,
    shutdown_cycle: u64,
}

pub(crate) fn run(engine: Engine, backend: Backend, login: bool) -> iced::Result {
    iced::daemon(
        move || {
            let mut app = App::new(engine);
            app.graphics = backend;
            let (app, task) = app.start_session(login);
            (Desktop::new(app), task.map(Msg::App))
        },
        Desktop::update,
        view,
    )
    .font(ui::dialogs::picker_icons::BYTES)
    .subscription(|s: &Desktop| {
        let app = s.app.subscription().map(Msg::App);
        if s.transition
            .as_ref()
            .is_some_and(PanelTransition::animating)
            && s.visible()
            && s.resume_geometry.is_none()
        {
            iced::Subscription::batch([app, window::frames().map(Msg::TransitionFrame)])
        } else {
            app
        }
    })
    .title(|_: &Desktop, _| String::from("Radiance"))
    .theme(|s: &Desktop, _| s.app.appearance.iced_theme())
    .scale_factor(|s: &Desktop, _| s.app.preferences.text_size.factor())
    .run()
}

fn view(s: &Desktop, _: window::Id) -> Element<'_, Msg> {
    if s.app.shutdown_requested {
        return shutdown_view(s);
    }
    responsive(move |size| {
        let colors = s.app.appearance.palette();
        let text_scale = s.app.preferences.text_size.factor();
        let mode = s.display_mode();
        let shown = mode != BrowserPanelMode::Hidden;
        let split = mode == BrowserPanelMode::Split;
        let split_width = surface::split_width(size.width, s.divider_ratio, text_scale);
        let divider_width = surface::divider_width(text_scale);
        let split_extent = split_width + divider_width;
        let transition = s.transition.as_ref().filter(|_| shown);
        let target_extent = if split { split_extent } else { 0. };
        let extent = transition.map_or(target_extent, |t| t.extent(split_extent));
        let left_width = if shown {
            (extent - divider_width).max(0.)
        } else {
            size.width
        };
        let left = surface::sliding_history(
            ui::views::base_view(&s.app).map(Msg::App),
            left_width,
            if shown { split_width } else { size.width },
            transition.is_none() && mode != BrowserPanelMode::Expanded,
            transition.is_some() || mode != BrowserPanelMode::Expanded,
        );
        let divider: Element<'_, Msg> = if transition.is_some() {
            // The transition owns the divider position; it is not draggable.
            surface::transition_divider(extent.min(divider_width), text_scale, colors)
                .map(move |event| Msg::Surface(s.surface_epoch, event))
        } else if split {
            surface::divider(size.width, text_scale, colors)
                .map(move |event| Msg::Surface(s.surface_epoch, event))
        } else {
            Space::new().width(0).into()
        };
        let right: Element<'_, Msg> = if shown && s.phase == Phase::CleanupFailed {
            container(
                column![
                    text(s.browser_status()).size(15),
                    lifecycle_action(
                        s.app.language.catalog().browser_security_retry.clone(),
                        colors,
                        || Msg::RetryCleanup
                    ),
                ]
                .spacing(12),
            )
            .padding(16)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(ui::views::flat_panel(colors))
            .into()
        } else if shown && s.keymap_probe.failed {
            keymap_failure_view(s)
        } else if shown {
            let page = s.chrome_needs_page().then(|| {
                surface::view(
                    surface::FrameView {
                        allocation: s.presentation.frame(),
                        pending: s.presentation.pending_frame(),
                        measure: s.visible(),
                        interactive: s.phase == Phase::Native
                            && s.chrome.acknowledged
                            && s.chrome.active_page()
                            && !s.chrome.state.menu_open()
                            && s.visible()
                            && s.resume_geometry.is_none()
                            && s.presentation.matches_viewport(),
                        ime_authority: s.acknowledged_ime_authority(),
                        shortcuts: &s.app.preferences.browser_shortcuts,
                        restore_focus: s.focus_after_transition
                            && transition.is_none()
                            && s.visible()
                            && s.resume_geometry.is_none()
                            && s.presentation.matches_viewport(),
                        revealed_at: s.presentation.revealed_at(),
                        loading_label: s.browser_status(),
                        transition: transition.map(|t| surface::TransitionView {
                            old: &t.old,
                            progress: t.progress.unwrap_or(0.),
                            old_size: ui_chrome::page_size(
                                iced::Size::new(
                                    size.width
                                        - if t.from == BrowserPanelMode::Split {
                                            split_extent
                                        } else {
                                            0.
                                        },
                                    size.height,
                                ),
                                s.chrome.snapshot.active.is_some(),
                            ),
                            target_size: ui_chrome::page_size(
                                iced::Size::new(size.width - target_extent, size.height),
                                s.chrome.snapshot.active.is_some(),
                            ),
                            animating: t.animating(),
                        }),
                    },
                    &s.cursor,
                    s.ime.as_ref().filter(|_| s.native_input_ready()),
                    text_scale,
                    colors,
                    (s.surface_epoch << 1)
                        | u64::from(s.phase == Phase::Native && s.presentation.matches_viewport()),
                )
                .map(move |event| Msg::Surface(s.surface_epoch, event))
            });
            let page = if s.chrome.cold_load_failed() {
                Some(
                    container(
                        column![
                            text(s.chrome_notice().unwrap_or(s.browser_status())).size(15),
                            lifecycle_action(
                                s.app.language.catalog().browser_security_retry.clone(),
                                colors,
                                || Msg::RetryChromePins,
                            ),
                        ]
                        .spacing(12),
                    )
                    .center(Length::Fill)
                    .into(),
                )
            } else {
                page
            };
            ui_chrome::view(
                &s.chrome.state,
                ui_chrome::View {
                    snapshot: &s.chrome.snapshot,
                    profiles: s.chrome_catalog(),
                    language: &s.app.language,
                    colors,
                    expanded: mode == BrowserPanelMode::Expanded,
                    native_mode: s.native_downloads.requested && s.native_mode_available(),
                    native_available: s.native_mode_available(),
                    regular: ui_chrome::regular(size.width - extent),
                    blocked: !s.panel_visible(),
                    ready: s.chrome_ready(),
                    catalog_available: s.chrome_catalog_available(),
                    notice: s.chrome_notice(),
                    shortcuts: &s.app.preferences.browser_shortcuts,
                    units: s.app.preferences.units,
                    history_search: s.chrome.state.history_search(),
                },
                page,
                Msg::Chrome,
            )
        } else {
            Space::new().width(0).into()
        };
        let base = Row::from_vec(vec![left, divider, right])
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        ui::views::compose(&s.app, base, Msg::App)
    })
    .into()
}

fn lifecycle_action(
    label: std::borrow::Cow<'static, str>,
    colors: radiance_desktop::theme::Colors,
    message: fn() -> Msg,
) -> Element<'static, Msg> {
    let control: Element<'static, ()> = button(text(label).size(15))
        .padding([6, 10])
        .style(move |_, status| ui::views::control_style(colors, status, false))
        .on_press(())
        .into();
    control.map(move |()| message())
}

fn keymap_failure_view(s: &Desktop) -> Element<'_, Msg> {
    let colors = s.app.appearance.palette();
    let catalog = s.app.language.catalog();
    container(
        column![
            text(catalog.browser_keymap_failed.clone()).size(15),
            lifecycle_action(catalog.browser_security_retry.clone(), colors, || {
                Msg::RetryKeymap
            }),
            // Expanded mode hides the main toolbar and the native browser
            // controls. A persistent keymap failure must not trap the user.
            lifecycle_action(catalog.browser_ui_hide_browser.clone(), colors, || {
                Msg::App(Message::HideBrowser)
            }),
        ]
        .spacing(12),
    )
    .padding(16)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .style(ui::views::flat_panel(colors))
    .into()
}

fn shutdown_view(s: &Desktop) -> Element<'_, Msg> {
    let colors = s.app.appearance.palette();
    let catalog = s.app.language.catalog();
    let reason = match s.phase {
        Phase::Light => catalog.shutdown_waiting_downloads.as_ref(),
        Phase::ExitUnconfirmed => catalog.shutdown_browser_exit_unconfirmed.as_ref(),
        Phase::CleanupFailed => catalog.shutdown_browser_cleanup_failed.as_ref(),
        _ => catalog.browser_waiting_for_exit.as_ref(),
    };
    let action = |label, msg| lifecycle_action(label, colors, msg);
    let mut controls = Column::new().spacing(4);
    if s.phase == Phase::CleanupFailed {
        controls = controls.push(action(catalog.browser_security_retry.clone(), || {
            Msg::RetryCleanup
        }));
        if s.app.shutdown_ready() {
            controls = controls.push(action(catalog.shutdown_exit_anyway.clone(), || {
                Msg::ExitAfterCleanupFailure
            }));
        }
    }
    controls = controls.push(action(catalog.shutdown_cancel_exit.clone(), || {
        Msg::CancelShutdown
    }));
    container(
        column![
            text(&catalog.shutdown_title)
                .font(ui::views::HEADING)
                .size(28),
            text(reason).size(15),
            controls,
        ]
        .spacing(16)
        .align_x(Alignment::Start),
    )
    .padding(24)
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

impl Desktop {
    fn new(app: App) -> Self {
        let presentation = Presentation::streaming(app.graphics != Backend::Software);
        Self {
            app,
            chrome: Default::default(),
            phase: Phase::Light,
            recovering: false,
            gpu_active: false,
            gpu_failed: false,
            temporary_host: false,
            gen_id: 0,
            surface_epoch: 0,
            frame_generation: 0,
            connection: None,
            presentation,
            transition: None,
            cursor: String::from("default"),
            browser_focused: false,
            focus_after_transition: false,
            ime: None,
            last_config: None,
            viewport: Viewport::default(),
            last_viewport: None,
            viewport_seq: 0,
            resume_geometry: None,
            keymap_probe: keymap::Probe::default(),
            selection_bridge: Default::default(),
            divider_ratio: 0.5,
            download_queue: VecDeque::new(),
            native_downloads: Default::default(),
            replacement_navigation: None,
            upload_request: None,
            shutdown_cycle: 0,
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        let was_shutting_down = self.app.shutdown_requested;
        let task = self.update_event(msg);
        let task = Task::batch([task, self.sync_selection_bridge()]);
        if self.phase != Phase::Native || self.temporary_host {
            // A candidate from a retired or failed helper cannot authorize
            // capture in its successor, even if a GPU fallback is pending.
            self.app.cancel_browser_offer_check();
        }
        if self.shutdown_ready() {
            return Task::batch([task, iced::exit()]);
        }
        if !was_shutting_down && self.app.shutdown_requested {
            self.shutdown_cycle = self.shutdown_cycle.wrapping_add(1);
            let cycle = self.shutdown_cycle;
            // Tray-only shutdowns remain silent when fast. If cleanup takes
            // time, give the user visible progress and a way to cancel exit.
            return Task::batch([
                task,
                Task::future(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    Msg::ShutdownAttention(cycle)
                }),
            ]);
        }
        task
    }

    fn shutdown_ready(&self) -> bool {
        self.app.shutdown_ready() && self.phase == Phase::Light && self.connection.is_none()
    }

    fn frame_completed(&mut self, task: Task<Msg>, failed: bool) -> Task<Msg> {
        if let Some(t) = &mut self.transition
            && t.target_synced
            && t.progress.is_none()
            && self
                .presentation
                .frame()
                .is_some_and(|frame| frame != &t.old)
        {
            t.begin();
        }
        if failed && self.visible() {
            self.transport_failure()
        } else {
            Task::batch([
                task,
                self.flush_chrome_demand(),
                self.flush_replacement_navigation(),
            ])
        }
    }

    fn update_event(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::CancelShutdown if self.app.shutdown_requested => {
                self.app.shutdown_requested = false;
                self.app.browser_panel = BrowserPanelMode::Hidden;
                Task::batch([self.maybe_show_download(), self.reconcile()])
            }
            Msg::ShutdownAttention(cycle)
                if self.shutdown_cycle == cycle && !self.shutdown_ready() =>
            {
                self.app.show_shutdown_window().map(Msg::App)
            }
            Msg::RetryCleanup if self.phase == Phase::CleanupFailed => self.retry_vault_cleanup(),
            Msg::ExitAfterCleanupFailure
                if self.phase == Phase::CleanupFailed && self.app.shutdown_ready() =>
            {
                iced::exit()
            }
            Msg::App(m) => self.message(m),
            Msg::Chrome(event) => self.chrome_event(event),
            Msg::ChromeLoaded(serial, result) => self.finish_chrome_load(serial, result),
            Msg::ChromePinRemoved(serial, ok) => self.finish_chrome_pin(serial, ok),
            Msg::RetryChromePins => self.retry_chrome_load(),
            Msg::Surface(g, SurfaceEvent::FramePrepared { ticket, success })
                if g == self.surface_epoch =>
            {
                let (task, failed) = self.presentation.complete_stream(ticket, success);
                self.frame_completed(task, failed)
            }
            Msg::Surface(g, event) if g == self.surface_epoch => self.surface(event),
            Msg::Input(g, Incoming::WriteFailed)
                if g == self.gen_id && self.connection.is_some() =>
            {
                self.transport_failure()
            }
            Msg::Input(g, Incoming::Disconnected)
                if g == self.gen_id && self.connection.is_some() =>
            {
                self.disconnected()
            }
            Msg::Input(g, Incoming::FrameAvailable)
                if g == self.gen_id && self.connection.is_some() =>
            {
                if let Some(frame) = self.connection.as_ref().and_then(Connection::take_frame)
                    && matches!(self.phase, Phase::Booting | Phase::Native)
                    && self.visible()
                    && self.chrome_needs_page()
                    && self.resume_geometry.is_none()
                    && self.transition.as_ref().is_none_or(|t| t.target_synced)
                {
                    return self.presentation.submit(frame);
                }
                Task::none()
            }
            Msg::FrameAllocated(ticket, result) => {
                let (task, failed) = self.presentation.complete(ticket, result);
                self.frame_completed(task, failed)
            }
            Msg::Input(g, Incoming::Event(HostEvent::DownloadOffer(offer)))
                if g == self.gen_id && self.connection.is_some() =>
            {
                if self.phase == Phase::Native
                    && !self.temporary_host
                    && self.download_queue.len() < 16
                    && let Some(task) = self.app.offer_browser_replacement(&offer)
                {
                    if self.app.replacement_waiting.is_none() {
                        self.replacement_navigation = None;
                    }
                    return Task::batch([task.map(Msg::App), self.reconcile()]);
                }
                self.queue_download(offer)
            }
            Msg::Input(g, Incoming::Event(e)) if g == self.gen_id && self.connection.is_some() => {
                self.native(e)
            }
            Msg::Reaped(g, outcome) if g == self.gen_id && self.phase == Phase::Reaping => {
                self.phase = match outcome {
                    ReapOutcome::Exited => {
                        self.app.browser_has_protected_host = false;
                        self.app.browser_has_temporary_host = false;
                        self.temporary_host = false;
                        if !self.app.browser_catalog_available()
                            && !self.app.browser_temporary_session
                        {
                            // The old protected helper is gone. A visible
                            // retained pane cannot authorize a fresh host.
                            self.app.browser_panel = BrowserPanelMode::Hidden;
                        }
                        Phase::Light
                    }
                    ReapOutcome::Unconfirmed => Phase::ExitUnconfirmed,
                    ReapOutcome::CleanupFailed => Phase::CleanupFailed,
                };
                let native = if outcome != ReapOutcome::Unconfirmed {
                    self.native_host_gone()
                } else {
                    Task::none()
                };
                Task::batch([self.maybe_show_download(), native, self.reconcile()])
            }
            Msg::NativePrepared(g, ticket, result) => self.native_prepared(g, ticket, result),
            Msg::NativePublished(g, ticket, result) => self.native_published(g, ticket, result),
            Msg::NativeCleanup => Task::none(),
            Msg::OpenBrowser(g) if g == self.gen_id && self.can_open() => self.start(),
            Msg::Deadline(g)
                if g == self.gen_id
                    && (self.phase == Phase::Booting
                        || (self.phase == Phase::Native
                            && self.visible()
                            && self.chrome_needs_page()
                            // The explicit keymap retry pane has no surface
                            // primitive to prepare until the user retries.
                            && !self.keymap_probe.failed
                            && self.presentation.frame().is_none())) =>
            {
                self.disconnected()
            }
            Msg::RetireTimeout(g) if g == self.gen_id && self.phase == Phase::Retiring => {
                if self.recovering {
                    self.restore(true, true)
                } else {
                    self.transport_failure()
                }
            }
            Msg::Keymap(request, map) => self.complete_keymap(request, map),
            Msg::KeymapBackend(request, backend) => self.complete_keymap_backend(request, backend),
            Msg::KeymapDeadline(request) => self.keymap_deadline(request),
            Msg::SelectionDeadline(nonce) => self.selection_deadline(nonce),
            Msg::SelectionReady(ticket, text) => self.selection_ready(ticket, text),
            Msg::RetryKeymap if self.keymap_probe.failed && self.visible() => self.refresh_keymap(),
            Msg::TransitionFrame(now) => {
                if self.visible()
                    && self.resume_geometry.is_none()
                    && self.transition.as_mut().is_some_and(|t| t.advance(now))
                {
                    self.transition = None;
                    self.surface_epoch = self.surface_epoch.wrapping_add(1);
                }
                Task::none()
            }
            Msg::TransitionDeadline(g) => self.transition_timeout(g),
            Msg::Scale(g, seq, scale)
                if g == self.gen_id && seq == self.viewport_seq && self.visible() =>
            {
                self.measured_scale(scale)
            }
            Msg::HistorySearch(g, seq, search)
                if g == self.gen_id && seq == self.viewport_seq && self.visible() =>
            {
                self.measured_search(search)
            }
            _ => Task::none(),
        }
    }

    fn message(&mut self, m: Message) -> Task<Msg> {
        // The surface ignores input while resizing. A window blur during that
        // interval must still revoke the queued restoration and any focus
        // event already published for its old surface generation.
        if self.focus_after_transition
            && matches!(&m, Message::TrayWindow(id, window::Event::Unfocused)
                if Some(*id) == self.app.presentation_window())
        {
            self.focus_after_transition = false;
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
        }
        if matches!(&m, Message::TrayWindow(id, window::Event::Unfocused)
            if Some(*id) == self.app.presentation_window())
            && self.browser_focused
        {
            self.keymap_probe.cancel();
            self.browser_focused = false;
            self.ime = None;
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            let _ = self.send(HostCommand::Input(BrowserInput::Focus(false)));
        }
        if matches!(m, Message::ExpandBrowser)
            && (self.transition.is_some() || self.app.replacement_waiting.is_some())
        {
            return Task::none();
        }
        let before = self.app.browser_panel;
        let resized = matches!(&m, Message::TrayWindow(id, window::Event::Resized(_))
            if Some(*id) == self.app.presentation_window());
        let native_before = self.app.native_draft_ticket();
        let task = self.app.update(m).map(Msg::App);
        let native = self.native_after_message(native_before);
        if !self.panel_visible() {
            self.chrome.state.dismiss();
            self.cancel_cold_demand();
        }
        if let Some(origin) = self.app.take_replacement_navigation() {
            self.replacement_navigation = Some(origin);
        }
        let cancellation = if self.app.replacement_waiting.is_some()
            && (!self.app.browser_enabled() || self.app.browser_panel == BrowserPanelMode::Hidden)
        {
            self.app.cancel_browser_replacement().map(Msg::App)
        } else {
            Task::none()
        };
        if self.app.replacement_waiting.is_none() {
            self.replacement_navigation = None;
            self.chrome.replacement_pending = None;
        }
        let transition = self.begin_transition(before);
        let focus = if before == BrowserPanelMode::Hidden
            && self.phase == Phase::Light
            && self.chrome_ready()
            && self.panel_visible()
            && !self.chrome_needs_page()
        {
            ui_chrome::State::focus_address(&self.chrome.snapshot).map(Msg::Chrome)
        } else {
            Task::none()
        };
        let measure = if before != self.app.browser_panel || (resized && !self.chrome_needs_page())
        {
            self.measure_chrome_history()
        } else {
            Task::none()
        };
        if self.display_mode() == BrowserPanelMode::Hidden {
            self.transition = None;
        }
        let upload = self.flush_upload_result();
        let reconcile = self.reconcile();
        let navigation = self.flush_replacement_navigation();
        Task::batch([
            task,
            native,
            cancellation,
            transition,
            focus,
            measure,
            upload,
            self.maybe_show_download(),
            reconcile,
            navigation,
        ])
    }
}
