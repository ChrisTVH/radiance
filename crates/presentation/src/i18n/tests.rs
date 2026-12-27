use super::*;
use std::time::{Duration, SystemTime};

#[test]
fn decimal_units_localize_sizes_and_rates_at_exact_boundaries() {
    let en = Language::English;
    let es = Language::Spanish;
    assert_eq!(en.format_byte_size(999, ByteUnits::Si), "999 B");
    assert_eq!(en.format_byte_size(1000, ByteUnits::Si), "1.0 kB");
    assert_eq!(en.format_byte_size(999_949, ByteUnits::Si), "999.9 kB");
    assert_eq!(en.format_byte_size(999_950, ByteUnits::Si), "1.0 MB");
    assert_eq!(en.format_byte_size(u64::MAX, ByteUnits::Si), "18.4 EB");
    assert_eq!(es.format_byte_rate(1536, ByteUnits::Si), "1,5 kB/s");
    assert_eq!(es.format_byte_rate(1536, ByteUnits::Iec), "1,5 KiB/s");
    assert_eq!(en.format_byte_rate(0, ByteUnits::Iec), "0 B/s");
}

#[test]
fn locale_resolves_spanish_and_falls_back_to_english() {
    assert_eq!(Language::from_locale("es_DO.UTF-8"), Language::Spanish);
    assert_eq!(Language::from_locale("es-ES"), Language::Spanish);
    assert_eq!(Language::from_locale("EST"), Language::English);
    assert_eq!(Language::from_locale("C.UTF-8"), Language::English);
}

#[test]
fn catalog_covers_history_in_both_languages() {
    assert_eq!(Language::English.catalog().columns[0], "File name");
    assert_eq!(Language::Spanish.catalog().columns[6], "Descripción");
    assert_eq!(Language::Spanish.switch(), Language::English);
}

#[test]
fn format_sizes_distinguishes_zero_and_localizes_fraction_separator() {
    assert_eq!(Language::English.format_bytes(0), "0 B");
    assert_eq!(Language::English.format_bytes(1536), "1.5 KiB");
    assert_eq!(Language::Spanish.format_bytes(1536), "1,5 KiB");
    assert_eq!(Language::English.format_bytes((1 << 20) - 1), "1.0 MiB");
    assert_eq!(Language::Spanish.format_bytes(u64::MAX), "16,0 EiB");
}

#[test]
fn formats_integer_groups_and_utc_dates_for_each_language() {
    assert_eq!(
        Language::English.format_number(u64::MAX),
        "18,446,744,073,709,551,615"
    );
    assert_eq!(Language::Spanish.format_number(1234), "1.234");
    let instant = SystemTime::UNIX_EPOCH + Duration::from_secs(86_400 + 3_660);
    assert_eq!(
        Language::English.format_date(instant).as_deref(),
        Some("1970-01-02 01:01 UTC")
    );
    assert_eq!(
        Language::Spanish.format_date(instant).as_deref(),
        Some("02/01/1970 01:01 UTC")
    );
}

#[test]
fn the_history_uses_a_short_utc_date_and_two_significant_time_units() {
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(86_400 + 3_660);
    assert_eq!(
        Language::Spanish.format_history_date(time).as_deref(),
        Some("02/01/70 01:01")
    );
    assert_eq!(
        Language::English.format_history_date(time).as_deref(),
        Some("70-01-02 01:01")
    );
    let eta = Duration::from_secs(3600 + 13 * 60 + 26);
    assert_eq!(Language::Spanish.format_history_duration(eta), "1 h 13 min");
    assert_eq!(
        Language::Spanish.format_history_duration(Duration::from_secs(60)),
        "1 min"
    );
    assert_eq!(
        Language::English.format_history_duration(Duration::from_secs(8)),
        "8 s"
    );
}

#[test]
fn dates_outside_the_calendar_have_no_display_value() {
    let beyond_calendar = SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 44);
    for language in [Language::English, Language::Spanish] {
        assert!(language.format_date(beyond_calendar).is_none());
    }
    assert_eq!(
        Language::English
            .format_date(SystemTime::UNIX_EPOCH - Duration::from_nanos(1))
            .as_deref(),
        Some("1969-12-31 23:59 UTC")
    );
}

#[test]
fn formats_durations_without_wrapping_days_or_rounding_to_zero() {
    assert_eq!(Language::English.format_duration(Duration::ZERO), "0 s");
    assert_eq!(
        Language::Spanish.format_duration(Duration::from_millis(59_001)),
        "1 min 0 s"
    );
    assert_eq!(
        Language::English.format_duration(Duration::from_secs(86_400)),
        "1 d 0 h 0 min 0 s"
    );
    assert_eq!(
        Language::Spanish.format_duration(Duration::from_secs(1000 * 86_400)),
        "1.000 d 0 h 0 min 0 s"
    );
}

