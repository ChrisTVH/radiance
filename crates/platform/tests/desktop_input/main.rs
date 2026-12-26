//! Exercise the actual Iced executable on an isolated outer Wayland seat. The
//! integrated browser renders through its own inner seat, so these checks cross
//! both native input and clipboard bridges rather than injecting browser IPC.
#![cfg(all(target_os = "linux", feature = "browser", feature = "offscreen"))]
mod frame;
mod lifecycle;
mod memory;
mod native_download;
mod page;
mod parity;
#[cfg(feature = "clipboard-fixture")]
mod pointer;
mod processes;
#[cfg(feature = "input-fixture")]
mod real_engine;
mod renderer;
mod seat;
#[cfg(feature = "input-fixture")]
mod seat_topology;
mod session;
mod settings;
mod shortcuts;
mod visual;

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
    seat.wait("embedded browser home address field", |frame| {
        frame.field(SIZE[0] / 2, SIZE[0], 200, 650)
    })
}
// Cold Home can be focused automatically. When a test needs a newly
// issued IME spec, force an actual widget-to-widget focus transition; never
// mistake the lack of a duplicate Wayland event for a loss of focus.
fn focus_home(seat: &Seat, home: [f32; 2]) -> u64 {
    let history = seat.wait("split history field before Home focus", |f| {
        f.field(0, SIZE[0] / 2, 100, 300)
    });
    let previous = seat.focus_field(history);
    // Click the history heading, above its search field, where no
    // text-input or actionable control can retain keyboard focus.
    let current = seat.blur_then_focus([history[0], history[1] - 48.], home);
    assert_ne!(
        previous, current,
        "IME must belong to the newly focused Home"
    );
    current
}
#[test]
#[ignore = "requires built radiance and browser helper; private outer Wayland display"]
fn actual_iced_and_browser_input_clipboard() {
    exercise_iced_and_browser_input_clipboard(settings::Refocus::AfterWebClick)
}

// Diagnostic: GTK/WebKit may process the next keyboard event before the
// preceding pointer event reaches the document. Keep the raw ordering case
// separate from the post-Settings clipboard/parity assertion.
#[test]
#[ignore = "diagnostic: immediate native keyboard after WebKit refocus click"]
fn actual_rapid_web_refocus_after_settings() {
    exercise_iced_and_browser_input_clipboard(settings::Refocus::Immediate)
}

fn exercise_iced_and_browser_input_clipboard(refocus: settings::Refocus) {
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
    let generation = focus_home(seat, home);
    seat.edit(generation);
    seat.capture("browser-home-edited");
    println!(
        "Iced browser chrome: physical Spanish keymap, IME preedit/commit and UTF-8 clipboard"
    );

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
    settings::exercise_web(seat, refocus);
    session.quit();
}

#[test]
#[ignore = "requires built radiance and browser helper; private outer Wayland display"]
fn actual_browser_shortcuts() {
    shortcuts::exercise();
}

#[cfg(feature = "clipboard-fixture")]
#[test]
#[ignore = "actual Iced→bounded Wayland broker→host IPC→GTK/WebKit; synthetic outer seat"]
fn actual_browser_lazy_selection_primary_and_standard() {
    use radiance_platform::offscreen::SelectionKind::{Primary, Standard};
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("original Iced history search", history_field);
    // The opening click establishes pointer focus before the on-demand native
    // broker creates its own wl_pointer. Keep the cursor inside this same
    // outer surface: a synthetic leave/reenter would hide a missing initial
    // enter on the late-bound pointer and make the PRIMARY check misleading.
    let home = open_browser(seat, toolbar_y);
    seat.click(home);
    let (url, page) = page::serve_selection();
    seat.paste(&url);
    seat.copy(&url);
    seat.key(28);
    let field = seat.wait("selection field", |frame| frame.marker([255, 0, 255]));
    page.join().unwrap();
    let address_generation = seat.focus_field(field);
    seat.seed_selection(Standard, "not imported");
    let initial = seat.reads();
    seat.button_at(3, field);
    let popup_generation = seat.await_new_ime_generation(address_generation);
    assert_eq!(seat.reads(), initial, "opening menu read outer clipboard");
    // Opening the native WebKit menu must not authorize an external read.
    // A physical paste in that popup must not authorize external data.
    seat.shortcut(47);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        seat.reads(),
        initial,
        "popup gesture imported external text"
    );
    seat.key(1); // Escape, dismiss context menu.
    seat.click(field);
    let restored = seat.await_new_ime_spec(popup_generation);
    assert_ne!(restored.generation, address_generation);
    // A new physical key must revoke an old receipt even if its actual source
    // already accepted Receive. Hold synthetic bytes until after the next
    // key visibly moved the caret, then release them and verify no stale paste.
    seat.key(30); // a
    let a = seat.caret_change(&restored);
    seat.seed_held_selection(Standard, "stale fixture");
    seat.shortcut(47);
    seat.wait_reads([initial[0] + 1, initial[1]]);
    let cancelled_at = std::time::Instant::now();
    seat.key(48); // b; revokes the outstanding receipt.
    let b = seat.caret_change(&a);
    assert!(
        cancelled_at.elapsed() < Duration::from_secs(3),
        "must revoke before source timeout"
    );
    seat.release_held_selection();
    seat.copy("ab");
    // A separate explicit shortcut after the new field generation and new
    // exterior offer. This is not retry/replay of the denied popup or stale input.
    let fresh_text = "fresh synthetic paste";
    seat.seed_selection(Standard, fresh_text);
    let before = seat.latest_field(b);
    let fresh = seat.reads();
    seat.shortcut(47);
    seat.wait_reads([fresh[0] + 1, fresh[1]]);
    seat.caret_change(&before);
    seat.copy(fresh_text);
    // The old GTK test navigated from the address field into an empty
    // WebKit form at this point. The new test uses the same real WebKit
    // field for both stale-paste revocation and PRIMARY. Remove the
    // selected probe text before creating the fresh external selections.
    seat.key(14);
    let link = seat.wait("selection link", |frame| frame.marker([0, 188, 204]));
    seat.seed_selection(Standard, "standard ñ");
    seat.seed_selection(Primary, "primary 東京");
    let before_link = seat.reads();
    // Wait until the real native cursor has acknowledged link hover before
    // pressing, rather than compressing motion+button into one synthetic batch.
    seat.wait_link_cursor(link);
    seat.button_at(2, link);
    seat.wait("trusted middle auxclick", |frame| {
        frame.marker([8, 225, 85])
    });
    std::thread::sleep(Duration::from_millis(3200));
    assert_eq!(
        seat.reads(),
        before_link,
        "middle link fetched outer selection"
    );
    seat.wait_text_cursor(field);
    seat.focus_field(field);
    seat.button_at(2, field);
    seat.wait_reads([before_link[0], before_link[1] + 1]);
    seat.wait("exact primary text applied in WebKit", |frame| {
        frame.marker([35, 223, 113])
    });
    seat.copy("primary 東京"); // existing legacy browser copy must remain available.
    seat.seed_selection(Standard, "standard ñ");
    let before_standard = seat.reads();
    seat.shortcut(47);
    seat.wait_reads([before_standard[0] + 1, before_standard[1]]);
    seat.wait("exact standard text applied in WebKit", |frame| {
        frame.marker([238, 162, 65])
    });
    seat.copy("standard ñ");
    session.quit();
}
