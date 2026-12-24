//! Stable resource identifiers independent of localized display names.
use std::{error::Error, fmt, str::FromStr};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThemeId(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeIdError;

impl fmt::Display for ThemeIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid theme identifier")
    }
}
impl Error for ThemeIdError {}

impl ThemeId {
    pub fn dark() -> Self {
        Self("dark".into())
    }

    pub fn light() -> Self {
        Self("light".into())
    }

    /// Parse a safe portable filename stem, not a filename, path or display name.
    /// The system preference is a selection mode, not a resource identifier.
    pub fn parse(id: &str) -> Result<Self, ThemeIdError> {
        let valid_start = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if id == "system"
            || id.len() > 64
            || !id.as_bytes().first().is_some_and(valid_start)
            || !id
                .bytes()
                .all(|byte| valid_start(&byte) || matches!(byte, b'-' | b'_'))
        {
            return Err(ThemeIdError);
        }
        Ok(Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self.as_str(), "dark" | "light")
    }
}

impl Default for ThemeId {
    fn default() -> Self {
        Self::dark()
    }
}

impl fmt::Display for ThemeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ThemeId {
    type Err = ThemeIdError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl AsRef<str> for ThemeId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ThemeId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ThemeId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}
