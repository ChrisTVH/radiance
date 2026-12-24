//! Start browser only on demand; never close, open, or replace the Iced window.
use super::*;
use std::time::Duration;

impl Desktop {
    /// Display the last composed browser frame under floating dialogs, while
    /// settings retains its dedicated full-window layout.
    pub(super) fn display_mode(&self) -> BrowserPanelMode {
        if !self.app.browser_enabled()
            || self.app.presentation_window().is_none()
            || self.app.settings.is_some()
        {
            BrowserPanelMode::Hidden
        } else {
            self.app.browser_panel
        }
    }

    pub(super) fn visible(&self) -> bool {
        self.display_mode() != BrowserPanelMode::Hidden && !self.app.has_modal()
    }
    pub(super) fn reconcile(&mut self) -> Task<Msg> {
        let wants =
            self.app.browser_enabled() && self.app.browser_panel != BrowserPanelMode::Hidden;
        match self.phase {
            Phase::Light if wants && self.visible() && !self.app.shutdown_requested => self.start(),
            Phase::Booting if !wants || self.app.shutdown_requested => {
                self.cancel_pending_upload();
                self.connection = None;
                self.phase = Phase::Light;
                self.presentation.clear();
                self.last_config = None;
                self.last_viewport = None;
                Task::none()
            }
            Phase::Native if !self.app.browser_enabled() || self.app.shutdown_requested => {
                self.retire()
            }
            Phase::Booting | Phase::Native => {
                let config = self.config();
                if self.last_config.as_ref() != Some(&config) {
                    if !config.visible || config.blocked {
                        // Retain the last displayed image only when a floating
                        // dialog covers the pane. The child still pauses rendering.
                        if self.display_mode() == BrowserPanelMode::Hidden {
                            self.presentation.clear();
                            self.transition = None;
                        } else {
                            self.presentation.suspend();
                        }
                        self.surface_epoch = self.surface_epoch.wrapping_add(1);
                        self.browser_focused = false;
                        self.ime = None;
                        let _ = self.send(HostCommand::Input(BrowserInput::Focus(false)));
                    }
                    if !self.send(HostCommand::Configure(Box::new(config.clone()))) {
                        return self.transport_failure();
                    }
                    self.last_config = Some(config);
                }
                self.sync_viewport()
            }
            _ => Task::none(),
        }
    }
    pub(super) fn config(&self) -> Config {
        Config {
            language: self.app.language,
            units: self.app.preferences.units,
            colors: self.app.appearance.palette(),
            profile_root: self
                .app
                .browser_profile_root()
                .filter(|_| self.app.browser_profiles.is_some())
                .map(|p| radiance_platform::process::ipc::path_bytes(&p)),
            profiles: self.app.browser_profiles.clone().unwrap_or_default(),
            enabled: self.app.browser_enabled(),
            memory_saver_secs: self.app.browser_memory_saver().map(|d| d.as_secs()),
            expanded: self.app.browser_panel == BrowserPanelMode::Expanded,
            blocked: self.display_mode() != BrowserPanelMode::Hidden && self.app.has_modal(),
            visible: self.display_mode() != BrowserPanelMode::Hidden,
            text_scale: self.app.preferences.text_size.factor(),
            size: self
                .last_config
                .as_ref()
                .map_or(self.viewport.size, |c| c.size),
        }
    }
    fn start(&mut self) -> Task<Msg> {
        self.app.browser_host_failed = false;
        self.gen_id = self.gen_id.wrapping_add(1);
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
        let Ok((connection, events)) = Connection::open() else {
            return self.restore(true, false);
        };
        self.connection = Some(connection);
        self.phase = Phase::Booting;
        self.last_config = None;
        self.last_viewport = None;
        let generation = self.gen_id;
        Task::batch([
            self.reconcile(),
            self.refresh_keymap(),
            Task::run(events, move |e| Msg::Input(generation, e)),
            Task::future(async move {
                tokio::time::sleep(Duration::from_secs(20)).await;
                Msg::Deadline(generation)
            }),
        ])
    }
    pub(super) fn send(&self, cmd: HostCommand) -> bool {
        self.connection.as_ref().is_some_and(|c| c.send(cmd))
    }
    fn retire_timeout(&self) -> Task<Msg> {
        let generation = self.gen_id;
        Task::future(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Msg::RetireTimeout(generation)
        })
    }
    pub(super) fn transport_failure(&mut self) -> Task<Msg> {
        if !matches!(self.phase, Phase::Native | Phase::Retiring) {
            return self.disconnected();
        }
        if self.recovering {
            return Task::none();
        }
        self.cancel_pending_upload();
        self.recovering = true;
        self.phase = Phase::Retiring;
        self.presentation.clear();
        self.transition = None;
        self.browser_focused = false;
        self.ime = None;
        self.app.browser_panel = BrowserPanelMode::Hidden;
        if let Some(c) = &self.connection {
            c.close_input();
        }
        self.retire_timeout()
    }
    pub(super) fn retire(&mut self) -> Task<Msg> {
        self.cancel_pending_upload();
        self.phase = Phase::Retiring;
        self.presentation.clear();
        self.transition = None;
        self.browser_focused = false;
        self.ime = None;
        self.app.browser_panel = BrowserPanelMode::Hidden;
        if !self.send(HostCommand::Retire) {
            return self.transport_failure();
        }
        self.retire_timeout()
    }
    pub(super) fn disconnected(&mut self) -> Task<Msg> {
        self.restore(self.recovering || self.phase != Phase::Retiring, false)
    }
    pub(super) fn restore(&mut self, failed: bool, drain: bool) -> Task<Msg> {
        self.replacement_navigation = None;
        let replacement = self.app.cancel_browser_replacement().map(Msg::App);
        self.cancel_pending_upload();
        if let Some(connection) = self.connection.take()
            && drain
        {
            self.draining.insert(self.gen_id, connection);
        }
        self.phase = Phase::Light;
        if failed {
            self.app.browser_panel = BrowserPanelMode::Hidden;
        }
        self.app.browser_host_failed = failed;
        self.recovering = false;
        self.presentation.clear();
        self.transition = None;
        self.last_config = None;
        self.last_viewport = None;
        self.cursor = "default".to_owned();
        self.browser_focused = false;
        self.ime = None;
        Task::batch([replacement, self.maybe_show_download(), self.reconcile()])
    }
}
