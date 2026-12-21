//! Proxy mode, route controls, and the session credential dialog.

mod authentication;
mod draft;

pub(crate) use authentication::USERNAME_FIELD;
pub(super) use authentication::dialog;
pub(crate) use draft::ProxyDraft;

use super::{
    Editor,
    controls::{focusable_button, heading, item},
};
use crate::{
    app::Message,
    color,
    profile::proxy::ProxySettings,
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, dialog_button, flat_input},
    },
};
use draft::RouteDraft;
use iced::{
    Element, Length,
    widget::{column, container, row, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyMode {
    Direct,
    System,
    Manual,
    Advanced,
    Pac,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxySlot {
    Shared,
    Http,
    Https,
}

impl ProxySlot {
    pub(crate) const fn form_id(self) -> &'static str {
        match self {
            Self::Shared => "radiance.proxy.shared",
            Self::Http => "radiance.proxy.http",
            Self::Https => "radiance.proxy.https",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProxyKind {
    #[default]
    Http,
    Https,
    Socks5,
}

impl ProxyKind {
    fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
            Self::Socks5 => "SOCKS5",
        }
    }

    fn scheme(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5h",
        }
    }

    fn default_port(self) -> &'static str {
        match self {
            Self::Http => "80",
            Self::Https => "443",
            Self::Socks5 => "1080",
        }
    }
}

#[derive(Clone)]
pub enum ProxyAction {
    Mode(ProxyMode),
    Kind(ProxySlot, ProxyKind),
    Host(ProxySlot, String),
    Port(ProxySlot, String),
    Traffic { https: bool, enabled: bool },
    Route(ProxySlot, bool),
    PacUrl(String),
    OpenCredentials(ProxySlot),
    Username(String),
    Password(String),
    CredentialsDone,
    CredentialsDisable,
    CredentialsCancel,
    Apply,
}

pub(super) fn view<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let draft = &editor.proxy_draft;
    let current = &editor.values.proxy;
    let active_label = match current {
        ProxySettings::Direct => catalog.proxy_direct,
        ProxySettings::System => catalog.proxy_system,
        ProxySettings::Manual(_) => catalog.proxy_manual,
        ProxySettings::Advanced(_) => catalog.proxy_advanced,
        ProxySettings::Pac(_) => catalog.proxy_pac,
        ProxySettings::Unavailable => catalog.proxy_unavailable,
    };
    let choices = [
        (ProxyMode::Direct, catalog.proxy_direct),
        (ProxyMode::System, catalog.proxy_system),
        (ProxyMode::Manual, catalog.proxy_manual),
        (ProxyMode::Advanced, catalog.proxy_advanced),
        (ProxyMode::Pac, catalog.proxy_pac),
    ]
    .into_iter()
    .fold(row![].spacing(5), |row, (mode, caption)| {
        let message = Message::SettingsProxy(ProxyAction::Mode(mode));
        row.push(focusable_button(
            item(caption, draft.mode == mode, message.clone(), colors),
            Some(message),
            colors,
        ))
    })
    .wrap();
    let mut section = column![
        heading(catalog.proxy_heading),
        choices,
        info(format!("{}: {active_label}", catalog.proxy_active), colors),
        info(catalog.proxy_scope, colors),
    ]
    .spacing(6)
    .width(Length::Fill);

    match draft.mode {
        ProxyMode::Manual => {
            section = section
                .push(route(&draft.shared, ProxySlot::Shared, catalog, colors))
                .push(text(catalog.proxy_route_scope).size(14))
                .push(
                    row![
                        checkbox(
                            "HTTP",
                            draft.shared_http,
                            Message::SettingsProxy(ProxyAction::Traffic {
                                https: false,
                                enabled: !draft.shared_http
                            }),
                            colors
                        ),
                        checkbox(
                            "HTTPS",
                            draft.shared_https,
                            Message::SettingsProxy(ProxyAction::Traffic {
                                https: true,
                                enabled: !draft.shared_https
                            }),
                            colors
                        ),
                    ]
                    .spacing(12)
                    .wrap(),
                );
            if !draft.shared_http && !draft.shared_https {
                section = section.push(error(catalog.proxy_route_required, colors));
            }
        }
        ProxyMode::Advanced => {
            section = section.push(info(catalog.proxy_advanced_hint, colors));
            for (entry, slot, label) in [
                (&draft.http, ProxySlot::Http, catalog.proxy_http_route),
                (&draft.https, ProxySlot::Https, catalog.proxy_https_route),
            ] {
                let toggle: Element<'static, Message> = checkbox(
                    label,
                    entry.enabled,
                    Message::SettingsProxy(ProxyAction::Route(slot, !entry.enabled)),
                    colors,
                )
                .into();
                section = section.push(hatched_rule(colors)).push(toggle);
                if entry.enabled {
                    section = section.push(route(entry, slot, catalog, colors));
                }
            }
            if !draft.http.enabled && !draft.https.enabled {
                section = section.push(error(catalog.proxy_route_required, colors));
            }
        }
        ProxyMode::Pac => {
            section = section
                .push(text(catalog.proxy_pac_url).size(14))
                .push(super::super::editable_text(
                    flat_input("https://proxy.example/routing.pac", &draft.pac_url, colors)
                        .width(Length::Fill)
                        .on_input(|url| Message::SettingsProxy(ProxyAction::PacUrl(url))),
                    &draft.pac_url,
                    super::super::menu_language(catalog),
                    colors,
                ))
                .push(info(catalog.proxy_pac_hint, colors));
            if !draft.pac_url.is_empty() && !crate::profile::proxy::valid_pac_url(&draft.pac_url) {
                section = section.push(error(catalog.proxy_pac_invalid, colors));
            }
        }
        ProxyMode::Direct | ProxyMode::System => {}
    }

    if matches!(
        draft.mode,
        ProxyMode::Manual | ProxyMode::Advanced | ProxyMode::Pac
    ) {
        let can_apply = draft.candidate().is_some_and(|(candidate, session)| {
            candidate != *current
                || session.shared.is_some()
                || session.http.is_some()
                || session.https.is_some()
        });
        section = section.push(info(catalog.proxy_pending, colors));
        let apply = can_apply.then_some(Message::SettingsProxy(ProxyAction::Apply));
        section = section.push(
            container(focusable_button(
                dialog_button(catalog.proxy_apply, colors).on_press_maybe(apply.clone()),
                apply,
                colors,
            ))
            .id(super::scroll::PROXY_APPLY),
        );
    }
    if matches!(current, ProxySettings::Unavailable) {
        section = section.push(error(catalog.proxy_blocked, colors));
    }
    container(section)
        .id(super::PROXY_SECTION)
        .padding(iced::Padding::ZERO.bottom(8))
        .into()
}

