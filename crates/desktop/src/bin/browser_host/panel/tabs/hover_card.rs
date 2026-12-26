//! Tab-aligned, non-modal hover cards. Hover never restores a dormant browsing view.

use super::{Inner, Tab};
use radiance_browser::{
    gtk::{self, gdk, gio, glib, prelude::*},
    webkit::prelude::*,
};
use radiance_desktop::{
    i18n::{ByteUnits, Language, render},
    theme::Colors,
};
use radiance_platform::browser::{BrowserMemory, browser_memory};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use super::labels::{domain, safe_label};

const MEMORY_CACHE: Duration = Duration::from_secs(3);

fn memory_text(lang: &Language, units: ByteUnits, sample: Option<BrowserMemory>) -> String {
    let (kib, metric) = match sample {
        Some(BrowserMemory::PssKiB(kib)) => (kib, "PSS"),
        Some(BrowserMemory::RssKiB(kib)) => (kib, "RSS"),
        None => {
            return lang
                .catalog()
                .browser_ui_web_memory_unavailable
                .as_ref()
                .to_owned();
        }
    };
    let size = lang.format_byte_size(kib.saturating_mul(1024), units);
    render(
        lang.catalog().browser_ui_web_memory_total.as_ref(),
        &[("size", size.as_str()), ("metric", metric)],
    )
}

fn unloaded_text<'a>(tab: &Tab, lang: &'a Language) -> &'a str {
    if tab.hibernated.get() {
        lang.catalog().browser_ui_memory_hibernated.as_ref()
    } else if tab.suspended.borrow().is_some() {
        lang.catalog().browser_ui_memory_suspended.as_ref()
    } else {
        lang.catalog().browser_ui_memory_unloaded.as_ref()
    }
}

struct HoverCard {
    widget: gtk::Box,
    title: gtk::Label,
    domain: gtk::Label,
    profile: gtk::Label,
    separator: gtk::DrawingArea,
    memory: gtk::Label,
    gauge: gtk::DrawingArea,
    memory_row: gtk::Box,
    pending: Cell<bool>,
    last: Cell<Option<(Instant, Option<BrowserMemory>)>>,
}

fn label(class: &str, name: &str, lines: i32) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_widget_name(name);
    label.set_xalign(0.0);
    label.set_halign(gtk::Align::Fill);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_lines(lines);
    label
}

impl HoverCard {
    fn new() -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        widget.add_css_class("radiance-tab-hover-card");
        widget.set_widget_name("radiance-browser-tab-hover-card");
        widget.set_can_target(false);

