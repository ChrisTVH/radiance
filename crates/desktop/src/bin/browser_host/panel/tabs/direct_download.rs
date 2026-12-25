//! Copy a user-selected link into the independent HTTP download form.
use super::{Identity, Inner};
use crate::panel::PanelEvent;
use radiance_browser::{
    gtk::{self, gio, glib, prelude::*},
    webkit::{self, prelude::*},
};
use radiance_desktop::browser_bridge::DirectDownloadIntent;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(PartialEq, Eq)]
struct Snapshot {
    identity: Identity,
    catalog_epoch: u64,
    generation: u64,
    menu_epoch: u64,
    page: String,
}

struct Selection {
    ticket: u64,
    at: Instant,
    source: Snapshot,
    intent: DirectDownloadIntent,
}

// This is a manual URL handoff, not a navigation or a bypass to load a
// blocked popup. Never claim WebKit's document rules govern the HTTP worker.
fn snapshot(panel: &Inner, id: u64, view: &webkit::WebView, target: &str) -> Option<Snapshot> {
    if !panel.enabled()
        || panel.retiring.get()
        || panel.owner_gone.get()
        || !panel.direct_menu_presented.get()
        || !panel.direct_menu_focused.get()
        || panel.direct_menu_epoch.get() == u64::MAX
        || panel.tabs.active() != Some(id)
        || !view.is_mapped()
        || view.is_loading()
        || !panel.owns_view(id, view)
    {
        return None;
    }
    let config = panel.current()?;
    let tab = panel.tab(id)?;
    if !config.catalog_available
        || config.profile_root.is_none()
        || tab.identity.root != config.profile_root
        || tab.identity.id.is_some_and(|id| {
            config
                .profiles
                .get(id)
                .is_none_or(|profile| profile.mode() != tab.identity.mode)
        })
        || tab.popup_opener.borrow().is_some()
        || !panel
            .ready
            .borrow()
            .as_ref()
            .is_some_and(|ready| panel.filter_key().as_ref() == Some(&ready.key))
    {
        return None;
    }
    let page = view.uri()?.to_string();
    if radiance_http::server_key(&page).is_none()
        || page.split('#').next() == Some(target)
        || panel.blocks_popup(&page, target, "GET")
    {
        return None;
    }
    Some(Snapshot {
        identity: tab.identity.clone(),
        catalog_epoch: panel.catalog_epoch.get(),
        generation: panel.generation.get(),
        menu_epoch: panel.direct_menu_epoch.get(),
        page,
    })
}

fn native_gesture(menu: &webkit::ContextMenu) -> bool {
    let Some(event) = menu.event() else {
        return false;
    };
    if let Some(button) = event.downcast_ref::<gtk::gdk::ButtonEvent>() {
        return button.button() == 3;
    }
    if let Some(key) = event.downcast_ref::<gtk::gdk::KeyEvent>() {
        return key.keyval() == gtk::gdk::Key::Menu
            || (key.keyval() == gtk::gdk::Key::F10
                && event
                    .modifier_state()
                    .contains(gtk::gdk::ModifierType::SHIFT_MASK));
    }
    false
}

pub(super) fn install(view: &webkit::WebView, panel: &Rc<Inner>, id: u64) {
    let selection = Rc::new(RefCell::new(None::<Selection>));
    // The same URL can be reloaded or a view can be hidden and restored.
    // Invalidate the frozen target independently from URL equality.
    view.connect_load_changed({
        let selection = Rc::clone(&selection);
        move |_, _| {
            selection.borrow_mut().take();
        }
    });
    view.connect_uri_notify({
        let selection = Rc::clone(&selection);
        move |_| {
            selection.borrow_mut().take();
        }
    });
    view.connect_unmap({
        let selection = Rc::clone(&selection);
        move |_| {
            selection.borrow_mut().take();
        }
    });
    view.connect_context_menu_dismissed({
        let selection = Rc::clone(&selection);
        move |_| {
            // GtkModelButton closes the popover before synchronously activating
            // its action. Invalidate this ticket when that dispatch returns.
            let ticket = selection.borrow().as_ref().map(|value| value.ticket);
            let selection = Rc::clone(&selection);
            glib::idle_add_local_once(move || {
                if selection.borrow().as_ref().map(|value| value.ticket) == ticket {
                    selection.borrow_mut().take();
                }
            });
        }
    });
    let weak = Rc::downgrade(panel);
    let menu_serial = Cell::new(0u64);
    view.connect_context_menu(move |view, menu, hit| {
        selection.borrow_mut().take();
        let Some(panel) = weak.upgrade() else {
            return false;
        };
        if !hit.context_is_link() || !native_gesture(menu) {
            return false;
        }
        let Some(uri) = hit.link_uri() else {
            return false;
        };
        // URL fragments are not sent in HTTP requests. Keep the complete query
        // and path spelling supplied by WebKit; do not probe or infer a file type.
        let serial = panel.next_direct_intent.get();
        let Some(next) = serial.checked_add(1) else {
            return false;
        };
        let intent = DirectDownloadIntent {
            serial,
            url: uri.split('#').next().unwrap_or_default().to_owned(),
        };
        if !intent.valid() {
            return false;
        }
        let Some(source) = snapshot(&panel, id, view, &intent.url) else {
            return false;
        };
        let Some(ticket) = menu_serial.get().checked_add(1) else {
            return false;
        };
        panel.next_direct_intent.set(next);
        menu_serial.set(ticket);
        let Some(config) = panel.current() else {
            return false;
        };
        let label = config
            .language
            .catalog()
            .browser_ui_download_link_radiance
            .as_ref();
        selection.replace(Some(Selection {
            ticket,
            at: Instant::now(),
            source,
            intent,
        }));
        let action = gio::SimpleAction::new("radiance-direct-download", None);
        action.connect_activate({
            let selection = Rc::clone(&selection);
            let weak = Rc::downgrade(&panel);
            let native = view.downgrade();
            move |action, _| {
                if !selection
                    .borrow()
                    .as_ref()
                    .is_some_and(|value| value.ticket == ticket)
                {
                    return;
                }
                let Some(value) = selection.borrow_mut().take() else {
                    return;
                };
                action.set_enabled(false);
                let (Some(panel), Some(view)) = (weak.upgrade(), native.upgrade()) else {
                    return;
                };
                if value.at.elapsed() <= Duration::from_secs(60)
                    && snapshot(&panel, id, &view, &value.intent.url).as_ref()
                        == Some(&value.source)
                {
                    (panel.on_event)(PanelEvent::DirectDownloadIntent(value.intent));
                }
            }
        });
        // Preserve all native menu items (copy/open/download, accessibility,
        // keyboard navigation). Only this separate action opens the form.
        menu.append(&webkit::ContextMenuItem::from_gaction(&action, label, None));
        false
    });
}
