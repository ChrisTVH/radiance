//! Opt-in software-rendered inspection fixtures; never read a user profile.

use super::settings::{Page, ProxyAction, ProxySlot};
use crate::{
    app::{
        App, Draft, Entry, Message,
        schedule_time::{ClockFormat, ScheduleForm},
    },
    color,
    profile::{
        formats::Category,
        proxy::{AdvancedProxy, ManualProxy, ProxyEndpoint, ProxySettings},
        scheduled::Scheduled,
    },
    runtime::worker::Engine,
    ui::{
        appearance::AppearanceState,
        picker::{Layout as PickerLayout, Picker},
        telemetry::Telemetry,
        views,
    },
};
use iced::{
    Color, Event, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Layout, Renderer as _, Shell, clipboard, layout,
        renderer::{Headless, Style},
        widget::{
            Id, Operation, Tree,
            operation::{
                TextInput,
                scrollable::{RelativeOffset, snap_to},
            },
        },
    },
    futures::FutureExt,
    mouse,
};
use radiance_core::download::{Download, DownloadId, Failure, State};
use radiance_desktop::{i18n::Language, theme::Appearance};
use std::{
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

struct FindBounds {
    id: Id,
    bounds: Option<Rectangle>,
}

impl Operation<()> for FindBounds {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<()>)) {
        visit(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.id) {
            self.bounds = Some(bounds);
        }
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, _state: &mut dyn TextInput) {
        if id == Some(&self.id) {
            self.bounds = Some(bounds);
        }
    }
}

struct Fixture {
    appearance: Appearance,
    language: Language,
    scale: f32,
    pixels: Size<u32>,
    label: &'static str,
}

impl Fixture {
    fn app(&self) -> App {
        let mut app = App::with_profile(Engine::Real, None);
        app.language = self.language.clone();
        app.appearance = AppearanceState::new(self.appearance);
        app
    }

    fn capture(
        &self,
        output: &Path,
        renderer: &mut Renderer,
        name: &str,
        app: &App,
        scroll_to_bottom: bool,
    ) {
        let size = Size::new(
            self.pixels.width as f32 / self.scale,
            self.pixels.height as f32 / self.scale,
        );
        let bounds = Rectangle::with_size(size);
        let mut view = views::view(app);
        let widget = view.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, renderer, &layout::Limits::new(Size::ZERO, size));
        widget.update(
            &mut tree,
            &Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut Vec::new()),
            &bounds,
        );
        if scroll_to_bottom {
            widget.operate(
                &mut tree,
                Layout::new(&node),
                renderer,
                &mut snap_to::<()>(
                    Id::new(super::settings::OPTIONS_SCROLL),
                    RelativeOffset {
                        x: None,
                        y: Some(1.0),
                    },
                ),
            );
        }
        if name.starts_with("browser-download") || name == "direct-download" {
            let mut url = FindBounds {
                id: Id::new(super::URL_FIELD),
                bounds: None,
            };
            let mut destination = FindBounds {
                id: Id::new(super::DESTINATION_FIELD),
                bounds: None,
            };
            let mut batch = FindBounds {
                id: Id::new(super::BATCH_LINK_FIELD),
                bounds: None,
            };
            widget.operate(&mut tree, Layout::new(&node), renderer, &mut url);
            widget.operate(&mut tree, Layout::new(&node), renderer, &mut destination);
            widget.operate(&mut tree, Layout::new(&node), renderer, &mut batch);
            assert_eq!(url.bounds.is_some(), name == "direct-download");
            assert!(batch.bounds.is_none() && destination.bounds.is_some());
        }
        let pointer = if name == "add-url-context-menu" {
            let mut input = FindBounds {
                id: Id::new(super::URL_FIELD),
                bounds: None,
            };
            widget.operate(&mut tree, Layout::new(&node), renderer, &mut input);
            let input = input.bounds.expect("add URL field");
            let cursor = mouse::Cursor::Available(Point::new(input.x + 16.0, input.center_y()));
            widget.update(
                &mut tree,
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                Layout::new(&node),
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut Vec::new()),
                &bounds,
            );
            cursor
        } else if name == "settings-browser-menu" {
            let mut selector = FindBounds {
                id: Id::new(super::settings::PROFILE_DEFAULT_SELECTOR),
                bounds: None,
            };
            widget.operate(&mut tree, Layout::new(&node), renderer, &mut selector);
            let selector = selector.bounds.expect("default profile selector");
            let cursor =
                mouse::Cursor::Available(Point::new(selector.center_x(), selector.center_y()));
            widget.update(
                &mut tree,
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Layout::new(&node),
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut Vec::new()),
                &bounds,
            );
            cursor
        } else {
            mouse::Cursor::Unavailable
        };

        renderer.reset(bounds);
        let colors = self.appearance.colors();
        let theme = if self.appearance == Appearance::Dark {
            Theme::Dark
        } else {
            Theme::Light
        };
        let style = Style {
            text_color: color(colors.text),
        };
        widget.draw(
            &tree,
            renderer,
            &theme,
            &style,
            Layout::new(&node),
            pointer,
            &bounds,
        );
        if matches!(name, "add-url-context-menu" | "settings-browser-menu") {
            let before = renderer.screenshot(self.pixels, self.scale, Color::TRANSPARENT);
            let overlay = widget
                .overlay(
                    &mut tree,
                    Layout::new(&node),
                    renderer,
                    &bounds,
                    Vector::ZERO,
                )
                .expect("click should open the requested menu");
            let mut overlay = iced::advanced::overlay::Nested::new(overlay);
            let overlay_node = overlay.layout(renderer, size);
            overlay.draw(
                renderer,
                &theme,
                &style,
                Layout::new(&overlay_node),
                pointer,
            );
            let after = renderer.screenshot(self.pixels, self.scale, Color::TRANSPARENT);
            assert_ne!(before, after, "opened menu should render visible pixels");
        }
        let pixels = renderer.screenshot(self.pixels, self.scale, Color::TRANSPARENT);
        assert_eq!(
            pixels.len(),
            (self.pixels.width * self.pixels.height * 4) as usize
        );
        std::fs::write(
            output.join(format!(
                "{}-{}x{}-{name}.rgba",
                self.label, self.pixels.width, self.pixels.height
            )),
            pixels,
        )
        .expect("write visual fixture");
    }
}

