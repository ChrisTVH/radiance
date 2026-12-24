//! Units used for byte presentation, independent of transfer state.

/// Presentation only; all transfer state remains measured in bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ByteUnits {
    #[default]
    Iec,
    Si,
}

impl ByteUnits {
    pub(super) fn scale(self) -> (u128, [&'static str; 7]) {
        match self {
            Self::Iec => (1024, ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]),
            Self::Si => (1000, ["B", "kB", "MB", "GB", "TB", "PB", "EB"]),
        }
    }
}
