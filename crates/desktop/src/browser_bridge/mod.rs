//! Private, versioned presentation channel between Radiance and its browser process.
//! The child inherits its transport from the parent; frame bytes never touch disk.
mod chrome;
mod chrome_sequence;
mod codec;
mod dmabuf;
mod focus;
mod native_download;
mod source;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use chrome::MAX_SEED_NEXT;
pub use chrome::{
    CHROME_ADDRESS_LIMIT, CHROME_SNAPSHOT_BUDGET, CHROME_TAB_LIMIT, CHROME_TITLE_LIMIT,
    ChromeAction, ChromeActionRequest, ChromeBootstrap, ChromeSeed, ChromeSnapshot, ChromeTab,
};
pub use chrome_sequence::ChromeSequence;
pub use codec::{
    read_command, read_event, read_hello, read_socket_event, write_command, write_event,
    write_hello, write_socket_event,
};
pub use dmabuf::{
    DmabufCaps, DmabufFds, DmabufFrame, DmabufMeta, FrameTransport, FrameTransportOffer,
};
pub use focus::{FocusDirection, FocusTravel};
pub use native_download::{MAX_NATIVE_OFFERS, NativeDownloadGrant, NativeDownloadOffer};
pub use source::{SourceDocument, SourceQuery, SourceReply};
pub use types::{
    BrowserFrame, BrowserInput, BrowserOrigin, CHROME_NOTICE_LIMIT, Config, DirectDownloadIntent,
    DownloadOffer, FilterRegion, HostCommand, HostEvent, ImeInput, ImeSpec, SELECTION_TEXT_LIMIT,
    SelectionKind, SelectionPressInput, SelectionTicket, UploadFiles, WebProcessExit,
};
