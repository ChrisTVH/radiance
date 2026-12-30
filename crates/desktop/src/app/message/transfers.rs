//! Handle transfer notices and commands that act on downloads.

use super::super::{App, DeletePrompt, Engine, Failure, PauseReason, State, Task};
use super::Message;

impl App {
    pub(super) fn update_transfers(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::CopyOriginalLink => return self.copy_original_link(),
            Message::OpenDownloadLocation => return self.open_download_location(),
            Message::RedownloadMissing => return self.redownload_missing(),
            Message::SourceActionResolved(serial, result) => {
                return self.finish_source_action(serial, result);
            }
            Message::RestartChanged if self.showing_properties && !self.active() => {
                if let Some(entry) = self
                    .selected_entry()
                    .filter(|entry| entry.transfer.state() == State::Failed(Failure::SourceChanged))
                {
                    let id = entry.transfer.id();
                    self.retries.remove(&id);
                    self.showing_properties = false;
                    self.showing_progress = Some(id);
                    return match self.source_for(id) {
                        Some(url) => self.confirm_restart_from_zero(id, url),
                        None => self.open_replacement(id),
                    };
                }
            }
            Message::RestartChanged => {}
            Message::Transfer(id, attempt, notice) => {
                let old_next_id = self.next_id;
                let transfer = self.on_transfer(id, attempt, notice);
                return Task::batch([
                    transfer,
                    self.after_transfer_batch(old_next_id),
                    self.try_ready_site_credentials(),
                ]);
            }
            Message::TransferBatch(id, attempt, notices) => {
                let old_next_id = self.next_id;
                let mut tasks: Vec<_> = notices
                    .into_iter()
                    .map(|notice| self.on_transfer(id, attempt, notice))
                    .collect();
                tasks.push(self.after_transfer_batch(old_next_id));
                tasks.push(self.try_ready_site_credentials());
                return Task::batch(tasks);
            }

            Message::ShowDelete if self.can_delete() => {
                if let Some(entry) = self.selected_entry() {
                    let capture = if self.engine == Engine::Real
                        && entry.transfer.state() == State::Completed
                    {
                        entry
                            .path
                            .as_deref()
                            .map(radiance_storage::ConfirmedFile::capture)
                    } else {
                        None
                    };
                    let (final_file, missing_file, capture_failed) = match capture {
                        Some(Ok(Some(file))) => (Some(file), false, false),
                        Some(Ok(None)) => (None, true, false),
                        Some(Err(_)) => (None, false, true),
                        None => (None, false, false),
                    };
                    self.delete_prompt = Some(DeletePrompt {
                        id: entry.transfer.id(),
                        name: entry.name.clone(),
                        path: entry.path.clone(),
                        error: capture_failed,
                        busy: false,
                        missing_file,
                        capture_failed,
                        final_file,
                    });
                }
            }
            Message::DeleteConfirmed => {
                if let Some(prompt) = &mut self.delete_prompt
                    && !prompt.busy
                    && !prompt.capture_failed
                {
                    prompt.busy = true;
                    prompt.error = false;
                    if let Some(entry) = self
                        .entries
                        .iter()
                        .find(|entry| entry.transfer.id() == prompt.id)
                        && matches!(
                            entry.transfer.state(),
                            State::Downloading | State::WaitingToRetry
                        )
                    {
                        let _ = self.request_stop(PauseReason::Cancelled);
                    }
                    return self.finish_delete_if_ready();
                }
            }
            Message::ReplacementChanged(url) => {
                #[cfg(all(feature = "browser", target_os = "linux"))]
                self.discard_replacement_context();
                if let Some(prompt) = &mut self.replacement {
                    prompt.url = url;
                    prompt.invalid = false;
                    prompt.restart_reason = None;
                    prompt.browser_suggested = None;
                }
            }
            Message::OfferReplacement if self.can_offer_replacement() => {
                if let Some(id) = self.showing_progress {
                    return self.offer_replacement_after_failure(id);
                }
            }
            Message::OfferReplacement => {}
            Message::SubmitReplacement => return self.submit_replacement(),
            Message::Pause if self.can_pause() => return self.request_stop(PauseReason::User),
            Message::Resume
                if self
                    .selected
                    .is_some_and(|id| self.waiting_site_credentials(id)) =>
            {
                return self.open_site_credentials(self.selected.unwrap());
            }
            Message::Resume if self.can_resume() => {
                if let Some(id) = self.selected {
                    self.retries.remove(&id);
                    // An inaccessible protected journal may be retried only
                    // through the authenticated recovery worker, never by
                    // rebuilding from a URL or an unauthenticated hint.
                    if self.protected_checkpoint_unverified(id) && self.recoverable.contains(&id) {
                        return self.resume(id);
                    }
                    if self.recoverable.contains(&id)
                        && !self.selected_entry().is_some_and(|entry| {
                            matches!(
                                entry.transfer.state(),
                                State::Failed(Failure::SourceChanged | Failure::InvalidResponse)
                            )
                        })
                    {
                        return self.resume(id);
                    }
                    return match self.source_for(id) {
                        Some(url) => self.confirm_restart_from_zero(id, url),
                        None => self.open_replacement(id),
                    };
                }
            }
            Message::Retry(id, attempt) => return self.retry(id, attempt),
            Message::Pause | Message::ShowDelete | Message::Resume => {}
            _ => unreachable!("router only passes transfers messages"),
        }
        Task::none()
    }
}
