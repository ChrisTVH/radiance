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
            _ if self.app.browser_gpu_fallback && self.app.preferences.browser_gpu => {
                catalog.browser_gpu_fallback.as_ref()
            }
            _ => catalog.browser_loading.as_ref(),
        }
    }
    /// A temporary cover pauses rendering without hiding the native GTK subtree.
    fn native_visible(&self) -> bool {
        self.app.browser_enabled()
            && self.app.presentation_window().is_some()
            && self.app.browser_panel != BrowserPanelMode::Hidden
    }

    /// Display the last composed browser frame under floating dialogs, while
    /// Settings retains its dedicated full-window layout.
    pub(super) fn display_mode(&self) -> BrowserPanelMode {
        if self.native_visible() && self.app.settings.is_none() {
            self.app.browser_panel
        } else {
            BrowserPanelMode::Hidden
        }
    }

    pub(super) fn panel_visible(&self) -> bool {
        self.display_mode() != BrowserPanelMode::Hidden && !self.app.has_modal()
    }
    pub(super) fn visible(&self) -> bool {
        self.panel_visible()
    }
    pub(super) fn can_open(&self) -> bool {
        self.phase == Phase::Light
            && self.visible()
            && !self.app.shutdown_requested
            && self.chrome_can_launch()
            && (self.chrome.pending.is_some() || self.replacement_navigation.is_some())
            && (self.app.browser_catalog_available() || self.app.browser_temporary_session)
    }
    pub(super) fn reconcile(&mut self) -> Task<Msg> {
        self.invalidate_pending_chrome();
        if !self.visible() || self.chrome.state.menu_open() {
            self.revoke_source_view();
        }
        let wants =
            self.app.browser_enabled() && self.app.browser_panel != BrowserPanelMode::Hidden;
        // Opening stays accounted until its worker hands back the exact
        // unconfigured child or an error. A Hide/Quit during this window
        // irrevocably cancels that demand; never launch another helper yet.
        if self.opening {
            if !self.opening_cancelled
                && (!wants
                    || self.app.shutdown_requested
                    || self.temporary_host != self.app.browser_temporary_session
                    || (self.chrome.pending.is_none() && self.replacement_navigation.is_none()))
            {
                self.opening_cancelled = true;
                self.cancel_cold_demand();
                self.reset_chrome_host(true);
                self.cancel_pending_upload();
                self.presentation.clear();
                self.last_config = None;
                self.last_viewport = None;
                self.resume_geometry = None;
            }
            return Task::none();
        }
        match self.phase {
            Phase::Light if self.can_open() => Task::done(Msg::OpenBrowser(self.gen_id)),
            Phase::Light => self.sync_cold_chrome(),
            Phase::Booting
                if !wants
                    || self.app.shutdown_requested
                    || (self.chrome.pending.is_none() && self.replacement_navigation.is_none()) =>
            {
                self.cancel_cold_demand();
                self.reset_chrome_host(true);
                self.cancel_pending_upload();
                self.presentation.clear();
                self.last_config = None;
                self.last_viewport = None;
                self.resume_geometry = None;
                self.wait_for_exit(false)
            }
            Phase::Native if !self.app.browser_enabled() || self.app.shutdown_requested => {
                self.retire()
            }
            Phase::Booting | Phase::Native => {
                if !self.chrome_needs_page() {
                    self.resume_geometry = None;
                } else if !self.visible() {
                    if self.native_visible() {
                        self.suspend_geometry();
                    } else {
                        self.resume_geometry = None;
                    }
                } else {
                    self.resume_geometry();
                }
                let config = self.config();
                let uncover = config.visible
                    && !config.blocked
                    && self
                        .last_config
                        .as_ref()
                        .is_some_and(|old| !old.visible || old.blocked);
                if self.last_config.as_ref() != Some(&config) {
                    if !config.visible || config.blocked {
                        // Conceal the native surface, not its GTK subtree,
                        // while a dialog or Settings covers it. Preserve the
                        // last frame and its native layout for resumed browsing.
                        if !config.visible {
                            self.presentation.clear();
                            self.transition = None;
                        } else {
                            self.presentation.suspend();
                        }
                        self.surface_epoch = self.surface_epoch.wrapping_add(1);
                        if !config.visible {
                            self.viewport_seq = self.viewport_seq.wrapping_add(1);
                        }
                        self.keymap_probe.cancel();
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
                if !self.sync_native_download_policy() {
                    return self.transport_failure();
                }
                let viewport = self.sync_viewport();
                if uncover
                    && self.connection.is_some()
                    && matches!(self.phase, Phase::Native | Phase::Booting)
                {
                    return Task::batch([viewport, self.new_frame_generation(true)]);
                }
                viewport
            }
            _ => Task::none(),
        }
    }
    pub(super) fn config(&self) -> Config {
        let catalog_available = self.temporary_host || self.app.browser_catalog_available();
        let (profile_root, profiles) = if self.temporary_host {
            (None, Default::default())
        } else if !catalog_available && let Some(old) = &self.last_config {
            // Keep the helper's last authoritative snapshot on failure or
            // while a new catalog is loading; never reinterpret identity.
            (old.profile_root.clone(), old.profiles.clone())
        } else {
            (
                self.app
                    .browser_profile_root()
                    .filter(|_| self.app.browser_profiles.is_some())
                    .map(|p| radiance_platform::process::ipc::path_bytes(&p)),
                self.app.browser_profiles.clone().unwrap_or_default(),
            )
        };
        Config {
            external_chrome: true,
            language: self.app.language.clone(),
            search_engine: self.app.preferences.browser_search_engine,
            filter_region: if radiance_desktop::i18n::Language::system()
                == radiance_desktop::i18n::Language::Spanish
            {
                radiance_desktop::browser_bridge::FilterRegion::Spanish
            } else {
                radiance_desktop::browser_bridge::FilterRegion::English
            },
            units: self.app.preferences.units,
            colors: self.app.appearance.palette(),
            profile_root,
            catalog_available,
            profiles,
            enabled: self.app.browser_enabled(),
            memory_saver_secs: self.app.browser_memory_saver().map(|d| d.as_secs()),
            expanded: self.app.browser_panel == BrowserPanelMode::Expanded,
            blocked: self.native_visible() && (!self.visible() || self.resume_geometry.is_some()),
            visible: self.native_visible(),
            text_scale: self.app.preferences.text_size.factor(),
            size: self
                .last_config
                .as_ref()
                .map_or(self.viewport.size, |c| c.size),
        }
    }
    pub(super) fn start(&mut self) -> Task<Msg> {
        self.keymap_probe.cancel();
        self.app.browser_host_failed = false;
        self.app.browser_gpu_fallback = false;
        self.recovery_plan = None;
        self.first_frame_watch_started = false;
        self.gen_id = self.gen_id.wrapping_add(1);
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
        self.gpu_active =
            cfg!(feature = "browser-gpu") && self.app.preferences.browser_gpu && !self.gpu_failed;
        self.temporary_host = self.app.browser_temporary_session;
        self.phase = Phase::Booting;
        self.opening = true;
        self.opening_cancelled = false;
        let generation = self.gen_id;
        let generation_paths = (!self.temporary_host)
            .then(|| self.app.browser_generation_paths())
            .flatten();
        let result = Connection::begin_open(self.gpu_active, generation_paths);
        Task::future(async move {
            Msg::BrowserOpened(
                generation,
                result
                    .await
                    .unwrap_or(Err(connection::OpenFailure::Transport)),
            )
        })
    }

    pub(super) fn finish_open(
        &mut self,
        opened: Result<connection::Opened, connection::OpenFailure>,
    ) -> Task<Msg> {
        self.opening = false;
        let cancelled = std::mem::take(&mut self.opening_cancelled)
            || !self.app.browser_enabled()
            || self.app.shutdown_requested
            || self.temporary_host != self.app.browser_temporary_session
            || !self.chrome_can_launch()
            || self.app.browser_panel == BrowserPanelMode::Hidden
            || (self.chrome.pending.is_none() && self.replacement_navigation.is_none());
        if cancelled {
            // No Configure or accepted native transfer has been sent. Reap
            // without touching an unrelated protected profile.
            if let Ok((connection, events)) = opened {
                drop(events);
                self.connection = Some(connection);
                return self.wait_for_exit(true);
            }
            self.phase = Phase::Light;
            self.temporary_host = false;
            self.gpu_active = false;
            return self.reconcile();
        }
        let (connection, events) = match opened {
            Ok(opened) => opened,
            Err(connection::OpenFailure::Prerequisite(issue)) => {
                self.app.block_browser_launch(issue);
                // A missing dependency isn't a GPU failure, nor a reason to
                // retry a pending navigation on a different rendering backend.
                self.recovery_plan = Some(Recovery::Stop);
                return self.restore(true, false);
            }
            Err(connection::OpenFailure::Transport) => return self.restore(true, false),
        };
        self.connection = Some(connection);
        self.presentation.new_host(self.gpu_active);
        self.app.browser_has_protected_host =
            !self.temporary_host && self.app.browser_profile_root().is_some();
        self.app.browser_has_temporary_host = self.temporary_host;
        self.frame_generation = 0;
        self.last_config = None;
        self.last_viewport = None;
        self.resume_geometry = None;
        let generation = self.gen_id;
        Task::batch([
            self.reconcile(),
            self.refresh_keymap(),
            Task::run(events, move |e| Msg::Input(generation, e)),
            self.watch_startup(Duration::from_secs(20), Msg::Deadline(generation)),
        ])
    }
    // Each stage replaces the previous timer. Closing a helper or accepting
    // its first frame drops the remaining timer, including long prompt budgets.
    pub(super) fn watch_startup(&mut self, timeout: Duration, msg: Msg) -> Task<Msg> {
        let (task, handle) = Task::future(async move {
            tokio::time::sleep(timeout).await;
            msg
        })
        .abortable();
        self.startup_watch = Some(handle.abort_on_drop());
        task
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
        self.presentation_failure(FailureOrigin::Transport)
    }

    pub(super) fn presentation_failure(&mut self, origin: FailureOrigin) -> Task<Msg> {
        self.revoke_source_view();
        if self.phase == Phase::Draining {
            // The reader may still deliver an accepted offer after the write half fails.
            if let Some(c) = &self.connection {
                c.close_input();
            }
            return Task::none();
        }
        if !matches!(self.phase, Phase::Native | Phase::Retiring) {
            return self.restore_with_origin(true, false, origin);
        }
        if self.recovering {
            return Task::none();
        }
        self.cancel_pending_upload();
        let plan = if self.phase == Phase::Retiring {
            Recovery::Stop
        } else {
            self.plan_recovery(origin)
        };
        self.recovery_plan = Some(plan);
        self.recovering = true;
        if self.phase != Phase::Retiring && !plan.keep_pane() {
            self.app.browser_panel = BrowserPanelMode::Hidden;
        }
        self.phase = Phase::Retiring;
        self.presentation.clear();
        self.transition = None;
        self.resume_geometry = None;
        self.keymap_probe.cancel();
        self.browser_focused = false;
        self.focus_after_transition = false;
        self.ime = None;
        if let Some(c) = &self.connection {
            c.close_input();
        }
        self.retire_timeout()
    }
    pub(super) fn retire(&mut self) -> Task<Msg> {
        self.revoke_source_view();
        // Only a deliberate close of a working software host permits another
        // hardware probe. It remains gated on confirmed process/mount exit.
        if self.phase == Phase::Native
            && self.gpu_failed
            && !self.gpu_active
            && !self.gpu_reprobe_spent
            && self.app.preferences.browser_gpu
            && !self.app.shutdown_requested
        {
            self.gpu_reprobe_pending = true;
        }
        self.cancel_pending_upload();
        self.phase = Phase::Retiring;
        self.presentation.clear();
        self.transition = None;
        self.resume_geometry = None;
        self.keymap_probe.cancel();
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
        self.revoke_source_view();
        self.keymap_probe.cancel();
        let Some(connection) = self.connection.take() else {
            self.app.browser_has_protected_host = false;
            self.app.browser_has_temporary_host = false;
            self.temporary_host = false;
            self.phase = Phase::Light;
            return Task::none();
        };
        // A closed IPC stream is not evidence that the process released its profile.
        self.startup_watch = None;
        self.phase = Phase::Reaping;
        let generation = self.gen_id;
        let exited = connection.released();
        let root = self.vault_recovery_root(drained);
        Task::future(async move {
            let outcome = if exited.await.is_ok() {
                recover_vaults(root).await
            } else {
                ReapOutcome::Unconfirmed
            };
            Msg::Reaped(generation, outcome)
        })
    }

    /// Recovery belongs to the retired helper's actual storage identity,
    /// not to the desktop user's profile merely being present. An isolated
    /// temporary host never mounted or owned that protected root.
    pub(super) fn vault_recovery_root(&self, drained: bool) -> Option<std::path::PathBuf> {
        (!drained
            && !self.temporary_host
            && self.app.browser_has_protected_host
            && self.app.engine == Engine::Real)
            .then(|| self.app.browser_profile_root())
            .flatten()
    }

    pub(super) fn retry_vault_cleanup(&mut self) -> Task<Msg> {
        self.phase = Phase::Reaping;
        let generation = self.gen_id;
        let root = self.vault_recovery_root(false);
        Task::future(async move { Msg::Reaped(generation, recover_vaults(root).await) })
    }
    fn plan_recovery(&mut self, origin: FailureOrigin) -> Recovery {
        if origin == FailureOrigin::Inventory
            || !self.gpu_active
            || self.app.shutdown_requested
            || !self.app.browser_enabled()
        {
            return Recovery::Stop;
        }
        // A renderer startup failure is distinct from a live host lost to
        // transport or a page crash. The latter gets one hardware retry;
        // never assert that the underlying device became unavailable.
        if (self.phase != Phase::Booting || origin != FailureOrigin::Renderer)
            && !self.gpu_retry_spent
        {
            self.gpu_retry_spent = true;
            eprintln!("Radiance: browser presentation stopped; one GPU retry is allowed.");
            return Recovery::RetryGpu;
        }
        self.gpu_failed = true;
        eprintln!("Radiance: browser presentation recovery will use software rendering.");
        Recovery::Software
    }

    pub(super) fn restore(&mut self, failed: bool, drain: bool) -> Task<Msg> {
        self.restore_with_origin(failed, drain, FailureOrigin::Transport)
    }

    fn restore_with_origin(
        &mut self,
        failed: bool,
        drain: bool,
        origin: FailureOrigin,
    ) -> Task<Msg> {
        self.revoke_source_view();
        self.startup_watch = None;
        let planned = self.recovery_plan.take();
        let recovery = if failed {
            planned.unwrap_or_else(|| {
                if self.phase == Phase::Retiring {
                    Recovery::Stop
                } else {
                    self.plan_recovery(origin)
                }
            })
        } else {
            Recovery::Stop
        };
        // Loss of an allegedly working software host is not a normal close.
        if failed {
            self.gpu_reprobe_pending = false;
        }
        let fallback = recovery.keep_pane();
        self.gpu_active = false;
        self.reset_chrome_host(fallback);
        // Only replay replacement navigation that has not yet been dispatched.
        // A native page or a signed download URL may have performed effects,
        // and cannot safely be restored from an unknown failed process.
        let replacement = if fallback && self.replacement_navigation.is_some() {
            Task::none()
        } else {
            self.replacement_navigation = None;
            self.app.cancel_browser_replacement().map(Msg::App)
        };
        self.cancel_pending_upload();
        if failed && !fallback && self.phase != Phase::Retiring {
            self.app.browser_panel = BrowserPanelMode::Hidden;
        }
        let exit = if drain && self.connection.is_some() {
            // Retired hides the window; it does not release the profile or end offers.
            self.phase = Phase::Draining;
            Task::none()
        } else {
            self.wait_for_exit(false)
        };
        self.app.browser_host_failed = failed && !fallback;
        self.app.browser_gpu_fallback = false;
        self.recovering = false;
        self.presentation.clear();
        self.transition = None;
        self.last_config = None;
        self.last_viewport = None;
        self.resume_geometry = None;
        self.cursor = "default".to_owned();
        self.keymap_probe.cancel();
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
        radiance_platform::browser_storage::recover_stale_vaults_after_exit(&root)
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
