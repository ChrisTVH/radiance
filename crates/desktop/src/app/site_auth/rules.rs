//! Match, persist and revoke saved site credential scopes.
use super::*;
pub(super) fn covering_scope(
    origin: &str,
    directory: &str,
    realm: &str,
    challenge: &BasicChallenge,
) -> bool {
    origin == challenge.origin()
        && directory.ends_with('/')
        && challenge.directory().starts_with(directory)
        && realm == challenge.realm()
}

pub(super) fn closest_saved<'a>(
    rules: &'a [SiteRule],
    challenge: &BasicChallenge,
) -> Option<&'a SiteRule> {
    rules
        .iter()
        .filter(|rule| covering_scope(&rule.origin, &rule.directory, &rule.realm, challenge))
        .max_by_key(|rule| rule.directory.len())
}

pub(super) fn same_scope(rule: &SiteRule, challenge: &BasicChallenge) -> bool {
    rule.origin == challenge.origin()
        && rule.directory == challenge.directory()
        && rule.realm == challenge.realm()
}

impl App {
    pub(in crate::app) fn site_password_stored(
        &mut self,
        rule: SiteRule,
        saved: bool,
    ) -> Task<Message> {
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

    pub(in crate::app) fn forget_site_credentials(&mut self, id: String) -> Task<Message> {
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

    pub(super) fn revoke_waiting_site_credentials(&mut self, rule: &SiteRule) {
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

    pub(in crate::app) fn site_forget_finished(&mut self, id: String, erased: bool) {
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

    pub(super) fn erase_site_password(&self, id: String) -> Task<Message> {
        site_task(
            move || site_secrets::forget(&id).is_ok(),
            Message::SitePasswordErased,
        )
    }
}
