//! Isolated outer-seat diagnostics. A keymap ACK is not evidence of the
//! characters received by the focused widget.
use super::{Seat, Session, history_field, open_browser, page};

fn open_web_field(seat: &Seat) -> u64 {
    let (url, fixture) = page::serve();
    // The preceding GTK copy leaves its text selected. Verify the actual
    // address before Enter, so a failed paste cannot submit a public search.
    seat.paste(&url);
    seat.copy(&url);
    seat.key(28);
    let field = seat.wait("WebKit renders the loopback page", |frame| {
        frame.marker([255, 0, 255])
    });
    fixture.join().unwrap();
    seat.focus_field(field)
}

#[test]
#[ignore = "diagnostic: outer seat changes group while the browser lacks focus"]
fn group_changed_before_browser_focus() {
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("history field", history_field);
    seat.focus_field(history);
    seat.layout("es,us", "grp:caps_toggle");
    seat.key(39);
    seat.key(58); // ISO_Next_Group, never delivered to the browser.
    seat.key(39);
    seat.copy("ñ;");
    println!("PASS Iced active-group control");
    seat.key(14);
    let home = open_browser(seat, toolbar_y);
    seat.click(home);
    seat.key(39);
    seat.copy(";");
    println!("PASS GTK active group inherited");
    open_web_field(seat);
    seat.key(39);
    seat.copy(";");
    println!("PASS WebKit active group inherited");
    session.quit();
}

#[test]
#[ignore = "diagnostic: lock established outside the browser"]
fn caps_lock_before_browser_focus() {
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("history field", history_field);
    seat.focus_field(history);
    seat.key(58);
    seat.key(30);
    seat.chord(&[42], 30);
    seat.copy("Aa");
    println!("PASS Iced Caps+Shift control");
    seat.key(14);
    let home = open_browser(seat, toolbar_y);
    seat.click(home);
    seat.key(30);
    seat.chord(&[42], 30);
    seat.copy("Aa");
    println!("PASS GTK Caps+Shift inherited");
    open_web_field(seat);
    seat.key(30);
    seat.chord(&[42], 30);
    seat.copy("Aa");
    println!("PASS WebKit Caps+Shift inherited");
    session.quit();
}

#[test]
#[ignore = "diagnostic: live replacement with uninterrupted browser focus"]
fn replace_map_without_browser_refocus() {
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = open_browser(seat, toolbar_y);
    seat.click(home);
    seat.key(39);
    seat.layout("us", "");
    seat.key(39);
    seat.copy("ñ;");
    println!("PASS GTK live ES → US");
    open_web_field(seat);
    seat.key(39);
    seat.layout("es", "");
    seat.key(39);
    seat.copy(";ñ");
    println!("PASS WebKit live US → ES");
    session.quit();
}

#[test]
#[ignore = "synthetic Wayland text-input-v3 updates, no external IME engine"]
fn composition_cancel_and_multibyte_commit() {
    use radiance_platform::offscreen::ImeInput;
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = page::open_form(seat, open_browser(seat, toolbar_y));
    let generation = seat.focus_field(home);
    seat.compose(generation, ImeInput::Preedit("omit".into(), None));
    seat.compose(generation, ImeInput::Closed);
    seat.compose(
        generation,
        ImeInput::Preedit("하".into(), Some((0, "하".len()))),
    );
    seat.compose(
        generation,
        ImeInput::Preedit("한글".into(), Some(("한".len(), "한글".len()))),
    );
    seat.compose(generation, ImeInput::Commit("한글".into()));
    seat.copy("한글");
    session.quit();
}

