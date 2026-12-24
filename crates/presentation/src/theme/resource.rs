//! Validate custom theme resources before they reach either renderer.
use super::{Appearance, Colors, Rgb, ThemeId};
use crate::metadata::valid_name;
use std::{error::Error, fmt};

pub const MAX_THEME_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeResource {
    pub id: ThemeId,
    pub name: String,
    pub base: Appearance,
    pub colors: Colors,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeResourceError {
    BuiltinId,
    TooLarge,
    InvalidToml,
    InvalidMetadata,
    UnknownRole,
    InvalidColor,
}

impl fmt::Display for ThemeResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BuiltinId => "built-in theme cannot be replaced",
            Self::TooLarge => "theme exceeds the size limit",
            Self::InvalidToml => "invalid theme TOML",
            Self::InvalidMetadata => "invalid theme metadata",
            Self::UnknownRole => "unknown theme color role",
            Self::InvalidColor => "invalid theme RGB color",
        })
    }
}
impl Error for ThemeResourceError {}

impl ThemeResource {
    pub fn builtin(base: Appearance) -> Self {
        let id = match base {
            Appearance::Dark => ThemeId::dark(),
            Appearance::Light => ThemeId::light(),
        };
        Self {
            name: id.as_str().to_owned(),
            id,
            base,
            colors: *base.colors(),
        }
    }

    pub fn parse_custom(id: ThemeId, source: &str) -> Result<Self, ThemeResourceError> {
        Self::parse_custom_with_base(id, source, Appearance::Dark)
    }

    /// Roles are flat keys like the built-in themes. Optional metadata
    /// controls the display name and takes precedence over the caller's base.
    /// Older files without a declared base infer it from their background;
    /// a partial file without a background uses the caller's base instead.
    pub fn parse_custom_with_base(
        id: ThemeId,
        source: &str,
        fallback: Appearance,
    ) -> Result<Self, ThemeResourceError> {
        use ThemeResourceError as E;
        if id.is_builtin() {
            return Err(E::BuiltinId);
        }
        if source.len() > MAX_THEME_BYTES {
            return Err(E::TooLarge);
        }
        let mut roles = toml::from_str::<toml::Table>(source).map_err(|_| E::InvalidToml)?;
        let mut name = id.as_str().to_owned();
        let mut declared_base = None;
        if let Some(meta) = roles.remove("meta") {
            let toml::Value::Table(meta) = meta else {
                return Err(E::InvalidMetadata);
            };
            for (key, value) in meta {
                match (key.as_str(), value.as_str()) {
                    ("name", Some(value)) if valid_name(value) => name = value.to_owned(),
                    ("base", Some("dark")) => declared_base = Some(Appearance::Dark),
                    ("base", Some("light")) => declared_base = Some(Appearance::Light),
                    _ => return Err(E::InvalidMetadata),
                }
            }
        }
        let base = match declared_base {
            Some(base) => base,
            None => match roles.get("background") {
                Some(value) => {
                    infer_base(value.as_str().and_then(parse_rgb).ok_or(E::InvalidColor)?)
                }
                None => fallback,
            },
        };
        let mut colors = *base.colors();
        for (role, value) in roles {
            let destination = match role.as_str() {
                "background" => &mut colors.background,
                "panel" => &mut colors.panel,
                "text" => &mut colors.text,
                "muted" => &mut colors.muted,
                "action" => &mut colors.action,
                "bar" => &mut colors.bar,
                "selected" => &mut colors.selected,
                "selected_hover" => &mut colors.selected_hover,
                "on_selected" => &mut colors.on_selected,
                "action_hover" => &mut colors.action_hover,
                "rule" => &mut colors.rule,
                "success" => &mut colors.success,
                "warning" => &mut colors.warning,
                "error" => &mut colors.error,
                _ => return Err(E::UnknownRole),
            };
            *destination = value.as_str().and_then(parse_rgb).ok_or(E::InvalidColor)?;
        }
        Ok(Self {
            id,
            name,
            base,
            colors,
        })
    }
}

fn parse_rgb(value: &str) -> Option<Rgb> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(hex, 16).ok()?;
    Some([(number >> 16) as u8, (number >> 8) as u8, number as u8])
}

fn infer_base(background: Rgb) -> Appearance {
    // Compute the sRGB relative luminance used by WCAG contrast ratios.
    // At L = sqrt(0.0525) - 0.05 (~0.179), black and white have equal
    // contrast against the background. Choose the base on that boundary so
    // inherited foreground roles are suited to the background.
    let [r, g, b] = background.map(|value| {
        let channel = f64::from(value) / 255.;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if luminance >= 0.0525_f64.sqrt() - 0.05 {
        Appearance::Light
    } else {
        Appearance::Dark
    }
}
