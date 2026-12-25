static SPANISH: radiance_desktop::i18n::Language = radiance_desktop::i18n::Language::Spanish;
use super::filters::category_choices;
use super::history::{history_cells, history_row_style};
use super::*;
use crate::{app::Entry, ui::presentation::transfer::transfer_estimates};
use radiance_core::download::{Command, Download, DownloadId, Event};
use radiance_desktop::i18n::ByteUnits;
use radiance_desktop::theme::Appearance;
use std::time::SystemTime;

#[test]
fn compact_and_sidebar_filters_use_catalog_names_and_keep_category_ids() {
    let mut app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    app.preferences.rule_mut(Category::Archive).name = "Mis paquetes".to_owned();
    let localized = Language::custom(
        radiance_desktop::i18n::LocaleResource::parse_custom(
            radiance_desktop::i18n::LanguageId::parse("fixture").unwrap(),
            r#"categories = ["All", "Packages", "Documents", "Music", "Programs", "Video", "Other"]"#,
        ).unwrap(),
    );
    for language in [Language::Spanish, Language::English, localized] {
        app.language = language.clone();
        let catalog = app.language.catalog();
        let choices = category_choices(catalog);
        assert_eq!(choices.len(), Category::ALL.len() + 1);
        assert_eq!(choices[0].0, None);
        assert_eq!(choices[0].1, catalog.categories[0].clone());
        for (category, choice) in Category::ALL.into_iter().zip(&choices[1..]) {
            assert_eq!(choice.0, Some(category));
            assert_eq!(choice.1, catalog.categories[category.index() + 1]);
            assert_ne!(choice.1, "Mis paquetes");
        }
    }
    assert_eq!(app.preferences.rule(Category::Archive).name, "Mis paquetes");
}

