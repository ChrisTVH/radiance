//! Localized presentation of numbers, sizes, dates, and durations.
use super::{ByteUnits, Language};
use chrono::{DateTime, Utc};
use std::time::{Duration, SystemTime};

impl Language {
    pub fn format_number(&self, number: u64) -> String {
        let digits = number.to_string();
        let separator = match self {
            Self::English => ',',
            Self::Spanish => '.',
            Self::Custom(resource) => resource.formats.group_separator,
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

    pub fn format_bytes(&self, bytes: u64) -> String {
        self.format_byte_size(bytes, ByteUnits::Iec)
    }

    pub fn format_byte_size(&self, bytes: u64, system: ByteUnits) -> String {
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
            Self::Custom(resource) => resource.formats.decimal_separator,
        };
        format!("{whole}{decimal}{} {}", tenths % 10, units[exponent])
    }

    pub fn format_byte_rate(&self, bytes_per_second: u64, system: ByteUnits) -> String {
        format!("{}/s", self.format_byte_size(bytes_per_second, system))
    }

    /// Return no display value for a timestamp outside the supported calendar.
    pub fn format_date(&self, value: SystemTime) -> Option<String> {
        Self::format_timestamp(value, self.catalog().date_pattern.as_ref())
    }

    pub fn format_history_date(&self, value: SystemTime) -> Option<String> {
        Self::format_timestamp(
            value,
            match self {
                Self::English => "%y-%m-%d %H:%M",
                Self::Spanish => "%d/%m/%y %H:%M",
                Self::Custom(resource) => &resource.formats.history_date_pattern,
            },
        )
    }

    fn format_timestamp(value: SystemTime, pattern: &str) -> Option<String> {
        let (seconds, nanos) = match value.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(elapsed) => (i128::from(elapsed.as_secs()), elapsed.subsec_nanos()),
            Err(error) => {
                let before = error.duration();
                let secs = -i128::from(before.as_secs());
                match before.subsec_nanos() {
                    0 => (secs, 0),
                    nanos => (secs - 1, 1_000_000_000 - nanos),
                }
            }
        };
        let instant = DateTime::<Utc>::from_timestamp(i64::try_from(seconds).ok()?, nanos)?;
        let mut output = String::new();
        instant.format(pattern).write_to(&mut output).ok()?;
        Some(output)
    }

    /// Format an estimated duration, rounding partial seconds up.
    pub fn format_duration(&self, value: Duration) -> String {
        self.format_duration_units(value, false)
    }

    pub fn format_history_duration(&self, value: Duration) -> String {
        self.format_duration_units(value, true)
    }

    fn format_duration_units(&self, value: Duration, compact: bool) -> String {
        let seconds = value
            .as_secs()
            .saturating_add(u64::from(value.subsec_nanos() > 0));
        let magnitudes = [
            seconds / 86_400,
            seconds / 3_600 % 24,
            seconds / 60 % 60,
            seconds % 60,
        ];
        let units = &self.catalog().duration_units;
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