        let title = label("tab-hover-title", "radiance-browser-tab-hover-title", 6);
        let domain = label("tab-hover-domain", "radiance-browser-tab-hover-domain", 2);
        let profile = label("tab-hover-profile", "radiance-browser-tab-hover-profile", 2);
        let separator = super::super::chrome::hatched_rule();
        separator.add_css_class("tab-hover-separator");
        let memory_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let gauge = gtk::DrawingArea::new();
        gauge.add_css_class("tab-hover-gauge");
        gauge.set_valign(gtk::Align::Center);
        gauge.set_draw_func(|area, cr, width, height| {
            let size = f64::from(width.min(height));
            if size <= 0.0 {
                return;
            }
            let ink = area.color();
            cr.set_source_rgba(
                ink.red().into(),
                ink.green().into(),
                ink.blue().into(),
                ink.alpha().into(),
            );
            cr.translate(
                (f64::from(width) - size) / 2.0,
                (f64::from(height) - size) / 2.0,
            );
            cr.scale(size / 24.0, size / 24.0);
            cr.set_line_width(2.0);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_line_join(gtk::cairo::LineJoin::Round);
            cr.arc(12.0, 14.0, 9.0, std::f64::consts::PI, std::f64::consts::TAU);
            cr.line_to(21.0, 18.0);
            cr.line_to(3.0, 18.0);
            cr.close_path();
            cr.move_to(12.0, 14.0);
            cr.line_to(16.5, 9.5);
            let _ = cr.stroke();
        });
        let memory = label("tab-hover-memory", "radiance-browser-tab-hover-memory", 3);
        memory_row.append(&gauge);
        memory_row.append(&memory);
        widget.append(&title);
        widget.append(&domain);
        widget.append(&profile);
        widget.append(&separator);
        widget.append(&memory_row);
        Rc::new(Self {
            widget,
            title,
            domain,
            profile,
            separator,
            memory,
            gauge,
            memory_row,
            pending: Cell::new(false),
            last: Cell::new(None),
        })
    }

    fn scale(&self, width: i32, height: i32, scale: u16) {
        let factor = f64::from(scale.clamp(500, 4000)) / 1000.0;
        // Respect a compact panel and enlarged UI text instead of requesting
        // an unbounded natural width from a page-controlled title.
        let chars = ((f64::from(width) - 30.0 * factor) / (8.0 * factor))
            .floor()
            .clamp(8.0, 38.0) as i32;
        let memory_chars = (chars - 3).max(6);
        self.title.set_max_width_chars(chars);
        self.title.set_width_chars(chars);
        self.domain.set_max_width_chars(chars);
        self.profile.set_max_width_chars(chars);
        self.memory.set_max_width_chars(memory_chars);
        self.memory.set_width_chars(memory_chars);
        let title_lines = ((f64::from(height) / (22.0 * factor)) as i32 - 8).clamp(1, 6);
        self.title.set_lines(title_lines);
        self.widget.set_spacing((4.0 * factor).round() as i32);
        self.separator
            .set_content_height((5.0 * factor).round().max(1.0) as i32);
        self.memory_row.set_spacing((5.0 * factor).round() as i32);
        let icon = (16.0 * factor).round() as i32;
        self.gauge.set_content_width(icon);
        self.gauge.set_content_height(icon);
    }

    fn refresh(self: &Rc<Self>, panel: &Rc<Inner>, tab: &Rc<Tab>) -> bool {
        let Some(config) = panel.current() else {
            return false;
        };
        let lang = &config.language;
        self.scale(
            panel.ui.root.width(),
            panel.ui.root.height(),
            config.text_scale_millis,
        );
        let browser = tab.browser.borrow();
        let page_domain = browser
            .as_ref()
            .and_then(|browser| browser.widget().uri())
            .and_then(|uri| domain(uri.as_str()))
            .or_else(|| {
                tab.suspended
                    .borrow()
                    .as_ref()
                    .and_then(|tab| tab.domain())
                    .map(str::to_owned)
            })
            .or_else(|| {
                tab.pin
                    .borrow()
                    .as_ref()
                    .and_then(|pin| domain(&pin.page.url))
            });
        let live = browser.is_some();
        drop(browser);
        let title = safe_label(tab.title.borrow().as_str());
        self.title.set_text(if title.is_empty() {
            lang.catalog().browser_ui_new_tab.as_ref()
        } else {
            &title
        });
        self.domain
            .set_text(page_domain.as_deref().unwrap_or_default());
        self.domain.set_visible(page_domain.is_some());
        let profile = tab
            .identity
            .id
            .and_then(|id| config.profiles.get(id))
            .map(|profile| {
                let name = safe_label(profile.name());
                render(
                    lang.catalog().browser_ui_profile_label.as_ref(),
                    &[("name", name.as_str())],
                )
            });
        self.profile
            .set_text(profile.as_deref().unwrap_or_default());
        self.profile.set_visible(profile.is_some());

        if !live {
            self.memory.set_text(unloaded_text(tab, lang));
            return true;
        }
        if let Some((time, sample)) = self.last.get()
            && time.elapsed() < MEMORY_CACHE
        {
            self.memory
                .set_text(&memory_text(lang, config.units, sample));
            return true;
        }
        self.memory
            .set_text(lang.catalog().browser_ui_web_memory_measuring.as_ref());
        if self.pending.replace(true) {
            return true;
        }
        let weak_card = Rc::downgrade(self);
        let weak_panel = Rc::downgrade(panel);
        let weak_tab = Rc::downgrade(tab);
        // Sampling is demand-driven (no recurring polling). A dropped tab does
        // not retain either the browser or the card through the worker.
        glib::spawn_future_local(async move {
            let sample = gio::spawn_blocking(browser_memory).await.ok().flatten();
            if let Some(card) = weak_card.upgrade() {
                card.pending.set(false);
                card.last.set(Some((Instant::now(), sample)));
                if let (Some(panel), Some(tab)) = (weak_panel.upgrade(), weak_tab.upgrade())
                    && let Some(config) = panel.current()
                {
                    let text = if tab.browser.borrow().is_some() {
                        memory_text(&config.language, config.units, sample)
                    } else {
                        unloaded_text(&tab, &config.language).to_owned()
                    };
                    card.memory.set_text(&text);
                }
            }
        });
        true
    }
}

