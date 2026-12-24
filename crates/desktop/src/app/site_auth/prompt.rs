//! Collect credentials and revalidate asynchronous keyring replies.
use super::*;
impl App {
    pub(in crate::app) fn open_site_credentials(&mut self, id: DownloadId) -> Task<Message> {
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

    pub(in crate::app) fn edit_site_credentials(
        &mut self,
        edit: impl FnOnce(&mut SiteCredentialPrompt),
    ) {
        if let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| !prompt.busy()) {
            edit(prompt);
            prompt.error = None;
        }
    }

    pub(in crate::app) fn toggle_site_password(&mut self) {
        if let Some(prompt) = self.site_prompt.as_mut().filter(|prompt| !prompt.busy()) {
            prompt.reveal_password = !prompt.reveal_password;
        }
    }

    pub(in crate::app) fn hide_site_password(&mut self) {
        if let Some(prompt) = &mut self.site_prompt {
            prompt.reveal_password = false;
        }
    }

    pub(in crate::app) fn submit_site_credentials(&mut self) -> Task<Message> {
        self.queue_site_password(None)
    }

    pub(super) fn queue_site_password(&mut self, saved: Option<(String, String)>) -> Task<Message> {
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

    pub(in crate::app) fn close_site_credentials(&mut self) -> bool {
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

    pub(in crate::app) fn use_saved_site_credentials(&mut self) -> Task<Message> {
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

    pub(in crate::app) fn site_password_loaded(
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
}
