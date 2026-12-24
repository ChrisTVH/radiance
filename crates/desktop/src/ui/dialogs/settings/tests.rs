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
fn compact_graphics_keeps_back_and_scale_accessible_at_two_hundred_percent() {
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
            _id: Option<&iced::advanced::widget::Id>,
            bounds: Rectangle,
            state: &mut dyn Focusable,
        ) {
            // Back, previous section, next section, then the enabled "−".
            if self.buttons.len() == 3 {
                state.focus();
            }
            self.buttons.push(bounds);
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
            editor.page = Page::Graphics;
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
            assert_eq!(focus.buttons.len(), 4);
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
        assert_eq!(height(230.0), 29.0);
        assert!(height(115.0) > 29.0);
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
        (Size::new(660, 440), Appearance::Light),
    ] {
        let colors = *appearance.colors();
        let dimensions = Size::new(size.width as f32, size.height as f32);
        let bounds = Rectangle::with_size(dimensions);
        let mut previous_selection = 0;
        for page in Page::ALL {
            let mut editor = Editor::new(
                Preferences {
                    theme: Some(radiance_desktop::theme::ThemeResource::builtin(appearance).id),
                    ..Preferences::default()
                },
                Backend::OpenGl,
                Category::Document,
            );
            editor.graphics_notice = (page == Page::Graphics).then(Instant::now);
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
    editor.page = Page::Connection;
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
        assert!(content.height > viewport.height);
        let [speed, _, _, address, port] = fields.inputs.as_slice() else {
            panic!("expected the three numeric fields, proxy server and port");
        };
        assert_eq!(address.x, speed.x, "the inputs share the left margin");
        assert_eq!(port.x, address.x, "the port shares the server margin");
        assert!(address.width >= speed.width);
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
        editor.page = Page::Connection;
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
                    assert!(original_scroll > 0.0, "form should be revealed at {size:?}");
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
    let _ = app.update(Message::SettingsPage(Page::Connection));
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
    let _ = app.update(Message::SettingsPage(Page::Connection));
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
