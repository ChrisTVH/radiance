use super::{App, Duration, Engine, Message, Subscription, Task, mpsc};
use crate::runtime::{
    notifications::NotificationKind::{
        self, ActionRequired, Completed, NetworkFailed, Restarted, Started,
    },
    tray::{Event, Tray},
    tray_icons,
};
use iced::{Point, Size, window};
use std::time::Instant;

// The login task can run before the panel. Allow multiple watcher probes,
// but never leave the user without a window on desktops with no tray.
const STARTUP_TRAY_TIMEOUT: Duration = Duration::from_secs(5);

const TURN_STEP: Duration = Duration::from_millis(100);

const PRIORITY: [NotificationKind; NotificationKind::ALL.len()] =
    [ActionRequired, NetworkFailed, Restarted, Completed, Started];

#[derive(Default)]
pub(super) struct State {
    backend: Option<Tray>,
    waiting_for_startup_tray: bool,
    window: Option<window::Id>,
    size: Option<Size>,
    position: Option<Point>,
    probes: u8,
    pending: PendingNotices,
    activity: Activity,
}

#[derive(Default)]
struct Activity {
    frame: Option<usize>,
    started: Option<Instant>,
}

impl Activity {
    fn advance(&mut self, active: bool, animate: bool, now: Instant) -> bool {
        let previous = self.frame;
        if !active {
            self.started = None;
            self.frame = None;
        } else if !animate {
            self.started = None;
            self.frame = Some(0);
        } else {
            if self.frame.is_none() {
                self.started = Some(now);
            }
            self.frame = Some(self.started.map_or(0, |start| {
                let frame =
                    now.saturating_duration_since(start).as_millis() / TURN_STEP.as_millis();
                if frame >= tray_icons::TURN_FRAMES as u128 {
                    self.started = None;
                    0
                } else {
                    frame as usize
                }
            }));
        }
        self.frame != previous
    }
}

impl App {
    pub(crate) fn start_session(mut self, login_start: bool) -> (Self, Task<Message>) {
        let window = self.initial_window(login_start);
        let tray = if self.engine == Engine::Real {
            let (sender, receiver) = mpsc::unbounded();
            let backend = Tray::start(move |event| {
                let _ = sender.unbounded_send(event);
            });
            self.tray.backend = Some(backend);
            self.refresh_tray_icon();
            Task::run(receiver, Message::TrayEvent)
        } else {
            Task::none()
        };
        (self, Task::batch([window, tray]))
    }

    fn initial_window(&mut self, login_start: bool) -> Task<Message> {
        if login_start && self.engine == Engine::Real {
            self.tray.waiting_for_startup_tray = true;
            // Real transfers can start before the panel registers the icon.
            // No window has focus during this interval.
            self.notification_focus(false);
            Task::none()
        } else {
            self.open_tray_window()
        }
    }

    pub(super) fn tray_startup_timeout(&mut self) -> Task<Message> {
        if !self.tray.waiting_for_startup_tray {
            return Task::none();
        }
        if self.tray_registered() {
            self.tray.waiting_for_startup_tray = false;
            Task::none()
        } else {
            self.open_tray_window()
        }
    }

    fn open_tray_window(&mut self) -> Task<Message> {
        self.tray.waiting_for_startup_tray = false;
        let mut settings = crate::window_settings();
        if let Some(size) = self.tray.size {
            settings.size = size;
        }
        if let Some(position) = self.tray.position {
            settings.position = window::Position::Specific(position);
        }
        let (id, open) = window::open(settings);
        self.tray.window = Some(id);
        open.map(Message::TrayWindowReady)
    }

    pub(super) fn tray_window_ready(&self, id: window::Id) -> Task<Message> {
        if self.tray.window == Some(id) {
            window::gain_focus(id)
        } else {
            Task::none()
        }
    }

    fn tray_registered(&self) -> bool {
        self.tray.backend.as_ref().is_some_and(Tray::is_available)
    }

    fn tray_available(&self) -> bool {
        self.preferences.minimize_to_tray && self.tray_registered()
    }

    fn hide_tray_window(&mut self) -> Task<Message> {
        // Clicking the icon explicitly hides the window even when closing
        // or minimizing with the window controls is not set to use the tray.
        if !self.tray_registered() {
            return Task::none();
        }
        let Some(id) = self.tray.window.take() else {
            return Task::none();
        };
        self.tray.probes = 0;
        self.hide_site_password();
        self.notification_focus(false);
        // A Wayland surface cannot be hidden with set_visible(false). Keep the
        // app alive in the daemon and recreate the surface on activation.
        window::close(id)
    }

