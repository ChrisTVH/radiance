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

#[cfg(test)]
fn private_compositor(sink: &EventSink, size: [u32; 2]) -> io::Result<Compositor> {
    start_compositor(sink, size, gpu_smoke_requested())
}

#[cfg(test)]
fn gpu_smoke_requested() -> bool {
    let requested = std::env::var("RADIANCE_GTK_SMOKE_GPU").as_deref() == Ok("1");
    assert!(
        !requested || cfg!(feature = "browser-host-gpu"),
        "GPU smoke test requires the browser-host-gpu feature"
    );
    requested
}

fn start_compositor(sink: &EventSink, size: [u32; 2], gpu: bool) -> io::Result<Compositor> {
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
    let size = size.map(|v| v.clamp(1, 8192));
    let callback = move |event| match event {
        CompositorEvent::Frame {
            generation,
            seq,
            width,
            height,
            rgba,
        } => sink.emit(HostEvent::BrowserFrame(BrowserFrame {
            generation,
            seq,
            width,
            height,
            rgba,
        })),
        CompositorEvent::DmabufFrame {
            generation,
            seq,
            device_id,
            width,
            height,
            modifier,
            stride,
            offset,
            plane,
            ready,
        } => sink.emit(HostEvent::BrowserDmabufFrame(bridge::DmabufFrame {
            meta: bridge::DmabufMeta {
                generation,
                seq,
                device_id,
                width,
                height,
                modifier,
                stride,
                offset,
            },
            fds: Some(bridge::DmabufFds { plane, ready }),
        })),
        CompositorEvent::FrameTransportReady { request, selected } => {
            let mode = selected.map_or(bridge::FrameTransport::Rgba, |(device_id, modifier)| {
                bridge::FrameTransport::Dmabuf(bridge::DmabufCaps {
                    device_id,
                    modifiers: vec![modifier],
                })
            });
            sink.emit(HostEvent::FrameTransportReady(
                bridge::FrameTransportOffer { request, mode },
            ));
        }
        CompositorEvent::FrameTransportLost { request } => {
            sink.emit(HostEvent::FrameTransportLost { request })
        }
        CompositorEvent::Ime(state) => {
            sink.emit(HostEvent::BrowserIme(state.map(|spec| bridge::ImeSpec {
                generation: spec.generation,
                cursor: spec.cursor,
                secure: spec.secure,
                clipboard_scope: spec.clipboard_scope,
            })))
        }
        CompositorEvent::KeymapReady { token, success } => {
            sink.emit(HostEvent::KeymapReady { token, success })
        }
        CompositorEvent::Cursor(s) => sink.emit(HostEvent::BrowserCursor(s)),
        CompositorEvent::Clipboard(s) => sink.emit(HostEvent::BrowserClipboard(s)),
        CompositorEvent::PrimaryOwner { revision } => {
            sink.emit(HostEvent::PrimaryOwner { revision })
        }
        CompositorEvent::SelectionDemand(ticket) => {
            sink.emit(HostEvent::SelectionDemand(bridge::SelectionTicket {
                nonce: ticket.nonce,
                scope: ticket.scope,
                kind: match ticket.kind {
                    radiance_platform::offscreen::SelectionKind::Standard => {
                        bridge::SelectionKind::Standard
                    }
                    radiance_platform::offscreen::SelectionKind::Primary => {
                        bridge::SelectionKind::Primary
                    }
                },
            }))
        }
        CompositorEvent::SelectionFinished { nonce } => {
            sink.emit(HostEvent::SelectionFinished { nonce })
        }
        #[cfg(feature = "clipboard-fixture")]
        CompositorEvent::FixtureSelectionRead(_) => {}
        CompositorEvent::Failed(_) => sink.renderer_failed(),
    };
    if gpu {
        #[cfg(feature = "browser-host-gpu")]
        return Compositor::start_gpu(&path, size, callback);
        #[cfg(not(feature = "browser-host-gpu"))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "GPU browser backend is not compiled in",
        ));
    }
    Compositor::start(&path, size, callback)
}

pub(super) fn run(gpu: bool) -> io::Result<()> {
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
    let diagnostics = cfg!(debug_assertions)
        || std::env::var("RADIANCE_BROWSER_DIAGNOSTICS").as_deref() == Ok("1");
    if gpu && diagnostics {
        eprintln!("Radiance: initializing GPU browser compositor.");
    }
    let compositor = match start_compositor(&sink, config.size, gpu) {
        Ok(c) => c,
        Err(e) => {
            let _ = bridge::write_event(&mut output, &HostEvent::RendererFailed);
            return Err(e);
        }
    };
    if let Err(error) = gtk::init() {
        let _ = bridge::write_event(
            &mut output,
            &HostEvent::Failed("Could not open the private browser display.".into()),
        );
        return Err(io::Error::other(error));
    }

    if diagnostics {
        if gpu {
            eprintln!("Radiance: GPU browser compositor initialized.");
        } else {
            eprintln!("Radiance: software browser compositor initialized.");
        }
    }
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
                if bridge::write_socket_event(&mut output, &event).is_err() {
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
