use super::*;

#[test]
fn turns_once_and_handles_delayed_ticks_and_new_activity() {
    let mut activity = Activity::default();
    let now = Instant::now();
    assert!(!activity.advance(false, true, now));
    assert!(activity.advance(true, true, now));
    assert_eq!(activity.frame, Some(0));
    assert_eq!(activity.started, Some(now));
    assert!(activity.advance(true, true, now + TURN_STEP * 6));
    assert_eq!(activity.frame, Some(6));
    assert!(activity.advance(true, true, now + TURN_STEP * 18));
    assert_eq!(activity.frame, Some(0));
    assert_eq!(activity.started, None);
    assert!(!activity.advance(true, true, now + TURN_STEP * 22));
    assert!(activity.advance(false, true, now + TURN_STEP * 23));
    assert!(activity.advance(true, true, now + TURN_STEP * 24));
    assert!(activity.advance(false, true, now + TURN_STEP * 25));
    assert_eq!(activity.frame, None);
    assert_eq!(activity.started, None);
}

#[test]
fn does_not_replay_a_turn_when_the_panel_connects_or_disconnects() {
    let mut activity = Activity::default();
    let now = Instant::now();
    assert!(activity.advance(true, false, now));
    assert!(!activity.advance(true, true, now + TURN_STEP));
    assert_eq!(activity.started, None);
    activity.advance(false, true, now + TURN_STEP * 2);
    activity.advance(true, true, now + TURN_STEP * 3);
    assert!(activity.advance(true, true, now + TURN_STEP * 4));
    assert!(activity.advance(true, false, now + TURN_STEP * 5));
    assert_eq!(activity.frame, Some(0));
    assert_eq!(activity.started, None);
}

#[test]
fn login_waits_for_the_tray_and_opens_on_activation() {
    let mut app = App::with_profile(Engine::Real, None);
    assert!(!app.preferences.minimize_to_tray);
    let _ = app.initial_window(true);
    assert!(app.tray.window.is_none());
    assert!(app.notifications.observed.is_empty());
    app.notify_background(Completed);
    assert_eq!(app.notifications.observed, [Completed]);
    let _ = app.tray_event(Event::Available(true));
    assert_eq!(app.tray.pending.count([true; 5]), 1);
    assert!(!app.tray.waiting_for_startup_tray);
    assert!(app.tray.window.is_none());
    let _ = app.tray_startup_timeout();
    assert!(app.tray.window.is_none());
    let _ = app.tray_event(Event::Activate);
    let opened = app.tray.window.unwrap();
    let _ = app.tray_window_event(opened, window::Event::Focused);
    assert_eq!(app.tray.pending.count([true; 5]), 0);
    app.notify_background(Completed);
    assert_eq!(app.notifications.observed, [Completed]);
}

#[test]
fn login_without_a_tray_falls_back_to_a_window_and_never_hides_it_late() {
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.initial_window(true);
    let _ = app.tray_startup_timeout();
    assert!(!app.tray.waiting_for_startup_tray);
    let opened = app.tray.window.unwrap();
    let _ = app.tray_event(Event::Available(true));
    let _ = app.tray_startup_timeout();
    assert_eq!(app.tray.window, Some(opened));
}

#[test]
fn tray_loss_restores_the_window_after_background_login() {
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.initial_window(true);
    let _ = app.tray_event(Event::Available(true));
    assert!(app.tray.window.is_none());
    let _ = app.tray_event(Event::Available(false));
    assert!(app.tray.window.is_some());
}

#[test]
fn tray_stores_os_geometry_when_accessibility_scale_is_active() {
    let mut app = App::with_profile(Engine::Real, None);
    let id = window::Id::unique();
    app.tray.window = Some(id);
    app.preferences.text_size = crate::graphics::TextSize::P200;
    let _ = app.tray_window_event(id, window::Event::Moved(Point::new(50.0, 25.0)));
    let _ = app.tray_window_event(id, window::Event::Resized(Size::new(330.0, 220.0)));
    assert_eq!(app.tray.position, Some(Point::new(100.0, 50.0)));
    assert_eq!(app.tray.size, Some(Size::new(660.0, 440.0)));
}

#[test]
fn chooses_the_pending_notice_that_most_needs_attention() {
    let empty = PendingNotices::default();
    let all = PendingNotices([1; 5]);
    assert_eq!(empty.urgent([true; 5]), None);
    assert_eq!(all.urgent([true; 5]), Some(ActionRequired));
    assert_eq!(
        all.urgent([true, true, true, false, true]),
        Some(NetworkFailed)
    );
    assert_eq!(
        all.urgent([true, false, true, false, true]),
        Some(Restarted)
    );
    assert_eq!(
        all.urgent([true, false, false, false, true]),
        Some(Completed)
    );
    assert_eq!(
        all.urgent([false, false, false, false, true]),
        Some(Started)
    );
}

#[test]
fn counts_repeated_notices_and_clears_when_window_regains_focus() {
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::NotificationFocus(false));
    app.notify_background(Completed);
    app.notify_background(Completed);
    app.notify_background(ActionRequired);
    assert_eq!(app.tray.pending.count([true; 5]), 3);
    assert_eq!(app.tray.pending.count([true, true, true, false, true]), 2);
    assert_eq!(app.tray.pending.urgent([true; 5]), Some(ActionRequired));
    let _ = app.update(Message::NotificationFocus(true));
    app.notify_background(Completed);
    assert_eq!(app.tray.pending.count([true; 5]), 0);
    assert!(!app.tray.pending.clear());
}

#[test]
fn ignores_focus_changes_from_a_retired_window() {
    let mut app = App::with_profile(Engine::Real, None);
    let current = window::Id::unique();
    let retired = window::Id::unique();
    app.tray.window = Some(current);
    let _ = app.tray_window_event(retired, window::Event::Unfocused);
    app.notify_background(Completed);
    assert_eq!(app.tray.pending.count([true; 5]), 0);

    let _ = app.tray_window_event(current, window::Event::Unfocused);
    app.notify_background(Completed);
    let _ = app.tray_window_event(retired, window::Event::Focused);
    assert_eq!(app.tray.pending.count([true; 5]), 1);

    let _ = app.tray_window_event(current, window::Event::Focused);
    assert_eq!(app.tray.pending.count([true; 5]), 0);
}

#[test]
fn does_not_wrap_an_extremely_large_count() {
    let mut notices = PendingNotices([u16::MAX, 2, 0, 0, 0]);
    assert!(!notices.add(Completed));
    assert_eq!(notices.count([true; 5]), u16::MAX);
    assert_eq!(notices.count([false, true, true, true, true]), 2);
}
