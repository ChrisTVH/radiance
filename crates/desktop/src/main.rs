#![forbid(unsafe_code)]

#[cfg(all(feature = "browser", target_os = "linux"))]
mod accessibility;
mod app;
mod graphics;
#[cfg(all(feature = "browser", target_os = "linux"))]
mod host;
mod presentation_examples;
mod profile;
mod runtime;
#[cfg(test)]
#[path = "test_support/keyring.rs"]
mod test_keyring;
mod ui;

use graphics::{Backend, WORKER_ARG};
use iced::Color;
use radiance_desktop::{
    i18n::{Language, render},
    theme::Rgb,
};
use std::process::ExitCode;

const AUTOSTART_ARG: &str = "--autostart";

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
    let language = Language::system();
    let catalog = language.catalog();
    if !worker
        && mode
            .as_deref()
            .is_some_and(|arg| arg == "--export-presentation-examples")
    {
        let adopt_existing = args.peek().is_some_and(|arg| arg == "--adopt-existing");
        if adopt_existing {
            args.next();
        }
        if args.peek().is_none() {
            return match presentation_examples::export(adopt_existing) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!(
                        "{}",
                        render(
                            catalog.desktop_cli_export_failed.as_ref(),
                            &[("error", error.to_string().as_str())]
                        )
                    );
                    ExitCode::FAILURE
                }
            };
        }
    }
    let login_start = mode.as_deref().is_some_and(|arg| arg == AUTOSTART_ARG);
    let engine_mode = if login_start { None } else { mode.as_deref() };
    let Some(engine) =
        runtime::worker::Engine::parse(engine_mode).filter(|_| args.next().is_none())
    else {
        eprintln!(
            "{}",
            render(
                catalog.desktop_cli_usage.as_ref(),
                &[(
                    "command",
                    "radiance [--version | --export-presentation-examples [--adopt-existing] | --autostart | --demo | --demo=unknown | --demo=error]"
                )]
            )
        );
        return ExitCode::from(2);
    };
    if !worker && engine == runtime::worker::Engine::Real {
        // Bring older per-user launchers up to date without enabling autostart.
        let _ = radiance_platform::autostart::refresh_registration();
    }

    if let Some(backend) = backend {
        match run(engine, backend, login_start) {
            Ok(()) => ExitCode::SUCCESS,
            Err(iced::Error::GraphicsCreationFailed(error)) if backend.fallback().is_some() => {
                let next = backend.fallback().expect("a fallback is available");
                eprintln!(
                    "{}",
                    render(
                        catalog.desktop_cli_graphics_unavailable.as_ref(),
                        &[
                            ("backend", backend.id()),
                            ("error", error.to_string().as_str()),
                            ("next", next.id())
                        ]
                    )
                );
                eprintln!(
                    "{}",
                    render(
                        catalog.desktop_cli_start_failed.as_ref(),
                        &[
                            ("backend", next.id()),
                            ("error", next.launch(mode.as_deref()).to_string().as_str())
                        ]
                    )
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
            "{}",
            render(
                catalog.desktop_cli_start_failed.as_ref(),
                &[
                    ("backend", preferred.id()),
                    (
                        "error",
                        preferred.launch(mode.as_deref()).to_string().as_str()
                    )
                ]
            )
        );
        ExitCode::FAILURE
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
fn run(engine: runtime::worker::Engine, backend: Backend, login_start: bool) -> iced::Result {
    host::run(engine, backend, login_start)
}

#[cfg(not(all(feature = "browser", target_os = "linux")))]
fn run(engine: runtime::worker::Engine, backend: Backend, login_start: bool) -> iced::Result {
    iced::daemon(
        move || {
            let mut app = app::App::new(engine);
            app.graphics = backend;
            app.start_session(login_start)
        },
        app::App::update,
        daemon_view,
    )
    .font(ui::dialogs::picker_icons::BYTES)
    .subscription(app::App::subscription)
    .title(|_: &app::App, _| String::from("Radiance"))
    .theme(|app: &app::App, _| app.appearance.iced_theme())
    // Iced multiplies this factor by the compositor's native scale.
    .scale_factor(|app: &app::App, _| app.preferences.text_size.factor())
    .run()
}

#[cfg(not(all(feature = "browser", target_os = "linux")))]
fn daemon_view(app: &app::App, _: iced::window::Id) -> iced::Element<'_, app::Message> {
    ui::views::view(app)
}

pub(crate) fn window_settings() -> iced::window::Settings {
    iced::window::Settings {
        size: iced::Size::new(1110.0, 720.0),
        icon: Some(ui::icon::app_icon()),
        exit_on_close_request: false,
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "radiance".to_owned(),
            ..Default::default()
        },
        ..iced::window::Settings::default()
    }
}

fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}
