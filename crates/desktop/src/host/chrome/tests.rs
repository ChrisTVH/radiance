use super::*;
use radiance_browser::ProfileMode;
fn tab(id: u64) -> ChromeTab {
    ChromeTab {
        id,
        profile_id: None,
        mode: ProfileMode::Ephemeral,
        pin_id: None,
        dormant: false,
        title: String::new(),
        uri: String::new(),
        icon: None,
        loading: false,
        has_page: false,
        restorable: false,
        can_back: false,
        can_forward: false,
        can_pin: false,
        can_hibernate: false,
    }
}
fn snapshot() -> ChromeSnapshot {
    ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        tabs: vec![tab(1), tab(2)],
        active: Some(1),
    }
}
#[test]
fn local_drafts_belong_to_ids_until_explicit_submission() {
    let mut state = State::default();
    let mut s = snapshot();
    let p = ProfileCatalog::default();
    let _ = state.update(Event::Edit(1, "foo".into()), &s, &p, None);
    s.active = Some(2);
    s.tabs[0].uri = "https://other.example/".into();
    state.sync(&s);
    let _ = state.update(Event::Edit(2, "bar".into()), &s, &p, None);
    assert_eq!(state.draft(&s.tabs[0]), "foo");
    assert_eq!(state.draft(&s.tabs[1]), "bar");
    assert!(state.update(Event::Submit(1), &s, &p, None).0.is_none());
    let effect = state.update(Event::Submit(2), &s, &p, None).0;
    assert!(
        matches!(effect,Some(Effect::Action(ChromeAction::Navigate{id:2,text})) if text=="bar")
    );
    assert_eq!(
        state.draft(&s.tabs[1]),
        "bar",
        "rejection must leave submitted text intact"
    );
    s.tabs[1].uri = "https://bar.example/".into();
    s.tabs[1].has_page = true;
    state.sync(&s);
    assert_eq!(state.draft(&s.tabs[1]), "https://bar.example/");
}
#[test]
fn cold_unpin_retains_address_locally_during_native_promotion() {
    let mut state = State::default();
    let mut s = snapshot();
    s.tabs[0].uri = "https://example.test/".into();
    state.sync(&s);
    s.tabs[0].uri.clear();
    state.sync(&s);
    assert_eq!(state.draft(&s.tabs[0]), "https://example.test/");
    s.tabs[0].has_page = true;
    s.tabs[0].uri = "https://new.example/".into();
    state.sync(&s);
    assert_eq!(state.draft(&s.tabs[0]), "https://new.example/");
}
#[test]
fn shortcuts_wrap_but_never_navigate_under_a_menu_or_create_a_session_on_focus() {
    let mut state = State::default();
    let s = snapshot();
    let p = ProfileCatalog::default();
    assert!(matches!(
        state.shortcut(ShortcutAction::PreviousTab, &s, &p).0,
        Some(Effect::Action(ChromeAction::Select(2)))
    ));
    assert!(
        state
            .shortcut(ShortcutAction::FocusAddress, &s, &p)
            .0
            .is_none()
    );
    assert!(state.shortcut(ShortcutAction::Back, &s, &p).0.is_none());
    let _ = state.update(Event::Menu(state::Menu::Profiles), &s, &p, None);
    assert!(state.menu_open());
    assert!(state.shortcut(ShortcutAction::CloseTab, &s, &p).0.is_none());
    let _ = state.update(Event::Dismiss, &s, &p, None);
    assert!(!state.menu_open());
}
#[test]
fn retired_hover_and_closed_tab_ids_cannot_reopen_a_card() {
    let mut state = State::default();
    let mut s = snapshot();
    let p = ProfileCatalog::default();
    let _ = state.update(Event::Enter(1), &s, &p, None);
    let _ = state.update(Event::Leave(1), &s, &p, None);
    let _ = state.update(Event::Hover(1, 1), &s, &p, None);
    assert!(state.hovered.is_none());
    let _ = state.update(Event::Menu(state::Menu::Tab(2)), &s, &p, None);
    s.tabs.pop();
    state.sync(&s);
    assert!(!state.menu_open());
}
#[test]
fn field_and_page_slot_fit_regular_and_double_scale_logical_panes() {
    use iced::{
        Font, Pixels, Rectangle, Size,
        advanced::{
            Layout,
            layout::Limits,
            renderer::Headless,
            widget::{Id, Operation, Tree, operation::TextInput},
        },
        futures::FutureExt,
    };
    #[derive(Default)]
    struct Fields(Vec<Rectangle>, Option<Rectangle>);
    impl Operation for Fields {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn text_input(&mut self, _: Option<&Id>, r: Rectangle, _: &mut dyn TextInput) {
            self.0.push(r);
        }
        fn container(&mut self, id: Option<&Id>, r: Rectangle) {
            if id == Some(&Id::new(scope::PAGE)) {
                self.1 = Some(r);
            }
        }
    }
    let r = <iced::Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let s = snapshot();
    let p = ProfileCatalog::default();
    let state = State::default();
    let shortcuts = ShortcutSet::default();
    let v = View {
        snapshot: &s,
        profiles: &p,
        language: &Language::English,
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        expanded: false,
        native_mode: false,
        native_available: true,
        regular: false,
        blocked: false,
        ready: false,
        catalog_available: true,
        notice: None,
        shortcuts: &shortcuts,
        units: ByteUnits::Iec,
        history_search: None,
    };
    for (width, height, history, expanded) in [
        (904., 1045., Some((800, false)), false),
        (1920., 1045., Some((800, false)), true),
        (1112., 715., Some((529, true)), true),
        (720., 680., None, false),
        (320., 335., None, false),
        (235., 210., None, false),
    ] {
        let v = View {
            regular: width >= 640.,
            history_search: history,
            expanded,
            ..v
        };
        for native in [false, true] {
            let mut e = view(
                &state,
                v,
                native.then(|| Space::new().width(Length::Fill).height(Length::Fill).into()),
                std::convert::identity,
            );
            let mut tree = Tree::new(e.as_widget());
            let size = Size::new(width, height);
            let layout = e
                .as_widget_mut()
                .layout(&mut tree, &r, &Limits::new(size, size));
            assert_eq!(layout.bounds().size(), size);
            let mut fields = Fields::default();
            e.as_widget_mut()
                .operate(&mut tree, Layout::new(&layout), &r, &mut fields);
            assert_eq!(
                fields.0.len(),
                1,
                "one editable address or Home, not duplicated"
            );
            let f = fields.0[0];
            assert!(
                f.width > 35. && f.x >= 0. && f.x + f.width <= width + 1.,
                "{f:?}"
            );
            assert!(f.y >= 0. && f.y + f.height <= height + 1., "{f:?}");
            if native {
                let page = fields.1.expect("native page slot");
                let (left, top, right, bottom) = if v.regular {
                    (49., 167., 45., 39.)
                } else {
                    (20., 115., 16., 13.)
                };
                assert_eq!(
                    page,
                    Rectangle {
                        x: left,
                        y: top,
                        width: width - left - right,
                        height: height - top - bottom
                    }
                );
                assert_eq!(page.size(), page_size(size, true));
                assert_eq!(f.height, 34.);
            } else {
                let compact = if expanded {
                    !v.regular
                } else {
                    history.map_or(!v.regular, |(_, compact)| compact)
                };
                assert_eq!(f.height, if compact { 28. } else { 38. });
                if let Some((expected_width, _)) = history {
                    assert!(fields.1.is_none());
                    assert_eq!(f.width, expected_width as f32);
                    assert_eq!(f.x + f.width / 2., width / 2. + 2.);
                }
            }
        }
    }
}

