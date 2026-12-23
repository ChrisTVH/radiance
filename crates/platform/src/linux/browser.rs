//! WebKitGTK browser surface and session ownership. No Iced dependency.

use super::browser_storage::ProfileLease;
use std::{
    cell::RefCell, error::Error, fmt, fs::Permissions, io, os::unix::fs::PermissionsExt, rc::Rc,
};
use tempfile::TempDir;
use url::Url;
pub use webkit6 as webkit;
pub use webkit6::{Download, gtk};
use webkit6::{
    NetworkSession, TLSErrorsPolicy, UserContentFilterStore, UserContentManager, WebView, glib,
    prelude::*,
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

/// A fully compiled candidate, still independent of the active WebView.
pub struct PreparedFilter {
    store: TempDir,
    filter: webkit6::UserContentFilter,
}

/// Owns a WebKit widget, its isolated network session, and temporary compiled filter data.
/// The caller must create and use it on GTK's main thread.
pub struct Browser {
    view: WebView,
    session: Rc<SharedSession>,
}

struct SharedSession {
    network: NetworkSession,
    manager: UserContentManager,
    resources: Rc<SessionResources>,
}

struct SessionResources {
    filter_store: RefCell<TempDir>,
    _profile_lease: Option<ProfileLease>,
}

impl Browser {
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
        gtk::init().map_err(BrowserError::Initialize)?;
        let PreparedFilter {
            store: filter_store,
            filter,
        } = compile_filter(native_rules).await?;
        let manager = UserContentManager::new();
        manager.add_filter(&filter);

        let session = if let Some(lease) = &profile_lease {
            let invalid_path = || {
                BrowserError::ProfileStorage(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "browser profile is not valid UTF-8",
                ))
            };
            let data = lease.data.to_str().ok_or_else(invalid_path)?;
            let cache = lease.cache.to_str().ok_or_else(invalid_path)?;
            let cookies = lease.cookies.to_str().ok_or_else(invalid_path)?;
            let session = NetworkSession::new(Some(data), Some(cache));
            let manager = session.cookie_manager().ok_or_else(|| {
                BrowserError::ProfileStorage(io::Error::other("no native cookie manager"))
            })?;
            manager.set_persistent_storage(cookies, webkit6::CookiePersistentStorage::Sqlite);
            session
        } else {
            NetworkSession::new_ephemeral()
        };
        session.set_tls_errors_policy(TLSErrorsPolicy::Fail);
        session.set_persistent_credential_storage_enabled(false);
        let resources = Rc::new(SessionResources {
            filter_store: RefCell::new(filter_store),
            _profile_lease: profile_lease,
        });
        // A GTK parent can retain a view after the Rust tab is dropped, and a
        // download can outlive its view. Pin the storage to native lifetimes.
        let network_resources = Rc::clone(&resources);
        let on_download = Rc::new(on_download);
        session.connect_download_started(move |_, download| {
            download.set_allow_overwrite(false);
            let callback = Rc::clone(&on_download);
            let download_resources = Rc::clone(&network_resources);
            download.connect_decide_destination(move |download, suggested| {
                let _resources = &download_resources;
                callback(download, suggested);
                true
            });
        });

        let view = create_view(&session, &manager);
        Ok(Self {
            view,
            session: Rc::new(SharedSession {
                network: session,
                manager,
                resources,
            }),
        })
    }

    /// A new tab in the same isolated profile. Keeping any tab alive also
    /// keeps its persistent storage lease and filtering configuration alive.
    pub fn new_tab(&self) -> Self {
        Self {
            view: create_view(&self.session.network, &self.session.manager),
            session: Rc::clone(&self.session),
        }
    }

    /// Compile a replacement without touching the active filters.
    pub async fn prepare_filters(
        &self,
        native_rules: &[u8],
    ) -> Result<PreparedFilter, BrowserError> {
        compile_filter(native_rules).await
    }

    pub fn activate_filters(&mut self, prepared: PreparedFilter) {
        self.session.manager.remove_all_filters();
        self.session.manager.add_filter(&prepared.filter);
        *self.session.resources.filter_store.borrow_mut() = prepared.store;
    }

    pub fn widget(&self) -> &WebView {
        &self.view
    }

    pub fn is_ephemeral(&self) -> bool {
        self.session.network.is_ephemeral()
    }

    /// Only addresses supplied to the browser chrome are normalized here.
    /// WebKit handles page redirects, resources, cookies, and native navigation.
    pub fn navigate(&self, address: &str) -> Result<(), BrowserError> {
        let uri = navigation_uri(address).ok_or(BrowserError::InvalidAddress)?;
        self.view.load_uri(uri.as_str());
        Ok(())
    }
}

fn create_view(session: &NetworkSession, manager: &UserContentManager) -> WebView {
    let view = WebView::builder()
        .network_session(session)
        .user_content_manager(manager)
        .build();
    if let Some(settings) = WebViewExt::settings(&view) {
        settings.set_javascript_can_open_windows_automatically(false);
    }
    view.connect_permission_request(|_, request| {
        request.deny();
        true
    });
    view
}

async fn compile_filter(native_rules: &[u8]) -> Result<PreparedFilter, BrowserError> {
    let filter_store = tempfile::Builder::new()
        .prefix("radiance-webkit-filters-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .map_err(BrowserError::FilterStorage)?;
    let path = filter_store.path().to_str().ok_or_else(|| {
        BrowserError::FilterStorage(io::Error::new(
            io::ErrorKind::InvalidData,
            "Temporary path is not valid UTF-8",
        ))
    })?;
    let store = UserContentFilterStore::new(path);
    let filter = store
        .save_future(
            "radiance-content-blocking",
            &glib::Bytes::from(native_rules),
        )
        .await
        .map_err(BrowserError::FilterCompile)?;
    Ok(PreparedFilter {
        store: filter_store,
        filter,
    })
}

fn navigation_uri(address: &str) -> Option<Url> {
    let url = Url::parse(address.trim()).ok()?;
    match url.scheme() {
        "http" | "https" if url.host().is_some() => Some(url),
        "about" if url.as_str() == "about:blank" => Some(url),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_navigation_accepts_http_and_keeps_signed_links_intact() {
        let address = "https://downloads.example/file?token=A%2FB%3D#part";
        assert_eq!(navigation_uri(address).unwrap().as_str(), address);
        assert!(navigation_uri("http://127.0.0.1:8080/").is_some());
        assert!(navigation_uri("about:blank").is_some());
        for address in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
            "not a url",
        ] {
            assert!(navigation_uri(address).is_none(), "{address}");
        }
    }
}
