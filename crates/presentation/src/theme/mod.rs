//! Semantic appearance shared across application renderers.
mod appearance;
mod colors;
mod identity;
mod palette;
mod resource;
#[cfg(test)]
mod tests;

pub use appearance::Appearance;
pub use colors::{Colors, Rgb};
pub use identity::{ThemeId, ThemeIdError};
pub use palette::{
    ACCENT, BACKGROUND, ERROR, FOREGROUND, HIGHLIGHT, MUTED, SECONDARY_ACCENT, SELECTION,
    SELECTION_BORDER, SUCCESS, WARNING,
};
pub use resource::{MAX_THEME_BYTES, ThemeResource, ThemeResourceError};
