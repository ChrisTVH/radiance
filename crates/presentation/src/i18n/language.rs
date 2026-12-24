//! Built-in languages, custom snapshots and locale resolution.
use super::{LanguageId, LocaleResource};
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Language {
    English,
    Spanish,
    Custom(Arc<LocaleResource>),
}

impl Language {
    pub fn custom(resource: LocaleResource) -> Self {
        Self::Custom(Arc::new(resource))
    }
    pub fn id(&self) -> LanguageId {
        match self {
            Self::English => LanguageId::english(),
            Self::Spanish => LanguageId::spanish(),
            Self::Custom(resource) => resource.id.clone(),
        }
    }
    pub fn display_name(&self) -> &str {
        match self {
            Self::English => "English",
            Self::Spanish => "Español",
            Self::Custom(resource) => &resource.name,
        }
    }

    pub fn system() -> Self {
        #[cfg(target_os = "linux")]
        {
            radiance_platform::locale::system_locale()
                .map_or(Self::English, |locale| Self::from_locale(&locale))
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::English
        }
    }

    pub fn from_locale(locale: &str) -> Self {
        match locale.split(['_', '-', '.', '@']).next() {
            Some(code) if code.eq_ignore_ascii_case("es") => Self::Spanish,
            _ => Self::English,
        }
    }

    pub fn switch(&self) -> Self {
        match self {
            Self::English => Self::Spanish,
            Self::Spanish | Self::Custom(_) => Self::English,
        }
    }
}

// Keep the original built-in enum wire shape. Serialize the immutable custom
// snapshot explicitly so presentation does not change serde's workspace-wide
// reference-counted-pointer feature set.
#[cfg(feature = "serde")]
impl serde::Serialize for Language {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        enum Wire<'a> {
            English,
            Spanish,
            Custom(&'a LocaleResource),
        }
        let wire = match self {
            Self::English => Wire::English,
            Self::Spanish => Wire::Spanish,
            Self::Custom(resource) => Wire::Custom(resource),
        };
        serde::Serialize::serialize(&wire, serializer)
    }
}
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Language {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        enum Wire {
            English,
            Spanish,
            Custom(Box<LocaleResource>),
        }
        Ok(
            match <Wire as serde::Deserialize>::deserialize(deserializer)? {
                Wire::English => Self::English,
                Wire::Spanish => Self::Spanish,
                Wire::Custom(resource) => Self::custom(*resource),
            },
        )
    }
}
