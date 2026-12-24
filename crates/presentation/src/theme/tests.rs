use super::*;

#[test]
fn dark_palette_uses_the_requested_rgb_roles() {
    let dark = Appearance::Dark.colors();
    assert_eq!(dark.background, [0x1e, 0x18, 0x1c]);
    assert_eq!(dark.text, [0xe0, 0xe0, 0xe0]);
    for accent in [dark.action, dark.bar, dark.selected] {
        assert_eq!(accent, [0x8b, 0xb0, 0xc0]);
    }
}

#[test]
fn interactive_text_remains_readable_in_both_palettes() {
    fn luminance(rgb: Rgb) -> f64 {
        let [r, g, b] = rgb.map(|value| {
            let channel = f64::from(value) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    for appearance in [Appearance::Dark, Appearance::Light] {
        let colors = appearance.colors();
        for (foreground, background) in [
            (colors.text, colors.background),
            (colors.text, colors.panel),
            (colors.muted, colors.panel),
            (colors.action, colors.background),
            (colors.action, colors.panel),
            (colors.on_selected, colors.selected),
            (colors.on_selected, colors.selected_hover),
            (colors.action_hover, colors.background),
            (colors.action_hover, colors.panel),
        ] {
            let (a, b) = (luminance(foreground), luminance(background));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(
                ratio >= 4.5,
                "{appearance:?}: {foreground:?} on {background:?} = {ratio}"
            );
        }
    }
}

#[test]
fn theme_identity_is_stable_safe_and_independent_of_display_name() {
    for id in ["dark", "light", "aquarelle-cymbidium", "blue_2"] {
        assert_eq!(ThemeId::parse(id).unwrap().as_str(), id);
    }
    assert!(ThemeId::dark().is_builtin());
    assert!(ThemeId::light().is_builtin());
    assert!(!ThemeId::parse("ocean").unwrap().is_builtin());
    for invalid in [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "dark.toml",
        "Dark",
        "system",
        "_hidden",
        " with-space",
        "néon",
        "\0",
    ] {
        assert!(ThemeId::parse(invalid).is_err(), "{invalid:?}");
    }
    assert!(ThemeId::parse(&"a".repeat(64)).is_ok());
    assert!(ThemeId::parse(&"a".repeat(65)).is_err());
}

#[test]
fn custom_theme_metadata_and_partial_roles_use_the_declared_base() {
    let id = ThemeId::parse("ocean").unwrap();
    let resource = ThemeResource::parse_custom(
        id.clone(),
        r##"action = "#01aBcD"
[meta]
name = "Océano"
base = "light"
"##,
    )
    .unwrap();
    assert_eq!(resource.id, id);
    assert_eq!(resource.name, "Océano");
    assert_eq!(resource.base, Appearance::Light);
    assert_eq!(resource.colors.action, [1, 171, 205]);
    let mut expected = *Appearance::Light.colors();
    expected.action = [1, 171, 205];
    assert_eq!(resource.colors, expected);
    let without_meta = ThemeResource::parse_custom(id.clone(), r##"bar = "#abcdef""##).unwrap();
    assert_eq!(without_meta.name, "ocean");
    assert_eq!(without_meta.base, Appearance::Dark);
    assert_eq!(without_meta.colors.bar, [171, 205, 239]);
    let inherited = ThemeResource::parse_custom_with_base(id, "", Appearance::Light).unwrap();
    assert_eq!(inherited.colors, *Appearance::Light.colors());
}

#[test]
fn custom_theme_rejects_invalid_resources_without_overwriting_builtins() {
    use ThemeResourceError as E;
    let id = ThemeId::parse("custom").unwrap();
    for builtin in [ThemeId::dark(), ThemeId::light()] {
        assert_eq!(ThemeResource::parse_custom(builtin, ""), Err(E::BuiltinId));
    }
    for (source, error) in [
        ("background = 22", E::InvalidColor),
        ("background = \"red\"", E::InvalidColor),
        ("background = \"#abcd\"", E::InvalidColor),
        ("background = \"#ＡBC123\"", E::InvalidColor),
        ("background = \"#11223344\"", E::InvalidColor),
        ("[unknown]\nbackground = \"#000000\"", E::UnknownRole),
        ("[meta]\nunknown = true", E::InvalidMetadata),
        ("[meta]\nname = \"\"", E::InvalidMetadata),
        ("[meta]\nname = \"trim \"", E::InvalidMetadata),
        ("[meta]\nbase = \"system\"", E::InvalidMetadata),
        ("meta = \"not a table\"", E::InvalidMetadata),
        ("action = \"#123456\"\naction = \"#fedcba\"", E::InvalidToml),
    ] {
        assert_eq!(
            ThemeResource::parse_custom(id.clone(), source),
            Err(error),
            "{source}"
        );
    }
    let direction_override = "[meta]\nname = \"Example\u{202e} hidden\"";
    assert_eq!(
        ThemeResource::parse_custom(id.clone(), direction_override),
        Err(E::InvalidMetadata)
    );
    let oversized = "#".repeat(MAX_THEME_BYTES + 1);
    assert_eq!(
        ThemeResource::parse_custom(id, &oversized),
        Err(E::TooLarge)
    );
}

#[test]
fn established_builtins_keep_exact_colors_and_ids() {
    for base in [Appearance::Dark, Appearance::Light] {
        let theme = ThemeResource::builtin(base);
        assert!(theme.id.is_builtin());
        assert_eq!(theme.base, base);
        assert_eq!(theme.colors, *base.colors());
    }
}

#[test]
fn flat_legacy_theme_infers_base_from_background_unless_metadata_overrides_it() {
    let id = ThemeId::parse("legacy").unwrap();
    for (source, fallback, expected) in [
        (
            r##"background = "#fcfafb""##,
            Appearance::Dark,
            Appearance::Light,
        ),
        (
            r##"background = "#1e181c""##,
            Appearance::Light,
            Appearance::Dark,
        ),
        // Grayscale #757575 (~0.178) and #767676 (~0.181) straddle the
        // equal black/white contrast threshold.
        (
            r##"background = "#757575""##,
            Appearance::Light,
            Appearance::Dark,
        ),
        (
            r##"background = "#767676""##,
            Appearance::Dark,
            Appearance::Light,
        ),
        (
            r##"background = "#ffffff"
[meta]
base = "dark"
"##,
            Appearance::Light,
            Appearance::Dark,
        ),
        (
            r##"background = "#000000"
[meta]
base = "light"
"##,
            Appearance::Dark,
            Appearance::Light,
        ),
        (r##"bar = "#abcdef""##, Appearance::Light, Appearance::Light),
    ] {
        let theme = ThemeResource::parse_custom_with_base(id.clone(), source, fallback).unwrap();
        assert_eq!(theme.base, expected);
        assert_eq!(theme.colors.text, expected.colors().text);
    }
}
