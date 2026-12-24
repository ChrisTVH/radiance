//! Route the native file chooser transaction to its original browser generation.
use super::*;

impl Desktop {
    pub(super) fn request_upload(&mut self, id: u64, multiple: bool) -> Task<Msg> {
        if self.phase != Phase::Native
            || !self.visible()
            || self.upload_request.is_some()
            || self.app.shutdown_requested
        {
            if !self.send(HostCommand::UploadResult {
                id,
                files: UploadFiles::default(),
            }) {
                return self.transport_failure();
            }
            return Task::none();
        }
        self.upload_request = Some((self.gen_id, id));
        let task = self.app.open_browser_upload(id, multiple).map(Msg::App);
        let result = self.flush_upload_result();
        Task::batch([task, result, self.reconcile()])
    }

    pub(super) fn flush_upload_result(&mut self) -> Task<Msg> {
        let Some((id, files)) = self.app.take_browser_upload_result() else {
            return Task::none();
        };
        if self.upload_request != Some((self.gen_id, id)) {
            return Task::none();
        }
        self.upload_request = None;
        if self.phase == Phase::Native && !self.send(HostCommand::UploadResult { id, files }) {
            return self.transport_failure();
        }
        Task::none()
    }

    pub(super) fn cancel_upload_from_host(&mut self, id: u64) -> Task<Msg> {
        if self.upload_request != Some((self.gen_id, id)) {
            return Task::none();
        }
        self.upload_request = None;
        self.app.cancel_browser_upload(Some(id));
        Task::batch([self.maybe_show_download(), self.reconcile()])
    }

    pub(super) fn cancel_pending_upload(&mut self) {
        self.upload_request = None;
        self.app.cancel_browser_upload(None);
        let _ = self.app.take_browser_upload_result();
    }
}
