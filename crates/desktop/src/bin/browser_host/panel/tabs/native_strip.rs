//! Optional tab controls for a host that owns its own chrome.
use super::*;
pub(super) struct NativeStrip {
    pub segment: gtk::Box,
    pub strip: gtk::Box,
    pub separator: gtk::DrawingArea,
    pub menu: RefCell<Option<gtk::PopoverMenu>>,
    pub activate: gtk::Button,
    pub close: gtk::Button,
    pub title: gtk::Label,
}
impl NativeStrip {
    pub fn new(tab_icon: &icon::TabIcon) -> Self {
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        strip.add_css_class("browser-tab");
        strip.set_widget_name("radiance-browser-tab");
        let activate = gtk::Button::new();
        activate.set_accessible_role(gtk::AccessibleRole::Tab);
        activate.update_state(&[gtk::accessible::State::Selected(Some(false))]);
        activate.set_widget_name("radiance-browser-select-tab");
        activate.set_has_frame(false);
        activate.add_css_class("tab-select");
        activate.set_focus_on_click(false);
        let title = gtk::Label::new(None);
        title.set_single_line_mode(true);
        title.add_css_class("tab-title");
        title.set_widget_name("radiance-browser-tab-title");
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_max_width_chars(15);
        let label = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        label.append(tab_icon.widget());
        label.append(&title);
        activate.set_child(Some(&label));
        let close = icon("window-close-symbolic");
        close.set_widget_name("radiance-browser-close-tab");
        close.add_css_class("tab-close");
        strip.append(&activate);
        strip.append(&close);
        let separator = gtk::DrawingArea::new();
        separator.add_css_class("browser-tab-separator");
        separator.set_widget_name("radiance-browser-tab-separator");
        separator.set_can_target(false);
        separator.set_valign(gtk::Align::Center);
        let segment = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        segment.append(&strip);
        segment.append(&separator);
        Self {
            segment,
            strip,
            separator,
            menu: Default::default(),
            activate,
            close,
            title,
        }
    }
}
