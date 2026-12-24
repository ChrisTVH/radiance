//! Browser chrome vector symbols on the same 24-unit grid as the Iced icons.
use radiance_browser::gtk::{self, cairo, gdk, glib, graphene, prelude::*, subclass::prelude::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Plus,
    Expand,
    Restore,
    PanelExpand,
    Search,
    Layers,
    ShieldCheck,
    Globe,
}

impl Icon {
    pub fn drawing(self) -> gtk::DrawingArea {
        let area = gtk::DrawingArea::new();
        area.set_content_width(24);
        area.set_content_height(24);
        area.set_can_target(false);
        self.draw_in(&area);
        area
    }

    pub fn draw_in(self, area: &gtk::DrawingArea) {
        area.set_draw_func(move |area, cr, width, height| {
            let size = f64::from(width.min(height));
            // Keep the new-tab glyph close to the tab-close size without shrinking the hit target.
            let size = if self == Self::Plus {
                size.min(24.0)
            } else {
                size
            };
            if size <= 0.0 {
                return;
            }
            let ink = area.color();
            cr.set_source_rgba(
                f64::from(ink.red()),
                f64::from(ink.green()),
                f64::from(ink.blue()),
                f64::from(ink.alpha()),
            );
            cr.translate(
                (f64::from(width) - size) / 2.0,
                (f64::from(height) - size) / 2.0,
            );
            cr.scale(size / 24.0, size / 24.0);
            cr.set_line_width(2.0);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            self.path(cr);
            let _ = cr.stroke();
        });
        area.queue_draw();
    }

    fn path(self, cr: &cairo::Context) {
        let stroke = |points: &[(f64, f64)]| {
            if let Some((&(x, y), rest)) = points.split_first() {
                cr.move_to(x, y);
                for &(x, y) in rest {
                    cr.line_to(x, y);
                }
            }
        };
        let circle = |x, y, radius| {
            cr.new_sub_path();
            cr.arc(x, y, radius, 0.0, std::f64::consts::TAU);
            cr.close_path();
        };
        match self {
            Self::Plus => {
                stroke(&[(12.0, 8.0), (12.0, 16.0)]);
                stroke(&[(8.0, 12.0), (16.0, 12.0)]);
            }
            Self::Expand => {
                stroke(&[(14.0, 5.0), (19.0, 5.0), (19.0, 10.0)]);
                stroke(&[(10.0, 19.0), (5.0, 19.0), (5.0, 14.0)]);
            }
            Self::Restore => {
                stroke(&[(14.0, 5.0), (14.0, 10.0), (19.0, 10.0)]);
                stroke(&[(10.0, 19.0), (10.0, 14.0), (5.0, 14.0)]);
            }
            Self::Search => {
                circle(10.0, 10.0, 7.0);
                stroke(&[(21.0, 21.0), (15.0, 15.0)]);
            }
            Self::Globe => {
                circle(12.0, 12.0, 9.0);
                cr.new_sub_path();
                cr.move_to(3.0, 12.0);
                cr.line_to(21.0, 12.0);
                cr.move_to(12.0, 3.0);
                cr.curve_to(6.0, 7.0, 6.0, 17.0, 12.0, 21.0);
                cr.move_to(12.0, 3.0);
                cr.curve_to(18.0, 7.0, 18.0, 17.0, 12.0, 21.0);
            }
            Self::Layers => {
                stroke(&[
                    (3.0, 8.0),
                    (12.0, 3.0),
                    (21.0, 8.0),
                    (12.0, 13.0),
                    (3.0, 8.0),
                ]);
                stroke(&[(3.0, 12.0), (12.0, 17.0), (21.0, 12.0)]);
                stroke(&[(3.0, 16.0), (12.0, 21.0), (21.0, 16.0)]);
            }
            Self::ShieldCheck => {
                stroke(&[(12.0, 3.0), (20.0, 6.0), (20.0, 11.0)]);
                cr.curve_to(20.0, 16.0, 17.0, 19.0, 12.0, 21.0);
                cr.curve_to(7.0, 19.0, 4.0, 16.0, 4.0, 11.0);
                cr.line_to(4.0, 6.0);
                cr.close_path();
                stroke(&[(9.0, 12.0), (11.0, 14.0), (15.0, 10.0)]);
            }
            Self::PanelExpand => {
                use std::f64::consts::{FRAC_PI_2, PI};
                // Browser/sidebar outline and the inward-facing panel chevron.
                cr.new_sub_path();
                cr.arc(6.0, 6.0, 2.0, PI, PI + FRAC_PI_2);
                cr.line_to(18.0, 4.0);
                cr.arc(18.0, 6.0, 2.0, -FRAC_PI_2, 0.0);
                cr.line_to(20.0, 18.0);
                cr.arc(18.0, 18.0, 2.0, 0.0, FRAC_PI_2);
                cr.line_to(6.0, 20.0);
                cr.arc(6.0, 18.0, 2.0, FRAC_PI_2, PI);
                cr.close_path();
                stroke(&[(9.0, 4.0), (9.0, 20.0)]);
                stroke(&[(14.0, 10.0), (16.0, 12.0), (14.0, 14.0)]);
            }
        }
    }

