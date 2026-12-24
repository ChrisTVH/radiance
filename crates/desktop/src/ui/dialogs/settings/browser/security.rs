//! Recovery controls shown only when encrypted profiles cannot be opened.
use crate::{app::Message, color, ui::dialogs::controls::fitted_dialog_button};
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
        .push(
            fitted_dialog_button(catalog.browser_security_retry.clone(), colors)
                .on_press(action(Action::Retry)),
        );
    if state.temporary_allowed {
        // Never suggest a replacement temporary browser while an existing
        // authenticated browser session is still open.
        content = content
            .push(message(
                catalog.browser_security_temporary_hint.clone(),
                colors.muted,
            ))
            .push(
                fitted_dialog_button(catalog.browser_security_temporary.clone(), colors)
                    .on_press(action(Action::Temporary)),
            );
    }
    content.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::{i18n::Language, theme::Appearance};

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
