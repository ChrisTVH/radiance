use radiance_desktop::theme::{Appearance, Colors};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(210);
const MAX_FRAME_STEP: Duration = Duration::from_millis(42);
const MAX_WALL_DURATION: Duration = Duration::from_millis(450);

#[derive(Clone, Copy, Debug)]
struct Animation {
    from: Colors,
    target: Appearance,
    started_at: Instant,
    sampled_at: Instant,
    elapsed: Duration,
}

pub struct AppearanceState {
    settled: Appearance,
    shown: Colors,
    animation: Option<Animation>,
}

impl Default for AppearanceState {
    fn default() -> Self {
        Self::new(Appearance::default())
    }
}

impl AppearanceState {
    pub fn new(settled: Appearance) -> Self {
        Self {
            settled,
            shown: *settled.colors(),
            animation: None,
        }
    }

    pub fn settled(&self) -> Appearance {
        self.settled
    }

    pub fn target(&self) -> Appearance {
        self.animation
            .map_or(self.settled, |animation| animation.target)
    }

    pub fn palette(&self) -> Colors {
        self.shown
    }

    pub fn animating(&self) -> bool {
        self.animation.is_some()
    }

    /// Transition from the actual displayed frame, without queuing another animation.
    pub fn set(&mut self, target: Appearance, now: Instant) {
        if target == self.target() {
            return;
        }
        if self.shown == *target.colors() {
            self.settled = target;
            self.animation = None;
        } else {
            self.animation = Some(Animation {
                from: self.shown,
                target,
                started_at: now,
                sampled_at: now,
                elapsed: Duration::ZERO,
            });
        }
    }

    pub fn advance(&mut self, now: Instant) {
        let Some(animation) = &mut self.animation else {
            return;
        };
        let Some(step) = now.checked_duration_since(animation.sampled_at) else {
            return;
        };
        animation.sampled_at = now;
        // Show an intermediate frame even under load, but do not leave the UI
        // half-themed indefinitely if the compositor delivers frames slowly.
        let visible_intermediate = animation.elapsed > Duration::ZERO;
        animation.elapsed += step.min(MAX_FRAME_STEP);
        if animation.elapsed >= DURATION
            || visible_intermediate && now.duration_since(animation.started_at) >= MAX_WALL_DURATION
        {
            self.settled = animation.target;
            self.shown = *self.settled.colors();
            self.animation = None;
        } else {
            let t = animation.elapsed.as_secs_f32() / DURATION.as_secs_f32();
            let eased = t * t * (3.0 - 2.0 * t);
            self.shown = animation.from.blend(*animation.target.colors(), eased);
        }
    }
}

#[cfg(test)]
impl AppearanceState {
    fn toggle(&mut self, now: Instant) {
        self.set(self.target().toggle(), now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_text_and_controls_move_together() {
        let start = Instant::now();
        let mut state = AppearanceState::default();
        state.toggle(start);
        for ms in [35, 70, 105] {
            state.advance(start + Duration::from_millis(ms));
        }
        assert_eq!(
            state.palette(),
            Appearance::Dark
                .colors()
                .blend(*Appearance::Light.colors(), 0.5)
        );
        assert_eq!(state.settled(), Appearance::Dark);
        for ms in [140, 175, 210] {
            state.advance(start + Duration::from_millis(ms));
        }
        assert_eq!(state.palette(), *Appearance::Light.colors());
        assert_eq!(state.settled(), Appearance::Light);
        assert!(!state.animating());
    }

    #[test]
    fn rapid_reversal_starts_at_the_visible_frame_and_ignores_old_ticks() {
        let start = Instant::now();
        let mut state = AppearanceState::default();
        state.toggle(start);
        state.advance(start + Duration::from_millis(64));
        for i in 0..31 {
            let now = start + Duration::from_millis(65 + i * 3);
            let previous_frame = state.palette();
            state.toggle(now);
            assert_eq!(state.palette(), previous_frame);
            state.advance(now - Duration::from_millis(1));
            assert_eq!(state.palette(), previous_frame);
            state.advance(now + Duration::from_millis(2));
        }
        for ms in [180, 220, 260, 300, 340, 380, 420] {
            state.advance(start + Duration::from_millis(ms));
        }
        assert_eq!(state.palette(), *Appearance::Dark.colors());
        assert_eq!(state.settled(), Appearance::Dark);
        assert!(!state.animating());
    }

    #[test]
    fn a_late_first_frame_does_not_skip_the_animation() {
        let now = Instant::now();
        let mut state = AppearanceState::default();
        state.toggle(now);
        state.advance(now + Duration::from_millis(400));
        assert_ne!(state.palette(), *Appearance::Dark.colors());
        assert_ne!(state.palette(), *Appearance::Light.colors());
        assert!(state.animating());
        state.advance(now + Duration::from_millis(900));
        assert_eq!(state.palette(), *Appearance::Light.colors());
        assert!(!state.animating());
    }

    #[test]
    fn switching_twice_without_a_frame_cancels_without_flashing() {
        let now = Instant::now();
        let mut state = AppearanceState::default();
        state.toggle(now);
        state.toggle(now);
        assert_eq!(state.palette(), *Appearance::Dark.colors());
        assert!(!state.animating());
    }
}
