//! Present a captured browser request through the ordinary download form.
use super::*;
use radiance_desktop::browser_bridge::{BrowserOrigin, DownloadOffer};

impl App {
    pub(super) fn begin_browser_replacement(&mut self) -> Task<Message> {
        if !self.browser_enabled()
            || self.shutdown_requested
            || self.replacement_waiting.is_some()
            || self
                .replacement
                .as_ref()
                .is_some_and(|prompt| self.protected_checkpoint_unverified(prompt.id))
        {
            return Task::none();
        }
        let origin_busy = self.browser_access.busy() && !self.browser_catalog_loading();
        let Some(prompt) = self.replacement.as_mut() else {
            return Task::none();
        };
        if prompt.browser_catalog_loading
            || prompt.restart_reason.is_some()
            || !self.entries.iter().any(|entry| {
                entry.transfer.id() == prompt.id && is_manually_resumable(entry.transfer.state())
            })
        {
            return Task::none();
        }
        let id = prompt.id;
        let retry = prompt.browser_catalog_unavailable;

        // A temporary helper must never receive a protected replacement.
        if self.browser_has_temporary_host
            || (self.browser_temporary_session && self.browser_panel != BrowserPanelMode::Hidden)
            || self.browser_deletion.busy()
            || origin_busy
        {
            prompt.browser_catalog_unavailable = true;
            return Task::none();
        }
        prompt.browser_catalog_loading = true;
        if self.browser_catalog_available() {
            return self.finish_catalog_for_replacement(id, true);
        }
        if self.profile.is_none() {
            return self.finish_catalog_for_replacement(id, false);
        }
        let job = self
            .start_browser_catalog_read(super::browser_security::Intent::Replacement(id), retry);
        if !self.browser_catalog_loading() {
            return self.finish_catalog_for_replacement(id, false);
        }
        job.map_or_else(Task::none, |job| Task::future(job.run()))
    }

    pub(super) fn finish_catalog_for_replacement(
        &mut self,
        id: DownloadId,
        success: bool,
    ) -> Task<Message> {
        if self
            .replacement
            .as_ref()
            .is_none_or(|prompt| prompt.id != id || !prompt.browser_catalog_loading)
        {
            return Task::none();
        }
        if !success
            || self.shutdown_requested
            || !self.browser_enabled()
            || self.browser_has_temporary_host
        {
            self.finish_replacement_origin(id, Err(()));
            return Task::none();
        }
        if let Some(origin) = self.browser_origins.get(&id).cloned() {
            self.finish_replacement_origin(id, Ok(Some(origin)));
            return Task::none();
        }
        if self.profile.is_some() {
            return self.start_browser_origin_read(id);
        }
        self.finish_replacement_origin(id, Ok(None));
        Task::none()
    }

    pub(super) fn finish_replacement_origin(
        &mut self,
        id: DownloadId,
        result: Result<Option<BrowserOrigin>, ()>,
    ) {
        if self.replacement.as_ref().is_none_or(|prompt| {
            prompt.id != id || !prompt.browser_catalog_loading || prompt.restart_reason.is_some()
        }) {
            return;
        }
        let mut prompt = self.replacement.take().expect("matching replacement");
        prompt.browser_catalog_loading = false;
        if self.shutdown_requested
            || !self.browser_enabled()
            || self.browser_has_temporary_host
            || !self.browser_catalog_available()
            || self.protected_checkpoint_unverified(id)
            || !self.entries.iter().any(|entry| {
                entry.transfer.id() == id && is_manually_resumable(entry.transfer.state())
            })
        {
            prompt.browser_catalog_unavailable = true;
            self.replacement = Some(prompt);
            return;
        }
        let Ok(origin) = result else {
            // Unreadable protected provenance is not a legacy origin-less link.
            prompt.browser_catalog_unavailable = true;
            self.replacement = Some(prompt);
            return;
        };
        prompt.browser_catalog_unavailable = false;
        self.replacement_contexts.remove(&prompt.id);
        self.replacement_context = None;
        self.showing_progress = None;
        self.showing_properties = false;
        self.browser_temporary_session = false;
        self.browser_panel = BrowserPanelMode::Split;
        self.replacement_waiting = Some(prompt);
        self.replacement_waiting_origin = origin.clone();
        self.browser_replacement_navigation = origin;
    }

