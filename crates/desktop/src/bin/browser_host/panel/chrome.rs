//! Native browser chrome. Website content is never used as GTK markup.
use super::{address_bar::AddressBar, icons::Icon};
use radiance_browser::gtk::{self, prelude::*};
use radiance_desktop::{i18n::Language, theme::Colors};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

const TAB_GAP: i32 = 2;

pub(super) fn scaled(value: u16, scale_millis: u16) -> f64 {
    f64::from(value) * f64::from(scale_millis.clamp(500, 4000)) / 1000.0
}

// Preserve the smallest line count, then choose a narrower wrap that avoids
// leaving a single orphaned word under a long first line.
fn notice_width(status: &gtk::Label, available: i32, scale: u16) -> i32 {
    let (_, natural, _, _) = status.measure(gtk::Orientation::Horizontal, -1);
    let cap = natural.clamp(1, available);
    // The status card has 10 CSS pixels of padding on each side, a 4px
    // accent border, and a 1px rule on the opposite side.
    let chrome = scaled(25, scale).ceil() as i32;
    let text_cap = (cap - chrome).max(1);
    let layout = status.create_pango_layout(Some(status.label().as_str()));
    layout.set_wrap(gtk::pango::WrapMode::WordChar);
    let set_width = |width: i32| layout.set_width(width.saturating_mul(gtk::pango::SCALE));
    set_width(text_cap);
    let lines = layout.line_count();
    if lines <= 1 {
        return cap;
    }
    let balance = || {
        let widths: Vec<_> = layout
            .lines_readonly()
            .iter()
            .map(|line| line.pixel_extents().1.width())
            .collect();
        let longest = widths.iter().max().copied().unwrap_or(0);
        let shortest = widths.iter().min().copied().unwrap_or(0);
        longest.saturating_sub(shortest)
    };
    let mut best = (balance(), text_cap);
    for part in 1..=16 {
        let candidate = (text_cap - text_cap * part / 40).max(1);
        set_width(candidate);
        if layout.line_count() != lines {
            continue;
        }
        let score = (balance(), candidate);
        if score < best {
            best = score;
        }
    }
    (best.1 + chrome).clamp(1, cap)
}

pub(super) fn icon(name: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(name);
    button.set_has_frame(false);
    button
}
pub(super) fn hint(widget: &impl IsA<gtk::Widget>, value: &str) {
    widget.set_tooltip_text(Some(value));
    widget
        .as_ref()
        .update_property(&[gtk::accessible::Property::Label(value)]);
}
/// A native hatch aligned with the Iced section divider.
pub(super) fn hatched_rule() -> gtk::DrawingArea {
    let hatch = gtk::DrawingArea::new();
    hatch.set_content_height(5);
    hatch.set_hexpand(true);
    hatch.set_can_target(false);
    hatch.set_draw_func(|area, cr, width, height| {
        let factor = f64::from(height.max(1)) / 5.0;
        cr.scale(factor, factor);
        let width = (f64::from(width) / factor).ceil() as i32;
        let color = area.color();
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        // Match the Iced hatch's five-pixel height, six-pixel period and two-pixel weight.
        for tile in (0..width).step_by(6) {
            for row in 0..5 {
                cr.rectangle(f64::from(tile + 4 - row), f64::from(row), 2.0, 1.0);
            }
        }
        let _ = cr.fill();
    });
    hatch
}

// Profile accents are used only for the selected tab's underline. The
// unprofiled tab retains the active theme's ordinary accent.
pub(super) fn profile_accent_class(color: radiance_browser::ProfileColor) -> &'static str {
    use radiance_browser::ProfileColor;
    match color {
        ProfileColor::Blue => "profile-accent-blue",
        ProfileColor::Green => "profile-accent-green",
        ProfileColor::Orange => "profile-accent-orange",
        ProfileColor::Purple => "profile-accent-purple",
        ProfileColor::Red => "profile-accent-red",
        ProfileColor::Turquoise => "profile-accent-turquoise",
        ProfileColor::Yellow => "profile-accent-yellow",
        ProfileColor::Pink => "profile-accent-pink",
    }
}

