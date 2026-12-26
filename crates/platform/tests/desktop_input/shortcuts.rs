//! Exercise physical keyboard shortcuts through the outer Iced seat.
use super::{SIZE, Session, history_field, open_browser};
use radiance_platform::offscreen::ImeInput;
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
    seat.click(home);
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
    // The copy leaves the entire draft highlighted. Collapse that
    // selection using the real caret action before detecting the field
    // outline; focus and the draft remain in the same widget.
    seat.key(107); // End
    // Cold Iced Home need not disable/re-enable its protocol object when
    // changing its bounds. Prove retained focus using actual composition
    // without a new click following either physical F11.
    let home = seat.wait("Home before expand", |f| {
        f.field(SIZE[0] / 2, SIZE[0], 330, 650)
    });
    let mut generation = super::focus_home(seat, home);
    seat.copy("first tab");
    seat.key(107);
    seat.key(87);
    seat.wait("F11 centers the expanded browser", |frame| {
        frame
            .field(0, SIZE[0], 330, 650)
            .filter(|point| (point[0] - SIZE[0] as f32 / 2.).abs() < 30.)
    });
    seat.capture("expanded");
    seat.copy("first tab");
    generation = seat.current_ime_generation(generation);
    seat.compose(generation, ImeInput::Commit("拡大".into()));
    seat.copy("拡大");
    seat.key(107);
    seat.key(87);
    seat.wait("F11 restores the compact browser", |frame| {
        frame
            .field(0, SIZE[0], 330, 650)
            .filter(|point| point[0] > SIZE[0] as f32 * 0.70)
    });
    seat.capture("collapsed");
    seat.copy("拡大");
    generation = seat.current_ime_generation(generation);
    seat.compose(generation, ImeInput::Commit("縮小".into()));
    seat.copy("縮小");
    println!("PASS F11 expand/collapse and preserved cold IME focus");
    seat.key(107);
    // Demand a native renderer before checking its teardown and fallback.
    // All previous address editing and tab switching must work entirely cold.
    let home = seat.wait("Home ready for local navigation", |frame| {
        frame.field(SIZE[0] / 2, SIZE[0], 330, 650)
    });
    let document = super::page::open_form(seat, home);
    seat.focus_field(document);
    seat.paste("retained page");
    seat.copy("retained page");
    let generation = seat.resize_shortcut("F11 active expand");
    seat.wait("active page expanded", |f| {
        f.marker([255, 0, 255])
            .filter(|p| (p[0] - SIZE[0] as f32 / 2.).abs() < 30.)
    });
    seat.copy("retained page");
    seat.compose(generation, ImeInput::Commit("拡大".into()));
    seat.copy("拡大");
    let generation = seat.resize_shortcut("F11 active collapse");
    seat.wait("active page compact again", |f| {
        f.marker([255, 0, 255])
            .filter(|p| p[0] > SIZE[0] as f32 * 0.70)
    });
    seat.copy("拡大");
    seat.compose(generation, ImeInput::Commit("縮小".into()));
    seat.copy("縮小");
    println!("PASS F11 expand/collapse preserves real WebKit form and native IME");
    chord(&[29], 17);
    let (_, toolbar_y) = seat.wait("last tab closes browser", |frame| {
        history_field(frame).filter(|_| frame.field(0, SIZE[0], 330, 650).is_none())
    });
    println!("PASS closing last tab returns to Iced");
    if session.gpu_unavailable() {
        let home = open_browser(seat, toolbar_y);
        seat.click(home);
        seat.paste("software after reopening");
        seat.copy("software after reopening");
        let document = super::page::open_form(seat, home);
        seat.focus_field(document);
        println!("PASS fallback renders again without another GPU attempt");
        session.quit_after_browser_sessions(2);
    } else {
        session.quit();
    }
}
