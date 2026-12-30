static SPANISH: radiance_desktop::i18n::Language = radiance_desktop::i18n::Language::Spanish;
use super::{
    ConnectionField, Editor, Page,
    layout::{navigation_button, view},
};
use crate::{
    app::Message,
    color,
    graphics::{Backend, TextSize},
    profile::{formats::Category, preferences::Preferences},
    runtime::notifications::NotificationKind,
};
use iced::futures::FutureExt;
use iced::{
    Color, Event, Font, Rectangle, Renderer, Size, Theme,
    advanced::{
        Layout, Renderer as _, Shell, clipboard, layout, mouse,
        renderer::{Headless, Style},
        widget::Tree,
    },
};
use iced::{
    Element, Pixels,
    advanced::widget::{Operation, operation::Focusable},
    keyboard,
};
use radiance_desktop::{i18n::Language, theme::Appearance};
use std::time::Instant;

#[test]
fn compact_interface_keeps_back_and_scale_accessible_at_two_hundred_percent() {
    #[derive(Default)]
    struct FocusSmaller {
        buttons: Vec<Rectangle>,
        options: Option<Rectangle>,
    }

    impl Operation for FocusSmaller {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn focusable(
            &mut self,
            id: Option<&iced::advanced::widget::Id>,
            bounds: Rectangle,
            state: &mut dyn Focusable,
        ) {
            use iced::advanced::widget::Id;
            // Only the four controls outside the backend options viewport.
            // Backend radio controls themselves are now also keyboard targets.
            let fixed = [
                "settings.back",
                "settings.index",
                "settings.text-size.decrease",
            ];
            if id == Some(&Id::new("settings.text-size.decrease")) {
                state.focus();
            }
            if fixed.iter().any(|name| id == Some(&Id::new(name))) {
                self.buttons.push(bounds);
            }
        }

        fn scrollable(
            &mut self,
            _id: Option<&iced::advanced::widget::Id>,
            bounds: Rectangle,
            _content: Rectangle,
            _translation: iced::Vector,
            _state: &mut dyn iced::advanced::widget::operation::Scrollable,
        ) {
            self.options = Some(bounds);
        }
    }

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let enter = keyboard::Key::Named(keyboard::key::Named::Enter);
    let event = Event::Keyboard(keyboard::Event::KeyPressed {
        wayland_keyboard: None,
        key: enter.clone(),
        modified_key: enter,
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    for size in [Size::new(330.0, 220.0), Size::new(555.0, 360.0)] {
        for language in [Language::Spanish, Language::English] {
            let mut editor = Editor::new(
                Preferences {
                    text_size: TextSize::P200,
                    ..Preferences::default()
                },
                Backend::Vulkan,
                Category::Document,
            );
            editor.page = Page::Interface;
            let mut view = view(
                &editor,
                language.catalog(),
                *Appearance::Dark.colors(),
                (&[], false),
            );
            let mut tree = Tree::new(view.as_widget());
            let widget = view.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let mut focus = FocusSmaller::default();
            widget.operate(&mut tree, Layout::new(&node), &renderer, &mut focus);
            assert_eq!(node.size(), size);
            assert_eq!(focus.buttons.len(), 3);
            let options = focus.options.expect("backend options remain scrollable");
            assert!(options.height >= 40.0);
            for bounds in focus.buttons {
                assert!(bounds.width > 0.0 && bounds.height > 0.0);
                assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= size.width);
                assert!(bounds.y >= 0.0 && bounds.y + bounds.height <= options.y);
            }
            let mut messages = Vec::new();
            widget.update(
                &mut tree,
                &event,
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &Rectangle::with_size(size),
            );
            assert!(matches!(
                messages.as_slice(),
                [Message::SettingsTextSize(TextSize::P175)]
            ));
        }
    }
}

#[test]
fn concurrency_headers_center_over_their_controls_at_responsive_widths() {
    use super::connection::connection;
    use crate::{app::App, runtime::worker::Engine};

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");

    for language in [Language::Spanish, Language::English] {
        for width in [540.0, 180.0] {
            let mut app = App::with_profile(Engine::Real, None);
            let _ = app.update(Message::Preferences);
            let _ = app.update(Message::SettingsPage(Page::Connection));
            let previous = app.preferences.max_active_downloads;
            let size = Size::new(width, 900.0);
            let mut element = connection(
                app.settings.as_ref().unwrap(),
                language.catalog(),
                *Appearance::Dark.colors(),
            );
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let layout = Layout::new(&node);
            let groups = layout.children().nth(2).expect("concurrency controls");
            let mut plus = None;
            for (index, group) in groups.children().enumerate() {
                let mut children = group.children();
                let label = children.next().expect("header").bounds();
                let controls = children.next().expect("stepper");
                let bounds = controls.bounds();
                assert!((label.center_x() - bounds.center_x()).abs() < 0.5);
                assert!(label.y + label.height <= bounds.y);
                assert!(group.bounds().x + group.bounds().width <= width + 0.5);
                if index == 0 {
                    plus = Some(controls.children().nth(2).unwrap().bounds().center());
                }
            }
            assert_eq!(groups.children().count(), 3);
            let mut messages = Vec::new();
            for event in [
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ] {
                widget.update(
                    &mut tree,
                    &event,
                    layout,
                    mouse::Cursor::Available(plus.unwrap()),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
            }
            assert!(matches!(
                messages.as_slice(),
                [Message::SettingsConcurrency(super::Concurrency::Global, value)]
                    if *value == previous + 1
            ));
            drop(element);
            for message in messages {
                let _ = app.update(message);
            }
            assert_eq!(app.preferences.max_active_downloads, previous + 1);
        }
    }
}

#[test]
fn connection_drafts_keep_invalid_text_and_apply_independent_valid_values() {
    use crate::{app::App, runtime::worker::Engine};

    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(Page::Connection));
    let _ = app.update(Message::SettingsSpeedLimitEnabled(true));
    assert!(app.preferences.speed_limit_enabled);
    for draft in ["", "0", "1000001", "3.5", " 12", "+12"] {
        let _ = app.update(Message::SettingsConnectionNumber(
            ConnectionField::Speed,
            draft.into(),
        ));
        assert_eq!(app.preferences.speed_limit_kbps, 1_024);
        assert_eq!(
            app.settings.as_ref().unwrap().connection_draft[ConnectionField::Speed as usize],
            draft,
        );
    }
    let _ = app.update(Message::SettingsQuotaEnabled(true));
    let _ = app.update(Message::SettingsConnectionNumber(
        ConnectionField::QuotaAmount,
        "325".into(),
    ));
    let _ = app.update(Message::SettingsConnectionNumber(
        ConnectionField::QuotaHours,
        "8761".into(),
    ));
    let _ = app.update(Message::SettingsQuotaWarning(false));
    assert!(app.preferences.quota_enabled);
    assert_eq!(app.preferences.quota_mb, 325);
    assert_eq!(app.preferences.quota_hours, 5);
    assert!(!app.preferences.quota_warn);
    let _ = app.update(Message::SettingsConnectionNumber(
        ConnectionField::Speed,
        "386".into(),
    ));
    let _ = app.update(Message::SettingsConnectionNumber(
        ConnectionField::QuotaHours,
        "7".into(),
    ));
    assert_eq!(app.preferences.speed_limit_kbps, 386);
    assert_eq!(app.preferences.quota_hours, 7);
}

#[test]
fn notification_navigation_keeps_all_label_lines_inside_the_button() {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    for language in [Language::Spanish, Language::English] {
        let height = |width| {
            let mut button: Element<'_, Message> = navigation_button(
                Page::Notifications,
                true,
                language.catalog(),
                *Appearance::Dark.colors(),
                false,
            )
            .into();
            let mut tree = Tree::new(button.as_widget());
            let node = button.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 250.0)),
            );
            let label = node.children()[0].bounds();
            assert!(label.y + label.height <= node.size().height);
            node.size().height
        };
        assert_eq!(height(230.0), 27.0);
        assert!(height(115.0) > 27.0);
    }
}

