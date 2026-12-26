//! The new-tab button is the only entry point for choosing a tab profile.
use super::{
    Inner, PanelEvent,
    chrome::{hint, scaled},
};
use radiance_browser::gtk::{self, gdk, glib, prelude::*};
use std::rc::Rc;

pub(super) fn popover(anchor: &gtk::Button) -> gtk::Popover {
    let menu = gtk::Popover::new();
    menu.set_widget_name("radiance-browser-profile-menu");
    menu.add_css_class("radiance-profile-menu");
    menu.set_has_arrow(false);
    menu.set_autohide(true);
    menu.set_position(gtk::PositionType::Bottom);
    menu.set_halign(gtk::Align::Start);
    menu.set_parent(anchor);
    menu
}

impl Inner {
    pub(super) fn bind_profile_menu(self: &Rc<Self>) {
        let Some(native) = &self.ui.controls else {
            return;
        };
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        gesture.connect_pressed(move |gesture, _, _, _| {
            if let Some(panel) = weak.upgrade()
                && panel.show_profile_menu()
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        native.add.add_controller(gesture);

        // Keep context choices reachable without a pointer.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if (key == gdk::Key::Menu
                || (key == gdk::Key::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK)))
                && let Some(panel) = weak.upgrade()
                && panel.show_profile_menu()
            {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        native.add.add_controller(keys);
    }

    fn show_profile_menu(self: &Rc<Self>) -> bool {
        if !self.enabled() {
            return false;
        }
        let Some(config) = self.current() else {
            return false;
        };
        let Some(native) = &self.ui.controls else {
            return false;
        };
        let menu = &native.profile_menu;
        menu.popdown();
        menu.set_offset(0, scaled(3, config.text_scale_millis).round() as i32);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let default_id = config.profiles.default_id();
        // An unprofiled tab already starts its own isolated ephemeral session,
        // so a second "temporary container" action would be identical.
        let items = std::iter::once((
            None,
            config
                .language
                .catalog()
                .browser_ui_temporary_profile
                .as_ref(),
            Some(config.colors.action),
        ))
        .chain(
            config
                .profiles
                .profiles()
                .iter()
                .map(|p| (Some(p.id()), p.name(), Some(p.color().rgb()))),
        );
        for (id, name, color) in items {
            let row = profile_row(name, color, id == default_id, config.text_scale_millis);
            row.set_sensitive(config.catalog_available);
            row.set_widget_name(match id {
                None => "radiance-browser-profile-none",
                Some(_) => "radiance-browser-profile-choice",
            });
            hint(&row, name);
            let weak = Rc::downgrade(self);
            let pop = menu.downgrade();
            row.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown();
                }
                if let Some(panel) = weak.upgrade()
                    && panel.enabled()
                {
                    panel.add_tab(id);
                }
            });
            choices.append(&row);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(scaled(260, config.text_scale_millis).round() as i32)
            .child(&choices)
            .build();
        content.append(&scroll);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let manage = profile_row(
            config
                .language
                .catalog()
                .browser_ui_manage_profiles
                .as_ref(),
            None,
            false,
            config.text_scale_millis,
        );
        manage.set_widget_name("radiance-browser-manage-profiles");
        let pop = menu.downgrade();
        let weak = Rc::downgrade(self);
        manage.connect_clicked(move |_| {
            if let Some(pop) = pop.upgrade() {
                pop.popdown();
            }
            if let Some(panel) = weak.upgrade()
                && panel.enabled()
            {
                (panel.on_event)(PanelEvent::ManageProfiles);
            }
        });
        content.append(&manage);
        menu.set_child(Some(&content));
        menu.popup();
        true
    }
}

fn profile_row(name: &str, color: Option<[u8; 3]>, default: bool, scale: u16) -> gtk::Button {
    let row = gtk::Box::new(
        gtk::Orientation::Horizontal,
        scaled(6, scale).round() as i32,
    );
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(26);
    row.append(&label);
    if let Some(color) = color {
        let swatch = gtk::DrawingArea::new();
        let size = scaled(9, scale).round() as i32;
        swatch.set_content_width(size);
        swatch.set_content_height(size);
        swatch.set_valign(gtk::Align::Center);
        swatch.set_can_target(false);
        let [r, g, b] = color;
        swatch.set_draw_func(move |_, cr, w, h| {
            cr.set_source_rgb(
                f64::from(r) / 255.,
                f64::from(g) / 255.,
                f64::from(b) / 255.,
            );
            cr.rectangle(0., 0., f64::from(w), f64::from(h));
            let _ = cr.fill();
        });
        row.append(&swatch);
        // Reserve the check column even on non-default profiles.
        let mark = gtk::Label::new(Some("✓"));
        mark.set_width_chars(1);
        mark.set_opacity(if default { 1.0 } else { 0.0 });
        mark.set_accessible_role(gtk::AccessibleRole::Presentation);
        row.append(&mark);
    }
    let button = gtk::Button::new();
    button.set_has_frame(false);
    button.set_halign(gtk::Align::Fill);
    button.set_child(Some(&row));
    if default {
        button.add_css_class("default-profile-choice");
    }
    button
}
