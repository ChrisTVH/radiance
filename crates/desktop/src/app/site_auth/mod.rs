mod prompt;
mod rules;
#[cfg(test)]
mod tests;
mod transfers;
use super::*;
use crate::profile::{
    site_rules::{self, SiteRule},
    site_secrets,
};
use radiance_http::{BasicChallenge, SiteCredentials};
use rules::{closest_saved, covering_scope, same_scope};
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
