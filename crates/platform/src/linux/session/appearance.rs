//! Read the desktop's standardized color preference without polling the host.
use std::time::Duration;
use zbus::{OwnedVariant, Variant};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.portal.Settings";
const SETTING: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");
const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SystemColorScheme {
    #[default]
    Dark,
    Light,
}

/// Take a one-shot snapshot through the XDG Desktop Portal. Missing portals,
/// unavailable D-Bus, unknown values and no preference all fall back to Dark.
/// The entire query is bounded and does not subscribe to changes.
pub async fn system_color_scheme() -> SystemColorScheme {
    tokio::time::timeout(QUERY_TIMEOUT, query())
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

async fn query() -> Option<SystemColorScheme> {
    let connection = zbus::Connection::session().await.ok()?;
    // ReadOne is the current method. Older implementations offer only Read,
    // whose result contains two variant layers instead of one.
    let reply = match connection
        .call_method(
            Some(DESTINATION),
            PATH,
            Some(INTERFACE),
            "ReadOne",
            &SETTING,
        )
        .await
    {
        Ok(reply) => reply,
        Err(_) => connection
            .call_method(Some(DESTINATION), PATH, Some(INTERFACE), "Read", &SETTING)
            .await
            .ok()?,
    };
    let value: OwnedVariant = reply.body().deserialize().ok()?;
    Some(decode_color_scheme(&value))
}

fn decode_color_scheme(value: &Variant<'_>) -> SystemColorScheme {
    // Portal Settings v2 describes 0=no preference, 1=prefer dark, 2=prefer
    // light. Unknown and malformed values must not be mistaken for a choice.
    let raw = match value {
        Variant::Variant(inner) => inner.as_ref(),
        value => value,
    };
    match raw {
        Variant::U32(2) => SystemColorScheme::Light,
        _ => SystemColorScheme::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_and_legacy_portal_variants_map_to_color_preferences() {
        for (raw, expected) in [
            (0, SystemColorScheme::Dark),
            (1, SystemColorScheme::Dark),
            (2, SystemColorScheme::Light),
            (3, SystemColorScheme::Dark),
            (u32::MAX, SystemColorScheme::Dark),
        ] {
            assert_eq!(decode_color_scheme(&Variant::U32(raw)), expected);
            assert_eq!(
                decode_color_scheme(&Variant::Variant(Box::new(Variant::U32(raw)))),
                expected
            );
        }
        assert_eq!(
            decode_color_scheme(&Variant::I32(2)),
            SystemColorScheme::Dark
        );
        assert_eq!(
            decode_color_scheme(&Variant::Variant(Box::new(Variant::Variant(Box::new(
                Variant::U32(2)
            ))))),
            SystemColorScheme::Dark
        );
    }
}
