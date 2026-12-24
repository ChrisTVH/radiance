//! Exercise physical keyboard shortcuts through the outer Iced seat.
use super::{SIZE, Session, history_field, open_browser};
use std::{thread, time::Duration};
pub(super) fn exercise() {
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("Iced history", history_field);
    seat.focus_field(history);
    // A browser shortcut must not create a pane from an Iced field.
    seat.paste("history only");
    seat.shortcut(20);
    seat.copy("history only");
    let home = open_browser(seat, toolbar_y);
    seat.focus_field(home);
    seat.paste("first tab");
    seat.copy("first tab");
    super::settings::exercise(seat);
    let chord = |mods: &[u32], code| {
        seat.chord(mods, code);
        // Native focus is restored on the GTK main loop after switching tabs.
        // Each action below must expose its own unique address-field value.
        thread::sleep(Duration::from_millis(250));
    };
    chord(&[29], 20); // Ctrl+T
    seat.paste("second tab");
    seat.copy("second tab");
    seat.capture("two-tabs");
    chord(&[29], 15); // Ctrl+Tab, wrap
    seat.copy("first tab");
    chord(&[29, 42], 15); // Ctrl+Shift+Tab
    seat.copy("second tab");
    chord(&[29], 2); // Ctrl+1
    seat.copy("first tab");
    chord(&[29], 10); // Ctrl+9 last
    seat.copy("second tab");
    chord(&[29], 104); // Ctrl+PageUp
    seat.copy("first tab");
    chord(&[29], 109); // Ctrl+PageDown
    seat.copy("second tab");
    chord(&[29], 17); // Ctrl+W
    seat.copy("first tab");
    println!("PASS tab actions on actual outer keyboard");
    // F11 keeps focus across geometry changes so a second F11 works.
    seat.resize_shortcut("F11 expand");
    seat.wait("F11 centers the expanded browser", |frame| {
        frame
            .field(0, SIZE[0], 330, 650)
            .filter(|point| (point[0] - SIZE[0] as f32 / 2.).abs() < 30.)
    });
    seat.capture("expanded");
    seat.resize_shortcut("F11 collapse");
    seat.wait("F11 restores the compact browser", |frame| {
        frame
            .field(0, SIZE[0], 330, 650)
            .filter(|point| point[0] > SIZE[0] as f32 * 0.70)
    });
    seat.capture("collapsed");
    seat.copy("first tab");
    println!("PASS F11 expand/collapse and preserved focus");
    chord(&[29], 17);
    let (_, toolbar_y) = seat.wait("last tab closes browser", |frame| {
        history_field(frame).filter(|_| frame.field(0, SIZE[0], 330, 650).is_none())
    });
    println!("PASS closing last tab returns to Iced");
    if session.gpu_unavailable() {
        let home = open_browser(seat, toolbar_y);
        seat.focus_field(home);
        seat.paste("software after reopening");
        seat.copy("software after reopening");
        println!("PASS fallback session reopens without another GPU attempt");
        session.quit_after_browser_sessions(2);
    } else {
        session.quit();
    }
}
