//! Dispatch approved browser actions to the same tab and navigation paths used
//! by the native controls. Nothing is interpreted as raw page script.
use super::{Inner, WebAction};
use crate::panel::PanelEvent;
use radiance_browser::{
    ShortcutAction,
    gtk::{self, prelude::*},
};
use std::rc::Rc;

impl Inner {
    pub(in crate::panel) fn shortcut(self: &Rc<Self>, action: ShortcutAction) {
        if !self.enabled()
            || self.retiring.get()
            || self.owner_gone.get()
            || self.page_dialog.get()
            || self.upload.borrow().is_some()
            || menu_owns_input(self.ui.root.upcast_ref())
        {
            return;
        }
        match action {
            ShortcutAction::NewTab => {
                if let Some(config) = self.current() {
                    self.add_tab(config.profiles.default_id());
                }
            }
            ShortcutAction::CloseTab => {
                if let Some(id) = self.tabs.active() {
                    self.close(id, true);
                }
            }
            ShortcutAction::FocusAddress if self.ui.controls.is_none() => {
                (self.on_event)(PanelEvent::ChromeFocusAddress);
            }
            ShortcutAction::FocusAddress => {
                if let Some(tab) = self.tabs.active().and_then(|id| self.tab(id)) {
                    let entry = if tab.browser.borrow().is_some() {
                        Some(
                            self.ui
                                .controls
                                .as_ref()
                                .expect("native controls")
                                .address
                                .entry
                                .clone(),
                        )
                    } else if tab.suspended.borrow().is_none() {
                        self.ensure_home(&tab)
                    } else {
                        // A failed restore has no visible address widget.
                        None
                    };
                    if let Some(entry) = entry
                        && entry.grab_focus()
                    {
                        entry.select_region(0, -1);
                    }
                }
            }
            ShortcutAction::Reload => self.web_action(WebAction::Reload),
            ShortcutAction::Back => self.web_action(WebAction::Back),
            ShortcutAction::Forward => self.web_action(WebAction::Forward),
            ShortcutAction::ZoomIn => self.web_action(WebAction::ZoomIn),
            ShortcutAction::ZoomOut => self.web_action(WebAction::ZoomOut),
            ShortcutAction::ZoomReset => self.web_action(WebAction::ZoomReset),
            ShortcutAction::Expand => (self.on_event)(PanelEvent::ExpandToggle),
            other => {
                let id = {
                    // The vector follows the visual strip order, including
                    // pinned tabs. Selecting a dormant tab restores it via
                    // the normal path, and missing positions do nothing.
                    let tabs = self.tabs.entries();
                    let current = tabs.iter().position(|t| Some(t.id) == self.tabs.active());
                    let index = tab_index(other, current, tabs.len());
                    index.and_then(|i| tabs.get(i)).map(|tab| tab.id)
                };
                if let Some(id) = id {
                    self.select(id);
                    if let Some(tab) = self.tab(id)
                        && let Some(browser) = tab.browser.borrow().as_ref()
                    {
                        browser.widget().grab_focus();
                    }
                }
            }
        }
    }
}

// GTK text fields and WebKit create their own context menus. A shortcut is
// dispatched outside GTK's normal key routing, so honor their modal grab as
// well as our tab/profile menus. Passive tab hover cards are not modal.
pub(super) fn menu_owns_input(widget: &gtk::Widget) -> bool {
    if !widget.is_mapped() {
        return false;
    }
    if let Some(popover) = widget.downcast_ref::<gtk::Popover>() {
        return popover.is_autohide();
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if menu_owns_input(&widget) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

fn tab_index(action: ShortcutAction, current: Option<usize>, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match action {
        ShortcutAction::NextTab => Some(current.map_or(0, |i| (i + 1) % count)),
        ShortcutAction::PreviousTab => {
            Some(current.map_or(count - 1, |i| if i == 0 { count - 1 } else { i - 1 }))
        }
        ShortcutAction::LastTab => Some(count - 1),
        other => other.tab_position().filter(|i| *i < count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tab_selection_wraps_and_respects_displayed_order() {
        assert_eq!(tab_index(ShortcutAction::NextTab, Some(2), 3), Some(0));
        assert_eq!(tab_index(ShortcutAction::PreviousTab, Some(0), 3), Some(2));
        assert_eq!(tab_index(ShortcutAction::Tab2, Some(0), 3), Some(1));
        assert_eq!(tab_index(ShortcutAction::Tab8, Some(0), 3), None);
        assert_eq!(tab_index(ShortcutAction::LastTab, None, 12), Some(11));
        assert_eq!(tab_index(ShortcutAction::NextTab, None, 0), None);
    }
}
