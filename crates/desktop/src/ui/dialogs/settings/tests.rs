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
    assert!(!editor.notification_test_failed);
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
                    theme: appearance,
                    ..Preferences::default()
                },
                Backend::OpenGl,
                Category::Document,
            );
            editor.graphics_notice = (page == Page::Graphics).then(Instant::now);
            editor.page = page;
            let mut element = view(&editor, Language::Spanish.catalog(), colors, (&[], false));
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
