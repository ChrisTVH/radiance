//! Retain WebKit's original response until the manager grants an opaque spool.
//! No request headers, cookies, URLs or WebKit errors leave this module.
use super::{BrowserPanel, Inner, PanelEvent};
use radiance_browser::{
    Download,
    gtk::{gio, glib, prelude::*},
};
use radiance_desktop::browser_bridge::{
    MAX_NATIVE_OFFERS, NativeDownloadGrant, NativeDownloadOffer,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

struct Held {
    offer: NativeDownloadOffer,
    download: Download,
    granted: bool,
    failed: bool,
    last: Option<Instant>,
}

#[derive(Default)]
pub(super) struct NativeDownloads {
    enabled: Cell<bool>,
    next: Cell<u64>,
    held: RefCell<HashMap<u64, Held>>,
}

impl BrowserPanel {
    pub(crate) fn native_download_policy(&self, enabled: bool) {
        // The manager must have launched the host under a local VFS and
        // filtered bus. Never accept a capability switch from an unguarded host.
        let enabled = enabled
            && self.external()
            && std::env::var("GIO_USE_VFS").as_deref() == Ok("local")
            && gio::Vfs::default().type_() == gio::Vfs::local().type_();
        self.0.native_downloads.enabled.set(enabled);
        if !enabled {
            self.0.cancel_native(true);
        }
    }

    pub(crate) fn grant_native_download(&self, grant: NativeDownloadGrant) {
        let p = &self.0;
        let path = radiance_platform::process::ipc::path_from_bytes(grant.path);
        let allowed = grant.ticket != 0
            && grant.id != 0
            && p.native_downloads.enabled.get()
            && !p.retiring.get()
            && !p.owner_gone.get()
            && radiance_platform::browser::native_network_metadata_isolated()
            && p.current()
                .and_then(|c| c.profile_root)
                .is_some_and(|root| {
                    radiance_platform::browser_storage::valid_native_spool_path(
                        &root, grant.id, &path,
                    )
                });
        let mut held = p.native_downloads.held.borrow_mut();
        let Some(entry) = held.get_mut(&grant.ticket) else {
            return;
        };
        if !allowed || entry.granted || path.to_str().is_none() {
            let download = entry.download.clone();
            drop(held);
            download.cancel();
            return;
        }
        entry.granted = true;
        let download = entry.download.clone();
        drop(held);
        download.set_destination(path.to_str().expect("checked path"));
    }

    pub(crate) fn cancel_native_download(&self, ticket: u64) {
        let download = self
            .0
            .native_downloads
            .held
            .borrow()
            .get(&ticket)
            .map(|entry| entry.download.clone());
        if let Some(download) = download {
            download.cancel();
        }
    }
}

impl Inner {
    pub(super) fn native_enabled(&self) -> bool {
        self.native_downloads.enabled.get()
    }

    pub(super) fn cancel_native(&self, pending_only: bool) {
        let downloads = self
            .native_downloads
            .held
            .borrow()
            .values()
            .filter(|entry| !pending_only || !entry.granted)
            .map(|entry| entry.download.clone())
            .collect::<Vec<_>>();
        for download in downloads {
            download.cancel();
        }
    }

    pub(super) fn native_held(&self) -> bool {
        !self.native_downloads.held.borrow().is_empty()
    }
}

pub(super) fn hold(
    p: &Rc<Inner>,
    download: &Download,
    suggested: String,
    host: String,
    total: u64,
) -> bool {
    let state = &p.native_downloads;
    let Some(ticket) = state.next.get().checked_add(1) else {
        return false;
    };
    let offer = NativeDownloadOffer {
        ticket,
        suggested,
        host,
        total,
    };
    if !offer.valid() || state.held.borrow().len() >= MAX_NATIVE_OFFERS || !state.enabled.get() {
        return false;
    }
    state.next.set(ticket);
    state.held.borrow_mut().insert(
        ticket,
        Held {
            offer: offer.clone(),
            download: download.clone(),
            granted: false,
            failed: false,
            last: None,
        },
    );
    let weak = Rc::downgrade(p);
    download.connect_failed(move |_, _| {
        if let Some(p) = weak.upgrade()
            && let Some(entry) = p.native_downloads.held.borrow_mut().get_mut(&ticket)
        {
            entry.failed = true;
        }
    });
    let weak = Rc::downgrade(p);
    download.connect_received_data(move |download, _| {
        let Some(p) = weak.upgrade() else {
            return;
        };
        let received = download.received_data_length();
        let mut held = p.native_downloads.held.borrow_mut();
        let Some(entry) = held.get_mut(&ticket) else {
            return;
        };
        if !entry.granted || received > entry.offer.total {
            entry.failed = true;
            drop(held);
            download.cancel();
            return;
        }
        if entry
            .last
            .is_none_or(|last| last.elapsed() >= Duration::from_millis(100))
        {
            entry.last = Some(Instant::now());
            drop(held);
            (p.on_event)(PanelEvent::NativeDownloadProgress { ticket, received });
        }
    });
    let weak = Rc::downgrade(p);
    download.connect_finished(move |download| {
        let Some(p) = weak.upgrade() else {
            return;
        };
        let Some(entry) = p.native_downloads.held.borrow_mut().remove(&ticket) else {
            return;
        };
        let success =
            entry.granted && !entry.failed && download.received_data_length() == entry.offer.total;
        if !p.owner_gone.get() {
            (p.on_event)(PanelEvent::NativeDownloadFinished { ticket, success });
        }
    });
    // A human can dismiss a save form indefinitely, but the original request
    // cannot hold network/profile resources indefinitely.
    let weak = Rc::downgrade(p);
    glib::timeout_add_local_once(Duration::from_secs(120), move || {
        if let Some(p) = weak.upgrade() {
            let download = p
                .native_downloads
                .held
                .borrow()
                .get(&ticket)
                .filter(|entry| !entry.granted)
                .map(|entry| entry.download.clone());
            if let Some(download) = download {
                download.cancel();
            }
        }
    });
    (p.on_event)(PanelEvent::NativeDownloadOffer(offer));
    true
}

/// A size from the actual response, not a HEAD request or a guessed MIME type.
/// Unknown, compressed, ranged, or ambiguous responses cannot be admitted by
/// a progress-only API as bounded native writers.
pub(super) fn response_total(response: &radiance_browser::webkit::URIResponse) -> Option<u64> {
    let headers = response.http_headers()?;
    if headers
        .one("Content-Encoding")
        .is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
        || headers.one("Transfer-Encoding").is_some()
        || headers.one("Content-Range").is_some()
    {
        return None;
    }
    let length = headers.list("Content-Length")?;
    let length: u64 = length.parse().ok()?;
    (response.content_length() == length).then_some(length)
}
