//! Local civil-time input for scheduled downloads on Linux.

use chrono::{DateTime, Datelike, Days, Months, NaiveDate, NaiveDateTime, Timelike, Utc};
use std::{
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ClockFormat {
    #[default]
    System,
    H12,
    H24,
}

impl ClockFormat {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::H12, Self::H24];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::H12 => "12",
            Self::H24 => "24",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.id() == value)
    }

    fn twelve_hour(self) -> bool {
        match self {
            Self::System => system_uses_twelve_hour_clock(),
            Self::H12 => true,
            Self::H24 => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Recurrence {
    #[default]
    Once,
    Daily,
    Weekly,
}

#[cfg(test)]
impl Recurrence {
    pub(crate) const ALL: [Self; 3] = [Self::Once, Self::Daily, Self::Weekly];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|recurrence| recurrence.id() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScheduleForm {
    month: NaiveDate,
    day: Option<u32>,
    clock: String,
    twelve_hour: bool,
    format: ClockFormat,
    pm: bool,
    recurrence: Recurrence,
}

const LOCAL_FORMAT: &str = "%Y-%m-%d %H:%M";

impl ScheduleForm {
    pub(crate) fn new(format: ClockFormat) -> Self {
        let next = SystemTime::now() + std::time::Duration::from_secs(5 * 60);
        let datetime = next
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|unix| local_at(unix.as_secs()))
            .unwrap_or_else(|| DateTime::<Utc>::from(next).naive_utc());
        Self::from_local(datetime, format, format.twelve_hour())
    }

    fn from_local(datetime: NaiveDateTime, format: ClockFormat, twelve_hour: bool) -> Self {
        let (pm, hour12) = datetime.hour12();
        Self {
            month: datetime.date().with_day(1).expect("first day of month"),
            day: Some(datetime.day()),
            clock: format!(
                "{:02}:{:02}",
                if twelve_hour { hour12 } else { datetime.hour() },
                datetime.minute()
            ),
            twelve_hour,
            format,
            pm,
            recurrence: Recurrence::default(),
        }
    }

    pub(crate) fn reformat(&mut self, format: ClockFormat) {
        if format == self.format {
            return;
        }
        let twelve_hour = format.twelve_hour();
        self.format = format;
        if twelve_hour == self.twelve_hour {
            return;
        }
        let parts = self.time_parts();
        self.twelve_hour = twelve_hour;
        if let Some((hour, minute)) = parts {
            self.pm = hour >= 12;
            let hour = if twelve_hour {
                (hour + 11) % 12 + 1
            } else {
                hour
            };
            self.clock = format!("{hour:02}:{minute:02}");
        } else {
            // Do not reinterpret an invalid partial entry as a valid wall time.
            self.clock.clear();
        }
    }

    pub(crate) fn move_month(&mut self, delta: i32) {
        let amount = Months::new(delta.unsigned_abs());
        let month = if delta.is_negative() {
            self.month.checked_sub_months(amount)
        } else {
            self.month.checked_add_months(amount)
        };
        if let Some(month) = month.filter(|month| (1..=9998).contains(&month.year()))
            && month != self.month
        {
            self.month = month;
            self.day = None;
        }
    }

    pub(crate) fn select_day(&mut self, day: u32) {
        if self.month.with_day(day).is_some() {
            self.day = Some(day);
        }
    }

    pub(crate) fn year(&self) -> i32 {
        self.month.year()
    }

    pub(crate) fn month(&self) -> u32 {
        self.month.month()
    }

    pub(crate) fn selected_day(&self) -> Option<u32> {
        self.day
    }

    pub(crate) fn leading_days(&self) -> u32 {
        self.month.weekday().num_days_from_monday()
    }

    pub(crate) fn days_in_month(&self) -> u32 {
        self.month
            .checked_add_months(Months::new(1))
            .and_then(|month| month.pred_opt())
            .expect("next month of supported year")
            .day()
    }

    pub(crate) fn hour(&self) -> &str {
        clock_parts(&self.clock).map_or("", |parts| parts.0)
    }

    pub(crate) fn minute(&self) -> &str {
        clock_parts(&self.clock).map_or("", |parts| parts.1)
    }

    pub(crate) fn is_12_hour(&self) -> bool {
        self.twelve_hour
    }

    pub(crate) fn is_pm(&self) -> bool {
        self.pm
    }

    pub(crate) fn clock_text(&self) -> &str {
        &self.clock
    }

    pub(crate) fn set_clock(&mut self, value: String) {
        if valid_clock_input(&value) {
            self.clock = value;
        }
    }

    pub(crate) fn normalize_clock(&mut self) {
        if self.time_parts().is_some()
            && let (Ok(hour), Ok(minute)) =
                (self.hour().parse::<u32>(), self.minute().parse::<u32>())
        {
            self.clock = format!("{hour:02}:{minute:02}");
        }
    }

    pub(crate) fn set_pm(&mut self, pm: bool) {
        self.pm = pm;
    }

    pub(crate) fn recurrence(&self) -> Recurrence {
        self.recurrence
    }

    pub(crate) fn set_recurrence(&mut self, recurrence: Recurrence) {
        self.recurrence = recurrence;
    }

    pub(crate) fn valid_fields(&self) -> bool {
        self.selected_local_time().is_some()
    }

    fn time_parts(&self) -> Option<(u32, u32)> {
        let hour = self.hour().parse::<u32>().ok()?;
        let minute = self.minute().parse::<u32>().ok()?;
        let hour = if self.twelve_hour {
            (1..=12)
                .contains(&hour)
                .then_some(hour % 12 + u32::from(self.pm) * 12)?
        } else {
            hour
        };
        (hour < 24 && minute < 60).then_some((hour, minute))
    }

    fn selected_local_time(&self) -> Option<NaiveDateTime> {
        let (hour, minute) = self.time_parts()?;
        self.month.with_day(self.day?)?.and_hms_opt(hour, minute, 0)
    }

    pub(crate) fn unix_seconds(&self) -> Option<u64> {
        let target = resolve_local(self.selected_local_time()?, None)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        (target > now).then_some(target)
    }
}

/// Returns the next calendar occurrence strictly after both supplied times.
pub(crate) fn next_occurrence(previous: u64, after: u64, recurrence: Recurrence) -> Option<u64> {
    next_occurrence_in(previous, after, recurrence, None)
}

fn next_occurrence_in(
    previous: u64,
    after: u64,
    recurrence: Recurrence,
    zone: Option<&str>,
) -> Option<u64> {
    let period = match recurrence {
        Recurrence::Once => return None,
        Recurrence::Daily => 1,
        Recurrence::Weekly => 7,
    };
    let cutoff = after.max(previous);
    let anchor = local_at_in(previous, zone)?;
    let today = local_at_in(cutoff, zone)?.date();
    let elapsed_days = (today - anchor.date()).num_days().max(0) as u64;
    // Start at the calendar occurrence at or before today's date, or the
    // first repeat if it has not arrived yet. Do not replay missed work.
    let first = (elapsed_days / period).max(1);
    for repeats in (first..).take(8) {
        let day = anchor
            .date()
            .checked_add_days(Days::new(repeats.checked_mul(period)?))?;
        if !(1..=9998).contains(&day.year()) {
            return None;
        }
        if let Some(epoch) = resolve_local(day.and_time(anchor.time()), zone)
            && epoch > cutoff
        {
            return Some(epoch);
        }
    }
    None
}

fn valid_clock_input(text: &str) -> bool {
    let digits =
        |part: &str, max| part.len() <= max && part.bytes().all(|byte| byte.is_ascii_digit());
    match text.split_once(':') {
        Some((hour, minute)) => digits(hour, 2) && digits(minute, 2),
        None => digits(text, 4),
    }
}

fn clock_parts(text: &str) -> Option<(&str, &str)> {
    text.split_once(':').or_else(|| {
        (text.len() == 4)
            .then(|| text.split_at_checked(2))
            .flatten()
    })
}

fn system_uses_twelve_hour_clock() -> bool {
    let output = Command::new("/usr/bin/locale")
        .args(["-k", "t_fmt"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok();
    output
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .is_some_and(|value| uses_twelve_hour_clock(&value))
}

fn uses_twelve_hour_clock(format: &str) -> bool {
    // Match hour/AM-PM conversions, not percentages printed literally.
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            let mut directive = chars.next();
            while directive.is_some_and(|ch| matches!(ch, '-' | '_' | '0' | 'E' | 'O')) {
                directive = chars.next();
            }
            if directive.is_some_and(|ch| matches!(ch, 'I' | 'l' | 'r' | 'p' | 'P')) {
                return true;
            }
        }
    }
    false
}

fn date(input: &str, format: &str, zone: Option<&str>) -> Option<String> {
    // Use the system tzdata through GNU date, without a shell or PATH lookup.
    // Locale is fixed only for the numeric output; TZ and /etc/localtime keep
    // their normal precedence. The override exists for deterministic tests.
    let mut command = Command::new("/usr/bin/date");
    command
        .args(["--date", input, format])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(zone) = zone {
        command.env("TZ", zone);
    }
    let output = command.output().ok()?;
    if !output.status.success() || output.stdout.len() > 64 {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim_end().to_owned())
}

fn local_at(epoch: u64) -> Option<NaiveDateTime> {
    local_at_in(epoch, None)
}

fn local_at_in(epoch: u64, zone: Option<&str>) -> Option<NaiveDateTime> {
    let local = date(&format!("@{epoch}"), "+%Y-%m-%d %H:%M", zone)?;
    NaiveDateTime::parse_from_str(&local, LOCAL_FORMAT).ok()
}

fn resolve_local(local: NaiveDateTime, zone: Option<&str>) -> Option<u64> {
    let wall = local.format(LOCAL_FORMAT).to_string();
    let result = date(&wall, "+%s|%Y-%m-%d %H:%M", zone)?;
    let (epoch, displayed) = result.split_once('|')?;
    // Reject gaps, as well as overlaps caused by moving the clock backwards.
    let epoch: u64 = epoch.parse().ok()?;
    if displayed != wall {
        return None;
    }
    let nearby = [
        epoch.saturating_sub(86_400),
        epoch,
        epoch.checked_add(86_400)?,
    ];
    let offsets = date_batch(&nearby, "+%::z", zone)?;
    let current = offset_seconds(offsets.lines().nth(1)?)?;
    let alternatives: Vec<u64> = offsets
        .lines()
        .filter_map(offset_seconds)
        .filter(|offset| *offset != current)
        .filter_map(|offset| epoch.checked_add_signed(current - offset))
        .collect();
    if !alternatives.is_empty()
        && date_batch(&alternatives, "+%Y-%m-%d %H:%M", zone)?
            .lines()
            .any(|time| time == wall)
    {
        return None;
    }
    Some(epoch)
}

fn offset_seconds(raw: &str) -> Option<i64> {
    let sign = match raw.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let mut pieces = raw.get(1..)?.split(':');
    let hours = pieces.next()?.parse::<i64>().ok()?;
    let minutes = pieces.next()?.parse::<i64>().ok()?;
    let seconds = pieces.next()?.parse::<i64>().ok()?;
    (hours <= 24 && minutes <= 59 && seconds <= 59 && pieces.next().is_none())
        .then_some(sign * (hours * 3600 + minutes * 60 + seconds))
}

/// Formats queue deadlines in one system-timezone conversion, off the UI thread.
pub(crate) fn queue_labels(times: Vec<(u64, u64)>, format: ClockFormat) -> Vec<(u64, String)> {
    queue_labels_for(times, format.twelve_hour(), None).unwrap_or_default()
}

fn queue_labels_for(
    times: Vec<(u64, u64)>,
    twelve_hour: bool,
    zone: Option<&str>,
) -> Option<Vec<(u64, String)>> {
    if times.is_empty() {
        return Some(Vec::new());
    }
    let format = if twelve_hour {
        "+%Y-%m-%d %I:%M %p %:z"
    } else {
        "+%Y-%m-%d %H:%M %:z"
    };
    let epochs: Vec<_> = times.iter().map(|(_, epoch)| *epoch).collect();
    let text = date_batch(&epochs, format, zone)?;
    let lines = text.lines();
    if lines.clone().count() != times.len() {
        return None;
    }
    Some(
        times
            .into_iter()
            .zip(lines)
            .map(|((id, _), label)| (id, label.to_owned()))
            .collect(),
    )
}

fn date_batch(epochs: &[u64], format: &str, zone: Option<&str>) -> Option<String> {
    use std::io::Write;

    let mut command = Command::new("/usr/bin/date");
    command
        .args(["--file=-", format])
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(zone) = zone {
        command.env("TZ", zone);
    }
    let mut child = command.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    // Feed the child while collecting stdout so neither pipe can deadlock.
    let output = std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            for epoch in epochs {
                writeln!(stdin, "@{epoch}")?;
            }
            Ok::<_, std::io::Error>(())
        });
        let output = child.wait_with_output().ok()?;
        writer.join().ok()?.ok()?;
        output.status.success().then_some(output.stdout)
    })?;
    String::from_utf8(output).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(input: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(input, LOCAL_FORMAT).unwrap()
    }

    #[test]
    fn calendar_handles_leap_months_and_reselects_in_each_month() {
        let mut form = ScheduleForm::from_local(at("2028-01-31 23:20"), ClockFormat::H24, false);
        form.move_month(1);
        assert_eq!(
            (form.year(), form.month(), form.leading_days()),
            (2028, 2, 1)
        );
        assert_eq!(form.days_in_month(), 29);
        assert_eq!(form.selected_day(), None);
        form.select_day(30);
        assert!(!form.valid_fields());
        form.select_day(29);
        assert!(form.valid_fields());
    }

    #[test]
    fn noon_midnight_and_numeric_bounds_are_unambiguous() {
        let mut form = ScheduleForm::from_local(at("2030-01-01 00:20"), ClockFormat::H12, true);
        assert_eq!(form.hour(), "12");
        assert_eq!(form.selected_local_time().unwrap().hour(), 0);
        form.set_pm(true);
        assert_eq!(form.selected_local_time().unwrap().hour(), 12);
        form.set_clock("00:20".to_owned());
        assert!(!form.valid_fields());
        form.set_clock("1:60".to_owned());
        assert!(!form.valid_fields());
        assert!(uses_twelve_hour_clock("t_fmt=\"%r\""));
        assert!(!uses_twelve_hour_clock("t_fmt=\"%T %%p\""));
    }

    #[test]
    fn clock_accepts_partial_edits_and_normalizes_complete_values() {
        let mut form = ScheduleForm::from_local(at("2030-01-01 00:20"), ClockFormat::H24, false);
        for partial in ["00:", "0:", ":", "", "1", "123", ":23"] {
            form.set_clock(partial.to_owned());
            assert_eq!(form.clock_text(), partial);
            assert!(!form.valid_fields());
            form.normalize_clock();
            assert_eq!(form.clock_text(), partial);
        }
        for (edit, canonical) in [("0000", "00:00"), ("9:05", "09:05"), ("9:5", "09:05")] {
            form.set_clock(edit.to_owned());
            assert!(form.valid_fields());
            form.normalize_clock();
            assert_eq!(form.clock_text(), canonical);
        }
        for invalid in ["１２", "9::05", "999:05", "12345", "1 05"] {
            form.set_clock(invalid.to_owned());
            assert_eq!(form.clock_text(), "09:05");
        }
        form.set_clock("13:".to_owned());
        form.reformat(ClockFormat::H12);
        assert_eq!(form.clock_text(), "");
        assert!(!form.valid_fields());
    }

    #[test]
    fn explicit_clock_overrides_preserve_noon_and_midnight() {
        for format in ClockFormat::ALL {
            assert_eq!(ClockFormat::parse(format.id()), Some(format));
        }
        for (value, pm) in [("2030-01-01 00:20", false), ("2030-01-01 12:20", true)] {
            let local = at(value);
            let mut form = ScheduleForm::from_local(local, ClockFormat::H24, false);
            form.reformat(ClockFormat::H12);
            assert!(form.is_12_hour());
            assert_eq!((form.hour(), form.minute(), form.is_pm()), ("12", "20", pm));
            assert_eq!(form.selected_local_time(), Some(local));
            form.reformat(ClockFormat::H24);
            assert!(!form.is_12_hour());
            assert_eq!(form.selected_local_time(), Some(local));
        }
    }

    #[test]
    fn queue_batch_preserves_ids_and_formats_local_deadlines() {
        let times = vec![(8, 0), (3, 43_200)];
        let labels = queue_labels_for(times.clone(), false, Some("EST5")).unwrap();
        assert_eq!(
            labels,
            vec![
                (8, "1969-12-31 19:00 -05:00".into()),
                (3, "1970-01-01 07:00 -05:00".into())
            ]
        );
        let labels = queue_labels_for(times, true, Some("EST5")).unwrap();
        assert_eq!(labels[0], (8, "1969-12-31 07:00 PM -05:00".into()));
        assert!(queue_labels_for(vec![(8, u64::MAX)], false, Some("UTC0")).is_none());
    }

    #[test]
    fn linux_conversion_rejects_spring_gap_and_repeated_hour() {
        let zone = Some("EST5EDT,M3.2.0/2,M11.1.0/2");
        assert_eq!(resolve_local(at("2026-03-08 02:30"), zone), None);
        assert_eq!(resolve_local(at("2026-11-01 01:30"), zone), None);
        assert_eq!(
            resolve_local(at("2026-11-01 02:30"), zone),
            Some(at("2026-11-01 07:30").and_utc().timestamp() as u64)
        );
    }
    #[test]
    fn recurring_schedules_skip_dst_gaps_and_overlaps_without_drifting() {
        let zone = Some("EST5EDT,M3.2.0/2,M11.1.0/2");
        for (before, next) in [
            ("2026-03-07 02:30", "2026-03-09 02:30"),
            ("2026-10-31 01:30", "2026-11-02 01:30"),
        ] {
            let previous = resolve_local(at(before), zone).unwrap();
            assert_eq!(
                next_occurrence_in(previous, previous, Recurrence::Daily, zone),
                resolve_local(at(next), zone)
            );
        }
    }

    #[test]
    fn weekly_schedules_skip_missed_occurrences_and_keep_the_selected_weekday() {
        let zone = Some("EST5EDT,M3.2.0/2,M11.1.0/2");
        let previous = resolve_local(at("2025-12-07 10:30"), zone).unwrap();
        let after = resolve_local(at("2026-08-02 10:30"), zone).unwrap();
        assert_eq!(
            next_occurrence_in(previous, after, Recurrence::Weekly, zone),
            resolve_local(at("2026-08-09 10:30"), zone)
        );
        assert_eq!(next_occurrence(previous, after, Recurrence::Once), None);
        assert_eq!(next_occurrence(previous, u64::MAX, Recurrence::Daily), None);
        for value in Recurrence::ALL {
            assert_eq!(Recurrence::parse(value.id()), Some(value));
        }
        assert_eq!(Recurrence::parse("monthly"), None);
    }
}
