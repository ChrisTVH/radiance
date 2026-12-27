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

#[test]
fn page_zoom_defaults_and_legacy_maps_preserve_custom_bindings() {
    let default = ShortcutSet::default();
    assert_eq!(
        default.action_for(true, false, false, "+"),
        Some(ShortcutAction::ZoomIn)
    );
    assert_eq!(
        default.action_for(true, false, false, "="),
        Some(ShortcutAction::ZoomIn)
    );
    assert_eq!(
        default.action_for(true, false, false, "-"),
        Some(ShortcutAction::ZoomOut)
    );
    assert_eq!(
        default.action_for(true, false, false, "0"),
        Some(ShortcutAction::ZoomReset)
    );
    let mut fields = default.draft();
    fields[ShortcutAction::NewTab.index()] = "Ctrl+0".into();
    fields.truncate(ShortcutAction::ZoomIn.index());
    let restored = ShortcutSet::from_stored(&fields.join("|")).unwrap();
    assert_eq!(restored.binding(ShortcutAction::NewTab), "Ctrl+0");
    assert!(restored.binding(ShortcutAction::ZoomReset).is_empty());
    assert_eq!(
        restored.binding(ShortcutAction::ZoomIn),
        default.binding(ShortcutAction::ZoomIn)
    );
    assert_eq!(
        ShortcutSet::from_stored(&restored.draft().join("|")),
        Some(restored)
    );

    let mut custom = default.draft();
    custom[ShortcutAction::ZoomIn.index()] = "Ctrl + +".into();
    let set = ShortcutSet::from_draft(&custom).unwrap();
    assert_eq!(set.binding(ShortcutAction::ZoomIn), "Ctrl++");
    for malformed in ["Ctrl+", "Ctrl+++", "Ctrl++T", "+", "Ctrl++, Ctrl++"] {
        custom[ShortcutAction::ZoomIn.index()] = malformed.into();
        assert!(ShortcutSet::from_draft(&custom).is_none(), "{malformed}");
    }
}

#[test]
fn stable_ids_and_sparse_defaults_are_independent_of_order() {
    let mut ids = std::collections::BTreeSet::new();
    for action in ShortcutAction::ALL {
        assert!(ids.insert(action.id()));
        assert_eq!(ShortcutAction::from_id(action.id()), Some(action));
    }
    let stored = ShortcutOverrides::parse(
        "radiance-browser-shortcuts:1\nnew-tab=Ctrl+0\nclose-tab=\nfuture-action=Future+Key\n",
    )
    .unwrap();
    let active = stored.resolve().unwrap();
    assert_eq!(active.binding(ShortcutAction::NewTab), "Ctrl+0");
    assert_eq!(active.binding(ShortcutAction::CloseTab), "");
    // The newer default is inhibited, not intentionally disabled.
    assert_eq!(active.binding(ShortcutAction::ZoomReset), "");
    let mut draft = active.draft();
    draft[ShortcutAction::NewTab.index()] = "Ctrl+T".into();
    let updated = stored
        .edited(&ShortcutSet::from_draft(draft).unwrap(), false, &[])
        .unwrap();
    assert_eq!(
        updated
            .resolve()
            .unwrap()
            .binding(ShortcutAction::ZoomReset),
        "Ctrl+0"
    );
    assert_eq!(
        updated.resolve().unwrap().binding(ShortcutAction::CloseTab),
        ""
    );
    assert!(!updated.render().contains("zoom-reset"));
    let reset = updated.edited(&ShortcutSet::default(), true, &[]).unwrap();
    assert_eq!(reset.resolve().unwrap(), ShortcutSet::default());
    assert_eq!(
        reset.render(),
        "radiance-browser-shortcuts:1\nfuture-action=Future+Key\n"
    );
    assert_eq!(ShortcutOverrides::parse(&reset.render()), Some(reset));
}

#[test]
fn sparse_record_rejects_duplicate_conflicting_and_invalid_entries() {
    for raw in [
        "radiance-browser-shortcuts:2\n",
        "radiance-browser-shortcuts:1",
        "radiance-browser-shortcuts:1\nnew-tab=\nnew-tab=Ctrl+T\n",
        "radiance-browser-shortcuts:1\nnew-tab=F6\nreload=F6\n",
        "radiance-browser-shortcuts:1\nnew-tab=Ctrl+Q\n",
        "radiance-browser-shortcuts:1\n../future-action=F6\n",
    ] {
        assert!(ShortcutOverrides::parse(raw).is_none(), "{raw}");
    }
    let too_many = (0..129).fold("radiance-browser-shortcuts:1\n".to_owned(), |mut s, n| {
        use std::fmt::Write;
        writeln!(s, "future-{n}=F6").unwrap();
        s
    });
    assert!(ShortcutOverrides::parse(&too_many).is_none());
}

#[test]
fn an_edit_cannot_take_a_recognized_chord_owned_by_a_future_action() {
    let stored =
        ShortcutOverrides::parse("radiance-browser-shortcuts:1\nfuture-action=Future+Key, F6\n")
            .unwrap();
    let mut draft = stored.resolve().unwrap().draft();
    draft[ShortcutAction::Reload.index()] = "F6".into();
    assert!(
        stored
            .edited(&ShortcutSet::from_draft(draft).unwrap(), false, &[])
            .is_none()
    );
}

#[test]
fn deliberate_clear_of_an_already_suppressed_default_remains_disabled() {
    let override_map =
        ShortcutOverrides::parse("radiance-browser-shortcuts:1\nnew-tab=Ctrl+0\n").unwrap();
    let active = override_map.resolve().unwrap();
    assert_eq!(active.binding(ShortcutAction::ZoomReset), "");
    let explicit = override_map
        .edited(&active, false, &[ShortcutAction::ZoomReset])
        .unwrap();
    assert!(explicit.render().contains("zoom-reset=\n"));
    let mut draft = active.draft();
    draft[ShortcutAction::NewTab.index()] = "Ctrl+T".into();
    let updated = explicit
        .edited(&ShortcutSet::from_draft(draft).unwrap(), false, &[])
        .unwrap();
    // Releasing a conflicting chord no longer re-enables a deliberately
    // disabled action.
    assert_eq!(
        updated
            .resolve()
            .unwrap()
            .binding(ShortcutAction::ZoomReset),
        ""
    );
}
