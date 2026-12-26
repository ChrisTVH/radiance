//! Logical seats for the isolated native input harness. Not part of browser IPC.
use super::server::State;
use smithay::{
    backend::input::ButtonState,
    desktop::WindowSurfaceType,
    input::pointer::{ButtonEvent, MotionEvent},
    utils::{Logical, Point, SERIAL_COUNTER},
};
use std::sync::mpsc::Sender;

#[derive(Clone)]
pub enum Fixture {
    AddSecondDevice { touch: bool },
    SecondGesture([f32; 2], Sender<bool>),
    PrimaryPointerReleased(Sender<bool>),
}

impl State {
    pub(super) fn fixture_topology(&mut self, input: Fixture) {
        match input {
            Fixture::AddSecondDevice { touch } => {
                let seat = self.test_seat.get_or_insert_with(|| {
                    self.seats
                        .new_wl_seat(&self.handle, "Synthetic second gesture seat")
                });
                if touch {
                    seat.add_touch();
                } else {
                    seat.add_pointer();
                }
            }
            Fixture::SecondGesture([x, y], ack) => {
                use smithay::reexports::wayland_server::Resource;
                let sent = (|| {
                    let seat = self.test_seat.as_ref()?;
                    let pos: Point<f64, Logical> = (f64::from(x), f64::from(y)).into();
                    let (surface, location) = self.windows.iter().rev().find_map(|win| {
                        let off = win.geometry().loc;
                        win.surface_under(pos + off.to_f64(), WindowSurfaceType::ALL)
                            .map(|(s, loc)| (s, (loc - off).to_f64()))
                    })?;
                    let client = surface.client()?;
                    if let Some(touch) = seat.get_touch() {
                        use smithay::input::touch::{DownEvent, UpEvent};
                        // The primary fixture seat never has a touch device.
                        let mut bound = false;
                        self.handle
                            .backend_handle()
                            .with_all_objects_for(client.id(), |id| {
                                bound |= id.interface().name == "wl_touch";
                            })
                            .ok()?;
                        if !bound {
                            return None;
                        }
                        let slot = Some(0).into();
                        touch.down(
                            self,
                            Some((surface, location)),
                            &DownEvent {
                                slot,
                                location: pos,
                                serial: SERIAL_COUNTER.next_serial(),
                                time: self.time(),
                            },
                        );
                        touch.frame(self);
                        touch.up(
                            self,
                            &UpEvent {
                                slot,
                                serial: SERIAL_COUNTER.next_serial(),
                                time: self.time(),
                            },
                        );
                        touch.frame(self);
                        return Some(());
                    }
                    let ptr = seat.get_pointer()?;
                    ptr.client_pointers(&client).next()?;
                    ptr.motion(
                        self,
                        Some((surface, location)),
                        &MotionEvent {
                            location: pos,
                            serial: SERIAL_COUNTER.next_serial(),
                            time: self.time(),
                        },
                    );
                    ptr.frame(self);
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        ptr.button(
                            self,
                            &ButtonEvent {
                                button: 0x110,
                                state,
                                serial: SERIAL_COUNTER.next_serial(),
                                time: self.time(),
                            },
                        );
                        ptr.frame(self);
                    }
                    Some(())
                })()
                .is_some();
                let _ = ack.send(sent);
            }
            Fixture::PrimaryPointerReleased(ack) => {
                use smithay::reexports::wayland_server::Resource;
                if self.seat.get_pointer().is_some() {
                    self.seat.remove_pointer();
                }
                let released = self
                    .windows
                    .iter()
                    .rev()
                    .find_map(|win| {
                        let client = win.toplevel()?.wl_surface().client()?;
                        let mut bound = false;
                        self.handle
                            .backend_handle()
                            .with_all_objects_for(client.id(), |id| {
                                bound |= id.interface().name == "wl_pointer";
                            })
                            .ok()?;
                        Some(!bound)
                    })
                    .unwrap_or(false);
                let _ = ack.send(released);
            }
        }
    }
}
