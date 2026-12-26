//! Proxy mode, route controls, and the session credential dialog.

mod authentication;
mod draft;

pub(crate) use authentication::USERNAME_FIELD;
pub(super) use authentication::dialog;
pub(crate) use draft::ProxyDraft;

use super::{
    Editor,
    controls::{heading, item},
};
use crate::{
    app::Message,
    color,
    profile::proxy::ProxySettings,
    ui::{
        components::hatched_rule,
        dialogs::{checkbox, dialog_button, flat_input},
        interaction::{Role, Semantic, control},
    },
};
use draft::RouteDraft;
use iced::{
    Element, Length,
    widget::{column, container, row, text},
};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};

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
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let draft = &editor.proxy_draft;
    let current = &editor.values.proxy;
    let active_label = match current {
        ProxySettings::Direct => catalog.proxy_direct.clone(),
        ProxySettings::System => catalog.proxy_system.clone(),
        ProxySettings::Manual(_) => catalog.proxy_manual.clone(),
        ProxySettings::Advanced(_) => catalog.proxy_advanced.clone(),
        ProxySettings::Pac(_) => catalog.proxy_pac.clone(),
        ProxySettings::Unavailable => catalog.proxy_unavailable.clone(),
    };
    let choices = [
        (ProxyMode::Direct, catalog.proxy_direct.clone()),
        (ProxyMode::System, catalog.proxy_system.clone()),
        (ProxyMode::Manual, catalog.proxy_manual.clone()),
        (ProxyMode::Advanced, catalog.proxy_advanced.clone()),
        (ProxyMode::Pac, catalog.proxy_pac.clone()),
    ]
    .into_iter()
    .fold(row![].spacing(5), |row, (mode, caption)| {
        let message = Message::SettingsProxy(ProxyAction::Mode(mode));
        row.push(control(
            item(caption.clone(), draft.mode == mode, message.clone(), colors),
            Some(message),
            Semantic::new(
                format!("settings.proxy.mode.{mode:?}"),
                Role::RadioButton,
                caption.as_ref(),
            )
            .checked(draft.mode == mode),
            colors,
        ))
    })
    .wrap();
    let mut section = column![
        heading(catalog.proxy_heading.clone()),
        choices,
        info(
            radiance_desktop::i18n::render(
                catalog.ui_settings_proxy_active_label.as_ref(),
                &[
                    ("label", catalog.proxy_active.as_ref()),
                    ("mode", active_label.as_ref())
                ]
            ),
            colors
        ),
        info(catalog.proxy_scope.clone(), colors),
    ]
    .spacing(6)
    .width(Length::Fill);

    match draft.mode {
        ProxyMode::Manual => {
            let traffic = |https: bool, enabled: bool, label: &'static str| {
                let action = Message::SettingsProxy(ProxyAction::Traffic {
                    https,
                    enabled: !enabled,
                });
                control(
                    checkbox(label, enabled, action.clone(), colors),
                    Some(action),
                    Semantic::new(
                        format!("settings.proxy.traffic.{label}"),
                        Role::CheckBox,
                        format!("{}: {label}", catalog.proxy_route_scope.as_ref()),
                    )
                    .checked(enabled),
                    colors,
                )
            };
            section = section
                .push(route(&draft.shared, ProxySlot::Shared, catalog, colors))
                .push(text(catalog.proxy_route_scope.clone()).size(14))
                .push(
                    row![
                        traffic(false, draft.shared_http, "HTTP"),
                        traffic(true, draft.shared_https, "HTTPS"),
                    ]
                    .spacing(12)
                    .wrap(),
                );
            if !draft.shared_http && !draft.shared_https {
                section = section.push(error(catalog.proxy_route_required.clone(), colors));
            }
        }
        ProxyMode::Advanced => {
            section = section.push(info(catalog.proxy_advanced_hint.clone(), colors));
            for (entry, slot, label) in [
                (
                    &draft.http,
                    ProxySlot::Http,
                    catalog.proxy_http_route.clone(),
                ),
                (
                    &draft.https,
                    ProxySlot::Https,
                    catalog.proxy_https_route.clone(),
                ),
            ] {
                let action = Message::SettingsProxy(ProxyAction::Route(slot, !entry.enabled));
                let toggle = control(
                    checkbox(label.clone(), entry.enabled, action.clone(), colors),
                    Some(action),
                    Semantic::new(
                        format!("{}.enabled", slot.form_id()),
                        Role::CheckBox,
                        label.as_ref(),
                    )
                    .checked(entry.enabled),
                    colors,
                );
                section = section.push(hatched_rule(colors)).push(toggle);
                if entry.enabled {
                    section = section.push(route(entry, slot, catalog, colors));
                }
            }
            if !draft.http.enabled && !draft.https.enabled {
                section = section.push(error(catalog.proxy_route_required.clone(), colors));
            }
        }
        ProxyMode::Pac => {
            section = section
                .push(text(catalog.proxy_pac_url.clone()).size(14))
                .push(super::super::described_input(
                    flat_input("https://proxy.example/routing.pac", &draft.pac_url, colors)
                        .width(Length::Fill)
                        .on_input(|url| Message::SettingsProxy(ProxyAction::PacUrl(url))),
                    "settings-proxy-pac-url",
                    catalog.proxy_pac_url.as_ref(),
                    &draft.pac_url,
                    catalog,
                    colors,
                ))
                .push(info(catalog.proxy_pac_hint.clone(), colors));
            if !draft.pac_url.is_empty() && !crate::profile::proxy::valid_pac_url(&draft.pac_url) {
                section = section.push(error(catalog.proxy_pac_invalid.clone(), colors));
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
        section = section.push(info(catalog.proxy_pending.clone(), colors));
        let apply = can_apply.then_some(Message::SettingsProxy(ProxyAction::Apply));
        section = section.push(
            container(control(
                dialog_button(catalog.proxy_apply.clone(), colors),
                apply,
                Semantic::new(
                    "settings.proxy.apply",
                    Role::Button,
                    catalog.proxy_apply.as_ref(),
                ),
                colors,
            ))
            .id(super::scroll::PROXY_APPLY),
        );
    }
    if matches!(current, ProxySettings::Unavailable) {
        section = section.push(error(catalog.proxy_blocked.clone(), colors));
    }
    container(section)
        .id(super::PROXY_SECTION)
        .padding(iced::Padding::ZERO.bottom(8))
        .into()
}

