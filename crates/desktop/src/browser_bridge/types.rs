//! Bounded presentation data shared by the persistent desktop and browser child.
use super::{
    ChromeActionRequest, ChromeBootstrap, ChromeSnapshot, NativeDownloadGrant, NativeDownloadOffer,
};
use crate::{
    i18n::{ByteUnits, Language},
    theme::Colors,
};
use radiance_browser::{ProfileCatalog, ProfileMode, SearchEngine, ShortcutAction};
use serde::{Deserialize, Serialize};

/// Regional content-blocking subscriptions, independent of presentation language.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum FilterRegion {
    #[default]
    English,
    Spanish,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The parent owns the chrome; the native host presents page content only.
    #[serde(default)]
    pub external_chrome: bool,
    pub language: Language,
    #[serde(default)]
    pub filter_region: FilterRegion,
    #[serde(default)]
    pub search_engine: SearchEngine,
    #[serde(default)]
    pub units: ByteUnits,
    pub colors: Colors,
    /// Native Unix path bytes (not necessarily UTF-8).
    pub profile_root: Option<Vec<u8>>,
    /// The catalog authorizes new browser sessions. False preserves existing views only.
    /// An explicitly isolated temporary host has an empty catalog and no profile root.
    pub catalog_available: bool,
    pub profiles: ProfileCatalog,
    pub enabled: bool,
    pub memory_saver_secs: Option<u64>,
    pub expanded: bool,
    pub blocked: bool,
    pub visible: bool,
    pub text_scale: f32,
    /// Initial browser pane size in logical units.
    pub size: [u32; 2],
}

#[derive(Serialize, Deserialize)]
pub struct BrowserFrame {
    pub generation: u64,
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    /// RGBA8, tightly packed; transported as raw bytes after the JSON header.
    #[serde(skip)]
    pub rgba: Vec<u8>,
}

/// Pane-local input-method state; password fields never expose surrounding text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImeSpec {
    pub cursor: [i32; 4],
    pub secure: bool,
    pub generation: u64,
    /// Separate one-time field authority; private popups do not grant imports.
    pub clipboard_scope: Option<u64>,
}
impl ImeSpec {
    /// Selection authority is restricted to an explicitly reported, nonsecure field.
    pub fn selection_scope(&self) -> Option<u64> {
        self.clipboard_scope
            .filter(|scope| *scope != 0 && !self.secure && self.generation != 0)
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum ImeInput {
    Batch {
        authority: [u64; 3],
        preedit: String,
        selection: Option<(usize, usize)>,
        commit: Option<String>,
    },
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Closed,
}

/// Independent selection targets on the disposable Wayland seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionKind {
    Standard,
    Primary,
}

/// A private-host offer bound to a single parent gesture and reported clipboard scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionTicket {
    pub nonce: u64,
    pub scope: u64,
    pub kind: SelectionKind,
}
impl SelectionTicket {
    pub fn valid(self) -> bool {
        self.nonce != 0 && self.scope != 0
    }
}

/// The original input is dispatched once, not replayed after reading text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionPressInput {
    RawKey {
        code: u32,
        identity: [u64; 3],
        sequence: u64,
        masks: [u32; 4],
    },
    MiddleButton {
        supersedes: Option<u64>,
    },
}
impl SelectionPressInput {
    pub fn matches_kind(&self, kind: SelectionKind) -> bool {
        match (self, kind) {
            (
                Self::RawKey {
                    code,
                    identity,
                    sequence,
                    ..
                },
                SelectionKind::Standard,
            ) => *code < 768 && *sequence != 0 && !identity.contains(&0),
            (Self::MiddleButton { supersedes }, SelectionKind::Primary) => *supersedes != Some(0),
            _ => false,
        }
    }
}
impl std::fmt::Debug for SelectionPressInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SelectionPressInput([redacted])")
    }
}
pub const SELECTION_TEXT_LIMIT: usize = 256 * 1024;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum BrowserInput {
    Pointer(Option<[f32; 2]>),
    /// GDK button numbering.
    Button {
        button: u16,
        pressed: bool,
    },
    Scroll {
        x: f32,
        y: f32,
        lines: bool,
    },
    /// Linux evdev keycode, not an XKB keycode.
    Key {
        code: u32,
        pressed: bool,
    },
    /// Install authoritative map and masks before permitting input for this grant.
    InstallRawKeymap {
        token: u64,
        identity: [u64; 3],
        sequence: u64,
        map: String,
        masks: [u32; 4],
        repeat: [i32; 2],
    },
    /// Independent authoritative state update (including while a key repeats).
    RawKeyboardState {
        identity: [u64; 3],
        sequence: u64,
        masks: [u32; 4],
        repeat: [i32; 2],
    },
    /// Physical key with its causal, pre-transition mask; no master synthesis.
    RawKey {
        code: u32,
        pressed: bool,
        identity: [u64; 3],
        sequence: u64,
        masks: [u32; 4],
    },
    RawKeyboardRevoked,
    Focus(bool),
    Clipboard(String),
    /// Metadata-only grant and actual physical input, indivisible on the wire.
    SelectionPress {
        nonce: u64,
        scope: u64,
        kind: SelectionKind,
        input: SelectionPressInput,
    },
    /// Text only after native demand; None closes the private receipt.
    SelectionReply {
        ticket: SelectionTicket,
        text: Option<String>,
    },
    SelectionCancel {
        nonce: u64,
    },
    /// The real desktop keymap, obtained without modifying its state.
    Keymap(String),
    InstallKeymap {
        token: u64,
        map: String,
    },
    Ime {
        generation: u64,
        input: ImeInput,
    },
}

