//! Private, versioned presentation channel between Radiance and its browser process.
//! The child inherits its transport from the parent; frame bytes never touch disk.
mod codec;
#[cfg(test)]
mod tests;
mod types;

pub use codec::{read_command, read_event, read_hello, write_command, write_event, write_hello};
pub use types::{
    BrowserFrame, BrowserInput, BrowserOrigin, Config, DirectDownloadIntent, DownloadOffer,
    FilterRegion, HostCommand, HostEvent, ImeInput, ImeSpec, SELECTION_TEXT_LIMIT, SelectionKind,
    SelectionPressInput, SelectionTicket, UploadFiles,
};