const NAME: &str = "Radiance-2026.12-Documentación-archivo-de-prueba.tar.gz";
const PATH: &str = "/fixture/Downloads/Radiance-2026.12-Documentación-archivo-de-prueba.tar.gz";
const URL: &str = "https://downloads.example.test/releases/radiance-2026.12.tar.gz";

fn add_draft() -> Draft {
    let mut draft = Draft::default();
    draft.url = URL.into();
    draft.destination = PATH.into();
    draft.description = "Visual inspection fixture".into();
    draft.schedule_available = true;
    draft
}

fn entry() -> Entry {
    Entry {
        transfer: Download::restore_history(
            DownloadId(41),
            40 * 1024 * 1024,
            Some(100 * 1024 * 1024),
            Some(UNIX_EPOCH + Duration::from_secs(1_795_000_000)),
            State::Failed(Failure::TransientNetwork),
        )
        .unwrap(),
        name: NAME.into(),
        category: Category::Archive,
        description: "Visual inspection fixture".into(),
        path: Some(PathBuf::from(PATH)),
        retained: None,
        telemetry: Telemetry::default(),
        single_attempt: false,
        category_override: None,
    }
}

#[test]
fn capture_download_storage_modes_with_synthetic_data() {
    use radiance_storage::StorageMode;

    let Some(output) = std::env::var_os("RADIANCE_VISUAL_AUDIT_DIR").map(PathBuf::from) else {
        return;
    };
    assert!(
        output.is_absolute() && output.is_dir(),
        "supply an existing absolute output directory"
    );
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");

    let compact_index = Fixture {
        appearance: Appearance::Dark,
        language: Language::Spanish,
        scale: 1.0,
        pixels: Size::new(480, 700),
        label: "compact-index-es",
    };
    let mut app = compact_index.app();
    let _ = app.update(Message::Preferences);
    compact_index.capture(&output, &mut renderer, "settings-index", &app, false);

    for fixture in [
        Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 1.0,
            pixels: Size::new(1110, 720),
            label: "desktop-dark-es",
        },
        Fixture {
            appearance: Appearance::Light,
            language: Language::English,
            scale: 2.0,
            pixels: Size::new(660, 440),
            label: "compact-light-en",
        },
    ] {
        let mut app = fixture.app();
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsPage(Page::DownloadFiles));
        for (mode, name) in [
            (StorageMode::Continuous, "settings-downloads"),
            (StorageMode::Parts, "settings-downloads-parts"),
        ] {
            let _ = app.update(Message::SettingsStorageMode(mode));
            assert_eq!(app.preferences.storage_mode, mode);
            assert_eq!(app.settings.as_ref().unwrap().values.storage_mode, mode);
            fixture.capture(&output, &mut renderer, name, &app, false);
        }
        let _ = app.update(Message::SettingsStorageMode(StorageMode::Continuous));
        assert_eq!(app.preferences.storage_mode, StorageMode::Continuous);
    }
}

