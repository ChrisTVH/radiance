//! Private Wayland seat hotplug through the real Winit/Iced/GTK host.
use super::{history_field, open_browser, page, parity::keymap_retry_button, session::Session};
use radiance_platform::offscreen::ImeInput;

#[test]
#[ignore = "private second wl_pointer, primary keyboard remains connected"]
fn pointer_only_secondary_then_primary_ime_recovers() {
    mixed_seat(Device::Pointer);
}
#[test]
#[ignore = "private second wl_touch, primary keyboard remains connected"]
fn touch_only_secondary_then_primary_ime_recovers() {
    mixed_seat(Device::Touch);
}

#[test]
#[ignore = "separate keyboard revocation; composition in an initially empty field"]
fn secondary_keyboard_removed_then_primary_ime_recovers() {
    mixed_seat(Device::Keyboard);
}

#[derive(Clone, Copy)]
enum Device {
    Pointer,
    Touch,
    Keyboard,
}
fn mixed_seat(device: Device) {
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = page::open_form(seat, open_browser(seat, toolbar_y));
    seat.wait_text_cursor(home);
    let field = seat.focused_field_spec(home);
    // A real caret advance proves an active WebKit form, not just that the
    // outer text-input v3 object exists. Keep the text unselected throughout.
    seat.capture("before-initial-commit");
    seat.compose(field.generation, ImeInput::Commit("a".into()));
    let typed = seat.caret_change_after("initial WebKit commit a", &field);
    seat.capture("after-initial-commit");
    println!("PASS initial WebKit commit caret");
    seat.key(14);
    let current = seat.caret_change_after("Backspace clears initial WebKit commit", &typed);
    seat.capture("after-backspace");
    println!("PASS initial field cleared");
    match device {
        Device::Keyboard => seat.second_keyboard(true),
        Device::Pointer => seat.mixed_gesture(home, false),
        Device::Touch => seat.mixed_gesture(home, true),
    }
    seat.wait_ime_disabled();
    println!("PASS mixed-seat IME revoked");
    let retry = seat.wait(
        "keymap retry pane after mixed-seat gesture",
        keymap_retry_button,
    );
    // A second keyboard is ambiguous and must be removed first; gesture-only
    // devices stay attached throughout primary-seat recovery.
    if matches!(device, Device::Keyboard) {
        seat.second_keyboard(false);
    }
    seat.click(retry);
    let home = seat.wait("browser field restored after Retry", |frame| {
        frame.marker([255, 0, 255])
    });
    seat.wait_text_cursor(home);
    seat.click(home);
    let restored = seat.await_new_ime_spec(current.generation);
    seat.capture("before-recovered-commit");
    seat.compose(restored.generation, ImeInput::Commit("再開".into()));
    seat.caret_change_after("fresh WebKit commit after primary-seat recovery", &restored);
    seat.capture("after-recovered-commit");
    seat.copy("再開");
    session.quit();
}

#[test]
#[ignore = "isolated Wayland primary pointer unplug with an active keyboard IME"]
fn primary_pointer_unplug_preserves_keyboard_input() {
    hotplug(true);
}
#[test]
#[ignore = "no-unplug control for isolated Wayland primary pointer removal"]
fn keyboard_input_no_unplug_control() {
    hotplug(false);
}
fn hotplug(unplug: bool) {
    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = page::open_form(seat, open_browser(seat, toolbar_y));
    seat.wait_text_cursor(home);
    let field = seat.focused_field_spec(home);
    seat.key(30);
    let current = seat.caret_change(&field);
    if unplug {
        seat.remove_primary_pointer_after_client_release();
    }
    seat.compose(current.generation, ImeInput::Commit("再開".into()));
    seat.caret_change(&current);
    seat.key(48);
    seat.copy("a再開b");
    session.quit();
}

#[test]
#[ignore = "private secondary-pointer interruption of a legitimate pending paste"]
fn foreign_pointer_cancels_pending_standard_paste() {
    use radiance_platform::offscreen::SelectionKind::Standard;
    use std::time::{Duration, Instant};

    let session = Session::start();
    let seat = &session.seat;
    let (_, toolbar_y) = seat.wait("history field", history_field);
    let home = page::open_form(seat, open_browser(seat, toolbar_y));
    seat.wait_text_cursor(home);
    let field = seat.focused_field_spec(home);
    seat.key(30);
    let typed = seat.caret_change(&field);
    seat.key(14);
    let empty = seat.caret_change(&typed);

    seat.seed_held_selection(Standard, "stale synthetic fixture");
    let before = seat.reads();
    seat.shortcut(47);
    seat.wait_reads([before[0] + 1, before[1]]);
    let accepted = Instant::now();
    println!("PASS legitimate primary paste requested one synthetic selection");
    seat.mixed_gesture(home, false);
    seat.wait_ime_disabled();
    let retry = seat.wait(
        "keymap retry pane after mixed-seat interruption",
        keymap_retry_button,
    );
    assert!(
        accepted.elapsed() < Duration::from_secs(3),
        "selection must be revoked before source timeout"
    );
    seat.release_held_selection();
    assert_eq!(seat.reads(), [before[0] + 1, before[1]]);
    println!("PASS mixed-seat gesture revoked before held source completed");

    seat.click(retry);
    let home = seat.wait("browser field restored after Retry", |frame| {
        frame.marker([255, 0, 255])
    });
    seat.wait_text_cursor(home);
    seat.click(home);
    let restored = seat.await_new_ime_spec(empty.generation);
    seat.compose(restored.generation, ImeInput::Commit("再開".into()));
    let fresh = seat.caret_change(&restored);
    seat.copy("再開");
    assert_eq!(seat.reads(), [before[0] + 1, before[1]]);
    println!("PASS recovered field contains only the new composition");

    // Demonstrate that cancellation did not permanently disable real paste.
    seat.seed_selection(Standard, "fresh synthetic fixture");
    let current = seat.latest_field(fresh);
    let fresh_before = seat.reads();
    seat.shortcut(47);
    seat.wait_reads([fresh_before[0] + 1, fresh_before[1]]);
    seat.caret_change(&current);
    seat.copy("fresh synthetic fixture");
    session.quit();
}
