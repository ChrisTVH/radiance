//! Start browser only on demand; never close, open, or replace the Iced window.
use super::*;
use std::time::Duration;

impl Desktop {
    pub(super) fn browser_status(&self) -> &str {
        let catalog = self.app.language.catalog();
        match self.phase {
            Phase::Retiring | Phase::Draining | Phase::Reaping => {
                catalog.browser_waiting_for_exit.as_ref()
            }
            Phase::ExitUnconfirmed => catalog.browser_exit_unconfirmed.as_ref(),
            Phase::CleanupFailed => catalog.browser_cleanup_failed.as_ref(),
            _ => catalog.browser_loading.as_ref(),
        }
    }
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
    pub(super) fn can_open(&self) -> bool {
        self.phase == Phase::Light && self.visible() && !self.app.shutdown_requested
    }
    pub(super) fn reconcile(&mut self) -> Task<Msg> {
        let wants =
            self.app.browser_enabled() && self.app.browser_panel != BrowserPanelMode::Hidden;
        match self.phase {
            Phase::Light if self.can_open() => Task::done(Msg::OpenBrowser(self.gen_id)),
            Phase::Booting if !wants || self.app.shutdown_requested => {
                self.cancel_pending_upload();
                self.presentation.clear();
                self.last_config = None;
                self.last_viewport = None;
                self.wait_for_exit(false)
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
                        self.focus_after_transition = false;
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
            language: self.app.language.clone(),
            filter_region: if radiance_desktop::i18n::Language::system()
                == radiance_desktop::i18n::Language::Spanish
            {
                radiance_desktop::browser_bridge::FilterRegion::Spanish
            } else {
                radiance_desktop::browser_bridge::FilterRegion::English
            },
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
    pub(super) fn start(&mut self) -> Task<Msg> {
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
        if self.phase == Phase::Draining {
            // The reader may still deliver an accepted offer after the write half fails.
            if let Some(c) = &self.connection {
                c.close_input();
            }
            return Task::none();
        }
        if !matches!(self.phase, Phase::Native | Phase::Retiring) {
            return self.disconnected();
        }
        if self.recovering {
            return Task::none();
        }
        self.cancel_pending_upload();
        self.recovering = true;
        if self.phase != Phase::Retiring {
            self.app.browser_panel = BrowserPanelMode::Hidden;
        }
        self.phase = Phase::Retiring;
        self.presentation.clear();
        self.transition = None;
        self.browser_focused = false;
        self.focus_after_transition = false;
        self.ime = None;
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
        self.focus_after_transition = false;
        self.ime = None;
        self.app.browser_panel = BrowserPanelMode::Hidden;
        if !self.send(HostCommand::Retire) {
            return self.transport_failure();
        }
        self.retire_timeout()
    }
    pub(super) fn disconnected(&mut self) -> Task<Msg> {
        if self.phase == Phase::Draining {
            return self.wait_for_exit(false);
        }
        self.restore(self.recovering || self.phase != Phase::Retiring, false)
    }
    pub(super) fn wait_for_exit(&mut self, drained: bool) -> Task<Msg> {
        let Some(connection) = self.connection.take() else {
            self.phase = Phase::Light;
            return Task::none();
        };
        // A closed IPC stream is not evidence that the process released its profile.
        self.phase = Phase::Reaping;
        let generation = self.gen_id;
        let exited = connection.released();
        let root = (!drained && self.app.engine == Engine::Real)
            .then(|| self.app.browser_profile_root())
            .flatten();
        Task::future(async move {
            let outcome = if exited.await.is_ok() {
                recover_vaults(root).await
            } else {
                ReapOutcome::Unconfirmed
            };
            Msg::Reaped(generation, outcome)
        })
    }

    pub(super) fn retry_vault_cleanup(&mut self) -> Task<Msg> {
        self.phase = Phase::Reaping;
        let generation = self.gen_id;
        let root = self.app.browser_profile_root();
        Task::future(async move { Msg::Reaped(generation, recover_vaults(root).await) })
    }
    pub(super) fn restore(&mut self, failed: bool, drain: bool) -> Task<Msg> {
        self.replacement_navigation = None;
        let replacement = self.app.cancel_browser_replacement().map(Msg::App);
        self.cancel_pending_upload();
        if failed && self.phase != Phase::Retiring {
            self.app.browser_panel = BrowserPanelMode::Hidden;
        }
        let exit = if drain && self.connection.is_some() {
            // Retired hides the window; it does not release the profile or end offers.
            self.phase = Phase::Draining;
            Task::none()
        } else {
            self.wait_for_exit(false)
        };
        self.app.browser_host_failed = failed;
        self.recovering = false;
        self.presentation.clear();
        self.transition = None;
        self.last_config = None;
        self.last_viewport = None;
        self.cursor = "default".to_owned();
        self.browser_focused = false;
        self.focus_after_transition = false;
        self.ime = None;
        Task::batch([
            exit,
            replacement,
            self.maybe_show_download(),
            self.reconcile(),
        ])
    }
}

async fn recover_vaults(root: Option<std::path::PathBuf>) -> ReapOutcome {
    let Some(root) = root else {
        return ReapOutcome::Exited;
    };
    // The process is gone, but a fallback retirement may have left a mount.
    // Respect every profile lock and use only the normal unmount path.
    let recovered = tokio::task::spawn_blocking(move || {
        radiance_platform::browser_storage::recover_stale_vaults(&root)
    })
    .await
    .is_ok_and(|result| result.is_ok());
    if recovered {
        ReapOutcome::Exited
    } else {
        eprintln!("Radiance: normal browser storage cleanup after helper exit failed");
        ReapOutcome::CleanupFailed
    }
}
