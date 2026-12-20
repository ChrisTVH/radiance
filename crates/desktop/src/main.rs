#![forbid(unsafe_code)]

mod app;
mod graphics;
mod profile;
mod runtime;
mod ui;

use graphics::{Backend, WORKER_ARG};
use iced::{Color, Theme, theme::Palette};
use radiance_desktop::theme::*;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    let worker = args.peek().is_some_and(|arg| arg == WORKER_ARG);
    let backend = if worker {
        args.next();
        let Some(backend) = args
            .next()
            .as_deref()
            .and_then(std::ffi::OsStr::to_str)
            .and_then(Backend::parse)
        else {
            return ExitCode::from(2);
        };
        Some(backend)
    } else {
        None
    };
    let mode = args.next();
    if !worker
        && mode
            .as_deref()
            .is_some_and(|arg| arg == "--version" || arg == "-V")
        && args.peek().is_none()
    {
        println!("Radiance {}", radiance_http::BUILD_VERSION);
        return ExitCode::SUCCESS;
    }
    let Some(engine) =
        runtime::worker::Engine::parse(mode.as_deref()).filter(|_| args.next().is_none())
    else {
        eprintln!("Usage: radiance [--version | --demo | --demo=unknown | --demo=error]");
        return ExitCode::from(2);
    };

    if let Some(backend) = backend {
        match run(engine, backend) {
            Ok(()) => ExitCode::SUCCESS,
            Err(iced::Error::GraphicsCreationFailed(error)) if backend.fallback().is_some() => {
                let next = backend.fallback().expect("a fallback is available");
                eprintln!(
                    "Radiance: {} graphics unavailable ({error}); trying {}.",
                    backend.id(),
                    next.id()
                );
                eprintln!(
                    "Radiance: could not start {}: {}",
                    next.id(),
                    next.launch(mode.as_deref())
                );
                ExitCode::FAILURE
            }
            Err(error) => {
                eprintln!("Radiance: {error:?}");
                ExitCode::FAILURE
            }
        }
    } else {
        let preferred = (engine == runtime::worker::Engine::Real)
            .then(radiance_desktop::resume::Profile::system)
            .and_then(Result::ok)
            .as_ref()
            .and_then(profile::preferences::Preferences::load)
            .map_or_else(Backend::default, |preferences| preferences.graphics);
        eprintln!(
            "Radiance: could not start {}: {}",
            preferred.id(),
            preferred.launch(mode.as_deref())
        );
        ExitCode::FAILURE
    }
}

fn run(engine: runtime::worker::Engine, backend: Backend) -> iced::Result {
    iced::application(
        move || {
            let mut app = app::App::new(engine);
            app.graphics = backend;
            let check = app.check_completed_files();
            (app, check)
        },
        app::App::update,
        ui::views::view,
    )
    .font(ui::dialogs::picker_icons::BYTES)
    .subscription(app::App::subscription)
    .title("Radiance")
    .window(iced::window::Settings {
        size: iced::Size::new(1110.0, 720.0),
        icon: Some(ui::icon::app_icon()),
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "radiance".to_owned(),
            ..Default::default()
        },
        ..iced::window::Settings::default()
    })
    .theme(|app: &app::App| {
        let colors = app.appearance.palette();
        Theme::custom_with_fn(
            match app.appearance.settled() {
                Appearance::Dark => "Aquarelle Cymbidum",
                Appearance::Light => "Aquarelle Cymbidum Light",
            }
            .to_owned(),
            Palette {
                background: color(colors.background),
                text: color(colors.text),
                primary: color(colors.bar),
                success: color(colors.success),
                warning: color(colors.warning),
                danger: color(colors.error),
            },
            |palette| {
                let mut extended = iced::theme::palette::Extended::generate(palette);
                extended.is_dark = app.appearance.settled() == Appearance::Dark;
                extended
            },
        )
    })
    .run()
}

fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}