#[test]
fn compact_pick_lists_draw_radiance_colors_and_select_the_right_values() {
    use iced::{
        Color, Event, Point, Rectangle, Renderer, Size, Vector,
        advanced::{
            Layout, Renderer as _, Shell, clipboard, layout, mouse, renderer::Headless,
            widget::Tree,
        },
        futures::FutureExt,
    };

    let mut app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let size = Size::new(330.0, 220.0);
    let viewport = Rectangle::with_size(size);
    let render_style = iced::advanced::renderer::Style {
        text_color: Color::WHITE,
    };
    for language in [Language::Spanish, Language::English] {
        app.language = language.clone();
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            let theme = if appearance == Appearance::Dark {
                Theme::Dark
            } else {
                Theme::Light
            };
            for index in 0..3 {
                let mut element = compact_filters(&app, language.catalog(), colors);
                let mut tree = Tree::new(element.as_widget());
                let widget = element.as_widget_mut();
                let geometry =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let root = Layout::new(&geometry);
                let selector = root.child(index).bounds();
                assert!(selector.width >= 70.0 && selector.height >= 22.0);
                assert!(selector.x + selector.width <= size.width + 0.01);
                let cursor =
                    mouse::Cursor::Available(Point::new(selector.center_x(), selector.center_y()));
                let mut messages = Vec::new();
                widget.update(
                    &mut tree,
                    &Event::Window(iced::window::Event::RedrawRequested(
                        iced::time::Instant::now(),
                    )),
                    root,
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
                renderer.reset(viewport);
                widget.draw(
                    &tree,
                    &mut renderer,
                    &theme,
                    &render_style,
                    root,
                    mouse::Cursor::Unavailable,
                    &viewport,
                );
                let pixels = renderer.screenshot(Size::new(330, 220), 1.0, Color::TRANSPARENT);
                // Sample the clear top-right interior, outside the label and chevron.
                let pixel = ((selector.y as usize + 2) * 330
                    + (selector.x + selector.width - 5.0) as usize)
                    * 4;
                assert_eq!(&pixels[pixel..pixel + 3], &colors.panel);

                widget.update(
                    &mut tree,
                    &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    root,
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
                let mut overlay = widget
                    .overlay(&mut tree, root, &renderer, &viewport, Vector::ZERO)
                    .expect("compact selector opens its menu");
                let menu_node = overlay.as_overlay_mut().layout(&renderer, size);
                let menu = Layout::new(&menu_node).child(0).bounds();
                // Each item is exactly 16px line height plus 3px padding on each side.
                let point = Point::new(menu.center_x(), menu.y + 22.0 * 1.5);
                let cursor = mouse::Cursor::Available(point);
                overlay.as_overlay_mut().update(
                    &Event::Mouse(mouse::Event::CursorMoved { position: point }),
                    Layout::new(&menu_node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                );
                renderer.reset(viewport);
                overlay.as_overlay().draw(
                    &mut renderer,
                    &theme,
                    &render_style,
                    Layout::new(&menu_node),
                    cursor,
                );
                let pixels = renderer.screenshot(Size::new(330, 220), 1.0, Color::TRANSPARENT);
                let px = |y: f32| ((y as usize) * 330 + (menu.x + menu.width - 5.0) as usize) * 4;
                let selected = px(menu.y + 24.0);
                let normal = px(menu.y + 2.0);
                assert_eq!(&pixels[selected..selected + 3], &colors.selected);
                assert_eq!(&pixels[normal..normal + 3], &colors.background);

                overlay.as_overlay_mut().update(
                    &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    Layout::new(&menu_node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                );
                assert!(
                    messages.iter().any(|message| match (index, message) {
                        (0, Message::Filter(StatusFilter::Unfinished)) => true,
                        (1, Message::Category(Some(category))) => *category == Category::ALL[0],
                        (2, Message::Sort(SortColumn::Type)) => true,
                        _ => false,
                    }),
                    "selector {index}: {messages:?}"
                );
            }
        }
    }
}

#[test]
fn compact_icon_rail_keeps_all_filters_clickable_and_exposes_hover_labels() {
    use iced::{
        Event, Point, Rectangle, Renderer, Size, Vector,
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    let mut app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    app.preferences.rule_mut(Category::Archive).name = "Mis paquetes".to_owned();
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let viewport = Rectangle::with_size(Size::new(1110.0, 520.0));
    let mut element = sidebar(&app, SPANISH.catalog(), app.appearance.palette());
    let mut tree = Tree::new(element.as_widget());
    let widget = element.as_widget_mut();
    let node = widget.layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(Size::ZERO, viewport.size()),
    );
    let root = Layout::new(&node);
    assert!(root.bounds().width <= 64.0);
    let menu = root.child(0).child(0);
    let statuses = menu.child(0);
    let categories = menu.child(2);
    assert_eq!(statuses.children().count(), StatusFilter::ALL.len());
    assert_eq!(categories.children().count(), Category::ALL.len() + 1);
    let expected = StatusFilter::ALL.into_iter().map(Message::Filter).chain(
        std::iter::once(None)
            .chain(Category::ALL.into_iter().map(Some))
            .map(Message::Category),
    );
    for (control, expected) in statuses
        .children()
        .chain(categories.children())
        .zip(expected)
    {
        let bounds = control.bounds();
        assert!(bounds.width >= 36.0 && bounds.height >= 32.0, "{bounds:?}");
        let cursor = mouse::Cursor::Available(Point::new(
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        ));
        let mut messages = Vec::new();
        for event in [
            Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            widget.update(
                &mut tree,
                &event,
                Layout::new(&node),
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        assert!(
            widget
                .overlay(
                    &mut tree,
                    Layout::new(&node),
                    &renderer,
                    &viewport,
                    Vector::ZERO,
                )
                .is_some(),
            "filter has no tooltip at {bounds:?}"
        );
        assert!(
            messages
                .into_iter()
                .any(|actual| match (&actual, &expected) {
                    (Message::Filter(a), Message::Filter(b)) => a == b,
                    (Message::Category(a), Message::Category(b)) => a == b,
                    _ => false,
                }),
            "filter action missing at {bounds:?}"
        );
    }
}

#[test]
fn a_short_icon_rail_can_scroll_to_its_last_filter() {
    use iced::{
        Event, Font, Point, Rectangle, Renderer, Size, Vector,
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    let app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    let size = Size::new(740.0, 170.0);
    let viewport = Rectangle::with_size(size);
    let mut rail = sidebar(&app, SPANISH.catalog(), app.appearance.palette());
    let widget = rail.as_widget_mut();
    let mut tree = Tree::new(&*widget);
    let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
    let layout = Layout::new(&node);
    let scroll = layout.child(0);
    let menu = scroll.child(0);
    let last = menu.child(2).children().last().unwrap().bounds();
    let offset = menu.bounds().height - scroll.bounds().height;
    assert!(last.y > viewport.height && offset > 0.0);
    let point = Point::new(last.center_x(), last.center_y() - offset);
    assert!(scroll.bounds().contains(point));
    let cursor = mouse::Cursor::Available(point);
    let mut messages = Vec::new();
    for event in [
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -1000.0 },
        }),
        Event::Window(iced::window::Event::RedrawRequested(
            iced::time::Instant::now(),
        )),
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ] {
        widget.update(
            &mut tree,
            &event,
            layout,
            cursor,
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &viewport,
        );
    }
    assert!(matches!(
        messages.as_slice(),
        [Message::Category(Some(Category::Other))]
    ));
    let mut overlay = widget
        .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
        .expect("scrolled filter tooltip");
    let node = overlay.as_overlay_mut().layout(&renderer, size);
    fn visible_hint(node: &layout::Node, viewport: Rectangle, after: f32) -> bool {
        let b = node.bounds();
        (b.x >= after
            && b.width > 20.0
            && b.height > 8.0
            && b.x + b.width <= viewport.width + 0.01
            && b.y >= 0.0
            && b.y + b.height <= viewport.height + 0.01)
            || node
                .children()
                .iter()
                .any(|child| visible_hint(child, viewport, after))
    }
    assert!(visible_hint(&node, viewport, last.x + last.width));
}

#[test]
fn compact_download_toolbar_keeps_all_actions_at_their_clickable_width() {
    use iced::{
        Renderer, Size,
        advanced::{layout, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    let app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let catalog = SPANISH.catalog();
    for width in [380.0, 588.0] {
        let mut toolbar = download_toolbar(&app, catalog, app.appearance.palette(), true);
        let mut tree = Tree::new(toolbar.as_widget());
        let geometry = toolbar.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(width, 300.0)),
        );
        let actions = &geometry.children()[1];
        assert_eq!(
            actions.children().len(),
            if cfg!(all(feature = "browser", target_os = "linux")) {
                6
            } else {
                5
            }
        );
        for button in actions.children() {
            assert!(button.size().width >= 48.0, "{:?}", button.bounds());
            assert!(
                button.bounds().x + button.size().width <= width,
                "{:?}",
                button.bounds()
            );
            assert!(button.bounds().y + button.size().height <= actions.size().height);
        }
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
#[test]
fn browser_toolbar_button_is_reachable_and_has_localized_tooltip() {
    use crate::app::BrowserPanelMode;
    use iced::{
        Color, Event, Point, Rectangle, Renderer, Size, Vector,
        advanced::{
            Layout, Renderer as _, Shell, clipboard, layout, mouse, renderer::Headless,
            widget::Tree,
        },
        futures::FutureExt,
    };
    let mut app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system lock")
        .load_font(std::borrow::Cow::Borrowed(dialogs::picker_icons::BYTES));
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    for (language, expected) in [
        (Language::Spanish, "Navegador integrado"),
        (Language::English, "Integrated browser"),
    ] {
        app.language = language.clone();
        let catalog = language.catalog();
        assert_eq!(catalog.integrated_browser.clone(), expected);
        let colors = app.appearance.palette();
        for (width, compact, narrow) in [
            (940.0, false, false),
            (588.0, true, false),
            (330.0, false, true),
        ] {
            for (mode, modal) in [
                (BrowserPanelMode::Hidden, false),
                (BrowserPanelMode::Split, false),
                (BrowserPanelMode::Expanded, false),
                (BrowserPanelMode::Hidden, true),
            ] {
                app.browser_panel = mode;
                app.draft = modal.then(crate::app::Draft::default);
                let size = Size::new(width, 220.0);
                let viewport = Rectangle::with_size(size);
                let mut element = if narrow {
                    narrow_toolbar(&app, catalog, colors)
                } else {
                    download_toolbar(&app, catalog, colors, compact)
                };
                let mut tree = Tree::new(element.as_widget());
                let widget = element.as_widget_mut();
                let geometry =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let root = Layout::new(&geometry);
                let controls = if narrow {
                    root.child(0)
                } else if compact {
                    root.child(1)
                } else {
                    root
                };
                let mut buttons = controls.children().collect::<Vec<_>>();
                let base_count = if narrow {
                    3
                } else if compact {
                    5
                } else {
                    7
                };
                let visible = mode == BrowserPanelMode::Hidden;
                assert_eq!(buttons.len(), base_count + usize::from(visible));
                if !visible {
                    let add = buttons.pop().expect("direct link control").bounds();
                    let mut messages = Vec::new();
                    let cursor =
                        mouse::Cursor::Available(Point::new(add.center_x(), add.center_y()));
                    for event in [
                        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    ] {
                        widget.update(
                            &mut tree,
                            &event,
                            root,
                            cursor,
                            &renderer,
                            &mut clipboard::Null,
                            &mut Shell::new(&mut messages),
                            &viewport,
                        );
                    }
                    assert!(
                        messages
                            .iter()
                            .any(|message| matches!(message, Message::ShowAdd))
                    );
                    assert!(
                        !messages
                            .iter()
                            .any(|message| matches!(message, Message::ToggleBrowser))
                    );
                    continue;
                }
                let browser = buttons.pop().expect("browser control").bounds();
                let add = buttons.pop().expect("direct link control").bounds();
                assert_eq!(browser.size(), add.size());
                assert!(browser.width >= 48.0 && browser.height >= 28.0);
                assert!(browser.x + browser.width <= width + 0.01);
                assert!(browser.y + browser.height <= viewport.height);
                assert!(browser.x >= add.x + add.width || browser.y >= add.y + add.height);
                let cursor = mouse::Cursor::Available(Point::new(
                    browser.x + browser.width / 2.0,
                    browser.y + browser.height / 2.0,
                ));
                let mut messages = Vec::new();
                for event in [
                    Event::Window(iced::window::Event::RedrawRequested(
                        iced::time::Instant::now(),
                    )),
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ] {
                    widget.update(
                        &mut tree,
                        &event,
                        root,
                        cursor,
                        &renderer,
                        &mut clipboard::Null,
                        &mut Shell::new(&mut messages),
                        &viewport,
                    );
                }
                assert_eq!(
                    messages
                        .iter()
                        .filter(|message| matches!(message, Message::ToggleBrowser))
                        .count(),
                    usize::from(!modal)
                );
                assert!(
                    widget
                        .overlay(&mut tree, root, &renderer, &viewport, Vector::ZERO)
                        .is_some(),
                    "browser button has no tooltip"
                );
                if !modal {
                    // The available browser action is never given an active fill.
                    widget.update(
                        &mut tree,
                        &Event::Window(iced::window::Event::RedrawRequested(
                            iced::time::Instant::now(),
                        )),
                        root,
                        mouse::Cursor::Unavailable,
                        &renderer,
                        &mut clipboard::Null,
                        &mut Shell::new(&mut Vec::new()),
                        &viewport,
                    );
                    renderer.reset(viewport);
                    widget.draw(
                        &tree,
                        &mut renderer,
                        &Theme::Dark,
                        &iced::advanced::renderer::Style {
                            text_color: Color::WHITE,
                        },
                        root,
                        mouse::Cursor::Unavailable,
                        &viewport,
                    );
                    let pixels =
                        renderer.screenshot(Size::new(width as u32, 220), 1.0, Color::TRANSPARENT);
                    let pixel =
                        ((browser.y as usize + 3) * width as usize + browser.x as usize + 3) * 4;
                    assert_eq!(pixels[pixel + 3], 0);
                }
            }
        }
    }
}

#[test]
fn enlarged_text_keeps_history_and_primary_controls_reachable() {
    use iced::{
        Event, Point, Rectangle, Renderer, Size,
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    let mut app = App::with_profile(
        crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
        None,
    );
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    for language in [Language::Spanish, Language::English] {
        app.language = language.clone();
        for size in [Size::new(330.0, 220.0), Size::new(555.0, 360.0)] {
            let mut element = download_view(&app, language.catalog(), app.appearance.palette());
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let geometry =
                widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let layout = Layout::new(&geometry);
            let panel = layout.children().next().unwrap();
            let column = panel.children().next().unwrap();
            let mut sections = column.children();
            // The toolbar and divider are siblings of the body and footer.
            let toolbar = sections.next().unwrap();
            let divider = sections.next().unwrap();
            let body = sections.next().unwrap();
            let footer = sections.next().unwrap();
            let title_row = toolbar.children().next().unwrap();
            assert_eq!(
                title_row.children().count(),
                if cfg!(all(feature = "browser", target_os = "linux")) {
                    4
                } else {
                    3
                }
            );
            let add = title_row.children().nth(2).unwrap().bounds();
            let actions = toolbar.children().nth(1).unwrap();
            assert_eq!(actions.children().count(), 4);
            assert!(actions.bounds().height <= 24.01, "{:?}", actions.bounds());
            for action in actions.children() {
                assert!(action.bounds().width >= 48.0, "{:?}", action.bounds());
                assert_eq!(action.bounds().y, actions.bounds().y);
            }
            let filters = body.children().next().unwrap();
            let main = body.children().nth(1).unwrap();
            let history = main.children().last().expect("history pane");
            let history_content = history.children().next().expect("history content");
            let selectors = filters.child(0).bounds();
            let search = history_content.child(2).bounds();
            let rule_gap = selectors.y - (divider.bounds().y + divider.bounds().height);
            let search_gap = search.y - (selectors.y + selectors.height);
            assert!((6.0..=8.01).contains(&rule_gap), "{rule_gap} in {size:?}");
            assert!(
                (6.0..=8.01).contains(&search_gap),
                "{search_gap} in {size:?}"
            );
            let list = history_content
                .children()
                .last()
                .expect("history viewport")
                .bounds();
            let settings = footer.children().nth(1).unwrap().bounds();
            let viewport = Rectangle::with_size(size);
            assert!(list.height >= 35.0, "history viewport {list:?} in {size:?}");
            assert!(list.width >= 290.0, "{list:?}");
            for bounds in [add, settings, filters.bounds(), list] {
                // Layout is in f32 logical pixels: allow rounding when
                // comparing the reconstructed far edges.
                assert!(
                    bounds.x >= viewport.x - 0.01
                        && bounds.y >= viewport.y - 0.01
                        && bounds.x + bounds.width <= viewport.x + viewport.width + 0.01
                        && bounds.y + bounds.height <= viewport.y + viewport.height + 0.01,
                    "{bounds:?} in {size:?}"
                );
            }
            assert_eq!(filters.child(0).children().count(), 4);
            for (target, expected) in [(add, "add"), (settings, "settings")] {
                let point = Point::new(
                    target.x + target.width / 2.0,
                    target.y + target.height / 2.0,
                );
                let mut messages = Vec::new();
                for event in [
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ] {
                    widget.update(
                        &mut tree,
                        &event,
                        Layout::new(&geometry),
                        mouse::Cursor::Available(point),
                        &renderer,
                        &mut clipboard::Null,
                        &mut Shell::new(&mut messages),
                        &viewport,
                    );
                }
                assert!(
                    messages.into_iter().any(|message| matches!(
                        (message, expected),
                        (Message::ShowAdd, "add") | (Message::Preferences, "settings")
                    )),
                    "{expected} not reachable at {size:?}"
                );
            }
        }
    }
}

#[test]
fn completed_history_row_opens_and_reopens_final_progress_on_one_click() {
    use crate::runtime::worker::{Demo, Engine};
    use crate::ui::dialogs::progress::Mode;
    use radiance_core::download::State;

    let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
    let id = DownloadId(504);
    app.entries.push(Entry {
        transfer: Download::restore_history(id, 10, Some(10), None, State::Completed).unwrap(),
        name: "finished.zip".into(),
        category: Category::Archive,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: crate::ui::telemetry::Telemetry::default(),
        single_attempt: false,
        category_override: None,
    });
    let _ = app.update(Message::Select(id));
    let entry = app
        .progress_entry()
        .expect("final progress opens from the row");
    let snapshot = progress_snapshot(&app, entry);
    assert_eq!(snapshot.mode, Mode::Completed);
    assert_eq!((snapshot.received, snapshot.total), (10, Some(10)));
    assert_eq!(snapshot.remaining, None);
    let _ = app.update(Message::CloseAdd);
    assert!(app.progress_entry().is_none());
    assert_eq!(app.selected, Some(id));
    let _ = app.update(Message::Select(id));
    assert_eq!(app.progress_entry().unwrap().transfer.id(), id);
}

#[test]
fn the_total_includes_live_ranges_but_pausing_uses_the_contiguous_prefix() {
    let mut app = App::with_profile(crate::runtime::worker::Engine::Real, None);
    let id = DownloadId(52);
    let mut transfer = Download::new(id);
    let now = SystemTime::UNIX_EPOCH;
    transfer.command(Command::Start, now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 12,
                total: Some(40),
            },
            now,
        )
        .unwrap();
    app.entries.push(Entry {
        transfer,
        name: "fixture.zip".into(),
        category: Category::Archive,
        description: String::new(),
        path: None,
        retained: None,
        telemetry: crate::ui::telemetry::Telemetry::restored(Some(12), None),
        single_attempt: false,
        category_override: None,
    });
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        crate::runtime::worker::Notice::Connections(4),
    ));
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        crate::runtime::worker::Notice::ConnectionProgress(radiance_desktop::ConnectionProgress {
            index: 3,
            start: 24,
            end: 30,
            received: 6,
            phase: radiance_desktop::ConnectionPhase::Buffered,
        }),
    ));
    let end = std::time::Instant::now();
    let _ = app.update(Message::TransferBatch(
        id,
        attempt,
        vec![
            crate::runtime::worker::Notice::NetworkProgress {
                received: 14,
                sampled_at: end - std::time::Duration::from_millis(500),
            },
            crate::runtime::worker::Notice::NetworkProgress {
                received: 18,
                sampled_at: end,
            },
        ],
    ));
    let collapsed = progress_snapshot(&app, &app.entries[0]);
    assert!(collapsed.lanes.is_none());
    assert_eq!(collapsed.speed, Some(8));

    app.show_progress_details = true;
    let live = progress_snapshot(&app, &app.entries[0]);
    assert_eq!(live.received, 18);
    assert_eq!(live.checkpoint, Some(12));
    assert_eq!(live.connections, 4);
    let lanes = live.lanes.unwrap();
    assert!(lanes[0].is_none() && lanes[1].is_none() && lanes[3].is_none());
    assert_eq!(lanes[2].unwrap().progress.received, 6);
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        crate::runtime::worker::Notice::Connections(2),
    ));
    assert_eq!(progress_snapshot(&app, &app.entries[0]).connections, 2);
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        crate::runtime::worker::Notice::Connections(1),
    ));
    assert!(progress_snapshot(&app, &app.entries[0]).lanes.is_none());
    let _ = app.update(Message::Transfer(
        id,
        attempt,
        crate::runtime::worker::Notice::Paused,
    ));
    let stopped = progress_snapshot(&app, &app.entries[0]);
    assert_eq!(stopped.received, 12);
    assert_eq!(stopped.checkpoint, Some(12));
    assert_eq!(stopped.speed, None);
}

