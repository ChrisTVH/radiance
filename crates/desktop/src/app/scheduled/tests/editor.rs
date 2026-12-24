use super::*;
use crate::app::schedule_time::ClockFormat;

#[test]
fn reopening_the_queue_ignores_an_older_clock_label_batch() {
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.open_scheduled();
    let stale = app.schedule_label_generation;
    let _ = app.update(Message::CloseScheduled);
    let _ = app.open_scheduled();
    let current = app.schedule_label_generation;
    let _ = app.update(Message::ScheduleLabels(
        current,
        vec![(42, "current".into())],
    ));
    let _ = app.update(Message::ScheduleLabels(stale, vec![(42, "stale".into())]));
    assert_eq!(app.schedule_labels[&42], "current");
}

#[test]
fn floating_editor_does_not_change_the_draft_before_apply() {
    let mut app = App::with_profile(Engine::Real, None);
    app.draft = Some(Draft {
        url: "https://example.test/download.zip".into(),
        schedule_available: true,
        ..Draft::default()
    });
    let _ = app.update(Message::ToggleSchedule);
    assert!(app.schedule_editor.is_some());
    assert!(app.draft.as_ref().unwrap().schedule.is_none());
    let _ = app.update(Message::CloseAdd);
    assert!(app.schedule_editor.is_none());
    let draft = app.draft.as_ref().unwrap();
    assert_eq!(draft.url, "https://example.test/download.zip");
    assert!(draft.schedule.is_none());

    let _ = app.update(Message::ToggleSchedule);
    let _ = app.update(Message::ApplyScheduleTime);
    assert!(app.schedule_editor.is_none());
    let original = app.draft.as_ref().unwrap().schedule.clone().unwrap();
    let _ = app.update(Message::EditScheduleTime);
    let _ = app.update(Message::ScheduleClock("09:".into()));
    assert!(!app.schedule_editor.as_ref().unwrap().valid_fields());
    let _ = app.update(Message::ApplyScheduleTime);
    assert!(app.schedule_editor_invalid);
    assert_eq!(
        app.draft.as_ref().unwrap().schedule.as_ref(),
        Some(&original)
    );
    let _ = app.update(Message::ScheduleMonth(1));
    assert_ne!(
        app.schedule_editor.as_ref().unwrap().month(),
        original.month()
    );
    let _ = app.update(Message::CancelScheduleTime);
    assert_eq!(
        app.draft.as_ref().unwrap().schedule.as_ref(),
        Some(&original)
    );
    assert!(app.schedule_queue.is_empty());
}

#[test]
fn general_clock_override_applies_when_opening_the_schedule_editor() {
    let mut app = App::with_profile(Engine::Real, None);
    for (format, uses_twelve) in [(ClockFormat::H12, true), (ClockFormat::H24, false)] {
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsClockFormat(format));
        let _ = app.update(Message::CloseAdd);
        app.draft = Some(Draft {
            schedule_available: true,
            ..Draft::default()
        });
        let _ = app.update(Message::ToggleSchedule);
        assert_eq!(
            app.schedule_editor.as_ref().unwrap().is_12_hour(),
            uses_twelve
        );
        let _ = app.update(Message::CancelScheduleTime);
        let _ = app.update(Message::CloseAdd);
    }
}
