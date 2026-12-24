//! Bind credential attempts to their transfer and verified challenge.
use super::*;
impl App {
    pub(in crate::app) fn site_check_needs_access(&self, id: DownloadId) -> bool {
        self.site_auth
            .active
            .get(&id)
            .is_some_and(|active| !active.access_confirmed)
    }

    pub(in crate::app) fn track_site_attempt(&mut self, id: DownloadId, attempt: AttemptId) {
        if let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| {
            prompt.id == id
                && matches!(prompt.phase, PromptPhase::Queued | PromptPhase::Checking(_))
        }) {
            prompt.phase = PromptPhase::Checking(attempt);
        }
    }

    pub(in crate::app) fn confirm_site_access(&mut self, id: DownloadId, attempt: AttemptId) {
        let Some(active) = self.site_auth.active.get_mut(&id) else {
            return;
        };
        active.access_confirmed = true;
        if self
            .site_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.id == id && prompt.phase == PromptPhase::Checking(attempt))
        {
            self.site_prompt = None;
        }
    }

    pub(in crate::app) fn fail_site_verification(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        error: SiteCredentialError,
    ) -> Task<Message> {
        let Some(challenge) = self
            .site_auth
            .active
            .get(&id)
            .filter(|active| !active.access_confirmed)
            .map(|active| active.credential.value.challenge().clone())
        else {
            return Task::none();
        };
        self.park_site_transfer(id, attempt, challenge, Some(error))
    }

    pub(in crate::app) fn site_request_url(
        &self,
        request: &Request,
        id: DownloadId,
    ) -> Option<String> {
        match request {
            Request::New { url, .. }
            | Request::Replace { url, .. }
            | Request::Restart { url, .. } => Some(url.clone()),
            Request::Resume(journal) => {
                // Only the worker-authenticated URL from this checkpoint may
                // bind a parked credential. The public source lookup remains
                // fail closed; the next worker validates this exact binding
                // against the current journal before making any HTTP request.
                if (self.site_auth.waiting.contains_key(&id)
                    || self.site_auth.active.contains_key(&id))
                    && self
                        .profile
                        .as_ref()
                        .is_some_and(|profile| profile.journal(id.0) == *journal)
                    && let Some(url) = self.authenticated_checkpoint_sources.get(&id)
                {
                    return Some(url.clone());
                }
                self.source_for(id)
            }
        }
    }

    pub(in crate::app) fn using_site_credentials(&self, id: DownloadId) -> bool {
        self.site_auth.active.contains_key(&id)
    }

    pub(in crate::app) fn site_transfer_credentials(
        &mut self,
        id: DownloadId,
        request: &Request,
    ) -> Option<SiteCredentials> {
        let url = self.site_request_url(request, id)?;
        let active = self.site_auth.active.get(&id)?;
        if active.bound_url == url {
            Some(active.credential.value.clone())
        } else {
            self.site_auth.active.remove(&id);
            None
        }
    }

    pub(in crate::app) fn park_site_credentials(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        challenge: BasicChallenge,
    ) -> Task<Message> {
        self.park_site_transfer(id, attempt, challenge, None)
    }

    pub(super) fn park_site_transfer(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        challenge: BasicChallenge,
        failure: Option<SiteCredentialError>,
    ) -> Task<Message> {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.transfer.id() == id && e.transfer.active_attempt() == Some(attempt))
        else {
            return Task::none();
        };
        let cancelled = self.requested_stop.remove(&id);
        let command = cancelled.map_or(Command::Pause, stop_command);
        if entry.transfer.command(command, SystemTime::now()).is_err() {
            return Task::none();
        }
        self.worker.remove(&id);
        self.transfer_hosts.remove(&id);
        self.faulted_workers.remove(&id);
        self.retry_at.remove(&id);
        self.retries.remove(&id);
        self.resuming_attempt.remove(&id);
        let active = self.site_auth.active.remove(&id);
        let had_active_credential = active.is_some();
        let scheduled = self.schedule_running.remove(&id);
        let Some(mut request) = self.retry_request.remove(&id) else {
            return Task::none();
        };
        if (matches!(request, Request::New { .. })
            || (matches!(request, Request::Restart { .. })
                && !self.replacement_attempt.contains_key(&id)))
            && !self.awaiting_source(id)
            && self.recoverable.contains(&id)
            && let Some(profile) = &self.profile
        {
            request = Request::Resume(profile.journal(id.0));
        }
        if cancelled.is_some() || self.shutdown_requested {
            return self.finish_delete_if_ready();
        }
        // Do not use a rejected credential or a second candidate automatically.
        let rejected = failure.is_none()
            && active.as_ref().is_some_and(|active| {
                let scope = active.credential.value.challenge();
                covering_scope(scope.origin(), scope.directory(), scope.realm(), &challenge)
            });
        let ready = if let Some(active) = active {
            if rejected {
                self.site_auth.session.retain(|rule| {
                    rule.credentials.challenge() != active.credential.value.challenge()
                });
            }
            // A changed scope requires explicit attention rather than a second
            // automatic credential attempt on the same parked request.
            None
        } else {
            self.site_auth
                .session
                .iter()
                .filter(|rule| {
                    let scope = rule.credentials.challenge();
                    covering_scope(scope.origin(), scope.directory(), scope.realm(), &challenge)
                })
                .max_by_key(|rule| rule.credentials.challenge().directory().len())
                .map(|rule| Credential {
                    value: rule.credentials.clone(),
                    username: rule.username.clone(),
                    save_password: None,
                    remember_session: true,
                    saved_rule_id: rule.linked_rule.clone(),
                })
        };
        let try_session = ready.is_some();
        self.site_auth.waiting.insert(
            id,
            Waiting {
                request,
                challenge: challenge.clone(),
                rejected,
                ready,
            },
        );
        *self.history_projection.borrow_mut() = Default::default();
        if let Some(prompt) = self
            .site_prompt
            .as_mut()
            .filter(|prompt| prompt.id == id && prompt.phase == PromptPhase::Checking(attempt))
        {
            let saved = closest_saved(&self.site_auth.rules, &challenge);
            if !rejected && failure.is_none() {
                // A different protection space is not a rejection of the
                // supplied username, and needs its own explicit decision.
                prompt.username = saved.map_or_else(String::new, |rule| rule.username.clone());
                prompt.remember = false;
            }
            prompt.password.clear();
            prompt.reveal_password = false;
            prompt.phase = PromptPhase::Editing;
            prompt.error = failure.or_else(|| rejected.then_some(SiteCredentialError::Rejected));
            prompt.has_saved = saved.is_some();
            prompt.challenge = challenge;
            let field = if prompt.username.is_empty() {
                crate::ui::dialogs::credentials::USERNAME_FIELD
            } else {
                crate::ui::dialogs::credentials::PASSWORD_FIELD
            };
            return iced::widget::operation::focus(field);
        }
        // If the person closed the form while this attempt ran, leave the
        // job waiting rather than bringing the form back indefinitely.
        if !had_active_credential
            && !scheduled
            && self.showing_progress == Some(id)
            && !self.other_modal()
            && !try_session
        {
            return self.open_site_credentials(id);
        }
        Task::none()
    }

    pub(in crate::app) fn try_ready_site_credentials(&mut self) -> Task<Message> {
        if self.shutdown_requested
            || !self
                .site_auth
                .waiting
                .values()
                .any(|waiting| waiting.ready.is_some())
        {
            return Task::none();
        }
        if self.connection.check_quota().is_err() {
            if let Some(prompt) = self
                .site_prompt
                .as_mut()
                .filter(|prompt| prompt.phase == PromptPhase::Queued)
            {
                if let Some(waiting) = self.site_auth.waiting.get_mut(&prompt.id) {
                    waiting.ready = None;
                }
                prompt.phase = PromptPhase::Editing;
                prompt.error = Some(SiteCredentialError::Capacity);
            }
            return Task::none();
        }
        let mut tasks = Vec::new();
        let mut ids: Vec<_> = self.site_auth.waiting.keys().copied().collect();
        ids.sort_by_key(|id| id.0);
        for id in ids {
            let Some(waiting) = self
                .site_auth
                .waiting
                .get(&id)
                .filter(|waiting| waiting.ready.is_some())
            else {
                continue;
            };
            let Some(url) = self.site_request_url(&waiting.request, id) else {
                continue;
            };
            if !self.has_transfer_slot(&url) {
                continue;
            }
            let scheduled = self.schedule_queue.iter().any(|job| job.id == id.0);
            if scheduled
                && self.schedule_running.len() >= usize::from(self.preferences.max_active_queued)
            {
                continue;
            }
            let Some(entry) = self
                .entries
                .iter_mut()
                .find(|entry| entry.transfer.id() == id)
            else {
                continue;
            };
            if entry
                .transfer
                .command(Command::Resume, SystemTime::now())
                .is_err()
            {
                continue;
            }
            let Some(attempt) = entry.transfer.active_attempt() else {
                continue;
            };
            let Some(mut waiting) = self.site_auth.waiting.remove(&id) else {
                continue;
            };
            let Some(credential) = waiting.ready.take() else {
                continue;
            };
            self.site_auth.active.insert(
                id,
                Active {
                    bound_url: url,
                    credential,
                    accepted: false,
                    access_confirmed: false,
                },
            );
            if scheduled {
                self.schedule_running.insert(id);
            }
            *self.history_projection.borrow_mut() = Default::default();
            tasks.push(self.launch(id, attempt, waiting.request));
        }
        Task::batch(tasks)
    }

    pub(in crate::app) fn site_credential_accepted(&mut self, id: DownloadId) -> Task<Message> {
        let Some(active) = self.site_auth.active.get_mut(&id) else {
            return Task::none();
        };
        if active.accepted {
            return Task::none();
        }
        active.accepted = true;
        let credentials = &mut active.credential;
        let challenge = credentials.value.challenge();
        self.site_auth
            .session
            .retain(|rule| rule.credentials.challenge() != challenge);
        let remembered_rule = credentials.saved_rule_id.as_ref().filter(|id| {
            !self.site_auth.forgetting.contains(*id)
                && self.site_auth.rules.iter().any(|rule| &rule.id == *id)
        });
        if credentials.remember_session
            && (credentials.saved_rule_id.is_none() || remembered_rule.is_some())
        {
            if self.site_auth.session.len() == SITE_RULE_LIMIT {
                self.site_auth.session.remove(0);
            }
            self.site_auth.session.push(SessionRule {
                credentials: credentials.value.clone(),
                username: credentials.username.clone(),
                linked_rule: remembered_rule.cloned().or_else(|| {
                    self.site_auth
                        .rules
                        .iter()
                        .find(|rule| {
                            same_scope(rule, challenge) && rule.username == credentials.username
                        })
                        .map(|rule| rule.id.clone())
                }),
            });
        }
        let Some(password) = credentials.save_password.take() else {
            return Task::none();
        };
        if self.profile.is_none() || self.site_auth.rules.len() >= SITE_RULE_LIMIT {
            self.site_auth.settings_error = true;
            return Task::none();
        }
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let nonce = NEXT_SITE_ACTION.fetch_add(1, Ordering::Relaxed);
        let rule = SiteRule {
            id: format!("site-{}-{now}-{nonce}", std::process::id()),
            origin: challenge.origin().into(),
            directory: challenge.directory().into(),
            realm: challenge.realm().into(),
            username: credentials.username.clone(),
        };
        let key = rule.id.clone();
        site_task(
            move || site_secrets::store(&key, &password).is_ok(),
            move |saved| Message::SitePasswordStored(rule.clone(), saved),
        )
    }

    pub(in crate::app) fn discard_site_credentials(&mut self, id: DownloadId) {
        self.site_auth.waiting.remove(&id);
        self.site_auth.active.remove(&id);
        if self
            .site_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.id == id)
        {
            self.site_prompt = None;
        }
    }

    pub(in crate::app) fn clear_active_site_credentials(&mut self, id: DownloadId) {
        self.site_auth.active.remove(&id);
    }
}
