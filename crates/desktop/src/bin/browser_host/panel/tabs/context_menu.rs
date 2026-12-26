//! Native tab context actions. Right-clicking never changes selection.
use super::{Inner, Tab};
use radiance_browser::gtk::{self, gdk, gio, prelude::*};
use std::rc::Rc;

impl Tab {
    pub(in crate::panel) fn dismiss_menu(&self) {
        let Some(native) = &self.strip_ui else { return };
        if let Some(menu) = native.menu.borrow_mut().take() {
            menu.popdown();
            menu.unparent();
        }
        native
            .strip
            .insert_action_group("tab", None::<&gio::SimpleActionGroup>);
    }
}

fn other_tabs(ids: impl IntoIterator<Item = u64>, target: u64, active: Option<u64>) -> Vec<u64> {
    ids.into_iter()
        .filter(|id| *id != target && Some(*id) != active)
        .collect()
}

impl Inner {
    pub(super) fn bind_tab_context_menu(self: &Rc<Self>, tab: &Tab) {
        let id = tab.id;
        let click = gtk::GestureClick::new();
        click.set_button(3);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, x, y| {
            if let Some(panel) = weak.upgrade()
                && panel.enabled()
                && panel.show_tab_menu(id, x, y)
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        tab.native().strip.add_controller(click);
    }

    fn show_tab_menu(self: &Rc<Self>, id: u64, x: f64, y: f64) -> bool {
        let Some(tab) = self.tab(id) else {
            return false;
        };
        let Some(config) = self.current() else {
            return false;
        };
        for other in self.tabs.entries().iter() {
            other.dismiss_menu();
        }
        let actions = gio::SimpleActionGroup::new();
        let close = gio::SimpleAction::new("close", None);
        let weak = Rc::downgrade(self);
        close.connect_activate(move |_, _| {
            if let Some(panel) = weak.upgrade()
                && panel.enabled()
            {
                panel.close(id, true);
            }
        });
        actions.add_action(&close);
        let close_others = gio::SimpleAction::new("close-others", None);
        close_others.set_enabled(!self.other_tab_ids(id).is_empty());
        let weak = Rc::downgrade(self);
        close_others.connect_activate(move |_, _| {
            if let Some(panel) = weak.upgrade()
                && panel.enabled()
            {
                let Some(tab) = panel.tab(id) else {
                    return;
                };
                tab.dismiss_menu();
                for other in panel.other_tab_ids(id) {
                    panel.close(other, true);
                }
            }
        });
        actions.add_action(&close_others);
        let pin = gio::SimpleAction::new("pin", None);
        pin.set_enabled(tab.is_pinned() || tab.can_pin());
        let weak = Rc::downgrade(self);
        pin.connect_activate(move |_, _| {
            if let Some(panel) = weak.upgrade()
                && panel.enabled()
            {
                panel.toggle_pin(id);
            }
        });
        actions.add_action(&pin);
        let hibernate = gio::SimpleAction::new("hibernate", None);
        hibernate.set_enabled(tab.can_hibernate());
        let weak = Rc::downgrade(self);
        hibernate.connect_activate(move |_, _| {
            if let Some(panel) = weak.upgrade()
                && panel.enabled()
            {
                panel.hibernate_pin(id);
            }
        });
        actions.add_action(&hibernate);
        tab.native()
            .strip
            .insert_action_group("tab", Some(&actions));
        let model = gio::Menu::new();
        model.append(
            Some(config.language.catalog().browser_ui_close_tab.as_ref()),
            Some("tab.close"),
        );
        model.append(
            Some(
                config
                    .language
                    .catalog()
                    .browser_ui_close_other_tabs
                    .as_ref(),
            ),
            Some("tab.close-others"),
        );
        model.append(
            Some(if tab.is_pinned() {
                config.language.catalog().browser_ui_unpin_tab.as_ref()
            } else {
                config.language.catalog().browser_ui_pin_tab.as_ref()
            }),
            Some("tab.pin"),
        );
        if tab.is_pinned() {
            model.append(
                Some(config.language.catalog().browser_ui_hibernate_tab.as_ref()),
                Some("tab.hibernate"),
            );
        }
        let menu = gtk::PopoverMenu::from_model(Some(&model));
        menu.set_widget_name("radiance-browser-tab-menu");
        menu.set_has_arrow(false);
        menu.set_autohide(true);
        menu.set_position(gtk::PositionType::Bottom);
        menu.set_parent(&tab.native().strip);
        let anchor = gdk::Rectangle::new(x.round() as i32, y.round() as i32, 1, 1);
        menu.set_pointing_to(Some(&anchor));
        tab.native().menu.replace(Some(menu.clone()));
        menu.popup();
        true
    }

    pub(super) fn other_tab_ids(&self, target: u64) -> Vec<u64> {
        other_tabs(
            self.tabs
                .entries()
                .iter()
                .filter(|tab| !tab.is_pinned())
                .map(|tab| tab.id),
            target,
            self.tabs.active(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::other_tabs;

    #[test]
    fn close_others_keeps_both_context_target_and_active_tab() {
        assert_eq!(other_tabs([1, 2, 3, 4], 2, Some(1)), vec![3, 4]);
        assert_eq!(other_tabs([1, 2, 3], 2, Some(2)), vec![1, 3]);
        assert!(other_tabs([1, 2], 2, Some(1)).is_empty());
        assert!(other_tabs([1], 1, Some(1)).is_empty());
    }
}
