//! Manage window presentation, tray activation and startup fallback.
use super::*;
impl App {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn presentation_window(&self) -> Option<window::Id> {
        self.tray.window
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn show_shutdown_window(&mut self) -> Task<Message> {
        if self.shutdown_requested && self.presentation_window().is_none() {
            self.open_tray_window()
        } else {
            Task::none()
        }
    }

    pub(super) fn initial_window(&mut self, login_start: bool) -> Task<Message> {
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

    pub(in crate::app) fn tray_startup_timeout(&mut self) -> Task<Message> {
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

    pub(super) fn open_tray_window(&mut self) -> Task<Message> {
        self.open_tray_window_state(false)
    }

    pub(super) fn open_tray_window_state(&mut self, maximized: bool) -> Task<Message> {
        self.tray.waiting_for_startup_tray = false;
        let mut settings = crate::window_settings();
        settings.maximized = maximized;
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

    pub(in crate::app) fn tray_window_ready(&self, id: window::Id) -> Task<Message> {
        if self.tray.window == Some(id) {
            window::gain_focus(id)
        } else {
            Task::none()
        }
    }

    pub(super) fn tray_registered(&self) -> bool {
        self.tray.backend.as_ref().is_some_and(Tray::is_available)
    }

    pub(super) fn tray_available(&self) -> bool {
        self.preferences.minimize_to_tray && self.tray_registered()
    }

    pub(super) fn hide_tray_window(&mut self) -> Task<Message> {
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

    pub(in crate::app) fn tray_event(&mut self, event: Event) -> Task<Message> {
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

    pub(in crate::app) fn tray_window_event(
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

    pub(in crate::app) fn tray_probe(&mut self) -> Task<Message> {
        if self.tray.probes == 0 || !self.tray_available() {
            self.tray.probes = 0;
            return Task::none();
        }
        self.tray.probes -= 1;
        self.tray.window.map_or_else(Task::none, |id| {
            window::is_minimized(id).map(move |value| Message::TrayMinimized(id, value))
        })
    }

    pub(in crate::app) fn tray_minimized(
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
}
