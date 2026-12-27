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
fn zoom_shortcuts_target_only_the_current_live_page() {
    let mut state = State::default();
    let mut s = snapshot();
    let p = ProfileCatalog::default();
    assert!(state.shortcut(ShortcutAction::ZoomIn, &s, &p).0.is_none());
    s.active = Some(2);
    s.tabs[1].has_page = true;
    assert!(matches!(
        state.shortcut(ShortcutAction::ZoomIn, &s, &p).0,
        Some(Effect::Action(ChromeAction::ZoomIn(2)))
    ));
    assert!(matches!(
        state.shortcut(ShortcutAction::ZoomOut, &s, &p).0,
        Some(Effect::Action(ChromeAction::ZoomOut(2)))
    ));
    assert!(matches!(
        state.shortcut(ShortcutAction::ZoomReset, &s, &p).0,
        Some(Effect::Action(ChromeAction::ZoomReset(2)))
    ));
    let _ = state.update(Event::Menu(state::Menu::Profiles), &s, &p, None);
    assert!(state.shortcut(ShortcutAction::ZoomIn, &s, &p).0.is_none());
    let _ = state.update(Event::Dismiss, &s, &p, None);
    s.tabs[1].has_page = false;
    s.tabs[1].restorable = true;
    assert!(state.shortcut(ShortcutAction::ZoomIn, &s, &p).0.is_none());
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
fn chrome_operations_follow_visibility_and_keyboard_targets_are_local() {
    use iced::{
        Font, Pixels, Rectangle, Size,
        advanced::{
            Layout, Shell,
            clipboard::Null,
            layout::Limits,
            mouse::Cursor,
            renderer::Headless,
            widget::{
                Id, Operation, Tree,
                operation::{Focusable, TextInput},
            },
        },
        futures::FutureExt,
        keyboard::{
            Event::KeyPressed,
            Key, Location, Modifiers,
            key::{Named, Physical},
        },
    };

    #[derive(Default)]
    struct Scan {
        focus: Option<Id>,
        focusables: Vec<Id>,
        nodes: Vec<Semantic>,
        field_text: Vec<String>,
    }

    impl Operation for Scan {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, widget: &mut dyn Focusable) {
            if let Some(id) = id {
                self.focusables.push(id.clone());
                if self.focus.as_ref() == Some(id) {
                    widget.focus();
                }
            }
        }

        fn text_input(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn TextInput) {
            self.field_text.push(state.text().to_owned());
        }

        fn custom(&mut self, _: Option<&Id>, _: Rectangle, value: &mut dyn std::any::Any) {
            if let Some(semantic) = value.downcast_ref::<Semantic>() {
                self.nodes.push(semantic.clone());
            }
        }
    }

    let renderer = <iced::Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let snapshot = snapshot();
    let profiles = ProfileCatalog::default();
    let mut state = State::default();
    let shortcuts = ShortcutSet::default();
    let _ = state.update(
        Event::Edit(1, "synthetic private draft".into()),
        &snapshot,
        &profiles,
        None,
    );
    let v = View {
        snapshot: &snapshot,
        profiles: &profiles,
        language: &Language::English,
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        expanded: false,
        native_mode: false,
        native_available: true,
        regular: true,
        blocked: false,
        ready: true,
        catalog_available: true,
        notice: None,
        shortcuts: &shortcuts,
        units: ByteUnits::Iec,
        history_search: None,
    };
    let size = Size::new(950., 650.);
    let limits = Limits::new(size, size);
    {
        let mut element = view(&state, v, None, std::convert::identity);
        let mut tree = Tree::new(element.as_widget());
        let layout = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let mut scan = Scan {
            focus: Some(Id::from(strip::tab_id(1))),
            ..Scan::default()
        };
        element
            .as_widget_mut()
            .operate(&mut tree, Layout::new(&layout), &renderer, &mut scan);
        let list = scan.nodes.iter().find(|s| s.role == Role::TabList).unwrap();
        let tabs: Vec<_> = scan.nodes.iter().filter(|s| s.role == Role::Tab).collect();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].parent.as_ref(), Some(&list.id));
        assert_eq!(tabs[0].selected, Some(true));
        assert_eq!(tabs[1].selected, Some(false));
        assert!(scan.nodes.iter().all(|s| s.role != Role::Region));
        assert!(scan.nodes.iter().all(|s| !s.name.contains("private draft")));
        let mut events = vec![];
        let mut clipboard = Null;
        for (key, modifiers) in [
            (Named::ArrowRight, Modifiers::empty()),
            (Named::F10, Modifiers::SHIFT),
        ] {
            let event = iced::Event::Keyboard(KeyPressed {
                key: Key::Named(key),
                modified_key: Key::Named(key),
                physical_key: Physical::Unidentified(iced::keyboard::key::NativeCode::Unidentified),
                location: Location::Standard,
                text: None,
                modifiers,
                repeat: false,
                wayland_keyboard: None,
            });
            let mut shell = Shell::new(&mut events);
            element.as_widget_mut().update(
                &mut tree,
                &event,
                Layout::new(&layout),
                Cursor::Unavailable,
                &renderer,
                &mut clipboard,
                &mut shell,
                &layout.bounds(),
            );
            assert!(shell.is_event_captured());
        }
        assert!(matches!(
            events.as_slice(),
            [
                Event::FocusTab(2),
                Event::KeyboardMenu(state::Menu::Tab(1), _, true)
            ]
        ));
    }
    // While authenticated pins are pending, display the usual empty tab
    // and its address field, without exporting synthetic tab authority.
    let pending = ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        tabs: Vec::new(),
        active: None,
    };
    for regular in [false, true] {
        let pending_view = View {
            snapshot: &pending,
            regular,
            ready: false,
            ..v
        };
        let mut element = view(&state, pending_view, None, std::convert::identity);
        let mut tree = Tree::new(element.as_widget());
        let layout = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let mut scan = Scan::default();
        element
            .as_widget_mut()
            .operate(&mut tree, Layout::new(&layout), &renderer, &mut scan);
        let tabs: Vec<_> = scan.nodes.iter().filter(|s| s.role == Role::Tab).collect();
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].selected, Some(true));
        assert!(tabs[0].disabled);
        assert_eq!(tabs[0].id, Id::new("radiance-browser-pending-tab"));
        let address = scan
            .nodes
            .iter()
            .find(|s| s.id == Id::new("radiance-browser-pending-address"))
            .unwrap();
        assert!(address.disabled);
        assert!(scan.field_text.is_empty());
        assert!(!scan.focusables.contains(&address.id));
        assert!(!scan.focusables.contains(&tabs[0].id));
        assert!(pending.tabs.is_empty() && pending.active.is_none());
    }
    let inspect = |state: &State, v| {
        let mut element = view(
            state,
            v,
            Some(Space::new().width(Length::Fill).height(Length::Fill).into()),
            std::convert::identity,
        );
        let mut tree = Tree::new(element.as_widget());
        let layout = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let mut scan = Scan::default();
        element
            .as_widget_mut()
            .operate(&mut tree, Layout::new(&layout), &renderer, &mut scan);
        scan
    };
    let scan = inspect(&state, v);
    let region = scan.nodes.iter().find(|s| s.role == Role::Region).unwrap();
    assert!(
        !scan.focusables.contains(&region.id),
        "no native focus in an empty region"
    );
    let _ = state.update(
        Event::KeyboardMenu(state::Menu::Tab(1), 18., true),
        &snapshot,
        &profiles,
        None,
    );
    let scan = inspect(&state, v);
    assert!(
        scan.nodes
            .iter()
            .all(|s| matches!(s.role, Role::Menu | Role::MenuItem))
    );
    assert!(scan.nodes.iter().any(|s| s.role == Role::Menu));
    assert_eq!(scan.field_text, [""]);
    let _ = state.update(Event::Dismiss, &snapshot, &profiles, None);
    let scan = inspect(&state, View { blocked: true, ..v });
    assert!(scan.nodes.is_empty() && scan.focusables.is_empty());
    assert_eq!(scan.field_text, [""]);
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
