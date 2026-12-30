//! Native WebKitGTK views, navigation and session ownership.
mod downloads;
mod filter_cache;
mod filters;
mod navigation;
mod session;
#[cfg(test)]
mod tests;

pub use super::process_memory::{
    BrowserMemory, BrowserMemorySource, browser_memory, native_network_metadata_isolated,
};
use super::storage::ProfileLease;
pub use filters::PreparedFilter;
use navigation::navigation_uri;
use session::SharedSession;
use std::{
    cell::{Cell, RefCell},
    error::Error,
    fmt, io,
    rc::Rc,
};
pub use webkit6 as webkit;
pub use webkit6::{Download, gtk};
use webkit6::{
    MediaCaptureState, NetworkSession, UserContentManager, WebContext, WebView,
    WebViewSessionState, glib, prelude::*,
};

#[derive(Debug)]
pub enum BrowserError {
    Initialize(glib::BoolError),
    FilterStorage(io::Error),
    FilterCompile(glib::Error),
    InvalidAddress,
    ProfileStorage(io::Error),
}

impl fmt::Display for BrowserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Initialize(error) => write!(f, "Could not initialize GTK: {error}"),
            Self::FilterStorage(error) => {
                write!(f, "Could not create content filter storage: {error}")
            }
            Self::FilterCompile(error) => {
                write!(f, "Could not compile WebKit content filters: {error}")
            }
            Self::InvalidAddress => f.write_str("Enter an HTTP or HTTPS address"),
            Self::ProfileStorage(error) => write!(f, "Could not open browser profile: {error}"),
        }
    }
}

impl Error for BrowserError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Initialize(error) => Some(error),
            Self::FilterStorage(error) => Some(error),
            Self::FilterCompile(error) => Some(error),
            Self::InvalidAddress => None,
            Self::ProfileStorage(error) => Some(error),
        }
    }
}

/// Owns a WebKit widget, its isolated network session, and compiled filter data.
/// The caller must create and use it on GTK's main thread.
pub struct Browser {
    view: WebView,
    session: Rc<SharedSession>,
}

/// A profile's native networking and protection without a page or its history.
#[derive(Clone)]
pub struct BrowserSession(Rc<SharedSession>);

impl BrowserSession {
    pub fn new_tab(&self) -> Browser {
        self.0.new_tab()
    }

    pub fn has_downloads(&self) -> bool {
        self.0.has_downloads()
    }

    pub fn content_manager(&self) -> &UserContentManager {
        self.0.manager()
    }

    pub fn activate_filters(&self, prepared: PreparedFilter) {
        self.0.activate_filters(prepared);
    }
}

/// History kept in memory, with the original profile/session but no WebView.
pub struct SuspendedTab {
    // Only the host is exposed to presentation without restoring a WebView.
    domain: Option<String>,
    state: WebViewSessionState,
    session: Rc<SharedSession>,
}

// Storage must outlive both a visible tab and any independent native transfer.
struct SessionResources {
    filter_store: RefCell<Rc<filters::FilterStore>>,
    profile_lease: Option<std::sync::Arc<ProfileLease>>,
    active_downloads: Cell<usize>,
}

impl Browser {
    /// Query on the GTK thread before shutting down a presentation host.
    pub fn has_active_downloads() -> bool {
        downloads::active()
    }

    /// Compile protection before exposing a surface that can navigate.
    ///
    /// The download callback receives the native download and suggested filename
    /// while WebKit is waiting for a destination. Set the destination or cancel
    /// it; the response body remains under WebKit's session control.
    pub async fn new_ephemeral(
        native_rules: &[u8],
        on_download: impl Fn(&Download, &str) + 'static,
    ) -> Result<Self, BrowserError> {
        Self::new(native_rules, None, on_download).await
    }

    pub async fn new_persistent(
        native_rules: &[u8],
        lease: ProfileLease,
        on_download: impl Fn(&Download, &str) + 'static,
    ) -> Result<Self, BrowserError> {
        Self::new(native_rules, Some(lease), on_download).await
    }

