//! Route browser offers into the permanent window's standard download form.
use super::*;

impl Desktop {
    pub(super) fn flush_replacement_navigation(&mut self) -> Task<Msg> {
        if self.phase != Phase::Native
            || !self.visible()
            || self.resume_geometry.is_some()
            || !self.chrome.acknowledged
            || !self.chrome.measured_page
            || (self.chrome.active_page() && self.presentation.requires_fresh_frame())
            || self.app.replacement_waiting.is_none()
            || !self.app.browser_catalog_available()
            || self.temporary_host
            || self
                .last_config
                .as_ref()
                .is_none_or(|config| config.blocked || !config.visible)
        {
            return Task::none();
        }
        if let Some(origin) = self.replacement_navigation.take() {
            let Some(serial) = self.chrome.last_sent_action.checked_add(1) else {
                return self.transport_failure();
            };
            if !self.send(HostCommand::ChromeReplacement {
                serial,
                origin: origin.clone(),
            }) {
                // The queue rejected the command, so no native navigation occurred.
                self.replacement_navigation = Some(origin);
                return self.transport_failure();
            }
            self.chrome.last_sent_action = serial;
            self.chrome.replacement_pending = Some(serial);
        }
        Task::none()
    }

    pub(super) fn queue_download(&mut self, offer: DownloadOffer) -> Task<Msg> {
        let limit = 16 - usize::from(self.app.browser_offer_pending());
        if self.download_queue.len() >= limit || offer.context().is_none() {
            return Task::none();
        }
        self.download_queue.push_back(offer);
        self.maybe_show_download()
    }

    pub(super) fn maybe_show_download(&mut self) -> Task<Msg> {
        if let Some(offer) = self.app.take_unmatched_browser_offer() {
            // The candidate predates later arrivals; its reserved queue
            // slot survives even if the replacement was canceled meanwhile.
            self.download_queue.push_front(offer);
        }
        if self.app.browser_offer_checking()
            || self.app.has_modal()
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
