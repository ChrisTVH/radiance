//! Semantic Aquarelle Cymbidum colors for the Radiance interface.
//!
//! The palette does not require a local Sublime Text installation.

/// Eight-bit RGB channels without alpha.
pub type Rgb = [u8; 3];

const fn rgb(hex: u32) -> Rgb {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

pub const BACKGROUND: Rgb = rgb(0x1e181c);
pub const FOREGROUND: Rgb = rgb(0xe0e0e0);
pub const ACCENT: Rgb = rgb(0x8bb0c0);
pub const SELECTION: Rgb = rgb(0x5a4d56);
pub const SELECTION_BORDER: Rgb = rgb(0x8f84c4);
pub const MUTED: Rgb = rgb(0x9a9198);
pub const SUCCESS: Rgb = rgb(0x9fbe80);
pub const WARNING: Rgb = rgb(0xd6c18a);
pub const ERROR: Rgb = rgb(0xc97f78);
pub const HIGHLIGHT: Rgb = rgb(0x7fc0a9);
pub const SECONDARY_ACCENT: Rgb = rgb(0xc99bbf);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "browser", derive(serde::Serialize, serde::Deserialize))]
pub struct Colors {
    pub background: Rgb,
    pub panel: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub action: Rgb,
    pub bar: Rgb,
    pub selected: Rgb,
    pub selected_hover: Rgb,
    pub on_selected: Rgb,
    pub action_hover: Rgb,
    pub rule: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
    pub error: Rgb,
}

impl Colors {
    /// Blend every role with one shared amount so controls never lag the backdrop.
    pub fn blend(self, to: Self, amount: f32) -> Self {
        let mix = |from: Rgb, to: Rgb| {
            std::array::from_fn(|index| {
                let a = f32::from(from[index]);
                let b = f32::from(to[index]);
                (a + (b - a) * amount).round() as u8
            })
        };
        Self {
            background: mix(self.background, to.background),
            panel: mix(self.panel, to.panel),
            text: mix(self.text, to.text),
            muted: mix(self.muted, to.muted),
            action: mix(self.action, to.action),
            bar: mix(self.bar, to.bar),
            selected: mix(self.selected, to.selected),
            selected_hover: mix(self.selected_hover, to.selected_hover),
            on_selected: mix(self.on_selected, to.on_selected),
            action_hover: mix(self.action_hover, to.action_hover),
            rule: mix(self.rule, to.rule),
            success: mix(self.success, to.success),
            warning: mix(self.warning, to.warning),
            error: mix(self.error, to.error),
        }
    }
}

impl Appearance {
    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn colors(self) -> &'static Colors {
        match self {
            Self::Dark => &DARK,
            Self::Light => &LIGHT,
        }
    }
}

const DARK: Colors = Colors {
    background: BACKGROUND,
    panel: rgb(0x282127),
    text: FOREGROUND,
    muted: MUTED,
    action: ACCENT,
    bar: ACCENT,
    selected: ACCENT,
    selected_hover: rgb(0xe7ad88),
    on_selected: rgb(0x15151b),
    action_hover: rgb(0xe7ad88),
    rule: SELECTION,
    success: SUCCESS,
    warning: WARNING,
    error: ERROR,
};

const LIGHT: Colors = Colors {
    background: rgb(0xfcfafb),
    panel: rgb(0xf2edf0),
    text: rgb(0x41343e),
    muted: rgb(0x655762),
    action: rgb(0x295c73),
    bar: rgb(0x4fa0c4),
    selected: rgb(0x93c8e0),
    selected_hover: rgb(0xe7ad88),
    on_selected: rgb(0x172f3c),
    action_hover: rgb(0xa34420),
    rule: rgb(0xcfc3cb),
    success: rgb(0x426523),
    warning: rgb(0x735406),
    error: rgb(0x9a463d),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_palette_uses_the_requested_rgb_roles() {
        let dark = Appearance::Dark.colors();
        assert_eq!(dark.background, [0x1e, 0x18, 0x1c]);
        assert_eq!(dark.text, [0xe0, 0xe0, 0xe0]);
        for accent in [dark.action, dark.bar, dark.selected] {
            assert_eq!(accent, [0x8b, 0xb0, 0xc0]);
        }
    }

    #[test]
    fn interactive_text_remains_readable_in_both_palettes() {
        fn luminance(rgb: Rgb) -> f64 {
            let [r, g, b] = rgb.map(|value| {
                let channel = f64::from(value) / 255.0;
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = appearance.colors();
            for (foreground, background) in [
                (colors.text, colors.background),
                (colors.text, colors.panel),
                (colors.muted, colors.panel),
                (colors.action, colors.background),
                (colors.action, colors.panel),
                (colors.on_selected, colors.selected),
                (colors.on_selected, colors.selected_hover),
                (colors.action_hover, colors.background),
                (colors.action_hover, colors.panel),
            ] {
                let (a, b) = (luminance(foreground), luminance(background));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(
                    ratio >= 4.5,
                    "{appearance:?}: {foreground:?} on {background:?} = {ratio}"
                );
            }
        }
    }
}