#[test]
fn measured_search_uses_logical_pixels_and_survives_hidden_history() {
    let mut state = State::default();
    state.measure_history_search(Some((1058, true)), 2.);
    assert_eq!(state.history_search(), Some((529, true)));
    state.measure_history_search(None, 1.);
    assert_eq!(state.history_search(), Some((529, true)));
    state.reset();
    assert_eq!(state.history_search(), Some((529, true)));
    state.measure_history_search(Some((800, false)), 1.);
    assert_eq!(state.history_search(), Some((800, false)));
}

#[test]
fn keyboard_menus_skip_disabled_entries_and_do_not_bypass_catalog_lock() {
    let p = ProfileCatalog::default();
    let mut state = State::default();
    let s = snapshot();
    let _ = state.update(Event::Menu(state::Menu::Profiles), &s, &p, None);
    let _ = state.update(Event::MenuStep(1, false), &s, &p, None);
    assert!(matches!(
        state.update(Event::MenuChoose(false), &s, &p, None).0,
        Some(Effect::ManageProfiles)
    ));
    assert!(!state.menu_open());
}

#[test]
fn genuine_navigation_invalidates_only_the_draft_for_that_document() {
    let mut state = State::default();
    let mut s = snapshot();
    let p = ProfileCatalog::default();
    s.tabs[0].has_page = true;
    s.tabs[0].uri = "https://test.invalid/one".into();
    state.sync(&s);
    let _ = state.update(Event::Edit(1, "unsent query".into()), &s, &p, None);
    s.active = Some(2);
    s.tabs[0].title = "metadata only".into();
    state.sync(&s);
    let _ = state.update(Event::Edit(2, "keep mine".into()), &s, &p, None);
    assert_eq!(state.draft(&s.tabs[0]), "unsent query");
    s.tabs[0].uri = "https://test.invalid/two".into();
    state.sync(&s);
    assert_eq!(state.draft(&s.tabs[0]), "https://test.invalid/two");
    assert_eq!(state.draft(&s.tabs[1]), "keep mine");
}
#[test]
fn live_hover_without_child_authority_reports_unavailable_without_sampling() {
    let mut s = snapshot();
    s.tabs[0].has_page = true;
    let mut state = State::default();
    let p = ProfileCatalog::default();
    let _ = state.update(Event::Enter(1), &s, &p, None);
    let _ = state.update(Event::Hover(1, 1), &s, &p, None);
    assert_eq!(state.hovered, Some(1));
    assert_eq!(state.memory, Some(None));
}

#[test]
fn retired_workspace_cannot_publish_hover_or_memory_into_reused_tab_id() {
    let mut state = State::default();
    let s = snapshot();
    let p = ProfileCatalog::default();
    let _ = state.update(Event::Edit(1, "private draft".into()), &s, &p, None);
    let _ = state.update(Event::Enter(1), &s, &p, None); // ticket 1
    state.reset();
    let _ = state.update(Event::Enter(1), &s, &p, None);
    let _ = state.update(Event::Hover(1, 1), &s, &p, None);
    let _ = state.update(Event::Memory(1, None), &s, &p, None);
    assert!(state.hovered.is_none() && state.memory.is_none());
    assert!(state.draft(&s.tabs[0]).is_empty());
}
