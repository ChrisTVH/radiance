//! Center the new-tab composition above a bottom-anchored footer without
//! imposing the search field’s ideal width on the split pane.
use radiance_browser::gtk::{self, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use std::cell::Cell;

pub(super) const DEFAULT_WIDTH: i32 = 720;

fn field_width(available: i32, preferred: i32) -> i32 {
    available.clamp(0, preferred.max(1))
}

mod imp {
    use super::*;

    pub struct HomeLayout {
        pub preferred: Cell<i32>,
    }
    impl Default for HomeLayout {
        fn default() -> Self {
            Self {
                preferred: Cell::new(DEFAULT_WIDTH),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HomeLayout {
        const NAME: &'static str = "RadianceBrowserHomeLayout";
        type Type = super::HomeLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for HomeLayout {}

    impl LayoutManagerImpl for HomeLayout {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(center) = widget.first_child().filter(WidgetExt::should_layout) else {
                return (0, 0, -1, -1);
            };
            let footer = center.next_sibling().filter(WidgetExt::should_layout);
            let measured_size = if orientation == gtk::Orientation::Vertical && for_size >= 0 {
                field_width(for_size, self.preferred.get())
            } else {
                for_size
            };
            let (minimum, natural, _, _) = center.measure(orientation, measured_size);
            let (footer_min, footer_natural, _, _) = footer
                .map(|child| child.measure(orientation, for_size))
                .unwrap_or((0, 0, -1, -1));
            if orientation == gtk::Orientation::Horizontal {
                (
                    minimum.max(footer_min).min(self.preferred.get()),
                    natural.max(footer_natural).max(self.preferred.get()),
                    -1,
                    -1,
                )
            } else {
                // The central scroller is allowed to shrink before the footer.
                (minimum + footer_min, natural + footer_natural, -1, -1)
            }
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some(center) = widget.first_child().filter(WidgetExt::should_layout) else {
                return;
            };
            let footer = center.next_sibling().filter(WidgetExt::should_layout);
            let footer_height = footer.as_ref().map_or(0, |child| {
                child
                    .measure(gtk::Orientation::Vertical, width)
                    .1
                    .min(height.max(0))
            });
            let remaining = (height - footer_height).max(0);
            let field_width = field_width(width, self.preferred.get());
            let (_, natural_height, _, _) = center.measure(gtk::Orientation::Vertical, field_width);
            let center_height = natural_height.min(remaining);
            let transform = |x, y| gsk::Transform::new().translate(&graphene::Point::new(x, y));
            center.allocate(
                field_width,
                center_height,
                -1,
                Some(transform(
                    ((width - field_width) / 2) as f32,
                    ((remaining - center_height) / 2) as f32,
                )),
            );
            if let Some(footer) = footer {
                footer.allocate(
                    width.max(0),
                    footer_height,
                    -1,
                    Some(transform(0.0, remaining as f32)),
                );
            }
        }
    }
}

glib::wrapper! {
    pub struct HomeLayout(ObjectSubclass<imp::HomeLayout>)
        @extends gtk::LayoutManager;
}

impl HomeLayout {
    pub(super) fn new(preferred: i32) -> Self {
        let layout: Self = glib::Object::new();
        layout.imp().preferred.set(preferred.max(1));
        layout
    }

    pub(super) fn set_preferred_width(&self, width: i32) {
        let width = width.max(1);
        if self.imp().preferred.replace(width) != width {
            self.layout_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_width_is_bounded_without_enforcing_the_ideal_width() {
        assert_eq!(field_width(1200, 804), 804);
        assert_eq!(field_width(500, 804), 500);
        assert_eq!(field_width(1, 804), 1);
        assert_eq!(field_width(-1, 804), 0);
    }
}
