//! Width-aware footer geometry; stacking is decided during measurement and
//! allocation, not by changing widget orientation during a frame.
use radiance_browser::gtk::{self, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use std::cell::Cell;

fn in_one_row(width: i32, first: i32, second: i32, separator: i32, gap: i32) -> bool {
    width < 0 || width >= first + second + separator + 2 * gap
}

mod imp {
    use super::*;

    pub struct FooterLayout {
        pub gap: Cell<i32>,
        pub rule: Cell<i32>,
        pub row_height: Cell<i32>,
    }

    impl Default for FooterLayout {
        fn default() -> Self {
            Self {
                gap: Cell::new(18),
                rule: Cell::new(1),
                row_height: Cell::new(24),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FooterLayout {
        const NAME: &'static str = "RadianceBrowserHomeFooterLayout";
        type Type = super::FooterLayout;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for FooterLayout {}

    impl LayoutManagerImpl for FooterLayout {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            width: i32,
        ) -> (i32, i32, i32, i32) {
            let Some((first, second, _)) = children(widget) else {
                return (0, 0, -1, -1);
            };
            let (min_first, natural_first, _, _) = first.measure(gtk::Orientation::Horizontal, -1);
            let (min_second, natural_second, _, _) =
                second.measure(gtk::Orientation::Horizontal, -1);
            let gap = self.gap.get();
            let rule = self.rule.get();
            if orientation == gtk::Orientation::Horizontal {
                return (
                    min_first.max(min_second),
                    natural_first + natural_second + rule + 2 * gap,
                    -1,
                    -1,
                );
            }
            let stacked = !in_one_row(width, natural_first, natural_second, rule, gap);
            let w = |natural: i32| {
                if width < 0 {
                    natural
                } else {
                    natural.min(width.max(0))
                }
            };
            let first_h = first
                .measure(gtk::Orientation::Vertical, w(natural_first))
                .1;
            let second_h = second
                .measure(gtk::Orientation::Vertical, w(natural_second))
                .1;
            let height = if stacked {
                first_h + second_h + gap / 2
            } else {
                first_h.max(second_h).max(self.row_height.get())
            };
            (height, height, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some((first, second, separator)) = children(widget) else {
                return;
            };
            let first_w = first.measure(gtk::Orientation::Horizontal, -1).1;
            let second_w = second.measure(gtk::Orientation::Horizontal, -1).1;
            let gap = self.gap.get();
            let rule = self.rule.get();
            let place = |widget: &gtk::Widget, x: i32, y: i32, w: i32, h: i32| {
                let transform =
                    gsk::Transform::new().translate(&graphene::Point::new(x as f32, y as f32));
                widget.allocate(w.max(0), h.max(0), -1, Some(transform));
            };
            if in_one_row(width, first_w, second_w, rule, gap) {
                let first_x = (width - first_w - second_w - rule - 2 * gap) / 2;
                let first_h = first.measure(gtk::Orientation::Vertical, first_w).1;
                let second_h = second.measure(gtk::Orientation::Vertical, second_w).1;
                place(&first, first_x, (height - first_h) / 2, first_w, first_h);
                place(&separator, first_x + first_w + gap, 0, rule, height);
                place(
                    &second,
                    first_x + first_w + 2 * gap + rule,
                    (height - second_h) / 2,
                    second_w,
                    second_h,
                );
            } else {
                let first_w = first_w.min(width.max(0));
                let second_w = second_w.min(width.max(0));
                let first_h = first.measure(gtk::Orientation::Vertical, first_w).1;
                let second_h = second.measure(gtk::Orientation::Vertical, second_w).1;
                let first_y = ((height - first_h - second_h - gap / 2) / 2).max(0);
                place(&first, (width - first_w) / 2, first_y, first_w, first_h);
                place(
                    &second,
                    (width - second_w) / 2,
                    first_y + first_h + gap / 2,
                    second_w,
                    second_h,
                );
                // The rule is decorative and has no minimum allocation.
                place(&separator, 0, 0, 0, 0);
            }
        }
    }

    fn children(widget: &gtk::Widget) -> Option<(gtk::Widget, gtk::Widget, gtk::Widget)> {
        let first = widget.first_child()?;
        let second = first.next_sibling()?;
        let separator = second.next_sibling()?;
        Some((first, second, separator))
    }
}

glib::wrapper! {
    pub struct FooterLayout(ObjectSubclass<imp::FooterLayout>) @extends gtk::LayoutManager;
}

impl FooterLayout {
    pub(super) fn new() -> Self {
        glib::Object::new()
    }

    pub(super) fn set_geometry(&self, gap: i32, rule: i32, row_height: i32) {
        let imp = self.imp();
        imp.gap.set(gap.max(1));
        imp.rule.set(rule.max(1));
        imp.row_height.set(row_height.max(1));
        self.layout_changed();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wraps_only_when_the_full_footer_would_not_fit() {
        assert!(super::in_one_row(358, 160, 161, 1, 18));
        assert!(!super::in_one_row(357, 160, 161, 1, 18));
        assert!(super::in_one_row(-1, 160, 161, 1, 18));
    }
}