#[test]
fn live_history_shares_the_modal_estimate_and_keeps_the_date_on_one_line() {
    use std::time::{Duration, Instant};
    let mut app = App::with_profile(crate::runtime::worker::Engine::Real, None);
    app.language = Language::Spanish;
    let id = DownloadId(51);
    let mut transfer = Download::new(id);
    transfer
        .command(Command::Start, SystemTime::UNIX_EPOCH)
        .unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 100,
                total: Some(13_000),
            },
            SystemTime::UNIX_EPOCH,
        )
        .unwrap();
    let start = Instant::now();
    let mut telemetry = crate::ui::telemetry::Telemetry::default();
    telemetry.sample(start - Duration::from_secs(1), 0);
    telemetry.sample(start, 100);
    app.entries.push(Entry {
        transfer,
        name: "fixture.zip".into(),
        category: Category::Archive,
        description: String::new(),
        path: None,
        retained: None,
        telemetry,
        single_attempt: false,
        category_override: None,
    });
    let entry = &app.entries[0];
    let remaining = transfer_estimates(&app, entry, start).1;
    assert_eq!(remaining, Some(Duration::from_secs(129)));
    let formatted = history_cells(
        entry,
        app.language.clone(),
        app.preferences.units,
        remaining,
    );
    assert_eq!(formatted[4], "2 min 9 s");
    assert_eq!(formatted[5], "01/01/70 00:00");
    assert_eq!(progress_snapshot(&app, entry).remaining, remaining);
    let stale = transfer_estimates(&app, entry, start + Duration::from_secs(3)).1;
    assert_eq!(
        history_cells(entry, app.language.clone(), app.preferences.units, stale)[4],
        "—"
    );
}