#[test]
fn started_notice_is_independent_and_reflected_when_reopening_settings() {
    use crate::{app::App, runtime::worker::Engine};

    let mut app = App::with_profile(Engine::Real, None);
    let initially_enabled = app.preferences.notification_started;
    let original = app.preferences.notifications;
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(Page::Notifications));
    let _ = app.update(Message::SettingsNotification(
        NotificationKind::Started,
        !initially_enabled,
    ));
    assert_eq!(app.preferences.notifications, original);
    assert_eq!(app.preferences.notification_started, !initially_enabled);
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::Preferences);
    let editor = app.settings.as_ref().unwrap();
    assert_eq!(editor.values.notification_started, !initially_enabled);
}

#[test]
fn notification_choices_are_independent_and_reflected_when_reopening_settings() {
    use crate::{app::App, runtime::worker::Engine};

    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::SettingsNotification(
        NotificationKind::Completed,
        false,
    ));
    assert_eq!(app.preferences.notifications, [true; 4]);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(Page::Notifications));
    let _ = app.update(Message::SettingsNotification(
        NotificationKind::NetworkFailed,
        false,
    ));
    let _ = app.update(Message::SettingsNotification(
        NotificationKind::ActionRequired,
        false,
    ));
    assert_eq!(app.preferences.notifications, [true, false, true, false]);
    let _ = app.update(Message::CloseAdd);
    let _ = app.update(Message::Preferences);
    let editor = app.settings.as_ref().unwrap();
    assert_eq!(editor.values.notifications, app.preferences.notifications);
    assert_eq!(editor.notification_test_feedback, None);
    let _ = app.update(Message::SettingsPage(Page::Notifications));
    let _ = app.update(Message::SettingsNotification(
        NotificationKind::ActionRequired,
        true,
    ));
    assert_eq!(app.preferences.notifications, [true, false, true, true]);
}