    async fn new(
        native_rules: &[u8],
        profile_lease: Option<ProfileLease>,
        on_download: impl Fn(&Download, &str) + 'static,
    ) -> Result<Self, BrowserError> {
        let filter = Self::prepare_rules(native_rules).await?;
        Self::from_filter(filter, profile_lease, on_download)
    }

    /// Create a fresh network session using previously verified native protection.
    pub fn from_filter(
        prepared: PreparedFilter,
        profile_lease: Option<ProfileLease>,
        on_download: impl Fn(&Download, &str) + 'static,
    ) -> Result<Self, BrowserError> {
        Ok(SharedSession::new(prepared, profile_lease, on_download)?.new_tab())
    }

    /// Hold the mounted storage, not the WebView, across a background operation.
    /// Ephemeral sessions never provide a persistent storage lease.
    pub fn persistent_data_lease(&self) -> Option<std::sync::Arc<ProfileLease>> {
        self.session.persistent_data_lease()
    }

    pub fn session(&self) -> BrowserSession {
        BrowserSession(Rc::clone(&self.session))
    }

    /// A new tab in the same isolated profile. Keeping any tab alive also
    /// keeps its persistent storage lease and filtering configuration alive.
    pub fn new_tab(&self) -> Self {
        self.session.new_tab()
    }

    /// A user-initiated window request must retain WebKit's navigation action
    /// and its relationship to the opener instead of replaying the request.
    pub fn new_related_tab(&self) -> Self {
        let view = WebView::builder()
            .related_view(&self.view)
            .user_content_manager(self.session.manager())
            .build();
        configure_view(&view);
        Self {
            view,
            session: Rc::clone(&self.session),
        }
    }

    /// Snapshot only a quiet, fully loaded page; the caller must additionally
    /// exclude the active tab and tabs with unsaved user interactions.
    pub fn suspend(&self) -> Option<SuspendedTab> {
        if self.view.is_loading()
            || self.view.is_playing_audio()
            || self.view.camera_capture_state() != MediaCaptureState::None
            || self.view.microphone_capture_state() != MediaCaptureState::None
            || self.view.display_capture_state() != MediaCaptureState::None
            || self.session.has_downloads()
        {
            return None;
        }
        self.view.back_forward_list()?.current_item()?;
        let uri = navigation_uri(self.view.uri()?.as_str())?;
        Some(SuspendedTab {
            domain: uri.host_str().map(str::to_owned),
            state: self.view.session_state()?,
            session: Rc::clone(&self.session),
        })
    }

    /// Load the restored current history item only after attaching the view.
    pub fn load_restored_page(&self) {
        if let Some(item) = self
            .view
            .back_forward_list()
            .and_then(|list| list.current_item())
        {
            self.view.go_to_back_forward_list_item(&item);
        }
    }

    pub fn widget(&self) -> &WebView {
        &self.view
    }

    pub fn is_ephemeral(&self) -> bool {
        self.session.is_ephemeral()
    }
}

impl SuspendedTab {
    pub fn domain(&self) -> Option<&str> {
        self.domain.as_deref()
    }

    /// Recreate the view with the original network session and restored history.
    pub fn restore(&self) -> Option<Browser> {
        let browser = self.session.new_tab();
        browser.view.restore_session_state(&self.state);
        browser.view.back_forward_list()?.current_item()?;
        Some(browser)
    }

    pub fn new_tab(&self) -> Browser {
        self.session.new_tab()
    }

    pub fn content_manager(&self) -> &UserContentManager {
        self.session.manager()
    }

    pub fn activate_filters(&self, prepared: PreparedFilter) {
        self.session.activate_filters(prepared);
    }
}

fn create_view(
    context: &WebContext,
    session: &NetworkSession,
    manager: &UserContentManager,
) -> WebView {
    let view = WebView::builder()
        .web_context(context)
        .network_session(session)
        .user_content_manager(manager)
        .build();
    configure_view(&view);
    view
}

fn configure_view(view: &WebView) {
    if let Some(settings) = WebViewExt::settings(view) {
        settings.set_javascript_can_open_windows_automatically(false);
        settings.set_javascript_can_access_clipboard(false);
    }
    view.connect_permission_request(|_, request| {
        request.deny();
        true
    });
}