/// Landing page and original browsing identity; no request credentials.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserOrigin {
    pub page: String,
    pub suggested: String,
    pub profile_id: Option<u64>,
    pub profile_mode: ProfileMode,
}
impl BrowserOrigin {
    pub fn valid(&self) -> bool {
        self.page.len() <= 8192
            && radiance_http::server_key(&self.page).is_some()
            && !self.page.contains('#')
            && !self.suggested.is_empty()
            && self.suggested.len() <= 180
            && !self.suggested.chars().any(|c| {
                c.is_control()
                    || matches!(c, '/' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            && (self.profile_id.is_some() || self.profile_mode == ProfileMode::Ephemeral)
    }
}
impl std::fmt::Debug for BrowserOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BrowserOrigin([redacted])")
    }
}

/// The observed URL and bounded request context; credentials are never persisted or logged.
#[derive(Clone, Serialize, Deserialize)]
pub struct DownloadOffer {
    pub url: String,
    pub suggested: String,
    pub origin: Option<BrowserOrigin>,
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub cookie: Option<String>,
}
impl DownloadOffer {
    pub fn context(&self) -> Option<radiance_http::BrowserRequestContext> {
        if self.origin.as_ref().is_some_and(|o| !o.valid())
            || self.suggested.len() > 1024
            || self.url.len() > 64 * 1024
            || self.user_agent.as_ref().is_some_and(|v| v.len() > 512)
            || self.referer.as_ref().is_some_and(|v| v.len() > 64 * 1024)
            || self.cookie.as_ref().is_some_and(|v| v.len() > 16 * 1024)
        {
            return None;
        }
        radiance_http::BrowserRequestContext::new(
            &self.url,
            self.user_agent.as_deref(),
            self.referer.as_deref(),
            self.cookie.as_deref(),
        )
    }
    pub fn byte_cost(&self) -> usize {
        self.url.len()
            + self.suggested.len()
            + self
                .origin
                .as_ref()
                .map_or(0, |o| o.page.len() + o.suggested.len() + 32)
            + self.user_agent.as_ref().map_or(0, String::len)
            + self.referer.as_ref().map_or(0, String::len)
            + self.cookie.as_ref().map_or(0, String::len)
    }
}
impl std::fmt::Debug for DownloadOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DownloadOffer([redacted])")
    }
}

/// An explicitly selected link for the independent HTTP download form.
/// The native browser has not initiated any request as part of this action.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectDownloadIntent {
    /// Monotonic once per native host, never reused after form dismissal.
    pub serial: u64,
    pub url: String,
}

impl DirectDownloadIntent {
    pub fn valid(&self) -> bool {
        self.serial != 0
            && !self.url.contains('#')
            && !self.url.chars().any(char::is_whitespace)
            && radiance_http::server_key(&self.url).is_some()
            && radiance_http::suggested_filename(&self.url).is_ok()
    }

    pub fn byte_cost(&self) -> usize {
        self.url.len() + std::mem::size_of::<u64>()
    }
}

