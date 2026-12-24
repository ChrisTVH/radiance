//! Resize the native browser once, then animate between allocated surfaces.
use super::super::surface::DisplayedFrame;
use super::*;
use std::time::{Duration, Instant};

const DURATION: f32 = 0.20;

pub(super) struct PanelTransition {
    pub(super) from: BrowserPanelMode,
    pub(super) old: DisplayedFrame,
    pub(super) progress: Option<f32>,
    pub(super) target_synced: bool,
    last_tick: Instant,
    id: u64,
}
impl PanelTransition {
    pub(super) fn animating(&self) -> bool {
        self.progress.is_some()
    }
    pub(super) fn begin(&mut self) {
        self.progress = Some(0.);
        self.last_tick = Instant::now();
    }
    pub(super) fn advance(&mut self, now: Instant) -> bool {
        let delta = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .min(0.032);
        self.last_tick = now;
        let Some(progress) = &mut self.progress else {
            return false;
        };
        *progress = (*progress + delta / DURATION).min(1.);
        *progress >= 1.
    }
    pub(super) fn extent(&self, split: f32) -> f32 {
        let t = self.progress.unwrap_or(0.);
        let eased = t * t * (3. - 2. * t);
        split
            * if self.from == BrowserPanelMode::Split {
                1. - eased
            } else {
                eased
            }
    }
}
impl Desktop {
    pub(super) fn begin_transition(&mut self, before: BrowserPanelMode) -> Task<Msg> {
        if before == self.app.browser_panel
            || before == BrowserPanelMode::Hidden
            || self.app.browser_panel == BrowserPanelMode::Hidden
            || !self.visible()
        {
            return Task::none();
        }
        let Some(old) = self.presentation.frame().cloned() else {
            return Task::none();
        };
        self.presentation.suspend();
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
        self.transition = Some(PanelTransition {
            from: before,
            old,
            progress: None,
            target_synced: false,
            last_tick: Instant::now(),
            id: self.surface_epoch,
        });
        // Keep keyboard navigation available after the resized frame is ready,
        // but release held keys and IME while its geometry is changing.
        self.focus_after_transition = self.browser_focused;
        self.keymap_probe.cancel();
        self.browser_focused = false;
        self.ime = None;
        let _ = self.send(HostCommand::Input(BrowserInput::Focus(false)));
        let generation = self.surface_epoch;
        Task::future(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            Msg::TransitionDeadline(generation)
        })
    }
    pub(super) fn transition_timeout(&mut self, id: u64) -> Task<Msg> {
        if self
            .transition
            .as_ref()
            .is_some_and(|t| t.id == id && !t.animating())
        {
            if !self.visible() || self.resume_geometry.is_some() {
                return Task::future(async move {
                    tokio::time::sleep(Duration::from_secs(4)).await;
                    Msg::TransitionDeadline(id)
                });
            }
            let t = self.transition.take().unwrap();
            self.app.browser_panel = t.from;
            self.surface_epoch = self.surface_epoch.wrapping_add(1);
            return self.reconcile();
        }
        Task::none()
    }
}