#[test]
fn settings_screen_renders_the_selected_sidebar_at_normal_and_compact_widths() {
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("the software renderer does not require asynchronous initialization");
    for (size, appearance) in [
        (Size::new(1110, 720), Appearance::Dark),
        (Size::new(660, 655), Appearance::Light),
    ] {
        let colors = *appearance.colors();
        let dimensions = Size::new(size.width as f32, size.height as f32);
        let bounds = Rectangle::with_size(dimensions);
        let mut previous_selection = 0;
        for &page in Page::GROUPS.into_iter().flatten() {
            let mut editor = Editor::new(
                Preferences {
                    theme: Some(radiance_desktop::theme::ThemeResource::builtin(appearance).id),
                    ..Preferences::default()
                },
                Backend::OpenGl,
                Category::Document,
            );
            editor.graphics_notice = (page == Page::Performance).then(Instant::now);
            editor.page = page;
            let mut element = view(&editor, SPANISH.catalog(), colors, (&[], false));
            let widget = element.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, dimensions),
            );
            assert_eq!(node.size(), dimensions);
            widget.update(
                &mut tree,
                &Event::Window(iced::window::Event::RedrawRequested(
                    iced::time::Instant::now(),
                )),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut Vec::new()),
                &bounds,
            );
            renderer.reset(bounds);
            widget.draw(
                &tree,
                &mut renderer,
                &Theme::Dark,
                &Style {
                    text_color: color(colors.text),
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &bounds,
            );
            let screenshot = renderer.screenshot(size, 1.0, Color::TRANSPARENT);
            if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                let path = std::path::PathBuf::from(folder)
                    .join(format!("settings-{}-{page:?}.rgba", size.width));
                std::fs::write(path, &screenshot).unwrap();
            }
            let pixel = |x: u32, y: u32| {
                let offset = ((y * size.width + x) * 4) as usize;
                &screenshot[offset..offset + 3]
            };
            assert_eq!(pixel(6, size.height / 2), colors.background);
            assert_eq!(pixel(27, size.height / 2), colors.bar);
            let selected = (65..size.height - 64)
                .find(|y| pixel(58, *y) == colors.selected)
                .expect("selected section is rendered on the left");
            assert!(selected > previous_selection);
            previous_selection = selected;
        }
    }
}

#[test]
fn proxy_address_is_aligned_and_clear_of_the_settings_scrollbar() {
    use iced::advanced::widget::{Id, operation};

    #[derive(Default)]
    struct Fields {
        viewport: Option<(Rectangle, Rectangle)>,
        inputs: Vec<Rectangle>,
    }

    impl Operation for Fields {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn scrollable(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            content: Rectangle,
            _translation: iced::Vector,
            _state: &mut dyn operation::Scrollable,
        ) {
            if id == Some(&Id::new(super::OPTIONS_SCROLL)) {
                self.viewport = Some((bounds, content));
            }
        }

        fn text_input(
            &mut self,
            _id: Option<&Id>,
            bounds: Rectangle,
            _state: &mut dyn operation::TextInput,
        ) {
            self.inputs.push(bounds);
        }
    }

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let mut editor = Editor::new(Preferences::default(), Backend::OpenGl, Category::Document);
    editor.page = Page::Proxy;
    editor.proxy_draft.select(super::ProxyMode::Manual);
    for size in [Size::new(1110.0, 720.0), Size::new(555.0, 360.0)] {
        let mut element = view(
            &editor,
            SPANISH.catalog(),
            *Appearance::Dark.colors(),
            (&[], false),
        );
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        let mut fields = Fields::default();
        widget.operate(&mut tree, Layout::new(&node), &renderer, &mut fields);
        let (viewport, content) = fields.viewport.expect("connection options scroller");
        assert!(content.height > 0.0);
        let [address, port] = fields.inputs.as_slice() else {
            panic!("expected proxy server and port");
        };
        assert_eq!(port.x, address.x, "the port shares the server margin");
        assert!(address.width >= port.width);
        assert!(
            viewport.x + viewport.width - (address.x + address.width) >= 14.0,
            "the input must leave room for the 10 px scrollbar and a gap: {address:?} in {viewport:?}"
        );
    }
}

