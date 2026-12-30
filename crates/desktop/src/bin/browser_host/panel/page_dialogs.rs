//! Route WebKit uploads through the persistent Radiance file explorer.
//! Printing remains a separate, explicitly confirmed system dialog.
use super::Inner;
use radiance_browser::{
    gtk::{self, glib, prelude::*},
    webkit::{FileChooserRequest, LoadEvent, WebView, prelude::*},
};
use radiance_desktop::browser_bridge::UploadFiles;
use std::rc::Rc;

pub(super) struct PendingUpload {
    id: u64,
    tab: u64,
    source: glib::WeakRef<WebView>,
    uri: Option<glib::GString>,
    request: FileChooserRequest,
}

impl Inner {
    pub(super) fn cancel_upload(&self, tab: Option<u64>) {
        let matches = self
            .upload
            .borrow()
            .as_ref()
            .is_some_and(|p| tab.is_none_or(|id| id == p.tab));
        if matches {
            let pending = self.upload.take().expect("pending upload");
            self.page_dialog.set(false);
            self.source_invalidated();
            pending.request.cancel();
            (self.on_event)(super::PanelEvent::CancelUpload(pending.id));
        }
    }

    /// A single bounded FIFO preserves chooser order without blocking GTK on
    /// the encrypted filesystem. Never cancel an accepted job on tab closure.
    fn enqueue_upload_history(self: &Rc<Self>, job: radiance_browser::UploadHistoryJob) -> bool {
        use iced::futures::{StreamExt, channel::mpsc};
        let mut writer = self.upload_writer.borrow_mut();
        let sender = writer.get_or_insert_with(|| {
            let (sender, mut receiver) = mpsc::channel::<radiance_browser::UploadHistoryJob>(8);
            let owner = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                while let Some(job) = receiver.next().await {
                    let result = gtk::gio::spawn_blocking(move || job.persist()).await;
                    if !matches!(result, Ok(Ok(())))
                        && let Some(panel) = owner.upgrade()
                    {
                        panel.notice(|catalog| catalog.browser_upload_history_save_failed.as_ref());
                    }
                }
            });
            sender
        });
        sender.try_send(job).is_ok()
    }

    pub(super) fn finish_upload(self: &Rc<Self>, id: u64, files: UploadFiles) {
        if self.upload.borrow().as_ref().is_none_or(|p| p.id != id) {
            return;
        }
        let pending = self.upload.take().expect("pending upload");
        self.page_dialog.set(false);
        self.source_invalidated();
        // The parent may still have the explorer modal open and the GTK panel
        // blocked. That is not an invalid session. Navigation or retirement is.
        let current = !self.retiring.get()
            && !self.owner_gone.get()
            && self.tabs.active() == Some(pending.tab)
            && self
                .current()
                .is_some_and(|c| c.enabled && (c.visible || c.blocked))
            && pending
                .source
                .upgrade()
                .is_some_and(|v| self.owns_view(pending.tab, &v) && v.uri() == pending.uri);
        if current
            && !files.0.is_empty()
            && files.valid(pending.request.selects_multiple())
            && files.0.iter().all(|path| {
                std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
            })
        {
            let browser = self
                .tab(pending.tab)
                .and_then(|tab| tab.browser.borrow().clone());
            pending
                .request
                .select_files(&files.0.iter().map(String::as_str).collect::<Vec<_>>());
            if let Some(browser) = browser
                && !match radiance_browser::UploadHistoryJob::prepare(&browser, &files.0) {
                    Ok(Some(job)) => self.enqueue_upload_history(job),
                    Ok(None) => true,
                    Err(_) => false,
                }
            {
                // History is supplemental. A storage failure cannot duplicate,
                // revoke, or mislabel the already accepted chooser transaction.
                self.notice(|catalog| catalog.browser_upload_history_save_failed.as_ref());
            }
        } else {
            pending.request.cancel();
        }
    }
}

pub(super) fn install(view: &WebView, panel: &Rc<Inner>, id: u64) {
    let owner = Rc::downgrade(panel);
    view.connect_run_file_chooser(move |source, request| {
        let Some(panel) = owner
            .upgrade()
            .filter(|p| p.enabled() && p.tabs.active() == Some(id) && p.owns_view(id, source))
        else {
            request.cancel();
            return true;
        };
        if panel.page_dialog.replace(true) {
            request.cancel();
            return true;
        }
        panel.source_invalidated();
        panel.invalidate_selection();
        let request_id = panel.next_upload.get();
        // Exhaustion must not alias an outstanding or previous request.
        let Some(next) = request_id.checked_add(1) else {
            panel.page_dialog.set(false);
            panel.source_invalidated();
            request.cancel();
            return true;
        };
        panel.next_upload.set(next);
        panel.upload.replace(Some(PendingUpload {
            id: request_id,
            tab: id,
            source: source.downgrade(),
            uri: source.uri(),
            request: request.clone(),
        }));
        (panel.on_event)(super::PanelEvent::ChooseUpload {
            id: request_id,
            multiple: request.selects_multiple(),
        });
        true
    });
    let weak = Rc::downgrade(panel);
    view.connect_load_changed(move |source, event| {
        if event == LoadEvent::Started
            && let Some(panel) = weak.upgrade()
            && panel.owns_view(id, source)
        {
            panel.cancel_upload(Some(id));
        }
    });
    let weak = Rc::downgrade(panel);
    view.connect_uri_notify(move |view| {
        if let Some(panel) = weak.upgrade() {
            let changed = panel.upload.borrow().as_ref().is_some_and(|p| {
                p.tab == id && p.source.upgrade().as_ref() == Some(view) && p.uri != view.uri()
            });
            if changed {
                panel.cancel_upload(Some(id));
            }
        }
    });
    let weak = Rc::downgrade(panel);
    view.connect_web_process_terminated(move |source, _| {
        if let Some(panel) = weak.upgrade()
            && panel.owns_view(id, source)
        {
            panel.cancel_upload(Some(id));
        }
    });
    let weak = Rc::downgrade(panel);
    view.connect_print(move |source, op| {
        if let Some(panel) = weak.upgrade()
            && panel.enabled()
            && panel.tabs.active() == Some(id)
            && panel.owns_view(id, source)
            && !panel.page_dialog.replace(true)
        {
            panel.source_invalidated();
            panel.invalidate_selection();
            // run_dialog only starts a print job when the user confirms.
            op.run_dialog(None::<&gtk::Window>);
            panel.page_dialog.set(false);
            panel.source_invalidated();
        }
        true
    });
}
