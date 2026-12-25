//! Positions from an earlier transition must survive later motion in the batch.
use super::*;
use iced::{
    Font, Pixels,
    advanced::renderer::Headless,
    futures::FutureExt,
    widget::{button, row},
};
use iced_runtime::user_interface::{Cache, NativeEventContext, UserInterface};

#[test]
fn each_click_hits_its_own_button_even_when_the_window_cursor_has_moved() {
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let row = row![
        button("A").width(100).height(60).on_press('A'),
        button("B").width(100).height(60).on_press('B')
    ];
    let mut ui = UserInterface::<_, Theme, _>::build(
        row,
        Size::new(200., 60.),
        Cache::default(),
        &mut renderer,
    );
    let a = Point::new(25., 25.);
    let b = Point::new(125., 25.);
    let mut events = Vec::new();
    let mut contexts = Vec::new();
    for point in [a, b] {
        events.push(Event::Mouse(mouse::Event::CursorMoved { position: point }));
        contexts.push(NativeEventContext::default());
        for transition in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            events.push(Event::Mouse(transition));
            contexts.push(NativeEventContext {
                press: None,
                button_cursor: Some(mouse::Cursor::Available(point)),
            });
        }
    }
    let mut messages = Vec::new();
    let _ = ui.update_with_context(
        &events,
        &contexts,
        mouse::Cursor::Available(b),
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert_eq!(messages, ['A', 'B']);
}

#[test]
fn drag_updates_position_before_release_then_leaves_the_pane() {
    let bounds = Rectangle::with_size(Size::new(200., 100.));
    let mut state = State::default();
    let mut messages = Vec::new();
    let mut shell = Shell::new(&mut messages);
    state.button(1, true, &mut shell);
    state.input(
        &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        bounds,
        mouse::Cursor::Available(Point::new(210., 15.)),
        bounds,
        1.5,
        &mut clipboard::Null,
        &mut shell,
    );
    let inputs: Vec<_> = messages
        .into_iter()
        .filter_map(|message| match message {
            SurfaceEvent::Input(input) => Some(input),
            _ => None,
        })
        .collect();
    assert_eq!(
        inputs,
        [
            BrowserInput::Button {
                button: 1,
                pressed: true
            },
            BrowserInput::Pointer(Some([315., 22.5])),
            BrowserInput::Button {
                button: 1,
                pressed: false
            },
            BrowserInput::Pointer(None),
        ]
    );
}

#[test]
fn resized_button_loses_its_position_and_paste_authority_but_can_release_a_grab() {
    use iced_runtime::core::clipboard::{PhysicalPress, PressKind};
    let press = PhysicalPress {
        identity: [1, 2, 3],
        sequence: 4,
        serial: 5,
        kind: PressKind::Pointer(0x112),
    };
    let at = mouse::Cursor::Available(Point::new(60., 15.));
    let context = NativeEventContext {
        press: Some(press),
        button_cursor: Some(at),
    };
    assert_eq!(context.for_surface(8, 8, 8).press, Some(press));
    // A newly sampled coordinate must not target the previous UI layout
    // before its first relayout/redraw, either.
    assert_eq!(
        context.for_surface(9, 9, 8).button_cursor,
        Some(mouse::Cursor::Unavailable)
    );
    assert_eq!(context.for_surface(9, 9, 8).press, None);
    let stale = context.for_surface(8, 9, 9);
    assert_eq!(stale.press, None);
    assert_eq!(stale.button_cursor, Some(mouse::Cursor::Unavailable));

    let bounds = Rectangle::with_size(Size::new(100., 100.));
    let mut state = State::default();
    let mut messages = Vec::new();
    let mut shell = Shell::new(&mut messages);
    state.button(2, true, &mut shell);
    state.input(
        &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle)),
        bounds,
        stale.button_cursor.unwrap(),
        bounds,
        1.,
        &mut clipboard::Null,
        &mut shell,
    );
    assert!(state.buttons.is_empty());
    assert!(matches!(
        messages.as_slice(),
        [
            SurfaceEvent::Input(BrowserInput::Button {
                button: 2,
                pressed: true
            }),
            SurfaceEvent::Input(BrowserInput::Button {
                button: 2,
                pressed: false
            })
        ]
    ));
}
