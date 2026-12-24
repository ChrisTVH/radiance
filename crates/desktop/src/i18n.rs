use chrono::{DateTime, Utc};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "browser", derive(serde::Serialize, serde::Deserialize))]
pub enum Language {
    English,
    Spanish,
}

/// Presentation only; all transfer state remains measured in bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "browser", derive(serde::Serialize, serde::Deserialize))]
pub enum ByteUnits {
    #[default]
    Iec,
    Si,
}

impl ByteUnits {
    fn scale(self) -> (u128, [&'static str; 7]) {
        match self {
            Self::Iec => (1024, ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]),
            Self::Si => (1000, ["B", "kB", "MB", "GB", "TB", "PB", "EB"]),
        }
    }
}

#[cfg(feature = "browser")]
impl From<Language> for radiance_browser::FilterLanguage {
    fn from(language: Language) -> Self {
        match language {
            Language::English => Self::English,
            Language::Spanish => Self::Spanish,
        }
    }
}

impl Language {
    pub fn system() -> Self {
        radiance_platform::locale::system_locale()
            .map_or(Self::English, |locale| Self::from_locale(&locale))
    }

    pub fn from_locale(locale: &str) -> Self {
        match locale.split(['_', '-', '.', '@']).next() {
            Some(code) if code.eq_ignore_ascii_case("es") => Self::Spanish,
            _ => Self::English,
        }
    }

    pub fn switch(self) -> Self {
        match self {
            Self::English => Self::Spanish,
            Self::Spanish => Self::English,
        }
    }