#[test]
fn proxy_scroll_preserves_cancel_and_reveals_apply_after_credentials() {
    use super::{ProxyMode, proxy::ProxySlot, scroll::RevealForm};
    use iced::advanced::widget::{Id, operation};

    #[derive(Default)]
    struct ProxyPosition {
        offset: Option<f32>,
        viewport: Option<Rectangle>,
        apply: Option<Rectangle>,
    }
    impl Operation for ProxyPosition {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn scrollable(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            _: Rectangle,
            translation: iced::Vector,
            _: &mut dyn operation::Scrollable,
        ) {
            if id == Some(&Id::new(super::OPTIONS_SCROLL)) {
                self.offset = Some(translation.y);
                self.viewport = Some(bounds);
            }
        }
        fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
            if id == Some(&Id::new(super::scroll::PROXY_APPLY)) {
                self.apply = Some(bounds);
            }
        }
    }

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let colors = *Appearance::Dark.colors();
    let catalog = SPANISH.catalog();
    for size in [Size::new(1110.0, 720.0), Size::new(555.0, 360.0)] {
        let limits = layout::Limits::new(Size::ZERO, size);
        let mut editor = Editor::new(Preferences::default(), Backend::OpenGl, Category::Document);
        editor.page = Page::Proxy;
        let mut tree = Tree::new(view(&editor, catalog, colors, (&[], false)).as_widget());
        let mut original_scroll = 0.0;
        for step in 0..5 {
            match step {
                0 => editor.proxy_draft.select(ProxyMode::Manual),
                1 | 3 => assert!(editor.proxy_draft.open_authentication(ProxySlot::Shared)),
                2 => editor.proxy_draft.authentication = None,
                _ => {
                    let (_, fields) = editor.proxy_draft.authentication.as_mut().unwrap();
                    fields.username = "proxy-user".into();
                    fields.password = "fixture-password".into();
                    assert!(editor.proxy_draft.apply_authentication(true));
                }
            }
            let mut element = view(&editor, catalog, colors, (&[], false));
            tree.diff(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &limits);
            let layout = Layout::new(&node);
            if step == 0 || step == 4 {
                let mut reveal = if step == 0 {
                    RevealForm::new(super::PROXY_SECTION)
                } else {
                    RevealForm::apply_button()
                };
                widget.operate(&mut tree, layout, &renderer, &mut reveal);
                if let operation::Outcome::Chain(mut scroll) = reveal.finish() {
                    widget.operate(&mut tree, layout, &renderer, scroll.as_mut());
                }
            }
            let mut position = ProxyPosition::default();
            widget.operate(&mut tree, layout, &renderer, &mut position);
            match step {
                0 => {
                    original_scroll = position.offset.expect("options scroller");
                    assert!(original_scroll >= 0.0, "form scroll offset at {size:?}");
                }
                1 | 3 => assert!(position.offset.is_none(), "modal blocks background focus"),
                2 => assert_eq!(position.offset, Some(original_scroll), "at {size:?}"),
                _ => {
                    let offset = position.offset.expect("options scroller");
                    let viewport = position.viewport.expect("options viewport");
                    let apply = position.apply.expect("apply button");
                    let top = apply.y - offset;
                    assert!(
                        top >= viewport.y
                            && top + apply.height <= viewport.y + viewport.height + 0.1,
                        "Apply must be fully visible at {size:?}: {apply:?}, offset {offset}, viewport {viewport:?}"
                    );
                    assert!(offset >= original_scroll, "confirmation must not scroll up");
                }
            }
        }
    }
}

