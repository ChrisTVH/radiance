//! The download model and native Iced window do not change ownership.
mod chrome;
mod connection;
#[cfg(feature = "browser-gpu")]
pub(in crate::host) use connection::{FrameLease, InFlightFrame};
mod downloads;
mod events;
mod frame_transport;
mod geometry;
mod graft;
mod keymap;
mod lifecycle;
mod native_download;
mod presentation;
mod selection;
mod source;
#[cfg(test)]
mod tests;
mod transition;
mod travel;
mod upload;

use self::{
    connection::{Connection, Incoming},
    presentation::Presentation,
    transition::PanelTransition,
};
use crate::{
    accessibility::{self, Bridge as Accessibility},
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
enum FailureOrigin {
    Inventory,
    Transport,
    Renderer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Stop,
    RetryGpu,
    Software,
}

impl Recovery {
    fn keep_pane(self) -> bool {
        self != Self::Stop
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReapOutcome {
    Exited,
    Unconfirmed,
    CleanupFailed,
}

enum Msg {
    App(Message),
    Accessibility(accessibility::Update<AccessibleIntent>),
    Chrome(ui_chrome::Event),
    ChromeLoaded(u64, Result<Vec<radiance_browser::PinnedTab>, ()>),
    NativePrepared(u64, u64, native_download::Prepared),
    NativePublished(u64, u64, Option<native_download::Published>),
    NativeCleanup,
    ChromePinRemoved(u64, bool),
    RetryChromePins,
    Surface(u64, SurfaceEvent),
    FocusTravelDone(u64),
    Input(u64, Incoming),
    #[cfg(feature = "browser-gpu")]
    DirectReady(u64, Option<FrameLease>),
    #[cfg(feature = "browser-gpu")]
    DirectComplete(u64, bool),
    FrameAllocated(
        u64,
        Result<iced_runtime::image::Allocation, iced_runtime::image::Error>,
    ),
    Deadline(u64),
    FirstFrameDeadline(u64, u64),
    InventoryDeadline(u64),
    ProfilePreparationDeadline(u64),
    OpenBrowser(u64),
    BrowserOpened(u64, Result<connection::Opened, connection::OpenFailure>),
    SourceMeasured(source::Key, Option<iced::Rectangle>),
    SourceReveal(source::Key),
    SourceAnchor(
        radiance_desktop::browser_bridge::SourceQuery,
        Option<radiance_platform::accessibility::ForeignAnchor>,
    ),
    GraftBootstrapped(
        radiance_desktop::browser_bridge::SourceQuery,
        Option<graft::Bootstrap>,
    ),
    GraftEvent(radiance_desktop::browser_bridge::SourceQuery, graft::Event),
    GraftAttached(radiance_desktop::browser_bridge::SourceQuery, bool),
    GraftNativeRetired(radiance_desktop::browser_bridge::SourceQuery, bool),
    GraftRetireDeadline(radiance_desktop::browser_bridge::SourceQuery),
    SourceResolved(
        radiance_desktop::browser_bridge::SourceQuery,
        radiance_desktop::browser_bridge::SourceDocument,
        Option<radiance_platform::browser_source::ResolvedSource>,
    ),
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
        Option<radiance_platform::browser_client::KeymapBackend>,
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

#[derive(Clone)]
enum AccessibleIntent {
    App(Message),
    Chrome(ui_chrome::Event),
    Lifecycle(LifecycleIntent),
    DividerReset(surface::DividerReset),
}

#[derive(Clone, Copy)]
enum LifecycleIntent {
    RetryCleanup,
    RetryChromePins,
    RetryKeymap,
    HideBrowser,
    ExitAfterCleanupFailure,
    CancelShutdown,
}

impl LifecycleIntent {
    fn message(self) -> Msg {
        match self {
            Self::RetryCleanup => Msg::RetryCleanup,
            Self::RetryChromePins => Msg::RetryChromePins,
            Self::RetryKeymap => Msg::RetryKeymap,
            Self::HideBrowser => Msg::App(Message::HideBrowser),
            Self::ExitAfterCleanupFailure => Msg::ExitAfterCleanupFailure,
            Self::CancelShutdown => Msg::CancelShutdown,
        }
    }
}

fn accessible_intent(state: &mut dyn std::any::Any) -> Option<AccessibleIntent> {
    use crate::ui::interaction::Activation;
    if let Some(action) = state.downcast_ref::<Activation<Message>>() {
        Some(AccessibleIntent::App(action.0.clone()))
    } else if let Some(action) = state.downcast_ref::<Activation<ui_chrome::Event>>() {
        Some(AccessibleIntent::Chrome(action.0.clone()))
    } else if let Some(action) = state.downcast_ref::<Activation<LifecycleIntent>>() {
        Some(AccessibleIntent::Lifecycle(action.0))
    } else {
        state
            .downcast_ref::<Activation<surface::DividerReset>>()
            .map(|action| AccessibleIntent::DividerReset(action.0))
    }
}

#[derive(PartialEq, Eq)]
struct AccessibilityScope {
    dialog: (u8, Option<radiance_core::download::DownloadId>, u64),
    panel: BrowserPanelMode,
    phase: Phase,
    transitioning: bool,
    menu: bool,
    active_tab: Option<u64>,
}

struct Desktop {
    app: App,
    accessibility: Option<Accessibility>,
    accessibility_window: Option<window::Id>,
    chrome: chrome::Chrome,
    phase: Phase,
    recovering: bool,
    gpu_active: bool,
    gpu_failed: bool,
    // Retry an uncertain runtime failure once; a second failure falls back.
    gpu_retry_spent: bool,
    // One deliberate reconnect after a normally closed software helper.
    gpu_reprobe_spent: bool,
    gpu_reprobe_pending: bool,
    recovery_plan: Option<Recovery>,
    first_frame_watch_started: bool,
    startup_watch: Option<iced_runtime::task::Handle>,
    /// The helper's storage identity is fixed during its lifetime.
    temporary_host: bool,
    gen_id: u64,
    surface_epoch: u64,
    frame_generation: u64,
    connection: Option<Connection>,
    opening: bool,
    opening_cancelled: bool,
    source_view: source::SourceState,
    presentation: Presentation,
    transition: Option<PanelTransition>,
    cursor: String,
    browser_focused: bool,
    travel: travel::State,
    travel_window_focused: bool,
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
            let mut desktop = Desktop::new(app);
            desktop.accessibility = Some(Accessibility::new());
            (desktop, task.map(Msg::App))
        },
        Desktop::update,
        view,
    )
    .font(ui::dialogs::picker_icons::BYTES)
    .subscription(|s: &Desktop| {
        let app = iced::Subscription::batch([
            s.app.subscription().map(Msg::App),
            s.accessibility
                .as_ref()
                .map_or_else(iced::Subscription::none, |a| {
                    a.subscription().map(Msg::Accessibility)
                }),
        ]);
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
    accessibility::root_at(
        desktop_view(s),
        s.accessibility.as_ref().map(Accessibility::scope_epoch),
    )
}

fn desktop_view(s: &Desktop) -> Element<'_, Msg> {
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
            transition.is_none()
                && mode != BrowserPanelMode::Expanded
                && !s.chrome.state.menu_open(),
            transition.is_some() || mode != BrowserPanelMode::Expanded,
        );
        let divider: Element<'_, Msg> = if transition.is_some() {
            // The transition owns the divider position; it is not draggable.
            surface::transition_divider(extent.min(divider_width), text_scale, colors)
                .map(move |event| Msg::Surface(s.surface_epoch, event))
        } else if split {
            surface::divider(
                size.width,
                s.divider_ratio,
                text_scale,
                colors,
                s.app.language.catalog().browser_ui_resize_divider.as_ref(),
                s.visible()
                    && s.resume_geometry.is_none()
                    && !s.app.has_modal()
                    && !s.chrome.state.menu_open(),
                s.surface_epoch,
            )
            .map(move |event| Msg::Surface(s.surface_epoch, event))
        } else {
            Space::new().width(0).into()
        };
        let right: Element<'_, Msg> = if shown && s.phase == Phase::CleanupFailed {
            container(
                column![
                    text(s.browser_status()).size(15),
                    lifecycle_action(
                        "browser.cleanup.retry",
                        s.app.language.catalog().browser_security_retry.clone(),
                        colors,
                        LifecycleIntent::RetryCleanup,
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
                        focus_stamp: s.travel_stamp(),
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
                                "browser.pins.retry",
                                s.app.language.catalog().browser_security_retry.clone(),
                                colors,
                                LifecycleIntent::RetryChromePins,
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
    id: &'static str,
    label: std::borrow::Cow<'static, str>,
    colors: radiance_desktop::theme::Colors,
    intent: LifecycleIntent,
) -> Element<'static, Msg> {
    use crate::ui::interaction::{Role, Semantic, control};
    let semantic = Semantic::new(id, Role::Button, label.as_ref());
    control(
        button(text(label).size(15))
            .padding([6, 10])
            .style(move |_, status| ui::views::control_style(colors, status, false)),
        Some(intent),
        semantic,
        colors,
    )
    .map(LifecycleIntent::message)
}

fn keymap_failure_view(s: &Desktop) -> Element<'_, Msg> {
    let colors = s.app.appearance.palette();
    let catalog = s.app.language.catalog();
    container(
        column![
            text(catalog.browser_keymap_failed.clone()).size(15),
            lifecycle_action(
                "browser.keymap.retry",
                catalog.browser_security_retry.clone(),
                colors,
                LifecycleIntent::RetryKeymap,
            ),
            // Expanded mode hides the main toolbar and the native browser
            // controls. A persistent keymap failure must not trap the user.
            lifecycle_action(
                "browser.keymap.hide",
                catalog.browser_ui_hide_browser.clone(),
                colors,
                LifecycleIntent::HideBrowser,
            ),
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
    let action = |id, label, intent| lifecycle_action(id, label, colors, intent);
    let mut controls = Column::new().spacing(4);
    if s.phase == Phase::CleanupFailed {
        controls = controls.push(action(
            "shutdown.cleanup.retry",
            catalog.browser_security_retry.clone(),
            LifecycleIntent::RetryCleanup,
        ));
        if s.app.shutdown_ready() {
            controls = controls.push(action(
                "shutdown.exit_anyway",
                catalog.shutdown_exit_anyway.clone(),
                LifecycleIntent::ExitAfterCleanupFailure,
            ));
        }
    }
    controls = controls.push(action(
        "shutdown.cancel",
        catalog.shutdown_cancel_exit.clone(),
        LifecycleIntent::CancelShutdown,
    ));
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
            accessibility: None,
            accessibility_window: None,
            chrome: Default::default(),
            phase: Phase::Light,
            recovering: false,
            gpu_active: false,
            gpu_failed: false,
            gpu_retry_spent: false,
            gpu_reprobe_spent: false,
            gpu_reprobe_pending: false,
            recovery_plan: None,
            first_frame_watch_started: false,
            startup_watch: None,
            temporary_host: false,
            gen_id: 0,
            surface_epoch: 0,
            frame_generation: 0,
            connection: None,
            opening: false,
            opening_cancelled: false,
            source_view: source::SourceState::default(),
            presentation,
            transition: None,
            cursor: String::from("default"),
            browser_focused: false,
            travel: travel::State::default(),
            travel_window_focused: false,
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
        let active = self
            .accessibility
            .as_ref()
            .is_some_and(Accessibility::active);
        let scope = active.then(|| self.accessibility_scope());
        let is_accessibility = matches!(&msg, Msg::Accessibility(_));
        let relevant = !matches!(
            &msg,
            Msg::Accessibility(_)
                | Msg::SourceMeasured(..)
                | Msg::SourceReveal(..)
                | Msg::SourceAnchor(..)
                | Msg::SourceResolved(..)
                | Msg::GraftBootstrapped(..)
                | Msg::GraftEvent(..)
                | Msg::GraftAttached(..)
                | Msg::GraftNativeRetired(..)
                | Msg::GraftRetireDeadline(..)
                | Msg::App(Message::ThemeFrame(_))
                | Msg::Input(_, Incoming::FrameAvailable)
                | Msg::Surface(_, SurfaceEvent::FramePrepared { .. })
                | Msg::FrameAllocated(..)
                | Msg::TransitionFrame(_)
                | Msg::Surface(
                    _,
                    SurfaceEvent::Input(
                        BrowserInput::Pointer(_)
                            | BrowserInput::RawKeyboardState { .. }
                            | BrowserInput::Ime { .. }
                    )
                )
                | Msg::Input(
                    _,
                    Incoming::Event(HostEvent::BrowserCursor(_) | HostEvent::BrowserIme(_))
                )
        ) && (!matches!(
            &msg,
            Msg::Input(_, Incoming::Event(HostEvent::NativeDownloadProgress { .. }))
        ) || self.app.showing_progress.is_some());
        let window_before = self.app.presentation_window();
        let window_ready = match &msg {
            Msg::App(Message::TrayWindowReady(id)) if Some(*id) == window_before => Some(*id),
            _ => None,
        };
        let window_focus = if let Msg::App(Message::TrayWindow(id, event)) = &msg {
            if Some(*id) == window_before {
                match event {
                    window::Event::Focused => Some(true),
                    window::Event::Unfocused | window::Event::Closed => Some(false),
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };
        // Geometry and window deactivation arrive before the replacement
        // layout/IPC. Close the public lease now rather than waiting on scan.
        let geometry_change = match &msg {
            Msg::App(Message::TrayWindow(id, window::Event::Resized(_))) => {
                Some(*id) == window_before
            }
            Msg::Surface(g, SurfaceEvent::Viewport { .. } | SurfaceEvent::Divider(_)) => {
                *g == self.surface_epoch
            }
            Msg::Scale(g, seq, _) => *g == self.gen_id && *seq == self.viewport_seq,
            _ => false,
        };
        if let Some(focused) = window_focus {
            self.travel_window_focused = focused;
        }
        if window_focus == Some(false) || geometry_change {
            self.travel.clear();
            self.revoke_source_view();
        } else if matches!(
            &msg,
            Msg::Surface(_, SurfaceEvent::Input(BrowserInput::Focus(false)))
        ) {
            self.blur_source_actions();
        }
        let task = self.update_event(msg);
        let window = self.app.presentation_window();
        if window_before != window {
            self.accessibility_window = None;
            self.travel_window_focused = false;
            self.travel.clear();
        }
        let travel_stamp = self.travel_stamp();
        self.travel.retain(travel_stamp, self.browser_focused);
        if let Some(ready) = window_ready.filter(|id| Some(*id) == window) {
            self.accessibility_window = Some(ready);
        }
        let scope_changed = scope.is_some_and(|before| before != self.accessibility_scope());
        if scope_changed || window_before != window || window_focus == Some(false) {
            self.revoke_source_view();
        }
        let measure = if let Some(a) = &mut self.accessibility {
            if let Some(focused) = window_focus {
                a.set_window_focus(focused);
            }
            if window_before != window {
                a.set_window_focus(false);
            }
            if scope_changed || window_before != window || window_focus == Some(false) {
                a.revoke();
            } else if relevant && !is_accessibility {
                a.mark_dirty();
            }
            a.measure(
                window.filter(|id| Some(*id) == self.accessibility_window),
                self.app.preferences.text_size.factor(),
                accessible_intent,
            )
            .map(Msg::Accessibility)
        } else {
            Task::none()
        };
        let task = Task::batch([task, measure]);
        let task = Task::batch([task, self.sync_selection_bridge(), self.sync_source_view()]);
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

    fn accessibility_scope(&self) -> AccessibilityScope {
        AccessibilityScope {
            dialog: self.app.accessibility_scope(),
            panel: self.display_mode(),
            phase: self.phase,
            transitioning: self.transition.is_some(),
            menu: self.chrome.state.menu_open(),
            active_tab: self.chrome.snapshot.active,
        }
    }

    fn shutdown_ready(&self) -> bool {
        self.app.shutdown_ready()
            && self.phase == Phase::Light
            && self.connection.is_none()
            && self.source_retirement_ready()
    }

    fn frame_completed(&mut self, task: Task<Msg>, failed: bool) -> Task<Msg> {
        if self.first_frame_watch_started
            && self.startup_watch.is_some()
            && self.presentation.matches_viewport()
        {
            self.startup_watch = None;
        }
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

    #[cfg(feature = "browser-gpu")]
    fn direct_transport_failed(&mut self) -> Task<Msg> {
        if !matches!(self.phase, Phase::Booting | Phase::Native) || self.connection.is_none() {
            return Task::none();
        }
        if let Some(offer) = self.presentation.transport_disable()
            && !self.send(HostCommand::FrameTransport(offer))
        {
            return self.transport_failure();
        }
        // Stop accepting old-generation direct packets; keep displayed
        // backdrop and require a new RGBA frame even when no new damage.
        self.new_frame_generation(false)
    }

    fn update_event(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Accessibility(event) => {
                let Some(a) = &mut self.accessibility else {
                    return Task::none();
                };
                let (task, command) = a.update(event, accessible_intent);
                let task = task.map(Msg::Accessibility);
                let command = match command {
                    accessibility::Command::None => Task::none(),
                    accessibility::Command::Focus(id) => ui::focus::target(id).chain(Task::done(
                        Msg::Accessibility(accessibility::Update::Measure),
                    )),
                    accessibility::Command::Activate(AccessibleIntent::App(message)) => {
                        a.mark_dirty();
                        self.message(message)
                    }
                    accessibility::Command::Activate(AccessibleIntent::Chrome(event)) => {
                        a.mark_dirty();
                        self.chrome_event(event)
                    }
                    accessibility::Command::Activate(AccessibleIntent::Lifecycle(intent)) => {
                        a.mark_dirty();
                        self.update_event(intent.message())
                    }
                    accessibility::Command::Activate(AccessibleIntent::DividerReset(reset)) => {
                        a.mark_dirty();
                        self.update_event(Msg::Surface(reset.epoch, SurfaceEvent::Divider(0.5)))
                    }
                };
                Task::batch([task, command])
            }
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
            Msg::App(m) => {
                let focus = matches!(m, Message::MoveFormFocus(_));
                let task = self.message(m);
                if focus
                    && self
                        .accessibility
                        .as_ref()
                        .is_some_and(Accessibility::active)
                {
                    task.chain(Task::done(Msg::Accessibility(
                        accessibility::Update::Measure,
                    )))
                } else {
                    task
                }
            }
            Msg::FocusTravelDone(nonce) => self.focus_travel_done(nonce),
            Msg::SourceMeasured(key, bounds) => self.source_measured(key, bounds),
            Msg::SourceReveal(key) => self.source_reveal(key),
            Msg::SourceAnchor(query, anchor) => self.source_anchor_ready(query, anchor),
            Msg::GraftBootstrapped(query, ready) => self.graft_bootstrapped(query, ready),
            Msg::GraftEvent(query, event) => self.graft_event(query, event),
            Msg::GraftAttached(query, ok) => self.graft_attached(query, ok),
            Msg::GraftNativeRetired(query, ok) => self.graft_native_retired(query, ok),
            Msg::GraftRetireDeadline(query) => self.graft_retire_deadline(query),
            Msg::SourceResolved(query, document, result) => {
                self.source_resolved(query, document, result)
            }
            Msg::Chrome(event) => self.chrome_event(event),
            Msg::ChromeLoaded(serial, result) => self.finish_chrome_load(serial, result),
            Msg::ChromePinRemoved(serial, ok) => self.finish_chrome_pin(serial, ok),
            Msg::RetryChromePins => self.retry_chrome_load(),
            Msg::Surface(g, SurfaceEvent::FramePrepared { ticket, success })
                if g == self.surface_epoch =>
            {
                #[cfg(feature = "browser-gpu")]
                let offer = if success
                    && self.gpu_active
                    && self
                        .presentation
                        .pending_frame()
                        .is_some_and(|frame| frame.ticket() == ticket && !frame.is_direct())
                {
                    self.presentation.probe_offer()
                } else {
                    None
                };
                let (task, failed) = self.presentation.complete_stream(ticket, success);
                #[cfg(feature = "browser-gpu")]
                if let Some(offer) = offer
                    && !self.send(HostCommand::FrameTransport(offer))
                {
                    return self.transport_failure();
                }
                self.frame_completed(task, failed)
            }
            #[cfg(feature = "browser-gpu")]
            Msg::Surface(g, SurfaceEvent::DisplayedFrameLost { ticket }) => {
                if g != self.surface_epoch || !self.presentation.retire_lost_direct(ticket) {
                    return Task::none();
                }
                // The old surface cannot be used as a transition backdrop.
                self.transition = None;
                self.direct_transport_failed()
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
                    return match frame {
                        connection::ReceivedFrame::Rgba(frame) => self.presentation.submit(frame),
                        connection::ReceivedFrame::Dmabuf(lease) => {
                            #[cfg(feature = "browser-gpu")]
                            {
                                self.presentation.submit_direct(lease)
                            }
                            #[cfg(not(feature = "browser-gpu"))]
                            {
                                drop(lease);
                                Task::none()
                            }
                        }
                    };
                }
                Task::none()
            }
            Msg::Input(g, Incoming::Event(HostEvent::FrameTransportReady(reply)))
                if g == self.gen_id && self.connection.is_some() =>
            {
                match self.presentation.transport_reply(reply) {
                    Some(true) => self.new_frame_generation(false),
                    Some(false) => Task::none(),
                    None => self.transport_failure(),
                }
            }
            Msg::Input(g, Incoming::Event(HostEvent::FrameTransportLost { request }))
                if g == self.gen_id && self.connection.is_some() =>
            {
                if self.presentation.transport_lost(request) {
                    // Producer already disabled transport. Request a fresh
                    // generation without discarding the visible backdrop.
                    return self.new_frame_generation(false);
                }
                Task::none()
            }
            #[cfg(feature = "browser-gpu")]
            Msg::DirectReady(ticket, ready) => {
                let (task, failed) = self.presentation.direct_ready(ticket, ready);
                if failed {
                    return self.direct_transport_failed();
                }
                task
            }
            #[cfg(feature = "browser-gpu")]
            Msg::DirectComplete(ticket, success) => {
                let Some((task, failed)) = self.presentation.direct_complete(ticket, success)
                else {
                    return Task::none();
                };
                if failed {
                    return self.direct_transport_failed();
                }
                self.frame_completed(task, false)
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
                        if std::mem::take(&mut self.gpu_reprobe_pending) {
                            self.gpu_reprobe_spent = true;
                            self.gpu_retry_spent = true;
                            self.gpu_failed = false;
                            self.app.browser_gpu_fallback = false;
                        }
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
            Msg::BrowserOpened(g, opened) if g == self.gen_id && self.opening => {
                self.finish_open(opened)
            }
            Msg::Deadline(g) if g == self.gen_id && self.phase == Phase::Booting => {
                self.disconnected()
            }
            Msg::InventoryDeadline(g)
                if g == self.gen_id && self.phase == Phase::Native && !self.chrome.acknowledged =>
            {
                self.presentation_failure(FailureOrigin::Inventory)
            }
            Msg::ProfilePreparationDeadline(g)
                if g == self.gen_id
                    && self.phase == Phase::Native
                    && self.chrome.acknowledged
                    && self.visible()
                    && !self.first_frame_watch_started
                    && self.chrome_needs_page() =>
            {
                self.presentation_failure(FailureOrigin::Inventory)
            }
            Msg::FirstFrameDeadline(g, tab)
                if g == self.gen_id
                    && self.phase == Phase::Native
                    && self.visible()
                    && self.chrome.snapshot.active == Some(tab)
                    && self.chrome.active_page()
                    && !self.keymap_probe.failed
                    && self.presentation.frame().is_none() =>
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
