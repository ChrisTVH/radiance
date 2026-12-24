//! Custom locale snapshots with stable IDs, display names and formats.
use super::{Catalog, CatalogError, LanguageId, catalog::validate_date_pattern};
use crate::metadata::{valid_name, valid_separator};
use std::{error::Error, fmt};

pub const MAX_LOCALE_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LocaleFormat {
    pub group_separator: char,
    pub decimal_separator: char,
    pub history_date_pattern: String,
}
impl LocaleFormat {
    pub fn english() -> Self {
        Self {
            group_separator: ',',
            decimal_separator: '.',
            history_date_pattern: "%y-%m-%d %H:%M".into(),
        }
    }
    pub fn spanish() -> Self {
        Self {
            group_separator: '.',
            decimal_separator: ',',
            history_date_pattern: "%d/%m/%y %H:%M".into(),
        }
    }
    fn validate(&self) -> Result<(), LocaleResourceError> {
        if !valid_separator(self.group_separator)
            || !valid_separator(self.decimal_separator)
            || self.group_separator == self.decimal_separator
        {
            return Err(LocaleResourceError::InvalidMetadata);
        }
        validate_date_pattern(&self.history_date_pattern).map_err(LocaleResourceError::Catalog)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct LocaleResource {
    pub id: LanguageId,
    pub name: String,
    pub formats: LocaleFormat,
    pub catalog: Catalog,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocaleResourceError {
    BuiltinId,
    TooLarge,
    InvalidToml,
    InvalidMetadata,
    Catalog(CatalogError),
}
impl fmt::Display for LocaleResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BuiltinId => f.write_str("built-in language cannot be replaced"),
            Self::TooLarge => f.write_str("language exceeds the size limit"),
            Self::InvalidToml => f.write_str("invalid locale TOML"),
            Self::InvalidMetadata => f.write_str("invalid locale metadata"),
            Self::Catalog(error) => error.fmt(f),
        }
    }
}
impl Error for LocaleResourceError {}

impl LocaleResource {
    pub fn parse_custom(id: LanguageId, source: &str) -> Result<Self, LocaleResourceError> {
        use LocaleResourceError as E;
        if id.is_builtin() {
            return Err(E::BuiltinId);
        }
        if source.len() > MAX_LOCALE_BYTES {
            return Err(E::TooLarge);
        }
        let mut table = toml::from_str::<toml::Table>(source).map_err(|_| E::InvalidToml)?;
        let mut name = id.as_str().to_owned();
        let mut formats = LocaleFormat::english();
        if let Some(meta) = table.remove("meta") {
            let toml::Value::Table(meta) = meta else {
                return Err(E::InvalidMetadata);
            };
            for (key, value) in meta {
                match (key.as_str(), value.as_str()) {
                    ("name", Some(value)) if valid_name(value) => name = value.to_owned(),
                    ("group_separator", Some(value)) => {
                        formats.group_separator = separator(value).ok_or(E::InvalidMetadata)?
                    }
                    ("decimal_separator", Some(value)) => {
                        formats.decimal_separator = separator(value).ok_or(E::InvalidMetadata)?
                    }
                    ("history_date_pattern", Some(value)) => {
                        formats.history_date_pattern = value.to_owned()
                    }
                    _ => return Err(E::InvalidMetadata),
                }
            }
        }
        formats.validate()?;
        let catalog = Catalog::overlay(&table).map_err(E::Catalog)?;
        Ok(Self {
            id,
            name,
            formats,
            catalog,
        })
    }
}
fn separator(value: &str) -> Option<char> {
    let mut chars = value.chars();
    let c = chars.next()?;
    (chars.next().is_none() && valid_separator(c)).then_some(c)
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for LocaleResource {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: LanguageId,
            name: String,
            formats: LocaleFormat,
            catalog: Catalog,
        }
        let wire = Wire::deserialize(deserializer)?;
        if wire.id.is_builtin() || !valid_name(&wire.name) {
            return Err(serde::de::Error::custom(
                LocaleResourceError::InvalidMetadata,
            ));
        }
        wire.formats.validate().map_err(serde::de::Error::custom)?;
        Ok(Self {
            id: wire.id,
            name: wire.name,
            formats: wire.formats,
            catalog: wire.catalog,
        })
    }
}