impl std::fmt::Debug for DirectDownloadIntent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectDownloadIntent([redacted])")
    }
}

pub use crate::upload::UploadFiles;

#[derive(Debug, Serialize, Deserialize)]
pub enum HostCommand {
    FocusTraversal(super::FocusTravel),
    FocusEnter(super::FocusTravel),
    SourcePolicy(bool),
    SourceQuery(super::source::SourceQuery),
    ChromeBootstrap(ChromeBootstrap),
    ChromeAction(ChromeActionRequest),
    NativeDownloadPolicy(bool),
    NativeDownloadGrant(NativeDownloadGrant),
    NativeDownloadCancel(u64),
    Configure(Box<Config>),
    Viewport {
        size: [u32; 2],
        scale: f32,
        history_search: Option<(i32, bool)>,
    },
    FrameTransport(super::FrameTransportOffer),
    FrameGeneration(u64),
    FramePaintGeneration(u64),
    FrameRelease {
        generation: u64,
        seq: u64,
    },
    /// Consumer may have submitted access without a positive completion.
    /// Retire the exact GPU slot permanently; never treat this as reusable.
    AbandonGpuFrame {
        generation: u64,
        seq: u64,
    },
    Input(BrowserInput),
    Shortcut(ShortcutAction),
    PageZoom {
        tab: u64,
        action: ShortcutAction,
    },
    UploadResult {
        id: u64,
        files: UploadFiles,
    },
    OpenReplacement(BrowserOrigin),
    /// Parent-integrated replacement navigation shares the chrome receipt sequence.
    ChromeReplacement {
        serial: u64,
        origin: BrowserOrigin,
    },
    Present,
    Conceal,
    Retire,
    Stop,
}

/// Bound application-owned notices independently of page and clipboard data.
pub const CHROME_NOTICE_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebProcessExit {
    Crash,
    MemoryLimit,
    Requested,
    Other,
}

#[derive(Serialize, Deserialize)]
pub enum HostEvent {
    FocusExited(super::FocusTravel),
    SourceInvalidated(u64),
    SourceReply(super::source::SourceReply),
    ChromeState(ChromeSnapshot),
    ChromeNotice(Option<String>),
    WebProcessTerminated {
        tab: u64,
        reason: WebProcessExit,
    },
    RendererFailed,
    InventoryUnavailable,
    /// A replacement did not enter navigation; receipt follows in ChromeState.
    ChromeReplacementRejected {
        serial: u64,
    },
    ChromeFocusAddress,
    Ready,
    BrowserFrame(BrowserFrame),
    BrowserDmabufFrame(super::DmabufFrame),
    FrameTransportReady(super::FrameTransportOffer),
    FrameTransportLost {
        request: u64,
    },
    BrowserCursor(String),
    KeymapReady {
        token: u64,
        success: bool,
    },
    BrowserIme(Option<ImeSpec>),
    BrowserClipboard(String),
    PrimaryOwner {
        revision: u64,
    },
    SelectionDemand(SelectionTicket),
    SelectionFinished {
        nonce: u64,
    },
    DownloadOffer(DownloadOffer),
    NativeDownloadOffer(NativeDownloadOffer),
    NativeDownloadProgress {
        ticket: u64,
        received: u64,
    },
    NativeDownloadFinished {
        ticket: u64,
        success: bool,
    },
    DirectDownloadIntent(DirectDownloadIntent),
    ChooseUpload {
        id: u64,
        multiple: bool,
    },
    CancelUpload(u64),
    Hide,
    LastTabClosed,
    ExpandToggle,
    Close,
    Quit,
    Retired,
    Drained,
    Failed(String),
    ManageProfiles,
}

// Private pixels, clipboard and composition contents do not appear in diagnostics.
impl std::fmt::Debug for BrowserFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserFrame")
            .field("generation", &self.generation)
            .field("seq", &self.seq)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}
