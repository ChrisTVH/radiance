//! Native new-tab presentation. Nothing in this view creates a WebView.
use super::{
    chrome::{hatched_rule, scaled, tr},
    home_footer_layout::FooterLayout,
    home_layout::HomeLayout,
    icons::Icon,
};
use radiance_browser::gtk::{self, prelude::*};
use radiance_desktop::i18n::Language;

pub(super) struct Home {
    pub widget: gtk::Box,
    pub layout: HomeLayout,
    pub search: gtk::Entry,
    center: gtk::Box,
    mark: gtk::DrawingArea,
    heading: gtk::Label,
    description: gtk::Label,
    footer: gtk::Box,
    hatch: gtk::DrawingArea,
    footer_layout: FooterLayout,
    integrated: gtk::Label,
    protection: gtk::Label,
    navigation_icon: gtk::DrawingArea,
    protection_icon: gtk::DrawingArea,
}

fn label(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label
}

fn footer_item(icon: &gtk::DrawingArea, label: &gtk::Label) -> gtk::Box {
    let item = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    icon.add_css_class("home-footer-icon");
    item.set_halign(gtk::Align::Center);
    item.append(icon);
    item.append(label);
    item
}

impl Home {
    pub(super) fn new(preferred: i32) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.set_vexpand(true);
        widget.set_overflow(gtk::Overflow::Hidden);
        widget.set_widget_name("radiance-browser-home-card");
        widget.add_css_class("browser-home");
        let layout = HomeLayout::new(preferred);
        widget.set_layout_manager(Some(layout.clone()));

        let center = gtk::Box::new(gtk::Orientation::Vertical, 16);
        let mark = gtk::DrawingArea::new();
        mark.add_css_class("home-mark");
        mark.set_widget_name("radiance-browser-home-mark");
        mark.set_can_target(false);
        mark.set_halign(gtk::Align::Center);
        mark.set_draw_func(|area, cr, width, height| {
            let size = f64::from(width.min(height).max(0));
            if size == 0.0 {
                return;
            }
            let color = area.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                color.alpha().into(),
            );
            cr.translate(f64::from(width) / 2.0, f64::from(height) / 2.0);
            cr.scale(size / 128.0, size / 128.0);
            // Alternate the length of sixteen rays, leaving a clear center.
            cr.set_line_width(1.6);
            for ray in 0..16 {
                let angle = f64::from(ray) * std::f64::consts::TAU / 16.0;
                let (sin, cos) = angle.sin_cos();
                let outer = if ray % 2 == 0 { 62.0 } else { 48.0 };
                cr.move_to(cos * 17.0, sin * 17.0);
                cr.line_to(cos * outer, sin * outer);
            }
            let _ = cr.stroke();
        });
        let heading = label("home-heading");
        heading.set_widget_name("radiance-browser-home-heading");
        let description = label("home-description");
        description.set_ellipsize(gtk::pango::EllipsizeMode::None);
        description.set_wrap(true);
        description.set_justify(gtk::Justification::Center);
        let search = gtk::Entry::builder()
            .hexpand(true)
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        search.set_widget_name("radiance-browser-new-tab-address");
        search.add_css_class("home-entry");
        search.set_width_chars(1);
        search.set_icon_activatable(gtk::EntryIconPosition::Primary, false);
        center.append(&mark);
        center.append(&heading);
        center.append(&description);
        center.append(&search);
        let content = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .child(&center)
            .build();
        widget.append(&content);

        let footer = gtk::Box::new(gtk::Orientation::Vertical, 16);
        footer.set_widget_name("radiance-browser-home-footer");
        let hatch = hatched_rule();
        hatch.add_css_class("home-footer-hatch");
        let footer_row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        let footer_layout = FooterLayout::new();
        footer_row.set_layout_manager(Some(footer_layout.clone()));
        let navigation_icon = Icon::Layers.drawing();
        let protection_icon = Icon::ShieldCheck.drawing();
        let integrated = label("home-footer-label");
        integrated.set_widget_name("radiance-browser-home-integrated");
        let protection = label("home-footer-label");
        protection.set_widget_name("radiance-browser-home-protection");
        let separator = gtk::DrawingArea::new();
        separator.set_can_target(false);
        separator.add_css_class("home-footer-separator");
        let navigation_item = footer_item(&navigation_icon, &integrated);
        let protection_item = footer_item(&protection_icon, &protection);
        footer_row.append(&navigation_item);
        footer_row.append(&protection_item);
        footer_row.append(&separator);
        footer.append(&hatch);
        footer.append(&footer_row);
        widget.append(&footer);

        let home = Self {
            widget,
            layout,
            search,
            center,
            mark,
            heading,
            description,
            footer,
            hatch,
            footer_layout,
            integrated,
            protection,
            navigation_icon,
            protection_icon,
        };
        home.scale(1000);
        home
    }

    pub(super) fn scale(&self, scale: u16) {
        let px = |n| scaled(n, scale).round().max(1.0) as i32;
        self.center.set_spacing(px(16));
        self.mark.set_content_width(px(112));
        self.mark.set_content_height(px(112));
        self.footer.set_spacing(px(16));
        self.footer.set_margin_bottom(px(28));
        self.hatch.set_content_height(px(5));

        self.footer_layout.set_geometry(px(18), px(1), px(24));
        for icon in [&self.navigation_icon, &self.protection_icon] {
            icon.set_content_width(px(22));
            icon.set_content_height(px(22));
        }
    }

    pub(super) fn labels(&self, language: Language, ready: bool) {
        self.heading
            .set_text(tr(language, "Navigation", "Navegación"));
        self.description.set_text(tr(
            language,
            "Search or enter a URL",
            "Busca o introduce una URL",
        ));
        let integrated = tr(language, "Integrated navigation", "Navegación integrada");
        self.integrated.set_text(integrated);
        self.integrated.set_tooltip_text(Some(integrated));
        let protection = if ready {
            tr(language, "Protection active", "Protección activa")
        } else {
            tr(
                language,
                "Protection when browsing",
                "Protección al navegar",
            )
        };
        self.protection.set_text(protection);
        self.protection.set_tooltip_text(Some(protection));
    }
}
