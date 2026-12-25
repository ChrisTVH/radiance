//! Bounded presentation data shared by the persistent desktop and browser child.
use crate::{
    i18n::{ByteUnits, Language},
    theme::Colors,
};
use radiance_browser::{ProfileCatalog, ProfileMode, ShortcutAction};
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
    pub language: Language,
    #[serde(default)]
    pub filter_region: FilterRegion,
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
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum ImeInput {
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Closed,
}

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
    Focus(bool),
    Clipboard(String),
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
    Configure(Box<Config>),
    Viewport {
        size: [u32; 2],
        scale: f32,
        history_search: Option<(i32, bool)>,
    },
    FrameGeneration(u64),
    FramePaintGeneration(u64),
    FrameRelease {
        generation: u64,
        seq: u64,
    },
    Input(BrowserInput),
    Shortcut(ShortcutAction),
    UploadResult {
        id: u64,
        files: UploadFiles,
    },
    OpenReplacement(BrowserOrigin),
    Present,
    Conceal,
    Retire,
    Stop,
}

#[derive(Serialize, Deserialize)]
pub enum HostEvent {
    Ready,
    BrowserFrame(BrowserFrame),
    BrowserCursor(String),
    KeymapReady { token: u64, success: bool },
    BrowserIme(Option<ImeSpec>),
    BrowserClipboard(String),
    DownloadOffer(DownloadOffer),
    DirectDownloadIntent(DirectDownloadIntent),
    ChooseUpload { id: u64, multiple: bool },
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
            Self::Focus(active) => f.debug_tuple("Focus").field(active).finish(),
            Self::Clipboard(_) => f.write_str("Clipboard([redacted])"),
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
            Self::Ready => "Ready",
            Self::BrowserFrame(frame) => return frame.fmt(f),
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
            Self::DownloadOffer(offer) => return offer.fmt(f),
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
