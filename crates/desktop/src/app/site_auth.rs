use super::*;
use crate::profile::{
    site_rules::{self, SiteRule},
    site_secrets,
};
use radiance_http::{BasicChallenge, SiteCredentials};
use std::sync::atomic::AtomicU64;

const SITE_RULE_LIMIT: usize = 64;
static NEXT_SITE_ACTION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub(crate) enum SiteCredentialError {
    Invalid,
    Rejected,
    Unavailable,
    Capacity,
    VerificationFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PromptPhase {
    Editing,
    Keyring(u64),
    Queued,
    Checking(AttemptId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SiteCredentialStatus {
    Required,
    Checking,
}

impl SiteCredentialStatus {
    pub(crate) fn label(self, language: Language) -> &'static str {
        match (self, language) {
            (Self::Required, Language::Spanish) => "Requiere credenciales",
            (Self::Required, Language::English) => "Credentials required",
            (Self::Checking, Language::Spanish) => "Comprobando credenciales…",
            (Self::Checking, Language::English) => "Checking credentials…",
        }
    }
}

pub(crate) struct SiteCredentialPrompt {
    pub id: DownloadId,
    pub username: String,
    pub password: String,
    pub remember: bool,
    pub remember_session: bool,
    pub reveal_password: bool,
    pub has_saved: bool,
    pub can_save: bool,
    pub error: Option<SiteCredentialError>,
    challenge: BasicChallenge,
    phase: PromptPhase,
    saved_lookup: Option<SiteRule>,
}

impl SiteCredentialPrompt {
    pub(crate) fn busy(&self) -> bool {
        self.phase != PromptPhase::Editing
    }
    pub(crate) fn origin(&self) -> &str {
        self.challenge.origin()
    }
    pub(crate) fn directory(&self) -> &str {
        self.challenge.directory()
    }
    pub(crate) fn realm(&self) -> &str {
        self.challenge.realm()
    }
}

#[derive(Default)]
pub(super) struct SiteAuth {
    waiting: HashMap<DownloadId, Waiting>,
    active: HashMap<DownloadId, Active>,
    session: Vec<SessionRule>,
    rules: Vec<SiteRule>,
    forgetting: HashSet<String>,
    pub(super) settings_error: bool,
    rules_unreadable: bool,
}

struct Waiting {
    request: Request,
    challenge: BasicChallenge,
    rejected: bool,
    ready: Option<Credential>,
}

struct Active {
    bound_url: String,
    credential: Credential,
    accepted: bool,
    access_confirmed: bool,
}

struct Credential {
    value: SiteCredentials,
    username: String,
    save_password: Option<String>,
    remember_session: bool,
    saved_rule_id: Option<String>,
}

struct SessionRule {
    credentials: SiteCredentials,
    username: String,
    linked_rule: Option<String>,
}

fn covering_scope(origin: &str, directory: &str, realm: &str, challenge: &BasicChallenge) -> bool {
    origin == challenge.origin()
        && directory.ends_with('/')
        && challenge.directory().starts_with(directory)
        && realm == challenge.realm()
}

fn closest_saved<'a>(rules: &'a [SiteRule], challenge: &BasicChallenge) -> Option<&'a SiteRule> {
    rules
        .iter()
        .filter(|rule| covering_scope(&rule.origin, &rule.directory, &rule.realm, challenge))
        .max_by_key(|rule| rule.directory.len())
}

fn same_scope(rule: &SiteRule, challenge: &BasicChallenge) -> bool {
    rule.origin == challenge.origin()
        && rule.directory == challenge.directory()
        && rule.realm == challenge.realm()
}

impl App {
    pub(super) fn load_site_auth(profile: Option<&Profile>) -> SiteAuth {
        match profile.map(site_rules::load) {
            Some(Ok(rules)) => SiteAuth {
                rules,
                ..SiteAuth::default()
            },
            Some(Err(_)) => SiteAuth {
                settings_error: true,
                rules_unreadable: true,
                ..SiteAuth::default()
            },
            None => SiteAuth::default(),
        }
    }

