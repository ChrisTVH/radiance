//! Pointer transitions must reach the native surface at their event-time position.
use super::{Frame, Session, history_field, open_browser, page};

#[test]
#[ignore = "requires the built desktop and browser helper on a private Wayland seat"]
fn fast_middle_click_uses_the_new_link_without_hover_ack() {
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("Iced history search", history_field);
    let home = open_browser(seat, toolbar_y);
    seat.focus_field(home);
    let (url, server) = page::serve_selection();
    seat.paste(&url);
    seat.copy(&url);
    seat.key(28);
    let target = seat.wait("native link", |frame: &Frame| frame.marker([0, 188, 204]));
    server.join().unwrap();
    let field = seat.wait("native text field", |frame| frame.marker([255, 0, 255]));

    // Do not wait for the link cursor or send a second click. The real outer
    // seat delivers motion, press and release back-to-back.
    let before = seat.reads();
    seat.button_at(2, target);
    seat.move_pointer(field);
    seat.wait("trusted middle click reached the link", |frame| {
        frame.marker([8, 225, 85])
    });
    assert_eq!(seat.reads(), before);
    session.quit();
}
