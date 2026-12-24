//! Drive the same modal, overlay routing and renderer as the Add URL screen.

use super::*;
use iced::advanced::{Clipboard, overlay::Nested, widget::operation::text_input::select_all};
use iced::window::RedrawRequest;

#[test]
fn hover_repaints_only_changed_rows_in_the_real_url_dialog() {
    let size = Size::new(1110.0, 720.0);
    let pixels = Size::new(1110, 720);
    let bounds = Rectangle::with_size(size);
    let mut app = App::with_profile(Engine::Real, None);
    app.draft = Some(add_draft());
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    let mut view = views::view(&app);
    let widget = view.as_widget_mut();
    let mut tree = Tree::new(&*widget);
    let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
    let layout = Layout::new(&node);
    let mut field = FindBounds {
        id: Id::new(super::super::URL_FIELD),
        bounds: None,
    };
    widget.operate(&mut tree, layout, &renderer, &mut field);
    let point = field.bounds.unwrap().center();
    widget.operate(
        &mut tree,
        layout,
        &renderer,
        &mut select_all::<()>(Id::new(super::super::URL_FIELD)),
    );
    #[derive(Default)]
    struct FixtureClipboard {
        reads: std::cell::Cell<usize>,
    }
    impl Clipboard for FixtureClipboard {
        fn read(&self, kind: clipboard::Kind) -> Option<String> {
            assert!(matches!(kind, clipboard::Kind::Standard));
            self.reads.set(self.reads.get() + 1);
            Some("fixture".into())
        }
        fn write(&mut self, _: clipboard::Kind, _: String) {
            panic!("hover must not write to the clipboard");
        }
    }
    let mut clipboard = FixtureClipboard::default();
    widget.update(
        &mut tree,
        &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
        layout,
        mouse::Cursor::Available(point),
        &renderer,
        &mut clipboard,
        &mut Shell::new(&mut vec![]),
        &bounds,
    );

    let overlay = widget
        .overlay(&mut tree, layout, &renderer, &bounds, Vector::ZERO)
        .unwrap();
    let mut overlay = Nested::new(overlay);
    let menu = overlay.layout(&renderer, size);
    let layout = Layout::new(&menu);
    let mut points = vec![];
    // Scan at a fixed screen x; don't use the menu's hit-test to select its rows.
    let x = point.x + 105.0;
    let panel_y = point.y;
    for i in 0..4 {
        points.push(Point::new(x, panel_y + 19.0 + i as f32 * 30.0));
    }
    let draw =
        |overlay: &mut Nested<'_, Message, Theme, Renderer>, renderer: &mut Renderer, cursor| {
            renderer.reset(bounds);
            overlay.draw(renderer, &Theme::Dark, &Style::default(), layout, cursor);
            renderer.screenshot(pixels, 1.0, Color::TRANSPARENT)
        };
    let base = draw(&mut overlay, &mut renderer, mouse::Cursor::Unavailable);
    for (index, &point) in points.iter().enumerate() {
        for (delta, expected) in [(0.0, RedrawRequest::NextFrame), (1.0, RedrawRequest::Wait)] {
            let at = Point::new(point.x + delta, point.y);
            let cursor = mouse::Cursor::Available(at);
            let mut messages = vec![];
            let mut shell = Shell::new(&mut messages);
            overlay.update(
                &Event::Mouse(mouse::Event::CursorMoved { position: at }),
                layout,
                cursor,
                &renderer,
                &mut clipboard,
                &mut shell,
            );
            assert_eq!(shell.redraw_request(), expected, "row {index} at {at:?}");
            assert_eq!(
                overlay.mouse_interaction(layout, cursor, &renderer),
                mouse::Interaction::Pointer
            );
        }
        let frame = draw(&mut overlay, &mut renderer, mouse::Cursor::Available(point));
        for (row, sample) in points.iter().enumerate() {
            let i = ((sample.y as usize * pixels.width as usize) + sample.x as usize) * 4;
            assert_eq!(
                frame[i..i + 4] != base[i..i + 4],
                row == index,
                "painted row under pointer"
            );
        }
    }
    let mut messages = vec![];
    let mut shell = Shell::new(&mut messages);
    overlay.update(
        &Event::Mouse(mouse::Event::CursorLeft),
        layout,
        mouse::Cursor::Unavailable,
        &renderer,
        &mut clipboard,
        &mut shell,
    );
    assert_eq!(shell.redraw_request(), RedrawRequest::NextFrame);
    assert_eq!(clipboard.reads.get(), 1, "hover never reads the clipboard");
    assert_eq!(
        draw(&mut overlay, &mut renderer, mouse::Cursor::Unavailable),
        base
    );
}