    pub(crate) fn site_rules(&self) -> &[SiteRule] {
        &self.site_auth.rules
    }
    pub(crate) fn site_settings_error(&self) -> bool {
        self.site_auth.settings_error
    }
    pub(crate) fn waiting_site_credentials(&self, id: DownloadId) -> bool {
        self.site_auth.waiting.contains_key(&id)
    }

    pub(crate) fn site_credential_status(&self, id: DownloadId) -> Option<SiteCredentialStatus> {
        if self.site_check_needs_access(id) {
            Some(SiteCredentialStatus::Checking)
        } else {
            self.site_auth.waiting.get(&id).map(|waiting| {
                if waiting.ready.is_some() {
                    SiteCredentialStatus::Checking
                } else {
                    SiteCredentialStatus::Required
                }
            })
        }
    }

    pub(super) fn site_check_needs_access(&self, id: DownloadId) -> bool {
        self.site_auth
            .active
            .get(&id)
            .is_some_and(|active| !active.access_confirmed)
    }

    pub(super) fn track_site_attempt(&mut self, id: DownloadId, attempt: AttemptId) {
        if let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| {
            prompt.id == id
                && matches!(prompt.phase, PromptPhase::Queued | PromptPhase::Checking(_))
        }) {
            prompt.phase = PromptPhase::Checking(attempt);
        }
    }

    pub(super) fn confirm_site_access(&mut self, id: DownloadId, attempt: AttemptId) {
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

    pub(super) fn fail_site_verification(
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

    pub(super) fn site_request_url(&self, request: &Request, id: DownloadId) -> Option<String> {
        match request {
            Request::New { url, .. }
            | Request::Replace { url, .. }
            | Request::Restart { url, .. } => Some(url.clone()),
            Request::Resume(_) => self.source_for(id),
        }
    }

    pub(super) fn using_site_credentials(&self, id: DownloadId) -> bool {
        self.site_auth.active.contains_key(&id)
    }

    pub(super) fn site_transfer_credentials(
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

    pub(super) fn park_site_credentials(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        challenge: BasicChallenge,
    ) -> Task<Message> {
        self.park_site_transfer(id, attempt, challenge, None)
    }

    fn park_site_transfer(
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

    pub(super) fn open_site_credentials(&mut self, id: DownloadId) -> Task<Message> {
        if self.shutdown_requested
            || self.site_prompt.is_some()
            || self.picker.is_some()
            || self.settings.is_some()
            || self.draft.is_some()
            || self.delete_prompt.is_some()
            || self.replacement.is_some()
        {
            return Task::none();
        }
        let Some(waiting) = self.site_auth.waiting.get_mut(&id) else {
            return Task::none();
        };
        // An explicit sign-in supersedes a candidate queued automatically
        // from the session, which may be waiting for a connection slot.
        waiting.ready = None;
        let saved = closest_saved(&self.site_auth.rules, &waiting.challenge);
        let field = if saved.is_some() {
            crate::ui::dialogs::credentials::PASSWORD_FIELD
        } else {
            crate::ui::dialogs::credentials::USERNAME_FIELD
        };
        self.site_prompt = Some(SiteCredentialPrompt {
            id,
            username: saved.map_or_else(String::new, |rule| rule.username.clone()),
            password: String::new(),
            remember: false,
            remember_session: true,
            reveal_password: false,
            error: waiting.rejected.then_some(SiteCredentialError::Rejected),
            challenge: waiting.challenge.clone(),
            has_saved: saved.is_some(),
            can_save: self.profile.is_some() && !self.site_auth.rules_unreadable,
            phase: PromptPhase::Editing,
            saved_lookup: None,
        });
        iced::widget::operation::focus(field)
    }

    pub(super) fn edit_site_credentials(&mut self, edit: impl FnOnce(&mut SiteCredentialPrompt)) {
        if let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| !prompt.busy()) {
            edit(prompt);
            prompt.error = None;
        }
    }

    pub(super) fn toggle_site_password(&mut self) {
        if let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| !prompt.busy()) {
            prompt.reveal_password = !prompt.reveal_password;
        }
    }

    pub(super) fn hide_site_password(&mut self) {
        if let Some(prompt) = &mut self.site_prompt {
            prompt.reveal_password = false;
        }
    }

    pub(super) fn submit_site_credentials(&mut self) -> Task<Message> {
        self.queue_site_password(None)
    }

    fn queue_site_password(&mut self, saved: Option<(String, String)>) -> Task<Message> {
        let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| !prompt.busy()) else {
            return Task::none();
        };
        let Some(waiting) = self
            .site_auth
            .waiting
            .get_mut(&prompt.id)
            .filter(|waiting| waiting.challenge == prompt.challenge)
        else {
            return Task::none();
        };
        if self.connection.check_quota().is_err() {
            prompt.error = Some(SiteCredentialError::Capacity);
            return Task::none();
        }
        // Ask the HTTP layer to validate the exact username/password. Masked
        // credentials remain outside the persisted download/queue records.
        let (password, saved_rule_id) = if let Some((key, password)) = saved {
            (password, Some(key))
        } else {
            (prompt.password.clone(), None)
        };
        let save_password = (saved_rule_id.is_none() && prompt.remember && prompt.can_save)
            .then(|| password.clone());
        let Some(value) =
            SiteCredentials::new(waiting.challenge.clone(), prompt.username.clone(), password)
        else {
            prompt.error = Some(SiteCredentialError::Invalid);
            return Task::none();
        };
        waiting.ready = Some(Credential {
            value,
            username: prompt.username.clone(),
            save_password,
            remember_session: prompt.remember_session,
            saved_rule_id,
        });
        prompt.password.clear();
        prompt.reveal_password = false;
        prompt.phase = PromptPhase::Queued;
        prompt.error = None;
        self.try_ready_site_credentials()
    }

    pub(super) fn close_site_credentials(&mut self) -> bool {
        let Some(prompt) = self.site_prompt.take() else {
            return false;
        };
        if prompt.phase == PromptPhase::Queued
            && let Some(waiting) = self.site_auth.waiting.get_mut(&prompt.id)
        {
            waiting.ready = None;
        }
        true
    }

    pub(super) fn use_saved_site_credentials(&mut self) -> Task<Message> {
        let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| !prompt.busy()) else {
            return Task::none();
        };
        // A libsecret lookup may unlock a locked vault; never do this without
        // the user's explicit button press.
        let Some(rule) = closest_saved(&self.site_auth.rules, &prompt.challenge) else {
            return Task::none();
        };
        let key = rule.id.clone();
        let token = NEXT_SITE_ACTION.fetch_add(1, Ordering::Relaxed);
        prompt.saved_lookup = Some(rule.clone());
        prompt.phase = PromptPhase::Keyring(token);
        prompt.reveal_password = false;
        site_task(
            move || site_secrets::lookup(&key).ok().flatten(),
            move |password| Message::SitePasswordLoaded(token, password),
        )
    }

    pub(super) fn site_password_loaded(
        &mut self,
        token: u64,
        password: Option<String>,
    ) -> Task<Message> {
        let Some(prompt) = self
            .site_prompt
            .as_mut()
            .filter(|prompt| prompt.phase == PromptPhase::Keyring(token))
        else {
            return Task::none();
        };
        prompt.phase = PromptPhase::Editing;
        let expected = prompt.saved_lookup.take();
        let Some((rule, password)) = expected.zip(password).filter(|(rule, _)| {
            self.site_auth.rules.contains(rule) && !self.site_auth.forgetting.contains(&rule.id)
        }) else {
            prompt.error = Some(SiteCredentialError::Unavailable);
            return Task::none();
        };
        prompt.username = rule.username;
        prompt.password.clear();
        prompt.remember = false;
        self.queue_site_password(Some((rule.id, password)))
    }

    pub(super) fn try_ready_site_credentials(&mut self) -> Task<Message> {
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

    pub(super) fn site_credential_accepted(&mut self, id: DownloadId) -> Task<Message> {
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

    pub(super) fn site_password_stored(&mut self, rule: SiteRule, saved: bool) -> Task<Message> {
        if !saved {
            self.site_auth.settings_error = true;
            return Task::none();
        }
        let previous = self
            .site_auth
            .rules
            .iter()
            .find(|prior| {
                prior.origin == rule.origin
                    && prior.directory == rule.directory
                    && prior.realm == rule.realm
                    && prior.username == rule.username
            })
            .map(|prior| prior.id.clone());
        let duplicate_account = self.site_auth.rules.iter().any(|prior| {
            prior.origin == rule.origin
                && prior.directory == rule.directory
                && prior.realm == rule.realm
                && prior.username != rule.username
        });
        let mut next = self.site_auth.rules.clone();
        next.retain(|prior| Some(&prior.id) != previous.as_ref());
        next.push(rule.clone());
        // Avoid silently replacing a different account in a security scope.
        let outcome = (!duplicate_account)
            .then(|| {
                self.profile.as_ref().and_then(|profile| {
                    site_rules::save(profile, &self.site_auth.rules, &next).ok()
                })
            })
            .flatten();
        let Some(outcome) = outcome else {
            self.site_auth.settings_error = true;
            return self.erase_site_password(rule.id);
        };
        self.site_auth.rules = next;
        for session in &mut self.site_auth.session {
            if same_scope(&rule, session.credentials.challenge())
                && rule.username == session.username
            {
                session.linked_rule = Some(rule.id.clone());
            }
        }
        match outcome {
            site_rules::SaveOutcome::Durable => {
                previous.map_or_else(Task::none, |key| self.erase_site_password(key))
            }
            site_rules::SaveOutcome::VisibleOnly => {
                // The renamed metadata is visible, but a crash might roll it
                // back. Keep both referenced secrets in that situation.
                self.site_auth.settings_error = true;
                Task::none()
            }
        }
    }

    pub(super) fn forget_site_credentials(&mut self, id: String) -> Task<Message> {
        let Some(rule) = self
            .site_auth
            .rules
            .iter()
            .find(|rule| rule.id == id)
            .cloned()
        else {
            return Task::none();
        };
        if !self.site_auth.forgetting.insert(id.clone()) {
            return Task::none();
        }
        self.revoke_waiting_site_credentials(&rule);
        self.site_auth.settings_error = false;
        let key = id.clone();
        site_task(
            move || site_secrets::forget(&key).is_ok(),
            move |erased| Message::SiteForgetFinished(id.clone(), erased),
        )
    }

    fn revoke_waiting_site_credentials(&mut self, rule: &SiteRule) {
        self.site_auth.session.retain(|session| {
            session.linked_rule.as_ref() != Some(&rule.id)
                && !same_scope(rule, session.credentials.challenge())
        });
        for (id, waiting) in &mut self.site_auth.waiting {
            if waiting.ready.as_ref().is_some_and(|credential| {
                credential.saved_rule_id.as_ref() == Some(&rule.id)
                    || (credential.username == rule.username
                        && same_scope(rule, credential.value.challenge()))
            }) {
                waiting.ready = None;
                if let Some(prompt) = self
                    .site_prompt
                    .as_mut()
                    .filter(|prompt| prompt.id == *id && prompt.phase == PromptPhase::Queued)
                {
                    prompt.phase = PromptPhase::Editing;
                    prompt.error = Some(SiteCredentialError::Unavailable);
                }
            }
        }
    }

    pub(super) fn site_forget_finished(&mut self, id: String, erased: bool) {
        if !self.site_auth.forgetting.remove(&id)
            || !self.site_auth.rules.iter().any(|rule| rule.id == id)
        {
            return;
        }
        if !erased {
            // libsecret clear cannot distinguish an absent item from some
            // locked collections. Retain the reference so the user can retry.
            self.site_auth.settings_error = true;
            return;
        }
        let next: Vec<_> = self
            .site_auth
            .rules
            .iter()
            .filter(|prior| prior.id != id)
            .cloned()
            .collect();
        let Some(outcome) = self
            .profile
            .as_ref()
            .and_then(|profile| site_rules::save(profile, &self.site_auth.rules, &next).ok())
        else {
            self.site_auth.settings_error = true;
            return;
        };
        self.site_auth.settings_error |= matches!(outcome, site_rules::SaveOutcome::VisibleOnly);
        self.site_auth.rules = next;
    }

    fn erase_site_password(&self, id: String) -> Task<Message> {
        site_task(
            move || site_secrets::forget(&id).is_ok(),
            Message::SitePasswordErased,
        )
    }

    pub(super) fn discard_site_credentials(&mut self, id: DownloadId) {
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

    pub(super) fn clear_active_site_credentials(&mut self, id: DownloadId) {
        self.site_auth.active.remove(&id);
    }
}

fn site_task<T: Send + Default + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (send, receive) = iced::futures::channel::oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("radiance-site-keyring".into())
        .spawn(move || {
            let _ = send.send(work());
        });
    Task::perform(async move { receive.await.unwrap_or_default() }, apply)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt_panel(prompt: &SiteCredentialPrompt, size: iced::Size) -> iced::Rectangle {
        use iced::{
            advanced::{Layout, layout, renderer::Headless, widget::Tree},
            futures::FutureExt,
        };
        let renderer = <iced::Renderer as Headless>::new(
            iced::Font::DEFAULT,
            iced::Pixels(16.0),
            Some("tiny-skia"),
        )
        .now_or_never()
        .flatten()
        .expect("CPU renderer");
        let mut modal = crate::ui::dialogs::credentials::prompt(
            prompt,
            Language::Spanish,
            *Appearance::Dark.colors(),
        );
        let mut tree = Tree::new(modal.as_widget());
        let node = modal.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, size),
        );
        // Responsive -> centered backdrop -> modal panel.
        Layout::new(&node)
            .children()
            .next()
            .unwrap()
            .children()
            .next()
            .unwrap()
            .bounds()
    }

    #[test]
    fn scheduled_auth_parks_only_its_job_and_rejected_credentials_never_rearm_it() {
        let mut app = App::with_profile(Engine::Real, None);
        let url = "https://example.test/books/download";
        let challenge = BasicChallenge::from_https_request(url, "Library").unwrap();
        let id = DownloadId(31);
        let other = DownloadId(32);
        for id in [id, other] {
            let mut transfer = Download::new(id);
            transfer.command(Command::Start, SystemTime::now()).unwrap();
            app.entries.push(Entry {
                transfer,
                name: "book.pdf".into(),
                category: Category::Document,
                description: String::new(),
                path: None,
                retained: None,
                telemetry: Telemetry::default(),
                category_override: None,
            });
        }
        let attempt = app.entries[0].transfer.active_attempt().unwrap();
        let request = Request::Replace {
            url: url.into(),
            journal: "/fixture/not-opened".into(),
        };
        app.retry_request.insert(id, request.clone());
        app.schedule_running.extend([id, other]);
        app.worker.insert(id, Arc::default());
        app.transfer_hosts.insert(id, "example.test".into());
        app.entries[0]
            .transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 5,
                    total: Some(10),
                },
                SystemTime::now(),
            )
            .unwrap();
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            Notice::BasicAuthenticationRequired(challenge.clone()),
        ));
        assert_eq!(
            app.entries[0].transfer.state(),
            State::Paused(PauseReason::User)
        );
        assert_eq!(app.entries[0].transfer.progress().received(), 5);
        assert_eq!(app.entries[1].transfer.state(), State::Downloading);
        assert!(!app.schedule_running.contains(&id));
        assert!(app.schedule_running.contains(&other));
        assert!(!app.worker.contains_key(&id));
        assert!(!app.transfer_hosts.contains_key(&id));
        assert!(app.waiting_site_credentials(id));
        assert!(app.site_prompt.is_none());
        assert!(
            matches!(&app.site_auth.waiting[&id].request, Request::Replace {url: queued, ..} if queued == url)
        );
        assert!(app.site_auth.waiting[&id].ready.is_none());
        let _ = app.update(Message::OpenSiteCredentials(id));
        assert_eq!(app.site_prompt.as_ref().unwrap().realm(), "Library");
        app.preferences.max_active_downloads = 1;
        let _ = app.update(Message::SiteUsernameChanged("fixture".into()));
        let _ = app.update(Message::SitePasswordChanged("incorrect".into()));
        let _ = app.update(Message::SiteRememberSessionChanged(false));
        let _ = app.update(Message::ToggleSitePassword);
        let sizes = [iced::Size::new(670.0, 580.0), iced::Size::new(280.0, 320.0)];
        let initial = sizes.map(|size| prompt_panel(app.site_prompt.as_ref().unwrap(), size));
        let _ = app.update(Message::SubmitSiteCredentials);
        let prompt = app
            .site_prompt
            .as_ref()
            .expect("form stays visible on submit");
        assert!(prompt.busy() && !prompt.reveal_password);
        assert_eq!(prompt.username, "fixture");
        assert!(prompt.password.is_empty());
        assert_eq!(sizes.map(|size| prompt_panel(prompt, size)), initial);

        // Drive the credential retry without opening a socket or vault.
        let credential = app.site_auth.waiting.remove(&id).unwrap().ready.unwrap();
        let credentials = credential.value.clone();
        app.entries[0]
            .transfer
            .command(Command::Resume, SystemTime::now())
            .unwrap();
        let next = app.entries[0].transfer.active_attempt().unwrap();
        app.track_site_attempt(id, next);
        app.retry_request.insert(id, request);
        app.site_auth.session.push(SessionRule {
            credentials: credentials.clone(),
            username: "fixture".into(),
            linked_rule: None,
        });
        app.site_auth.active.insert(
            id,
            Active {
                bound_url: url.into(),
                credential,
                accepted: false,
                access_confirmed: false,
            },
        );
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            Notice::BasicAuthenticationRequired(challenge.clone()),
        ));
        assert!(
            !app.waiting_site_credentials(id),
            "a stale attempt cannot park a new worker"
        );
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            Notice::SiteDownloadAccessGranted,
        ));
        assert_eq!(
            app.site_credential_status(id),
            Some(SiteCredentialStatus::Checking)
        );
        assert!(app.site_prompt.as_ref().unwrap().busy());
        let _ = app.update(Message::Transfer(
            id,
            next,
            Notice::DurableOffset {
                received: 5,
                total: 10,
            },
        ));
        assert!(
            app.site_prompt.as_ref().unwrap().busy(),
            "old bytes do not validate this login"
        );
        let _ = app.update(Message::Transfer(
            id,
            next,
            Notice::BasicAuthenticationRequired(challenge),
        ));
        assert!(app.site_auth.waiting[&id].rejected);
        assert!(app.site_auth.waiting[&id].ready.is_none());
        assert!(app.site_auth.session.is_empty());
        let prompt = app
            .site_prompt
            .as_ref()
            .expect("rejection keeps the same form");
        assert_eq!(prompt.username, "fixture");
        assert!(prompt.password.is_empty());
        assert!(!prompt.busy() && !prompt.reveal_password && !prompt.remember_session);
        assert!(matches!(prompt.error, Some(SiteCredentialError::Rejected)));
        assert_eq!(sizes.map(|size| prompt_panel(prompt, size)), initial);

        let _ = app.update(Message::SitePasswordChanged("correction".into()));
        let _ = app.update(Message::SubmitSiteCredentials);
        assert!(app.site_prompt.as_ref().unwrap().busy());
        assert!(app.site_auth.waiting[&id].ready.is_some());
        let _ = app.update(Message::CloseSiteCredentials);
        assert!(app.site_prompt.is_none());
        assert!(app.site_auth.waiting[&id].ready.is_none());
    }

    #[test]
    fn password_visibility_and_session_remember_are_prompt_scoped() {
        let mut app = App::with_profile(Engine::Real, None);
        let url = "https://example.test/library/file";
        let challenge = BasicChallenge::from_https_request(url, "Library").unwrap();
        let id = DownloadId(63);
        app.site_auth.waiting.insert(
            id,
            Waiting {
                request: Request::Replace {
                    url: url.into(),
                    journal: "/fixture/not-opened".into(),
                },
                challenge: challenge.clone(),
                rejected: false,
                ready: None,
            },
        );
        let _ = app.update(Message::OpenSiteCredentials(id));
        let prompt = app.site_prompt.as_ref().unwrap();
        assert!(prompt.remember_session);
        assert!(!prompt.reveal_password);
        assert!(!prompt.can_save);
        let _ = app.update(Message::SitePasswordChanged("fixture-secret".into()));
        let _ = app.update(Message::ToggleSitePassword);
        assert!(app.site_prompt.as_ref().unwrap().reveal_password);
        app.hide_site_password();
        let prompt = app.site_prompt.as_ref().unwrap();
        assert!(!prompt.reveal_password);
        assert_eq!(prompt.password, "fixture-secret");
        let _ = app.update(Message::ToggleSitePassword);
        let _ = app.update(Message::CloseSiteCredentials);
        assert!(app.site_prompt.is_none());
        let _ = app.update(Message::OpenSiteCredentials(id));
        let prompt = app.site_prompt.as_ref().unwrap();
        assert!(!prompt.reveal_password && prompt.password.is_empty());

        // Keep the existing slot full so the explicit submit creates a ready
        // request without opening a socket. Then simulate accepted credentials.
        app.preferences.max_active_downloads = 1;
        let mut transfer = Download::new(DownloadId(64));
        transfer.command(Command::Start, SystemTime::now()).unwrap();
        app.entries.push(Entry {
            transfer,
            name: "other".into(),
            category: Category::Other,
            description: String::new(),
            path: None,
            retained: None,
            telemetry: Telemetry::default(),
            category_override: None,
        });
        for remember in [true, false] {
            let _ = app.update(Message::OpenSiteCredentials(id));
            let _ = app.update(Message::SiteUsernameChanged("fixture".into()));
            let _ = app.update(Message::SitePasswordChanged("fixture-secret".into()));
            let _ = app.update(Message::SiteRememberSessionChanged(remember));
            let _ = app.update(Message::SubmitSiteCredentials);
            let credential = app
                .site_auth
                .waiting
                .get_mut(&id)
                .unwrap()
                .ready
                .take()
                .unwrap();
            assert_eq!(credential.remember_session, remember);
            app.site_auth.active.insert(
                id,
                Active {
                    bound_url: url.into(),
                    credential,
                    accepted: false,
                    access_confirmed: false,
                },
            );
            let mut transfer = Download::new(id);
            transfer.command(Command::Start, SystemTime::now()).unwrap();
            let attempt = transfer.active_attempt().unwrap();
            app.track_site_attempt(id, attempt);
            app.confirm_site_access(id, attempt);
            let _ = app.site_credential_accepted(id);
            assert!(app.site_prompt.is_none());
            assert_eq!(app.site_auth.session.len(), usize::from(remember));
            assert!(app.site_auth.rules.is_empty());
        }
    }

    fn vault_prompt_fixture() -> (App, DownloadId, SiteRule) {
        let mut app = App::with_profile(Engine::Real, None);
        let id = DownloadId(432);
        let url = "https://example.test/books/chapters/one.zip";
        let challenge = BasicChallenge::from_https_request(url, "Books").unwrap();
        let rule = SiteRule {
            id: "saved-slot".into(),
            origin: challenge.origin().into(),
            directory: "/books/".into(),
            realm: challenge.realm().into(),
            username: "account".into(),
        };
        app.site_auth.rules.push(rule.clone());
        app.site_auth.waiting.insert(
            id,
            Waiting {
                request: Request::Replace {
                    url: url.into(),
                    journal: "/not-opened".into(),
                },
                challenge,
                rejected: false,
                ready: None,
            },
        );
        let _ = app.update(Message::OpenSiteCredentials(id));
        let prompt = app.site_prompt.as_mut().unwrap();
        prompt.phase = PromptPhase::Keyring(50);
        prompt.saved_lookup = Some(rule.clone());
        (app, id, rule)
    }

    #[test]
    fn keyring_result_does_not_bind_to_a_replaced_rule_or_reveal_the_secret() {
        let (mut app, id, _) = vault_prompt_fixture();
        app.site_auth.rules[0].username = "switched-account".into();
        let _ = app.update(Message::SitePasswordLoaded(50, Some("vault-secret".into())));
        let prompt = app.site_prompt.as_ref().unwrap();
        assert!(matches!(
            prompt.error,
            Some(SiteCredentialError::Unavailable)
        ));
        assert!(prompt.password.is_empty());
        assert!(app.site_auth.waiting[&id].ready.is_none());

        let (mut app, id, _) = vault_prompt_fixture();
        app.preferences.quota_enabled = true;
        app.configure_connection();
        app.connection
            .restore_quota(Some(radiance_desktop::QuotaSnapshot {
                started_at: SystemTime::now(),
                bytes: u64::from(app.preferences.quota_mb) * 1_000_000,
                warned: false,
            }));
        let _ = app.update(Message::SitePasswordLoaded(50, Some("vault-secret".into())));
        let _ = app.update(Message::ToggleSitePassword);
        let prompt = app.site_prompt.as_ref().unwrap();
        assert!(
            prompt.password.is_empty(),
            "revealing the field cannot reveal a keyring secret"
        );
        assert!(app.site_auth.waiting[&id].ready.is_none());
    }

    #[test]
    fn forgetting_a_parent_rule_revokes_its_queued_child_credential() {
        let (mut app, id, rule) = vault_prompt_fixture();
        let _ = app.update(Message::SitePasswordLoaded(50, Some("vault-secret".into())));
        // There is no live entry or worker, so the credential remains queued.
        assert_eq!(
            app.site_auth.waiting[&id]
                .ready
                .as_ref()
                .unwrap()
                .saved_rule_id
                .as_ref(),
            Some(&rule.id)
        );
        assert_eq!(app.site_prompt.as_ref().unwrap().phase, PromptPhase::Queued);
        app.revoke_waiting_site_credentials(&rule);
        assert!(app.site_auth.waiting[&id].ready.is_none());
        assert_eq!(
            app.site_prompt.as_ref().unwrap().phase,
            PromptPhase::Editing
        );
        assert!(app.site_prompt.as_ref().unwrap().password.is_empty());
    }

    #[test]
    fn failed_keyring_removal_keeps_the_reference_visible() {
        let mut app = App::with_profile(Engine::Real, None);
        let id = "opaque-key".to_owned();
        app.site_auth.rules.push(SiteRule {
            id: id.clone(),
            origin: "https://example.test".into(),
            directory: "/".into(),
            realm: "Library".into(),
            username: "fixture".into(),
        });
        app.site_auth.forgetting.insert(id.clone());
        let _ = app.update(Message::SiteForgetFinished(id.clone(), false));
        assert!(app.site_settings_error());
        assert_eq!(app.site_rules()[0].id, id);
        assert!(app.site_auth.forgetting.is_empty());
    }

    #[test]
    fn site_command_debug_never_contains_secrets() {
        for message in [
            Message::SiteUsernameChanged("fixture-username".into()),
            Message::SitePasswordChanged("fixture-password".into()),
            Message::SitePasswordLoaded(1, Some("fixture-password".into())),
        ] {
            let debug = format!("{message:?}");
            assert!(!debug.contains("fixture"));
        }
    }

    #[test]
    fn site_keyring_completion_without_current_prompt_is_ignored() {
        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.update(Message::SitePasswordLoaded(3, Some("private".into())));
        assert!(app.site_prompt.is_none());
        assert!(app.site_auth.waiting.is_empty());
        assert!(app.site_auth.active.is_empty());
    }
}