impl std::fmt::Debug for ImeInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Batch { .. } => "ImeInput::Batch([redacted])",
            Self::Preedit(..) => "ImeInput::Preedit([redacted])",
            Self::Commit(..) => "ImeInput::Commit([redacted])",
            Self::Closed => "ImeInput::Closed",
        })
    }
}
impl std::fmt::Debug for BrowserInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pointer(p) => f.debug_tuple("Pointer").field(p).finish(),
            Self::Button { button, pressed } => f
                .debug_struct("Button")
                .field("button", button)
                .field("pressed", pressed)
                .finish(),
            Self::Scroll { x, y, lines } => f
                .debug_struct("Scroll")
                .field("x", x)
                .field("y", y)
                .field("lines", lines)
                .finish(),
            Self::Key { code, pressed } => f
                .debug_struct("Key")
                .field("code", code)
                .field("pressed", pressed)
                .finish(),
            Self::InstallRawKeymap { .. } => f.write_str("InstallRawKeymap([redacted])"),
            Self::RawKeyboardState { .. } => f.write_str("RawKeyboardState([redacted])"),
            Self::RawKeyboardRevoked => f.write_str("RawKeyboardRevoked"),
            Self::RawKey { .. } => f.write_str("RawKey([redacted])"),
            Self::Focus(active) => f.debug_tuple("Focus").field(active).finish(),
            Self::Clipboard(_) => f.write_str("Clipboard([redacted])"),
            Self::SelectionPress { .. } => f.write_str("SelectionPress([redacted])"),
            Self::SelectionReply { .. } => f.write_str("SelectionReply([redacted])"),
            Self::SelectionCancel { .. } => f.write_str("SelectionCancel"),
            Self::Keymap(_) => f.write_str("Keymap([redacted])"),
            Self::InstallKeymap { token, .. } => {
                f.debug_tuple("InstallKeymap").field(token).finish()
            }
            Self::Ime { generation, input } => f
                .debug_struct("Ime")
                .field("generation", generation)
                .field("input", input)
                .finish(),
        }
    }
}

impl std::fmt::Debug for HostEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No arbitrary child-supplied text, pixels or clipboard data in diagnostics.
        f.write_str(match self {
            Self::FocusExited(_) => "FocusExited",
            Self::SourceInvalidated(_) => "SourceInvalidated",
            Self::SourceReply(_) => "SourceReply([private])",
            Self::ChromeState(state) => return state.fmt(f),
            Self::ChromeNotice(_) => "ChromeNotice",
            Self::WebProcessTerminated { .. } => "WebProcessTerminated",
            Self::InventoryUnavailable => "InventoryUnavailable",
            Self::RendererFailed => "RendererFailed",
            Self::ChromeReplacementRejected { .. } => "ChromeReplacementRejected",
            Self::ChromeFocusAddress => "ChromeFocusAddress",
            Self::Ready => "Ready",
            Self::BrowserFrame(frame) => return frame.fmt(f),
            Self::BrowserDmabufFrame(_) => "BrowserDmabufFrame",
            Self::FrameTransportReady(_) => "FrameTransportReady",
            Self::FrameTransportLost { .. } => "FrameTransportLost",
            Self::BrowserCursor(_) => "BrowserCursor",
            Self::KeymapReady { token, success } => {
                return f
                    .debug_tuple("KeymapReady")
                    .field(token)
                    .field(success)
                    .finish();
            }
            Self::BrowserIme(spec) => return f.debug_tuple("BrowserIme").field(spec).finish(),
            Self::BrowserClipboard(_) => "BrowserClipboard([redacted])",
            Self::PrimaryOwner { .. } => "PrimaryOwner",
            Self::SelectionDemand(_) => "SelectionDemand",
            Self::SelectionFinished { .. } => "SelectionFinished",
            Self::DownloadOffer(offer) => return offer.fmt(f),
            Self::NativeDownloadOffer(offer) => return offer.fmt(f),
            Self::NativeDownloadProgress { .. } => "NativeDownloadProgress",
            Self::NativeDownloadFinished { .. } => "NativeDownloadFinished",
            Self::DirectDownloadIntent(intent) => return intent.fmt(f),
            Self::ChooseUpload { id, multiple } => {
                return f
                    .debug_struct("ChooseUpload")
                    .field("id", id)
                    .field("multiple", multiple)
                    .finish();
            }
            Self::CancelUpload(id) => return f.debug_tuple("CancelUpload").field(id).finish(),
            Self::Hide => "Hide",
            Self::LastTabClosed => "LastTabClosed",
            Self::ExpandToggle => "ExpandToggle",
            Self::Close => "Close",
            Self::Quit => "Quit",
            Self::Retired => "Retired",
            Self::Drained => "Drained",
            Self::Failed(_) => "Failed",
            Self::ManageProfiles => "ManageProfiles",
        })
    }
}