#[test]
fn history_hover_only_changes_text_until_a_row_is_selected() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let palette = *appearance.colors();
        let idle = history_row_style(palette, button::Status::Active, false);
        let hovered = history_row_style(palette, button::Status::Hovered, false);
        assert_eq!(idle.background, None);
        assert_eq!(hovered.background, None);
        assert_ne!(hovered.text_color, idle.text_color);
        let selected = history_row_style(palette, button::Status::Active, true);
        assert_eq!(selected.background, None);
        assert_eq!(selected.border.width, 0.0);
        assert_eq!(selected.text_color, color(palette.action));
        assert_ne!(selected.text_color, idle.text_color);
        assert_eq!(selected.border.radius, 0.0.into());
        assert!(selected.snap);
    }
}

#[test]
fn only_selected_controls_have_a_colored_background() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let colors = *appearance.colors();
        let idle = control_style(colors, button::Status::Active, false);
        assert_eq!(idle.text_color, color(colors.action));
        assert_eq!(idle.background, None);
        let selected_idle = control_style(colors, button::Status::Active, true);
        assert!(selected_idle.snap);
        assert_eq!(
            selected_idle.background,
            Some(color(colors.selected).into())
        );
        for state in [button::Status::Hovered, button::Status::Pressed] {
            let unselected = control_style(colors, state, false);
            assert_eq!(unselected.text_color, color(colors.action_hover));
            assert_eq!(unselected.background, None);
            let selected = control_style(colors, state, true);
            assert_eq!(selected.text_color, color(colors.on_selected));
            assert!(selected.snap);
            assert_eq!(
                selected.background,
                Some(color(colors.selected_hover).into())
            );
            assert_ne!(selected.background, selected_idle.background);
        }
        let selected_disabled = control_style(colors, button::Status::Disabled, true);
        assert_eq!(selected_disabled.background, selected_idle.background);
        assert_eq!(selected_disabled.text_color, selected_idle.text_color);
        let disabled = control_style(colors, button::Status::Disabled, false);
        assert_eq!(disabled.text_color, color(colors.muted));
        assert_eq!(disabled.background, None);
    }
}

