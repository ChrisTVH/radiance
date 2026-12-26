//! Observe native GTK focus traversal without inspecting or injecting into the DOM.
use super::Host;
use radiance_browser::gtk::{self, gdk, glib, prelude::*, subclass::prelude::*};
use radiance_desktop::browser_bridge::{BrowserInput, FocusDirection, FocusTravel, HostEvent};
use radiance_platform::offscreen::Input;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

const RESPONSE_WINDOW: Duration = Duration::from_secs(1);
type Boundary = Box<dyn Fn(gtk::DirectionType) -> bool>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Window {
        pub(super) boundary: RefCell<Option<Boundary>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Window {
        const NAME: &'static str = "RadiancePrivateFocusWindow";
        type Type = super::Window;
        type ParentType = gtk::ApplicationWindow;
    }

    impl ObjectImpl for Window {}
    impl WidgetImpl for Window {
        fn focus(&self, direction: gtk::DirectionType) -> bool {
            if self
                .boundary
                .borrow()
                .as_ref()
                .is_some_and(|f| f(direction))
            {
                true
            } else {
                self.parent_focus(direction)
            }
        }
    }
    impl WindowImpl for Window {}
    impl ApplicationWindowImpl for Window {}
}

glib::wrapper! {
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
                    gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}
use gtk::gio;

impl Window {
    pub(super) fn observe(&self, host: &Rc<Host>) {
        let weak = Rc::downgrade(host);
        self.imp().boundary.replace(Some(Box::new(move |direction| {
            weak.upgrade()
                .is_some_and(|host| host.native_boundary(direction))
        })));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(host);
        keys.connect_key_pressed(move |_, key, code, state| {
            if let Some(host) = weak.upgrade() {
                host.observe_native_tab(key, code, state);
            }
            glib::Propagation::Proceed
        });
        self.add_controller(keys);
    }
}

#[derive(Debug, Clone, Copy)]
struct Grant {
    travel: FocusTravel,
    revision: u64,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Traversal {
    last: Cell<u64>,
    offer: Cell<Option<Grant>>,
    dispatched: Cell<Option<Grant>>,
    native: Cell<Option<Grant>>,
    preedit: Cell<bool>,
}

impl Traversal {
    fn next(&self, travel: FocusTravel, revision: u64) -> Option<Grant> {
        self.cancel();
        if !travel.valid() || travel.nonce <= self.last.get() {
            return None;
        }
        self.last.set(travel.nonce);
        Some(Grant {
            travel,
            revision,
            deadline: Instant::now() + RESPONSE_WINDOW,
        })
    }

    pub(super) fn clear(&self) {
        self.preedit.set(false);
        self.cancel();
    }

    pub(super) fn cancel(&self) {
        self.offer.set(None);
        self.dispatched.set(None);
        self.native.set(None);
    }
}

fn direction(value: gtk::DirectionType) -> Option<FocusDirection> {
    match value {
        gtk::DirectionType::TabForward => Some(FocusDirection::Forward),
        gtk::DirectionType::TabBackward => Some(FocusDirection::Backward),
        _ => None,
    }
}

fn physical_tab(key: gdk::Key, code: u32, mask: gdk::ModifierType) -> Option<FocusDirection> {
    // The private seat uses Wayland/XKB keycodes (evdev + 8), not a DOM event.
    let blocked = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::META_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::HYPER_MASK;
    if code != 23 || mask.intersects(blocked) {
        return None;
    }
    match (key, mask.contains(gdk::ModifierType::SHIFT_MASK)) {
        (gdk::Key::Tab, false) => Some(FocusDirection::Forward),
        (gdk::Key::ISO_Left_Tab | gdk::Key::Tab, true) => Some(FocusDirection::Backward),
        _ => None,
    }
}

impl Host {
    fn travel_view(&self, grant: Grant) -> Option<radiance_browser::webkit::WebView> {
        if grant.deadline < Instant::now()
            || grant.revision == u64::MAX
            || grant.revision != self.source_revision.get()
            || grant.travel.frame != self.last_frame_generation.get()
            || !self.paint_visible()
            || self
                .paint_generation
                .get()
                .is_some_and(|_| !self.paint_reported.get())
            || self.traversal.preedit.get()
        {
            return None;
        }
        self.panel.traversal_view(grant.travel.tab)
    }

