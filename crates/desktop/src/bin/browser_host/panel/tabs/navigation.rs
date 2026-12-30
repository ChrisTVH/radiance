//! Validate addresses and attach native WebViews to the owning tab.
use super::*;
use radiance_desktop::i18n::Catalog;
// An explicit web address stays an address, including its original signed
// path and query. Only unambiguous text input is sent to the selected provider.
pub(super) fn address(
    input: &str,
    search_engine: radiance_browser::SearchEngine,
) -> Option<String> {
    use gtk::glib::{Uri, UriFlags};

    if input.chars().any(char::is_control) {
        return None;
    }
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if input == "about:blank" {
        return Some(input.to_owned());
    }
    let scheme = Uri::parse_scheme(input);
    if let Some(scheme) = &scheme {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            // Never turn an invalid explicit URL into a third-party search.
            return input[scheme.len() + 1..]
                .starts_with("//")
                .then(|| input.to_owned());
        }
        if input[scheme.len() + 1..].starts_with("//") {
            return None;
        }
    }
    if ["/", "\\", "./", "../", "~/"]
        .iter()
        .any(|prefix| input.starts_with(prefix))
    {
        return None;
    }
    let authority = input.split(['/', '?', '#']).next()?;
    if !authority.is_empty() && !authority.chars().any(char::is_whitespace) {
        // Credentials and local paths must not leak to a search provider.
        if authority.contains(['@', '\\']) {
            return None;
        }
        let candidate = format!("https://{input}");
        if let Ok(uri) = Uri::parse(&candidate, UriFlags::ENCODED | UriFlags::PARSE_RELAXED)
            && let Some(host) = uri.host()
        {
            let host = host.trim_end_matches('.');
            if host.eq_ignore_ascii_case("localhost")
                || host.parse::<std::net::IpAddr>().is_ok()
                || (host.contains('.')
                    && host.split('.').all(|label| {
                        !label.is_empty()
                            && label
                                .chars()
                                .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
                    }))
            {
                return Some(candidate);
            }
        }
    }
    // Unknown/external protocols and filesystem addresses remain blocked.
    if scheme.is_some() || authority.starts_with('[') {
        return None;
    }
    Some(search_engine.search_url(input))
}

fn next_page_zoom(current: f64, action: WebAction) -> f64 {
    const LEVELS: [f64; 12] = [
        0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
    ];
    match action {
        WebAction::ZoomIn => LEVELS
            .into_iter()
            .find(|&level| level > current)
            .unwrap_or(3.0),
        WebAction::ZoomOut => LEVELS
            .into_iter()
            .rev()
            .find(|&level| level < current)
            .unwrap_or(0.5),
        WebAction::ZoomReset => 1.0,
        _ => current,
    }
}

