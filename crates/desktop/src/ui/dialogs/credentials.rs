mod password;
pub(crate) use password::private_field;

use super::{ACTION_HEIGHT, checkbox, dialog_actions, dialog_button, modal_panel};
use crate::{
    app::{Message, SiteCredentialError, SiteCredentialPrompt},
    color,
    profile::site_rules::SiteRule,
    ui::{
        components::hatched_rule,
        interaction::{Role, Semantic, control},
        views::{HEADING, flat_scrollbar},
    },
};
use iced::{
    Element, Length, Pixels,
    widget::{column, container, responsive, scrollable, text},
};
use radiance_desktop::{
    i18n::{Catalog, Language},
    theme::Colors,
};

pub(crate) const USERNAME_FIELD: &str = "site-credential-user";
pub(crate) const PASSWORD_FIELD: &str = "site-credential-password";

pub(crate) fn clear_other_field(password: bool) -> impl iced::advanced::widget::Operation<()> {
    use iced::{
        Rectangle,
        advanced::widget::{Id, Operation, operation::Focusable},
    };

    struct UnfocusField(Id);
    impl Operation<()> for UnfocusField {
        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            if id == Some(&self.0) {
                state.unfocus();
            }
        }
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<()>)) {
            visit(self);
        }
    }

    // The clicked input already selected its cursor position. Do not refocus
    // it programmatically, which would move the cursor to the end.
    UnfocusField(Id::new(if password {
        USERNAME_FIELD
    } else {
        PASSWORD_FIELD
    }))
}

fn safe_label(value: &str) -> String {
    crate::ui::picker::display(std::ffi::OsStr::new(value))
}

fn scope<'a>(
    origin: &str,
    realm: &str,
    directory: &str,
    catalog: &Catalog,
    colors: Colors,
) -> iced::widget::Column<'a, Message> {
    let mut detail =
        column![text(safe_label(origin)).size(17).color(color(colors.text))].spacing(4);
    if !realm.is_empty() {
        detail = detail.push(
            text(radiance_desktop::i18n::render(
                catalog.dialog_auth_realm_label.as_ref(),
                &[("realm", &safe_label(realm))],
            ))
            .size(13)
            .color(color(colors.muted)),
        );
    }
    if directory != "/" {
        detail = detail.push(
            text(radiance_desktop::i18n::render(
                catalog.dialog_auth_directory_label.as_ref(),
                &[("directory", &safe_label(directory))],
            ))
            .size(13)
            .color(color(colors.muted)),
        );
    }
    detail
}