pub(super) struct Chrome {
    pub root: gtk::Box,
    pub controls: Option<NativeControls>,
    viewer: gtk::Box,
    pub content: gtk::Stack,
    pub status: gtk::Label,
    status_timer: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    status_scale: Rc<Cell<u16>>,
    css: gtk::CssProvider,
}

pub(super) struct NativeControls {
    pub hatch: gtk::DrawingArea,
    header: gtk::Box,
    pub tabs: gtk::Box,
    pub add: gtk::Button,
    pub profile_menu: gtk::Popover,
    pub resize: gtk::Button,
    pub hide: gtk::Button,
    pub toolbar: gtk::Box,
    toolbar_hatch: gtk::DrawingArea,
    pub back: gtk::Button,
    pub forward: gtk::Button,
    pub reload: gtk::Button,
    pub address: AddressBar,
    resize_icon: gtk::DrawingArea,
}
impl Chrome {
    pub fn new(external: bool) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("radiance-browser");
        root.set_hexpand(true);
        root.set_vexpand(true);
        // One inset for the entire browser, independent of which tab page is
        // displayed. The root remains full-width for responsive breakpoints.
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if !external {
            body.add_css_class("browser-body");
        }
        body.set_widget_name("radiance-browser-body");
        body.set_hexpand(true);
        body.set_vexpand(true);
        let overlay = gtk::Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        overlay.set_child(Some(&body));
        root.append(&overlay);
        let viewer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        viewer.set_widget_name("radiance-browser-viewer");
        viewer.add_css_class("browser-viewer");
        viewer.set_hexpand(true);
        viewer.set_vexpand(true);
        viewer.set_overflow(gtk::Overflow::Hidden);
        body.append(&viewer);
        let controls = (!external).then(|| {
            let header = gtk::Box::new(gtk::Orientation::Horizontal, TAB_GAP);
            header.add_css_class("browser-chrome");
            header.add_css_class("browser-header");
            header.set_widget_name("radiance-browser-header");
            let tabs = gtk::Box::new(gtk::Orientation::Horizontal, TAB_GAP);
            tabs.set_accessible_role(gtk::AccessibleRole::TabList);
            tabs.set_widget_name("radiance-browser-tab-list");
            let scroller = gtk::ScrolledWindow::builder()
                .propagate_natural_width(true)
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .child(&tabs)
                .build();
            header.append(&scroller);
            scroller.add_css_class("browser-tab-scroll");
            let add = Icon::Plus.button();
            add.add_css_class("browser-add-tab");
            let profile_menu = super::profile_menu::popover(&add);
            let resize = gtk::Button::new();
            resize.set_has_frame(false);
            let resize_icon = Icon::Expand.drawing();
            resize.set_child(Some(&resize_icon));
            let hide = Icon::PanelExpand.button();
            header.append(&add);
            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            spacer.set_hexpand(true);
            header.append(&spacer);
            header.append(&resize);
            header.append(&hide);
            body.prepend(&header);
            let hatch = hatched_rule();
            hatch.set_widget_name("radiance-browser-hatch");
            hatch.add_css_class("browser-hatch");
            body.insert_child_after(&hatch, Some(&header));
            let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            toolbar.add_css_class("browser-chrome");
            toolbar.add_css_class("browser-toolbar");
            toolbar.set_widget_name("radiance-browser-toolbar");
            let back = icon("go-previous-symbolic");
            let forward = icon("go-next-symbolic");
            let reload = icon("view-refresh-symbolic");
            let address = AddressBar::new();
            toolbar.append(&back);
            toolbar.append(&forward);
            toolbar.append(&reload);
            toolbar.append(&address.widget);
            viewer.append(&toolbar);
            let toolbar_hatch = hatched_rule();
            toolbar_hatch.set_widget_name("radiance-browser-toolbar-hatch");
            toolbar_hatch.add_css_class("browser-toolbar-hatch");
            toolbar_hatch.set_visible(false);
            viewer.append(&toolbar_hatch);
            for (button, name) in [
                (&add, "radiance-browser-add-tab"),
                (&back, "radiance-browser-back"),
                (&forward, "radiance-browser-forward"),
                (&reload, "radiance-browser-reload"),
                (&resize, "radiance-browser-expand"),
                (&hide, "radiance-browser-hide"),
            ] {
                button.set_widget_name(name);
            }
            NativeControls {
                header,
                hatch,
                tabs,
                add,
                profile_menu,
                resize,
                hide,
                toolbar,
                toolbar_hatch,
                back,
                forward,
                reload,
                address,
                resize_icon,
            }
        });
        let content = gtk::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .hhomogeneous(false)
            .vhomogeneous(false)
            .build();
        content.set_widget_name("radiance-browser-content");
        content.set_overflow(gtk::Overflow::Hidden);
        viewer.append(&content);
        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        status.set_natural_wrap_mode(gtk::NaturalWrapMode::Word);
        status.set_max_width_chars(34);
        status.set_xalign(0.0);
        status.set_halign(gtk::Align::Fill);
        status.set_valign(gtk::Align::Fill);
        status.add_css_class("browser-status");
        status.set_widget_name("radiance-browser-status");
        status.set_visible(false);
        // A status notice must never change the viewport allocation.
        overlay.add_overlay(&status);
        overlay.set_measure_overlay(&status, false);
        overlay.set_clip_overlay(&status, true);
        let status_scale = Rc::new(Cell::new(1000));
        // Anchor the compact card inside the viewer's right edge, just above
        // the actual allocated home footer (which may wrap at large scales).
        // The overlay is excluded from measurement and cannot move the page.
        overlay.connect_get_child_position({
            let scale = Rc::clone(&status_scale);
            let status = status.downgrade();
            let viewer = viewer.downgrade();
            let content = content.downgrade();
            move |overlay, child| {
                let status = status.upgrade()?;
                if child != status.upcast_ref::<gtk::Widget>() {
                    return None;
                }
                let viewer = viewer.upgrade()?;
                let bounds = viewer.compute_bounds(overlay)?;
                let gap = scaled(10, scale.get()).round().max(1.) as i32;
                let left = bounds.x().ceil() as i32 + gap;
                let right = (bounds.x() + bounds.width()).floor() as i32 - gap;
                let top = bounds.y().ceil() as i32 + gap;
                let viewer_bottom = (bounds.y() + bounds.height()).floor() as i32 - gap;
                let footer_top = content
                    .upgrade()
                    .and_then(|stack| stack.visible_child())
                    .and_then(|page| page.first_child())
                    .filter(|home| {
                        home.is_visible() && home.widget_name() == "radiance-browser-home-card"
                    })
                    .and_then(|home| home.last_child())
                    .and_then(|footer| footer.compute_bounds(overlay))
                    .map(|footer| footer.y().floor() as i32 - gap);
                let bottom = footer_top.unwrap_or(viewer_bottom).min(viewer_bottom);
                if right <= left || bottom <= top {
                    return None;
                }
                let width = notice_width(&status, right - left, scale.get());
                let (_, height, _, _) = status.measure(gtk::Orientation::Vertical, width);
                let height = height.clamp(1, bottom - top);
                Some(gtk::gdk::Rectangle::new(
                    right - width,
                    bottom - height,
                    width,
                    height,
                ))
            }
        });
        let css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &root.display(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        Self {
            root,
            controls,
            viewer,
            content,
            status,
            status_timer: Default::default(),
            status_scale,
            css,
        }
    }