impl Inner {
    pub(super) fn update_view(&self, tab: &Tab, address_changed: bool) {
        let browser = tab.browser.borrow().clone();
        if let Some(b) = browser.as_ref()
            && let Some(config) = self.config.borrow().as_ref()
        {
            let title = labels::document_title(
                b.widget().title().as_deref(),
                b.widget().uri().as_deref(),
                config.language.catalog().browser_ui_new_tab.as_ref(),
            );
            tab.set_title(&title);
        }
        tab.chrome_cache.take();
        self.chrome_changed();
        let Some(native) = &self.ui.controls else {
            return;
        };
        if self.tabs.active() != Some(tab.id) {
            return;
        }
        let view = browser.as_ref().map(|b| b.widget());
        self.ui.set_web_view_visible(view.is_some());
        native
            .back
            .set_sensitive(view.is_some_and(|w| w.can_go_back()));
        native
            .forward
            .set_sensitive(view.is_some_and(|w| w.can_go_forward()));
        if address_changed {
            native.address.set_uri(
                Some(tab.id),
                view.and_then(|w| w.uri()).as_deref().unwrap_or(""),
            );
        }
    }
    pub fn web_action(&self, action: WebAction) {
        if let Some(tab) = self.tabs.active().and_then(|id| self.tab(id))
            && let Some(browser) = tab.browser.borrow().clone()
        {
            match action {
                WebAction::Back => browser.widget().go_back(),
                WebAction::Forward => browser.widget().go_forward(),
                WebAction::Reload => browser.widget().reload(),
                zoom @ (WebAction::ZoomIn | WebAction::ZoomOut | WebAction::ZoomReset) => {
                    let view = browser.widget();
                    let current = view.zoom_level();
                    let level = next_page_zoom(current, zoom);
                    if level != current {
                        // Zoom changes native element bounds without navigating
                        // or changing the selected tab's document identity.
                        self.source_invalidated();
                        tab.page_zoom.set(level);
                        view.set_zoom_level(level);
                    }
                }
            }
        }
    }
    fn open_profile_tab(
        self: &Rc<Self>,
        opener: &Tab,
        opener_uri: Option<String>,
        native: Browser,
        select: bool,
    ) -> Option<webkit::WebView> {
        let view = native.widget().clone();
        let config = self.current()?;
        if !config.catalog_available {
            return None;
        }
        let profile = opener.identity.id.and_then(|id| config.profiles.get(id));
        let tab = self.make_tab(
            opener.identity.clone(),
            profile.map(|profile| (profile.name(), profile.color())),
            &config.language,
            select,
        );
        tab.popup_opener
            .replace(opener_uri.map(|uri| (opener.id, uri)));
        self.attach(&tab, native);
        Some(view)
    }