    pub fn button(self) -> gtk::Button {
        let button = gtk::Button::new();
        button.set_has_frame(false);
        button.set_child(Some(&self.drawing()));
        button
    }
}

// A vector paintable lets GtkEntry use the same Tabler geometry and theme
// color as the Iced glyph, rather than a stock icon from the desktop theme.
mod search_paintable {
    use super::*;
    use gdk::subclass::prelude::PaintableImpl;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct SearchPaintable {
        pub(super) color: Cell<[u8; 3]>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SearchPaintable {
        const NAME: &'static str = "RadianceSearchPaintable";
        type Type = super::SearchPaintable;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for SearchPaintable {}

    impl PaintableImpl for SearchPaintable {
        fn intrinsic_width(&self) -> i32 {
            16
        }
        fn intrinsic_height(&self) -> i32 {
            16
        }
        fn intrinsic_aspect_ratio(&self) -> f64 {
            1.0
        }
        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::STATIC_SIZE | gdk::PaintableFlags::STATIC_CONTENTS
        }
        fn current_image(&self) -> gdk::Paintable {
            self.obj().clone().upcast()
        }
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let Some(snapshot) = snapshot.downcast_ref::<gtk::Snapshot>() else {
                return;
            };
            let size = width.min(height);
            if size <= 0.0 {
                return;
            }
            let cr =
                snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));
            let [r, g, b] = self.color.get().map(|v| f64::from(v) / 255.0);
            cr.set_source_rgb(r, g, b);
            cr.translate((width - size) / 2.0, (height - size) / 2.0);
            cr.scale(size / 24.0, size / 24.0);
            cr.set_line_width(2.0);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            Icon::Search.path(&cr);
            let _ = cr.stroke();
        }
    }
}
glib::wrapper! {
    pub struct SearchPaintable(ObjectSubclass<search_paintable::SearchPaintable>) @implements gdk::Paintable;
}

impl SearchPaintable {
    pub(super) fn new(color: [u8; 3]) -> Self {
        let image: Self = glib::Object::new();
        image.imp().color.set(color);
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_icons_stay_inside_the_grid_and_are_distinguishable() {
        let mut outputs = Vec::new();
        for icon in [
            Icon::Plus,
            Icon::Expand,
            Icon::Restore,
            Icon::PanelExpand,
            Icon::Search,
        ] {
            let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 24, 24).unwrap();
            {
                let cr = cairo::Context::new(&surface).unwrap();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.set_line_width(2.0);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.set_line_join(cairo::LineJoin::Round);
                icon.path(&cr);
                let (x1, y1, x2, y2) = cr.stroke_extents().unwrap();
                assert!(x1 >= 2.0 && y1 >= 2.0 && x2 <= 22.0 && y2 <= 22.0);
                if icon == Icon::Plus {
                    for (actual, expected) in [x1, y1, x2, y2].into_iter().zip([7., 7., 17., 17.]) {
                        assert!((actual - expected).abs() < 0.05);
                    }
                }
                cr.stroke().unwrap();
            }
            surface.flush();
            let pixels = surface.data().unwrap().to_vec();
            assert!(pixels.iter().any(|p| *p != 0));
            assert!(!outputs.contains(&pixels));
            outputs.push(pixels);
        }
    }
}