    pub fn catalog(self) -> &'static Catalog {
        match self {
            Self::English => &EN,
            Self::Spanish => &ES,
        }
    }

    pub fn format_number(self, number: u64) -> String {
        let digits = number.to_string();
        let separator = match self {
            Self::English => ',',
            Self::Spanish => '.',
        };
        let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
        for (index, digit) in digits.chars().enumerate() {
            if index != 0 && (digits.len() - index).is_multiple_of(3) {
                grouped.push(separator);
            }
            grouped.push(digit);
        }
        grouped
    }

    pub fn format_bytes(self, bytes: u64) -> String {
        self.format_byte_size(bytes, ByteUnits::Iec)
    }

    pub fn format_byte_size(self, bytes: u64, system: ByteUnits) -> String {
        let (radix, units) = system.scale();
        if u128::from(bytes) < radix {
            return format!("{} B", self.format_number(bytes));
        }

        // Compute exact rounded tenths for either radix, including promotion
        // across a unit boundary and the largest possible source byte count.
        let bytes = u128::from(bytes);
        let mut exponent = 0;
        let mut scale = 1;
        while exponent + 1 < units.len() && bytes >= scale * radix {
            scale *= radix;
            exponent += 1;
        }
        let rounded = |scale| (10 * bytes + scale / 2) / scale;
        let mut tenths = rounded(scale);
        if tenths >= 10 * radix && exponent + 1 < units.len() {
            exponent += 1;
            tenths = rounded(scale * radix);
        }
        let whole = self.format_number((tenths / 10) as u64);
        let decimal = match self {
            Self::English => '.',
            Self::Spanish => ',',
        };
        format!("{whole}{decimal}{} {}", tenths % 10, units[exponent])
    }

    pub fn format_byte_rate(self, bytes_per_second: u64, system: ByteUnits) -> String {
        format!("{}/s", self.format_byte_size(bytes_per_second, system))
    }

    /// Return no display value for a timestamp outside the supported calendar.
    pub fn format_date(self, value: SystemTime) -> Option<String> {
        Self::format_timestamp(value, self.catalog().date_pattern)
    }

    pub fn format_history_date(self, value: SystemTime) -> Option<String> {
        Self::format_timestamp(
            value,
            match self {
                Self::English => "%y-%m-%d %H:%M",
                Self::Spanish => "%d/%m/%y %H:%M",
            },
        )
    }

    fn format_timestamp(value: SystemTime, pattern: &str) -> Option<String> {
        let seconds = match value.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(elapsed) => i128::from(elapsed.as_secs()),
            Err(error) => {
                let before = error.duration();
                -i128::from(before.as_secs()) - i128::from(before.subsec_nanos() != 0)
            }
        };
        let instant = DateTime::<Utc>::from_timestamp(i64::try_from(seconds).ok()?, 0)?;
        Some(instant.format(pattern).to_string())
    }

    /// Format an estimated duration, rounding partial seconds up.
    pub fn format_duration(self, value: Duration) -> String {
        self.format_duration_units(value, false)
    }

    pub fn format_history_duration(self, value: Duration) -> String {
        self.format_duration_units(value, true)
    }

    fn format_duration_units(self, value: Duration, compact: bool) -> String {
        let seconds = value
            .as_secs()
            .saturating_add(u64::from(value.subsec_nanos() > 0));
        let magnitudes = [
            seconds / 86_400,
            seconds / 3_600 % 24,
            seconds / 60 % 60,
            seconds % 60,
        ];
        let units = self.catalog().duration_units;
        if seconds == 0 {
            return format!("0 {}", units[3]);
        }
        magnitudes
            .into_iter()
            .zip(units)
            .skip_while(|(count, _)| *count == 0)
            .take(if compact { 2 } else { 4 })
            .filter(|(count, _)| !compact || *count > 0)
            .map(|(count, unit)| format!("{} {unit}", self.format_number(count)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));

pub struct Catalog {
    pub queue: &'static str,
    pub add_url: &'static str,
    pub integrated_browser: &'static str,
    pub close: &'static str,
    pub download: &'static str,
    pub url: &'static str,
    pub destination: &'static str,
    pub description: &'static str,
    pub browse_folder: &'static str,
    pub browse_download_hint: &'static str,
    pub valid_destination: &'static str,
    pub save_as: &'static str,
    pub automatic_filename: &'static str,
    pub statuses: [&'static str; 3],
    pub categories: [&'static str; 7],
    pub columns: [&'static str; 7],
    pub downloading: &'static str,
    pub completed: &'static str,
    pub failed: &'static str,
    pub exists: &'static str,
    pub source_unavailable: &'static str,
    pub invalid_response: &'static str,
    pub network_interrupted: &'static str,
    pub no_downloads: &'static str,
    pub pause: &'static str,
    pub cancelled_download: &'static str,
    pub unavailable_hint: &'static str,
    pub redownload_missing: &'static str,
    pub copy_original_link: &'static str,
    pub original_link_copied: &'static str,
    pub original_link_missing: &'static str,
    pub completed_file_missing: &'static str,
    pub completed_file_not_regular: &'static str,
    pub completed_file_unavailable: &'static str,
    pub cancelled_without_checkpoint: &'static str,
    pub resume: &'static str,
    pub source_changed: &'static str,
    pub search: &'static str,
    pub properties: &'static str,
    pub saved_path: &'static str,
    pub dismiss: &'static str,
    pub local_history: &'static str,
    pub retained_partial: &'static str,
    pub settings: &'static str,
    pub settings_back: &'static str,
    pub autostart_settings: &'static str,
    pub autostart_enabled: &'static str,
    pub autostart_hint: &'static str,
    pub autostart_unavailable: &'static str,
    pub autostart_change_failed: &'static str,
    pub tray_settings: &'static str,
    pub tray_minimize_enabled: &'static str,
    pub tray_fallback: &'static str,
    pub settings_general: &'static str,
    pub settings_browser: &'static str,
    pub browser_enabled: &'static str,
    pub browser_disabled_hint: &'static str,
    pub browser_host_hint: &'static str,
    pub browser_loading: &'static str,
    pub browser_waiting_for_exit: &'static str,
    pub browser_exit_unconfirmed: &'static str,
    pub browser_host_failed: &'static str,
    pub browser_memory_saver: &'static str,
    pub browser_memory_saver_hint: &'static str,
    pub browser_memory_moderate: &'static str,
    pub browser_memory_balanced: &'static str,
    pub browser_memory_maximum: &'static str,
    pub browser_profiles: &'static str,
    pub browser_profiles_hint: &'static str,
    pub browser_default_profile: &'static str,
    pub browser_no_profile: &'static str,
    pub browser_add_profile: &'static str,
    pub browser_edit_profile: &'static str,
    pub browser_delete_profile: &'static str,
    pub browser_delete_hint: &'static str,
    pub browser_profile_name: &'static str,
    pub browser_profile_mode: &'static str,
    pub browser_ephemeral: &'static str,
    pub browser_persistent: &'static str,
    pub browser_ephemeral_hint: &'static str,
    pub browser_persistent_hint: &'static str,
    pub browser_profile_color: &'static str,
    pub browser_profile_colors: [&'static str; radiance_browser::ProfileColor::ALL.len()],
    pub browser_save_profile: &'static str,
    pub browser_invalid_profile: &'static str,
    pub browser_profile_changed: &'static str,
    pub browser_profile_removed_draft: &'static str,
    pub browser_profile_deleting: &'static str,
    pub browser_profile_error: &'static str,
    pub browser_profiles_unavailable: &'static str,
    pub browser_security_working: &'static str,
    pub browser_security_failed: &'static str,
    pub browser_security_locked: &'static str,
    pub browser_security_retry: &'static str,
    pub browser_security_temporary: &'static str,
    pub browser_security_temporary_hint: &'static str,
    pub text_size: &'static str,
    pub text_size_hint: &'static str,
    pub text_size_default: &'static str,
    pub settings_graphics: &'static str,
    pub graphics_software: &'static str,
    pub graphics_in_use: &'static str,
    pub graphics_restart_hint: &'static str,
    pub graphics_fallback_hint: &'static str,
    pub settings_downloads: &'static str,
    pub settings_notifications: &'static str,
    pub settings_notifications_hint: &'static str,
    pub notification_started_setting: &'static str,
    pub notification_started_title: &'static str,
    pub notification_started_body: &'static str,
    pub notification_completed_setting: &'static str,
    pub notification_network_failed_setting: &'static str,
    pub notification_restarted_setting: &'static str,
    pub notification_action_required_setting: &'static str,
    pub notification_test: &'static str,
    pub notification_test_sender_missing: &'static str,
    pub notification_test_unconfirmed: &'static str,
    pub notification_test_sound_unavailable: &'static str,
    pub notification_sound_desktop: &'static str,
    pub notification_sound_silent: &'static str,
    pub notification_sound_crystal: &'static str,
    pub notification_sound_pulse: &'static str,
    pub notification_sound_custom: &'static str,
    pub notification_sound_browse: &'static str,
    pub notification_sound_test: &'static str,
    pub notification_sound_hint: &'static str,
    pub notification_sound_file_hint: &'static str,
    pub notification_sound_label: &'static str,
    pub notification_toggle_hint: &'static str,
    pub notification_sound_failed: &'static str,
    pub notification_sound_busy: &'static str,
    pub settings_connection: &'static str,
    pub proxy_heading: &'static str,
    pub proxy_direct: &'static str,
    pub proxy_system: &'static str,
    pub proxy_manual: &'static str,
    pub proxy_unavailable: &'static str,
    pub proxy_active: &'static str,
    pub proxy_scope: &'static str,
    pub proxy_apply: &'static str,
    pub proxy_invalid: &'static str,
    pub proxy_pending: &'static str,
    pub proxy_blocked: &'static str,
    pub proxy_advanced: &'static str,
    pub proxy_pac: &'static str,
    pub proxy_type: &'static str,
    pub proxy_host: &'static str,
    pub proxy_port: &'static str,
    pub proxy_route_scope: &'static str,
    pub proxy_route_required: &'static str,
    pub proxy_advanced_hint: &'static str,
    pub proxy_http_route: &'static str,
    pub proxy_https_route: &'static str,
    pub proxy_pac_url: &'static str,
    pub proxy_pac_hint: &'static str,
    pub proxy_pac_invalid: &'static str,
    pub proxy_credentials: &'static str,
    pub proxy_auth_edit: &'static str,
    pub proxy_auth_pending: &'static str,
    pub proxy_auth_active: &'static str,
    pub proxy_auth_needed: &'static str,
    pub proxy_auth_none: &'static str,
    pub proxy_session_only: &'static str,
    pub proxy_auth_warning: &'static str,
    pub proxy_username: &'static str,
    pub proxy_password: &'static str,
    pub proxy_cancel: &'static str,
    pub proxy_auth_disable: &'static str,
    pub proxy_auth_done: &'static str,
    pub connection_speed: &'static str,
    pub connection_speed_enabled: &'static str,
    pub connection_speed_value: &'static str,
    pub connection_speed_hint: &'static str,
    pub connection_speed_invalid: &'static str,
    pub connection_quota: &'static str,
    pub connection_quota_enabled: &'static str,
    pub connection_quota_value: &'static str,
    pub connection_quota_period: &'static str,
    pub connection_quota_warn: &'static str,
    pub connection_quota_near: &'static str,
    pub connection_quota_reached: &'static str,
    pub connection_quota_hint: &'static str,
    pub connection_quota_invalid: &'static str,
    pub clipboard_autofill: &'static str,
    pub partial_directory: &'static str,
    pub partial_directory_default: &'static str,
    pub partial_directory_hint: &'static str,
    pub partial_directory_reset: &'static str,
    pub preserve_remote_modified: &'static str,
    pub download_user_agent: &'static str,
    pub download_user_agent_hint: &'static str,
    pub download_user_agent_invalid: &'static str,
    pub theme: &'static str,
    pub language: &'static str,
    pub system_language: &'static str,
    pub max_connections: &'static str,
    pub max_connections_hint: &'static str,
    pub units: &'static str,
    pub units_iec: &'static str,
    pub units_si: &'static str,
    pub built_in_extensions: &'static str,
    pub extensions_hint: &'static str,
    pub category_settings: &'static str,
    pub category_name: &'static str,
    pub category_extensions: &'static str,
    pub category_folder: &'static str,
    pub category_default: &'static str,
    pub remember_folder: &'static str,
    pub settings_write_error: &'static str,
    pub invalid_category: &'static str,
    pub restart: &'static str,
    pub session: &'static str,
    pub demo_session: &'static str,
    pub pending: &'static str,
    pub paused: &'static str,
    pub waiting_to_retry: &'static str,
    pub date_pattern: &'static str,
    pub duration_units: [&'static str; 4],
    pub all_statuses: &'static str,
    pub file_types: &'static str,
    pub history: &'static str,
    pub use_light: &'static str,
    pub use_dark: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
