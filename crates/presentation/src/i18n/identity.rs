//! Stable resource identifiers independent of localized display names.
use std::{error::Error, fmt, str::FromStr};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LanguageId(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageIdError;

impl fmt::Display for LanguageIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid language identifier")
    }
}
impl Error for LanguageIdError {}

impl LanguageId {
    pub fn english() -> Self {
        Self("en".into())
    }

    pub fn spanish() -> Self {
        Self("es".into())
    }

    /// Parse a safe portable filename stem, not a filename, path or display name.
    /// The system preference is a selection mode, not a resource identifier.
    pub fn parse(id: &str) -> Result<Self, LanguageIdError> {
        let valid_start = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if id == "system"
            || id.len() > 64
            || !id.as_bytes().first().is_some_and(valid_start)
            || !id
                .bytes()
                .all(|byte| valid_start(&byte) || matches!(byte, b'-' | b'_'))
        {
            return Err(LanguageIdError);
        }
        Ok(Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self.as_str(), "en" | "es")
    }
}

impl Default for LanguageId {
    fn default() -> Self {
        Self::english()
    }
}

impl fmt::Display for LanguageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LanguageId {
    type Err = LanguageIdError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl AsRef<str> for LanguageId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for LanguageId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for LanguageId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}