    fn view_has_focus(&self, view: &radiance_browser::webkit::WebView) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|focus| focus == *view)
    }

    pub(super) fn offer_travel(&self, travel: FocusTravel) {
        if let Some(grant) = self.traversal.next(travel, self.source_revision.get())
            && self
                .travel_view(grant)
                .is_some_and(|view| self.view_has_focus(&view))
        {
            self.traversal.offer.set(Some(grant));
        }
    }

    pub(super) fn enter_travel(&self, travel: FocusTravel) {
        if let Some(grant) = self.traversal.next(travel, self.source_revision.get())
            && let Some(view) = self.travel_view(grant)
        {
            // Native WebKit owns DOM focus order. GTK child_focus(backward)
            // can focus its internal key-binding translator rather than the
            // document. Grab the view itself; the parent may then deliver
            // the original physical key once under normal keyboard authority.
            view.grab_focus();
        }
    }

    pub(super) fn note_traversal_input(&self, event: &BrowserInput) {
        // Only the next actual physical Tab press may consume an offer.
        let offer = self.traversal.offer.take();
        match event {
            BrowserInput::RawKey {
                code: 15,
                pressed: true,
                ..
            }
            | BrowserInput::Key {
                code: 15,
                pressed: true,
            } => {
                self.traversal.cancel();
                if let Some(grant) = offer
                    && self
                        .travel_view(grant)
                        .is_some_and(|view| self.view_has_focus(&view))
                {
                    self.traversal.dispatched.set(Some(grant));
                }
            }
            BrowserInput::RawKey { pressed: false, .. }
            | BrowserInput::Key { pressed: false, .. }
            | BrowserInput::RawKeyboardState { .. }
            | BrowserInput::Pointer(_)
            | BrowserInput::Scroll { .. } => {
                // Asynchronous native focus replies may follow key release.
            }
            BrowserInput::Ime { input, .. } => {
                let composing = match input {
                    radiance_desktop::browser_bridge::ImeInput::Batch { preedit, .. }
                    | radiance_desktop::browser_bridge::ImeInput::Preedit(preedit, _) => {
                        !preedit.is_empty()
                    }
                    radiance_desktop::browser_bridge::ImeInput::Commit(_)
                    | radiance_desktop::browser_bridge::ImeInput::Closed => false,
                };
                self.traversal.preedit.set(composing);
                self.traversal.cancel();
            }
            BrowserInput::Focus(false) | BrowserInput::RawKeyboardRevoked => {
                self.traversal.preedit.set(false);
                self.traversal.cancel();
            }
            _ => self.traversal.cancel(),
        }
    }

    fn observe_native_tab(&self, key: gdk::Key, code: u32, state: gdk::ModifierType) {
        // Raw seat modifiers may be delivered immediately before the Tab.
        // They cannot authorize focus traversal; the actual Tab state is checked.
        if matches!(
            key,
            gdk::Key::Shift_L
                | gdk::Key::Shift_R
                | gdk::Key::Control_L
                | gdk::Key::Control_R
                | gdk::Key::Alt_L
                | gdk::Key::Alt_R
                | gdk::Key::Meta_L
                | gdk::Key::Meta_R
                | gdk::Key::Super_L
                | gdk::Key::Super_R
        ) {
            return;
        }
        let dispatched = self.traversal.dispatched.take();
        self.traversal.native.set(None);
        if let Some(grant) = dispatched
            && physical_tab(key, code, state) == Some(grant.travel.direction)
            && self
                .travel_view(grant)
                .is_some_and(|view| self.view_has_focus(&view))
        {
            self.traversal.native.set(Some(grant));
        }
    }

    fn native_boundary(&self, native: gtk::DirectionType) -> bool {
        let Some(grant) = self.traversal.native.take() else {
            return false;
        };
        if direction(native) != Some(grant.travel.direction)
            || !self
                .travel_view(grant)
                .is_some_and(|view| self.view_has_focus(&view))
        {
            return false;
        }
        // Stop the private raw seat before informing the parent. Do not
        // synthesize/replay a Tab or let further keys hit the old document.
        self.traversal.cancel();
        self.clear_focus();
        self.compositor.input(Input::Focus(false));
        self.sink.emit(HostEvent::FocusExited(grant.travel));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_physical_unmodified_tab_or_shift_tab_matches() {
        use gdk::{Key, ModifierType as M};
        assert_eq!(
            physical_tab(Key::Tab, 23, M::empty()),
            Some(FocusDirection::Forward)
        );
        assert_eq!(
            physical_tab(Key::ISO_Left_Tab, 23, M::SHIFT_MASK),
            Some(FocusDirection::Backward)
        );
        assert_eq!(physical_tab(Key::Tab, 24, M::empty()), None);
        assert_eq!(physical_tab(Key::Tab, 23, M::CONTROL_MASK), None);
        assert_eq!(
            physical_tab(Key::ISO_Left_Tab, 23, M::ALT_MASK | M::SHIFT_MASK),
            None
        );
    }

    #[test]
    fn travel_nonce_is_one_shot() {
        let state = Traversal::default();
        let travel = FocusTravel {
            nonce: 1,
            tab: 2,
            frame: 3,
            direction: FocusDirection::Forward,
        };
        let grant = state.next(travel, 4).unwrap();
        assert_eq!(grant.revision, 4);
        state.offer.set(Some(grant));
        assert!(state.next(travel, 4).is_none());
        assert!(state.offer.get().is_none());
        assert!(state.next(FocusTravel { nonce: 2, ..travel }, 5).is_some());
    }
}
