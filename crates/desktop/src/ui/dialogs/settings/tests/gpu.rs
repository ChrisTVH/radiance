//! GPU selection in the complete settings dialog for supported and light builds.
use super::*;
use iced::advanced::widget::{
    Id,
    operation::{Outcome, Scrollable},
};

#[test]
fn browser_gpu_option_fits_wide_and_scaled_dialogs_when_available() {
    #[derive(Default)]
    struct Geometry {
        viewport: Option<Rectangle>,
        section: Option<Rectangle>,
        controls: Vec<Rectangle>,
    }
    impl Operation for Geometry {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
            if id == Some(&Id::new("radiance.browser-gpu.section")) {
                self.section = Some(bounds);
            }
        }
        fn scrollable(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            _: Rectangle,
            _: iced::Vector,
            _: &mut dyn Scrollable,
        ) {
            if id == Some(&Id::new(crate::ui::dialogs::settings::OPTIONS_SCROLL)) {
                self.viewport = Some(bounds);
            }
        }
        fn focusable(&mut self, _: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
            self.controls.push(bounds);
        }
    }

    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let mut editor = Editor::new(
        Preferences::default(),
        Backend::Software,
        Category::Document,
    );
    editor.page = Page::Performance;
    for enabled in [true, false] {
        editor.values.browser_enabled = enabled;
        for language in [Language::English, Language::Spanish] {
            let catalog = language.catalog();
            for (size, scale) in [
                (Size::new(1110.0, 720.0), 1.0),
                (Size::new(330.0, 220.0), 2.0),
            ] {
                let mut dialog = view(&editor, catalog, *Appearance::Dark.colors(), (&[], false));
                let mut tree = Tree::new(dialog.as_widget());
                let widget = dialog.as_widget_mut();
                let node =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let mut geometry = Geometry::default();
                widget.operate(&mut tree, Layout::new(&node), &renderer, &mut geometry);
                let expected = enabled
                    && cfg!(all(
                        feature = "browser",
                        feature = "browser-gpu",
                        target_os = "linux"
                    ));
                assert_eq!(geometry.section.is_some(), expected);
                if let Some(section) = geometry.section {
                    let viewport = geometry.viewport.expect("options scroller");
                    assert!(section.height > 40.0);
                    assert!(
                        section.x >= viewport.x
                            && section.x + section.width <= viewport.x + viewport.width + 0.5
                    );
                    assert!(geometry.controls.iter().any(|bounds| bounds.width > 60.0
                        && bounds.x >= section.x
                        && bounds.y >= section.y
                        && bounds.x + bounds.width <= section.x + section.width + 0.5
                        && bounds.y + bounds.height <= section.y + section.height));
                    let layout = Layout::new(&node);
                    let mut reveal =
                        super::super::scroll::RevealForm::new("radiance.browser-gpu.section");
                    widget.operate(&mut tree, layout, &renderer, &mut reveal);
                    if let Outcome::Chain(mut scroll) = reveal.finish() {
                        widget.operate(&mut tree, layout, &renderer, scroll.as_mut());
                    }
                    let colors = *Appearance::Dark.colors();
                    let bounds = Rectangle::with_size(size);
                    widget.update(
                        &mut tree,
                        &Event::Window(iced::window::Event::RedrawRequested(Instant::now())),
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
                    let pixels =
                        Size::new((size.width * scale) as u32, (size.height * scale) as u32);
                    let image = renderer.screenshot(pixels, scale, Color::TRANSPARENT);
                    assert_eq!(image.len(), (pixels.width * pixels.height * 4) as usize);
                    if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                        let locale = if language == Language::Spanish {
                            "es"
                        } else {
                            "en"
                        };
                        let path = std::path::PathBuf::from(folder).join(format!(
                            "settings-browser-gpu-{locale}-{scale}-{}x{}.rgba",
                            pixels.width, pixels.height
                        ));
                        std::fs::write(path, &image).unwrap();
                    }
                }
            }
        }
    }
}