#[test]
fn selected_history_filters_remain_visible_and_inert_behind_a_real_modal() {
    use crate::ui::appearance::AppearanceState;
    use iced::{
        Color, Event, Point, Rectangle, Renderer, Size,
        advanced::{
            Layout, Renderer as _, Shell, clipboard, layout, mouse,
            renderer::{Headless, Style},
            widget::Tree,
        },
        futures::FutureExt,
    };
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer");
    let pixels = Size::new(1110u32, 720u32);
    let size = Size::new(pixels.width as f32, pixels.height as f32);
    let bounds = Rectangle::with_size(size);
    let render = |app: &App, renderer: &mut Renderer, click: Option<Point>| {
        let mut element = view(app);
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, renderer, &layout::Limits::new(Size::ZERO, size));
        let mut messages = Vec::new();
        widget.update(
            &mut tree,
            &Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &bounds,
        );
        if let Some(point) = click {
            for event in [
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ] {
                widget.update(
                    &mut tree,
                    &event,
                    Layout::new(&node),
                    mouse::Cursor::Available(point),
                    renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &bounds,
                );
            }
        }
        renderer.reset(bounds);
        widget.draw(
            &tree,
            renderer,
            &app.appearance.iced_theme(),
            &Style {
                text_color: color(app.appearance.palette().text),
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &bounds,
        );
        (
            renderer.screenshot(pixels, 1., Color::TRANSPARENT),
            messages,
        )
    };
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (filter, category) in [
            (StatusFilter::All, None),
            (StatusFilter::Finished, Some(Category::Music)),
        ] {
            let mut app = App::with_profile(
                crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
                None,
            );
            app.language = Language::Spanish;
            app.appearance = AppearanceState::new(appearance);
            app.filter = filter;
            app.category = category;
            let colors = app.appearance.palette();
            let (before, _) = render(&app, &mut renderer, None);
            // Sample the left interior edge of each 38×34 rail button, outside
            // the glyph. The selected controls supply two solid accent runs.
            let x = 41;
            let offset = |y: usize| (y * pixels.width as usize + x) * 4;
            let selected = (90..600)
                .filter(|&y| before[offset(y)..offset(y) + 3] == colors.selected)
                .collect::<Vec<_>>();
            assert_eq!(
                selected.len(),
                68,
                "expected two selected filter fills for {appearance:?}"
            );
            assert_eq!(selected.windows(2).filter(|p| p[1] > p[0] + 1).count(), 1);
            let _ = app.update(Message::ShowAdd);
            assert!(app.has_modal());
            let (during, messages) = render(
                &app,
                &mut renderer,
                Some(Point::new(x as f32, selected[0] as f32 + 12.)),
            );
            assert!(
                !messages
                    .iter()
                    .any(|m| matches!(m, Message::Filter(_) | Message::Category(_)))
            );
            for &y in &selected {
                let pixel = offset(y);
                for channel in 0..3 {
                    let expected = (f32::from(before[pixel + channel]) * 0.48).round() as u8;
                    assert!(
                        during[pixel + channel].abs_diff(expected) <= 2,
                        "selected filter lost its dimmed fill ({appearance:?}, y={y})"
                    );
                }
            }
            let _ = app.update(Message::CloseAdd);
            assert_eq!(app.filter, filter);
            assert_eq!(app.category, category);
            let (after, _) = render(&app, &mut renderer, None);
            for &y in &selected {
                let pixel = offset(y);
                assert_eq!(&before[pixel..pixel + 4], &after[pixel..pixel + 4]);
            }
            if let Some(dir) = std::env::var_os("RADIANCE_FILTER_MODAL_AUDIT_DIR") {
                for (name, image) in [("before", before), ("modal", during), ("after", after)] {
                    std::fs::write(
                        std::path::PathBuf::from(&dir)
                            .join(format!("{appearance:?}-{filter:?}-{name}.rgba")),
                        image,
                    )
                    .unwrap();
                }
            }
        }
    }
}

