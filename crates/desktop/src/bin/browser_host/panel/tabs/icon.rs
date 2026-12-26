//! Fixed-size tab icon slot: website favicon, loading indicator, or fallback.
use super::super::{chrome::scaled, icons::Icon};
use radiance_browser::gtk::{self, gdk, prelude::*};

pub(super) struct TabIcon {
    native: Option<NativeIcon>,
    texture: std::cell::RefCell<Option<gdk::Texture>>,
    pixels: std::cell::RefCell<Option<Option<Vec<u8>>>>,
}
struct NativeIcon {
    pub widget: gtk::Overlay,
    fallback: gtk::DrawingArea,
    picture: gtk::Picture,
    spinner: gtk::Spinner,
}

impl TabIcon {
    pub fn new(native: bool) -> Self {
        let native = native.then(|| {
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
            NativeIcon {
                widget,
                fallback,
                picture,
                spinner,
            }
        });
        let icon = Self {
            native,
            texture: Default::default(),
            pixels: Default::default(),
        };
        icon.scale(1000, false);
        icon
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.native.as_ref().expect("native icon").widget
    }

    pub fn scale(&self, scale: u16, pinned: bool) {
        let Some(native) = &self.native else { return };
        let size = scaled(16, scale).round() as i32;
        native.fallback.set_content_width(size);
        native.fallback.set_content_height(size);
        native.widget.set_margin_end(if pinned {
            0
        } else {
            scaled(6, scale).round() as i32
        });
    }

    pub(super) fn snapshot(&self) -> Option<Vec<u8>> {
        if let Some(bytes) = &*self.pixels.borrow() {
            return bytes.clone();
        }
        let bytes = self.texture.borrow().as_ref().and_then(Self::thumbnail);
        self.pixels.replace(Some(bytes.clone()));
        bytes
    }

    fn thumbnail(texture: &gdk::Texture) -> Option<Vec<u8>> {
        use radiance_browser::{PIN_ICON_BYTES, PIN_ICON_SIZE};
        // Do not allocate a pixel copy of an unexpectedly large site image.
        if texture.width() > 512 || texture.height() > 512 {
            return None;
        }
        let pixbuf = gdk::pixbuf_get_from_texture(texture)?;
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
        let validated = icon.filter(|bytes| bytes.len() == PIN_ICON_BYTES);
        if self.native.is_none() {
            // The desktop accepts exactly these already-validated RGBA bytes.
            // Do not allocate a GDK texture then read it back for dormant pins.
            self.texture.take();
            self.pixels.replace(Some(validated.map(<[u8]>::to_vec)));
            return;
        }
        let texture = validated.map(|bytes| {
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
        if favicon.is_none() || self.texture.borrow().as_ref() != favicon {
            self.texture.replace(favicon.cloned());
            self.pixels.take();
        }
        if let Some(native) = &self.native {
            native.picture.set_paintable(favicon);
        }
        self.set_loading(loading);
    }

    pub fn set_loading(&self, loading: bool) {
        let Some(native) = &self.native else { return };
        let has_icon = native.picture.paintable().is_some();
        native
            .fallback
            .set_opacity(if loading || has_icon { 0.0 } else { 1.0 });
        native.picture.set_visible(!loading && has_icon);
        native.spinner.set_visible(loading);
        native.spinner.set_spinning(loading);
    }
}