const HOVER_DELAY: Duration = Duration::from_millis(450);
const HOVER_REENTRY: Duration = Duration::from_millis(300);
const HOVER_GAP: u16 = 6;

/// One pointer-hover session per browser strip. A cancelled initial dwell
/// never earns the fast path; only a visible card does.
#[derive(Default)]
pub(in crate::panel) struct HoverSession {
    visible: RefCell<Option<Weak<HoverState>>>,
    last_exit: Cell<Option<Instant>>,
}

impl HoverSession {
    fn delay_at(&self, now: Instant) -> Duration {
        if self
            .visible
            .borrow()
            .as_ref()
            .is_some_and(|state| state.strong_count() != 0)
            || self
                .last_exit
                .get()
                .is_some_and(|exit| now.saturating_duration_since(exit) <= HOVER_REENTRY)
        {
            Duration::ZERO
        } else {
            HOVER_DELAY
        }
    }

    fn claim(&self, state: &Rc<HoverState>) {
        let previous = self.visible.replace(Some(Rc::downgrade(state)));
        if let Some(previous) = previous.and_then(|state| state.upgrade())
            && !Rc::ptr_eq(&previous, state)
        {
            previous.hide();
        }
        self.last_exit.set(None);
    }

    fn release(&self, state: &Rc<HoverState>, pointer_exit: bool) {
        let owns_card = self
            .visible
            .borrow()
            .as_ref()
            .is_some_and(|owner| owner.ptr_eq(&Rc::downgrade(state)));
        if owns_card {
            self.visible.borrow_mut().take();
            self.last_exit.set(
                if pointer_exit
                    && state
                        .popup
                        .borrow()
                        .as_ref()
                        .is_some_and(|popup| popup.is_mapped())
                {
                    Some(Instant::now())
                } else {
                    None
                },
            );
        }
    }

    pub(in crate::panel) fn dismiss_visible(&self) {
        let state = self.visible.borrow_mut().take();
        if let Some(state) = state.and_then(|state| state.upgrade()) {
            state.hide();
        }
        self.reset_grace();
    }

    fn reset_grace(&self) {
        self.last_exit.set(None);
    }
}

#[derive(Default)]
struct HoverState {
    card: RefCell<Option<Rc<HoverCard>>>,
    popup: RefCell<Option<gtk::Popover>>,
    dwell: RefCell<Option<glib::SourceId>>,
    guard: RefCell<Option<glib::SourceId>>,
    over_close: Cell<bool>,
}

impl HoverState {
    fn hide(&self) {
        if let Some(timer) = self.dwell.borrow_mut().take() {
            timer.remove();
        }
        if let Some(timer) = self.guard.borrow_mut().take() {
            timer.remove();
        }
        self.close_popup();
    }

    fn close_popup(&self) {
        let popup = self.popup.borrow_mut().take();
        if let Some(popup) = popup {
            popup.popdown();
            popup.set_child(None::<&gtk::Widget>);
            if let Some(parent) = popup
                .parent()
                .and_then(|parent| parent.downcast::<gtk::Overlay>().ok())
            {
                parent.remove_overlay(&popup);
            }
        }
    }

