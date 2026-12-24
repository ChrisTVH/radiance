//! Present a captured browser request through the ordinary download form.
use super::*;
use radiance_desktop::browser_bridge::{BrowserOrigin, DownloadOffer};

impl App {
    fn browser_origin_for(&self, id: DownloadId) -> std::io::Result<Option<BrowserOrigin>> {
        if let Some(origin) = self.browser_origins.get(&id) {
            return Ok(Some(origin.clone()));
        }
        match &self.profile {
            Some(profile) => crate::profile::sources::load_browser_origin(profile, id),
            None => Ok(None),
        }
    }

    pub(crate) fn begin_browser_replacement(&mut self) -> Option<BrowserOrigin> {
        if !self.browser_enabled() || self.shutdown_requested || self.replacement_waiting.is_some()
        {
            return None;
        }
        let mut prompt = self.replacement.take()?;
        if prompt.restart_reason.is_some()
            || !self.entries.iter().any(|entry| {
                entry.transfer.id() == prompt.id && is_manually_resumable(entry.transfer.state())
            })
        {
            self.replacement = Some(prompt);
            return None;
        }
        let Ok(origin) = self.browser_origin_for(prompt.id) else {
            // An unreadable protected origin is not an origin-less legacy download.
            // Leave the explicit replacement dialog available.
            self.replacement = Some(prompt);
            return None;
        };
        self.request_browser_catalog(if prompt.browser_catalog_unavailable {
            super::browser_profiles::CatalogRequest::Retry
        } else {
            super::browser_profiles::CatalogRequest::Ensure
        });
        if self.profile.is_some() && self.browser_profiles.is_none() {
            // Do not substitute a temporary session for an unreadable browser
            // catalog. A further explicit request can retry without requiring
            // the user to discard the original replacement dialog.
            prompt.browser_catalog_unavailable = true;
            self.replacement = Some(prompt);
            return None;
        }
        prompt.browser_catalog_unavailable = false;
        self.replacement_contexts.remove(&prompt.id);
        self.replacement_context = None;
        self.showing_progress = None;
        self.showing_properties = false;
        self.browser_panel = BrowserPanelMode::Split;
        self.replacement_waiting = Some(prompt);
        origin
    }

    pub(crate) fn cancel_browser_replacement(&mut self) -> Task<Message> {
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

    pub(crate) fn offer_browser_replacement(
        &mut self,
        offer: &DownloadOffer,
    ) -> Option<Task<Message>> {
        if self.has_modal() || self.shutdown_requested || !self.browser_enabled() {
            return None;
        }
        let waiting = self.replacement_waiting.as_ref()?;
        if !self.entries.iter().any(|entry| {
            entry.transfer.id() == waiting.id && is_manually_resumable(entry.transfer.state())
        }) {
            self.replacement_waiting = None;
            return None;
        }
        let context = offer.context()?;
        let suggested = safe_suggestion(&offer.suggested);
        let source = self.browser_origin_for(waiting.id).ok()?;
        if let Some(source) = &source
            && offer.origin.as_ref().is_none_or(|fresh| {
                source.page != fresh.page
                    || source.profile_id != fresh.profile_id
                    || source.profile_mode != fresh.profile_mode
            })
        {
            return None;
        }
        let expected = source
            .map(|origin| origin.suggested)
            .unwrap_or_else(|| waiting.name.clone());
        // Offers with a different name remain ordinary downloads. The user
        // can cancel capture and paste a replacement manually if necessary.
        if suggested != expected {
            return None;
        }
        let mut prompt = self.replacement_waiting.take()?;
        prompt.url = offer.url.clone();
        prompt.invalid = false;
        prompt.browser_suggested = Some(suggested);
        self.replacement_context = Some(context);
        self.replacement = Some(prompt);
        // A fresh offer is a suggestion, not permission to resume or restart.
        Some(Task::none())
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
        assert_eq!(app.begin_browser_replacement(), Some(origin()));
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
        assert!(app.begin_browser_replacement().is_none());
        assert!(app.replacement_waiting.is_none());
        assert!(app.replacement.is_some());
        app.preferences.browser_enabled = true;
        assert!(app.begin_browser_replacement().is_some());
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
        assert!(app.begin_browser_replacement().is_none());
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
        app.browser_origins.remove(&id);
        assert!(app.begin_browser_replacement().is_none());
        assert!(app.replacement_waiting.is_none());
        assert_eq!(app.replacement.as_ref().unwrap().id, id);
        std::fs::remove_file(&marker).unwrap();
        assert!(app.begin_browser_replacement().is_none());
        assert!(app.replacement_waiting.is_some());
        std::fs::write(marker, b"invalid marker").unwrap();
        let mut fresh = offer();
        fresh.suggested = "renamed.zip".into();
        assert!(app.offer_browser_replacement(&fresh).is_none());
        assert!(app.replacement_context.is_none());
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
        app.replacement.as_mut().unwrap().url = FRESH.into();

        assert!(app.begin_browser_replacement().is_none());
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
        assert!(app.begin_browser_replacement().is_none());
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
        assert_eq!(app.begin_browser_replacement(), Some(origin()));
        let waiting = app.replacement_waiting.as_ref().unwrap();
        assert!(!waiting.browser_catalog_unavailable);
        assert_eq!(waiting.url, FRESH);
        assert!(app.browser_contexts[&id].matches(OLD));
        assert_eq!(app.entries[0].transfer.progress().received(), 75);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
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
