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