    fn eligible(panel: &Inner, tab: &Tab, motion: &gtk::EventControllerMotion) -> bool {
        panel.enabled()
            && tab.native().strip.is_mapped()
            && motion.contains_pointer()
            && tab
                .native()
                .strip
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok())
                .is_some_and(|window| window.is_active())
            && tab
                .native()
                .menu
                .borrow()
                .as_ref()
                .is_none_or(|menu| !menu.is_mapped())
    }

    fn show(
        self: &Rc<Self>,
        panel: &Rc<Inner>,
        tab: &Rc<Tab>,
        motion: &gtk::EventControllerMotion,
    ) {
        if !Self::eligible(panel, tab, motion) {
            return;
        }
        let Some(config) = panel.current() else {
            return;
        };
        let card = Rc::clone(self.card.borrow_mut().get_or_insert_with(HoverCard::new));
        if !card.refresh(panel, tab) {
            return;
        }

        // GTK popovers center over their pointing rectangle. Give GTK a
        // rectangle as wide as the card and start it at the desired left
        // edge, rather than centering the card on a potentially tiny pin.
        let popup = gtk::Popover::new();
        popup.set_widget_name("radiance-browser-tab-hover-popover");
        popup.add_css_class("radiance-tab-hover-popover");
        popup.set_has_arrow(false);
        popup.set_autohide(false);
        popup.set_focusable(false);
        popup.set_can_target(false);
        popup.set_position(gtk::PositionType::Bottom);
        popup.set_child(Some(&card.widget));
        // The icon slot already has a fixed-size GtkOverlay. Exclude the
        // native popover from overlay measurement so the tab and its
        // neighbors cannot grow when the card appears.
        popup.set_halign(gtk::Align::Start);
        popup.set_valign(gtk::Align::Start);
        tab.icon.widget().add_overlay(&popup);
        tab.icon.widget().set_measure_overlay(&popup, false);
        tab.icon.widget().set_clip_overlay(&popup, false);

        let scale = config.text_scale_millis;
        let gap = crate::panel::chrome::scaled(HOVER_GAP, scale).round() as i32;
        let border = crate::panel::chrome::scaled(1, scale).round().max(1.) as i32;
        let (_, content_width, _, _) = card.widget.measure(gtk::Orientation::Horizontal, -1);
        let width = content_width.saturating_add(2 * border).max(1);
        let (Some(bounds), Some(anchor_bounds)) = (
            tab.native().strip.compute_bounds(&panel.ui.root),
            tab.icon.widget().compute_bounds(&panel.ui.root),
        ) else {
            popup.set_child(None::<&gtk::Widget>);
            tab.icon.widget().remove_overlay(&popup);
            return;
        };
        let tab_left = bounds.x().round() as i32;
        let left = tab_left.clamp(gap, (panel.ui.root.width() - gap - width).max(gap));
        popup.set_pointing_to(Some(&gdk::Rectangle::new(
            left - anchor_bounds.x().round() as i32,
            0,
            width,
            (bounds.y() + bounds.height() - anchor_bounds.y())
                .round()
                .max(1.) as i32,
        )));
        popup.set_offset(0, gap);
        let pass_through = |popup: &gtk::Popover| {
            if let Some(surface) = popup.surface() {
                // Empty native input region: the popup never steals clicks
                // from the live WebView or extends the tab's hover region.
                surface.set_input_region(Some(&gtk::cairo::Region::create()));
            }
        };
        popup.connect_map(pass_through);
        panel.hover_session.claim(self);
        self.popup.replace(Some(popup.clone()));
        popup.popup();
        pass_through(&popup);

        // A panel may be blocked, concealed, resized or lose focus while the
        // pointer remains stationary. Check only while a card is visible.
        let weak_state = Rc::downgrade(self);
        let weak_panel = Rc::downgrade(panel);
        let weak_tab = Rc::downgrade(tab);
        let weak_motion = motion.downgrade();
        let initial_size = (panel.ui.root.width(), panel.ui.root.height());
        self.guard.replace(Some(glib::timeout_add_local(
            Duration::from_millis(60),
            move || {
                let Some(state) = weak_state.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if let (Some(panel), Some(tab), Some(motion)) = (
                    weak_panel.upgrade(),
                    weak_tab.upgrade(),
                    weak_motion.upgrade(),
                ) && Self::eligible(&panel, &tab, &motion)
                    && (panel.ui.root.width(), panel.ui.root.height()) == initial_size
                    && tab.native().strip.compute_bounds(&panel.ui.root) == Some(bounds)
                    && state
                        .popup
                        .borrow()
                        .as_ref()
                        .is_some_and(|popup| popup.is_mapped())
                {
                    return glib::ControlFlow::Continue;
                }
                state.guard.borrow_mut().take();
                if let Some(panel) = weak_panel.upgrade() {
                    panel.hover_session.release(&state, false);
                }
                state.close_popup();
                glib::ControlFlow::Break
            },
        )));
    }
}