fn route<'a>(
    draft: &'a RouteDraft,
    slot: ProxySlot,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let types = [ProxyKind::Http, ProxyKind::Https, ProxyKind::Socks5]
        .into_iter()
        .fold(row![].spacing(5), |row, kind| {
            let message = Message::SettingsProxy(ProxyAction::Kind(slot, kind));
            row.push(focusable_button(
                item(kind.label(), draft.kind == kind, message.clone(), colors),
                Some(message),
                colors,
            ))
        })
        .wrap();
    let auth_status = if draft.credentials.is_some() {
        catalog.proxy_auth_pending
    } else if draft.requires_auth && draft.active_credentials.is_some() {
        catalog.proxy_auth_active
    } else if draft.requires_auth {
        catalog.proxy_auth_needed
    } else {
        catalog.proxy_auth_none
    };
    let saved = draft.displayed_credentials();
    let auth_label = if saved.is_some() {
        catalog.proxy_auth_edit
    } else {
        catalog.proxy_credentials
    };
    let auth = Message::SettingsProxy(ProxyAction::OpenCredentials(slot));
    let mut area = column![
        text(catalog.proxy_type).size(14),
        types,
        text(catalog.proxy_host).size(14),
        super::super::editable_text(
            flat_input("proxy.example", &draft.host, colors)
                .width(Length::Fill)
                .on_input(move |value| Message::SettingsProxy(ProxyAction::Host(slot, value))),
            &draft.host,
            super::super::menu_language(catalog),
            colors,
        ),
        text(catalog.proxy_port).size(14),
        super::super::editable_text(
            flat_input(draft.kind.default_port(), &draft.port, colors)
                .width(115)
                .on_input(move |value| Message::SettingsProxy(ProxyAction::Port(slot, value))),
            &draft.port,
            super::super::menu_language(catalog),
            colors,
        ),
        focusable_button(
            item(auth_label, false, auth.clone(), colors),
            Some(auth),
            colors
        ),
        info(auth_status, colors),
    ]
    .spacing(6)
    .width(Length::Fill);
    if let Some(credentials) = saved {
        area = area.push(
            info(
                format!("{}: {}", catalog.proxy_username, credentials.username()),
                colors,
            )
            .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    if !draft.host.is_empty() && draft.endpoint().is_none() {
        area = area.push(error(catalog.proxy_invalid, colors));
    }
    container(area)
        .id(slot.form_id())
        .width(Length::Fill)
        .into()
}

fn error<'a>(label: &'static str, colors: Colors) -> iced::widget::Text<'a> {
    text(label).size(13).color(color(colors.error))
}

fn info<'a>(label: impl Into<String>, colors: Colors) -> iced::widget::Text<'a> {
    text(label.into()).size(13).color(color(colors.muted))
}
