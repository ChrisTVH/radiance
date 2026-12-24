//! The download model and native Iced window do not change ownership.
mod connection;
mod downloads;
mod events;
mod geometry;
mod keymap;
mod lifecycle;
mod presentation;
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
    host::surface::{self, SurfaceEvent},
    runtime::worker::Engine,
    ui,
};
use iced::{
    Element, Length, Task,
    widget::{Row, Space, responsive},
    window,
};
use radiance_desktop::browser_bridge::{
    BrowserInput, Config, DownloadOffer, HostCommand, HostEvent, ImeSpec, UploadFiles,
};
use std::{
    collections::{HashMap, VecDeque},
    fmt,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Light,
    Booting,
    Native,
    Retiring,
}

enum Msg {
    App(Message),
    Surface(u64, SurfaceEvent),
    Input(u64, Incoming),
    FrameAllocated(
        u64,
        Result<iced_runtime::image::Allocation, iced_runtime::image::Error>,
    ),
    Deadline(u64),
    RetireTimeout(u64),
    Scale(u64, u64, f32),
    Keymap(u64, Option<String>),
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
    phase: Phase,
    recovering: bool,
    gen_id: u64,
    surface_epoch: u64,
    connection: Option<Connection>,
    draining: HashMap<u64, Connection>,
    presentation: Presentation,
    transition: Option<PanelTransition>,
    cursor: String,
    browser_focused: bool,
    ime: Option<ImeSpec>,
    last_config: Option<Config>,
    viewport: Viewport,
    last_viewport: Option<Viewport>,
    viewport_seq: u64,
    keymap_probe: keymap::Probe,
    divider_ratio: f32,
    download_queue: VecDeque<DownloadOffer>,
    replacement_navigation: Option<radiance_desktop::browser_bridge::BrowserOrigin>,
    upload_request: Option<(u64, u64)>,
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
        let right: Element<'_, Msg> = if shown {
            surface::view(
                surface::FrameView {
                    allocation: s.presentation.frame(),
                    interactive: s.phase == Phase::Native
                        && s.visible()
                        && s.presentation.matches_viewport(),
                    revealed_at: s.presentation.revealed_at(),
                    loading_label: s.app.language.catalog().browser_loading,
                    transition: transition.map(|t| surface::TransitionView {
                        old: &t.old,
                        progress: t.progress.unwrap_or(0.),
                        old_width: size.width
                            - if t.from == BrowserPanelMode::Split {
                                split_extent
                            } else {
                                0.
                            },
                        target_width: size.width - target_extent,
                        animating: t.animating(),
                    }),
                },
                &s.cursor,
                s.ime.as_ref(),
                text_scale,
                colors,
                (s.surface_epoch << 1)
                    | u64::from(s.phase == Phase::Native && s.presentation.matches_viewport()),
            )
            .map(move |event| Msg::Surface(s.surface_epoch, event))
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

impl Desktop {
    fn new(app: App) -> Self {
        Self {
            app,
            phase: Phase::Light,
            recovering: false,
            gen_id: 0,
            surface_epoch: 0,
            connection: None,
            draining: HashMap::new(),
            presentation: Presentation::default(),
            transition: None,
            cursor: String::from("default"),
            browser_focused: false,
            ime: None,
            last_config: None,
            viewport: Viewport::default(),
            last_viewport: None,
            viewport_seq: 0,
            keymap_probe: keymap::Probe::default(),
            divider_ratio: 0.5,
            download_queue: VecDeque::new(),
            replacement_navigation: None,
            upload_request: None,
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::App(m) => self.message(m),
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
                    && self.transition.as_ref().is_none_or(|t| t.target_synced)
                {
                    return self.presentation.submit(frame);
                }
                Task::none()
            }
            Msg::FrameAllocated(ticket, result) => {
                let (task, failed) = self.presentation.complete(ticket, result);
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
                    task
                }
            }
            Msg::Input(g, Incoming::FrameAvailable) => {
                if let Some(c) = self.draining.get(&g) {
                    let _ = c.take_frame();
                }
                Task::none()
            }
            Msg::Input(g, Incoming::Event(HostEvent::DownloadOffer(offer)))
                if self.connection_for(g).is_some() =>
            {
                if g == self.gen_id
                    && self.phase == Phase::Native
                    && let Some(task) = self.app.offer_browser_replacement(&offer)
                {
                    self.replacement_navigation = None;
                    return Task::batch([task.map(Msg::App), self.reconcile()]);
                }
                self.queue_download(offer)
            }
            Msg::Input(g, Incoming::Event(e)) if g == self.gen_id && self.connection.is_some() => {
                self.native(e)
            }
            Msg::Input(g, Incoming::Disconnected | Incoming::Event(HostEvent::Drained)) => {
                self.draining.remove(&g);
                self.maybe_show_download()
            }
            Msg::Deadline(g)
                if g == self.gen_id
                    && (self.phase == Phase::Booting
                        || (self.phase == Phase::Native
                            && self.visible()
                            && self.presentation.frame().is_none())) =>
            {
                self.disconnected()
            }
            Msg::RetireTimeout(g) if g == self.gen_id && self.phase == Phase::Retiring => {
                if self.recovering {
                    self.restore(true, false)
                } else {
                    self.transport_failure()
                }
            }
            Msg::Keymap(g, map) => self.complete_keymap(g, map),
            Msg::TransitionFrame(now) => {
                if self.visible() && self.transition.as_mut().is_some_and(|t| t.advance(now)) {
                    self.transition = None;
                    self.surface_epoch = self.surface_epoch.wrapping_add(1);
                }
                Task::none()
            }
            Msg::TransitionDeadline(g) => self.transition_timeout(g),
            Msg::Scale(g, seq, scale) if g == self.gen_id && seq == self.viewport_seq => {
                if scale.is_finite() {
                    self.viewport.scale = scale.clamp(1., 4.);
                }
                self.sync_viewport()
            }
            Msg::HistorySearch(g, seq, search) if g == self.gen_id && seq == self.viewport_seq => {
                self.viewport.history_search = search;
                self.sync_viewport()
            }
            _ => Task::none(),
        }
    }

    fn message(&mut self, m: Message) -> Task<Msg> {
        if matches!(m, Message::ExpandBrowser)
            && (self.transition.is_some() || self.app.replacement_waiting.is_some())
        {
            return Task::none();
        }
        let before = self.app.browser_panel;
        let task = if matches!(m, Message::BrowseReplacement) {
            self.replacement_navigation = self.app.begin_browser_replacement();
            Task::none()
        } else {
            self.app.update(m).map(Msg::App)
        };
        let cancellation = if self.app.replacement_waiting.is_some()
            && (!self.app.browser_enabled() || self.app.browser_panel == BrowserPanelMode::Hidden)
        {
            self.app.cancel_browser_replacement().map(Msg::App)
        } else {
            Task::none()
        };
        if self.app.replacement_waiting.is_none() {
            self.replacement_navigation = None;
        }
        let transition = self.begin_transition(before);
        if self.display_mode() == BrowserPanelMode::Hidden {
            self.transition = None;
        }
        let upload = self.flush_upload_result();
        let reconcile = self.reconcile();
        let navigation = self.flush_replacement_navigation();
        Task::batch([
            task,
            cancellation,
            transition,
            upload,
            self.maybe_show_download(),
            reconcile,
            navigation,
        ])
    }

    fn connection_for(&self, generation: u64) -> Option<&Connection> {
        if generation == self.gen_id {
            self.connection
                .as_ref()
                .or_else(|| self.draining.get(&generation))
        } else {
            self.draining.get(&generation)
        }
    }
}
