use iced::{Theme, theme::Palette};
use radiance_desktop::theme::{Appearance, Colors, ThemeResource};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(210);
const MAX_FRAME_STEP: Duration = Duration::from_millis(42);
const MAX_WALL_DURATION: Duration = Duration::from_millis(450);

#[derive(Clone, Copy, Debug)]
struct Animation {
    from: Colors,
    started_at: Instant,
    sampled_at: Instant,
    elapsed: Duration,
}

pub struct AppearanceState {
    settled: Appearance,
    resource: ThemeResource,
    shown: Colors,
    iced_theme: Theme,
    animation: Option<Animation>,
}

impl Default for AppearanceState {
    fn default() -> Self {
        Self::new(Appearance::default())
    }
}

impl AppearanceState {
    pub fn new(settled: Appearance) -> Self {
        Self::from_resource(ThemeResource::builtin(settled))
    }

    pub fn from_resource(resource: ThemeResource) -> Self {
        let settled = resource.base;
        let shown = resource.colors;
        Self {
            settled,
            resource,
            shown,
            iced_theme: make_iced_theme(settled, iced_palette(shown)),
            animation: None,
        }
    }

    pub fn iced_theme(&self) -> Theme {
        self.iced_theme.clone()
    }

    fn sync_iced_theme(&mut self) {
        let palette = iced_palette(self.shown);
        if self.iced_theme.palette() != palette
            || self.iced_theme.extended_palette().is_dark != (self.settled == Appearance::Dark)
        {
            self.iced_theme = make_iced_theme(self.settled, palette);
        }
    }

    #[cfg(test)]
    pub fn target(&self) -> Appearance {
        self.resource.base
    }

    /// The selected resource, including its stable identity and final palette,
    /// even while the visible palette is between two frames.
    #[cfg(test)]
    pub fn resource(&self) -> &ThemeResource {
        &self.resource
    }

    pub fn palette(&self) -> Colors {
        self.shown
    }

    pub fn animating(&self) -> bool {
        self.animation.is_some()
    }

    /// Transition from the actual displayed frame, without queuing another animation.
    #[cfg(test)]
    pub fn set(&mut self, target: Appearance, now: Instant) {
        self.set_resource(ThemeResource::builtin(target), now);
    }