    pub(crate) fn take_replacement_navigation(&mut self) -> Option<BrowserOrigin> {
        self.browser_replacement_navigation.take()
    }

    pub(crate) fn cancel_browser_replacement(&mut self) -> Task<Message> {
        self.cancel_browser_offer_check();
        self.replacement_waiting_origin = None;
        let Some(prompt) = self.replacement_waiting.take() else {
            return Task::none();
        };
        if !self.has_modal()
            && !self.shutdown_requested
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == prompt.id && is_manually_resumable(entry.transfer.state())
            })
        {
            self.replacement = Some(prompt);
            return iced::widget::operation::focus(
                crate::ui::dialogs::management::REPLACEMENT_FIELD,
            );
        }
        Task::none()
    }

    pub(super) fn replacement_capture_allowed(&self, id: DownloadId) -> bool {
        !self.has_modal()
            && !self.shutdown_requested
            && self.browser_enabled()
            && self.browser_panel != BrowserPanelMode::Hidden
            && self.browser_catalog_available()
            && !self.browser_has_temporary_host
            && !self.browser_temporary_session
            && !self.protected_checkpoint_unverified(id)
            && self
                .replacement_waiting
                .as_ref()
                .is_some_and(|waiting| waiting.id == id)
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == id && is_manually_resumable(entry.transfer.state())
            })
    }

    fn offer_matches_capture(&self, offer: &DownloadOffer) -> bool {
        let Some(waiting) = &self.replacement_waiting else {
            return false;
        };
        if let Some(source) = &self.replacement_waiting_origin
            && offer.origin.as_ref().is_none_or(|fresh| {
                source.page != fresh.page
                    || source.profile_id != fresh.profile_id
                    || source.profile_mode != fresh.profile_mode
            })
        {
            return false;
        }
        let expected = self
            .replacement_waiting_origin
            .as_ref()
            .map_or(waiting.name.as_str(), |source| source.suggested.as_str());
        // Unrelated offers remain ordinary downloads, without touching
        // the encrypted origin or waiting for a keyring.
        safe_suggestion(&offer.suggested) == expected
    }

    pub(crate) fn offer_browser_replacement(
        &mut self,
        offer: &DownloadOffer,
    ) -> Option<Task<Message>> {
        let id = self.replacement_waiting.as_ref()?.id;
        if !self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && is_manually_resumable(entry.transfer.state()))
        {
            self.replacement_waiting = None;
            self.replacement_waiting_origin = None;
            self.cancel_browser_offer_check();
            return None;
        }
        if !self.replacement_capture_allowed(id)
            || !self.offer_matches_capture(offer)
            || offer.context().is_none()
            || self.browser_access.busy()
            || self.browser_deletion.busy()
        {
            return None;
        }
        if self.profile.is_some() {
            // Even a cached initial origin must be revalidated against
            // durable provenance before a native offer becomes a suggestion.
            return self.start_browser_offer_read(id, offer.clone());
        }
        // Profile-less synthetic/volatile state has no durable provenance.
        let result = Ok(self.browser_origins.get(&id).cloned());
        self.accept_revalidated_browser_offer(id, offer, result)
            .then(Task::none)
    }

    pub(super) fn accept_revalidated_browser_offer(
        &mut self,
        id: DownloadId,
        offer: &DownloadOffer,
        result: Result<Option<BrowserOrigin>, ()>,
    ) -> bool {
        if !self.replacement_capture_allowed(id) || !self.offer_matches_capture(offer) {
            return false;
        }
        // Losing or changing provenance is not permission to use a
        // filename-only match. Match the complete authenticated snapshot,
        // including its expected suggested name, at both ends of the wait.
        if result.as_ref().ok() != Some(&self.replacement_waiting_origin)
            || self
                .browser_origins
                .get(&id)
                .is_some_and(|cached| Some(cached) != self.replacement_waiting_origin.as_ref())
        {
            return false;
        }
        let Some(context) = offer.context() else {
            return false;
        };
        let mut prompt = self
            .replacement_waiting
            .take()
            .expect("matching waiting capture");
        self.replacement_waiting_origin = None;
        prompt.url = offer.url.clone();
        prompt.invalid = false;
        prompt.browser_suggested = Some(safe_suggestion(&offer.suggested));
        self.replacement_context = Some(context);
        self.replacement = Some(prompt);
        // A fresh offer is a suggestion, not permission to resume or restart.
        true
    }

    pub(crate) fn take_unmatched_browser_offer(&mut self) -> Option<DownloadOffer> {
        self.browser_offer_unmatched.take()
    }

    pub(crate) fn browser_offer_pending(&self) -> bool {
        self.browser_offer_pending.is_some() || self.browser_offer_unmatched.is_some()
    }

    pub(super) fn discard_replacement_context(&mut self) {
        self.replacement_context = None;
        if let Some(prompt) = &self.replacement {
            self.replacement_contexts.remove(&prompt.id);
        }
    }

    pub(super) fn use_replacement_context(&mut self, id: DownloadId) {
        if let Some(context) = self.replacement_context.take() {
            self.replacement_contexts.insert(id, context);
        }
    }

    pub(super) fn commit_browser_replacement_context(&mut self, id: DownloadId) {
        if let Some(context) = self.replacement_contexts.remove(&id) {
            self.browser_contexts.insert(id, context);
        }
    }

    pub(crate) fn open_browser_download(&mut self, offer: DownloadOffer) -> Task<Message> {
        if self.shutdown_requested
            || self.has_modal()
            || !crate::profile::sources::valid_url(&offer.url)
        {
            return Task::none();
        }
        let Some(context) = offer.context() else {
            return Task::none();
        };
        let mut draft = Draft {
            url: offer.url,
            browser_filename: Some(safe_suggestion(&offer.suggested)),
            browser_context: Some(context),
            browser_origin: offer.origin,
            schedule_available: self.schedule_owner.is_some(),
            ..Draft::default()
        };
        destination::refresh_draft_folder(&mut draft, &self.preferences, self.category);
        let field = draft.focus_field();
        self.draft = Some(draft);
        Task::batch([
            self.refresh_draft_destination_preview(),
            iced::widget::operation::focus(field),
        ])
    }
}

