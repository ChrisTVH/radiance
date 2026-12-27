//! Browser events are routed without replacing the desktop window.
use super::*;

impl Desktop {
    pub(super) fn native(&mut self, event: HostEvent) -> Task<Msg> {
        match event {
            HostEvent::SourceInvalidated(revision) => self.source_invalidated(revision),
            HostEvent::SourceReply(reply) => self.source_reply(reply),
            HostEvent::Ready if self.phase == Phase::Booting => {
                if let Some(c) = &mut self.connection {
                    c.accepted = true;
                }
                self.phase = Phase::Native;
                self.app.browser_gpu_fallback = !self.gpu_active && self.gpu_failed;
                if !self.send(HostCommand::Present) {
                    return self.transport_failure();
                }
                Task::batch([self.send_chrome_bootstrap(), self.reconcile()])
            }
            HostEvent::Retired if matches!(self.phase, Phase::Native | Phase::Retiring) => {
                self.restore(self.phase != Phase::Retiring || self.recovering, true)
            }
            HostEvent::Drained if self.phase == Phase::Draining => self.wait_for_exit(true),
            HostEvent::Drained => self.disconnected(),
            HostEvent::ChooseUpload { id, multiple } => self.request_upload(id, multiple),
            HostEvent::CancelUpload(id) => self.cancel_upload_from_host(id),
            HostEvent::InventoryUnavailable
                if self.phase == Phase::Native && !self.chrome.acknowledged =>
            {
                self.app
                    .block_browser_launch(crate::runtime::browser_issue::BrowserIssue::Storage);
                self.presentation_failure(FailureOrigin::Inventory)
            }
            HostEvent::RendererFailed => {
                eprintln!("Radiance: private browser renderer stopped.");
                self.presentation_failure(FailureOrigin::Renderer)
            }
            HostEvent::Failed(_) => {
                // The helper may include private page or profile data in its reason.
                eprintln!("Radiance: browser presentation failed");
                self.transport_failure()
            }
            HostEvent::KeymapReady { token, success } => self.acknowledge_keymap(token, success),
            HostEvent::NativeDownloadOffer(offer) => self.native_offer(offer),
            HostEvent::NativeDownloadProgress { ticket, received } => {
                self.native_received(ticket, received)
            }
            HostEvent::NativeDownloadFinished { ticket, success } => {
                self.native_finished(ticket, success)
            }
            HostEvent::DirectDownloadIntent(intent) => {
                // Consume before checking presentation state: a rejected
                // command must not be replayable after the next dialog closes.
                if !intent.valid()
                    || !self
                        .connection
                        .as_mut()
                        .is_some_and(|connection| connection.accept_direct_intent(intent.serial))
                    || self.phase != Phase::Native
                    || !self.visible()
                    || !self.browser_focused
                    || !self.native_input_ready()
                    || self.resume_geometry.is_some()
                    || self.transition.is_some()
                    || self.temporary_host
                    || !self.app.browser_catalog_available()
                {
                    return Task::none();
                }
                let task = self.app.open_direct_download(intent.url).map(Msg::App);
                Task::batch([task, self.reconcile()])
            }
            _ if self.phase != Phase::Native => Task::none(),
            HostEvent::ChromeState(snapshot) => self.accept_chrome_snapshot(snapshot),
            HostEvent::WebProcessTerminated { tab, reason } => {
                eprintln!("Radiance: WebKit content process terminated ({reason:?}).");
                if self.chrome.snapshot.active == Some(tab) {
                    self.chrome.crashed_tab = Some(tab);
                    self.revoke_source_view();
                    self.presentation.clear();
                    self.transition = None;
                    self.resume_geometry = None;
                    return self.revoke_page_input();
                }
                Task::none()
            }
            HostEvent::ChromeNotice(notice) => {
                self.chrome.host_notice = notice;
                Task::none()
            }
            HostEvent::ChromeReplacementRejected { serial } => {
                self.reject_chrome_replacement(serial)
            }
            HostEvent::FocusExited(travel) => self.focus_exited(travel),
            HostEvent::ChromeFocusAddress => {
                let revoke = self.revoke_page_input();
                Task::batch([
                    revoke,
                    self.chrome_shortcut(radiance_browser::ShortcutAction::FocusAddress),
                ])
            }
            HostEvent::LastTabClosed => self.retire(),
            HostEvent::Hide => self.message(Message::HideBrowser),
            HostEvent::ExpandToggle => self.message(Message::ExpandBrowser),
            HostEvent::ManageProfiles if self.app.browser_enabled() => self.message(
                Message::PreferencesPage(crate::ui::dialogs::settings::Page::BrowserProfiles),
            ),
            HostEvent::Quit => self.message(Message::Quit),
            HostEvent::Close => self.message(Message::HideBrowser),
            HostEvent::BrowserCursor(cursor) => {
                self.cursor = cursor;
                Task::none()
            }
            HostEvent::BrowserIme(ime) => {
                let old = self.ime.as_ref().and_then(|ime| ime.selection_scope());
                self.ime = if self.visible() && self.browser_focused && self.native_input_ready() {
                    ime
                } else {
                    None
                };
                let next = self.ime.as_ref().and_then(|ime| ime.selection_scope());
                if old != next {
                    self.cancel_selection(true)
                } else {
                    Task::none()
                }
            }
            HostEvent::PrimaryOwner { revision } => self.primary_owner_changed(revision),
            HostEvent::SelectionDemand(ticket) => self.selection_demand(ticket),
            HostEvent::SelectionFinished { nonce } => {
                self.selection_finished(nonce);
                Task::none()
            }
            HostEvent::BrowserClipboard(text)
                if self.visible()
                    && self.browser_focused
                    && self.native_input_ready()
                    && text.len() <= 256 * 1024 =>
            {
                iced::clipboard::write(text)
            }
            _ => Task::none(),
        }
    }
}
