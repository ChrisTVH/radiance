//! Aquarelle Cymbidum palette and generated built-in themes.
use super::{Colors, Rgb};

const fn rgb(hex: u32) -> Rgb {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

pub const BACKGROUND: Rgb = DARK.background;
pub const FOREGROUND: Rgb = DARK.text;
pub const ACCENT: Rgb = DARK.action;
pub const SELECTION: Rgb = DARK.rule;
pub const SELECTION_BORDER: Rgb = rgb(0x8f84c4);
pub const MUTED: Rgb = DARK.muted;
pub const SUCCESS: Rgb = DARK.success;
pub const WARNING: Rgb = DARK.warning;
pub const ERROR: Rgb = DARK.error;
pub const HIGHLIGHT: Rgb = rgb(0x7fc0a9);
pub const SECONDARY_ACCENT: Rgb = rgb(0xc99bbf);

include!(concat!(env!("OUT_DIR"), "/palettes.rs"));
