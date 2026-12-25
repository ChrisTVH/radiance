use super::{
    Command, Event, Queue,
    paint_barrier::PaintBarrier,
    render::{BackendKind, Canvas, Dimensions, FrameCredits},
    selection::Clipboard,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::{
    backend::renderer::{pixman::PixmanRenderer, utils::on_commit_buffer_handler},
    desktop::{PopupManager, Window},
    input::{Seat, SeatState},
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::pixman::Image,
    reexports::wayland_server::{
        Client, Display, DisplayHandle, ListeningSocket,
        backend::{ClientData, ClientId, DisconnectReason},
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    utils::{Clock, Monotonic, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        cursor_shape::CursorShapeManagerState,
        fractional_scale::{
            FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale,
        },
        selection::data_device::DataDeviceState,
        shell::xdg::XdgShellState,
        shm::{ShmHandler, ShmState},
        viewporter::ViewporterState,
    },
};
use std::{
    cell::RefCell,
    collections::HashSet,
    io::{self, Read},
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[cfg(feature = "offscreen-gpu")]
use {super::gpu::GpuState, std::rc::Rc};

#[derive(Default)]
struct ClientState(CompositorClientState);
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}
pub(super) struct State {
    pub(super) compositor: CompositorState,
    pub(super) xdg: XdgShellState,
    shm: ShmState,
    #[cfg(feature = "offscreen-gpu")]
    pub(super) gpu: GpuState,
    pub(super) seats: SeatState<Self>,
    pub(super) seat: Seat<Self>,
    #[cfg(feature = "input-fixture")]
    pub(super) test_seat: Option<Seat<Self>>,
    pub(super) output: Output,
    pub(super) data: DataDeviceState,
    pub(super) clipboard: Clipboard,
    pub(super) lazy_selection: super::selection::LazySelection,
    pub(super) primary_selection:
        smithay::wayland::selection::primary_selection::PrimarySelectionState,
    pub(super) ime: super::ime::TextInput,
    pub(super) handle: DisplayHandle,
    pub(super) callback: Box<dyn Fn(Event) + Send>,
    pub(super) windows: Vec<Window>,
    pub(super) popups: PopupManager,
    pub(super) dims: Dimensions,
    pub(super) visible: bool,
    pub(super) focused: bool,
    pub(super) dirty: bool,
    pub(super) frames: RefCell<FrameCredits>,
    pub(super) paint: PaintBarrier<WlSurface>,
    pub(super) pointer: Option<[f32; 2]>,
    pub(super) buttons: HashSet<u32>,
    pub(super) keymap: Option<String>,
    pub(super) raw_mode: bool,
    pub(super) raw_keyboard_state: Option<super::RawKeyboardState>,
    pub(super) raw_token: Option<u64>,
    pub(super) raw_sequence: u64,
    pub(super) clock: Clock<Monotonic>,
}
pub(super) struct Server {
    display: Display<State>,
    listener: ListeningSocket,
    state: State,
    canvas: Backend,
}
enum Backend {
    Software(Box<Canvas<PixmanRenderer, Image<'static, 'static>>>),
    #[cfg(feature = "offscreen-gpu")]
    Gpu(Rc<RefCell<super::gpu::GpuCanvas>>),
}
impl Backend {
    fn invalidate(&mut self, state: &State) {
        match self {
            Self::Software(canvas) => canvas.invalidate(state),
            #[cfg(feature = "offscreen-gpu")]
            Self::Gpu(canvas) => canvas.borrow_mut().invalidate(state),
        }
    }
    fn draw(&mut self, state: &State) -> io::Result<()> {
        match self {
            Self::Software(canvas) => canvas.draw(state),
            #[cfg(feature = "offscreen-gpu")]
            Self::Gpu(canvas) => canvas.borrow_mut().draw(state),
        }
    }
}
// The private pane has no physical monitor. Advertise finite dimensions
// corresponding to CSS's logical 96 DPI, not the user's actual hardware.
fn virtual_monitor_mm(dims: Dimensions) -> (i32, i32) {
    let mm = |pixels: i32| ((f64::from(pixels) * 25.4 / 96.).round() as i32).max(1);
    (mm(dims.logical.0), mm(dims.logical.1))
}

impl Server {
    pub(super) fn new(
        path: &Path,
        size: [u32; 2],
        callback: Box<dyn Fn(Event) + Send>,
        backend: BackendKind,
    ) -> io::Result<Self> {
        let listener = super::socket::bind(path)?;
        let display = Display::new().map_err(io::Error::other)?;
        let handle = display.handle();
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(&handle, "Radiance browser");
        seat.add_keyboard(Default::default(), 400, 25)
            .map_err(io::Error::other)?;
        seat.add_pointer();
        let dims = Dimensions::new(size, 1.);
        let output = Output::new(
            "browser".into(),
            PhysicalProperties {
                size: virtual_monitor_mm(dims).into(),
                subpixel: Subpixel::Unknown,
                make: "Radiance".into(),
                model: "Browser pane".into(),
            },
        );
        output.create_global::<State>(&handle);
        super::ime::init(&handle);
        CursorShapeManagerState::new::<State>(&handle);
        ViewporterState::new::<State>(&handle);
        FractionalScaleManagerState::new::<State>(&handle);
        let state = State {
            compositor: CompositorState::new::<State>(&handle),
            xdg: XdgShellState::new::<State>(&handle),
            shm: ShmState::new::<State>(&handle, vec![]),
            #[cfg(feature = "offscreen-gpu")]
            gpu: GpuState::default(),
            data: DataDeviceState::new::<State>(&handle),
            seats,
            seat,
            #[cfg(feature = "input-fixture")]
            test_seat: None,
            output,
            clipboard: Clipboard::default(),
            lazy_selection: Default::default(),
            primary_selection:
                smithay::wayland::selection::primary_selection::PrimarySelectionState::new::<State>(
                    &handle,
                ),
            ime: Default::default(),
            handle,
            callback,
            windows: vec![],
            popups: PopupManager::default(),
            dims,
            visible: true,
            focused: false,
            dirty: false,
            frames: RefCell::default(),
            paint: PaintBarrier::default(),
            pointer: None,
            buttons: HashSet::new(),
            keymap: None,
            raw_mode: false,
            raw_keyboard_state: None,
            raw_token: None,
            raw_sequence: 0,
            clock: Clock::new(),
        };
        state.update_output();
        #[cfg(feature = "offscreen-gpu")]
        let mut state = state;
        let canvas = match backend {
            BackendKind::Software => Backend::Software(Box::new(Canvas::new(
                PixmanRenderer::new().map_err(io::Error::other)?,
                &state,
            )?)),
            #[cfg(feature = "offscreen-gpu")]
            BackendKind::Gpu => Backend::Gpu(GpuState::initialize(&mut state)?),
        };
        Ok(Self {
            display,
            listener,
            state,
            canvas,
        })
    }
    pub(super) fn fail(&self, err: io::Error) {
        (self.state.callback)(Event::Failed(err.to_string()));
    }
    pub(super) fn run(&mut self, mut wake: UnixStream, queue: &Mutex<Queue>) -> io::Result<()> {
        let mut frame_at = Instant::now();
        loop {
            let commands = {
                let mut q = queue.lock().expect("display commands");
                if q.stopped {
                    return Ok(());
                }
                if q.overflow {
                    return Err(io::Error::other("offscreen input backlog exceeded"));
                }
                q.take()
            };
            for command in commands {
                match command {
                    Command::Resize(size, scale) => {
                        let dims = Dimensions::new(size, scale);
                        if dims != self.state.dims {
                            self.state.dims = dims;
                            self.state.update_output();
                            self.canvas.invalidate(&self.state);
                            self.state.configure_windows();
                            self.state.dirty = true;
                        }
                    }
                    Command::Visible(visible) => {
                        if visible != self.state.visible {
                            self.state.visible = visible;
                            self.state.paint.visibility(visible, Instant::now());
                            if !visible {
                                self.state.focus(false);
                            } else {
                                self.canvas.invalidate(&self.state);
                            }
                            self.state.dirty = true;
                        }
                    }
                    Command::FrameGeneration(generation) => {
                        if self.state.frames.get_mut().advance(generation) {
                            self.state.paint.cancel();
                            self.canvas.invalidate(&self.state);
                            self.state.dirty = true;
                        }
                    }
                    Command::FramePaintGeneration(generation) => {
                        if self.state.frames.get_mut().advance(generation) {
                            self.state
                                .paint
                                .start(generation, self.state.visible, Instant::now());
                            self.canvas.invalidate(&self.state);
                            self.state.dirty = true;
                        }
                    }
                    Command::FramePainted(generation) => {
                        self.state.paint.painted(generation);
                    }
                    Command::FrameRelease { generation, seq } => {
                        if self.state.frames.get_mut().release(generation, seq) {
                            self.state.dirty = true;
                        }
                    }
                    Command::Input(i) => self.state.input(i),
                }
            }
            for _ in 0..16 {
                let Some(stream) = self.listener.accept()? else {
                    break;
                };
                if !super::socket::private_peer(&stream) {
                    continue;
                }
                self.display
                    .handle()
                    .insert_client(stream, Arc::new(ClientState::default()))?;
            }
            self.display.dispatch_clients(&mut self.state)?;
            if self.state.visible
                && self.state.paint.needs_root()
                && let Some(top) = self.state.windows.first().and_then(Window::toplevel)
            {
                // GTK's earlier paint commit is on the same client socket
                // as this configure's later ACK. Do not wait synchronously.
                let root = top.wl_surface().clone();
                let serial = top.send_configure();
                self.state.paint.fence(root, serial);
            }
            if self.state.paint.expired(Instant::now()) {
                return Err(io::Error::other("native paint fence timed out"));
            }
            self.state.drive_clipboard();
            self.state.drive_lazy_selection();
            self.state.report_ime(false);
            self.state.popups.cleanup();
            let now = Instant::now();
            if self.state.visible && self.state.dirty && now >= frame_at {
                self.state.dirty = false;
                self.canvas.draw(&self.state)?;
                // Measure the refresh interval from the start of this frame,
                // not its completion. There is no backlog of missed deadlines.
                frame_at = now + Duration::from_nanos(1_000_000_000 / 60);
            }
            self.display.flush_clients()?;
            let deadline = self
                .state
                .clipboard
                .deadline()
                .into_iter()
                .chain(self.state.lazy_selection.deadline())
                .chain((self.state.visible && self.state.dirty).then_some(frame_at))
                .chain(self.state.paint.deadline())
                .min();
            let timeout = deadline.map(|t| {
                let d = t.saturating_duration_since(Instant::now());
                Timespec {
                    tv_sec: d.as_secs() as _,
                    tv_nsec: d.subsec_nanos() as _,
                }
            });
            {
                let mut fds = vec![
                    PollFd::new(&wake, PollFlags::IN),
                    PollFd::new(&self.listener, PollFlags::IN),
                    PollFd::new(&self.display, PollFlags::IN),
                ];
                fds.extend(self.state.clipboard.pollfds());
                fds.extend(self.state.lazy_selection.pollfds());
                if let Err(e) = poll(&mut fds, timeout.as_ref())
                    && e != rustix::io::Errno::INTR
                {
                    return Err(e.into());
                }
            }
            let mut buffer = [0; 512];
            loop {
                match wake.read(&mut buffer) {
                    Ok(0) => return Ok(()),
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        }
    }
}
impl State {
    fn update_output(&self) {
        let mode = Mode {
            size: self.dims.physical.into(),
            refresh: 60000,
        };
        let old = self.output.current_mode();
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(Scale::Fractional(self.dims.scale)),
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        if let Some(old) = old
            && old != mode
        {
            self.output.delete_mode(old);
        }
        for win in &self.windows {
            win.with_surfaces(|_, states| {
                with_fractional_scale(states, |f| f.set_preferred_scale(self.dims.scale))
            });
        }
    }
}
impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &wl_buffer::WlBuffer) {}
}
impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("private display client")
            .0
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.output.enter(surface);
        self.popups.commit(surface);
        // Observe mapped/unmapped popup scope synchronously, even if another
        // request removes it in this same Wayland dispatch batch.
        if smithay::wayland::compositor::get_role(surface)
            == Some(smithay::wayland::shell::xdg::XDG_POPUP_ROLE)
        {
            self.report_ime(false);
        }
        self.paint.commit(surface);
        for window in &self.windows {
            window.on_commit();
        }
        self.dirty = true;
    }
}
impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
impl FractionalScaleHandler for State {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        smithay::wayland::compositor::with_states(&surface, |s| {
            with_fractional_scale(s, |f| f.set_preferred_scale(self.dims.scale))
        });
    }
}
impl smithay::wayland::output::OutputHandler for State {}
impl smithay::wayland::tablet_manager::TabletSeatHandler for State {}
smithay::delegate_output!(State);
smithay::delegate_compositor!(State);
smithay::delegate_shm!(State);
smithay::delegate_viewporter!(State);
smithay::delegate_fractional_scale!(State);
smithay::delegate_cursor_shape!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_monitor_physical_size_is_finite_and_positive() {
        assert_eq!(virtual_monitor_mm(Dimensions::new([0, 0], 1.)), (1, 1));
        assert_eq!(
            virtual_monitor_mm(Dimensions::new([960, 480], 1.)),
            (254, 127)
        );
        assert_eq!(
            virtual_monitor_mm(Dimensions::new([u32::MAX, u32::MAX], 1.)),
            (2167, 2167)
        );
        assert_eq!(
            virtual_monitor_mm(Dimensions::new([960, 480], 1.5)),
            (254, 127)
        );
    }
}