#[test]
fn proxy_credentials_apply_only_to_the_selected_session_route() {
    use super::{ProxyAction as Action, ProxyMode, proxy::ProxySlot};
    use crate::{app::App, profile::proxy::ProxySettings, runtime::worker::Engine};
    use radiance_desktop::resume::Profile;
    use std::fs;

    let root =
        std::env::temp_dir().join(format!("radiance-settings-proxy-ui-{}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    let mut send = |action| {
        let _ = app.update(Message::SettingsProxy(action));
    };
    send(Action::Mode(ProxyMode::System));
    assert!(app.preferences.proxy == ProxySettings::Direct);

    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(Page::Proxy));
    let mut send = |action| {
        let _ = app.update(Message::SettingsProxy(action));
    };
    send(Action::Mode(ProxyMode::Advanced));
    for (slot, host) in [
        (ProxySlot::Http, "proxy-http.example"),
        (ProxySlot::Https, "proxy-https.example"),
    ] {
        send(Action::Route(slot, true));
        send(Action::Host(slot, host.into()));
        send(Action::Port(slot, "3128".into()));
    }
    send(Action::OpenCredentials(ProxySlot::Https));
    send(Action::Username("fixture-user".into()));
    send(Action::Password("fixture-password".into()));
    send(Action::Username("é".repeat(128)));
    send(Action::Password("é".repeat(128)));
    let logged = format!(
        "{:?}",
        Message::SettingsProxy(Action::Password("fixture-password".into()))
    );
    assert_eq!(logged, "SettingsProxy");
    let reveal = app.update(Message::SettingsProxy(Action::CredentialsDone));
    assert!(reveal.units() > 0, "confirming must reveal Apply");
    let _ = app.update(Message::SettingsProxy(Action::OpenCredentials(
        ProxySlot::Https,
    )));
    let fields = &app
        .settings
        .as_ref()
        .unwrap()
        .proxy_draft
        .authentication
        .as_ref()
        .unwrap()
        .1;
    assert_eq!(fields.username, "fixture-user");
    assert_eq!(fields.password, "fixture-password");
    let _ = app.update(Message::SettingsProxy(Action::CredentialsCancel));
    assert!(app.proxy_credentials.https.is_none());
    assert!(app.preferences.proxy == ProxySettings::Direct);
    let _ = app.update(Message::SettingsProxy(Action::Apply));
    let ProxySettings::Advanced(routes) = &app.preferences.proxy else {
        panic!("routing not applied");
    };
    assert!(!routes.http.as_ref().unwrap().requires_auth);
    assert!(routes.https.as_ref().unwrap().requires_auth);
    assert!(app.proxy_credentials.http.is_none());
    assert!(app.proxy_credentials.https.is_some());
    let _ = app.update(Message::SettingsProxy(Action::OpenCredentials(
        ProxySlot::Https,
    )));
    let fields = &app
        .settings
        .as_ref()
        .unwrap()
        .proxy_draft
        .authentication
        .as_ref()
        .unwrap()
        .1;
    assert_eq!(fields.username, "fixture-user");
    assert_eq!(fields.password, "fixture-password");
    let _ = app.update(Message::SettingsProxy(Action::Username(
        "edited-account".into(),
    )));
    let _ = app.update(Message::SettingsProxy(Action::CredentialsDone));
    let _ = app.update(Message::SettingsProxy(Action::Apply));
    assert_eq!(
        app.proxy_credentials.https.as_ref().unwrap().username(),
        "edited-account"
    );
    let _ = app.update(Message::SettingsProxy(Action::Host(
        ProxySlot::Http,
        "another-http-proxy.example".into(),
    )));
    let _ = app.update(Message::SettingsProxy(Action::Apply));
    assert!(app.proxy_credentials.http.is_none());
    assert!(app.proxy_credentials.https.is_some());
    let ProxySettings::Advanced(routes) = &app.preferences.proxy else {
        panic!("routing not applied");
    };
    assert!(
        routes
            .http
            .as_ref()
            .unwrap()
            .endpoint
            .contains("another-http-proxy.example")
    );
    let raw = fs::read_to_string(root.join("categories")).unwrap();
    assert!(
        !raw.contains("fixture-user")
            && !raw.contains("fixture-password")
            && !raw.contains("edited-account")
    );

    drop(app);
    let app = App::with_profile(Engine::Real, Some(profile));
    assert!(matches!(app.preferences.proxy, ProxySettings::Advanced(_)));
    assert!(app.proxy_credentials.https.is_none());
    drop(app);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn proxy_write_failure_keeps_previous_mode_and_retryable_draft() {
    use super::{ProxyAction as Action, ProxyMode, proxy::ProxySlot};
    use crate::{app::App, profile::proxy::ProxySettings, runtime::worker::Engine};
    use radiance_desktop::resume::Profile;
    use std::fs;

    let root = std::env::temp_dir().join(format!(
        "radiance-settings-proxy-write-{}",
        std::process::id()
    ));
    let profile = Profile::open(&root).unwrap();
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    assert!(app.preferences.proxy == ProxySettings::Direct);
    // Obstruct the write, not the independent startup read.
    let obstruction = root.join("categories");
    fs::create_dir(&obstruction).unwrap();
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsPage(Page::Proxy));
    for action in [
        Action::Mode(ProxyMode::Manual),
        Action::Host(ProxySlot::Shared, "proxy.example".into()),
        Action::Port(ProxySlot::Shared, "3128".into()),
        Action::Apply,
    ] {
        let _ = app.update(Message::SettingsProxy(action));
    }
    assert!(app.preferences.proxy == ProxySettings::Direct);
    let editor = app.settings.as_ref().unwrap();
    assert!(editor.values.proxy == ProxySettings::Direct);
    assert!(editor.write_error);
    assert!(editor.proxy_draft.candidate().is_some());

    fs::remove_dir(obstruction).unwrap();
    let _ = app.update(Message::SettingsProxy(Action::Apply));
    assert!(!app.settings.as_ref().unwrap().write_error);
    assert!(matches!(
        Preferences::load(&profile).unwrap().proxy,
        ProxySettings::Manual(_)
    ));
    drop(app);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn demo_settings_do_not_change_session_autostart() {
    use super::Autostart;
    use crate::{
        app::App,
        runtime::worker::{Demo, Engine},
    };

    let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
    let _ = app.update(Message::Preferences);
    assert_eq!(
        app.settings.as_ref().unwrap().autostart,
        Autostart::Unavailable
    );
    let _ = app.update(Message::SettingsAutostart(true));
    assert_eq!(
        app.settings.as_ref().unwrap().autostart,
        Autostart::Unavailable
    );
}

#[cfg(all(feature = "browser", target_os = "linux"))]
mod shortcuts;

mod gpu;

#[test]
fn presentation_selectors_keep_system_and_builtins_visually_above_custom_resources() {
    use super::{appearance::theme_options, general::language_options};
    use radiance_desktop::{
        i18n::{LanguageId, LocaleResource},
        theme::{ThemeId, ThemeResource},
    };

    let mut editor = Editor::new(Preferences::default(), Backend::Vulkan, Category::Document);
    let mut languages = vec![Language::Spanish, Language::English];
    let mut themes = vec![
        ThemeResource::builtin(Appearance::Light),
        ThemeResource::builtin(Appearance::Dark),
    ];
    // Deliberately put built-ins out of order, and give custom resources
    // names which would sort ahead of them in an ungrouped selector.
    for (id, name) in [
        ("z", "Custom Light"),
        ("b", "Alpha"),
        ("c", "Custom Dark"),
        ("a", "alpha"),
    ] {
        let source = format!("[meta]\nname = \"{name}\"");
        languages.insert(
            1,
            Language::custom(
                LocaleResource::parse_custom(LanguageId::parse(id).unwrap(), &source).unwrap(),
            ),
        );
        themes.insert(
            1,
            ThemeResource::parse_custom(ThemeId::parse(id).unwrap(), &source).unwrap(),
        );
    }
    editor.set_presentation_resources(languages, themes);
    editor.values.theme = Some(ThemeId::parse("c").unwrap());
    editor.values.language = None;

    let language_ids = |choices: &[super::controls::ResourceChoice]| {
        choices
            .iter()
            .map(|(_, _, message)| match message {
                Message::SettingsLanguage(id) => id.as_ref().map(|id| id.as_str().to_owned()),
                _ => panic!("language resource expected"),
            })
            .collect::<Vec<_>>()
    };
    let theme_ids = |choices: &[super::controls::ResourceChoice]| {
        choices
            .iter()
            .map(|(_, _, message)| match message {
                Message::SettingsTheme(id) => id.as_ref().map(|id| id.as_str().to_owned()),
                _ => panic!("theme resource expected"),
            })
            .collect::<Vec<_>>()
    };
    let expected_custom = ["a", "b", "c", "z"].map(|id| Some(id.to_owned()));
    // Verify both translated catalogs, including locales whose built-in
    // theme names sort in a different order when translated.
    for language in [Language::English, Language::Spanish] {
        let catalog = language.catalog();
        let languages = language_options(&editor, catalog);
        let themes = theme_options(&editor, catalog);
        assert_eq!(
            language_ids(&languages.preferred),
            [None, Some("en".into()), Some("es".into())]
        );
        assert_eq!(
            theme_ids(&themes.preferred),
            [None, Some("dark".into()), Some("light".into())]
        );
        assert_eq!(language_ids(&languages.custom), expected_custom);
        assert_eq!(theme_ids(&themes.custom), expected_custom);
        assert!(languages.preferred[0].1);
        assert!(languages.custom.iter().all(|choice| !choice.1));
        assert!(themes.preferred.iter().all(|choice| !choice.1));
        assert!(themes.custom[2].1);
        assert_eq!(themes.custom.iter().filter(|choice| choice.1).count(), 1);
    }

    #[derive(Default)]
    struct Bounds(Vec<Rectangle>);
    impl Operation for Bounds {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(
            &mut self,
            _: Option<&iced::advanced::widget::Id>,
            bounds: Rectangle,
            _: &mut dyn Focusable,
        ) {
            self.0.push(bounds);
        }
    }
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let catalog = SPANISH.catalog();
    for (tag, width, scale, appearance, expected_columns) in [
        ("wide", 900., 1., Appearance::Dark, 3),
        ("compact", 450., 1., Appearance::Dark, 2),
        ("200-percent", 330., 2., Appearance::Light, 1),
    ] {
        let colors = *appearance.colors();
        for (name, group) in [
            ("language", language_options(&editor, catalog)),
            ("theme", theme_options(&editor, catalog)),
        ] {
            let size = Size::new(width, 500.);
            let mut element = group.view(width, colors);
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let layout = Layout::new(&node);
            let mut rows = Bounds::default();
            widget.operate(&mut tree, layout, &renderer, &mut rows);
            assert_eq!(rows.0.len(), 7);
            let bottom_of_preferred = rows.0[..3]
                .iter()
                .map(|rect| rect.y + rect.height)
                .fold(0., f32::max);
            assert!(rows.0[3..].iter().all(|rect| rect.y >= bottom_of_preferred));
            let columns = rows.0[..3]
                .iter()
                .map(|rect| rect.x.round() as u32)
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(columns.len(), expected_columns);
            assert!(rows.0.iter().all(|rect| {
                rect.x >= 0.
                    && rect.x + rect.width <= size.width + 0.5
                    && rect.y >= 0.
                    && rect.y + rect.height <= size.height
            }));
            if expected_columns == 3 {
                assert!(
                    rows.0[..3]
                        .windows(2)
                        .all(|pair| { pair[0].x < pair[1].x && pair[0].y == pair[1].y })
                );
            }

            // Render the real selector with synthetic resource descriptions,
            // optionally capturing the resulting RGBA for visual inspection.
            let height = node.size().height;
            let viewport = Rectangle::with_size(Size::new(width, height));
            renderer.reset(viewport);
            widget.draw(
                &tree,
                &mut renderer,
                &if appearance == Appearance::Dark {
                    Theme::Dark
                } else {
                    Theme::Light
                },
                &Style {
                    text_color: color(colors.text),
                },
                layout,
                mouse::Cursor::Unavailable,
                &viewport,
            );
            let pixels = Size::new((width * scale) as u32, (height * scale).ceil() as u32);
            let image = renderer.screenshot(pixels, scale, color(colors.background));
            assert!(
                image
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] == colors.selected)
            );
            if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                std::fs::write(
                    std::path::PathBuf::from(folder).join(format!(
                        "settings-{name}-hierarchy-{tag}-{}x{}.rgba",
                        pixels.width, pixels.height
                    )),
                    &image,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn grouped_settings_routes_have_direct_access_and_real_keyboard_actions() {
    use crate::ui::interaction::{Activation, Role, Semantic};
    use iced::advanced::widget::Id;

    #[derive(Default)]
    struct Navigate {
        target: Option<Id>,
        semantics: Vec<Semantic>,
        group_bounds: Vec<(Id, Rectangle)>,
        actions: Vec<(Id, Message)>,
    }
    impl Operation for Navigate {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            if self.target.is_some() && id == self.target.as_ref() {
                state.focus();
            }
        }
        fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, payload: &mut dyn std::any::Any) {
            if let Some(semantic) = payload.downcast_ref::<Semantic>() {
                if semantic.role == Role::StaticText {
                    self.group_bounds.push((semantic.id.clone(), bounds));
                }
                self.semantics.push(semantic.clone());
            }
            if let (Some(id), Some(Activation(action))) =
                (id, payload.downcast_ref::<Activation<Message>>())
            {
                self.actions.push((id.clone(), action.clone()));
            }
        }
    }
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let catalog = SPANISH.catalog();
    let colors = *Appearance::Dark.colors();
    let key = keyboard::Key::Named(keyboard::key::Named::Enter);
    let event = Event::Keyboard(keyboard::Event::KeyPressed {
        wayland_keyboard: None,
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut editor = Editor::new(Preferences::default(), Backend::Vulkan, Category::Document);
    for (size, index) in [
        (Size::new(1100., 750.), false),
        (Size::new(330., 220.), true),
    ] {
        editor.compact_index = index;
        let mut element = view(&editor, catalog, colors, (&[], false));
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        let layout = Layout::new(&node);
        let mut scan = Navigate::default();
        widget.operate(&mut tree, layout, &renderer, &mut scan);
        for (id, label) in [
            ("settings.group.application", &catalog.ui_settings_group_app),
            (
                "settings.group.transfers",
                &catalog.ui_settings_group_transfer,
            ),
            (
                "settings.group.navigation",
                &catalog.ui_settings_group_navigation,
            ),
        ] {
            let id = Id::new(id);
            assert!(
                scan.semantics
                    .iter()
                    .any(|s| s.id == id && s.role == Role::StaticText && s.name == label.as_ref())
            );
            let (_, bounds) = scan
                .group_bounds
                .iter()
                .find(|(key, _)| key == &id)
                .expect("group geometry");
            assert!(
                bounds.height >= 22.0
                    && bounds.width > 0.0
                    && bounds.x + bounds.width <= size.width
            );
            assert!(!scan.actions.iter().any(|(key, _)| key == &id));
        }
        for &page in Page::GROUPS.into_iter().flatten() {
            let id = Id::from(format!("settings.page.{page:?}"));
            assert!(
                scan.actions
                    .iter()
                    .any(|(candidate, action)| candidate == &id
                        && matches!(action, Message::SettingsPage(p) if *p == page))
            );
        }
        assert_eq!(
            scan.semantics
                .iter()
                .filter(|s| s.selected == Some(true) && s.role == Role::Button)
                .count(),
            1
        );
    }
    editor.compact_index = false;
    for &root in Page::GROUPS.into_iter().flatten() {
        for &page in root.tabs() {
            editor.page = page;
            let size = Size::new(480., 680.);
            let mut element = view(&editor, catalog, colors, (&[], false));
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let layout = Layout::new(&node);
            let target = Id::from(format!("settings.tab.{root:?}"));
            let mut scan = Navigate {
                target: Some(target),
                ..Navigate::default()
            };
            widget.operate(&mut tree, layout, &renderer, &mut scan);
            assert_eq!(
                scan.semantics
                    .iter()
                    .filter(|s| s.role == Role::Tab)
                    .count(),
                root.tabs().len()
            );
            let selected: Vec<_> = scan
                .semantics
                .iter()
                .filter(|s| s.role == Role::Tab && s.selected == Some(true))
                .collect();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0].id, Id::from(format!("settings.tab.{page:?}")));
            assert_eq!(selected[0].parent, Some(Id::new("settings.tabs")));
            let mut messages = Vec::new();
            widget.update(
                &mut tree,
                &event,
                layout,
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &Rectangle::with_size(size),
            );
            assert!(matches!(messages.as_slice(), [Message::SettingsPage(p)] if *p == root));
        }
    }
}

#[test]
fn settings_index_and_subpages_keep_pending_values_and_modal_authority() {
    use super::{ProxyAction, ProxyMode, ProxySlot};
    use crate::{app::App, runtime::worker::Engine};
    let mut app = App::with_profile(Engine::Real, None);
    let _ = app.update(Message::Preferences);
    assert!(app.settings.as_ref().unwrap().compact_index);
    let _ = app.update(Message::SettingsPage(Page::Connection));
    let _ = app.update(Message::SettingsConnectionNumber(
        crate::ui::dialogs::settings::ConnectionField::Speed,
        "invalid".into(),
    ));
    let _ = app.update(Message::SettingsIndex);
    assert!(app.settings.as_ref().unwrap().compact_index);
    let _ = app.update(Message::SettingsPage(Page::Connection));
    let editor = app.settings.as_ref().unwrap();
    assert!(!editor.compact_index);
    assert_eq!(editor.connection_draft[0], "invalid");
    assert_eq!(app.preferences.speed_limit_kbps, 1_024);

    let _ = app.update(Message::SettingsPage(Page::Proxy));
    let _ = app.update(Message::SettingsProxy(ProxyAction::Mode(ProxyMode::Manual)));
    let _ = app.update(Message::SettingsProxy(ProxyAction::OpenCredentials(
        ProxySlot::Shared,
    )));
    let scope = app.accessibility_scope();
    let _ = app.update(Message::SettingsIndex);
    let _ = app.update(Message::SettingsPage(Page::Interface));
    assert_eq!(app.settings.as_ref().unwrap().page, Page::Proxy);
    assert_eq!(app.accessibility_scope(), scope);
    let _ = app.update(Message::SettingsProxy(ProxyAction::CredentialsCancel));
    let _ = app.update(Message::SettingsIndex);
    assert!(app.settings.as_ref().unwrap().compact_index);
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn browser_search_engine_radios_are_keyboard_accessible_and_fit_compact_settings() {
    use crate::ui::interaction::{Activation, Role, Semantic};
    use iced::advanced::widget::Id;
    use radiance_browser::SearchEngine;

    #[derive(Default)]
    struct Scan {
        radios: Vec<(Semantic, Rectangle)>,
        actions: Vec<(Id, Message)>,
        options: Option<Rectangle>,
    }
    impl Operation for Scan {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            if id == Some(&Id::new("settings.browser.search-engine.brave")) {
                state.focus();
            }
        }
        fn scrollable(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            _: Rectangle,
            _: iced::Vector,
            _: &mut dyn iced::advanced::widget::operation::Scrollable,
        ) {
            if id == Some(&Id::new(crate::ui::dialogs::settings::OPTIONS_SCROLL)) {
                self.options = Some(bounds);
            }
        }
        fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, payload: &mut dyn std::any::Any) {
            if let Some(semantic) = payload.downcast_ref::<Semantic>()
                && semantic.role == Role::RadioButton
            {
                self.radios.push((semantic.clone(), bounds));
            }
            if let (Some(id), Some(Activation(action))) =
                (id, payload.downcast_ref::<Activation<Message>>())
            {
                self.actions.push((id.clone(), action.clone()));
            }
        }
    }

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let key = keyboard::Key::Named(keyboard::key::Named::Enter);
    let event = Event::Keyboard(keyboard::Event::KeyPressed {
        wayland_keyboard: None,
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut editor = Editor::new(
        Preferences::default(),
        Backend::Software,
        Category::Document,
    );
    editor.page = Page::Browser;
    for language in [Language::English, Language::Spanish] {
        for appearance in [Appearance::Dark, Appearance::Light] {
            for size in [Size::new(1110., 720.), Size::new(330., 220.)] {
                let mut element = view(
                    &editor,
                    language.catalog(),
                    *appearance.colors(),
                    (&[], false),
                );
                let mut tree = Tree::new(element.as_widget());
                let widget = element.as_widget_mut();
                let node =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let layout = Layout::new(&node);
                let mut scan = Scan::default();
                widget.operate(&mut tree, layout, &renderer, &mut scan);
                let viewport = scan.options.expect("scrollable browser options");
                for engine in SearchEngine::ALL {
                    let id = Id::from(format!("settings.browser.search-engine.{}", engine.id()));
                    let (semantic, bounds) = scan
                        .radios
                        .iter()
                        .find(|(s, _)| s.id == id)
                        .expect("provider radio");
                    assert_eq!(semantic.name, engine.name());
                    assert_eq!(semantic.checked, Some(engine == SearchEngine::Startpage));
                    assert!(!semantic.disabled);
                    assert!(bounds.width > 0. && bounds.height > 0.);
                    assert!(
                        bounds.x >= viewport.x - 0.5
                            && bounds.x + bounds.width <= viewport.x + viewport.width + 0.5
                    );
                    assert!(scan.actions.iter().any(|(candidate, action)|
                        candidate == &id && matches!(action, Message::SettingsBrowserSearchEngine(value) if *value == engine)));
                }
                // Scroll the focused radio into the live viewport before key
                // activation; the shared control denies off-screen activation.
                let (_, target) = scan
                    .radios
                    .iter()
                    .find(|(s, _)| s.id == Id::new("settings.browser.search-engine.brave"))
                    .unwrap();
                if !viewport.intersects(target) {
                    use iced::advanced::widget::operation::scrollable::{
                        AbsoluteOffset, scroll_to,
                    };
                    let mut scroll = scroll_to::<()>(
                        Id::new(crate::ui::dialogs::settings::OPTIONS_SCROLL),
                        AbsoluteOffset {
                            x: None,
                            y: Some((target.y - viewport.y - 4.0).max(0.)),
                        },
                    );
                    widget.operate(&mut tree, layout, &renderer, &mut scroll);
                }
                let mut messages = Vec::new();
                widget.update(
                    &mut tree,
                    &event,
                    layout,
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
                assert!(matches!(
                    messages.as_slice(),
                    [Message::SettingsBrowserSearchEngine(SearchEngine::Brave)]
                ));
            }
        }
    }
}
