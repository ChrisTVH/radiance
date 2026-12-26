#![forbid(unsafe_code)]

//! Presentation-only GTK process. No download-manager state or workers live here.
#[cfg(target_os = "linux")]
mod host;
#[cfg(target_os = "linux")]
mod panel;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--version" || args[0] == "-V") {
        println!("Radiance {}", radiance_http::BUILD_VERSION);
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    if args.len() == 4 && args[0] == "--a11y-source-child" {
        let result = args[1]
            .to_str()
            .zip(args[2].to_str().and_then(|v| v.parse::<i32>().ok()))
            .ok_or_else(|| std::io::Error::other("invalid source child request"))
            .and_then(|(kind, parent)| {
                radiance_platform::browser_source::exec_child(
                    kind,
                    parent,
                    std::path::Path::new(&args[3]),
                )
            });
        // Successful exec does not return.
        return if result.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    #[cfg(target_os = "linux")]
    if (args.len() == 1 || (args.len() == 2 && args[1] == "--gpu")) && args[0] == "--stdio-private"
    {
        let gpu = args.len() == 2;
        return match host::run(gpu) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Radiance: browser presentation unavailable: {error}");
                ExitCode::FAILURE
            }
        };
    }
    eprintln!("Radiance: this helper is launched by the download manager.");
    ExitCode::from(2)
}

#[cfg(target_os = "linux")]
fn color(rgb: radiance_desktop::theme::Rgb) -> iced::Color {
    iced::Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}
