use super::{
    add_download::{add_form, batch_link_label, form_field},
    controls::{ACTION_HEIGHT, ACTION_WIDTH, dialog_actions, dialog_button},
    properties::properties_actions,
};
use crate::app::{Draft, Message};
use crate::profile::preferences::Preferences;
use iced::{Element, Pixels, widget::Space};
use iced::{
    Font, Renderer, Size,
    advanced::{layout, renderer::Headless, widget::Tree},
    futures::FutureExt,
};
use radiance_desktop::i18n::Language;
use radiance_desktop::theme::Appearance;

#[test]
fn compact_form_fields_give_the_entire_width_to_the_input() {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    for compact in [false, true] {
        let mut field = form_field(
            "Descripción",
            Space::new().height(38).into(),
            *Appearance::Dark.colors(),
            compact,
        );
        let mut tree = Tree::new(field.as_widget());
        let node = field.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(250.0, 200.0)),
        );
        let input = node.children()[1].bounds();
        if compact {
            assert_eq!(input.width, 250.0);
            assert!(input.y >= node.children()[0].bounds().height);
        } else {
            assert_eq!(input.x, 114.0);
        }
    }
}

#[test]
fn properties_keeps_all_actions_reachable_at_the_panel_width() {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer must initialize without a display");
    for language in [Language::Spanish, Language::English] {
        // The properties panel is 570 px wide including 22 px padding
        // on each side, even when the application has ample room.
        for width in [526.0, 300.0, 250.0] {
            let mut footer = properties_actions(
                language.clone(),
                *Appearance::Dark.colors(),
                true,
                true,
                true,
                true,
                true,
            );
            let mut tree = Tree::new(footer.as_widget());
            let node = footer.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 400.0)),
            );
            assert_eq!(node.children().len(), 5);
            assert!(node.size().height > ACTION_HEIGHT);
            for button in node.children() {
                let bounds = button.bounds();
                assert_eq!(bounds.width, ACTION_WIDTH);
                assert_eq!(bounds.height, ACTION_HEIGHT);
                assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= width);
                assert!(bounds.y >= 0.0 && bounds.y + bounds.height <= node.size().height);
            }
        }
    }
}

#[test]
fn batch_row_label_does_not_disclose_credentials_or_query() {
    assert_eq!(
        batch_link_label("https://user:pass@example.test/releases/file.zip?token=abc#download"),
        "https://example.test/releases/file.zip",
    );
    assert_eq!(
        batch_link_label("https://example.test/notes\u{2066}-2026"),
        "https://example.test/notes�-2026"
    );
    assert_eq!(
        batch_link_label("https://example.test/path@name"),
        "https://example.test/path@name",
    );
}

#[test]
fn batch_editor_preserves_the_confirmation_footer_in_a_compact_dialog() {
    use iced::{
        Font, Renderer, Size,
        advanced::{Layout, layout, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    let mut draft = Draft::default();
    draft.url = "https://example.test/alpha.zip\nnot a link\nhttps://example.test/alpha.zip".into();
    draft.schedule_available = true;
    draft.enable_batch();
    let counts = draft.batch_summary();
    assert_eq!((counts.valid, counts.invalid, counts.duplicates), (1, 1, 1));
    let prefs = Preferences::default();
    let size = Size::new(330.0, 220.0);
    let mut element = add_form(
        &draft,
        &prefs,
        None,
        Language::Spanish,
        *radiance_desktop::theme::Appearance::Dark.colors(),
        true,
        size.height,
        false,
    );
    let mut tree = Tree::new(element.as_widget());
    let geometry = element.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(Size::ZERO, size),
    );
    let modal = Layout::new(&geometry);
    let panel = modal.children().next().unwrap();
    let bounded = panel.children().next().unwrap();
    let column = bounded.children().next().unwrap();
    let footer = column.children().nth(1).unwrap().bounds();
    assert!(
        footer.height >= 25.0 && footer.y + footer.height <= size.height,
        "{footer:?}"
    );

    use iced::advanced::widget::{Id, Operation, operation::TextInput};
    #[derive(Default)]
    struct BatchInput(Option<iced::Rectangle>);
    impl Operation for BatchInput {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn text_input(&mut self, id: Option<&Id>, bounds: iced::Rectangle, _: &mut dyn TextInput) {
            if id == Some(&Id::new(super::BATCH_LINK_FIELD)) {
                self.0 = Some(bounds);
            }
        }
    }
    let body = column.children().next().unwrap().bounds();
    let mut input = BatchInput::default();
    element
        .as_widget_mut()
        .operate(&mut tree, modal, &renderer, &mut input);
    let input = input.0.expect("batch link field");
    assert!(
        input.y >= body.y && input.y + input.height <= body.y + body.height,
        "the first batch field must be visible: {input:?} in {body:?}"
    );

    let desktop = Size::new(1120.0, 900.0);
    let mut element = add_form(
        &draft,
        &prefs,
        None,
        Language::Spanish,
        *radiance_desktop::theme::Appearance::Dark.colors(),
        false,
        desktop.height,
        false,
    );
    let mut tree = Tree::new(element.as_widget());
    let geometry = element.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(Size::ZERO, desktop),
    );
    let modal = Layout::new(&geometry);
    let height = modal.children().next().unwrap().bounds().height;
    assert!(height > 250.0 && height < 540.0, "{height}");
}