#[test]
#[ignore = "diagnostic: independent compositor group change while WebKit repeats"]
fn masks_only_change_during_repeat() {
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = open_browser(seat, toolbar_y);
    seat.click(home);
    seat.key(39);
    seat.copy("ñ");
    open_web_field(seat);
    seat.wait("document script executed", |f| f.marker([149, 67, 221]));
    // No physical modifier transition accompanies the group change. The
    // document markers observe actual input produced by one physical press.
    seat.replica_layout("es,us", [12, 250]);
    seat.transition(39, true);
    seat.wait("Spanish repeated DOM key", |f| f.marker([11, 242, 70]));
    seat.replica_group(1);
    seat.wait("US repeated DOM key without a new press", |f| {
        f.marker([242, 177, 11])
    });
    seat.transition(39, false);
    seat.wait("one release for the physical key", |f| {
        f.marker([11, 199, 242])
    });
    seat.replica_rate([0, 250]);
    // Keep a fresh key down longer than two previous delays. The page
    // signals whether it saw any actual repeated keydown (not a test sleep).
    seat.transition(30, true);
    seat.wait("rate zero disables native repeated DOM keys", |f| {
        f.marker([19, 137, 253])
    });
    seat.transition(30, false);
    session.quit();
}

#[test]
#[ignore = "diagnostic: modifier held in Iced when the browser acquires focus"]
fn held_modifier_before_click_no_synthetic_press() {
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("history field", history_field);
    seat.focus_field(history);
    seat.key(30);
    seat.copy("a");
    let home = page::open_form(seat, open_browser(seat, toolbar_y));
    // Real Shift press outside the pane; the browser receives only its masks.
    let history = seat.wait("split history field", |f| {
        f.field(0, super::SIZE[0] / 2, 100, 300)
    });
    seat.click(history);
    seat.transition(42, true);
    seat.focus_field(home);
    seat.key(30);
    seat.transition(42, false);
    seat.key(30);
    seat.copy("Aa");
    session.quit();
}

// The real retry pane has no browser field. Its two left-aligned controls
// (Retry, Hide browser) are distinguished from the neutral status text by
// the action color; locate their glyph bands instead of guessing coordinates.
#[cfg(feature = "input-fixture")]
pub(super) fn keymap_retry_button(frame: &super::Frame) -> Option<[f32; 2]> {
    let divider = frame.vertical_rule(
        super::SIZE[0] / 4,
        super::SIZE[0] * 3 / 4,
        &[[60, 51, 57], [90, 77, 86]],
    )?;
    let start = divider + 8;
    if frame.field(start, frame.width, 200, 650).is_some() {
        return None;
    }
    let mut bands: Vec<[u32; 4]> = Vec::new();
    for y in frame.height / 4..frame.height * 3 / 4 {
        let mut left = frame.width;
        let mut right = 0;
        for x in start..frame.width {
            let color = frame.pixel(x, y);
            if [[139, 176, 192], [231, 173, 136]].iter().any(|expected| {
                color
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| actual.abs_diff(*expected) <= 16)
            }) {
                left = left.min(x);
                right = right.max(x);
            }
        }
        if left >= right {
            continue;
        }
        if let Some(band) = bands.last_mut()
            && y <= band[3] + 5
        {
            band[0] = band[0].min(left);
            band[2] = band[2].max(right);
            band[3] = y;
        } else {
            bands.push([left, y, right, y]);
        }
    }
    let [retry, hide] = bands.as_slice() else {
        return None;
    };
    // The Retry label is shorter than Hide browser and both are single lines.
    (retry[2] - retry[0] < hide[2] - hide[0]
        && retry[0].abs_diff(hide[0]) < 8
        && [retry, hide]
            .iter()
            .all(|b| (4..=20).contains(&(b[3] - b[1]))))
    .then_some([
        (retry[0] + retry[2]) as f32 / 2.,
        (retry[1] + retry[3]) as f32 / 2.,
    ])
}