fn safe_suggestion(raw: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name = String::new();
    for ch in leaf.chars() {
        if name.len() + ch.len_utf8() > 180 {
            break;
        }
        if !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            name.push(ch);
        }
    }
    let name = name
        .trim()
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    if matches!(name, "" | "~" | "|") {
        "download".into()
    } else {
        name.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OLD: &str = "https://example.test/file?token=expired";
    const FRESH: &str = "https://example.test/file?token=renewed";

    fn begin(app: &mut App) -> Option<BrowserOrigin> {
        super::super::browser_security::drive_catalog_message(app, Message::BrowseReplacement);
        app.take_replacement_navigation()
    }

    fn origin() -> BrowserOrigin {
        BrowserOrigin {
            page: "https://example.test/share".into(),
            suggested: "original.zip".into(),
            profile_id: Some(3),
            profile_mode: radiance_browser::ProfileMode::Persistent,
        }
    }

    fn fixture() -> (App, DownloadId) {
        let mut app = App::with_profile(Engine::Real, None);
        app.browser_profiles = Some(Default::default());
        let id = DownloadId(48);
        app.entries.push(Entry {
            transfer: Download::restore_history(
                id,
                75,
                Some(100),
                None,
                State::Failed(Failure::SourceUnavailable),
            )
            .unwrap(),
            name: "renamed.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: Some("/tmp/renamed.zip".into()),
            retained: None,
            telemetry: Telemetry::default(),
            single_attempt: false,
            category_override: None,
        });
        app.browser_origins.insert(id, origin());
        app.browser_contexts.insert(
            id,
            radiance_http::BrowserRequestContext::new(OLD, None, None, Some("old=private"))
                .unwrap(),
        );
        let _ = app.open_replacement(id);
        (app, id)
    }

    fn offer() -> DownloadOffer {
        DownloadOffer {
            url: FRESH.into(),
            suggested: "original.zip".into(),
            origin: Some(origin()),
            user_agent: None,
            referer: None,
            cookie: Some("fresh=private".into()),
        }
    }

    #[test]
    fn replacement_waits_for_a_matching_offer_and_explicit_confirmation() {
        let (mut app, id) = fixture();
        assert_eq!(begin(&mut app), Some(origin()));
        assert!(!app.has_modal());
        assert_eq!(app.browser_panel, BrowserPanelMode::Split);
        let mut wrong = offer();
        wrong.suggested = "other.zip".into();
        assert!(app.offer_browser_replacement(&wrong).is_none());
        wrong.suggested = "original.zip".into();
        wrong.origin.as_mut().unwrap().profile_id = Some(4);
        assert!(app.offer_browser_replacement(&wrong).is_none());
        assert!(app.offer_browser_replacement(&offer()).is_some());
        assert_eq!(app.replacement.as_ref().unwrap().url, FRESH);
        assert_eq!(app.replacement.as_ref().unwrap().id, id);
        assert!(app.browser_contexts[&id].matches(OLD));
        assert!(app.replacement_context.as_ref().unwrap().matches(FRESH));
        assert!(!app.active());
        assert_eq!(app.entries[0].transfer.progress().received(), 75);
        let _ = app.update(Message::ReplacementChanged(
            "https://example.test/manual".into(),
        ));
        assert!(app.replacement_context.is_none());
        assert!(
            app.replacement
                .as_ref()
                .unwrap()
                .browser_suggested
                .is_none()
        );
        assert!(app.browser_contexts[&id].matches(OLD));
    }

    #[test]
    fn cancellation_and_disabled_browser_leave_original_download_untouched() {
        let (mut app, id) = fixture();
        app.preferences.browser_enabled = false;
        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_none());
        assert!(app.replacement.is_some());
        app.preferences.browser_enabled = true;
        assert!(begin(&mut app).is_some());
        let _ = app.cancel_browser_replacement();
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.replacement.as_ref().unwrap().id, id);
        assert!(app.offer_browser_replacement(&offer()).is_none());
        assert!(app.browser_contexts[&id].matches(OLD));
        assert_eq!(app.entries[0].transfer.progress().received(), 75);
    }

    #[test]
    fn legacy_download_can_capture_manually_without_stored_origin() {
        let (mut app, id) = fixture();
        app.browser_origins.remove(&id);
        let mut fresh = offer();
        fresh.suggested = "renamed.zip".into();
        fresh.origin = None;
        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_some());
        assert!(app.offer_browser_replacement(&fresh).is_some());
        let _ = app.update(Message::CloseAdd);
        assert!(app.replacement_context.is_none());
        assert!(app.browser_contexts[&id].matches(OLD));
    }

    #[test]
    fn unreadable_provenance_never_enables_filename_only_capture() {
        let root = std::env::temp_dir().join(format!(
            "radiance-replacement-provenance-{}",
            std::process::id()
        ));
        let (mut app, id) = fixture();
        let profile = Profile::open(&root).unwrap();
        let marker = profile.directory().join(format!("{}.browser-source", id.0));
        std::fs::write(&marker, b"invalid marker").unwrap();
        app.profile = Some(profile);
        app.browser_profiles = None;
        app.browser_origins.remove(&id);
        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.replacement.as_ref().unwrap().id, id);
        std::fs::remove_file(&marker).unwrap();
        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_some());
        std::fs::write(marker, b"invalid marker").unwrap();
        let mut fresh = offer();
        fresh.suggested = "renamed.zip".into();
        let task = app
            .offer_browser_replacement(&fresh)
            .expect("deferred revalidation");
        assert!(app.browser_offer_checking());
        assert!(app.replacement.is_none());
        super::super::browser_security::drive_catalog_task(&mut app, task);
        assert!(app.replacement_context.is_none());
        assert!(app.replacement_waiting.is_some());
        assert_eq!(app.take_unmatched_browser_offer().unwrap().url, FRESH);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unavailable_browser_catalog_preserves_replacement_and_allows_explicit_retry() {
        let root = std::env::temp_dir().join(format!(
            "radiance-replacement-catalog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (mut app, id) = fixture();
        let profile = Profile::open(&root).unwrap();
        let marker = root.join("browser-profiles.json");
        std::fs::write(&marker, b"legacy catalog").unwrap();
        app.profile = Some(profile);
        app.browser_profiles = None;
        app.replacement.as_mut().unwrap().url = FRESH.into();

        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
        assert_eq!(app.browser_origins[&id], origin());
        assert!(app.browser_contexts[&id].matches(OLD));
        let prompt = app.replacement.as_ref().unwrap();
        assert!(prompt.browser_catalog_unavailable);
        assert_eq!(prompt.url, FRESH);

        // A failed second explicit attempt is still closed, including when
        // a temporary browser was already open.
        app.browser_panel = BrowserPanelMode::Split;
        app.browser_has_temporary_host = true;
        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_none());
        assert!(
            app.replacement
                .as_ref()
                .unwrap()
                .browser_catalog_unavailable
        );
        assert!(app.browser_contexts[&id].matches(OLD));

        // Simulate restoring catalog access; the next button press can retry
        // in this very dialog, not substitute an origin-less request.
        std::fs::remove_file(&marker).unwrap();
        app.browser_has_temporary_host = false;
        app.browser_panel = BrowserPanelMode::Hidden;
        assert_eq!(begin(&mut app), Some(origin()));
        let waiting = app.replacement_waiting.as_ref().unwrap();
        assert!(!waiting.browser_catalog_unavailable);
        assert_eq!(waiting.url, FRESH);
        assert!(app.browser_contexts[&id].matches(OLD));
        assert_eq!(app.entries[0].transfer.progress().received(), 75);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn replacement_edit_cancels_deferred_catalog_and_origin() {
        let root = std::env::temp_dir().join(format!(
            "radiance-replacement-cancel-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let (mut app, id) = fixture();
        app.profile = Some(Profile::open(&root).unwrap());
        app.browser_profiles = None;
        app.browser_origins.remove(&id);
        let task = app.update(Message::BrowseReplacement);
        assert!(app.replacement.as_ref().unwrap().browser_catalog_loading);
        let _ = app.update(Message::ReplacementChanged(FRESH.into()));
        assert!(!app.replacement.as_ref().unwrap().browser_catalog_loading);
        super::super::browser_security::drive_catalog_task(&mut app, task);
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
        assert_eq!(app.replacement.as_ref().unwrap().url, FRESH);
        assert!(app.browser_catalog_available());

        // The second request needs only the origin worker; editing again
        // must cancel it as well.
        let task = app.update(Message::BrowseReplacement);
        assert!(app.replacement.as_ref().unwrap().browser_catalog_loading);
        let _ = app.update(Message::CloseAdd);
        super::super::browser_security::drive_catalog_task(&mut app, task);
        assert!(app.replacement.is_none());
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.browser_panel, BrowserPanelMode::Hidden);
        assert!(app.take_replacement_navigation().is_none());
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn originless_restored_fixture(name: &str) -> (App, DownloadId, PathBuf, DownloadOffer) {
        let root = std::env::temp_dir().join(format!(
            "radiance-replacement-offer-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let (mut app, id) = fixture();
        app.profile = Some(Profile::open(&root).unwrap());
        app.browser_origins.remove(&id);
        assert!(begin(&mut app).is_none());
        assert!(app.replacement_waiting.is_some());
        let mut fresh = offer();
        fresh.suggested = "renamed.zip".into();
        fresh.origin = None;
        (app, id, root, fresh)
    }

    #[test]
    fn persisted_offer_is_revalidated_before_becoming_a_suggestion() {
        let (mut app, id, root, fresh) = originless_restored_fixture("valid");
        let task = app.offer_browser_replacement(&fresh).expect("worker");
        assert!(app.browser_offer_checking());
        assert!(app.browser_offer_pending());
        assert!(app.replacement.is_none());
        assert!(app.replacement_context.is_none());
        assert!(app.offer_browser_replacement(&fresh).is_none());
        // A delayed result for a different operation is not the candidate's
        // authorization, even if it carries the matching origin.
        let _ = app.update(Message::BrowserReplacementOfferChecked(
            u64::MAX,
            Box::new(Ok(None)),
        ));
        assert!(app.browser_offer_checking());
        super::super::browser_security::drive_catalog_task(&mut app, task);
        assert!(!app.browser_offer_pending());
        assert_eq!(app.replacement.as_ref().unwrap().id, id);
        assert_eq!(app.replacement.as_ref().unwrap().url, FRESH);
        assert!(app.replacement_context.as_ref().unwrap().matches(FRESH));
        assert!(!app.active());
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn canceled_or_unavailable_offer_cannot_reopen_replacement() {
        for action in ["cancel", "shutdown", "hidden", "temporary", "catalog"] {
            let (mut app, id, root, fresh) = originless_restored_fixture(action);
            let task = app.offer_browser_replacement(&fresh).expect("worker");
            match action {
                "cancel" => {
                    let _ = app.update(Message::CancelBrowserReplacement);
                }
                "shutdown" => {
                    let _ = app.update(Message::Quit);
                }
                "hidden" => app.browser_panel = BrowserPanelMode::Hidden,
                "temporary" => app.browser_has_temporary_host = true,
                "catalog" => app.browser_profiles = None,
                _ => unreachable!(),
            }
            super::super::browser_security::drive_catalog_task(&mut app, task);
            assert!(!app.browser_offer_checking());
            assert!(app.replacement_context.is_none());
            assert!(app.browser_contexts[&id].matches(OLD));
            assert_eq!(app.entries[0].transfer.progress().received(), 75);
            // A controller keeps this candidate in its ordinary queue even
            // during shutdown, allowing the user to cancel that shutdown.
            assert_eq!(app.take_unmatched_browser_offer().unwrap().url, FRESH);
            assert!(!app.browser_offer_pending());
            drop(app);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn escape_during_offer_revalidation_cancels_capture_like_closing_banner() {
        let (mut app, id, root, fresh) = originless_restored_fixture("escape");
        let manual = "https://example.test/manual";
        app.replacement_waiting.as_mut().unwrap().url = manual.into();
        let task = app.offer_browser_replacement(&fresh).expect("worker");
        assert!(app.browser_offer_checking());
        assert!(!app.has_modal());
        let _ = app.update(Message::CloseAdd);
        assert!(!app.browser_offer_checking());
        assert!(app.browser_offer_pending());
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.replacement.as_ref().unwrap().url, manual);
        super::super::browser_security::drive_catalog_task(&mut app, task);
        let prompt = app.replacement.as_ref().unwrap();
        assert_eq!(prompt.id, id);
        assert_eq!(prompt.url, manual);
        assert!(prompt.browser_suggested.is_none());
        assert!(app.replacement_context.is_none());
        assert_eq!(app.take_unmatched_browser_offer().unwrap().url, FRESH);
        assert!(!app.browser_offer_pending());
        assert!(app.browser_contexts[&id].matches(OLD));
        assert_eq!(app.entries[0].transfer.progress().received(), 75);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changed_or_missing_authenticated_origin_is_never_a_filename_only_match() {
        let (mut app, id) = fixture();
        assert_eq!(begin(&mut app), Some(origin()));
        let mut changed = origin();
        changed.suggested = "different.zip".into();
        let mut changed_page = origin();
        changed_page.page = "https://example.test/other".into();
        for result in [Err(()), Ok(None), Ok(Some(changed)), Ok(Some(changed_page))] {
            assert!(!app.accept_revalidated_browser_offer(id, &offer(), result));
            assert!(app.replacement_waiting.is_some());
            assert!(app.replacement_context.is_none());
        }
        assert!(app.accept_revalidated_browser_offer(id, &offer(), Ok(Some(origin()))));
        assert_eq!(app.replacement.as_ref().unwrap().url, FRESH);

        let (mut app, id) = fixture();
        app.browser_origins.remove(&id);
        assert!(begin(&mut app).is_none());
        let mut fresh = offer();
        fresh.suggested = "renamed.zip".into();
        fresh.origin = None;
        assert!(!app.accept_revalidated_browser_offer(id, &fresh, Ok(Some(origin()))));
        assert!(app.replacement_context.is_none());
    }

    #[test]
    fn suggested_name_never_chooses_a_path() {
        assert_eq!(safe_suggestion("../../file.zip"), "file.zip");
        assert_eq!(safe_suggestion(".."), "download");
        assert_eq!(safe_suggestion("folder\\file"), "file");
        assert_eq!(safe_suggestion("\u{202e}.hidden"), "hidden");
        assert!(safe_suggestion(&"界".repeat(400)).len() <= 180);
    }
}