#[test]
fn switching_language_localizes_history_without_changing_user_text() {
    let mut app = App::with_profile(crate::runtime::worker::Engine::Real, None);
    app.language = Language::English;
    let mut transfer = Download::new(DownloadId(5));
    let time = SystemTime::UNIX_EPOCH;
    transfer.command(Command::Start, time).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    transfer
        .event(
            Event::Progress {
                attempt,
                received: 0,
                total: Some(1536),
            },
            time,
        )
        .unwrap();
    app.entries.push(Entry {
        transfer,
        name: "café Original.pdf".into(),
        category: Category::Document,
        description: "Don't translate: revisión ñ".into(),
        path: None,
        retained: None,
        telemetry: crate::ui::telemetry::Telemetry::default(),
        single_attempt: false,
        category_override: None,
    });

    let english = cells(&app.entries[0], &app.language, app.preferences.units);
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsLanguage(Some(Language::Spanish.id())));
    let spanish = cells(&app.entries[0], &app.language, app.preferences.units);
    assert_eq!(english[0], spanish[0]);
    assert_eq!(english[6], spanish[6]);
    assert_eq!(
        english[1..],
        [
            "Documents",
            "1.5 KiB",
            "Downloading",
            "—",
            "1970-01-01 00:00 UTC",
            "Don't translate: revisión ñ"
        ]
    );
    assert_eq!(
        spanish[1..],
        [
            "Documentos",
            "1,5 KiB",
            "Descargando",
            "—",
            "01/01/1970 00:00 UTC",
            "Don't translate: revisión ñ"
        ]
    );
    let _ = app.update(Message::SettingsLanguage(Some(Language::English.id())));
    assert_eq!(
        cells(&app.entries[0], &app.language, app.preferences.units),
        english
    );
    let _ = app.update(Message::Preferences);
    let _ = app.update(Message::SettingsUnits(ByteUnits::Si));
    let decimal = cells(&app.entries[0], &app.language, app.preferences.units);
    assert_eq!(decimal[2], "1.5 kB");
    assert_eq!(
        progress_snapshot(&app, &app.entries[0]).units,
        ByteUnits::Si
    );
    assert_eq!(decimal[0], english[0]);
}
