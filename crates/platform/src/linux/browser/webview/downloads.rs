//! Pin native transfer, session, context, filter data and lease until WebKit finishes.
use super::{Download, SessionResources};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use webkit6::{NetworkSession, WebContext, prelude::*};

thread_local! {
    // GTK drives all native browser sessions on its main thread. This count
    // survives the last view, including the interval before a save dialog.
    static NATIVE_TRANSFERS: Cell<usize> = const { Cell::new(0) };
}

struct NativeTransfer;

impl NativeTransfer {
    fn started() -> Self {
        NATIVE_TRANSFERS.set(NATIVE_TRANSFERS.get() + 1);
        Self
    }
}

impl Drop for NativeTransfer {
    fn drop(&mut self) {
        NATIVE_TRANSFERS.set(NATIVE_TRANSFERS.get() - 1);
    }
}

pub(super) fn active() -> bool {
    NATIVE_TRANSFERS.get() != 0
}

pub(super) fn install(
    session: &NetworkSession,
    context: &WebContext,
    network_resources: Rc<SessionResources>,
    on_download: impl Fn(&Download, &str) + 'static,
) {
    // A GTK parent can retain a view after the Rust tab is dropped, and a
    // download can outlive its view. Pin the storage to native lifetimes.
    let on_download = Rc::new(on_download);
    let weak_context = context.downgrade();
    session.connect_download_started(move |session, download| {
        // A native transfer can outlive its tab. Keep its context, network
        // session and storage lease until WebKit signals completion or failure.
        let Some(context) = weak_context.upgrade() else {
            download.cancel();
            return;
        };
        network_resources
            .active_downloads
            .set(network_resources.active_downloads.get() + 1);
        let keepalive = RefCell::new(Some((
            NativeTransfer::started(),
            context,
            session.clone(),
            Rc::clone(&network_resources),
        )));
        download.connect_finished(move |_| {
            if let Some((_, _, _, resources)) = keepalive.borrow_mut().take() {
                resources
                    .active_downloads
                    .set(resources.active_downloads.get().saturating_sub(1));
            }
        });
        download.set_allow_overwrite(false);
        let callback = Rc::clone(&on_download);
        download.connect_decide_destination(move |download, suggested| {
            callback(download, suggested);
            true
        });
    });
}
