use super::*;

impl App {
    pub fn new(engine: Engine) -> Self {
        if engine == Engine::Real {
            match Profile::system() {
                Ok(profile) => return Self::with_profile(engine, Some(profile)),
                Err(_) => {
                    let mut app = Self::with_profile(engine, None);
                    app.preferences = Preferences::unknown_routing();
                    return app;
                }
            }
        }
        Self::with_profile(engine, None)
    }

    pub(crate) fn with_profile(engine: Engine, profile: Option<Profile>) -> Self {
        let mut next_id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos() as u64);
        let preferences = profile
            .as_ref()
            .map(Preferences::load_for_transfers)
            .unwrap_or_default();
        let connection = ConnectionControl::default();
        connection.configure(connection_limits(&preferences));
        if let Some(profile) = &profile {
            connection.restore_quota(crate::profile::quota::load(profile));
        }
        let mut recoverable = HashSet::new();
        let mut unverified_checkpoints: HashSet<DownloadId> = profile
            .as_ref()
            .and_then(|profile| profile.protected_journals().ok())
            .unwrap_or_default()
            .into_iter()
            .map(DownloadId)
            .collect();
        let mut seen_protected = HashSet::new();
        let mut entries = Vec::new();
        let mut records: HashMap<_, _> = profile
            .as_ref()
            .map(crate::profile::history::read_all)
            .unwrap_or_default()
            .into_iter()
            .collect();
        if let Some(rows) = profile.as_ref().and_then(|profile| profile.recover().ok()) {
            for row in rows {
                let id = DownloadId(row.id);
                let record = records.remove(&id);
                if row.unverified || unverified_checkpoints.contains(&id) {
                    unverified_checkpoints.insert(id);
                    if profile
                        .as_ref()
                        .is_some_and(|profile| crate::profile::history::is_hidden(profile, id))
                    {
                        continue;
                    }
                    next_id = next_id.max(id.0.saturating_add(1));
                    seen_protected.insert(id);
                    let entry =
                        Self::restore_unverified_checkpoint(id, record, Some(&row), &preferences);
                    if entry.transfer.state() != State::Completed {
                        recoverable.insert(id);
                    }
                    entries.push(entry);
                    continue;
                }
                // A fresh request may have allocated its empty checkpoint just
                // before shutdown. No history record and no durable data means
                // there is nothing to resume. Do not unlink files here: another
                // instance may be between retry attempts.
                if !row.completed && row.received == 0 && record.is_none() {
                    next_id = next_id.max(row.id.saturating_add(1));
                    continue;
                }
                if profile
                    .as_ref()
                    .is_some_and(|profile| crate::profile::history::is_hidden(profile, id))
                {
                    continue;
                }
                let terminal_reason = record.as_ref().and_then(|record| match record.state {
                    State::Failed(
                        Failure::SourceChanged
                        | Failure::InvalidResponse
                        | Failure::SourceUnavailable
                        | Failure::TransientNetwork,
                    ) => Some(record.state),
                    _ => None,
                });
                let last_attempt = record
                    .as_ref()
                    .and_then(|record| record.last_attempt)
                    .or(row.timestamp);
                let pause = match record.as_ref().map(|record| record.state) {
                    Some(State::Paused(reason)) => reason,
                    _ => PauseReason::Shutdown,
                };
                let transfer = if !row.completed
                    && let Some(state) = terminal_reason
                {
                    Download::restore_history(
                        id,
                        row.received,
                        Some(row.total),
                        last_attempt,
                        state,
                    )
                } else {
                    Download::restore_checkpoint(
                        id,
                        row.received,
                        row.total,
                        last_attempt,
                        row.completed,
                        pause,
                    )
                };
                let Ok(transfer) = transfer else { continue };
                next_id = next_id.max(row.id.saturating_add(1));
                if !row.completed {
                    recoverable.insert(id);
                }
                entries.push(Entry {
                    transfer,
                    name: filename(&row.destination),
                    category: record
                        .as_ref()
                        .and_then(|record| record.details.category_override)
                        .unwrap_or_else(|| preferences.classify(&row.destination)),
                    single_attempt: record
                        .as_ref()
                        .is_some_and(|record| record.details.single_attempt),
                    category_override: record
                        .as_ref()
                        .and_then(|record| record.details.category_override),
                    telemetry: {
                        let mut telemetry = Telemetry::restored(
                            Some(row.received),
                            record.as_ref().and_then(|record| record.details.diagnostic),
                        );
                        telemetry.segmented = row.segmented;
                        telemetry
                    },
                    path: Some(row.destination),
                    retained: record.as_ref().and_then(|record| record.retained.clone()),
                    description: record.map_or_else(String::new, |record| record.description),
                });
            }
        }
        // A damaged or unavailable public header can omit its discovery
        // hint. Preserve the locked row (including prior history if any)
        // instead of treating it as an ordinary/completed download.
        for &id in &unverified_checkpoints {
            if seen_protected.contains(&id)
                || profile
                    .as_ref()
                    .is_some_and(|profile| crate::profile::history::is_hidden(profile, id))
            {
                records.remove(&id);
                continue;
            }
            next_id = next_id.max(id.0.saturating_add(1));
            let entry =
                Self::restore_unverified_checkpoint(id, records.remove(&id), None, &preferences);
            if entry.transfer.state() != State::Completed {
                recoverable.insert(id);
            }
            entries.push(entry);
        }
        for (id, record) in records {
            if profile
                .as_ref()
                .is_some_and(|profile| crate::profile::history::is_hidden(profile, id))
            {
                continue;
            }
            let uncertain = record.details.single_attempt && record.state == State::Pending;
            let state = if uncertain {
                // The final rename may have succeeded just before the crash.
                // Without a publication receipt, never invent ownership or
                // authorize deleting a guessed destination.
                State::Failed(Failure::Storage)
            } else if record.state == State::Pending {
                State::Paused(PauseReason::Shutdown)
            } else {
                record.state
            };
            let Ok(transfer) = Download::restore_history(
                id,
                record.received,
                record.total,
                record.last_attempt,
                state,
            ) else {
                continue;
            };
            next_id = next_id.max(id.0.saturating_add(1));
            entries.push(Entry {
                transfer,
                category: record.details.category_override.unwrap_or_else(|| {
                    preferences.classify(
                        record
                            .destination
                            .as_deref()
                            .unwrap_or_else(|| Path::new(&record.name)),
                    )
                }),
                single_attempt: record.details.single_attempt,
                category_override: record.details.category_override,
                telemetry: Telemetry::restored(
                    (state == State::Completed).then_some(record.received),
                    record.details.diagnostic,
                ),
                name: record.name,
                description: record.description,
                path: if uncertain { None } else { record.destination },
                retained: if uncertain { None } else { record.retained },
            });
        }
        entries.sort_unstable_by_key(|entry| entry.transfer.id().0);
        let mut schedule_owner = profile
            .as_ref()
            .and_then(|profile| crate::profile::scheduled::acquire_owner(profile).ok());
        let mut schedule_queue = Vec::new();
        let mut schedule_write_error = false;
        if let (Some(profile), Some(_)) = (&profile, &schedule_owner) {
            match crate::profile::scheduled::load(profile) {
                Ok(mut items) => {
                    for job in &items {
                        next_id = next_id.max(job.id.saturating_add(1));
                    }
                    let mut pending = items.clone();
                    super::scheduled::reconcile_scheduled(&mut pending, &entries, &mut next_id);
                    if pending != items {
                        if crate::profile::scheduled::save(profile, &items, &pending).is_ok() {
                            items = pending;
                        } else {
                            schedule_write_error = true;
                        }
                    }
                    schedule_queue = items;
                }
                Err(_) => {
                    schedule_owner = None;
                }
            }
        }
        let site_auth = Self::load_site_auth(profile.as_ref());
        let presentation = super::presentation::PresentationResources::builtin();
        Self {
            engine,
            graphics: crate::graphics::Backend::Software,
            language: presentation.language(preferences.language.as_ref()),
            appearance: AppearanceState::from_resource(
                presentation.theme(preferences.theme.as_ref()),
            ),
            presentation,
            presentation_generation: 0,
            presentation_refresh: Default::default(),
            filter: StatusFilter::All,
            category: None,
            draft: None,
            modal_serial: 0,
            schedule_editor: None,
            schedule_editor_invalid: false,
            showing_scheduled: false,
            schedule_queue,
            schedule_write_error,
            schedule_labels: HashMap::new(),
            schedule_label_generation: 0,
            schedule_owner,
            schedule_running: HashSet::new(),
            schedule_name_in_flight: None,
            schedule_name_attempted: HashSet::new(),
            entries,
            selected: None,
            selected_by_click: false,
            showing_properties: false,
            showing_progress: None,
            show_progress_details: false,
            delete_prompt: None,
            replacement: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            replacement_waiting: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            replacement_waiting_origin: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_offer_pending: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_offer_unmatched: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            replacement_context: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            replacement_contexts: HashMap::new(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_origins: HashMap::new(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            native_admission: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            native_active: Default::default(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            native_recovering: Default::default(),
            settings: None,
            picker: None,
            browser_upload_result: None,
            chosen_folders: Vec::new(),
            preferences,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_panel: BrowserPanelMode::default(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_host_failed: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_gpu_fallback: false,
            browser_deletion: Default::default(),
            browser_access: Default::default(),
            // The browser catalog may require Secret Service and may replay a
            // pending deletion. Do not access it for ordinary transfers.
            browser_profiles: (profile.is_none() && engine != Engine::Real)
                .then(radiance_browser::ProfileCatalog::default),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_temporary_session: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_has_protected_host: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_has_temporary_host: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_replacement_navigation: None,
            proxy_credentials: proxy::ProxySession::default(),
            connection,
            notifications: notifications::State::default(),
            notification_sounds: profile.as_ref().map_or_else(
                Default::default,
                crate::profile::notification_sounds::NotificationSounds::load,
            ),
            sound_import: Default::default(),
            tray: tray::State::default(),
            query: String::new(),
            history_scroll_y: Cell::default(),
            history_projection: RefCell::default(),
            history_labels: RefCell::default(),
            sort: SortColumn::default(),
            descending: true,
            profile,
            recoverable,
            unverified_checkpoints,
            authenticated_checkpoint_sources: HashMap::new(),
            retries: HashMap::new(),
            shutdown_requested: false,
            worker: HashMap::new(),
            transfer_hosts: HashMap::new(),
            faulted_workers: HashSet::new(),
            retry_request: HashMap::new(),
            retry_at: HashMap::new(),
            pending_source: HashMap::new(),
            site_auth,
            site_prompt: None,
            requested_stop: HashMap::new(),
            replacement_attempt: HashMap::new(),
            resuming_attempt: HashSet::new(),
            sources: HashMap::new(),
            browser_contexts: HashMap::new(),
            original_sources: HashMap::new(),
            source_actions: source_actions::State::default(),
            completed_files: HashMap::new(),
            next_id,
        }
    }
}

impl App {
    fn restore_unverified_checkpoint(
        id: DownloadId,
        record: Option<crate::profile::history::Record>,
        hint: Option<&radiance_desktop::resume::RecoveredRow>,
        preferences: &Preferences,
    ) -> Entry {
        // Public hints are presentation only. A completed ordinary history
        // record is independently sufficient to retain its completed display;
        // the unauthenticated journal hint is never a publication decision.
        let received = record.as_ref().map_or(0, |record| record.received);
        let completed = record.as_ref().is_some_and(|record| {
            record.state == State::Completed && record.total == Some(received)
        });
        // Unfinished records must accept the first authenticated durable
        // offset, even if it disagrees with the advisory history.
        let total = completed.then_some(received);
        let last_attempt = record
            .as_ref()
            .and_then(|record| record.last_attempt)
            .or_else(|| hint.and_then(|hint| hint.timestamp));
        let name = record
            .as_ref()
            .map(|record| record.name.clone())
            .or_else(|| hint.map(|hint| filename(&hint.destination)))
            .unwrap_or_else(|| id.0.to_string());
        let category_override = record
            .as_ref()
            .and_then(|record| record.details.category_override);
        let transfer = Download::restore_history(
            id,
            received,
            total,
            last_attempt,
            if completed {
                State::Completed
            } else {
                State::Paused(PauseReason::Shutdown)
            },
        )
        .expect("bounded unverified display progress");
        Entry {
            transfer,
            name: name.clone(),
            category: category_override.unwrap_or_else(|| preferences.classify(Path::new(&name))),
            category_override,
            single_attempt: record
                .as_ref()
                .is_some_and(|record| record.details.single_attempt),
            telemetry: Telemetry::restored(
                Some(received),
                record.as_ref().and_then(|record| record.details.diagnostic),
            ),
            // Only a completed history entry may retain its conventional
            // destination for read-only file actions. Incomplete hints and
            // unauthenticated journal paths cannot authorize file actions.
            path: if completed {
                record
                    .as_ref()
                    .and_then(|record| record.destination.clone())
            } else {
                None
            },
            retained: None,
            description: record.map_or_else(String::new, |record| record.description),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_recovery_preserves_completed_history_but_never_trusts_hint() {
        let id = DownloadId(42);
        let hint = radiance_desktop::resume::RecoveredRow {
            id: id.0,
            destination: PathBuf::from("/tmp/untrusted-foreign.bin"),
            received: 900,
            total: 900,
            completed: true,
            segmented: false,
            unverified: true,
            timestamp: None,
        };
        let history = |state| crate::profile::history::Record {
            name: "verified-name.zip".into(),
            description: "conventional history".into(),
            received: 100,
            total: Some(100),
            last_attempt: None,
            state,
            destination: Some(PathBuf::from("/tmp/history-destination.zip")),
            retained: Some(PathBuf::from("/tmp/old-partial.zip")),
            details: Default::default(),
        };
        let preferences = Preferences::default();
        let completed = App::restore_unverified_checkpoint(
            id,
            Some(history(State::Completed)),
            Some(&hint),
            &preferences,
        );
        assert_eq!(completed.transfer.state(), State::Completed);
        assert_eq!(completed.transfer.progress().received(), 100);
        assert_eq!(
            completed.path,
            Some(PathBuf::from("/tmp/history-destination.zip"))
        );
        assert!(completed.retained.is_none());

        let partial = App::restore_unverified_checkpoint(
            id,
            Some(history(State::Paused(PauseReason::Shutdown))),
            Some(&hint),
            &preferences,
        );
        assert_eq!(
            partial.transfer.state(),
            State::Paused(PauseReason::Shutdown)
        );
        assert!(partial.transfer.progress().total().is_none());
        assert!(partial.path.is_none() && partial.retained.is_none());

        let forged = App::restore_unverified_checkpoint(id, None, Some(&hint), &preferences);
        assert_eq!(
            forged.transfer.state(),
            State::Paused(PauseReason::Shutdown)
        );
        assert_eq!(forged.transfer.progress().received(), 0);
        assert!(forged.transfer.progress().total().is_none());
        assert!(forged.path.is_none() && forged.retained.is_none());
    }
}
