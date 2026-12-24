//! Route browser offers into the permanent window's standard download form.
use super::*;

impl Desktop {
    pub(super) fn flush_replacement_navigation(&mut self) -> Task<Msg> {
        if self.phase != Phase::Native
            || !self.visible()
            || self.resume_geometry.is_some()
            || self.presentation.requires_fresh_frame()
            || self.app.replacement_waiting.is_none()
            || (self.gpu_active && self.presentation.frame().is_none())
        {
            return Task::none();
        }
        if let Some(origin) = self.replacement_navigation.take()
            && !self.send(HostCommand::OpenReplacement(origin.clone()))
        {
            // The queue rejected the command, so no native navigation occurred.
            self.replacement_navigation = Some(origin);
            return self.transport_failure();
        }
        Task::none()
    }

    pub(super) fn queue_download(&mut self, offer: DownloadOffer) -> Task<Msg> {
        if self.download_queue.len() >= 16 || offer.context().is_none() {
            return Task::none();
        }
        self.download_queue.push_back(offer);
        self.maybe_show_download()
    }

    pub(super) fn maybe_show_download(&mut self) -> Task<Msg> {
        if self.app.has_modal()
            || self.app.presentation_window().is_none()
            || self.app.shutdown_requested
        {
            return Task::none();
        }
        if let Some(offer) = self.download_queue.pop_front() {
            let task = self.app.open_browser_download(offer).map(Msg::App);
            return Task::batch([task, self.reconcile()]);
        }
        Task::none()
    }
}