    pub fn show_status(&self, message: &str, temporary: bool) {
        if let Some(timer) = self.status_timer.borrow_mut().take() {
            timer.remove();
        }
        if self.status.label() != message {
            self.status.set_label(message);
        }
        self.status.set_visible(true);
        if temporary {
            let label = self.status.downgrade();
            let timer_slot = Rc::downgrade(&self.status_timer);
            let timer = gtk::glib::timeout_add_local_once(Duration::from_secs(8), move || {
                if let Some(slot) = timer_slot.upgrade() {
                    slot.borrow_mut().take();
                }
                if let Some(label) = label.upgrade() {
                    label.set_visible(false);
                }
            });
            self.status_timer.replace(Some(timer));
        }
    }

    pub fn hide_status(&self) {
        if let Some(timer) = self.status_timer.borrow_mut().take() {
            timer.remove();
        }
        self.status.set_visible(false);
    }

    pub fn set_web_view_visible(&self, visible: bool) {
        let Some(native) = &self.controls else { return };
        if self.viewer.has_css_class("web-card") != visible {
            if visible {
                self.viewer.add_css_class("web-card");
            } else {
                self.viewer.remove_css_class("web-card");
            }
        }
        native.toolbar.set_visible(visible);
        native.toolbar_hatch.set_visible(visible);
    }