#[test]
fn capture_dialogs_and_settings_with_synthetic_data() {
    let Some(output) = std::env::var_os("RADIANCE_VISUAL_AUDIT_DIR").map(PathBuf::from) else {
        return;
    };
    assert!(
        output.is_absolute() && output.is_dir(),
        "supply an existing absolute output directory"
    );
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system lock")
        .load_font(std::borrow::Cow::Borrowed(super::picker_icons::BYTES));
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    // At a narrow effective width, the longer Spanish action must still fit on one line.
    let compact_spanish = Fixture {
        appearance: Appearance::Dark,
        language: Language::Spanish,
        scale: 2.0,
        pixels: Size::new(660, 720),
        label: "compact-dark-es",
    };
    let mut app = compact_spanish.app();
    app.entries.push(entry());
    app.selected = Some(DownloadId(41));
    app.showing_progress = app.selected;
    let _ = app.update(Message::OfferReplacement);
    let _ = app.update(Message::ReplacementChanged(URL.into()));
    let prompt = app.replacement.as_mut().unwrap();
    prompt.restart_reason = Some(crate::app::RestartReason::MissingVersionValidator);
    prompt.connection_problem = false;
    compact_spanish.capture(&output, &mut renderer, "restart-from-zero", &app, false);

    #[cfg(all(feature = "browser", target_os = "linux"))]
    for (pixels, label) in [
        (Size::new(520, 720), "split-dark-es"),
        (Size::new(320, 650), "split-compact-dark-es"),
    ] {
        let fixture = Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 1.0,
            pixels,
            label,
        };
        let mut app = fixture.app();
        app.entries.push(entry());
        app.selected = Some(DownloadId(41));
        app.showing_progress = app.selected;
        let _ = app.update(Message::OfferReplacement);
        let _ = app.update(Message::BrowseReplacement);
        fixture.capture(&output, &mut renderer, "replacement-waiting", &app, false);
    }
    for fixture in [
        Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 1.0,
            pixels: Size::new(1110, 720),
            label: "desktop-dark-es",
        },
        Fixture {
            appearance: Appearance::Light,
            language: Language::English,
            scale: 2.0,
            pixels: Size::new(660, 440),
            label: "compact-light-en",
        },
    ] {
        let mut capture = |name: &str, app: &App, bottom| {
            fixture.capture(&output, &mut renderer, name, app, bottom)
        };

        let mut app = fixture.app();
        app.entries.push(entry());
        app.selected = Some(DownloadId(41));
        capture("history", &app, false);
        app.showing_properties = true;
        capture("properties", &app, false);
        app.showing_properties = false;
        app.showing_progress = app.selected;
        app.show_progress_details = true;
        capture("progress-details", &app, false);
        let _ = app.update(Message::OfferReplacement);
        assert!(
            app.replacement.is_some(),
            "fixture should offer the replacement form"
        );
        let _ = app.update(Message::ReplacementChanged(URL.into()));
        capture("replace-url", &app, false);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        {
            app.install_test_browser_catalog(Default::default());
            let _ = app.update(Message::BrowseReplacement);
            capture("replacement-waiting", &app, false);
            let captured = radiance_desktop::browser_bridge::DownloadOffer {
                url: URL.into(),
                suggested: NAME.into(),
                origin: None,
                user_agent: None,
                referer: None,
                cookie: None,
            };
            assert!(app.offer_browser_replacement(&captured).is_some());
            capture("replacement-confirmation", &app, false);
            app.replacement.as_mut().unwrap().browser_suggested = None;
        }
        let prompt = app.replacement.as_mut().unwrap();
        prompt.restart_reason = Some(crate::app::RestartReason::UnverifiedPartial);
        prompt.connection_problem = false;
        capture("restart-from-zero", &app, false);
        app.replacement = None;
        app.showing_progress = None;
        let _ = app.update(Message::ShowDelete);
        assert!(
            app.delete_prompt.is_some(),
            "fixture should offer confirmation"
        );
        capture("delete-confirmation", &app, false);

        let mut app = fixture.app();
        app.draft = Some(add_draft());
        capture("add-url", &app, false);
        if fixture.scale == 1.0 {
            capture("add-url-context-menu", &app, false);
        }
        if let Some(draft) = &mut app.draft {
            draft.url = format!("{URL}\nhttps://downloads.example.test/another.zip\ninvalid");
            draft.enable_batch();
        }
        capture("add-batch", &app, false);
        app.draft = Some(add_draft());
        app.schedule_editor = Some(ScheduleForm::new(ClockFormat::H12));
        capture("schedule-editor", &app, false);

        let mut app = fixture.app();
        app.schedule_queue.push(Scheduled {
            id: 42,
            when: 0,
            recurrence: crate::app::schedule_time::Recurrence::Once,
            url: URL.into(),
            destination: "/fixture/Downloads".into(),
            description: "Visual inspection fixture".into(),
            category: Some(Category::Archive),
            configured_destination: true,
            launched: false,
            name_probe: Some(Some(NAME.into())),
            browser: None,
        });
        app.showing_scheduled = true;
        capture("schedule-queue", &app, false);

        let mut app = fixture.app();
        app.picker = Some(Picker::with_test_entries(30));
        capture("picker-grid", &app, false);
        app.picker.as_mut().unwrap().layout = PickerLayout::List;
        capture("picker-list", &app, false);
        app.picker.as_mut().unwrap().new_folder = Some("Release files".into());
        capture("picker-new-folder", &app, false);

        let mut app = fixture.app();
        let _ = app.update(Message::Preferences);
        for (page, name) in [
            (Page::General, "general"),
            (Page::Downloads, "downloads"),
            (Page::DownloadFiles, "download-files"),
            (Page::Connection, "connection"),
            (Page::Proxy, "proxy"),
            (Page::Credentials, "credentials"),
            (Page::Browser, "browser"),
            (Page::BrowserProfiles, "browser-profiles"),
            (Page::BrowserShortcuts, "browser-shortcuts"),
            (Page::Notifications, "notifications"),
            (Page::Interface, "theme"),
            (Page::Performance, "rendering"),
            (Page::Categories, "categories"),
        ] {
            let _ = app.update(Message::SettingsPage(page));
            if page == Page::BrowserProfiles {
                use crate::ui::dialogs::settings::ProfileAction;
                use radiance_browser::{ProfileCatalog, ProfileColor, ProfileMode};
                let empty = ProfileCatalog::default();
                app.install_test_browser_catalog(empty);
                let action = Message::SettingsBrowserProfile;
                for (name, mode, color) in [
                    (
                        if fixture.language == Language::Spanish {
                            "Juegos"
                        } else {
                            "Games"
                        },
                        ProfileMode::Persistent,
                        ProfileColor::Purple,
                    ),
                    (
                        if fixture.language == Language::Spanish {
                            "Investigación"
                        } else {
                            "Research"
                        },
                        ProfileMode::Ephemeral,
                        ProfileColor::Blue,
                    ),
                ] {
                    let _ = app.update(action(ProfileAction::New));
                    let _ = app.update(action(ProfileAction::Name(name.into())));
                    let _ = app.update(action(ProfileAction::Mode(mode)));
                    let _ = app.update(action(ProfileAction::Color(color)));
                    let _ = app.update(action(ProfileAction::Save));
                }
                let id = app.browser_profiles.as_ref().unwrap().profiles()[0].id();
                let _ = app.update(action(ProfileAction::Default(Some(id))));
                capture("settings-browser-profiles", &app, false);
                if fixture.label == "desktop-dark-es" {
                    capture("settings-browser-menu", &app, false);
                }
                let _ = app.update(action(ProfileAction::Edit(id)));
                capture("settings-browser-edit", &app, true);
                let _ = app.update(action(ProfileAction::Cancel));
                let _ = app.update(action(ProfileAction::Delete(id)));
                capture("settings-browser-delete", &app, false);
                let _ = app.update(action(ProfileAction::CancelDelete));
            } else {
                capture(&format!("settings-{name}"), &app, false);
            }
        }
        for (proxy, name) in [
            (
                ProxySettings::Manual(ManualProxy {
                    endpoint: "https://proxy.example.test:8443".into(),
                    http: true,
                    https: true,
                    requires_auth: false,
                }),
                "manual",
            ),
            (
                ProxySettings::Advanced(AdvancedProxy {
                    http: ProxyEndpoint::new("http://proxy.example.test:3128".into(), false),
                    https: ProxyEndpoint::new("socks5://proxy.example.test:1080".into(), false),
                }),
                "separate",
            ),
            (
                ProxySettings::Pac("https://proxy.example.test/routing.pac".into()),
                "pac",
            ),
        ] {
            let mut app = fixture.app();
            app.preferences.proxy = proxy;
            let _ = app.update(Message::Preferences);
            let _ = app.update(Message::SettingsPage(Page::Proxy));
            capture(&format!("proxy-{name}-end"), &app, true);
            if name == "manual" {
                let _ = app.update(Message::SettingsProxy(ProxyAction::OpenCredentials(
                    ProxySlot::Shared,
                )));
                let _ = app.update(Message::SettingsProxy(ProxyAction::Username(
                    "fixture-user".into(),
                )));
                let _ = app.update(Message::SettingsProxy(ProxyAction::Password(
                    "not-a-real-secret".into(),
                )));
                capture("proxy-credential-editor", &app, false);
            }
        }
    }
}