#[cfg(feature = "input-fixture")]
#[test]
#[ignore = "diagnostic: actual second wl_seat capability revokes browser input without another key"]
fn second_keyboard_seat_revokes_browser_focus() {
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = page::open_form(seat, open_browser(seat, toolbar_y));
    let previous = seat.focus_field(home);
    seat.key(30);
    seat.copy("a");
    // Adding a real second logical seat to the private compositor changes
    // capability without another physical keyboard event. No global input.
    seat.second_keyboard(true);
    seat.wait_ime_disabled();
    println!("PASS second logical keyboard revoked browser IME/focus");
    // The topology loss deliberately replaces the browser with an
    // explicit retry pane; waiting for it also proves the application
    // handled revocation, not just Winit's immediate IME disable.
    let retry = seat.wait("keymap retry pane", keymap_retry_button);
    seat.capture("keymap-retry");
    seat.second_keyboard(false);
    seat.click(retry);
    let home = seat.wait("same web field restored after Retry", |frame| {
        frame.marker([255, 0, 255])
    });
    seat.wait_text_cursor(home);
    // A genuine pointer gesture must create fresh IME authority without
    // any intervening modifier or keyboard event.
    seat.click(home);
    let restored = seat.await_new_ime_spec(previous);
    seat.compose(
        restored.generation,
        radiance_platform::offscreen::ImeInput::Batch {
            authority: None,
            preedit: String::new(),
            selection: None,
            commit: Some("再開".into()),
        },
    );
    // Await the actual WebKit caret movement, not a timer or a retry of input.
    // Only after observing the composition do we use keyboard shortcuts to
    // read back the text. The original Ctrl+A/C selected "a"; the field retains
    // that selection on the focus restoration through Retry, so composition
    // replaces it rather than appending.
    seat.caret_change(&restored);
    seat.copy("再開");
    println!("PASS pointer reacquires browser IME after seat removal without intervening keys");
    let history = seat.wait("Iced history remains available", |f| {
        f.field(0, super::SIZE[0] / 2, 100, 300)
    });
    seat.focus_field(history);
    seat.key(30);
    seat.copy("a");
    println!("PASS ordinary Iced keyboard remains available after seat removal");
    session.quit();
}

// Exercise the real outer Winit object and child GTK field, not direct injection
// into the browser helper. Fault injection exists only in this test feature.
#[cfg(feature = "ime-fixture")]
#[test]
#[ignore = "synthetic protocol faults; no actual engine"]
fn scoped_batch_drops_retired_done_and_unsupported_deletion() {
    use radiance_platform::offscreen::{FixtureIme, ImeInput};
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("history field", history_field);
    let previous = seat.focus_field(history);
    // An ordinary Iced input also advertises no surrounding text.
    // Reject the unsupported replacement atomically before a subsequent
    // valid commit is allowed to reach the actual history field.
    seat.fixture_ime(FixtureIme::DeleteAndCommit);
    seat.compose(previous, ImeInput::Commit("history control".into()));
    seat.copy("history control");
    seat.key(14);
    seat.fixture_ime(FixtureIme::Remember);
    let home = open_browser(seat, toolbar_y);
    let current = super::focus_home(seat, home);
    assert_ne!(previous, current);
    seat.fixture_ime(FixtureIme::ReplayOldDone);
    seat.fixture_ime(FixtureIme::DeleteAndCommit);
    seat.compose(
        current,
        ImeInput::Batch {
            authority: None,
            commit: Some("한글".into()),
            preedit: "omit".into(),
            selection: Some((0, 4)),
        },
    );
    seat.compose(
        current,
        ImeInput::Batch {
            authority: None,
            commit: None,
            preedit: String::new(),
            selection: None,
        },
    );
    seat.copy("한글");
    println!(
        "PASS Iced same object retired Done, rejected deletion, atomic commit and new preedit"
    );
    seat.fixture_ime(FixtureIme::Remember);
    let web = open_web_field(seat);
    assert_ne!(current, web);
    seat.fixture_ime(FixtureIme::ReplayOldDone);
    seat.fixture_ime(FixtureIme::DeleteAndCommit);
    seat.compose(
        web,
        ImeInput::Batch {
            authority: None,
            commit: Some("東京🌙".into()),
            preedit: String::new(),
            selection: None,
        },
    );
    seat.copy("東京🌙");
    println!("PASS WebKit same object retired Done, rejected deletion and multibyte commit");
    seat.key(107); // End: collapse the copy selection without changing field.
    seat.fixture_ime(FixtureIme::Remember);
    seat.layout("us", "");
    let restored = seat.await_new_ime_generation(web);
    seat.fixture_ime(FixtureIme::ReplayOldDone);
    seat.compose(
        restored,
        ImeInput::Batch {
            authority: None,
            commit: Some("新".into()),
            preedit: String::new(),
            selection: None,
        },
    );
    seat.copy("東京🌙新");
    println!("PASS old Done rejected after acknowledged map replacement in the same WebKit field");
    session.quit();
}
