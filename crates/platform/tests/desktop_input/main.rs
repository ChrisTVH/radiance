//! Exercise the actual Iced executable on an isolated outer Wayland seat. The
//! integrated browser renders through its own inner seat, so these checks cross
//! both native input and clipboard bridges rather than injecting browser IPC.
#![cfg(all(target_os = "linux", feature = "browser", feature = "offscreen"))]
mod frame;
mod memory;
mod page;
mod renderer;
mod seat;
mod session;
mod settings;
mod shortcuts;

use frame::Frame;
use seat::Seat;
use session::Session;
use std::time::Duration;

const SIZE: [u32; 2] = [1200, 800];
const WAIT: Duration = Duration::from_secs(20);

fn history_field(frame: &Frame) -> Option<([f32; 2], f32)> {
    let field = frame.field(90, SIZE[0], 100, 300)?;
    let top = (0..100).find(|y| frame.pixel(frame.width / 2, *y) == [30, 24, 28])?;
    Some((field, top as f32 + 46.))
}
fn open_browser(seat: &Seat, toolbar_y: f32) -> [f32; 2] {
    seat.click([SIZE[0] as f32 - 50., toolbar_y]);
    seat.wait("embedded GTK home address field", |frame| {
        frame.field(SIZE[0] / 2, SIZE[0], 200, 650)
    })
}
#[test]
#[ignore = "requires built radiance and browser helper; private outer Wayland display"]
fn actual_iced_and_browser_input_clipboard() {
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("original Iced history search", history_field);
    seat.capture("iced");
    let generation = seat.focus_field(history);
    seat.edit(generation);
    seat.capture("iced-edited");
    // The copy shortcut leaves the text selected.
    seat.key(14);
    println!("Iced: physical Spanish keymap, IME preedit/commit and UTF-8 clipboard");

    let home = open_browser(seat, toolbar_y);
    seat.capture("browser-home");
    let generation = seat.focus_field(home);
    seat.edit(generation);
    seat.capture("browser-home-edited");
    println!("GTK chrome: physical Spanish keymap, IME preedit/commit and UTF-8 clipboard");

    let (url, fixture) = page::serve();
    seat.paste(&url);
    seat.capture("browser-address");
    // A failed paste must not accidentally submit a public search.
    seat.copy(&url);
    seat.key(28);
    let field = seat.wait("WebKit renders the loopback page", |frame| {
        frame.marker([255, 0, 255])
    });
    fixture.join().unwrap();
    seat.capture("browser-web");
    let generation = seat.focus_field(field);
    seat.edit(generation);
    seat.capture("browser-web-edited");
    println!("WebKit document: physical Spanish keymap, IME preedit/commit and UTF-8 clipboard");
    settings::exercise_web(seat);
    session.quit();
}

#[test]
#[ignore = "requires built radiance and browser helper; private outer Wayland display"]
fn actual_browser_shortcuts() {
    shortcuts::exercise();
}
