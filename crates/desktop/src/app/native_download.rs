//! Admission and history for a native response that cannot be replayed.
//! The controller owns the original WebKit request and the encrypted spool.
use super::*;
use radiance_desktop::browser_bridge::NativeDownloadOffer;
use radiance_storage::NativePublication;
use std::sync::atomic::AtomicBool;

#[derive(Clone)]
pub(crate) struct Admission {
    pub offer: NativeDownloadOffer,
    pub id: DownloadId,
    pub attempt: AttemptId,
    pub profile: Profile,
    pub destination: PathBuf,
    pub history: String,
    pub stop: Arc<AtomicBool>,
}

impl Admission {
    pub fn journal(&self) -> PathBuf {
        self.profile
            .directory()
            .join(format!("{}.native-publication", self.id.0))
    }
}

/// Explicit history deletion may remove only the authenticated native stage
/// and these known encrypted leaves. No source is reconstructed.
pub(super) fn discard_native_data(
    profile: &Profile,
    id: DownloadId,
    destination: Option<&std::path::Path>,
    completed: bool,
) -> std::io::Result<()> {
    use radiance_platform::browser_storage::{NATIVE_ROOT, NativeSpool};
    let root = profile.directory();
    let journal = root.join(format!("{}.native-publication", id.0));
    let folder = root.join(NATIVE_ROOT).join(id.0.to_string());
    match std::fs::symlink_metadata(&journal) {
        Ok(_) => radiance_storage::discard_native_publication(&journal, destination, completed)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    match std::fs::symlink_metadata(&folder) {
        Ok(_) => {
            match NativeSpool::reopen(root, id.0) {
                Ok(spool) => {
                    spool.discard_body()?;
                    // The known body is gone; defer auxiliary retirement
                    // off the UI thread, retaining a replayable intent.
                    let _ = std::thread::Builder::new()
                        .name("radiance-native-retirement".into())
                        .spawn(move || {
                            let _ = spool.finish_retired();
                        });
                    Ok(())
                }
                Err(error) => {
                    // A failed initialization may have reserved a key but
                    // never mounted a vault. The explicit delete is still
                    // safe only if a closed empty container is verified.
                    match radiance_platform::browser_storage::discard_empty_native_spool(root, id.0)
                    {
                        Ok(true) => Ok(()),
                        _ => Err(error),
                    }
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl App {
    /// A pending history record can be reconciled only from an authenticated,
    /// sealed local publication receipt, not from an HTTP source or filename.
    pub(crate) fn recover_native_history(&mut self) -> Task<Message> {
        if self.engine != Engine::Real {
            return Task::none();
        }
        let Some(profile) = self.profile.as_ref() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        for entry in &self.entries {
            let id = entry.transfer.id();
            if !entry.single_attempt {
                continue;
            }
            let completed = match entry.transfer.state() {
                State::Failed(Failure::Storage) => None,
                State::Completed => {
                    let (Some(path), Some(total)) =
                        (entry.path.clone(), entry.transfer.progress().total())
                    else {
                        continue;
                    };
                    Some((path, total))
                }
                _ => continue,
            };
            let journal = profile
                .directory()
                .join(format!("{}.native-publication", id.0));
            if !matches!(profile.hidden_marker(id.0), Ok(false))
                || !journal.is_file()
                || !self.native_recovering.insert(id)
            {
                continue;
            }
            let profile = profile.clone();
            tasks.push(Task::future(async move {
                let result = tokio::task::spawn_blocking(move || {
                    if !matches!(profile.hidden_marker(id.0), Ok(false)) {
                        return None;
                    }
                    match completed {
                        Some((path, total)) => {
                            radiance_storage::verify_completed_native_publication(
                                &journal, &path, total,
                            )
                            .ok()
                        }
                        None => radiance_storage::recover_native_publication(&journal).ok(),
                    }
                })
                .await
                .ok()
                .flatten();
                Message::NativeReceiptRecovered(id, result)
            }));
        }
        Task::batch(tasks)
    }

    pub(super) fn finish_native_recovery(
        &mut self,
        id: DownloadId,
        publication: Option<NativePublication>,
    ) -> Task<Message> {
        if !self.native_recovering.remove(&id) {
            return Task::none();
        }
        let (Some(publication), Some(profile)) = (publication, self.profile.clone()) else {
            return self.finish_shutdown();
        };
        if !matches!(profile.hidden_marker(id.0), Ok(false)) {
            return self.finish_shutdown();
        }
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id && entry.single_attempt)
        else {
            return Task::none();
        };
        if entry.transfer.state() == State::Completed
            && (entry.path.as_deref() != Some(publication.destination())
                || entry.transfer.progress().total() != Some(publication.total()))
        {
            return self.finish_shutdown();
        }
        let Ok(transfer) = Download::restore_history(
            id,
            publication.total(),
            Some(publication.total()),
            entry.transfer.last_attempt(),
            State::Completed,
        ) else {
            return Task::none();
        };
        let destination = publication.destination().to_owned();
        let saved = crate::profile::history::save(
            &profile,
            &transfer,
            &entry.name,
            &entry.description,
            None,
            Some(&destination),
            crate::profile::history::Details {
                category_override: entry.category_override,
                diagnostic: None,
                single_attempt: true,
            },
        )
        .is_ok();
        if !saved {
            return self.finish_shutdown();
        }
        entry.transfer = transfer;
        entry.path = Some(destination);
        entry.retained = None;
        entry.telemetry = Telemetry::restored(Some(publication.total()), None);
        *self.history_projection.borrow_mut() = Default::default();
        let journal = profile
            .directory()
            .join(format!("{}.native-publication", id.0));
        // Cleanup is local only and authorized by the durable completed record.
        let _ = std::thread::Builder::new()
            .name("radiance-native-recovery-cleanup".into())
            .spawn(move || {
                if let Ok(spool) = radiance_platform::browser_storage::NativeSpool::reopen(
                    profile.directory(),
                    id.0,
                ) && spool.discard_body().is_ok()
                    && publication.acknowledge(&journal).is_ok()
                {
                    let _ = spool.finish_retired();
                }
            });
        self.finish_shutdown()
    }

    pub(crate) fn native_allowed(&self) -> bool {
        self.profile.is_some()
            && !self.shutdown_requested
            && self.browser_enabled()
            && self.browser_catalog_available()
            && !self.browser_temporary_session
            && !self.browser_has_temporary_host
            && !self.preferences.speed_limit_enabled
            && !self.preferences.quota_enabled
    }

    pub(crate) fn native_draft_ticket(&self) -> Option<u64> {
        self.draft
            .as_ref()?
            .native_offer
            .as_ref()
            .map(|offer| offer.ticket)
    }

    pub(crate) fn dismiss_native_offer(&mut self, ticket: u64) {
        if self.native_draft_ticket() == Some(ticket) {
            self.draft = None;
            self.picker = None;
        }
    }

    pub(crate) fn open_native_offer(&mut self, offer: NativeDownloadOffer) -> Task<Message> {
        if self.has_modal() || !self.native_allowed() || !offer.valid() {
            return Task::none();
        }
        let mut draft = Draft {
            browser_filename: Some(offer.suggested.clone()),
            native_offer: Some(offer),
            direct_locked: true,
            direct_available: true,
            single_attempt: true,
            ..Draft::default()
        };
        destination::refresh_draft_folder(&mut draft, &self.preferences, self.category);
        self.draft = Some(draft);
        Task::batch([
            self.refresh_draft_destination_preview(),
            iced::widget::operation::focus(crate::ui::dialogs::DESTINATION_FIELD),
        ])
    }

    pub(super) fn start_native(&mut self) -> Task<Message> {
        if !self.native_allowed() || self.native_admission.is_some() {
            return Task::none();
        }
        let Some(draft) = self
            .draft
            .as_ref()
            .filter(|draft| draft.valid_description())
        else {
            return Task::none();
        };
        let Some(offer) = draft.native_offer.as_ref().filter(|offer| offer.valid()) else {
            return Task::none();
        };
        let Some(destination) = draft.destination() else {
            return Task::none();
        };
        if !self.has_capacity_for(Some(&offer.host)) || self.has_waiting_downloads() {
            if let Some(draft) = &mut self.draft {
                draft.direct_busy = true;
            }
            return Task::none();
        }
        let Some(profile) = self.profile.clone() else {
            return Task::none();
        };
        let Some(next_id) = self.next_id.checked_add(1) else {
            return Task::none();
        };
        let id = DownloadId(self.next_id);
        if id.0 == 0 || self.entries.iter().any(|entry| entry.transfer.id() == id) {
            return Task::none();
        }
        let mut transfer = Download::new(id);
        if transfer.command(Command::Start, SystemTime::now()).is_err() {
            return Task::none();
        }
        let Some(attempt) = transfer.active_attempt() else {
            return Task::none();
        };
        let total = offer.total;
        if transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 0,
                    total: Some(total),
                },
                SystemTime::now(),
            )
            .is_err()
        {
            return Task::none();
        }
        let preview = destination.preview();
        let Some(destination) = preview
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .and_then(|parent| preview.file_name().map(|name| parent.join(name)))
        else {
            return Task::none();
        };
        let draft = self.draft.take().expect("checked draft");
        let offer = draft.native_offer.expect("checked native offer");
        let category = draft
            .category
            .unwrap_or_else(|| self.preferences.classify(&destination));
        let mut entry = Entry {
            transfer,
            name: filename(&destination),
            category,
            description: draft.description,
            path: Some(destination.clone()),
            retained: None,
            telemetry: Telemetry::default(),
            single_attempt: true,
            category_override: draft.category,
        };
        entry.telemetry.start_attempt();
        let history = crate::profile::history::encode_for_save(
            &entry.transfer,
            &entry.name,
            &entry.description,
            None,
            entry.path.as_deref(),
            crate::profile::history::Details {
                category_override: entry.category_override,
                diagnostic: None,
                single_attempt: true,
            },
        );
        self.next_id = next_id;
        let stop = Arc::new(AtomicBool::new(false));
        self.worker.insert(id, stop.clone());
        self.transfer_hosts.insert(id, offer.host.clone());
        self.native_active.insert(id);
        self.entries.push(entry);
        self.selected = Some(id);
        self.selected_by_click = false;
        self.showing_progress = Some(id);
        self.show_progress_details = false;
        self.filter = StatusFilter::All;
        self.category = None;
        self.native_admission = Some(Admission {
            offer,
            id,
            attempt,
            profile,
            destination,
            history,
            stop,
        });
        Task::none()
    }

    pub(crate) fn take_native_admission(&mut self) -> Option<Admission> {
        self.native_admission.take()
    }

    pub(crate) fn native_progress(
        &mut self,
        admission: &Admission,
        received: u64,
    ) -> Task<Message> {
        if !self.native_active.contains(&admission.id) {
            return Task::none();
        }
        self.on_transfer(
            admission.id,
            admission.attempt,
            Notice::Event(Event::Progress {
                attempt: admission.attempt,
                received,
                total: Some(admission.offer.total),
            }),
        )
    }

    pub(crate) fn native_publishing(&mut self, admission: &Admission) -> Task<Message> {
        let progress = self.native_progress(admission, admission.offer.total);
        let publishing = self.on_transfer(admission.id, admission.attempt, Notice::Assembling);
        Task::batch([progress, publishing])
    }

    pub(crate) fn native_admission_failed(
        &mut self,
        admission: &Admission,
        issue: Option<crate::runtime::browser_issue::BrowserIssue>,
    ) -> Task<Message> {
        if !self.native_active.remove(&admission.id) {
            return Task::none();
        }
        if let Some(editor) = self.settings.as_mut() {
            editor.native_transfer_active = !self.native_active.is_empty();
        }
        let _ = self.on_transfer(
            admission.id,
            admission.attempt,
            Notice::SingleAttemptAdmissionFailed,
        );
        // The generic direct attempt handler may reopen a URL form. Native
        // admission is not permission to reconstruct another request.
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.single_attempt && draft.native_offer.is_none())
        {
            self.draft = None;
        }
        if let Some(issue) = issue {
            self.block_browser_launch(issue);
            if !self.has_modal() && !self.shutdown_requested {
                return self.update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
            }
        }
        self.notify_background(crate::runtime::notifications::NotificationKind::ActionRequired);
        Task::none()
    }

    pub(crate) fn native_diagnostic(&mut self, admission: &Admission, diagnostic: Diagnostic) {
        if self.native_active.contains(&admission.id)
            && let Some(entry) = self.entries.iter_mut().find(|entry| {
                entry.transfer.id() == admission.id
                    && entry.transfer.active_attempt() == Some(admission.attempt)
            })
        {
            entry.telemetry.diagnostic = Some(diagnostic);
        }
    }

    pub(crate) fn native_fail(&mut self, admission: &Admission, reason: Failure) -> Task<Message> {
        self.native_active.remove(&admission.id);
        if let Some(editor) = self.settings.as_mut() {
            editor.native_transfer_active = !self.native_active.is_empty();
        }
        self.on_transfer(
            admission.id,
            admission.attempt,
            Notice::Event(Event::Failed {
                attempt: admission.attempt,
                reason,
            }),
        )
    }

    /// Only a sealed local receipt can complete history; a failed history
    /// write leaves the encrypted publication receipt available for recovery.
    pub(crate) fn native_complete(
        &mut self,
        admission: &Admission,
        publication: &NativePublication,
    ) -> (Task<Message>, bool) {
        if publication.total() != admission.offer.total
            || publication.destination() != admission.destination
        {
            return (self.native_fail(admission, Failure::Storage), false);
        }
        let progress = self.native_progress(admission, publication.total());
        self.native_active.remove(&admission.id);
        if let Some(editor) = self.settings.as_mut() {
            editor.native_transfer_active = !self.native_active.is_empty();
        }
        let task = self.on_transfer(
            admission.id,
            admission.attempt,
            Notice::Event(Event::Published(admission.attempt)),
        );
        let saved = self
            .entries
            .iter()
            .find(|entry| {
                entry.transfer.id() == admission.id && entry.transfer.state() == State::Completed
            })
            .is_some_and(|entry| {
                crate::profile::history::save(
                    &admission.profile,
                    &entry.transfer,
                    &entry.name,
                    &entry.description,
                    None,
                    entry.path.as_deref(),
                    crate::profile::history::Details {
                        category_override: entry.category_override,
                        diagnostic: entry.telemetry.diagnostic,
                        single_attempt: true,
                    },
                )
                .is_ok()
            });
        (Task::batch([progress, task]), saved)
    }
}