mod pointer;

#[test]
fn capture_browser_download_form() {
    let Some(output) = std::env::var_os("RADIANCE_BROWSER_DIALOG_AUDIT_DIR").map(PathBuf::from)
    else {
        return;
    };
    assert!(output.is_absolute() && output.is_dir());
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(std::borrow::Cow::Borrowed(super::picker_icons::BYTES));
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    for fixture in [
        Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 1.,
            pixels: Size::new(1110, 720),
            label: "browser-dark-es",
        },
        Fixture {
            appearance: Appearance::Light,
            language: Language::Spanish,
            scale: 1.,
            pixels: Size::new(480, 650),
            label: "browser-compact-light-es",
        },
    ] {
        let mut app = fixture.app();
        let mut draft = Draft::default();
        draft.url = "https://example.test/file?signature=synthetic".into();
        draft.destination = "/fixture/Downloads/amethyst.png".into();
        draft.browser_filename = Some("amethyst.png".into());
        draft.schedule_available = true;
        assert!(!draft.batch_available());
        app.draft = Some(draft);
        fixture.capture(&output, &mut renderer, "browser-download", &app, false);
        app.draft.as_mut().unwrap().schedule = Some(ScheduleForm::new(ClockFormat::H12));
        fixture.capture(
            &output,
            &mut renderer,
            "browser-download-scheduled",
            &app,
            false,
        );
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn capture_direct_download_form() {
    let Some(output) = std::env::var_os("RADIANCE_DIRECT_DIALOG_AUDIT_DIR").map(PathBuf::from)
    else {
        return;
    };
    assert!(output.is_absolute() && output.is_dir());
    let root = std::env::temp_dir().join(format!("radiance-direct-render-{}", std::process::id()));
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let profile = radiance_desktop::resume::Profile::open(&root).unwrap();
    let _root = Scratch(root);
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(std::borrow::Cow::Borrowed(super::picker_icons::BYTES));
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    for fixture in [
        Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 1.0,
            pixels: Size::new(1110, 720),
            label: "direct-dark-es-100",
        },
        Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 2.0,
            pixels: Size::new(1440, 1200),
            label: "direct-dark-es-200",
        },
    ] {
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        app.language = fixture.language.clone();
        app.appearance = AppearanceState::new(fixture.appearance);
        app.preferences.browser_enabled = true;
        let _ = app.open_direct_download("https://example.test/releases/archive.zip".into());
        let draft = app.draft.as_ref().expect("direct form");
        assert!(draft.single_attempt && draft.direct_locked && !draft.batch_available());
        assert!(app.entries.is_empty());
        let _ = app.update(Message::DestinationChanged(
            "/fixture/Downloads/archive.zip".into(),
        ));
        fixture.capture(&output, &mut renderer, "direct-download", &app, false);
        assert!(app.entries.is_empty());
        let _ = app.update(Message::CloseAdd);
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn capture_browser_security_with_synthetic_data() {
    let Some(output) = std::env::var_os("RADIANCE_BROWSER_SECURITY_AUDIT_DIR").map(PathBuf::from)
    else {
        return;
    };
    assert!(output.is_absolute() && output.is_dir());
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(std::borrow::Cow::Borrowed(super::picker_icons::BYTES));
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    for fixture in [
        Fixture {
            appearance: Appearance::Dark,
            language: Language::Spanish,
            scale: 1.,
            pixels: Size::new(1000, 700),
            label: "security-dark-es",
        },
        Fixture {
            appearance: Appearance::Light,
            language: Language::English,
            scale: 1.5,
            pixels: Size::new(660, 720),
            label: "security-compact-light-en",
        },
    ] {
        let mut app = fixture.app();
        let _ = app.update(Message::PreferencesPage(Page::BrowserProfiles));
        let state = &mut app.settings.as_mut().unwrap().browser_profiles;
        state.catalog = None;
        fixture.capture(&output, &mut renderer, "locked", &app, false);
        app.settings
            .as_mut()
            .unwrap()
            .browser_profiles
            .security
            .busy = true;
        fixture.capture(&output, &mut renderer, "retrying", &app, false);
        let state = &mut app.settings.as_mut().unwrap().browser_profiles;
        state.security.busy = false;
        state.catalog = Some(radiance_browser::ProfileCatalog::default());
        fixture.capture(&output, &mut renderer, "normal", &app, false);
    }
}
