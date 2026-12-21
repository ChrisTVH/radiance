//! Optional Linux tray integration. Failure leaves the normal window available.
#[cfg(target_os = "linux")]
mod dbus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum Event {
    Available(bool),
    Activate,
    Quit,
    Toggle,
}

type Icons = &'static [(i32, &'static [u8])];

#[cfg(target_os = "linux")]
pub(crate) use dbus::Tray;

#[cfg(not(target_os = "linux"))]
pub(crate) struct Tray;

#[cfg(not(target_os = "linux"))]
impl Tray {
    pub(crate) fn start(_: impl Fn(Event) + Send + 'static) -> Self {
        Self
    }

    pub(crate) fn is_available(&self) -> bool {
        false
    }

    pub(crate) fn set_icon(&self, _: Icons, _: &'static str, _: bool, _: u16) {}
}
