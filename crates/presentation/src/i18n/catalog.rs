//! Compile-time checked built-in catalogs and validated owned translations.
use super::{Language, interpolation::placeholders};
use std::{borrow::Cow, fmt};

/// Number of translated profile color labels in the presentation schema.
pub const PROFILE_COLOR_COUNT: usize = 8;
pub type LocalizedText = Cow<'static, str>;
pub(super) const MAX_TEXT_BYTES: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    UnknownKey(String),
    InvalidValue(String),
    PlaceholderMismatch(String),
    InvalidDatePattern,
    IncompleteSnapshot,
}
impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey(key) => write!(f, "unknown translation key {key:?}"),
            Self::InvalidValue(key) => write!(f, "invalid translation value for {key:?}"),
            Self::PlaceholderMismatch(key) => {
                write!(f, "translation placeholders differ for {key:?}")
            }
            Self::InvalidDatePattern => f.write_str("invalid date pattern"),
            Self::IncompleteSnapshot => f.write_str("incomplete catalog snapshot"),
        }
    }
}
impl std::error::Error for CatalogError {}

include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));

impl Language {
    pub fn catalog(&self) -> &Catalog {
        match self {
            Self::English => &EN,
            Self::Spanish => &ES,
            Self::Custom(resource) => &resource.catalog,
        }
    }
}

impl Catalog {
    /// Validate the exact schema, using English for absent keys only.
    pub(crate) fn overlay(table: &toml::Table) -> Result<Self, CatalogError> {
        let catalog = Self::from_partial(table)?;
        validate_date_pattern(&catalog.date_pattern)?;
        Ok(catalog)
    }
}

fn validate_text(key: &str, value: &str, base: &str) -> Result<(), CatalogError> {
    if value.len() > MAX_TEXT_BYTES
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(CatalogError::InvalidValue(key.to_owned()));
    }
    if placeholders(value) != placeholders(base) {
        return Err(CatalogError::PlaceholderMismatch(key.to_owned()));
    }
    Ok(())
}

fn read_text(key: &str, value: &toml::Value, base: &str) -> Result<LocalizedText, CatalogError> {
    let value = value
        .as_str()
        .ok_or_else(|| CatalogError::InvalidValue(key.to_owned()))?;
    validate_text(key, value, base)?;
    Ok(Cow::Owned(value.to_owned()))
}

fn read_array<const N: usize>(
    key: &str,
    value: &toml::Value,
    base: &[LocalizedText; N],
) -> Result<[LocalizedText; N], CatalogError> {
    let values = value
        .as_array()
        .filter(|a| a.len() == N)
        .ok_or_else(|| CatalogError::InvalidValue(key.to_owned()))?;
    let mut translated = Vec::with_capacity(N);
    for (value, original) in values.iter().zip(base.iter()) {
        let value = value
            .as_str()
            .ok_or_else(|| CatalogError::InvalidValue(key.to_owned()))?;
        validate_text(key, value, original)?;
        translated.push(Cow::Owned(value.to_owned()));
    }
    translated
        .try_into()
        .map_err(|_| CatalogError::InvalidValue(key.to_owned()))
}

#[cfg(feature = "serde")]
#[derive(serde::Serialize)]
#[serde(untagged)]
enum WireValueRef<'a> {
    Text(&'a str),
    Array(&'a [LocalizedText]),
}

#[cfg(feature = "serde")]
impl serde::Serialize for Catalog {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(FIELDS.len()))?;
        for (key, value) in self.wire_fields() {
            map.serialize_entry(key, &value)?;
        }
        map.end()
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Catalog {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, Visitor};
        struct CatalogVisitor;
        impl<'de> Visitor<'de> for CatalogVisitor {
            type Value = Catalog;
            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a complete catalog of translated fields")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Catalog, A::Error> {
                let mut table = toml::Table::new();
                while let Some(key) = map.next_key::<String>()? {
                    let Ok(index) = FIELDS.binary_search_by_key(&key.as_str(), |(name, _)| *name)
                    else {
                        return Err(A::Error::custom(CatalogError::UnknownKey(key)));
                    };
                    if table.contains_key(&key) {
                        return Err(A::Error::custom("duplicate catalog field"));
                    }
                    let value = map.next_value_seed(super::wire::Field(FIELDS[index].1))?;
                    table.insert(key, value);
                }
                if table.len() != FIELDS.len() {
                    return Err(A::Error::custom(CatalogError::IncompleteSnapshot));
                }
                Catalog::overlay(&table).map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_map(CatalogVisitor)
    }
}

pub(super) fn validate_date_pattern(pattern: &str) -> Result<(), CatalogError> {
    if pattern.is_empty()
        || pattern.len() > 128
        || pattern.chars().any(char::is_control)
        // Chrono accepts parsing-only directives; a display pattern must also render.
        || chrono::DateTime::<chrono::Utc>::UNIX_EPOCH
            .format(pattern)
            .write_to(&mut String::new())
            .is_err()
    {
        return Err(CatalogError::InvalidDatePattern);
    }
    Ok(())
}