fn over_close(tab: &Tab, x: f64, y: f64) -> bool {
    tab.native().close.is_mapped()
        && tab
            .native()
            .close
            .compute_bounds(&tab.native().strip)
            .is_some_and(|bounds| {
                x >= f64::from(bounds.x())
                    && x < f64::from(bounds.x() + bounds.width())
                    && y >= f64::from(bounds.y())
                    && y < f64::from(bounds.y() + bounds.height())
            })
}

impl HoverState {
    fn dismiss(self: &Rc<Self>, panel: &Weak<Inner>, pointer_exit: bool) {
        if let Some(panel) = panel.upgrade() {
            panel.hover_session.release(self, pointer_exit);
        }
        self.hide();
    }

    fn schedule(
        self: &Rc<Self>,
        panel: std::rc::Weak<Inner>,
        tab: std::rc::Weak<Tab>,
        controller: &gtk::EventControllerMotion,
    ) {
        let Some(owner) = panel.upgrade() else {
            return;
        };
        let delay = owner.hover_session.delay_at(Instant::now());
        let weak_state = Rc::downgrade(self);
        let weak_motion = controller.downgrade();
        // Also defer the zero-delay path to the main loop, after GTK finishes
        // dispatching enter/leave and updating the pointer target.
        self.dwell
            .replace(Some(glib::timeout_add_local_once(delay, move || {
                if let Some(state) = weak_state.upgrade() {
                    state.dwell.borrow_mut().take();
                    if !state.over_close.get()
                        && let (Some(panel), Some(tab), Some(motion)) =
                            (panel.upgrade(), tab.upgrade(), weak_motion.upgrade())
                    {
                        state.show(&panel, &tab, &motion);
                    }
                }
            })));
    }
}

impl Inner {
    pub(super) fn bind_tab_hover_card(self: &Rc<Self>, tab: &Rc<Tab>) {
        let state = Rc::new(HoverState::default());
        let motion = gtk::EventControllerMotion::new();
        let panel = Rc::downgrade(self);
        let tab_ref = Rc::downgrade(tab);
        let hover = Rc::clone(&state);
        let weak_panel = panel.clone();
        let weak_tab = tab_ref.clone();
        motion.connect_enter(move |controller, x, y| {
            hover.dismiss(&weak_panel, true);
            let close = weak_tab.upgrade().is_some_and(|tab| over_close(&tab, x, y));
            hover.over_close.set(close);
            if !close {
                hover.schedule(weak_panel.clone(), weak_tab.clone(), controller);
            }
        });
        let hover = Rc::clone(&state);
        let motion_panel = panel.clone();
        motion.connect_motion(move |controller, x, y| {
            let close = tab_ref.upgrade().is_some_and(|tab| over_close(&tab, x, y));
            let was_close = hover.over_close.replace(close);
            if close != was_close {
                hover.dismiss(&motion_panel, true);
                if !close {
                    hover.schedule(motion_panel.clone(), tab_ref.clone(), controller);
                }
            }
        });
        let hover = Rc::clone(&state);
        let leave_panel = panel.clone();
        motion.connect_leave(move |_| hover.dismiss(&leave_panel, true));
        tab.native().strip.add_controller(motion);

        // Observe presses without claiming their event sequences. Selection,
        // close buttons and the existing right-click menu remain authoritative.
        let clicks = gtk::EventControllerLegacy::new();
        clicks.set_propagation_phase(gtk::PropagationPhase::Capture);
        let hover = Rc::clone(&state);
        let click_panel = panel.clone();
        clicks.connect_event(move |_, event| {
            if matches!(
                event.event_type(),
                gdk::EventType::ButtonPress | gdk::EventType::TouchBegin | gdk::EventType::KeyPress
            ) {
                if let Some(panel) = click_panel.upgrade() {
                    panel.hover_session.reset_grace();
                }
                hover.dismiss(&click_panel, false);
            }
            glib::Propagation::Proceed
        });
        tab.native().strip.add_controller(clicks);
        tab.native()
            .strip
            .connect_unmap(move |_| state.dismiss(&panel, false));
    }
}

