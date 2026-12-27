//! Optional Linux tray integration. Failure leaves the normal window available.
mod badge;
mod connection;
mod item;
mod menu;

#[cfg(test)]
mod tests;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Available(bool),
    Activate,
    Quit,
    Toggle,
}

pub type Icons = &'static [(i32, &'static [u8])];

/// Maximum UTF-8 byte length accepted for menu labels.
pub const MAX_TEXT_BYTES: usize = 256;
/// Bounded multi-line status projection, independent of menu labels.
pub const MAX_TOOLTIP_BYTES: usize = 2048;

/// The consumer supplies resolved presentation labels; the tray has no locale policy.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MenuLabels {
    pub open: String,
    pub quit: String,
}

impl MenuLabels {
    fn valid(&self) -> bool {
        [&self.open, &self.quit].into_iter().all(|label| {
            !label.is_empty() && label.len() <= MAX_TEXT_BYTES && !label.contains('\0')
        })
    }
}

type Update = (Icons, String, MenuLabels, u16);

pub struct Tray {
    available: Arc<AtomicBool>,
    updates: Option<watch::Sender<Option<Update>>>,
    worker: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn start(callback: impl Fn(Event) + Send + 'static) -> Self {
        // The UI cursor never waits for D-Bus and intermediate updates coalesce.
        let (updates, receiver) = watch::channel(None);
        let available = Arc::new(AtomicBool::new(false));
        let state = Arc::new(State {
            available: Arc::clone(&available),
            callback: Mutex::new(Box::new(callback)),
            display: Mutex::new(Display::default()),
        });
        let worker = thread::Builder::new()
            .name("radiance-tray".into())
            .spawn(move || {
                if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    runtime.block_on(connection::run(Arc::clone(&state), receiver));
                }
                state.set_available(false);
            })
            .ok();
        Self {
            available,
            updates: Some(updates),
            worker,
        }
    }

    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    pub fn set_icon(&self, icons: Icons, tooltip: String, menu: MenuLabels, count: u16) {
        if (1..=4).contains(&icons.len())
            && tooltip.len() <= MAX_TOOLTIP_BYTES
            && !tooltip.contains('\0')
            && menu.valid()
            && icons.iter().all(|&(size, rgba)| {
                (1..=64).contains(&size) && rgba.len() == (size * size * 4) as usize
            })
            && let Some(updates) = &self.updates
        {
            let next = Some((icons, tooltip, menu, count));
            updates.send_if_modified(|current| {
                if *current == next {
                    false
                } else {
                    *current = next;
                    true
                }
            });
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.updates.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Display {
    pixmaps: item::Pixmaps,
    tooltip: String,
    menu: MenuLabels,
    revision: u32,
    count: Option<u16>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            pixmaps: Vec::new(),
            tooltip: String::new(),
            menu: MenuLabels::default(),
            revision: 1,
            count: None,
        }
    }
}

struct State {
    available: Arc<AtomicBool>,
    callback: Mutex<Box<dyn Fn(Event) + Send>>,
    display: Mutex<Display>,
}

impl State {
    fn send(&self, event: Event) {
        (self.callback.lock().unwrap())(event);
    }

    fn set_available(&self, value: bool) {
        if self.available.swap(value, Ordering::AcqRel) != value {
            self.send(Event::Available(value));
        }
    }

    fn toggle_window(&self) {
        if self.available.load(Ordering::Acquire) {
            self.send(Event::Toggle);
        }
    }

    fn menu_event(&self, id: i32, event: &str) {
        if event == "clicked" && self.available.load(Ordering::Acquire) {
            match id {
                1 => self.send(Event::Activate),
                2 => self.send(Event::Quit),
                _ => {}
            }
        }
    }
}
