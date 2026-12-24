//! Internationalization shared by application and browser presentation.
mod catalog;
mod formatting;
mod identity;
mod interpolation;
mod language;
mod resource;
#[cfg(test)]
mod tests;
mod units;
#[cfg(feature = "serde")]
mod wire;

pub use catalog::{Catalog, CatalogError, LocalizedText, PROFILE_COLOR_COUNT};
pub use identity::{LanguageId, LanguageIdError};
pub use interpolation::render;
pub use language::Language;
pub use resource::{LocaleFormat, LocaleResource, LocaleResourceError, MAX_LOCALE_BYTES};
pub use units::ByteUnits;
