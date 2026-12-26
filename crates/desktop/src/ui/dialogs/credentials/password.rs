use super::{PASSWORD_FIELD, USERNAME_FIELD};
use crate::{
    app::Message,
    color,
    ui::{
        dialogs::{
            flat_input,
            picker_icons::Glyph,
            text_context::{Access, text_context},
        },
        interaction::{Role, Semantic, control, describe},
        style::control_border,
        views::control_style,
    },
};
use iced::{
    Element, Event, Length, Padding, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, InputMethod, Layout, Shell, Widget, clipboard, input_method, layout, mouse,
        renderer,
        widget::{Operation, Tree},
    },
    touch,
    widget::{Tooltip, button, container, stack, text, tooltip},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

const ACTION_WIDTH: f32 = 32.0;
const ACTION_INSET: f32 = 3.0;
const TEXT_GUTTER: f32 = 7.0;

pub(super) fn username_field(
    username: &str,
    editable: bool,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let input = flat_input(catalog.dialog_auth_username.as_ref(), username, colors)
        .id(USERNAME_FIELD)
        .on_input_maybe(editable.then_some(Message::SiteUsernameChanged))
        .on_submit_maybe(editable.then_some(Message::SiteFocusPassword));
    let mut semantic = Semantic::new(
        USERNAME_FIELD,
        Role::TextInput,
        catalog.dialog_auth_username.as_ref(),
    );
    semantic.disabled = !editable;
    describe(
        text_context(
            Element::new(CredentialInput {
                inner: input.into(),
                password: false,
                notify_site_focus: true,
                editable,
            }),
            username,
            catalog,
            colors,
            if editable {
                Access::Editable
            } else {
                Access::ReadOnly
            },
        ),
        semantic,
    )
}

pub(super) fn field(
    password: &str,
    revealed: bool,
    editable: bool,
    can_submit: bool,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let input = flat_input(catalog.dialog_auth_password.as_ref(), password, colors)
        .id(PASSWORD_FIELD)
        .padding(Padding {
            top: 9.0,
            right: ACTION_WIDTH + ACTION_INSET + TEXT_GUTTER,
            bottom: 9.0,
            left: 11.0,
        })
        .secure(!revealed)
        .on_input_maybe(editable.then_some(Message::SitePasswordChanged))
        .on_submit_maybe(can_submit.then_some(Message::SubmitSiteCredentials));
    let glyph = visibility_glyph(revealed);
    let hint = if revealed {
        catalog.dialog_auth_hide_password.clone()
    } else {
        catalog.dialog_auth_show_password.clone()
    };
    let action = editable.then_some(Message::ToggleSitePassword);
    let toggle = control(
        button(container(glyph.text(18.0).color(color(colors.action))).center(Length::Fill))
            .width(ACTION_WIDTH)
            .height(ACTION_WIDTH)
            .padding(0)
            .style(move |_, state| control_style(colors, state, false)),
        action,
        Semantic::new(
            "site.credentials.password-visibility",
            Role::Button,
            hint.as_ref(),
        ),
        colors,
    );
    let toggle = Tooltip::new(toggle, text(hint).size(13), tooltip::Position::Left)
        .gap(5.0)
        .padding(6.0)
        .style(move |_| password_hint_style(colors));
    let mut semantic = Semantic::new(
        PASSWORD_FIELD,
        Role::PasswordInput,
        catalog.dialog_auth_password.as_ref(),
    );
    semantic.disabled = !editable;
    stack![
        describe(
            text_context(
                Element::new(CredentialInput {
                    inner: input.into(),
                    password: true,
                    notify_site_focus: true,
                    editable,
                }),
                password,
                catalog,
                colors,
                if editable {
                    Access::Private
                } else {
                    Access::PrivateReadOnly
                },
            ),
            semantic,
        ),
        container(toggle)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_right(Length::Fill)
            .center_y(Length::Fill)
            .padding(Padding::new(0.0).right(ACTION_INSET)),
    ]
    .width(Length::Fill)
    .into()
}

fn password_hint_style(colors: Colors) -> container::Style {
    container::Style {
        text_color: Some(color(colors.text)),
        background: Some(color(colors.background).into()),
        border: control_border(color(colors.rule), 1.0),
        snap: true,
        ..container::Style::default()
    }
}

fn visibility_glyph(revealed: bool) -> Glyph {
    if revealed { Glyph::Eye } else { Glyph::Eyelid }
}