    pub(super) fn tray_event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Available(false) => {
                self.tray.probes = 0;
                if self.tray.window.is_none() {
                    return self.open_tray_window();
                }
            }
            Event::Available(true) => {
                self.tray.waiting_for_startup_tray = false;
                self.refresh_tray_icon();
            }
            Event::Quit => return self.request_shutdown(),
            Event::Toggle if self.tray.window.is_some() => return self.hide_tray_window(),
            Event::Activate | Event::Toggle => {
                if let Some(id) = self.tray.window {
                    return window::minimize(id, false).chain(window::gain_focus(id));
                }
                return self.open_tray_window();
            }
        }
        Task::none()
    }

    pub(super) fn tray_window_event(
        &mut self,
        id: window::Id,
        event: window::Event,
    ) -> Task<Message> {
        if self.tray.window != Some(id) {
            return Task::none();
        }
        match event {
            window::Event::CloseRequested => {
                return if self.tray_available() {
                    self.hide_tray_window()
                } else {
                    self.request_shutdown()
                };
            }
            window::Event::Closed => return self.request_shutdown(),
            window::Event::Moved(position) => {
                let scale = self.preferences.text_size.factor();
                self.tray.position = Some(Point::new(position.x * scale, position.y * scale));
            }
            window::Event::Resized(size) => {
                // Iced delivers viewport units, but window settings expect OS
                // logical units when the surface is recreated from the tray.
                let scale = self.preferences.text_size.factor();
                let system = Size::new(size.width * scale, size.height * scale);
                if system.width >= 100.0 && system.height >= 100.0 {
                    self.tray.size = Some(system);
                }
            }
            window::Event::Focused => {
                self.notification_focus(true);
                self.tray.probes = 0;
            }
            window::Event::Unfocused => {
                self.hide_site_password();
                self.notification_focus(false);
                if self.tray_available() {
                    self.tray.probes = 4;
                    return self.tray_probe();
                }
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn tray_probe(&mut self) -> Task<Message> {
        if self.tray.probes == 0 || !self.tray_available() {
            self.tray.probes = 0;
            return Task::none();
        }
        self.tray.probes -= 1;
        self.tray.window.map_or_else(Task::none, |id| {
            window::is_minimized(id).map(move |value| Message::TrayMinimized(id, value))
        })
    }

    pub(super) fn tray_minimized(
        &mut self,
        id: window::Id,
        minimized: Option<bool>,
    ) -> Task<Message> {
        if self.tray.window != Some(id) {
            return Task::none();
        }
        match minimized {
            // On Wayland Iced reports None; losing focus is not minimizing.
            None => self.tray.probes = 0,
            Some(true) => {
                if self.tray_available() {
                    return self.hide_tray_window();
                }
                self.tray.probes = 0;
            }
            Some(false) => {}
        }
        Task::none()
    }

    pub(super) fn tray_subscription(&self) -> Subscription<Message> {
        let windows = window::events().filter_map(|(id, event)| {
            matches!(
                event,
                window::Event::CloseRequested
                    | window::Event::Closed
                    | window::Event::Moved(_)
                    | window::Event::Resized(_)
                    | window::Event::Focused
                    | window::Event::Unfocused
            )
            .then_some(Message::TrayWindow(id, event))
        });
        let probes = if self.tray.probes > 0 {
            iced::time::every(Duration::from_millis(100)).map(|_| Message::TrayProbe)
        } else {
            Subscription::none()
        };
        let quit = iced::event::listen_with(|event, _, _| match event {
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. })
                if key.as_ref() == iced::keyboard::Key::Character("q")
                    && modifiers == iced::keyboard::Modifiers::CTRL =>
            {
                Some(Message::Quit)
            }
            _ => None,
        });
        let startup = if self.tray.waiting_for_startup_tray {
            iced::time::every(STARTUP_TRAY_TIMEOUT).map(|_| Message::TrayStartupTimeout)
        } else {
            Subscription::none()
        };
        let activity = if self.tray.activity.started.is_some() {
            iced::time::every(TURN_STEP).map(|_| Message::TrayFrame)
        } else {
            Subscription::none()
        };
        Subscription::batch([windows, probes, startup, quit, activity])
    }

    pub(super) fn tray_alert(&mut self, kind: NotificationKind) {
        if self.tray.pending.add(kind) {
            self.refresh_tray_icon();
        }
    }

    pub(super) fn clear_tray_alerts(&mut self) {
        if self.tray.pending.clear() {
            self.refresh_tray_icon();
        }
    }

    pub(super) fn update_tray_activity(&mut self) {
        if self.tray.backend.is_none() {
            return;
        }
        // The worker registry excludes queued jobs and retry delays. A stop
        // request ceases to count even before the worker acknowledges it.
        let active = !self.shutdown_requested
            && self
                .worker
                .values()
                .any(|stop| !stop.load(std::sync::atomic::Ordering::Relaxed));
        let animate = self.tray_registered();
        if self.tray.activity.advance(active, animate, Instant::now()) {
            self.refresh_tray_icon();
        }
    }

    pub(super) fn refresh_tray_icon(&self) {
        if let Some(backend) = &self.tray.backend {
            let enabled = NotificationKind::ALL.map(|kind| self.notification_enabled(kind));
            let pending = self.tray.pending.urgent(enabled);
            let title = pending.map_or("Radiance", |kind| {
                super::notifications::message(kind, self.language).0
            });
            backend.set_icon(
                tray_icons::icons(pending, self.tray.activity.frame),
                title,
                self.language == radiance_desktop::i18n::Language::Spanish,
                self.tray.pending.count(enabled),
            );
        }
    }
}

