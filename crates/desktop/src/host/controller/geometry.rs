//! Measure the actual Iced pane and forward its logical geometry to the child.
use super::*;
use iced::Rectangle;
use iced::advanced::widget::{
    Id, Operation,
    operation::{Outcome, TextInput},
};

#[derive(Default)]
struct HistorySearch(Option<Rectangle>);
impl Operation<Option<(i32, bool)>> for HistorySearch {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Option<(i32, bool)>>)) {
        visit(self);
    }
    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, _state: &mut dyn TextInput) {
        if id == Some(&Id::new(ui::views::HISTORY_SEARCH)) {
            self.0 = Some(bounds);
        }
    }
    fn finish(&self) -> Outcome<Option<(i32, bool)>> {
        Outcome::Some(self.0.map(|r| (r.width.round() as i32, r.height < 33.)))
    }
}

/// Geometry is frozen while Settings or a modal covers the browser. Wait for
/// the actual restored pane's measurement and its asynchronous companion
/// queries before reopening the native host.
pub(super) enum ResumeGeometry {
    Covered,
    AwaitLayout,
    Measuring {
        viewport: Viewport,
        need_scale: bool,
        need_search: bool,
    },
}

impl Desktop {
    pub(super) fn measure_chrome_history(&mut self) -> Task<Msg> {
        if !self.panel_visible()
            || self.app.browser_panel != BrowserPanelMode::Split
            || self.chrome_needs_page()
        {
            return Task::none();
        }
        self.viewport_seq = self.viewport_seq.wrapping_add(1);
        let generation = self.gen_id;
        let seq = self.viewport_seq;
        let scale = self.app.preferences.text_size.factor();
        iced_runtime::task::widget(HistorySearch::default()).map(move |result| {
            Msg::HistorySearch(
                generation,
                seq,
                result.map(|(w, c)| ((w as f32 * scale).round() as i32, c)),
            )
        })
    }

    pub(super) fn suspend_geometry(&mut self) {
        if !matches!(self.resume_geometry, Some(ResumeGeometry::Covered)) {
            self.viewport_seq = self.viewport_seq.wrapping_add(1);
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            self.resume_geometry = Some(ResumeGeometry::Covered);
            self.presentation.require_fresh_frame();
            if let Some(connection) = &self.connection {
                let _ = connection.take_frame();
            }
        }
    }

    pub(super) fn resume_geometry(&mut self) {
        if matches!(self.resume_geometry, Some(ResumeGeometry::Covered)) {
            self.resume_geometry = Some(ResumeGeometry::AwaitLayout);
        }
    }

    fn complete_resumed_geometry(&mut self) -> Task<Msg> {
        let Some(ResumeGeometry::Measuring {
            viewport,
            need_scale: false,
            need_search: false,
        }) = self.resume_geometry.as_ref()
        else {
            return Task::none();
        };
        self.viewport = *viewport;
        self.resume_geometry = None;
        if let Some(t) = &mut self.transition {
            t.target_synced = true;
        }
        // Drop any frame delivered into the local mailbox while covered,
        // before permitting a new allocation after native unblocking.
        if let Some(connection) = &self.connection {
            let _ = connection.take_frame();
        }
        // Send only the final measured geometry while the native panel is
        // still paused. Reconcile then unblocks it, avoiding a frame or
        // configure at a stale intermediate scale/size.
        let resized = self.sync_viewport();
        Task::batch([
            resized,
            self.reconcile(),
            self.flush_chrome_demand(),
            self.flush_replacement_navigation(),
        ])
    }

    pub(super) fn measured_scale(&mut self, scale: f32) -> Task<Msg> {
        if let Some(ResumeGeometry::Measuring {
            viewport,
            need_scale,
            ..
        }) = &mut self.resume_geometry
        {
            if scale.is_finite() {
                viewport.scale = scale.clamp(1., 4.);
            }
            *need_scale = false;
            return self.complete_resumed_geometry();
        }
        if scale.is_finite() && self.resume_geometry.is_none() {
            self.viewport.scale = scale.clamp(1., 4.);
        }
        self.sync_viewport()
    }

    pub(super) fn measured_search(&mut self, search: Option<(i32, bool)>) -> Task<Msg> {
        if self.app.browser_panel == BrowserPanelMode::Split {
            self.chrome
                .state
                .measure_history_search(search, self.app.preferences.text_size.factor());
        }
        if let Some(ResumeGeometry::Measuring {
            viewport,
            need_search,
            ..
        }) = &mut self.resume_geometry
        {
            viewport.history_search = search;
            *need_search = false;
            return self.complete_resumed_geometry();
        }
        if self.resume_geometry.is_none() {
            self.viewport.history_search = search;
        }
        self.sync_viewport()
    }