#[test]
fn modal_actions_wrap_at_200_percent_without_shrinking_buttons() {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    for (width, expected_rows) in [(250.0, 2.0), (475.0, 1.0)] {
        let mut footer = dialog_actions([
            dialog_button("Cerrar", *Appearance::Dark.colors()),
            dialog_button("Iniciar descarga", *Appearance::Dark.colors()),
        ]);
        let mut tree = Tree::new(footer.as_widget());
        let node = footer.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(width, 150.0)),
        );
        assert_eq!(
            node.size().height,
            ACTION_HEIGHT * expected_rows + 8.0 * (expected_rows - 1.0)
        );
        assert_eq!(node.children().len(), 2);
        for button in node.children() {
            let bounds = button.bounds();
            assert_eq!(bounds.width, ACTION_WIDTH);
            assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= width);
            assert!(bounds.y + bounds.height <= node.size().height);
        }
    }
}

#[test]
fn copy_link_button_label_fits_in_one_line_with_the_software_renderer() {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("software renderer must initialize without a display");
    for (language, expected) in [
        (Language::Spanish, "Copiar enlace"),
        (Language::English, "Copy link"),
    ] {
        let label = &language.catalog().copy_original_link;
        assert_eq!(label.as_ref(), expected);
        for width in [112.0, ACTION_WIDTH] {
            let mut element: Element<'_, Message> =
                dialog_button(label.clone(), *Appearance::Dark.colors()).into();
            let widget = element.as_widget_mut();
            let node = widget.layout(
                &mut Tree::new(&*widget),
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, ACTION_HEIGHT)),
            );
            let mut content = &node;
            while let Some(first) = content.children().first() {
                content = first;
            }
            assert!(
                content.size().height <= 20.0,
                "button label wrapped at {width}px: {label}: {:?}",
                content.size()
            );
        }
    }
}

#[test]
fn browser_download_status_does_not_change_the_modal_or_destination_position() {
    use iced::{
        Font, Pixels, Rectangle, Renderer, Size,
        advanced::{
            Layout, layout,
            renderer::Headless,
            widget::{Id, Operation, Tree, operation::TextInput},
        },
        futures::FutureExt,
    };
    #[derive(Default)]
    struct Destination(Option<Rectangle>);
    impl Operation for Destination {
        fn traverse(&mut self, walk: &mut dyn FnMut(&mut dyn Operation)) {
            walk(self);
        }
        fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn TextInput) {
            if id == Some(&Id::new(super::DESTINATION_FIELD)) {
                self.0 = Some(bounds);
            }
        }
    }
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .unwrap();
    let prefs = Preferences::default();
    for size in [Size::new(1110., 720.), Size::new(480., 650.)] {
        let mut draft = Draft::default();
        draft.url = "https://example.test/file".into();
        draft.destination = "/fixture/amethyst.png".into();
        draft.browser_filename = Some("amethyst.png".into());
        draft.schedule_available = true;
        let mut previous = None;
        let mut previous_field = None;
        for (checking, issue) in [
            (false, None),
            (true, None),
            (
                false,
                Some((radiance_core::download::Failure::DestinationExists, None)),
            ),
            (
                false,
                Some((
                    radiance_core::download::Failure::SourceUnavailable,
                    Some(crate::runtime::Diagnostic::HttpStatus(429)),
                )),
            ),
        ] {
            draft.initial_issue = issue;
            let mut element = add_form(
                &draft,
                &prefs,
                None,
                Language::Spanish,
                *radiance_desktop::theme::Appearance::Dark.colors(),
                size.width < 500.,
                size.height,
                checking,
            );
            let mut tree = Tree::new(element.as_widget());
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, size),
            );
            let layout = Layout::new(&node);
            let panel = layout.children().next().unwrap().bounds();
            if let Some(previous) = previous {
                assert_eq!(panel, previous, "modal geometry changed");
            }
            previous = Some(panel);
            let mut dest = Destination::default();
            element
                .as_widget_mut()
                .operate(&mut tree, layout, &renderer, &mut dest);
            if checking {
                assert!(dest.0.is_none(), "checking form must not receive input");
            } else {
                let dest = dest.0.expect("destination field");
                if let Some(previous) = previous_field {
                    assert_eq!(dest, previous, "destination moved");
                }
                previous_field = Some(dest);
            }
        }
    }
}
