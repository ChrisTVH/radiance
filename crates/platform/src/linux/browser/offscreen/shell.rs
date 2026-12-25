use super::server::State;
use smithay::{
    desktop::{
        PopupKeyboardGrab, PopupKind, PopupPointerGrab, Window, find_popup_root_surface,
        get_popup_toplevel_coords,
    },
    input::pointer::Focus,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::protocol::wl_seat,
    },
    utils::{Rectangle, SERIAL_COUNTER, Serial},
    wayland::shell::xdg::{
        Configure, PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
    },
};
impl State {
    pub(super) fn configure_windows(&self) {
        for (idx, win) in self.windows.iter().enumerate() {
            if let Some(surface) = win.toplevel() {
                surface.with_pending_state(|s| {
                    s.size = Some(self.dims.logical.into());
                    if self.focused && idx + 1 == self.windows.len() {
                        s.states.set(xdg_toplevel::State::Activated);
                    } else {
                        s.states.unset(xdg_toplevel::State::Activated);
                    }
                });
                surface.send_pending_configure();
            }
        }
    }
    fn position_popup(&self, p: &PopupSurface, pos: PositionerState) {
        let offset = get_popup_toplevel_coords(&PopupKind::Xdg(p.clone()));
        let bounds = Rectangle::new((-offset.x, -offset.y).into(), self.dims.logical.into());
        p.with_pending_state(|s| {
            s.geometry = pos.get_unconstrained_geometry(bounds);
            s.positioner = pos;
        });
    }
    pub(super) fn focus_toplevel(&mut self) {
        let target = self
            .windows
            .last()
            .and_then(|w| w.toplevel())
            .map(|s| s.wl_surface().clone())
            .filter(|_| self.focused && self.visible);
        if let Some(k) = self.seat.get_keyboard() {
            k.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }
}
impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.windows.push(Window::new_wayland_window(surface));
        self.configure_windows();
        self.focus_toplevel();
        self.dirty = true;
    }
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.position_popup(&surface, positioner);
        if self
            .popups
            .track_popup(PopupKind::Xdg(surface.clone()))
            .is_ok()
        {
            let _ = surface.send_configure();
        }
    }
    fn grab(&mut self, surface: PopupSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        if !self.focused {
            return;
        }
        if let Ok(grab) = self.popups.grab_popup(root, kind, &self.seat, serial) {
            if let Some(k) = self.seat.get_keyboard() {
                k.set_focus(self, grab.current_grab(), serial);
                k.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
            }
            if let Some(p) = self.seat.get_pointer() {
                p.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
            }
        }
    }
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        self.position_popup(&surface, positioner);
        surface.send_repositioned(token);
        self.dirty = true;
    }
    fn ack_configure(
        &mut self,
        surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        configure: Configure,
    ) {
        if let Configure::Toplevel(configure) = configure {
            self.paint.ack(&surface, configure.serial);
        }
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.paint.destroyed(surface.wl_surface());
        self.windows.retain(|w| w.toplevel() != Some(&surface));
        self.configure_windows();
        self.focus_toplevel();
        self.dirty = true;
    }
    fn popup_destroyed(&mut self, popup: PopupSurface) {
        // The default PopupKeyboardGrab otherwise only restores focus on its
        // next key/set_focus. Complete a dead popup's focus handoff now so a
        // later explicit paste does not become the event that restores focus.
        // An active nested grab ignores a request to focus the toplevel.
        let owned = self.seat.get_keyboard().is_some_and(|keyboard| {
            keyboard.is_grabbed() && keyboard.current_focus().as_ref() == Some(popup.wl_surface())
        });
        self.popups.cleanup();
        if owned {
            self.focus_toplevel();
        }
        self.report_ime(false);
        self.dirty = true;
    }
}
smithay::delegate_xdg_shell!(State);
