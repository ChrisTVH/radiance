//! A separate proxy-authentication modal. Only the draft holds editable secrets.

use super::{ProxyAction, ProxySlot};
use crate::{
    app::Message,
    color,
    ui::{
        components::hatched_rule,
        dialogs::{credentials::private_field, flat_input, modal_panel},
        interaction::{Role, Semantic, control, describe},
        views::{HEADING, control_style, flat_scrollbar},
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{button, column, row, scrollable, text},
};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};
use radiance_http::ProxyCredentials;

pub(crate) const USERNAME_FIELD: &str = "proxy-credential-user";
const PASSWORD_FIELD: &str = "proxy-credential-password";

#[derive(Clone, Default)]
pub(crate) struct AuthDraft {
    pub(crate) username: String,
    pub(crate) password: String,
}

impl AuthDraft {
    pub(super) fn valid(&self) -> Option<ProxyCredentials> {
        ProxyCredentials::new(&self.username, &self.password).ok()
    }
}

pub(in crate::ui::dialogs::settings) fn dialog<'a>(
    slot: ProxySlot,
    draft: &'a AuthDraft,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let caption = match slot {
        ProxySlot::Shared => catalog.proxy_credentials.clone(),
        ProxySlot::Http => catalog.proxy_http_route.clone(),
        ProxySlot::Https => catalog.proxy_https_route.clone(),
    };
    let done = draft
        .valid()
        .is_some()
        .then_some(Message::SettingsProxy(ProxyAction::CredentialsDone));
    let action = |id: &'static str, label: LocalizedText, message: Option<Message>| {
        control(
            button(text(label.clone()).size(14).line_height(Pixels(20.0)))
                .padding([7, 12])
                .style(move |_, state| control_style(colors, state, false)),
            message,
            Semantic::new(id, Role::Button, label.as_ref()),
            colors,
        )
    };
    let body = column![
        text(caption.clone()).font(HEADING).size(25),
        hatched_rule(colors),
        text(catalog.proxy_username.clone()).size(14),
        describe(
            private_field(
                flat_input(catalog.proxy_username.as_ref(), &draft.username, colors)
                    .id(USERNAME_FIELD)
                    .on_input(|value| Message::SettingsProxy(ProxyAction::Username(value))),
                &draft.username,
                catalog,
                colors,
            ),
            Semantic::new(
                USERNAME_FIELD,
                Role::TextInput,
                catalog.proxy_username.as_ref()
            ),
        ),
        text(catalog.proxy_password.clone()).size(14),
        describe(
            private_field(
                flat_input(catalog.proxy_password.as_ref(), &draft.password, colors)
                    .id(PASSWORD_FIELD)
                    .secure(true)
                    .on_submit_maybe(done.clone())
                    .on_input(|value| Message::SettingsProxy(ProxyAction::Password(value))),
                &draft.password,
                catalog,
                colors,
            ),
            Semantic::new(
                PASSWORD_FIELD,
                Role::PasswordInput,
                catalog.proxy_password.as_ref()
            ),
        ),
        text(catalog.proxy_session_only.clone())
            .size(13)
            .color(color(colors.muted)),
        text(catalog.proxy_auth_warning.clone())
            .size(13)
            .color(color(colors.muted)),
    ]
    .spacing(7);
    let footer = row![
        action(
            "proxy.credentials.cancel",
            catalog.proxy_cancel.clone(),
            Some(Message::SettingsProxy(ProxyAction::CredentialsCancel))
        ),
        action(
            "proxy.credentials.disable",
            catalog.proxy_auth_disable.clone(),
            Some(Message::SettingsProxy(ProxyAction::CredentialsDisable))
        ),
        action(
            "proxy.credentials.done",
            catalog.proxy_auth_done.clone(),
            done
        ),
    ]
    .spacing(8)
    .width(Length::Fill)
    .wrap()
    .align_x(Alignment::End);

    // Shrink to the form in roomy windows. In short windows the same scroll
    // area contains the footer, so neither the fields nor the actions clip.
    let form = column![body, hatched_rule(colors), footer]
        .spacing(12)
        .width(Length::Fill);
    modal_panel(
        scrollable(form)
            .width(Length::Fill)
            .spacing(4)
            .style(flat_scrollbar(colors))
            .into(),
        colors,
        500,
        ("dialog.proxy-credentials", caption.as_ref()),
    )
}

#[cfg(test)]
mod tests {
    static SPANISH: radiance_desktop::i18n::Language = radiance_desktop::i18n::Language::Spanish;
    use super::*;
    use iced::{
        Font, Rectangle, Renderer, Size, Vector,
        advanced::{
            Layout, layout,
            renderer::Headless,
            widget::{Id, Operation, Tree, operation::Scrollable},
        },
        futures::FutureExt,
    };
    use radiance_desktop::theme::Appearance;

    #[derive(Default)]
    struct ScrollBounds(Option<(Rectangle, Rectangle)>);

    impl Operation<()> for ScrollBounds {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<()>)) {
            visit(self);
        }

        fn scrollable(
            &mut self,
            _id: Option<&Id>,
            bounds: Rectangle,
            content: Rectangle,
            _translation: Vector,
            _state: &mut dyn Scrollable,
        ) {
            self.0 = Some((bounds, content));
        }
    }

    #[test]
    fn proxy_credential_dialog_shrinks_or_scrolls_with_the_available_height() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer");
        let draft = AuthDraft::default();
        for (size, short) in [
            (Size::new(1110.0, 720.0), false),
            (Size::new(330.0, 220.0), true),
        ] {
            let mut dialog = dialog(
                ProxySlot::Http,
                &draft,
                SPANISH.catalog(),
                *Appearance::Dark.colors(),
            );
            let mut tree = Tree::new(dialog.as_widget());
            let widget = dialog.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let mut measured = ScrollBounds::default();
            widget.operate(&mut tree, Layout::new(&node), &renderer, &mut measured);
            let (viewport, body) = measured.0.expect("credential dialog scroll area");
            assert!(viewport.width > 0.0 && viewport.height > 0.0);
            if short {
                assert!(body.height > viewport.height, "{body:?} in {viewport:?}");
                assert!(viewport.y >= 0.0 && viewport.y + viewport.height <= size.height);
            } else {
                assert!((body.height - viewport.height).abs() <= 1.0);
                assert!(viewport.height < 400.0, "{viewport:?}");
            }
        }
    }
}
