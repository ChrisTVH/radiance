//! Semantic color roles and interpolation.

/// Eight-bit RGB channels without alpha.
pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