#[derive(Default)]
struct PendingNotices([u16; NotificationKind::ALL.len()]);

impl PendingNotices {
    fn add(&mut self, kind: NotificationKind) -> bool {
        let count = &mut self.0[kind.index()];
        if let Some(next) = count.checked_add(1) {
            *count = next;
            true
        } else {
            false
        }
    }

    fn clear(&mut self) -> bool {
        if self.0 == [0; NotificationKind::ALL.len()] {
            return false;
        }
        self.0 = [0; NotificationKind::ALL.len()];
        true
    }

    fn count(&self, enabled: [bool; NotificationKind::ALL.len()]) -> u16 {
        self.0
            .into_iter()
            .zip(enabled)
            .filter_map(|(count, on)| on.then_some(count))
            .fold(0, u16::saturating_add)
    }

    fn urgent(&self, enabled: [bool; NotificationKind::ALL.len()]) -> Option<NotificationKind> {
        PRIORITY.into_iter().find(|kind| {
            let index = kind.index();
            enabled[index] && self.0[index] != 0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_once_and_handles_delayed_ticks_and_new_activity() {
        let mut activity = Activity::default();
        let now = Instant::now();
        assert!(!activity.advance(false, true, now));
        assert!(activity.advance(true, true, now));
        assert_eq!(activity.frame, Some(0));
        assert_eq!(activity.started, Some(now));
        assert!(activity.advance(true, true, now + TURN_STEP * 6));
        assert_eq!(activity.frame, Some(6));
        assert!(activity.advance(true, true, now + TURN_STEP * 18));
        assert_eq!(activity.frame, Some(0));
        assert_eq!(activity.started, None);
        assert!(!activity.advance(true, true, now + TURN_STEP * 22));
        assert!(activity.advance(false, true, now + TURN_STEP * 23));
        assert!(activity.advance(true, true, now + TURN_STEP * 24));
        assert!(activity.advance(false, true, now + TURN_STEP * 25));
        assert_eq!(activity.frame, None);
        assert_eq!(activity.started, None);
    }

    #[test]
    fn does_not_replay_a_turn_when_the_panel_connects_or_disconnects() {
        let mut activity = Activity::default();
        let now = Instant::now();
        assert!(activity.advance(true, false, now));
        assert!(!activity.advance(true, true, now + TURN_STEP));
        assert_eq!(activity.started, None);
        activity.advance(false, true, now + TURN_STEP * 2);
        activity.advance(true, true, now + TURN_STEP * 3);
        assert!(activity.advance(true, true, now + TURN_STEP * 4));
        assert!(activity.advance(true, false, now + TURN_STEP * 5));
        assert_eq!(activity.frame, Some(0));
        assert_eq!(activity.started, None);
    }

    #[test]
    fn login_waits_for_the_tray_and_opens_on_activation() {
        let mut app = App::with_profile(Engine::Real, None);
        assert!(!app.preferences.minimize_to_tray);
        let _ = app.initial_window(true);
        assert!(app.tray.window.is_none());
        assert!(app.notifications.observed.is_empty());
        app.notify_background(Completed);
        assert_eq!(app.notifications.observed, [Completed]);
        let _ = app.tray_event(Event::Available(true));
        assert_eq!(app.tray.pending.count([true; 5]), 1);
        assert!(!app.tray.waiting_for_startup_tray);
        assert!(app.tray.window.is_none());
        let _ = app.tray_startup_timeout();
        assert!(app.tray.window.is_none());
        let _ = app.tray_event(Event::Activate);
        let opened = app.tray.window.unwrap();
        let _ = app.tray_window_event(opened, window::Event::Focused);
        assert_eq!(app.tray.pending.count([true; 5]), 0);
        app.notify_background(Completed);
        assert_eq!(app.notifications.observed, [Completed]);
    }

    #[test]
    fn login_without_a_tray_falls_back_to_a_window_and_never_hides_it_late() {
        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.initial_window(true);
        let _ = app.tray_startup_timeout();
        assert!(!app.tray.waiting_for_startup_tray);
        let opened = app.tray.window.unwrap();
        let _ = app.tray_event(Event::Available(true));
        let _ = app.tray_startup_timeout();
        assert_eq!(app.tray.window, Some(opened));
    }

    #[test]
    fn tray_loss_restores_the_window_after_background_login() {
        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.initial_window(true);
        let _ = app.tray_event(Event::Available(true));
        assert!(app.tray.window.is_none());
        let _ = app.tray_event(Event::Available(false));
        assert!(app.tray.window.is_some());
    }

    #[test]
    fn tray_stores_os_geometry_when_accessibility_scale_is_active() {
        let mut app = App::with_profile(Engine::Real, None);
        let id = window::Id::unique();
        app.tray.window = Some(id);
        app.preferences.text_size = crate::graphics::TextSize::P200;
        let _ = app.tray_window_event(id, window::Event::Moved(Point::new(50.0, 25.0)));
        let _ = app.tray_window_event(id, window::Event::Resized(Size::new(330.0, 220.0)));
        assert_eq!(app.tray.position, Some(Point::new(100.0, 50.0)));
        assert_eq!(app.tray.size, Some(Size::new(660.0, 440.0)));
    }

    #[test]
    fn chooses_the_pending_notice_that_most_needs_attention() {
        let empty = PendingNotices::default();
        let all = PendingNotices([1; 5]);
        assert_eq!(empty.urgent([true; 5]), None);
        assert_eq!(all.urgent([true; 5]), Some(ActionRequired));
        assert_eq!(
            all.urgent([true, true, true, false, true]),
            Some(NetworkFailed)
        );
        assert_eq!(
            all.urgent([true, false, true, false, true]),
            Some(Restarted)
        );
        assert_eq!(
            all.urgent([true, false, false, false, true]),
            Some(Completed)
        );
        assert_eq!(
            all.urgent([false, false, false, false, true]),
            Some(Started)
        );
    }

    #[test]
    fn counts_repeated_notices_and_clears_when_window_regains_focus() {
        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.update(Message::NotificationFocus(false));
        app.notify_background(Completed);
        app.notify_background(Completed);
        app.notify_background(ActionRequired);
        assert_eq!(app.tray.pending.count([true; 5]), 3);
        assert_eq!(app.tray.pending.count([true, true, true, false, true]), 2);
        assert_eq!(app.tray.pending.urgent([true; 5]), Some(ActionRequired));
        let _ = app.update(Message::NotificationFocus(true));
        app.notify_background(Completed);
        assert_eq!(app.tray.pending.count([true; 5]), 0);
        assert!(!app.tray.pending.clear());
    }

    #[test]
    fn ignores_focus_changes_from_a_retired_window() {
        let mut app = App::with_profile(Engine::Real, None);
        let current = window::Id::unique();
        let retired = window::Id::unique();
        app.tray.window = Some(current);
        let _ = app.tray_window_event(retired, window::Event::Unfocused);
        app.notify_background(Completed);
        assert_eq!(app.tray.pending.count([true; 5]), 0);

        let _ = app.tray_window_event(current, window::Event::Unfocused);
        app.notify_background(Completed);
        let _ = app.tray_window_event(retired, window::Event::Focused);
        assert_eq!(app.tray.pending.count([true; 5]), 1);

        let _ = app.tray_window_event(current, window::Event::Focused);
        assert_eq!(app.tray.pending.count([true; 5]), 0);
    }

    #[test]
    fn does_not_wrap_an_extremely_large_count() {
        let mut notices = PendingNotices([u16::MAX, 2, 0, 0, 0]);
        assert!(!notices.add(Completed));
        assert_eq!(notices.count([true; 5]), u16::MAX);
        assert_eq!(notices.count([false, true, true, true, true]), 2);
    }
}