#[test]
fn legacy_custom_shortcut_translations_inherit_new_zoom_labels() {
    // The existing custom language's 18-element list must remain valid when
    // actions are added; the new labels are individual optional overrides.
    let labels = (0..18)
        .map(|i| format!("\"Label {i}\""))
        .collect::<Vec<_>>()
        .join(",");
    let source = format!("browser_shortcut_actions = [{labels}]");
    let locale = LocaleResource::parse_custom(LanguageId::parse("fr").unwrap(), &source).unwrap();
    let catalog = &locale.catalog;
    assert_eq!(catalog.browser_shortcut_actions[17], "Label 17");
    assert_eq!(
        catalog.browser_shortcut_zoom_in,
        Language::English.catalog().browser_shortcut_zoom_in
    );
    assert_eq!(
        catalog.browser_shortcut_zoom_out,
        Language::English.catalog().browser_shortcut_zoom_out
    );
    assert_eq!(
        catalog.browser_shortcut_zoom_reset,
        Language::English.catalog().browser_shortcut_zoom_reset
    );
    assert_eq!(
        catalog.browser_keyring_missing,
        Language::English.catalog().browser_keyring_missing
    );
}

#[test]
fn custom_locale_owns_strings_and_inherits_missing_english_labels() {
    let id = LanguageId::parse("fr").unwrap();
    let locale = LocaleResource::parse_custom(
        id.clone(),
        r#"queue = "Téléchargements"
[meta]
name = "Français"
group_separator = " "
decimal_separator = ","
history_date_pattern = "%d/%m/%y %H:%M"
"#,
    )
    .unwrap();
    let language = Language::custom(locale);
    assert_eq!(language.id(), id);
    assert_eq!(language.display_name(), "Français");
    assert_eq!(language.catalog().queue, "Téléchargements");
    assert_eq!(
        language.catalog().resume,
        Language::English.catalog().resume
    );
    assert_eq!(language.format_number(12345), "12 345");
    assert_eq!(language.format_bytes(1536), "1,5 KiB");
    assert!(LocaleResource::parse_custom(LanguageId::english(), r#"queue = "override""#).is_err());
    assert!(LocaleResource::parse_custom(id.clone(), r#"typo = "oops""#).is_err());
    assert!(LocaleResource::parse_custom(id.clone(), r#"statuses = ["only one"]"#).is_err());
    assert!(
        LocaleResource::parse_custom(
            id.clone(),
            r#"browser_ui_memory_total = "lost placeholder""#
        )
        .is_err()
    );
    assert!(LocaleResource::parse_custom(id.clone(), r#"date_pattern = "%Q""#).is_err());
    let updated =
        Language::custom(LocaleResource::parse_custom(id, r#"queue = "Nouveau""#).unwrap());
    assert_ne!(language, updated);
}

#[test]
fn custom_dates_must_render_not_just_parse() {
    let id = LanguageId::parse("custom").unwrap();
    for source in [
        r#"date_pattern = "%#z""#,
        "[meta]\nhistory_date_pattern = \"%#z\"",
    ] {
        assert!(matches!(
            LocaleResource::parse_custom(id.clone(), source),
            Err(LocaleResourceError::Catalog(
                CatalogError::InvalidDatePattern
            ))
        ));
    }
    let mut resource = LocaleResource::parse_custom(id, r#"date_pattern = "%:z""#).unwrap();
    resource.formats.history_date_pattern = "%#z".to_owned();
    let language = Language::custom(resource);
    assert_eq!(
        language.format_date(SystemTime::UNIX_EPOCH).as_deref(),
        Some("+00:00")
    );
    assert_eq!(language.format_history_date(SystemTime::UNIX_EPOCH), None);
}

#[test]
fn shipped_locales_meet_the_custom_translation_contract() {
    for source in [
        include_str!("../../locales/en.toml"),
        include_str!("../../locales/es.toml"),
    ] {
        LocaleResource::parse_custom(LanguageId::parse("custom").unwrap(), source).unwrap();
    }
}

#[test]
fn custom_date_preserves_subsecond_time_on_both_sides_of_the_epoch() {
    let language = Language::custom(
        LocaleResource::parse_custom(
            LanguageId::parse("custom").unwrap(),
            r#"date_pattern = "%S.%f""#,
        )
        .unwrap(),
    );
    for (instant, expected) in [
        (
            SystemTime::UNIX_EPOCH + Duration::from_nanos(1),
            "00.000000001",
        ),
        (
            SystemTime::UNIX_EPOCH - Duration::from_nanos(1),
            "59.999999999",
        ),
    ] {
        assert_eq!(language.format_date(instant).as_deref(), Some(expected));
    }
}

#[test]
fn locale_metadata_is_readable_without_blocking_native_script_names() {
    let id = LanguageId::parse("fa").unwrap();
    for key in ["name", "group_separator", "decimal_separator"] {
        let source = format!("[meta]\n{key} = \"\u{202e}\"");
        assert!(matches!(
            LocaleResource::parse_custom(id.clone(), &source),
            Err(LocaleResourceError::InvalidMetadata)
        ));
    }
    let resource = LocaleResource::parse_custom(id, "[meta]\nname = \"زبان\u{200c}ها\"\ngroup_separator = \"\u{202f}\"\ndecimal_separator = \"٫\"").unwrap();
    assert_eq!(
        Language::custom(resource).format_number(12_345),
        "12\u{202f}345"
    );
}