pub(crate) fn prompt<'a>(
    prompt: &'a SiteCredentialPrompt,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    responsive(move |viewport| {
        let catalog = language.catalog();
        let editable = !prompt.busy();
        let can_submit = editable && !prompt.username.is_empty();
        let mut body = column![
            text(catalog.dialog_auth_sign_in_to_download.clone())
                .font(HEADING)
                .size(25),
            hatched_rule(colors),
            scope(
                prompt.origin(),
                prompt.realm(),
                prompt.directory(),
                catalog,
                colors
            ),
            password::username_field(&prompt.username, editable, catalog, colors),
            password::field(
                &prompt.password,
                prompt.reveal_password,
                editable,
                can_submit,
                catalog,
                colors
            ),
        ]
        .spacing(9)
        .width(Length::Fill);
        let remember = Message::SiteRememberSessionChanged(!prompt.remember_session);
        let remember_action = editable.then_some(remember.clone());
        body = body.push(control(
            checkbox(
                catalog.dialog_auth_remember_during_this_session.clone(),
                prompt.remember_session,
                remember,
                colors,
            ),
            remember_action,
            Semantic::new(
                "site.credentials.remember-session",
                Role::CheckBox,
                catalog.dialog_auth_remember_during_this_session.as_ref(),
            )
            .checked(prompt.remember_session),
            colors,
        ));
        if prompt.can_save {
            let remember = Message::SiteRememberChanged(!prompt.remember);
            let remember_action = editable.then_some(remember.clone());
            body = body.push(control(
                checkbox(
                    catalog
                        .dialog_auth_save_password_in_the_system_keyring
                        .clone(),
                    prompt.remember,
                    remember,
                    colors,
                ),
                remember_action,
                Semantic::new(
                    "site.credentials.remember-keyring",
                    Role::CheckBox,
                    catalog
                        .dialog_auth_save_password_in_the_system_keyring
                        .as_ref(),
                )
                .checked(prompt.remember),
                colors,
            ));
        }
        if prompt.has_saved {
            body = body.push(control(
                dialog_button(catalog.dialog_auth_use_saved_password.clone(), colors)
                    .width(Length::Fill),
                editable.then_some(Message::UseSavedSiteCredentials),
                Semantic::new(
                    "site.credentials.use-saved",
                    Role::Button,
                    catalog.dialog_auth_use_saved_password.as_ref(),
                ),
                colors,
            ));
        }
        let info = if prompt.busy() {
            Some((
                catalog.dialog_auth_checking_credentials.clone(),
                colors.muted,
            ))
        } else if let Some(error) = &prompt.error {
            let message = match error {
                SiteCredentialError::Invalid => catalog.dialog_auth_invalid_credentials.clone(),
                SiteCredentialError::Rejected => catalog.dialog_auth_credentials_rejected.clone(),
                SiteCredentialError::Unavailable => catalog.dialog_auth_keyring_unavailable.clone(),
                SiteCredentialError::Capacity => catalog.dialog_auth_capacity_error.clone(),
                SiteCredentialError::VerificationFailed => {
                    catalog.dialog_auth_verification_failed.clone()
                }
            };
            Some((message, colors.error))
        } else if !prompt.remember {
            let hint = if prompt.remember_session {
                catalog.dialog_auth_not_saved_to_disk.clone()
            } else {
                catalog.dialog_auth_for_this_download_only.clone()
            };
            Some((hint, colors.muted))
        } else {
            None
        };
        // Keep the information line and option rows at a constant height.
        // Otherwise a fast rejection can look like dismissing and reopening
        // the panel as it recenters between these three states.
        let (message, shade) = info.unwrap_or(("".into(), colors.muted));
        body = body.push(
            container(
                text(message)
                    .size(13)
                    .line_height(Pixels(16.0))
                    .color(color(shade)),
            )
            .width(Length::Fill)
            .height(48),
        );
        // Footer stays outside the scrolling content, including narrow windows
        // where the buttons wrap into two rows.
        let footer_height = if viewport.width < 356.0 {
            ACTION_HEIGHT * 2.0 + 8.0
        } else {
            ACTION_HEIGHT
        };
        let body = container(
            scrollable(body)
                .style(flat_scrollbar(colors))
                .width(Length::Fill),
        )
        .max_height((viewport.height - 76.0 - footer_height - 8.0).max(0.0));
        let footer = dialog_actions([
            control(
                dialog_button(catalog.dismiss.clone(), colors),
                Some(Message::CloseSiteCredentials),
                Semantic::new(
                    "site.credentials.dismiss",
                    Role::Button,
                    catalog.dismiss.as_ref(),
                ),
                colors,
            ),
            control(
                dialog_button(catalog.dialog_auth_sign_in.clone(), colors),
                can_submit.then_some(Message::SubmitSiteCredentials),
                Semantic::new(
                    "site.credentials.submit",
                    Role::Button,
                    catalog.dialog_auth_sign_in.as_ref(),
                ),
                colors,
            ),
        ]);
        modal_panel(
            column![body, footer].spacing(8).width(Length::Fill).into(),
            colors,
            480,
            (
                "dialog.site-credentials",
                catalog.dialog_auth_sign_in_to_download.as_ref(),
            ),
        )
    })
    .into()
}

