//! Recovery controls shown only when encrypted profiles cannot be opened.
use crate::{
    app::Message,
    color,
    ui::{
        dialogs::controls::fitted_dialog_button,
        interaction::{Role, Semantic, control},
    },
};
use iced::{
    Element, Length,
    widget::{column, text},
};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Retry,
    Temporary,
}

#[derive(Clone, Default)]
pub(crate) struct State {
    pub(crate) busy: bool,
    pub(crate) failed: bool,
    pub(crate) temporary_allowed: bool,
}

pub(super) fn view<'a>(state: &State, catalog: &Catalog, colors: Colors) -> Element<'a, Message> {
    let message = |value: LocalizedText, ink| {
        text(value)
            .size(13)
            .line_height(iced::Pixels(19.0))
            .color(color(ink))
    };
    let action = Message::SettingsBrowserSecurity;
    let mut content = column![].spacing(8).width(Length::Fill);
    if state.busy {
        return content
            .push(message(
                catalog.browser_security_working.clone(),
                colors.muted,
            ))
            .into();
    }
    if state.failed {
        content = content.push(message(
            catalog.browser_security_failed.clone(),
            colors.error,
        ));
    }
    content = content
        .push(message(
            catalog.browser_security_locked.clone(),
            colors.muted,
        ))
        .push(control(
            fitted_dialog_button(catalog.browser_security_retry.clone(), colors),
            Some(action(Action::Retry)),
            Semantic::new(
                "settings.browser.security.retry",
                Role::Button,
                catalog.browser_security_retry.as_ref(),
            ),
            colors,
        ));
    if state.temporary_allowed {
        // Never suggest a replacement temporary browser while an existing
        // authenticated browser session is still open.
        content = content
            .push(message(
                catalog.browser_security_temporary_hint.clone(),
                colors.muted,
            ))
            .push(control(
                fitted_dialog_button(catalog.browser_security_temporary.clone(), colors),
                Some(action(Action::Temporary)),
                Semantic::new(
                    "settings.browser.security.temporary",
                    Role::Button,
                    catalog.browser_security_temporary.as_ref(),
                ),
                colors,
            ));
    }
    content.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::{i18n::Language, theme::Appearance};

    #[test]
    fn recovery_semantics_match_authority_and_current_busy_state() {
        use crate::ui::interaction::{Activation, Semantic};
        use iced::{
            Font, Pixels, Rectangle, Renderer, Size,
            advanced::{
                Layout, layout,
                renderer::Headless,
                widget::{Id, Operation, Tree},
            },
            futures::FutureExt,
        };

        #[derive(Default)]
        struct Scan {
            nodes: Vec<Id>,
            actions: Vec<Id>,
        }
        impl Operation for Scan {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }
            fn custom(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn std::any::Any) {
                if let Some(node) = state.downcast_ref::<Semantic>() {
                    assert!(!node.name.is_empty() && !node.disabled);
                    self.nodes.push(node.id.clone());
                }
                if state.is::<Activation<Message>>() {
                    self.actions
                        .push(id.expect("named recovery action").clone());
                }
            }
        }
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let retry = Id::new("settings.browser.security.retry");
        let temporary = Id::new("settings.browser.security.temporary");
        let language = Language::English;
        let colors = *Appearance::Dark.colors();
        for (busy, allowed, expected) in [
            (false, false, vec![retry.clone()]),
            (false, true, vec![retry.clone(), temporary.clone()]),
            (true, true, vec![]),
        ] {
            let state = State {
                busy,
                failed: true,
                temporary_allowed: allowed,
            };
            let mut element = view(&state, language.catalog(), colors);
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(800.0, 620.0)),
            );
            let mut scan = Scan::default();
            widget.operate(&mut tree, Layout::new(&node), &renderer, &mut scan);
            assert_eq!(scan.nodes, expected);
            assert_eq!(scan.actions, expected);
        }
    }

    #[test]
    fn temporary_session_controls_appear_only_when_authorized() {
        let language = Language::English;
        let catalog = language.catalog();
        let colors = *Appearance::Dark.colors();
        let count = |state: &State| view(state, catalog, colors).as_widget().children().len();
        let mut state = State {
            busy: false,
            failed: true,
            temporary_allowed: false,
        };
        // Failure and recovery hint, plus retry; no temporary session.
        assert_eq!(count(&state), 3);
        state.temporary_allowed = true;
        assert_eq!(count(&state), 5);
        state.busy = true;
        // While checking, neither retry nor temporary is available.
        assert_eq!(count(&state), 1);
    }
}
