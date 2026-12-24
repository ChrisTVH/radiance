//! A private GTK presentation endpoint. The main program remains the sole owner
//! of the desktop window, application model, download workers, and settings.
mod outbox;
mod window;

use iced::futures::{SinkExt, StreamExt, channel::mpsc};
use outbox::EventSink;
use radiance_browser::gtk::{self, gio, glib, prelude::*};
use radiance_desktop::browser_bridge::{self as bridge, HostCommand};
use radiance_desktop::browser_bridge::{BrowserFrame, HostEvent};
use radiance_platform::offscreen::{Compositor, Event as CompositorEvent};
use std::path::PathBuf;
use std::{cell::RefCell, io, sync::mpsc as sync, thread, time::Duration};
use window::Host;

fn private_compositor(sink: &EventSink, size: [u32; 2]) -> io::Result<Compositor> {
    let path = std::env::var_os("WAYLAND_DISPLAY")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("missing private Wayland endpoint"))?;
    if std::env::var_os("WAYLAND_SOCKET").is_some()
        || std::env::var_os("GDK_BACKEND").as_deref() != Some(std::ffi::OsStr::new("wayland"))
    {
        return Err(io::Error::other("private Wayland display required"));
    }
    let sink = sink.clone();
    Compositor::start(
        &path,
        size.map(|v| v.clamp(1, 8192)),
        move |event| match event {
            CompositorEvent::Frame {
                width,
                height,
                rgba,
            } => sink.emit(HostEvent::BrowserFrame(BrowserFrame {
                width,
                height,
                rgba,
            })),
            CompositorEvent::Ime(state) => {
                sink.emit(HostEvent::BrowserIme(state.map(|spec| bridge::ImeSpec {
                    generation: spec.generation,
                    cursor: spec.cursor,
                    secure: spec.secure,
                })))
            }
            CompositorEvent::Cursor(s) => sink.emit(HostEvent::BrowserCursor(s)),
            CompositorEvent::Clipboard(s) => sink.emit(HostEvent::BrowserClipboard(s)),
            CompositorEvent::Failed(_) => sink.fail("The private browser compositor stopped."),
        },
    )
}

pub(super) fn run() -> io::Result<()> {
    bridge::read_hello(io::stdin().lock())?;
    let mut output =
        radiance_platform::process::ipc::InheritedOutput::open(Duration::from_secs(3))?;
    bridge::write_hello(&mut output)?;
    let HostCommand::Configure(config) = bridge::read_command(io::stdin().lock())? else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing initial browser configuration",
        ));
    };
    glib::set_prgname(Some("radiance"));
    let (sink, failed) = EventSink::new();
    let compositor = match private_compositor(&sink, config.size).and_then(|c| {
        gtk::init().map_err(io::Error::other)?;
        Ok(c)
    }) {
        Ok(c) => c,
        Err(e) => {
            let _ = bridge::write_event(
                &mut output,
                &HostEvent::Failed("Could not open the private browser display.".into()),
            );
            return Err(e);
        }
    };

    let (mut sender, commands) = mpsc::channel(0);
    thread::Builder::new()
        .name("browser-commands".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            // A bounded handoff prevents a backlog of full-resolution buffers
            // while the compositor or main thread is busy.
            let context = glib::MainContext::new();
            while let Ok(command) = bridge::read_command(&mut input) {
                let stop = matches!(command, HostCommand::Stop);
                if context.block_on(sender.send(command)).is_err() || stop {
                    break;
                }
            }
        })?;
    let end = sink.clone();
    let queue = sink.clone();
    let (done, stopped) = sync::channel();
    thread::Builder::new()
        .name("browser-events".into())
        .spawn(move || {
            while let Some(event) = queue.next() {
                if bridge::write_event(&mut output, &event).is_err() {
                    queue.abort();
                    break;
                }
            }
            // Dropping stdout's lock/file duplicate would leave fd 1 live while
            // a retired process waits for WebKit. End this half immediately.
            let _ = output.close_write();
            let _ = done.send(());
        })?;
    let application = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    let startup = RefCell::new(Some((config, commands, failed, compositor)));
    application.connect_activate(move |application| {
        let Some((config, mut commands, failed, compositor)) = startup.take() else {
            return;
        };
        let host = Host::new(application, sink.clone(), *config, compositor);
        let hold = application.hold();
        host.ready();
        retire_on_channel_failure(&host, failed);
        glib::spawn_future_local(async move {
            let _hold = hold;
            while let Some(command) = commands.next().await {
                host.command(command);
            }
            // Even if the owner disappears, finish already accepted native
            // transfers. No new browser session is allowed during retirement.
            host.owner_gone();
        });
    });
    let exit = application.run_with_args(&["radiance-browser-host"]);
    end.finish();
    // Never hang on a peer which has stopped reading its pipe.
    let _ = stopped.recv_timeout(std::time::Duration::from_secs(2));
    if exit == glib::ExitCode::SUCCESS {
        Ok(())
    } else {
        Err(io::Error::other("native presentation exited"))
    }
}

fn retire_on_channel_failure(
    host: &std::rc::Rc<Host>,
    failed: iced::futures::channel::oneshot::Receiver<()>,
) {
    let weak = std::rc::Rc::downgrade(host);
    glib::spawn_future_local(async move {
        if failed.await.is_ok()
            && let Some(host) = weak.upgrade()
        {
            host.owner_gone();
        }
    });
}