    pub(super) fn attach(self: &Rc<Self>, tab: &Rc<Tab>, browser: Browser) {
        if self.tabs.active() == Some(tab.id) {
            self.source_invalidated();
        }
        let browser = Rc::new(browser);
        tab.pin_main_response.set(None);
        tab.pin_committed_safe.set(false);
        // Attaching a new document also retires any superseded suspended state.
        tab.suspended.take();
        tab.browser.replace(Some(Rc::clone(&browser)));
        if tab.hibernated.replace(false)
            && let Some(config) = self.current()
        {
            tab.show_pin(config.text_scale_millis);
        }
        let view = browser.widget();
        view.set_zoom_level(tab.page_zoom.get());
        tab.revoke_source_document(view);
        view.set_widget_name("radiance-browser-webview");
        view.set_hexpand(true);
        view.set_vexpand(true);
        let id = tab.id;
        crate::panel::page_dialogs::install(view, self, id);
        super::direct_download::install(view, self, id);
        let weak = Rc::downgrade(self);
        let input = gtk::EventControllerLegacy::new();
        input.set_propagation_phase(gtk::PropagationPhase::Capture);
        input.connect_event(move |_, event| {
            if matches!(
                event.event_type(),
                gtk::gdk::EventType::ButtonPress
                    | gtk::gdk::EventType::KeyPress
                    | gtk::gdk::EventType::TouchBegin
                    | gtk::gdk::EventType::Scroll
                    | gtk::gdk::EventType::DropStart
            ) && let Some(panel) = weak.upgrade()
                && let Some(tab) = panel.tab(id)
            {
                tab.interacted.set(true);
                tab.last_activity.set(Instant::now());
            }
            gtk::glib::Propagation::Proceed
        });
        view.add_controller(input);
        let weak = Rc::downgrade(self);
        view.connect_decide_policy(move |view, decision, kind| {
            // Only the main document response establishes whether its URL can
            // be reopened as a fresh request. POSTs in an embedded frame must
            // not permanently prevent an otherwise safe page from being pinned.
            if kind == webkit::PolicyDecisionType::Response {
                let Some(response) = decision.downcast_ref::<webkit::ResponsePolicyDecision>()
                else {
                    return false;
                };
                if !response.is_main_frame_main_resource() {
                    return false;
                }
                let tab = weak.upgrade().and_then(|panel| panel.tab(id));
                let Some(tab) = tab.filter(|tab| {
                    tab.browser
                        .borrow()
                        .as_ref()
                        .is_some_and(|browser| browser.widget() == view)
                }) else {
                    // A native view can outlive a closed or replaced tab. Do not
                    // promote a late response to a new transfer from that view.
                    // Downloads already started drain through the session handler.
                    decision.ignore();
                    return true;
                };
                if downloads::offer_nonrenderable_response(response) {
                    return true;
                }
                tab.pin_main_response.set(Some(
                    response
                        .request()
                        .and_then(|r| r.http_method())
                        .is_some_and(|method| matches!(method.as_str(), "GET" | "HEAD")),
                ));
                return false;
            }
            let Some(action) = decision
                .downcast_ref::<webkit::NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
            else {
                return false;
            };
            let Some(request) = action.request() else {
                return false;
            };
            let Some(panel) = weak.upgrade() else {
                decision.ignore();
                return true;
            };
            let Some(tab) = panel.tab(id).filter(|_| panel.owns_view(id, view)) else {
                // Stable tab IDs survive suspension; a retired WebView is not
                // the current document and cannot start a related page.
                #[cfg(test)]
                panel
                    .detached_navigation_denials
                    .set(panel.detached_navigation_denials.get().saturating_add(1));
                decision.ignore();
                return true;
            };
            let method = request.http_method();
            // Only a newly opened window is subject to popup-specific rules.
            // Preserve its opener through about:blank and HTTP redirect chains,
            // but never treat ordinary same-tab navigation as a popup.
            let popup_opener = tab.popup_opener.borrow().clone();
            if kind == webkit::PolicyDecisionType::NavigationAction
                && let Some((opener_id, opener_uri)) = popup_opener
                && let Some(target) = request.uri()
                && panel.blocks_popup(&opener_uri, &target, method.as_deref().unwrap_or("GET"))
            {
                decision.ignore();
                let weak = Rc::downgrade(&panel);
                gtk::glib::idle_add_local_once(move || {
                    if let Some(panel) = weak.upgrade()
                        && panel
                            .tab(id)
                            .is_some_and(|tab| tab.popup_opener.borrow().is_some())
                    {
                        if panel.tabs.active() == Some(id) && panel.tab(opener_id).is_some() {
                            panel.select(opener_id);
                        }
                        panel.close(id, false);
                    }
                });
                return true;
            }
            // Some WebKit link activations arrive as ordinary navigation
            // decisions rather than create-window requests. Redirect only a
            // trusted middle-button HTTP(S) GET into a related background view.
            if matches!(
                kind,
                webkit::PolicyDecisionType::NavigationAction
                    | webkit::PolicyDecisionType::NewWindowAction
            ) && tab.popup_opener.borrow().is_none()
                && panel.enabled()
                && action.is_user_gesture()
                && !action.is_redirect()
                && action.navigation_type() == webkit::NavigationType::LinkClicked
                && action.mouse_button() == 2
                && method.as_deref().unwrap_or("GET") == "GET"
                && let Some(target) = request.uri()
                && gtk::glib::Uri::parse(&target, gtk::glib::UriFlags::ENCODED).is_ok_and(|uri| {
                    matches!(uri.scheme().as_str(), "http" | "https") && uri.host().is_some()
                })
            {
                decision.ignore();
                if !panel.catalog_available() {
                    panel.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
                    return true;
                }
                let source = view.uri().map(|uri| uri.to_string());
                if source
                    .as_ref()
                    .is_some_and(|source| panel.blocks_popup(source, &target, "GET"))
                {
                    return true;
                }
                if !panel.room_for_tab() {
                    return true;
                }
                let peer = tab
                    .browser
                    .borrow()
                    .as_ref()
                    .map(|browser| browser.new_tab());
                if let Some(peer) = peer
                    && let Some(view) = panel.open_profile_tab(&tab, source, peer, false)
                {
                    view.load_request(&request);
                }
                return true;
            }
            // Never discard a tab whose history may replay a non-idempotent request.
            if method.is_some_and(|m| !matches!(m.as_str(), "GET" | "HEAD")) {
                tab.non_get_navigation.set(true);
            }
            false
        });
        let weak = Rc::downgrade(self);
        view.connect_uri_notify(move |view| {
            if let Some(p) = weak.upgrade()
                && let Some(t) = p.tab(id)
            {
                if p.tabs.active() == Some(id) && p.owns_view(id, view) {
                    p.invalidate_selection();
                }
                p.update_view(&t, true);
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_unmap(move |view| {
            if let Some(p) = weak.upgrade()
                && p.tabs.active() == Some(id)
                && p.owns_view(id, view)
            {
                p.invalidate_selection();
            }
        });
        let weak = Rc::downgrade(self);
        if self.ui.controls.is_none()
            && let Some(list) = view.back_forward_list()
        {
            // WebKitGI cannot bind the untyped removed-items argument. No
            // argument is needed here: reread the owned view on the next turn.
            let weak_tab = Rc::downgrade(tab);
            let weak_view = view.downgrade();
            let weak_panel = Rc::downgrade(self);
            list.connect_local("changed", false, move |_| {
                if let (Some(tab), Some(p), Some(view)) = (
                    weak_tab.upgrade(),
                    weak_panel.upgrade(),
                    weak_view.upgrade(),
                ) && p.owns_view(id, &view)
                {
                    tab.chrome_cache.take();
                    p.chrome_changed();
                }
                None
            });
        }
        view.connect_title_notify(move |_| {
            if let Some(p) = weak.upgrade()
                && let Some(t) = p.tab(id)
            {
                p.update_view(&t, false);
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_favicon_notify(move |view| {
            if let Some(p) = weak.upgrade()
                && let Some(t) = p.tab(id)
                && t.browser
                    .borrow()
                    .as_ref()
                    .is_some_and(|b| b.widget() == view)
            {
                t.icon.update(view.favicon().as_ref(), view.is_loading());
                t.chrome_cache.take();
                p.chrome_changed();
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_is_loading_notify(move |view| {
            if let Some(p) = weak.upgrade()
                && let Some(t) = p.tab(id)
                && t.browser
                    .borrow()
                    .as_ref()
                    .is_some_and(|b| b.widget() == view)
            {
                t.icon.set_loading(view.is_loading());
                t.chrome_cache.take();
                p.chrome_changed();
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_load_changed(move |view, event| {
            if let Some(p) = weak.upgrade()
                && let Some(t) = p.tab(id)
            {
                if !t
                    .browser
                    .borrow()
                    .as_ref()
                    .is_some_and(|b| b.widget() == view)
                {
                    return;
                }
                if event == webkit::LoadEvent::Started {
                    t.revoke_source_document(view);
                    if p.tabs.active() == Some(id) {
                        p.source_invalidated();
                        p.invalidate_selection();
                    }
                    t.pin_main_response.set(None);
                    t.pin_committed_safe.set(false);
                }
                if event == webkit::LoadEvent::Committed {
                    t.revoke_source_document(view);
                    if p.tabs.active() == Some(id) {
                        p.source_invalidated();
                    }
                    // Cache/history navigations may not have a response-policy
                    // event. Preserve the conservative history guard in that case.
                    t.pin_committed_safe.set(
                        t.pin_main_response
                            .take()
                            .unwrap_or(!t.non_get_navigation.get()),
                    );
                    // Never carry the old document's icon into the new one.
                    t.icon.update(None, view.is_loading());
                    if view.uri().is_some_and(|uri| {
                        uri.starts_with("http://") || uri.starts_with("https://")
                    }) {
                        t.popup_opener.take();
                    }
                    t.interacted.set(false);
                    t.last_activity.set(Instant::now());
                }
                if event == webkit::LoadEvent::Finished {
                    t.publish_source_document(view);
                    if p.tabs.active() == Some(id) {
                        p.source_invalidated();
                    }
                    t.icon.update(view.favicon().as_ref(), false);
                    p.update_view(&t, false);
                    p.refresh_pin(&t);
                }
                p.update_view(&t, false);
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_context_menu(move |view, _, _| {
            if let Some(p) = weak.upgrade()
                && let Some(tab) = p.tab(id)
                && p.owns_view(id, view)
                && !tab.source_popup.replace(true)
                && p.tabs.active() == Some(id)
            {
                p.source_invalidated();
            }
            false // preserve the actual WebKit native menu and other handlers
        });
        let weak = Rc::downgrade(self);
        view.connect_context_menu_dismissed(move |view| {
            if let Some(p) = weak.upgrade()
                && let Some(tab) = p.tab(id)
                && p.owns_view(id, view)
                && tab.source_popup.replace(false)
                && p.tabs.active() == Some(id)
            {
                p.source_invalidated();
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_show_option_menu(move |view, menu, _| {
            if let Some(p) = weak.upgrade()
                && let Some(tab) = p.tab(id)
                && p.owns_view(id, view)
            {
                tab.native_option_menu.replace(Some(menu.downgrade()));
                if p.tabs.active() == Some(id) {
                    p.source_invalidated();
                }
                let weak = Rc::downgrade(&p);
                menu.connect_close(move |menu| {
                    if let Some(p) = weak.upgrade()
                        && let Some(tab) = p.tab(id)
                    {
                        let current = tab
                            .native_option_menu
                            .borrow()
                            .as_ref()
                            .and_then(gtk::glib::WeakRef::upgrade)
                            .as_ref()
                            == Some(menu);
                        if current {
                            tab.native_option_menu.take();
                            if p.tabs.active() == Some(id) {
                                p.source_invalidated();
                            }
                        }
                    }
                });
            }
            false // retain WebKit's native select/option-menu behavior
        });
        let weak = Rc::downgrade(self);
        view.connect_web_process_terminated(move |view, reason| {
            if let Some(p) = weak.upgrade() {
                p.web_process_terminated(id, view, reason);
            }
        });
        let weak = Rc::downgrade(self);
        view.connect_create(move |view, action| {
            let p = weak.upgrade()?;
            if !action.is_user_gesture()
                || !p.enabled()
                || !p.room_for_tab()
                || !p.owns_view(id, view)
            {
                return None;
            }
            if !p.catalog_available() {
                p.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
                return None;
            }
            let opener_uri = view.uri();
            if let Some(source) = opener_uri.as_ref()
                && let Some(request) = action.request()
                && let Some(target) = request.uri()
                && p.blocks_popup(
                    source,
                    &target,
                    request.http_method().as_deref().unwrap_or("GET"),
                )
            {
                return None;
            }
            let opener = p.tab(id)?;
            // Native new-window navigation already owns the request. Returning
            // a related view preserves its session and avoids duplicate loads.
            let select = action.mouse_button() != 2;
            let native = opener.browser.borrow().as_ref()?.new_related_tab();
            p.open_profile_tab(
                &opener,
                opener_uri.map(|uri| uri.to_string()),
                native,
                select,
            )
            .map(|view| view.upcast::<gtk::Widget>())
        });
        let existing = tab
            .home
            .borrow()
            .as_ref()
            .map(|home| (home.widget.clone(), home.search.clone()));
        let transfer_focus = if let Some((home, search)) = existing {
            let transfer = self.tabs.active() == Some(id)
                && tab
                    .page
                    .root()
                    .and_then(|root| root.focus())
                    .is_some_and(|focus| focus.is_ancestor(&home) || focus == search);
            // Hide the already materialized home before allocating WebKit.
            // Do not destroy a widget during its GTK signal/focus callbacks.
            home.set_visible(false);
            transfer
        } else {
            false
        };
        tab.page.append(view);
        tab.page.queue_allocate();
        // Iced owns address/home focus. Give the active page a private GTK
        // focus target without granting it desktop seat or keyboard authority.
        if transfer_focus || (self.ui.controls.is_none() && self.tabs.active() == Some(id)) {
            view.grab_focus();
        }
        self.update_view(tab, true);
        self.sync_memory_timer();
    }
    fn load_address(&self, id: u64, browser: &Browser, url: &str) {
        let result = browser.navigate(url);
        if self.tabs.active() != Some(id) {
            return;
        }
        if result.is_err() {
            self.notice(|catalog| catalog.browser_ui_invalid_address.as_ref());
        } else {
            self.ui.hide_status();
        }
    }
    pub fn navigate(self: &Rc<Self>, id: u64, raw: &str) {
        if !self.enabled() {
            return;
        }
        let Some(search_engine) = self.config.borrow().as_ref().map(|c| c.search_engine) else {
            return;
        };
        let Some(url) = address(raw, search_engine) else {
            if self.tabs.active() == Some(id) {
                self.notice(|catalog| catalog.browser_ui_invalid_query.as_ref());
            }
            return;
        };
        let Some(tab) = self.tab(id) else {
            return;
        };
        tab.popup_opener.take();
        let ticket = tab.ticket.get().wrapping_add(1);
        tab.ticket.set(ticket);
        if let Some(browser) = tab.browser.borrow().clone() {
            self.load_address(id, &browser, &url);
            return;
        }
        if !self.catalog_available() {
            if self.tabs.active() == Some(id) {
                self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
            }
            return;
        }
        if self.tabs.active() == Some(id) {
            self.pending_notice(|catalog| catalog.browser_ui_preparing_protection.as_ref());
        }
        let pending = external::PendingNavigation::new(self, &tab, ticket);
        let weak = Rc::downgrade(self);
        let generation = self.generation.get();
        let catalog_epoch = self.catalog_epoch.get();
        self.spawn_work(async move {
            let _pending = pending;
            let Some(p) = weak.upgrade() else {
                return;
            };
            let current = || {
                p.enabled()
                    && p.catalog_available()
                    && p.catalog_epoch.get() == catalog_epoch
                    && p.generation.get() == generation
                    && p.tab(id).is_some_and(|t| t.ticket.get() == ticket)
            };
            // Navigation is independent across tabs; a background failure
            // must not replace the active tab's status or dismiss its notice.
            let notice = |text: fn(&Catalog) -> &str| {
                if p.tabs.active() == Some(id) && current() {
                    p.notice(text);
                }
            };
            if !current() {
                return;
            }
            let Some(key) = p.filter_key() else {
                return;
            };
            let protected = {
                let _guard = p.gate.lock().await;
                p.protection(&key, generation).await.is_ok()
            };
            if !protected {
                if current() {
                    notice(|catalog| catalog.browser_ui_navigation_protection_failed.as_ref());
                }
                return;
            };
            if !current() {
                return;
            }
            let Some(tab) = p.tab(id) else {
                return;
            };
            let identity = &tab.identity;
            let lane = p.sessions.lane(identity);
            // Vault I/O for one named profile must not serialize unrelated
            // profiles, anonymous browsing or the periodic protection update.
            let _profile_guard = match &lane {
                Some(lane) => Some(lane.gate.lock().await),
                None => None,
            };
            if !current() || p.filter_key().as_ref() != Some(&key) {
                return;
            }
            let Some(c) = p.current() else {
                return;
            };
            if identity.root != c.profile_root
                || identity.id.is_some_and(|id| {
                    c.profiles
                        .get(id)
                        .is_none_or(|profile| profile.mode() != identity.mode)
                })
            {
                notice(|catalog| catalog.browser_ui_profile_changed.as_ref());
                return;
            }
            let peer = lane.as_ref().and_then(|lane| lane.new_tab());
            let browser = if let Some(peer) = peer {
                peer
            } else {
                let requested = identity.clone();
                let profile = match (requested.id, requested.root) {
                    (None, _) => Ok(SessionProfile::Ephemeral),
                    (Some(profile_id), Some(root)) => {
                        // A just-closed WebKit session may still hold its lease
                        // while native cancellation and destruction finish.
                        // Let the main loop dispatch those events, retrying only
                        // contention and never bypassing the exclusive lock.
                        let deadline = Instant::now() + Duration::from_secs(5);
                        loop {
                            if !current() || p.filter_key().as_ref() != Some(&key) {
                                return;
                            }
                            let root = root.clone();
                            let opening =
                                radiance_platform::browser_storage::begin_vault_operation();
                            let result = gio::spawn_blocking(move || {
                                let _opening = opening;
                                ProfileStore::new(&root).session(Some(profile_id))
                            })
                            .await
                            .unwrap_or_else(|_| {
                                Err(std::io::Error::other("profile worker stopped"))
                            });
                            if !current() || p.filter_key().as_ref() != Some(&key) {
                                return;
                            }
                            if !result
                                .as_ref()
                                .is_err_and(|err| err.kind() == std::io::ErrorKind::WouldBlock)
                                || Instant::now() >= deadline
                            {
                                break result;
                            }
                            if p.tabs.active() == Some(id) {
                                p.pending_notice(|catalog| {
                                    catalog.browser_ui_profile_waiting.as_ref()
                                });
                            }
                            gtk::glib::timeout_future(Duration::from_millis(100)).await;
                        }
                    }
                    (Some(_), None) => Err(std::io::ErrorKind::NotFound.into()),
                };
                if !current() || p.filter_key().as_ref() != Some(&key) {
                    return;
                }
                if profile
                    .as_ref()
                    .is_err_and(|err| err.kind() == std::io::ErrorKind::WouldBlock)
                {
                    notice(|catalog| catalog.browser_ui_profile_in_use.as_ref());
                    return;
                }
                let profile = match profile {
                    Ok(profile) => profile,
                    Err(error) => {
                        match error.kind() {
                            std::io::ErrorKind::Unsupported => notice(|catalog| {
                                catalog.browser_ui_profile_unsupported_storage.as_ref()
                            }),
                            std::io::ErrorKind::NotFound => {
                                notice(|catalog| catalog.browser_ui_profile_missing_key.as_ref())
                            }
                            _ => notice(|catalog| {
                                catalog.browser_ui_profile_encrypted_storage_failed.as_ref()
                            }),
                        }
                        return;
                    }
                };
                if matches!(profile, SessionProfile::Persistent(_))
                    != (requested.mode == ProfileMode::Persistent)
                {
                    notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
                    return;
                }
                // A periodic filter switch can finish while this vault opens.
                // Only attach the currently installed group for this identity.
                let Some(filter) = p
                    .ready
                    .borrow()
                    .as_ref()
                    .filter(|r| r.key == key)
                    .map(|r| r.filter.clone())
                else {
                    return;
                };
                let weak = Rc::downgrade(&p);
                let Ok(browser) = open_prepared_profile(filter, profile, move |download, name| {
                    if let Some(p) = weak.upgrade() {
                        downloads::choose(&p, download, name);
                    } else {
                        download.cancel();
                    }
                }) else {
                    notice(|catalog| catalog.browser_ui_session_open_failed.as_ref());
                    return;
                };
                browser
            };
            if let Some(lane) = lane.as_ref() {
                lane.remember(&browser);
            }
            p.attach(&tab, browser);
            let browser = tab.browser.borrow().clone().expect("attached browser");
            if current() && p.owns_view(id, browser.widget()) {
                p.load_address(id, &browser, &url);
            }
        });
    }
}
