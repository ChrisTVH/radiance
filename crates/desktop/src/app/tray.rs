use super::{App, Duration, Engine, Message, Subscription, Task, mpsc};
use crate::runtime::{
    notifications::NotificationKind::{
        self, ActionRequired, Completed, NetworkFailed, Restarted, Started,
    },
    tray::{Event, Tray},
    tray_icons,
};
use iced::{Point, Size, window};

const PRIORITY: [NotificationKind; NotificationKind::ALL.len()] =
    [ActionRequired, NetworkFailed, Restarted, Completed, Started];

#[derive(Default)]
pub(super) struct State {
    backend: Option<Tray>,
    window: Option<window::Id>,
    size: Option<Size>,
    position: Option<Point>,
    probes: u8,
    pending: PendingNotices,
}

impl App {
    pub(crate) fn open_initial_window(mut self) -> (Self, Task<Message>) {
        let window = self.open_tray_window();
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

    fn open_tray_window(&mut self) -> Task<Message> {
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
            Event::Available(true) => self.refresh_tray_icon(),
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
        Subscription::batch([windows, probes, quit])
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

    pub(super) fn refresh_tray_icon(&self) {
        if let Some(backend) = &self.tray.backend {
            let enabled = NotificationKind::ALL.map(|kind| self.notification_enabled(kind));
            let pending = self.tray.pending.urgent(enabled);
            let title = pending.map_or("Radiance", |kind| {
                super::notifications::message(kind, self.language).0
            });
            backend.set_icon(
                tray_icons::icons(pending),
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
