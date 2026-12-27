//! Layout of the shortcut editor in the complete settings dialog.
use super::*;

#[test]
fn browser_shortcut_editor_fits_the_options_scroller_at_wide_and_scaled_widths() {
    use crate::ui::dialogs::settings::{
        OPTIONS_SCROLL,
        browser::{SHORTCUT_SECTION, shortcut_field_id},
        scroll::RevealForm,
    };
    use iced::advanced::widget::{Id, operation};
    use radiance_browser::ShortcutAction;

    #[derive(Default)]
    struct Fields {
        viewport: Option<(Rectangle, Rectangle)>,
        fields: Vec<(ShortcutAction, Rectangle)>,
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
            _: iced::Vector,
            _: &mut dyn operation::Scrollable,
        ) {
            if id == Some(&Id::new(OPTIONS_SCROLL)) {
                self.viewport = Some((bounds, content));
            }
        }

        fn text_input(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            _: &mut dyn operation::TextInput,
        ) {
            for action in ShortcutAction::ALL {
                if id == Some(&Id::from(shortcut_field_id(action))) {
                    self.fields.push((action, bounds));
                    break;
                }
            }
        }
    }

    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let colors = *Appearance::Dark.colors();
    let catalog = SPANISH.catalog();
    let mut editor = Editor::new(
        Preferences::default(),
        Backend::Software,
        Category::Document,
    );
    editor.page = Page::BrowserShortcuts;
    for (size, scale) in [
        (Size::new(1110.0, 720.0), 1.0),
        (Size::new(555.0, 360.0), 2.0),
        (Size::new(330.0, 220.0), 2.0),
    ] {
        let mut element = view(&editor, catalog, colors, (&[], false));
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        assert_eq!(node.size(), size);
        let layout = Layout::new(&node);
        let mut fields = Fields::default();
        widget.operate(&mut tree, layout, &renderer, &mut fields);
        let (viewport, content) = fields.viewport.expect("browser options scroller");
        assert!(content.height > viewport.height);
        assert_eq!(fields.fields.len(), ShortcutAction::ALL.len());
        for (index, (action, bounds)) in fields.fields.iter().enumerate() {
            assert_eq!(*action, ShortcutAction::ALL[index]);
            assert!(bounds.width > 50.0 && bounds.height > 20.0);
            if size.width == 330.0 {
                assert!(
                    bounds.width > viewport.width * 0.85,
                    "compact fields stack under labels"
                );
            }
            assert!(
                bounds.x >= viewport.x && bounds.x + bounds.width <= viewport.x + viewport.width,
                "field {action:?} must fit the viewport: {bounds:?} in {viewport:?}"
            );
            assert!(
                bounds.y + bounds.height <= viewport.y + content.height + 1.0,
                "field {action:?} must be scrollable"
            );
        }
        // Reveal the actual shortcut section, including the editable field in
        // the main settings dialog, rather than rendering a detached mockup.
        let mut reveal = RevealForm::new(SHORTCUT_SECTION);
        widget.operate(&mut tree, layout, &renderer, &mut reveal);
        if let operation::Outcome::Chain(mut scroll) = reveal.finish() {
            widget.operate(&mut tree, layout, &renderer, scroll.as_mut());
        }
        let bounds = Rectangle::with_size(size);
        widget.update(
            &mut tree,
            &Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            layout,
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
            layout,
            mouse::Cursor::Unavailable,
            &bounds,
        );
        let pixels = Size::new((size.width * scale) as u32, (size.height * scale) as u32);
        let image = renderer.screenshot(pixels, scale, Color::TRANSPARENT);
        assert_eq!(image.len(), (pixels.width * pixels.height * 4) as usize);
        if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
            let path = std::path::PathBuf::from(folder).join(format!(
                "settings-browser-shortcuts-{}-{}x{}.rgba",
                scale, pixels.width, pixels.height
            ));
            std::fs::write(path, &image).unwrap();
        }
    }
}

#[test]
fn browser_shortcut_actions_grow_for_long_custom_translations() {
    use iced::advanced::widget::Id;
    use radiance_browser::ShortcutAction;

    #[derive(Default)]
    struct FocusBounds(Vec<Rectangle>);
    impl Operation for FocusBounds {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, _: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
            self.0.push(bounds);
        }
    }

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let mut editor = Editor::new(
        Preferences::default(),
        Backend::Software,
        Category::Document,
    );
    editor.page = Page::BrowserShortcuts;
    // Both buttons must be available to keyboard navigation.
    editor
        .shortcut_draft
        .edit(ShortcutAction::NewTab, "F7".into());
    let mut catalog = SPANISH.catalog().clone();
    let heights = |catalog: &radiance_desktop::i18n::Catalog| {
        let mut dialog = view(&editor, catalog, *Appearance::Dark.colors(), (&[], false));
        let mut tree = Tree::new(dialog.as_widget());
        let widget = dialog.as_widget_mut();
        let limits = layout::Limits::new(Size::ZERO, Size::new(330.0, 220.0));
        let node = widget.layout(&mut tree, &renderer, &limits);
        let mut controls = FocusBounds::default();
        widget.operate(&mut tree, Layout::new(&node), &renderer, &mut controls);
        let [.., reset, apply] = controls.0.as_slice() else {
            panic!("missing shortcut actions");
        };
        [reset.height, apply.height]
    };
    let original = heights(&catalog);
    catalog.browser_shortcuts_defaults =
        "Restablecer todas las combinaciones de teclas predeterminadas del navegador integrado"
            .into();
    catalog.browser_shortcuts_apply =
        "Guardar las combinaciones de teclas personalizadas para la navegación integrada".into();
    let wrapped = heights(&catalog);
    assert!(wrapped[0] > original[0] && wrapped[1] > original[1]);
}