    pub(super) fn surface(&mut self, event: SurfaceEvent) -> Task<Msg> {
        match event {
            SurfaceEvent::Viewport {
                size,
                history_search,
            } if self.visible() && self.chrome_needs_page() => {
                if size.contains(&0) || size.iter().any(|n| *n > 8192) {
                    return Task::none();
                }
                self.chrome.measured_page = true;
                let mut viewport = self.viewport;
                viewport.size = size;
                let split = self.app.browser_panel == BrowserPanelMode::Split;
                if !split {
                    viewport.history_search = None;
                } else if history_search.is_some() {
                    viewport.history_search = history_search;
                }
                self.viewport_seq = self.viewport_seq.wrapping_add(1);
                let task = if self.resume_geometry.is_some() {
                    self.resume_geometry = Some(ResumeGeometry::Measuring {
                        viewport,
                        need_scale: true,
                        need_search: split,
                    });
                    Task::none()
                } else {
                    self.viewport = viewport;
                    if let Some(t) = &mut self.transition {
                        t.target_synced = true;
                    }
                    self.reconcile()
                };
                let generation = self.gen_id;
                let seq = self.viewport_seq;
                let scale = self.app.preferences.text_size.factor();
                let query = self
                    .app
                    .presentation_window()
                    .map_or_else(Task::none, |id| {
                        window::scale_factor(id).map(move |s| Msg::Scale(generation, seq, s))
                    });
                let search = if self.app.browser_panel == BrowserPanelMode::Split {
                    iced_runtime::task::widget(HistorySearch::default()).map(move |r| {
                        Msg::HistorySearch(
                            generation,
                            seq,
                            r.map(|(w, c)| ((w as f32 * scale).round() as i32, c)),
                        )
                    })
                } else {
                    Task::none()
                };
                Task::batch([
                    task,
                    query,
                    search,
                    self.flush_chrome_demand(),
                    self.flush_replacement_navigation(),
                ])
            }
            SurfaceEvent::SelectionInput { input, candidate } => {
                // Paste and middle-click carry actual input through the
                // selection barrier instead of the ordinary input arm.
                // A newer gesture cannot leave an old traversal exit armed.
                self.travel.retire();
                self.selection_input(input, candidate)
            }
            event @ (SurfaceEvent::Input(_) | SurfaceEvent::TraversalInput { .. })
                if self.phase == Phase::Native
                    && self.visible()
                    && self.chrome.active_page()
                    && !self.chrome.state.menu_open()
                    && self.resume_geometry.is_none()
                    && self.presentation.matches_viewport()
                    && self.transition.is_none() =>
            {
                let (input, traversal) = match event {
                    SurfaceEvent::Input(input) => (input, None),
                    SurfaceEvent::TraversalInput { input, direction } => (input, Some(direction)),
                    _ => unreachable!(),
                };
                if travel::State::changes_focus_authority(&input) {
                    self.travel.clear();
                } else if travel::State::intervening_input(&input) {
                    self.travel.retire();
                }
                if let BrowserInput::InstallRawKeymap {
                    token: 0,
                    identity,
                    sequence,
                    map,
                    masks,
                    repeat,
                } = input
                {
                    return self.install_raw_keyboard(identity, sequence, map, masks, repeat);
                }
                if matches!(input, BrowserInput::RawKeyboardRevoked) {
                    return self.keymap_failure();
                }
                if let BrowserInput::Ime {
                    generation,
                    input: edit,
                } = &input
                {
                    if !self.browser_focused
                        || !self.native_input_ready()
                        || self
                            .ime
                            .as_ref()
                            .is_none_or(|s| s.secure || s.generation != *generation)
                    {
                        return Task::none();
                    }
                    // Reject legacy composition on the integrated surface and
                    // never allow a new scope to overtake its replica ACK.
                    match edit {
                        radiance_desktop::browser_bridge::ImeInput::Batch { authority, .. }
                            if self.acknowledged_ime_authority() == Some(*authority) => {}
                        radiance_desktop::browser_bridge::ImeInput::Closed => {}
                        _ => return Task::none(),
                    }
                }
                let cancelled = if matches!(
                    &input,
                    BrowserInput::RawKey { pressed: true, .. }
                        | BrowserInput::Button { pressed: true, .. }
                        | BrowserInput::Key { pressed: true, .. }
                        | BrowserInput::Focus(false)
                ) {
                    self.cancel_selection(matches!(&input, BrowserInput::Focus(false)))
                } else {
                    Task::none()
                };
                let refresh = if let BrowserInput::Focus(active) = &input {
                    self.focus_after_transition = false;
                    self.browser_focused = *active;
                    if *active {
                        if self.keymap_probe.raw_token.is_some() {
                            Task::none()
                        } else {
                            self.refresh_keymap()
                        }
                    } else {
                        self.keymap_probe.cancel();
                        self.ime = None;
                        Task::none()
                    }
                } else {
                    Task::none()
                };
                // Arm the one exact Tab press only when the existing keymap
                // grant is ready. The native helper must confirm the physical
                // input and its scope; do not replay or generate a second key.
                if let Some(direction) = traversal
                    && let Some(grant) = self.arm_focus_traversal(&input, direction)
                    && !self.send(HostCommand::FocusTraversal(grant))
                {
                    return self.transport_failure();
                }
                let ordered = self.ordered_input(HostCommand::Input(input));
                Task::batch([cancelled, refresh, ordered])
            }
            SurfaceEvent::FocusArrival { stamp, direction } => self.focus_arrived(stamp, direction),
            SurfaceEvent::Shortcut(action)
                if self.phase == Phase::Native
                    && (!action.is_page_zoom() || self.chrome.active_page())
                    && self.visible()
                    && !self.chrome.state.menu_open()
                    && self.browser_focused
                    && self.resume_geometry.is_none()
                    && self.presentation.matches_viewport()
                    && self.transition.is_none() =>
            {
                self.travel.retire();
                let command = if action.is_page_zoom() {
                    let Some(tab) = self.chrome.snapshot.active else {
                        return Task::none();
                    };
                    // A queued accelerator must never zoom a different tab
                    // after a selection changes in the helper.
                    self.revoke_source_view();
                    HostCommand::PageZoom { tab, action }
                } else {
                    HostCommand::Shortcut(action)
                };
                self.ordered_input(command)
            }
            SurfaceEvent::Divider(ratio)
                if ratio.is_finite()
                    && self.visible()
                    && self.resume_geometry.is_none()
                    && self.app.browser_panel == BrowserPanelMode::Split
                    && self.transition.is_none() =>
            {
                self.divider_ratio = ratio.clamp(0., 1.);
                self.measure_chrome_history()
            }
            _ => Task::none(),
        }
    }
    pub(super) fn sync_viewport(&mut self) -> Task<Msg> {
        if !matches!(self.phase, Phase::Booting | Phase::Native)
            || !self.visible()
            || self.resume_geometry.is_some()
            || self.connection.is_none()
            || self.last_viewport == Some(self.viewport)
        {
            return Task::none();
        }
        let Viewport {
            size,
            scale,
            history_search,
        } = self.viewport;
        if self
            .last_viewport
            .is_some_and(|old| old.size == size && old.scale == scale)
        {
            // The history search belongs to permanent Iced chrome. A late
            // measurement must neither resize the page-only helper nor retire
            // input or frame authority. Modal resume still explicitly requests
            // a fresh frame after Configure unblocks the helper.
            self.last_viewport = Some(self.viewport);
            return Task::none();
        }
        let was_current = self.presentation.matches_viewport();
        self.presentation
            .expect_size(radiance_platform::browser_client::frame_size(size, scale));
        if was_current {
            // Release held input before changing the native page viewport.
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            self.keymap_probe.cancel();
            self.browser_focused = false;
            self.ime = None;
            if !self.send(HostCommand::Input(BrowserInput::Focus(false))) {
                return self.transport_failure();
            }
        }
        self.revoke_source_view();
        if !self.send(HostCommand::Viewport {
            size,
            scale,
            history_search,
        }) {
            return self.transport_failure();
        }
        self.last_viewport = Some(self.viewport);
        self.new_frame_generation(false)
    }

    pub(super) fn new_frame_generation(&mut self, paint: bool) -> Task<Msg> {
        self.revoke_source_view();
        let Some(generation) = self.frame_generation.checked_add(1) else {
            return self.transport_failure();
        };
        self.frame_generation = generation;
        // A delayed equal-size frame from before a cover/resize cannot restore input.
        self.presentation.expect_generation(generation);
        let command = if paint {
            HostCommand::FramePaintGeneration(generation)
        } else {
            HostCommand::FrameGeneration(generation)
        };
        if !self.send(command) {
            return self.transport_failure();
        }
        Task::none()
    }
}
