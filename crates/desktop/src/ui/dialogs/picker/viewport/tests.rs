use super::{Grid, entries_panel, entry_viewport};
use crate::{
    app::Message,
    color,
    ui::picker::{Action, Layout, Picker},
};
use iced::{
    Event, Pixels, Point, Rectangle, Renderer, Size, Theme,
    advanced::{Layout as WidgetLayout, Shell, layout, mouse, widget::Tree},
};
use radiance_desktop::i18n::Language;

#[test]
fn scroll_rail_and_entries_do_not_cover_the_picker_frame() {
    use iced::{
        Color, Font,
        advanced::{
            Renderer as _, clipboard,
            renderer::{Headless, Style},
        },
        futures::FutureExt,
    };
    use radiance_desktop::theme::Appearance;

    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    for (width, height, appearance, layout) in [
        (540, 201, Appearance::Dark, Layout::Large),
        (290, 141, Appearance::Light, Layout::List),
    ] {
        let size = Size::new(width as f32, height as f32);
        let bounds = Rectangle::with_size(size);
        let colors = *appearance.colors();
        let mut picker = Picker::with_test_entries(168);
        picker.layout = layout;
        let language = Language::Spanish;
        let mut panel = entries_panel(&picker, &language, colors);
        let mut tree = Tree::new(panel.as_widget());
        let widget = panel.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        let cursor = mouse::Cursor::Available(Point::new(30.0, 30.0));
        let mut messages = Vec::new();
        widget.update(
            &mut tree,
            &Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -18.0 },
            }),
            WidgetLayout::new(&node),
            cursor,
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &bounds,
        );
        assert_eq!(picker.scroll_y.get(), 18.0);
        renderer.reset(bounds);
        widget.draw(
            &tree,
            &mut renderer,
            &Theme::Dark,
            &Style {
                text_color: color(colors.text),
            },
            WidgetLayout::new(&node),
            cursor,
            &bounds,
        );

        for scale in [1, 2] {
            let w = width * scale;
            let h = height * scale;
            let pixels = renderer.screenshot(Size::new(w, h), scale as f32, Color::TRANSPARENT);
            let pixel = |x, y| {
                let offset = ((y * w + x) * 4) as usize;
                &pixels[offset..offset + 3]
            };
            // Tiny-skia blends the two strokes at the exact corner.
            for x in (w - 12 * scale)..(w - scale) {
                assert_eq!(pixel(x, 0), colors.rule, "top edge at x={x}, scale={scale}");
                assert_eq!(
                    pixel(x, h - 1),
                    colors.rule,
                    "bottom edge at x={x}, scale={scale}"
                );
            }
            for y in scale..(h - scale) {
                assert_eq!(
                    pixel(w - 1, y),
                    colors.rule,
                    "right edge at y={y}, scale={scale}"
                );
            }
        }
    }
}

#[test]
fn picker_windows_cover_the_page_without_mounting_out_of_view_rows() {
    let viewport = Size::new(540.0, 201.0);
    for layout in [Layout::List, Layout::Small, Layout::Large] {
        let grid = Grid::new(layout, 168, viewport);
        let top = grid.window(0.0);
        let bottom = grid.window(f32::MAX);
        assert_eq!(top.start, 0);
        assert_eq!(bottom.end, grid.rows);
        assert!(top.end < grid.rows);
        assert_eq!(grid.window(0.5), top);
        assert!(bottom.start > top.start);
    }
    let large = Grid::new(Layout::Large, 168, viewport);
    assert_eq!(large.columns, 4);
    assert_eq!(
        Grid::new(Layout::Large, 168, Size::new(260.0, viewport.height)).columns,
        1
    );
}