/// Revealing is a display choice only. Preserve the secure IME hint and never
/// let the inner editor export the value via either system clipboard.
struct CredentialInput<'a> {
    inner: Element<'a, Message>,
    password: bool,
    notify_site_focus: bool,
    editable: bool,
}

/// Prevent an editor from copying or cutting a credential to the clipboard.
pub(crate) fn private_field<'a>(
    input: iced::widget::TextInput<'a, Message>,
    value: &str,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    text_context(
        Element::new(CredentialInput {
            inner: input.into(),
            password: true,
            notify_site_focus: false,
            editable: true,
        }),
        value,
        catalog,
        colors,
        Access::Private,
    )
}

struct ReadOnlyClipboard<'a>(&'a dyn Clipboard);

impl Clipboard for ReadOnlyClipboard<'_> {
    fn read(&self, kind: clipboard::Kind) -> Option<String> {
        self.0.read(kind)
    }

    fn write(&mut self, _kind: clipboard::Kind, _contents: String) {}
}

impl Widget<Message, Theme, Renderer> for CredentialInput<'_> {
    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.inner.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
        if !self.editable {
            // A busy prompt cannot retain the old editor's keyboard focus.
            // This child is always the actual Iced TextInput.
            type State = iced::widget::text_input::State<
                <Renderer as iced::advanced::text::Renderer>::Paragraph,
            >;
            tree.children[0].state.downcast_mut::<State>().unfocus();
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.inner
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.editable {
            self.inner
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let mut messages = Vec::new();
        let mut local = Shell::new(&mut messages);
        let mut protected_clipboard = ReadOnlyClipboard(clipboard);
        let clipboard: &mut dyn Clipboard = if self.password {
            &mut protected_clipboard
        } else {
            clipboard
        };
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut local,
            viewport,
        );
        if self.password
            && let InputMethod::Enabled { purpose, .. } = local.input_method_mut()
        {
            *purpose = input_method::Purpose::Secure;
        }
        let chose_input = local.is_event_captured()
            && cursor.is_over(layout.bounds())
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                    | Event::Touch(touch::Event::FingerPressed { .. })
            );
        shell.merge(local, std::convert::identity);
        if chose_input && self.notify_site_focus {
            // A sibling later in the column may not see an already-captured
            // click, so clear its focus without disturbing the chosen input.
            shell.publish(Message::SiteFieldPressed {
                password: self.password,
            });
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.inner.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Pixels, Point,
        advanced::{
            renderer::Headless,
            widget::{Id, Operation, operation::Focusable},
        },
        futures::FutureExt,
        keyboard::{self, key},
    };
    use radiance_desktop::theme::Appearance;

    struct FocusVisibility;
    impl Operation for FocusVisibility {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, focus: &mut dyn Focusable) {
            if id == Some(&Id::new("site.credentials.password-visibility")) {
                focus.focus();
            } else {
                focus.unfocus();
            }
        }
    }

    #[test]
    fn password_icon_describes_current_visibility() {
        assert!(matches!(visibility_glyph(false), Glyph::Eyelid));
        assert!(matches!(visibility_glyph(true), Glyph::Eye));
    }

    #[test]
    fn eye_hint_has_an_opaque_box_and_stays_left_of_the_eye() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        for colors in [*Appearance::Dark.colors(), *Appearance::Light.colors()] {
            let style = password_hint_style(colors);
            assert_eq!(style.background, Some(color(colors.background).into()));
            assert_eq!(style.text_color, Some(color(colors.text)));
            assert_eq!(style.border.width, 1.0);
            assert_eq!(style.border.color, color(colors.rule));
            assert_eq!(style.border.radius, 0.0.into());
        }
        for (width, revealed) in [(155.0, false), (380.0, true)] {
            let colors = *Appearance::Dark.colors();
            let mut element = field(
                "",
                revealed,
                true,
                false,
                radiance_desktop::i18n::Language::Spanish.catalog(),
                colors,
            );
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let viewport = Rectangle::with_size(Size::new(width + 100.0, 130.0));
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 60.0)),
            );
            let layout = Layout::new(&node);
            let eye = layout
                .children()
                .nth(1)
                .unwrap()
                .children()
                .next()
                .unwrap()
                .bounds();
            let cursor = Point::new(eye.x + 8.0, eye.y + 8.0);
            widget.update(
                &mut tree,
                &Event::Mouse(mouse::Event::CursorMoved { position: cursor }),
                layout,
                mouse::Cursor::Available(cursor),
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut Vec::new()),
                &viewport,
            );
            let translate_x = 50.0;
            let mut overlay = widget
                .overlay(
                    &mut tree,
                    layout,
                    &renderer,
                    &viewport,
                    iced::Vector::new(translate_x, 25.0),
                )
                .expect("tooltip on hover");
            let tooltip = overlay.as_overlay_mut().layout(&renderer, viewport.size());
            fn contains_box(node: &layout::Node, viewport: Rectangle, eye_x: f32) -> bool {
                let bounds = node.bounds();
                let near = |a: f32, b: f32| (a - b).abs() < 0.01;
                // Text metrics depend on the available fonts. Assert the
                // geometry of the padded box, not a fixed label width.
                (bounds.x >= viewport.x
                    && bounds.y >= viewport.y
                    && bounds.y + bounds.height <= viewport.y + viewport.height
                    && near(bounds.x + bounds.width + 5.0, eye_x)
                    && node.children().iter().any(|child| {
                        let text = child.bounds();
                        text.width > 0.0
                            && text.height > 0.0
                            && near(text.x, 6.0)
                            && near(text.y, 6.0)
                            && near(bounds.width, text.width + 12.0)
                            && near(bounds.height, text.height + 12.0)
                    }))
                    || node
                        .children()
                        .iter()
                        .any(|child| contains_box(child, viewport, eye_x))
            }
            assert!(
                contains_box(&tooltip, viewport, eye.x + translate_x),
                "{tooltip:?}"
            );
        }
    }

    #[test]
    fn password_eye_stays_inside_the_field_and_works_with_mouse_and_keyboard() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let colors = *Appearance::Dark.colors();
        let password = "long-fixture-password-".repeat(40);
        for (width, revealed) in [(155.0, false), (312.0, true)] {
            let mut element = field(
                &password,
                revealed,
                true,
                true,
                radiance_desktop::i18n::Language::Spanish.catalog(),
                colors,
            );
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let size = Size::new(width, 90.0);
            let viewport = Rectangle::with_size(size);
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let layout = Layout::new(&node);
            let input = layout.children().next().unwrap();
            let text = input.children().next().unwrap().bounds();
            let eye = layout
                .children()
                .nth(1)
                .unwrap()
                .children()
                .next()
                .unwrap()
                .bounds();
            assert!(
                eye.width == ACTION_WIDTH && eye.height == ACTION_WIDTH,
                "{eye:?}"
            );
            assert!(eye.x + eye.width <= input.bounds().x + input.bounds().width);
            assert!(
                eye.y >= input.bounds().y
                    && eye.y + eye.height <= input.bounds().y + input.bounds().height
            );
            assert!(text.x + text.width + TEXT_GUTTER <= eye.x);

            let mut messages = Vec::new();
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                widget.update(
                    &mut tree,
                    &Event::Mouse(event),
                    layout,
                    mouse::Cursor::Available(Point::new(eye.x + 8.0, eye.y + 8.0)),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
            }
            assert!(matches!(messages.as_slice(), [Message::ToggleSitePassword]));
            widget.operate(&mut tree, layout, &renderer, &mut FocusVisibility);
            messages.clear();
            widget.update(
                &mut tree,
                &Event::Keyboard(keyboard::Event::KeyPressed {
                    wayland_keyboard: None,
                    key: keyboard::Key::Named(key::Named::Space),
                    modified_key: keyboard::Key::Named(key::Named::Space),
                    physical_key: key::Physical::Code(key::Code::Space),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::empty(),
                    text: Some(" ".into()),
                    repeat: false,
                }),
                layout,
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(matches!(messages.as_slice(), [Message::ToggleSitePassword]));
        }
    }

    #[test]
    fn switching_credentials_with_mouse_leaves_one_active_field() {
        #[derive(Default)]
        struct Focused(Vec<Id>);
        impl Operation for Focused {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }
            fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
                if state.is_focused()
                    && let Some(id) = id
                {
                    self.0.push(id.clone());
                }
            }
        }
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let colors = *Appearance::Dark.colors();
        let mut form: Element<'_, Message> = iced::widget::column![
            username_field(
                "demo",
                true,
                radiance_desktop::i18n::Language::Spanish.catalog(),
                colors
            ),
            field(
                "fixture",
                false,
                true,
                true,
                radiance_desktop::i18n::Language::Spanish.catalog(),
                colors
            ),
        ]
        .spacing(9)
        .into();
        let mut tree = Tree::new(form.as_widget());
        let widget = form.as_widget_mut();
        let size = Size::new(360.0, 120.0);
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        let layout = Layout::new(&node);
        for (index, id, password) in [
            (1, PASSWORD_FIELD, true),
            (0, USERNAME_FIELD, false),
            (1, PASSWORD_FIELD, true),
        ] {
            let bounds = layout.children().nth(index).unwrap().bounds();
            let cursor = mouse::Cursor::Available(Point::new(bounds.x + 14.0, bounds.y + 12.0));
            let mut messages = Vec::new();
            widget.update(
                &mut tree,
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                layout,
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &Rectangle::with_size(size),
            );
            assert!(
                matches!(messages.as_slice(), [Message::SiteFieldPressed { password: chosen }] if *chosen == password)
            );
            widget.operate(
                &mut tree,
                layout,
                &renderer,
                &mut crate::ui::dialogs::credentials::clear_other_field(password),
            );
            let mut focused = Focused::default();
            widget.operate(&mut tree, layout, &renderer, &mut focused);
            assert_eq!(focused.0, vec![Id::new(id)]);
        }
    }

    #[test]
    fn password_role_and_public_name_survive_reveal_without_exporting_credentials() {
        #[derive(Default)]
        struct Metadata {
            fields: Vec<Semantic>,
            focused: Vec<Id>,
        }
        impl Operation for Metadata {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }
            fn custom(&mut self, _: Option<&Id>, _: Rectangle, payload: &mut dyn std::any::Any) {
                if let Some(semantic) = payload.downcast_ref::<Semantic>() {
                    self.fields.push(semantic.clone());
                }
            }
            fn focusable(&mut self, id: Option<&Id>, _: Rectangle, focus: &mut dyn Focusable) {
                if focus.is_focused()
                    && let Some(id) = id
                {
                    self.focused.push(id.clone());
                }
            }
        }
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let colors = *Appearance::Dark.colors();
        let catalog = radiance_desktop::i18n::Language::Spanish.catalog();
        for (revealed, editable) in [(false, true), (true, true), (false, false), (true, false)] {
            let mut form: Element<'_, Message> = iced::widget::column![
                username_field("secret-fixture-user", editable, catalog, colors),
                field(
                    "secret-fixture-password",
                    revealed,
                    editable,
                    editable,
                    catalog,
                    colors
                ),
            ]
            .into();
            let mut tree = Tree::new(form.as_widget());
            let widget = form.as_widget_mut();
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(360.0, 120.0)),
            );
            let layout = Layout::new(&node);
            let mut focus =
                iced::advanced::widget::operation::focusable::focus::<()>(Id::new(PASSWORD_FIELD));
            widget.operate(&mut tree, layout, &renderer, &mut focus);
            let mut metadata = Metadata::default();
            widget.operate(&mut tree, layout, &renderer, &mut metadata);
            assert_eq!(
                metadata.focused,
                if editable {
                    vec![Id::new(PASSWORD_FIELD)]
                } else {
                    vec![]
                }
            );
            for (id, role, name) in [
                (
                    USERNAME_FIELD,
                    Role::TextInput,
                    catalog.dialog_auth_username.as_ref(),
                ),
                (
                    PASSWORD_FIELD,
                    Role::PasswordInput,
                    catalog.dialog_auth_password.as_ref(),
                ),
                (
                    "site.credentials.password-visibility",
                    Role::Button,
                    if revealed {
                        catalog.dialog_auth_hide_password.as_ref()
                    } else {
                        catalog.dialog_auth_show_password.as_ref()
                    },
                ),
            ] {
                let field = metadata
                    .fields
                    .iter()
                    .find(|field| field.id == Id::new(id))
                    .expect("field metadata");
                assert_eq!(field.role, role);
                assert_eq!(field.name, name);
                assert_eq!(field.disabled, !editable);
                assert!(field.public_value.is_none());
            }
            assert!(
                metadata
                    .fields
                    .iter()
                    .all(|field| !field.name.contains("secret-fixture"))
            );
        }
    }

    #[test]
    fn private_input_can_paste_but_cannot_write_to_either_clipboard() {
        struct TestClipboard;
        impl Clipboard for TestClipboard {
            fn read(&self, _kind: clipboard::Kind) -> Option<String> {
                Some("incoming".into())
            }
            fn write(&mut self, _kind: clipboard::Kind, _contents: String) {
                panic!("secret clipboard write")
            }
        }
        let mut filtered = ReadOnlyClipboard(&TestClipboard);
        for kind in [clipboard::Kind::Primary, clipboard::Kind::Standard] {
            filtered.write(kind, "fixture-secret".into());
            assert_eq!(filtered.read(kind).as_deref(), Some("incoming"));
        }
    }
}