    pub fn scale(&self, scale: u16) {
        self.status_scale.set(scale);
        let Some(native) = &self.controls else { return };
        let gap = scaled(2, scale).round() as i32;
        native.header.set_spacing(gap);
        native.tabs.set_spacing(gap);
        native.toolbar.set_spacing(gap);
        let hatch_height = scaled(5, scale).round() as i32;
        native.hatch.set_content_height(hatch_height);
        native.toolbar_hatch.set_content_height(hatch_height);
    }

    pub fn colors(&self, c: Colors, scale: u16) {
        let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
        let (bg, panel, line, text, action, hover, muted, selected, on_selected) = (
            rgb(c.background),
            rgb(c.panel),
            rgb(c.rule),
            rgb(c.text),
            rgb(c.action),
            rgb(c.action_hover),
            rgb(c.muted),
            rgb(c.selected),
            rgb(c.on_selected),
        );
        let bar = rgb(c.bar);
        // Iced draws the selected text in its normal foreground over the
        // weak primary color (a linear-space blend with the background).
        let [r, g, b, _] =
            iced::theme::palette::mix(crate::color(c.bar), crate::color(c.background), 0.4)
                .into_rgba8();
        let text_selection = rgb([r, g, b]);
        let percent = scaled(100, scale);
        let [
            p1,
            p2,
            p3,
            p4,
            p5,
            p6,
            p8,
            p9,
            p10,
            p13,
            p16,
            p19,
            p20,
            p22,
            p24,
            p26,
        ] = [1, 2, 3, 4, 5, 6, 8, 9, 10, 13, 16, 19, 20, 22, 24, 26].map(|v| scaled(v, scale));
        // Each separator is the trailing child of a tab segment. The
        // following segment (or add button) already contributes TAB_GAP.
        let separator_left = p3 + f64::from(TAB_GAP);
        let mut css = format!(
            ".radiance-browser {{background-color:{bg}; color:{text};}}
             .radiance-browser .browser-body {{margin:0 {p8}px {p5}px;}}
             .radiance-browser.browser-regular .browser-body {{margin:0 {p26}px {p20}px;}}
             .radiance-browser .browser-chrome, .radiance-browser .browser-status {{font-size:{percent}%;}}
             .radiance-browser .browser-toolbar {{padding:{p3}px 0;}}
             .radiance-browser .browser-header {{border:0;padding:0;margin:{p5}px 0 0;}}
             .radiance-browser .browser-hatch {{color:{line};margin:{p3}px 0;}}
             .radiance-browser.browser-regular .browser-header {{margin:{p20}px 0 0;}}
             .radiance-browser.browser-regular .browser-hatch {{margin:{p16}px 0;}}
             .radiance-browser .browser-home {{background:{panel};border-left:{p4}px solid {bar};padding:0 {p3}px;}}
             .radiance-browser.browser-regular .browser-home {{padding:0 {p19}px;}}
             .radiance-browser .browser-viewer.web-card {{background:{panel};border-left:{p4}px solid {bar};padding:{p8}px;}}
             .radiance-browser.browser-regular .browser-viewer.web-card {{padding:{p19}px;}}
             .radiance-browser .browser-viewer.web-card .browser-toolbar {{padding:0 0 {p8}px;}}
             .radiance-browser .browser-toolbar-hatch {{color:{line};margin:0 0 {p8}px;}}
             .radiance-browser .home-heading {{font-size:{}px;font-weight:300;color:{text};}}
             .radiance-browser .home-description {{font-size:{p16}px;color:{muted};}}
             .radiance-browser .home-mark,.radiance-browser .home-footer-icon {{color:{action};}}
             .radiance-browser .home-footer-hatch {{color:{line};}}
             .radiance-browser .home-footer-label {{font-size:{p13}px;color:{text};}}
             .radiance-browser .home-footer-separator {{background:{line};}}
             .radiance-browser button {{color:{action}; box-shadow:none; border:{p1}px solid transparent; border-radius:0; background:transparent; padding:{p4}px; min-width:{p24}px; min-height:{p24}px; outline:none;}}
             .radiance-browser button:hover {{color:{hover};}}
             .radiance-browser button:focus-visible {{border-color:{action};}}
             .radiance-browser button:disabled {{color:{muted};}}
             .radiance-browser button.browser-add-tab {{min-width:{p26}px;min-height:{p26}px;}}
             .radiance-browser .browser-tab {{padding:0 {p2}px;border:{p1}px solid transparent;border-bottom-width:{p2}px;border-top-width:0;color:{muted};}}
             .radiance-browser .browser-tab.active-tab,.radiance-browser .browser-tab.pinned-tab {{background-color:{panel};border-bottom-color:{action};color:{text};}}
             .radiance-browser .browser-tab-separator {{background:{line};min-width:{p1}px;min-height:{p20}px;margin:0 {p3}px 0 {separator_left}px;}}
             .radiance-browser .browser-tab .tab-title,.radiance-browser .browser-tab .tab-title:backdrop {{color:{muted};opacity:1;text-shadow:none;}}
             .radiance-browser .browser-tab.active-tab .tab-title,.radiance-browser .browser-tab.active-tab .tab-title:backdrop {{color:{text};opacity:1;text-shadow:none;}}
             .radiance-browser .browser-tab button,.radiance-browser .browser-tab button:hover,.radiance-browser .browser-tab button:active {{color:inherit;background:none;border-color:transparent;outline:none;box-shadow:none;}}
             .radiance-browser .browser-tab button:focus-visible {{border-color:{action};}}
             .radiance-browser .browser-tab button.tab-select:focus-visible {{border-color:transparent;}}
             .radiance-browser .browser-tab:not(.active-tab) button.tab-select:focus-visible .tab-title {{text-decoration-line:underline;}}
             .radiance-browser .browser-tab spinner {{color:{action};}}
             .radiance-browser .browser-tab.hibernated-tab {{opacity:0.65;}}
             .radiance-browser .browser-tab.pinned-tab:not(.active-tab) button.tab-select:focus-visible {{border-color:{action};}}
             .radiance-browser .browser-tab .tab-close:hover {{color:{hover};}}
             .radiance-browser entry {{background:{bg};color:{text};border:{p1}px solid {line};border-radius:0;box-shadow:none;outline:none;}}
             .radiance-browser entry:hover {{border-color:{muted};}}
             .radiance-browser entry:focus-within {{border-color:{action};}}
             .radiance-browser entry.browser-address {{padding-left:{p8}px;padding-right:{p8}px;}}
             .radiance-browser entry.address-preview-active, .radiance-browser entry.address-preview-active text {{color:transparent;text-shadow:none;}}
             .radiance-browser .browser-address-preview {{color:{text};margin-left:{p9}px;margin-right:{p9}px;}}
             .radiance-browser entry placeholder {{color:{muted};}}
             .radiance-browser entry text selection {{color:{text};background:{text_selection};opacity:1;text-shadow:none;}}
             .radiance-browser .home-entry {{font-size:{p16}px;min-height:{p22}px;padding:{p2}px {p5}px;}}
             .radiance-browser.browser-regular .home-entry,.radiance-browser.history-search-regular .home-entry {{min-height:{p24}px;padding:{p6}px {p10}px;}}
             .radiance-browser.history-search-compact .home-entry {{min-height:{p22}px;padding:{p2}px {p5}px;}}
             tooltip {{background:{bg};color:{text};border:{p1}px solid {line};border-radius:0;box-shadow:none;padding:0;}}
             tooltip label {{color:{text};font-size:{p13}px;padding:{p6}px;}}
             .radiance-browser .home-entry image {{color:{muted};-gtk-icon-size:{p16}px;}}
             .radiance-browser popover.radiance-profile-menu {{padding:0;background:transparent;}}
             .radiance-browser popover.radiance-profile-menu > contents {{background:{panel};color:{text};border:{p1}px solid {line};border-radius:0;box-shadow:none;padding:{p3}px;}}
             .radiance-browser popover.radiance-profile-menu button {{color:{text};background:transparent;border:0;border-radius:0;box-shadow:none;outline:none;padding:0 {p6}px;min-height:{}px;font-size:{p13}px;}}
             .radiance-browser popover.radiance-profile-menu button:hover,.radiance-browser popover.radiance-profile-menu button:focus-visible {{background:{selected};color:{on_selected};}}
             .radiance-browser popover.radiance-profile-menu separator {{background-color:{line};min-height:{p1}px;margin:{p3}px 0;}}
             .radiance-browser .browser-status {{padding:{p5}px {p10}px;color:{text};background:{panel};border:{p1}px solid {line};border-left:{p4}px solid {bar};}}",
            scaled(34, scale),
            scaled(30, scale),
        );
        for profile_color in radiance_browser::ProfileColor::ALL {
            let class = profile_accent_class(profile_color);
            let ink = rgb(profile_color.rgb());
            css.push_str(&format!(
                ".radiance-browser .browser-tab.active-tab.{class},.radiance-browser .browser-tab.pinned-tab.{class} {{border-bottom-color:{ink};}}"
            ));
        }
        css.push_str(&super::context_style::css(c, scale));
        css.push_str(&super::emoji_style::css(c, scale));
        css.push_str(&super::scrollbar_style::css(c, scale));
        css.push_str(&super::tabs::hover_card::css(c, scale));
        self.css.load_from_data(&css);
        if let Some(native) = &self.controls {
            native.address.set_muted(c.muted);
        }
    }
    pub fn labels(&self, lang: &Language, expanded: bool) {
        let Some(native) = &self.controls else { return };
        let catalog = lang.catalog();
        for (button, label) in [
            (&native.add, catalog.browser_ui_new_tab_hint.as_ref()),
            (&native.hide, catalog.browser_ui_hide_browser.as_ref()),
            (&native.back, catalog.browser_ui_navigate_back.as_ref()),
            (
                &native.forward,
                catalog.browser_ui_navigate_forward.as_ref(),
            ),
            (&native.reload, catalog.browser_ui_reload.as_ref()),
            (
                &native.resize,
                if expanded {
                    catalog.browser_ui_exit_full_view.as_ref()
                } else {
                    catalog.browser_ui_open_full_view.as_ref()
                },
            ),
        ] {
            hint(button, label);
        }
        if expanded {
            Icon::Restore
        } else {
            Icon::Expand
        }
        .draw_in(&native.resize_icon);
        native
            .address
            .entry
            .set_placeholder_text(Some(catalog.browser_ui_address_prompt.as_ref()));
        hint(
            &native.address.entry,
            catalog.browser_ui_address_prompt.as_ref(),
        );
    }
}
impl Drop for Chrome {
    fn drop(&mut self) {
        if let Some(native) = &self.controls {
            native.profile_menu.popdown();
            if native.profile_menu.parent().is_some() {
                native.profile_menu.unparent();
            }
        }
        gtk::style_context_remove_provider_for_display(&self.root.display(), &self.css);
    }
}
