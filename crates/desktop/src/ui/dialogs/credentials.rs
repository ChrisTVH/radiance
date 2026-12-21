mod background;
mod password;
pub(crate) use background::background;
pub(crate) use password::private_field;

use super::{ACTION_HEIGHT, checkbox, dialog_actions, dialog_button, modal_panel};
use crate::{
    app::{Message, SiteCredentialError, SiteCredentialPrompt},
    color,
    profile::site_rules::SiteRule,
    ui::{
        components::hatched_rule,
        views::{HEADING, flat_scrollbar},
    },
};
use iced::{
    Element, Length, Pixels,
    widget::{column, container, responsive, scrollable, text},
};
use radiance_desktop::{i18n::Language, theme::Colors};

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

fn tr(language: Language, english: &'static str, spanish: &'static str) -> &'static str {
    match language {
        Language::Spanish => spanish,
        Language::English => english,
    }
}

fn safe_label(value: &str) -> String {
    crate::ui::picker::display(std::ffi::OsStr::new(value))
}

fn scope<'a>(
    origin: &str,
    realm: &str,
    directory: &str,
    language: Language,
    colors: Colors,
) -> iced::widget::Column<'a, Message> {
    let mut detail =
        column![text(safe_label(origin)).size(17).color(color(colors.text))].spacing(4);
    if !realm.is_empty() {
        detail = detail.push(
            text(format!(
                "{}: {}",
                tr(language, "Realm", "Ámbito"),
                safe_label(realm)
            ))
            .size(13)
            .color(color(colors.muted)),
        );
    }
    if directory != "/" {
        detail = detail.push(
            text(format!(
                "{}: {}",
                tr(language, "Directory", "Directorio"),
                safe_label(directory)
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
        let caption = |en, es| tr(language, en, es);
        let editable = !prompt.busy();
        let can_submit = editable && !prompt.username.is_empty();
        let mut body = column![
            text(caption(
                "Sign in to download",
                "Iniciar sesión para descargar"
            ))
            .font(HEADING)
            .size(25),
            hatched_rule(colors),
            scope(
                prompt.origin(),
                prompt.realm(),
                prompt.directory(),
                language,
                colors
            ),
            password::username_field(&prompt.username, editable, language, colors),
            password::field(
                &prompt.password,
                prompt.reveal_password,
                editable,
                can_submit,
                language,
                colors
            ),
        ]
        .spacing(9)
        .width(Length::Fill);
        let remember = Message::SiteRememberSessionChanged(!prompt.remember_session);
        let remember_action = editable.then_some(remember.clone());
        body = body.push(super::settings::focusable_button(
            checkbox(
                caption(
                    "Remember during this session",
                    "Recordar durante esta sesión",
                ),
                prompt.remember_session,
                remember,
                colors,
            )
            .on_press_maybe(remember_action.clone()),
            remember_action,
            colors,
        ));
        if prompt.can_save {
            let remember = Message::SiteRememberChanged(!prompt.remember);
            let remember_action = editable.then_some(remember.clone());
            body = body.push(super::settings::focusable_button(
                checkbox(
                    caption(
                        "Save password in the system keyring",
                        "Guardar contraseña en el llavero del sistema",
                    ),
                    prompt.remember,
                    remember,
                    colors,
                )
                .on_press_maybe(remember_action.clone()),
                remember_action,
                colors,
            ));
        }
        if prompt.has_saved {
            body = body.push(
                dialog_button(
                    caption("Use saved password", "Usar contraseña guardada"),
                    colors,
                )
                .width(Length::Fill)
                .on_press_maybe(editable.then_some(Message::UseSavedSiteCredentials)),
            );
        }
        let info = if prompt.busy() {
            Some((
                caption("Checking credentials…", "Comprobando credenciales…"),
                colors.muted,
            ))
        } else if let Some(error) = &prompt.error {
            let message = match error {
                SiteCredentialError::Invalid => caption(
                    "Check the username and password.",
                    "Revisa el usuario y la contraseña.",
                ),
                SiteCredentialError::Rejected => caption(
                    "The server rejected these credentials.",
                    "El servidor rechazó estas credenciales.",
                ),
                SiteCredentialError::Unavailable => caption(
                    "The system keyring is unavailable.",
                    "No se pudo acceder al llavero del sistema.",
                ),
                SiteCredentialError::Capacity => caption(
                    "No download slots available. Try again later.",
                    "Descarga no disponible. Inténtalo más tarde.",
                ),
                SiteCredentialError::VerificationFailed => caption(
                    "Could not confirm access. Try again.",
                    "No se pudo confirmar el acceso. Inténtalo de nuevo.",
                ),
            };
            Some((message, colors.error))
        } else if !prompt.remember {
            let hint = if prompt.remember_session {
                caption("Not saved to disk.", "No se guarda en disco.")
            } else {
                caption("For this download only.", "Solo para esta descarga.")
            };
            Some((hint, colors.muted))
        } else {
            None
        };
        // Keep the information line and option rows at a constant height.
        // Otherwise a fast rejection can look like dismissing and reopening
        // the panel as it recenters between these three states.
        let (message, shade) = info.unwrap_or(("", colors.muted));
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
            dialog_button(caption("Close", "Cerrar"), colors)
                .on_press(Message::CloseSiteCredentials),
            dialog_button(caption("Sign in", "Iniciar sesión"), colors)
                .on_press_maybe(can_submit.then_some(Message::SubmitSiteCredentials)),
        ]);
        modal_panel(
            column![body, footer].spacing(8).width(Length::Fill).into(),
            colors,
            480,
        )
    })
    .into()
}

pub(super) fn settings<'a>(
    rules: &'a [SiteRule],
    error: bool,
    catalog: &'static radiance_desktop::i18n::Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let language = if std::ptr::eq(catalog, Language::Spanish.catalog()) {
        Language::Spanish
    } else {
        Language::English
    };
    let caption = |en, es| tr(language, en, es);
    let mut content = column![
        text(caption("Saved credentials", "Credenciales guardadas")).font(HEADING).size(25),
        text(caption(
            "Passwords are saved only if you choose to use the system keyring when an HTTPS site asks you to sign in.",
            "Las contraseñas solo se guardan si eliges usar el llavero cuando un sitio HTTPS te pide iniciar sesión.",
        )).size(14).line_height(Pixels(20.0)),
    ].spacing(10);
    if error {
        content = content.push(
            text(caption(
                "The credential list could not be updated.",
                "No se pudo actualizar la lista de credenciales.",
            ))
            .size(14)
            .color(color(colors.error)),
        );
    }
    if rules.is_empty() {
        content = content.push(
            text(caption(
                "No saved site credentials.",
                "No hay credenciales de sitios guardadas.",
            ))
            .size(14)
            .color(color(colors.muted)),
        );
    }
    for rule in rules {
        content = content.push(hatched_rule(colors)).push(
            column![
                scope(&rule.origin, &rule.realm, &rule.directory, language, colors),
                text(caption("System keyring", "Llavero del sistema"))
                    .size(13)
                    .color(color(colors.muted)),
                dialog_button(caption("Forget", "Olvidar"), colors)
                    .on_press(Message::ForgetSiteCredentials(rule.id.clone())),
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
        advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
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
    }
}
