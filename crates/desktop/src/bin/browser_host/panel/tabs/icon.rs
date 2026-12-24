//! Fixed-size tab icon slot: website favicon, loading indicator, or fallback.
use super::super::{chrome::scaled, icons::Icon};
use radiance_browser::gtk::{self, gdk, prelude::*};

pub(super) struct TabIcon {
    pub widget: gtk::Overlay,
    fallback: gtk::DrawingArea,
    picture: gtk::Picture,
    spinner: gtk::Spinner,
}

impl TabIcon {
    pub fn new() -> Self {
        let widget = gtk::Overlay::new();
        widget.set_widget_name("radiance-browser-tab-icon");
        widget.set_can_target(false);
        widget.set_valign(gtk::Align::Center);
        let fallback = Icon::Globe.drawing();
        widget.set_child(Some(&fallback));
        let picture = gtk::Picture::new();
        picture.set_widget_name("radiance-browser-tab-favicon");
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_can_shrink(true);
        let spinner = gtk::Spinner::new();
        spinner.set_widget_name("radiance-browser-tab-spinner");
        for child in [picture.upcast_ref::<gtk::Widget>(), spinner.upcast_ref()] {
            child.set_can_target(false);
            widget.add_overlay(child);
            widget.set_measure_overlay(child, false);
            widget.set_clip_overlay(child, true);
            child.set_visible(false);
        }
        let icon = Self {
            widget,
            fallback,
            picture,
            spinner,
        };
        icon.scale(1000, false);
        icon
    }

    pub fn scale(&self, scale: u16, pinned: bool) {
        let size = scaled(16, scale).round() as i32;
        self.fallback.set_content_width(size);
        self.fallback.set_content_height(size);
        self.widget.set_margin_end(if pinned {
            0
        } else {
            scaled(6, scale).round() as i32
        });
    }

    pub(super) fn snapshot(&self) -> Option<Vec<u8>> {
        use radiance_browser::{PIN_ICON_BYTES, PIN_ICON_SIZE};
        let texture = self.picture.paintable()?.downcast::<gdk::Texture>().ok()?;
        // Do not allocate a pixel copy of an unexpectedly large site image.
        if texture.width() > 512 || texture.height() > 512 {
            return None;
        }
        let pixbuf = gdk::pixbuf_get_from_texture(&texture)?;
        let size = PIN_ICON_SIZE as i32;
        let longest = pixbuf.width().max(pixbuf.height()).max(1);
        let width = (pixbuf.width() * size / longest).max(1);
        let height = (pixbuf.height() * size / longest).max(1);
        let pixbuf = pixbuf.scale_simple(width, height, gtk::gdk_pixbuf::InterpType::Bilinear)?;
        let pixbuf = if pixbuf.has_alpha() {
            pixbuf
        } else {
            pixbuf.add_alpha(false, 0, 0, 0).ok()?
        };
        let stride = pixbuf.rowstride() as usize;
        let data = pixbuf.read_pixel_bytes();
        let width = width as usize;
        let height = height as usize;
        let left = (PIN_ICON_SIZE - width) / 2;
        let top = (PIN_ICON_SIZE - height) / 2;
        let mut icon = vec![0; PIN_ICON_BYTES];
        for y in 0..height {
            let dest = ((top + y) * PIN_ICON_SIZE + left) * 4;
            icon[dest..dest + width * 4]
                .copy_from_slice(data.get(y * stride..y * stride + width * 4)?);
        }
        Some(icon)
    }

    pub(super) fn restore(&self, icon: Option<&[u8]>) {
        use radiance_browser::{PIN_ICON_BYTES, PIN_ICON_SIZE};
        let texture = icon
            .filter(|bytes| bytes.len() == PIN_ICON_BYTES)
            .map(|bytes| {
                let data = gtk::glib::Bytes::from(bytes);
                gdk::MemoryTexture::new(
                    PIN_ICON_SIZE as i32,
                    PIN_ICON_SIZE as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &data,
                    PIN_ICON_SIZE * 4,
                )
                .upcast::<gdk::Texture>()
            });
        self.update(texture.as_ref(), false);
    }

    pub fn update(&self, favicon: Option<&gdk::Texture>, loading: bool) {
        self.picture.set_paintable(favicon);
        self.set_loading(loading);
    }

    pub fn set_loading(&self, loading: bool) {
        let has_icon = self.picture.paintable().is_some();
        self.fallback
            .set_opacity(if loading || has_icon { 0.0 } else { 1.0 });
        self.picture.set_visible(!loading && has_icon);
        self.spinner.set_visible(loading);
        self.spinner.set_spinning(loading);
    }
}
