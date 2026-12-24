use super::*;
#[test]
fn defaults_and_disabled_actions_round_trip() {
    let defaults = ShortcutSet::default();
    assert!(defaults.is_default());
    assert_eq!(
        ShortcutSet::from_draft(defaults.draft()),
        Some(defaults.clone())
    );
    assert_eq!(
        defaults.action_for(true, false, true, "tab"),
        Some(ShortcutAction::PreviousTab)
    );
    assert_eq!(
        defaults.action_for(false, false, false, "f11"),
        Some(ShortcutAction::Expand)
    );
    let mut draft = defaults.draft();
    draft[ShortcutAction::NewTab.index()].clear();
    draft[ShortcutAction::Reload.index()] = " shift+ctrl + j, f6 ".into();
    let set = ShortcutSet::from_draft(&draft).unwrap();
    assert_eq!(set.binding(ShortcutAction::Reload), "Ctrl+Shift+J, F6");
    assert_eq!(set.action_for(true, false, false, "t"), None);
    assert_eq!(ShortcutSet::from_draft(set.draft()), Some(set));
}
#[test]
fn rejects_duplicate_reserved_and_malformed_bindings() {
    let defaults = ShortcutSet::default();
    for invalid in [
        "Ctrl+w",
        "Ctrl+Q",
        "Ctrl+C",
        "Ctrl+Shift+U",
        "Shift+F10",
        "Alt+F4",
        "Ctrl+Alt+T",
        "a",
        "Shift+Tab",
        "Ctrl+Ctrl+T",
        "Ctrl+T,",
        "Ctrl+T, Ctrl+T",
        "F1, F2, F3",
        "F1\nF2",
        "F01",
        "Ctrl+T|F2",
    ] {
        let mut draft = defaults.draft();
        draft[ShortcutAction::NewTab.index()] = invalid.into();
        assert!(ShortcutSet::from_draft(&draft).is_none(), "{invalid}");
    }
    assert!(ShortcutSet::from_draft(["Ctrl+T"]).is_none());
    assert!(defaults.action_for(true, true, false, "t").is_none());
    assert!(defaults.action_for(true, false, true, "t").is_none());
}

#[test]
fn bounded_fields_require_an_entry_for_every_action() {
    let count = ShortcutAction::ALL.len();
    let disabled = ShortcutSet::from_draft(std::iter::repeat_n("", count)).unwrap();
    assert!(!disabled.is_default());
    assert_eq!(disabled.action_for(false, false, false, "F5"), None);
    assert!(ShortcutSet::from_draft(std::iter::repeat_n("", count - 1)).is_none());
    assert!(ShortcutSet::from_draft(std::iter::repeat("")).is_none());
    let mut draft = disabled.draft();
    draft[0] = format!("{}F1", " ".repeat(96));
    assert!(ShortcutSet::from_draft(&draft).is_none());
}

#[test]
fn every_action_has_a_distinct_stable_position() {
    for (index, action) in ShortcutAction::ALL.into_iter().enumerate() {
        assert_eq!(action.index(), index);
    }
}
