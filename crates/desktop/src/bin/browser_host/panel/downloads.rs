//! Capture HTTP GET download offers without letting WebKit write files.
use super::Inner;
use radiance_browser::{Download, same_site};
use std::rc::Rc;

fn suggested_name(raw: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let mut name = String::new();
    for ch in leaf.trim_start_matches('.').chars() {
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
    if name.is_empty() {
        "download".into()
    } else {
        name.to_owned()
    }
}

/// WebKitGTK ignores non-renderable responses without an attachment header.
/// Promote only a top-level response eligible for the same GET handoff as a
/// normal attachment; embedded frames and unsupported methods/statuses retain
/// WebKit's default policy.
pub(super) fn offer_nonrenderable_response(
    decision: &radiance_browser::webkit::ResponsePolicyDecision,
) -> bool {
    use radiance_browser::webkit::prelude::*;

    if !decision.is_main_frame_main_resource() || decision.is_mime_type_supported() {
        return false;
    }
    let (Some(request), Some(response)) = (decision.request(), decision.response()) else {
        return false;
    };
    let Some(uri) = response.uri() else {
        return false;
    };
    if !downloadable_get(
        request.http_method().as_deref(),
        request.uri().as_deref(),
        &uri,
        response.status_code(),
    ) {
        return false;
    }
    decision.download();
    true
}

fn downloadable_get(
    method: Option<&str>,
    request_uri: Option<&str>,
    response_uri: &str,
    status: u32,
) -> bool {
    method == Some("GET")
        && status == 200
        && request_uri == Some(response_uri)
        && radiance_http::server_key(response_uri).is_some()
}

/// WebKit is only the detector. No destination is ever assigned to its download.
pub(super) fn choose(panel: &Rc<Inner>, download: &Download, suggested: &str) {
    use radiance_browser::{
        gtk::{gio, glib, prelude::*},
        webkit::prelude::*,
    };
    use radiance_desktop::browser_bridge::DownloadOffer;

    let draining = panel.retiring.get() || panel.closing_last.get();
    if panel.owner_gone.get() || (!panel.enabled() && !draining) || panel.capture.borrow().is_some()
    {
        download.cancel();
        panel.notice(|catalog| catalog.browser_ui_download_capture_cancelled.as_ref());
        return;
    }
    let Some(request) = download.request() else {
        reject(panel, download);
        return;
    };
    let Some(response) = download.response() else {
        reject(panel, download);
        return;
    };
    let Some(url) = response.uri() else {
        reject(panel, download);
        return;
    };
    if !downloadable_get(
        request.http_method().as_deref(),
        request.uri().as_deref(),
        &url,
        response.status_code(),
    ) {
        reject(panel, download);
        return;
    }
    if panel.native_enabled() {
        let offered = super::native_downloads::response_total(&response)
            .zip(radiance_http::server_key(&url))
            .is_some_and(|(total, host)| {
                !draining
                    && panel.native_enabled()
                    && super::native_downloads::hold(
                        panel,
                        download,
                        suggested_name(suggested),
                        host,
                        total,
                    )
            });
        if !offered {
            reject(panel, download);
        }
        return;
    }
    let headers = request.http_headers();
    let header = |name: &str| {
        headers
            .as_ref()
            .and_then(|h| h.one(name))
            .map(|v| v.to_string())
    };
    let suggested = suggested_name(suggested);
    let origin = panel.download_origin(download, &suggested, &url);
    let mut offer = DownloadOffer {
        url: url.to_string(),
        suggested,
        origin,
        user_agent: header("User-Agent"),
        referer: header("Referer"),
        cookie: header("Cookie"),
    };
    if offer.context().is_none() {
        reject(panel, download);
        return;
    }
    // URIRequest omits network-process cookies. Reconstruct them only when
    // both the actual referrer and top-level view belong to the final URL's
    // schemeful site. The session jar still scopes cookies to the exact URL.
    let first_party = offer
        .referer
        .as_deref()
        .is_some_and(|r| same_site(r, &offer.url))
        && header("Sec-Fetch-Site")
            .as_deref()
            .is_none_or(|s| matches!(s, "same-origin" | "same-site"));
    let manager = if offer.cookie.is_none() && first_party {
        download
            .web_view()
            .filter(|view| {
                view.uri()
                    .as_deref()
                    .is_some_and(|uri| same_site(uri, &offer.url))
            })
            .and_then(|view| view.network_session())
            .and_then(|session| session.cookie_manager())
    } else {
        None
    };
    let id = panel.next_capture.get();
    panel.next_capture.set(id.wrapping_add(1));
    panel.capture.replace(Some((id, download.clone())));
    if let Some(manager) = manager {
        let cancellable = gio::Cancellable::new();
        let url = offer.url.clone();
        let weak = Rc::downgrade(panel);
        let timer = glib::timeout_add_local_once(std::time::Duration::from_secs(3), {
            let cancellable = cancellable.clone();
            move || cancellable.cancel()
        });
        manager.cookies(&url, Some(&cancellable.clone()), move |result| {
            // The timeout may already have fired. Remove it only on success.
            if !cancellable.is_cancelled() {
                timer.remove();
            }
            if let Ok(cookies) = result {
                let mut value = String::new();
                for mut cookie in cookies {
                    let Some(pair) = cookie.to_cookie_header() else {
                        continue;
                    };
                    if value.len() + pair.len() + 2 > 16 * 1024 {
                        value.clear();
                        break;
                    }
                    if !value.is_empty() {
                        value.push_str("; ");
                    }
                    value.push_str(&pair);
                }
                if !value.is_empty() {
                    offer.cookie = Some(value);
                }
            }
            if let Some(panel) = weak.upgrade() {
                finish(&panel, id, offer);
            }
        });
    } else {
        finish(panel, id, offer);
    }
}

fn reject(panel: &Inner, download: &Download) {
    download.cancel();
    panel.notice(|catalog| catalog.browser_ui_download_transfer_rejected.as_ref());
}

fn finish(panel: &Inner, id: u64, offer: radiance_desktop::browser_bridge::DownloadOffer) {
    if panel
        .capture
        .borrow()
        .as_ref()
        .is_none_or(|(request, _)| *request != id)
    {
        return;
    }
    let Some((_, download)) = panel.capture.take() else {
        return;
    };
    // Cancel before publishing the offer; the parent can start immediately.
    download.cancel();
    if !panel.owner_gone.get() && offer.context().is_some() {
        (panel.on_event)(super::PanelEvent::DownloadOffer(offer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cookie_capture_accepts_schemeful_sites_but_not_other_tenants() {
        for (a, b) in [
            ("https://example.com/page", "https://files.example.com/file"),
            ("https://app.example.co.uk", "https://cdn.example.co.uk"),
            ("http://127.0.0.1:9000", "http://127.0.0.1:9001"),
            ("https://example.com:80", "https://example.com:81"),
        ] {
            assert!(same_site(a, b), "{a} and {b}");
        }
        for (a, b) in [
            ("https://example.com", "https://example.com.attacker.test"),
            ("https://one.github.io", "https://two.github.io"),
            ("https://a.co.uk", "https://b.co.uk"),
            ("https://example.com", "http://example.com"),
            ("https://example.com", "https://evil.test"),
            ("http://127.0.0.1", "http://127.0.0.2"),
            ("file:///tmp/a", "file:///tmp/b"),
            ("https://user:password@example.com", "https://example.com"),
        ] {
            assert!(!same_site(a, b), "{a} and {b}");
        }
    }

    #[test]
    fn filename_is_only_a_safe_suggestion() {
        assert_eq!(suggested_name("../dir/file.zip"), "file.zip");
        assert_eq!(suggested_name("other\\folder\\file.zip"), "file.zip");
        assert_eq!(suggested_name(".."), "download");
        assert_eq!(suggested_name("a\u{202e}b"), "ab");
        assert_eq!(suggested_name("\u{202e}.hidden"), "hidden");
        assert!(suggested_name(&"界".repeat(400)).len() <= 180);
    }
}