pub(super) fn settings<'a>(
    rules: &'a [SiteRule],
    error: bool,
    catalog: &radiance_desktop::i18n::Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut content = column![
        text(catalog.dialog_auth_saved_credentials.clone())
            .font(HEADING)
            .size(25),
        text(catalog.dialog_auth_saved_credentials_hint.clone())
            .size(14)
            .line_height(Pixels(20.0)),
    ]
    .spacing(10);
    if error {
        content = content.push(
            text(catalog.dialog_auth_credentials_update_failed.clone())
                .size(14)
                .color(color(colors.error)),
        );
    }
    if rules.is_empty() {
        content = content.push(
            text(catalog.dialog_auth_no_saved_site_credentials.clone())
                .size(14)
                .color(color(colors.muted)),
        );
    }
    for (index, rule) in rules.iter().enumerate() {
        content = content.push(hatched_rule(colors)).push(
            column![
                scope(&rule.origin, &rule.realm, &rule.directory, catalog, colors),
                text(catalog.dialog_auth_system_keyring.clone())
                    .size(13)
                    .color(color(colors.muted)),
                control(
                    dialog_button(catalog.dialog_auth_forget.clone(), colors),
                    Some(Message::ForgetSiteCredentials(rule.id.clone())),
                    // The internal rule ID preserves the action's identity across
                    // reordering; the public label reveals no site or account.
                    Semantic::new(
                        format!("site.credentials.forget.{}", rule.id),
                        Role::Button,
                        format!("{} ({})", catalog.dialog_auth_forget, index + 1),
                    ),
                    colors,
                ),
            ]
            .spacing(5),
        );
    }
    content.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Event, Font, Point, Rectangle, Renderer, Size,
        advanced::{
            Layout, Shell, clipboard, layout, mouse,
            renderer::Headless,
            widget::{Id, Operation, Tree, operation::Focusable},
        },
        futures::FutureExt,
    };
    use radiance_desktop::theme::Appearance;

    #[test]
    fn a_saved_site_has_a_working_forget_button_at_compact_width() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let rules = [SiteRule {
            id: "local-ref".into(),
            origin: "https://example.test".into(),
            realm: "Downloads".into(),
            directory: "/private/".into(),
            username: "local-account".into(),
        }];
        let colors = *Appearance::Dark.colors();
        let mut element = settings(&rules, false, Language::Spanish.catalog(), colors);
        let mut state = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let size = Size::new(255.0, 390.0);
        let viewport = Rectangle::with_size(size);
        let node = widget.layout(
            &mut state,
            &renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        let layout = Layout::new(&node);
        let details = layout.children().last().unwrap();
        let button = details.children().last().unwrap().bounds();
        assert!(button.width > 50.0 && button.height > 30.0);
        assert!(button.x + button.width <= size.width && button.y + button.height <= size.height);
        let cursor = mouse::Cursor::Available(Point::new(button.x + 8.0, button.y + 8.0));
        let mut messages = Vec::new();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            widget.update(
                &mut state,
                &Event::Mouse(event),
                layout,
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        assert!(
            matches!(messages.as_slice(), [Message::ForgetSiteCredentials(id)] if id == "local-ref")
        );
        #[derive(Default)]
        struct Metadata {
            semantics: Vec<Semantic>,
            focused: bool,
        }
        impl Operation for Metadata {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }
            fn custom(&mut self, _: Option<&Id>, _: Rectangle, payload: &mut dyn std::any::Any) {
                if let Some(semantic) = payload.downcast_ref::<Semantic>() {
                    self.semantics.push(semantic.clone());
                }
            }
            fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
                self.focused |=
                    id == Some(&Id::new("site.credentials.forget.local-ref")) && state.is_focused();
            }
        }
        let mut metadata = Metadata::default();
        widget.operate(&mut state, layout, &renderer, &mut metadata);
        assert!(metadata.focused);
        assert_eq!(metadata.semantics.len(), 1);
        let semantic = &metadata.semantics[0];
        assert_eq!(semantic.role, Role::Button);
        assert!(!semantic.disabled);
        assert_eq!(
            semantic.name,
            format!("{} (1)", Language::Spanish.catalog().dialog_auth_forget)
        );
        assert!(semantic.public_value.is_none());
        assert!(
            !semantic.name.contains("example.test") && !semantic.name.contains("local-account")
        );
    }
}