#[test]
fn small_wheel_motion_draws_without_rebuilding_picker_entries() {
    use iced::advanced::{clipboard, renderer::Headless};
    use iced::futures::FutureExt;
    use iced::{Font, Point};

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    let size = Size::new(540.0, 201.0);
    let bounds = Rectangle::with_size(size);
    let picker = Picker::with_test_entries(168);
    let colors = *radiance_desktop::theme::Appearance::Dark.colors();
    let language = Language::Spanish;
    let mut element = entry_viewport(&picker, &language, colors, size);
    let mut tree = Tree::new(element.as_widget());
    let node = element.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(Size::ZERO, size),
    );
    let wheel = |y| {
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y },
        })
    };
    let mut messages = Vec::new();
    let mut shell = Shell::new(&mut messages);
    element.as_widget_mut().update(
        &mut tree,
        &wheel(-1.0),
        WidgetLayout::new(&node),
        mouse::Cursor::Available(Point::new(20.0, 20.0)),
        &renderer,
        &mut clipboard::Null,
        &mut shell,
        &bounds,
    );
    assert!(shell.is_empty());
    assert!(shell.is_event_captured());
    assert_eq!(picker.scroll_y.get(), 1.0);
    assert_eq!(
        shell.redraw_request(),
        iced::window::RedrawRequest::NextFrame
    );
    let mut shell = Shell::new(&mut messages);
    element.as_widget_mut().update(
        &mut tree,
        &wheel(-510.0),
        WidgetLayout::new(&node),
        mouse::Cursor::Available(Point::new(20.0, 20.0)),
        &renderer,
        &mut clipboard::Null,
        &mut shell,
        &bounds,
    );
    assert!(
        matches!(messages.as_slice(), [Message::Picker(Action::Scrolled { offset, .. })]
            if *offset > 500.0)
    );
}

#[test]
fn virtual_picker_keyboard_reveals_and_activates_only_the_current_entry() {
    use crate::ui::interaction::{Role, Semantic};
    use iced::{
        Font,
        advanced::{
            clipboard,
            renderer::Headless,
            widget::{Id, Operation, operation::Focusable},
        },
        futures::FutureExt,
        keyboard,
    };
    #[derive(Default)]
    struct FocusRows {
        stops: usize,
        options: usize,
    }
    impl Operation for FocusRows {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, focus: &mut dyn Focusable) {
            assert_eq!(id, Some(&Id::new("picker.entries")));
            self.stops += 1;
            focus.focus();
        }
        fn custom(&mut self, id: Option<&Id>, _: Rectangle, value: &mut dyn std::any::Any) {
            if let Some(semantic) = value.downcast_ref::<Semantic>()
                && semantic.role == Role::ListBoxOption
            {
                self.options += 1;
                assert_eq!(id, Some(&semantic.id));
                assert!(!format!("{:?}", semantic.id).contains("/fixture"));
            }
        }
    }

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless software renderer");
    let size = Size::new(540.0, 201.0);
    let viewport = Rectangle::with_size(size);
    let limits = layout::Limits::new(Size::ZERO, size);
    let colors = *radiance_desktop::theme::Appearance::Dark.colors();
    let language = Language::Spanish;
    let mut picker = Picker::with_test_entries(168);
    let last = picker.page_slice(167..168).next().unwrap().path.clone();
    let press = |key, code| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            wayland_keyboard: None,
            key: keyboard::Key::Named(key),
            modified_key: keyboard::Key::Named(key),
            physical_key: keyboard::key::Physical::Code(code),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    };
    let mut messages = vec![];
    for layout_mode in [Layout::List, Layout::Large] {
        picker.layout = layout_mode;
        picker.scroll_y.set(0.0);
        let mut tree;
        {
            let mut view = entry_viewport(&picker, &language, colors, size);
            tree = Tree::new(view.as_widget());
            let widget = view.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &limits);
            let mut focus = FocusRows::default();
            widget.operate(&mut tree, WidgetLayout::new(&node), &renderer, &mut focus);
            assert_eq!(focus.stops, 1);
            assert!(focus.options < 168);
            widget.update(
                &mut tree,
                &press(keyboard::key::Named::End, keyboard::key::Code::End),
                WidgetLayout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(picker.scroll_y.get() > 500.0);
            assert!(picker.selection().is_none());
            assert!(matches!(
                messages.as_slice(),
                [Message::Picker(Action::Scrolled { .. })]
            ));
        }
        for message in messages.drain(..) {
            if let Message::Picker(action) = message {
                let _ = picker.apply(action);
            }
        }
        {
            let mut view = entry_viewport(&picker, &language, colors, size);
            tree.diff(view.as_widget());
            let widget = view.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &limits);
            widget.update(
                &mut tree,
                &press(keyboard::key::Named::Space, keyboard::key::Code::Space),
                WidgetLayout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(
                matches!(messages.as_slice(), [Message::Picker(Action::Select(path))] if path == &last)
            );
            messages.clear();
            widget.update(
                &mut tree,
                &press(keyboard::key::Named::Enter, keyboard::key::Code::Enter),
                WidgetLayout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(
                matches!(messages.as_slice(), [Message::Picker(Action::Enter(path))] if path == &last)
            );
            messages.clear();
        }
    }
}