    pub fn set_resource(&mut self, target: ThemeResource, now: Instant) {
        if target == self.resource {
            return;
        }
        let palette_changed = target.colors != self.resource.colors;
        self.resource = target;
        if self.shown == self.resource.colors {
            self.settled = self.resource.base;
            self.animation = None;
            self.sync_iced_theme();
        } else if palette_changed {
            self.animation = Some(Animation {
                from: self.shown,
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
            self.settled = self.resource.base;
            self.shown = self.resource.colors;
            self.animation = None;
        } else {
            let t = animation.elapsed.as_secs_f32() / DURATION.as_secs_f32();
            let eased = t * t * (3.0 - 2.0 * t);
            self.shown = animation.from.blend(self.resource.colors, eased);
        }
        self.sync_iced_theme();
    }
}

fn iced_palette(colors: Colors) -> Palette {
    Palette {
        background: crate::color(colors.background),
        text: crate::color(colors.text),
        primary: crate::color(colors.bar),
        success: crate::color(colors.success),
        warning: crate::color(colors.warning),
        danger: crate::color(colors.error),
    }
}

fn make_iced_theme(settled: Appearance, palette: Palette) -> Theme {
    let name = match settled {
        Appearance::Dark => "Aquarelle Cymbidum",
        Appearance::Light => "Aquarelle Cymbidum Light",
    };
    Theme::custom_with_fn(name, palette, |palette| {
        let mut extended = iced::theme::palette::Extended::generate(palette);
        extended.is_dark = settled == Appearance::Dark;
        extended
    })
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

    fn shares_iced_theme(first: &Theme, second: &Theme) -> bool {
        match (first, second) {
            (Theme::Custom(first), Theme::Custom(second)) => std::sync::Arc::ptr_eq(first, second),
            _ => panic!("Radiance must use a custom Iced theme"),
        }
    }

    #[test]
    fn unchanged_theme_reuses_the_iced_palette() {
        let start = Instant::now();
        let mut state = AppearanceState::default();
        let initial = state.iced_theme();
        state.advance(start);
        state.toggle(start);
        state.advance(start + Duration::from_millis(1));
        assert_eq!(initial.palette(), iced_palette(state.palette()));
        assert!(shares_iced_theme(&initial, &state.iced_theme()));

        state.advance(start + Duration::from_millis(40));
        let intermediate = state.iced_theme();
        assert!(!shares_iced_theme(&initial, &intermediate));
        assert!(intermediate.extended_palette().is_dark);
        assert_eq!(intermediate.palette(), iced_palette(state.palette()));
        state.advance(start + Duration::from_millis(40));
        assert!(shares_iced_theme(&intermediate, &state.iced_theme()));

        for ms in [80, 120, 160, 200, 240] {
            state.advance(start + Duration::from_millis(ms));
        }
        assert!(!state.animating());
        let settled = state.iced_theme();
        assert!(!settled.extended_palette().is_dark);
        assert_eq!(settled.palette(), iced_palette(*Appearance::Light.colors()));
        state.advance(start + Duration::from_secs(1));
        assert!(shares_iced_theme(&settled, &state.iced_theme()));
    }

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
        assert_eq!(state.settled, Appearance::Dark);
        for ms in [140, 175, 210] {
            state.advance(start + Duration::from_millis(ms));
        }
        assert_eq!(state.palette(), *Appearance::Light.colors());
        assert_eq!(state.settled, Appearance::Light);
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
        assert_eq!(state.settled, Appearance::Dark);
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

    #[test]
    fn reloading_changed_colors_for_the_same_id_blends_from_the_visible_frame() {
        use radiance_desktop::theme::ThemeId;
        let start = Instant::now();
        let id = ThemeId::parse("ocean").unwrap();
        let resource = |source| ThemeResource::parse_custom(id.clone(), source).unwrap();
        let original = resource(r##"background = "#101820""##);
        let next = resource(r##"background = "#405060""##);
        let last = resource(r##"background = "#8090a0""##);
        let mut state = AppearanceState::from_resource(original.clone());
        assert_eq!(state.palette(), original.colors);
        state.set_resource(next.clone(), start);
        assert_eq!(state.resource(), &next);
        assert_eq!(state.palette(), original.colors);
        state.advance(start + Duration::from_millis(40));
        let displayed = state.palette();
        assert_ne!(displayed, original.colors);
        assert_ne!(displayed, next.colors);
        state.set_resource(last.clone(), start + Duration::from_millis(42));
        assert_eq!(state.resource(), &last);
        assert_eq!(state.palette(), displayed);
        state.advance(start + Duration::from_millis(80));
        assert_ne!(state.palette(), displayed);
        let frame = state.palette();
        state.set_resource(last.clone(), start + Duration::from_millis(80));
        assert_eq!(state.palette(), frame);
        for ms in [120, 160, 200, 240, 280] {
            state.advance(start + Duration::from_millis(ms));
        }
        assert_eq!(state.palette(), last.colors);
        assert!(!state.animating());
    }

    #[test]
    fn metadata_sets_the_base_and_name_changes_do_not_restart_an_animation() {
        use radiance_desktop::theme::ThemeId;
        let now = Instant::now();
        let id = ThemeId::parse("twilight").unwrap();
        let light = ThemeResource::parse_custom(
            id,
            r##"background = "#101010"
[meta]
name = "Twilight"
base = "light"
"##,
        )
        .unwrap();
        let mut state = AppearanceState::from_resource(light.clone());
        // Explicit metadata, not the darkness of a particular RGB role.
        assert_eq!(state.target(), Appearance::Light);
        assert!(!state.iced_theme().extended_palette().is_dark);
        let dark = ThemeResource::builtin(Appearance::Dark);
        state.set_resource(dark, now);
        for ms in [35, 70, 105] {
            state.advance(now + Duration::from_millis(ms));
        }
        let displayed = state.palette();
        let mut renamed = state.resource().clone();
        renamed.name = "Updated label".into();
        state.set_resource(renamed.clone(), now + Duration::from_millis(105));
        assert_eq!(state.resource(), &renamed);
        assert_eq!(state.palette(), displayed);
        for ms in [140, 175, 210] {
            state.advance(now + Duration::from_millis(ms));
        }
        assert!(!state.animating());
        assert!(state.iced_theme().extended_palette().is_dark);
        assert_eq!(state.palette(), renamed.colors);
    }

    #[test]
    fn builtin_wrapper_replaces_a_custom_resource_with_the_same_base() {
        use radiance_desktop::theme::ThemeId;
        let custom = ThemeResource::parse_custom(ThemeId::parse("ocean").unwrap(), "").unwrap();
        let mut state = AppearanceState::from_resource(custom);
        state.set(Appearance::Dark, Instant::now());
        assert!(state.resource().id.is_builtin());
        assert!(!state.animating());
    }
}
