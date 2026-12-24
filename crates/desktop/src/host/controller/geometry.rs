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

impl Desktop {
    pub(super) fn surface(&mut self, event: SurfaceEvent) -> Task<Msg> {
        match event {
            SurfaceEvent::Viewport {
                size,
                history_search,
            } if self.visible() => {
                if size.contains(&0) || size.iter().any(|n| *n > 8192) {
                    return Task::none();
                }
                self.viewport.size = size;
                if let Some(t) = &mut self.transition {
                    t.target_synced = true;
                }
                if self.app.browser_panel != BrowserPanelMode::Split {
                    self.viewport.history_search = None;
                } else if history_search.is_some() {
                    self.viewport.history_search = history_search;
                }
                self.viewport_seq = self.viewport_seq.wrapping_add(1);
                let task = self.reconcile();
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
                Task::batch([task, query, search])
            }
            SurfaceEvent::Input(input)
                if self.phase == Phase::Native
                    && self.visible()
                    && self.presentation.matches_viewport()
                    && self.transition.is_none() =>
            {
                let refresh = matches!(input, BrowserInput::Focus(true));
                if let BrowserInput::Focus(active) = &input {
                    self.focus_after_transition = false;
                    self.browser_focused = *active;
                    if !*active {
                        self.ime = None;
                    }
                }
                if !self.send(HostCommand::Input(input)) {
                    self.transport_failure()
                } else if refresh {
                    self.refresh_keymap()
                } else {
                    Task::none()
                }
            }
            SurfaceEvent::Shortcut(action)
                if self.phase == Phase::Native
                    && self.visible()
                    && self.browser_focused
                    && self.presentation.matches_viewport()
                    && self.transition.is_none() =>
            {
                if self.send(HostCommand::Shortcut(action)) {
                    Task::none()
                } else {
                    self.transport_failure()
                }
            }
            SurfaceEvent::Divider(ratio)
                if ratio.is_finite()
                    && self.visible()
                    && self.app.browser_panel == BrowserPanelMode::Split
                    && self.transition.is_none() =>
            {
                self.divider_ratio = ratio.clamp(0., 1.);
                Task::none()
            }
            _ => Task::none(),
        }
    }
    pub(super) fn sync_viewport(&mut self) -> Task<Msg> {
        if !matches!(self.phase, Phase::Booting | Phase::Native)
            || !self.visible()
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
        let was_current = self.presentation.matches_viewport();
        self.presentation
            .expect_size(radiance_platform::offscreen::frame_size(size, scale));
        if was_current && !self.presentation.matches_viewport() {
            // A retained image can depict controls at the old coordinates.
            // Release held input before changing the native viewport.
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            self.browser_focused = false;
            self.ime = None;
            if !self.send(HostCommand::Input(BrowserInput::Focus(false))) {
                return self.transport_failure();
            }
        }
        if !self.send(HostCommand::Viewport {
            size,
            scale,
            history_search,
        }) {
            return self.transport_failure();
        }
        self.last_viewport = Some(self.viewport);
        Task::none()
    }
}
