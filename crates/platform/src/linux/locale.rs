//! Linux locale discovery and date conversion through the system time zone database.
use std::{
    env,
    process::{Command, Stdio},
};

/// Resolve the display locale using POSIX message-locale precedence.
pub fn system_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| env::var(key).ok())
        .find(|value| !value.is_empty())
}

/// Query the operating system's clock format.
pub fn clock_format() -> Option<String> {
    let output = Command::new("/usr/bin/locale")
        .args(["-k", "t_fmt"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok();
    output
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
}

/// Convert one date using GNU date and the system time zone, unless one is supplied.
pub fn format_date(input: &str, format: &str, zone: Option<&str>) -> Option<String> {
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

/// Format a batch of Unix timestamps using GNU date in one process.
pub fn format_date_batch(epochs: &[u64], format: &str, zone: Option<&str>) -> Option<String> {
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