pub(in crate::panel) fn css(c: Colors, scale: u16) -> String {
    let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let (panel, rule, text, muted) = (rgb(c.panel), rgb(c.rule), rgb(c.text), rgb(c.muted));
    let [p1, p8, p13] = [1, 8, 13].map(|v| crate::panel::chrome::scaled(v, scale));
    format!(
        ".radiance-tab-hover-popover {{padding:0;margin:0;background:transparent;box-shadow:none;}}
         .radiance-tab-hover-popover > contents {{background:{panel};border:{p1}px solid {rule};border-radius:0;box-shadow:none;padding:0;}}
         .radiance-tab-hover-card {{background:{panel};padding:{p8}px;}}
         .radiance-tab-hover-card label {{padding:0;color:{text};font-size:{p13}px;}}
         .radiance-tab-hover-card .tab-hover-title {{font-weight:600;}}
         .radiance-tab-hover-card .tab-hover-domain,
         .radiance-tab-hover-card .tab-hover-profile,
         .radiance-tab-hover-card .tab-hover-gauge {{color:{muted};}}
         .radiance-tab-hover-card .tab-hover-separator {{background:transparent;color:{rule};border:0;}}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::theme::Appearance;

    #[test]
    fn hover_delay_is_shared_only_after_real_visibility() {
        let session = HoverSession::default();
        let now = Instant::now();
        let first = Rc::new(HoverState::default());
        let second = Rc::new(HoverState::default());
        assert_eq!(session.delay_at(now), HOVER_DELAY);
        session.release(&first, true);
        assert_eq!(session.delay_at(now), HOVER_DELAY);
        session.claim(&first);
        assert_eq!(session.delay_at(now), Duration::ZERO);
        session.release(&second, false);
        assert_eq!(session.delay_at(now), Duration::ZERO);
        session.claim(&second);
        session.release(&first, true);
        assert_eq!(session.delay_at(now), Duration::ZERO);
        session.release(&second, false);
        assert_eq!(session.delay_at(now), HOVER_DELAY);
        session.last_exit.set(Some(now));
        assert_eq!(session.delay_at(now + HOVER_REENTRY), Duration::ZERO);
        assert_eq!(
            session.delay_at(now + HOVER_REENTRY + Duration::from_millis(1)),
            HOVER_DELAY
        );
        session.reset_grace();
        assert_eq!(session.delay_at(now), HOVER_DELAY);
    }

    #[test]
    fn domain_never_displays_credentials_or_signed_paths() {
        assert_eq!(
            domain("https://name:secret@fixture.test:8443/file?token=secret#foo"),
            Some("fixture.test".into())
        );
        assert_eq!(
            domain("https://[::1]:8080/?token=secret"),
            Some("::1".into())
        );
        assert_eq!(domain("about:blank"), None);
        assert_eq!(domain("file:///private/path"), None);
        assert_eq!(safe_label("title\n\u{202e}"), "title");
    }

    #[test]
    fn memory_counters_are_labeled_browser_wide_and_not_per_tab() {
        assert_eq!(
            memory_text(
                &Language::English,
                ByteUnits::Iec,
                Some(BrowserMemory::PssKiB(1025))
            ),
            "Web content (total): 1.0 MiB (PSS)"
        );
        assert_eq!(
            memory_text(
                &Language::Spanish,
                ByteUnits::Si,
                Some(BrowserMemory::RssKiB(2048))
            ),
            "Memoria web (total): 2,1 MB (RSS)"
        );
        assert_eq!(
            memory_text(&Language::Spanish, ByteUnits::Iec, None),
            "Memoria web: no disponible"
        );
    }

    #[test]
    fn tooltip_style_uses_bounded_native_palette_scaling() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            let style = css(colors, 1500);
            assert!(style.contains("font-size:19.5px"));
            assert!(!style.contains("border-left"));
            assert!(style.contains(".radiance-tab-hover-card label"));
        }
    }
}