fn route<'a>(
    draft: &'a RouteDraft,
    slot: ProxySlot,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let route_label = |label: &str| match slot {
        ProxySlot::Shared => label.to_owned(),
        ProxySlot::Http => format!("{}: {label}", catalog.proxy_http_route.as_ref()),
        ProxySlot::Https => format!("{}: {label}", catalog.proxy_https_route.as_ref()),
    };
    let types = [ProxyKind::Http, ProxyKind::Https, ProxyKind::Socks5]
        .into_iter()
        .fold(row![].spacing(5), |row, kind| {
            let message = Message::SettingsProxy(ProxyAction::Kind(slot, kind));
            row.push(control(
                item(kind.label(), draft.kind == kind, message.clone(), colors),
                Some(message),
                Semantic::new(
                    format!("{}.kind.{kind:?}", slot.form_id()),
                    Role::RadioButton,
                    route_label(kind.label()),
                )
                .checked(draft.kind == kind),
                colors,
            ))
        })
        .wrap();
    let auth_status = if draft.credentials.is_some() {
        catalog.proxy_auth_pending.clone()
    } else if draft.requires_auth && draft.active_credentials.is_some() {
        catalog.proxy_auth_active.clone()
    } else if draft.requires_auth {
        catalog.proxy_auth_needed.clone()
    } else {
        catalog.proxy_auth_none.clone()
    };
    let saved = draft.displayed_credentials();
    let auth_label = if saved.is_some() {
        catalog.proxy_auth_edit.clone()
    } else {
        catalog.proxy_credentials.clone()
    };
    let auth = Message::SettingsProxy(ProxyAction::OpenCredentials(slot));
    let mut area = column![
        text(catalog.proxy_type.clone()).size(14),
        types,
        text(catalog.proxy_host.clone()).size(14),
        super::super::described_input(
            flat_input("proxy.example", &draft.host, colors)
                .width(Length::Fill)
                .on_input(move |value| Message::SettingsProxy(ProxyAction::Host(slot, value))),
            format!("{}.host", slot.form_id()),
            &route_label(catalog.proxy_host.as_ref()),
            &draft.host,
            catalog,
            colors,
        ),
        text(catalog.proxy_port.clone()).size(14),
        super::super::described_input(
            flat_input(draft.kind.default_port(), &draft.port, colors)
                .width(115)
                .on_input(move |value| Message::SettingsProxy(ProxyAction::Port(slot, value))),
            format!("{}.port", slot.form_id()),
            &route_label(catalog.proxy_port.as_ref()),
            &draft.port,
            catalog,
            colors,
        ),
        control(
            item(auth_label.clone(), false, auth.clone(), colors),
            Some(auth),
            Semantic::new(
                format!("{}.credentials", slot.form_id()),
                Role::Button,
                route_label(auth_label.as_ref())
            ),
            colors
        ),
        info(auth_status, colors),
    ]
    .spacing(6)
    .width(Length::Fill);
    if let Some(credentials) = saved {
        area = area.push(
            info(
                radiance_desktop::i18n::render(
                    catalog.ui_settings_proxy_username_label.as_ref(),
                    &[
                        ("label", catalog.proxy_username.as_ref()),
                        ("username", credentials.username()),
                    ],
                ),
                colors,
            )
            .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    if !draft.host.is_empty() && draft.endpoint().is_none() {
        area = area.push(error(catalog.proxy_invalid.clone(), colors));
    }
    container(area)
        .id(slot.form_id())
        .width(Length::Fill)
        .into()
}

fn error<'a>(label: LocalizedText, colors: Colors) -> iced::widget::Text<'a> {
    text(label).size(13).color(color(colors.error))
}

fn info<'a>(label: impl Into<String>, colors: Colors) -> iced::widget::Text<'a> {
    text(label.into()).size(13).color(color(colors.muted))
}
