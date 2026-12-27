mod summary;
#[cfg(test)]
mod tests;
mod window_lifecycle;
use super::{App, Duration, Engine, Message, Subscription, Task, mpsc};
use crate::runtime::{
    notifications::NotificationKind::{
        self, ActionRequired, Completed, NetworkFailed, Restarted, Started,
    },
    tray::{Event, Tray},
    tray_icons,
};
use iced::{Point, Size, window};
use radiance_desktop::i18n::Language;
use radiance_platform::tray::{MAX_TEXT_BYTES, MAX_TOOLTIP_BYTES, MenuLabels};
use std::time::Instant;

// The login task can run before the panel. Allow multiple watcher probes,
// but never leave the user without a window on desktops with no tray.
const STARTUP_TRAY_TIMEOUT: Duration = Duration::from_secs(5);

const TURN_STEP: Duration = Duration::from_millis(100);

const PRIORITY: [NotificationKind; NotificationKind::ALL.len()] =
    [ActionRequired, NetworkFailed, Restarted, Completed, Started];

#[derive(Default)]
pub(super) struct State {
    backend: Option<Tray>,
    waiting_for_startup_tray: bool,
    window: Option<window::Id>,
    size: Option<Size>,
    position: Option<Point>,
    probes: u8,
    pending: PendingNotices,
    activity: Activity,
    summary: summary::Summary,
}

#[derive(Default)]
struct Activity {
    frame: Option<usize>,
    started: Option<Instant>,
}

impl Activity {
    fn advance(&mut self, active: bool, animate: bool, now: Instant) -> bool {
        let previous = self.frame;
        if !active {
            self.started = None;
            self.frame = None;
        } else if !animate {
            self.started = None;
            self.frame = Some(0);
        } else {
            if self.frame.is_none() {
                self.started = Some(now);
            }
            self.frame = Some(self.started.map_or(0, |start| {
                let frame =
                    now.saturating_duration_since(start).as_millis() / TURN_STEP.as_millis();
                if frame >= tray_icons::TURN_FRAMES as u128 {
                    self.started = None;
                    0
                } else {
                    frame as usize
                }
            }));
        }
        self.frame != previous
    }
}

impl App {
    pub(crate) fn start_session(mut self, login_start: bool) -> (Self, Task<Message>) {
        // Compact only proven retired metadata, independently of window
        // creation and encrypted-vault recovery.
        if self.engine == Engine::Real
            && let Some(profile) = self.profile.clone()
        {
            let _ = std::thread::Builder::new()
                .name("radiance-state-compaction".into())
                .spawn(move || crate::profile::history::compact(&profile));
        }
        // Recover abandoned encrypted mounts without starting WebKit, prompting
        // for the keyring, or blocking the desktop window. Active profile locks
        // are respected; failed normal unmounts are never forced.
        if self.engine == Engine::Real
            && let Some(profile) = &self.profile
        {
            let root = profile.directory().to_owned();
            let _ = std::thread::Builder::new()
                .name("radiance-vault-recovery".into())
                .spawn(move || {
                    #[cfg(all(feature = "browser", target_os = "linux"))]
                    if radiance_platform::browser_storage::recover_stale_native_spools(&root).is_err() {
                        eprintln!("Radiance: a native download vault is still mounted.");
                    }
                    let recovery = crate::profile::browser_recovery::active_root(&root).and_then(|active| {
                        let current = radiance_platform::browser_storage::recover_stale_vaults(&active);
                        if active != root {
                            // A legacy manager may have used generation zero.
                            let legacy = radiance_platform::browser_storage::recover_stale_vaults(&root);
                            current.and(legacy)
                        } else {
                            current
                        }
                    });
                    if recovery.is_err() {
                        eprintln!("Radiance: an encrypted browser vault could not be closed; it will not be reused until normal cleanup succeeds.");
                    }
                });
        }
        let window = self.initial_window(login_start);
        let tray = if self.engine == Engine::Real {
            let (sender, receiver) = mpsc::unbounded();
            let backend = Tray::start(move |event| {
                let _ = sender.unbounded_send(event);
            });
            self.tray.backend = Some(backend);
            self.refresh_tray_icon();
            Task::run(receiver, Message::TrayEvent)
        } else {
            Task::none()
        };
        let presentation = self.load_initial_presentation();
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let native = self.recover_native_history();
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        let native = Task::none();
        (self, Task::batch([window, tray, presentation, native]))
    }

    pub(super) fn tray_subscription(&self) -> Subscription<Message> {
        let windows = window::events().filter_map(|(id, event)| {
            matches!(
                event,
                window::Event::CloseRequested
                    | window::Event::Closed
                    | window::Event::Moved(_)
                    | window::Event::Resized(_)
                    | window::Event::Focused
                    | window::Event::Unfocused
            )
            .then_some(Message::TrayWindow(id, event))
        });
        let probes = if self.tray.probes > 0 {
            iced::time::every(Duration::from_millis(100)).map(|_| Message::TrayProbe)
        } else {
            Subscription::none()
        };
        let quit = iced::event::listen_with(|event, _, _| match event {
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. })
                if key.as_ref() == iced::keyboard::Key::Character("q")
                    && modifiers == iced::keyboard::Modifiers::CTRL =>
            {
                Some(Message::Quit)
            }
            _ => None,
        });
        let startup = if self.tray.waiting_for_startup_tray {
            iced::time::every(STARTUP_TRAY_TIMEOUT).map(|_| Message::TrayStartupTimeout)
        } else {
            Subscription::none()
        };
        let activity = if self.tray.activity.started.is_some() {
            iced::time::every(TURN_STEP).map(|_| Message::TrayFrame)
        } else {
            Subscription::none()
        };
        let summary = if self.tray.backend.is_some() {
            self.tray
                .summary
                .deadline(Instant::now())
                .map_or_else(Subscription::none, |deadline| {
                    use iced::futures::StreamExt;
                    Subscription::run_with(deadline, |at| {
                        super::message::clock_ticks(
                            at.saturating_duration_since(Instant::now())
                                .max(Duration::from_millis(1)),
                        )
                        .take(1)
                        .map(|_| Message::TraySummaryTick)
                    })
                })
        } else {
            Subscription::none()
        };
        Subscription::batch([windows, probes, startup, quit, activity, summary])
    }

    pub(super) fn tray_record(&mut self, kind: NotificationKind, focused: bool) {
        self.tray.summary.record(kind, focused);
    }

    pub(in crate::app) fn invalidate_tray_summary(&mut self) {
        self.tray.summary.invalidate();
    }

    pub(super) fn tray_alert(&mut self, kind: NotificationKind) {
        if self.tray.pending.add(kind) {
            self.refresh_tray_icon();
        }
    }

    pub(super) fn clear_tray_alerts(&mut self) {
        self.tray.summary.acknowledge();
        if self.tray.pending.clear() {
            self.refresh_tray_icon();
        }
    }

    pub(super) fn update_tray_activity(&mut self) {
        if self.tray.backend.is_none() {
            return;
        }
        // The worker registry excludes queued jobs and retry delays. A stop
        // request ceases to count even before the worker acknowledges it.
        let active = !self.shutdown_requested
            && self
                .worker
                .values()
                .any(|stop| !stop.load(std::sync::atomic::Ordering::Relaxed));
        let animate = self.tray_registered();
        let now = Instant::now();
        self.tray.summary.invalidate();
        let icon_changed = self.tray.activity.advance(active, animate, now);
        let summary_changed = self.tray.summary.due(now) && self.refresh_tray_summary(now);
        if icon_changed || summary_changed {
            self.publish_tray_icon();
        }
    }

    fn refresh_tray_summary(&mut self, now: Instant) -> bool {
        let (text, timed) = summary::describe(
            self,
            &self.tray.summary,
            now,
            super::scheduled::now_seconds(),
        );
        self.tray.summary.refresh(text, timed, now)
    }

    pub(super) fn refresh_tray_icon(&mut self) {
        if self.tray.backend.is_some() {
            self.refresh_tray_summary(Instant::now());
            self.publish_tray_icon();
        }
    }

    fn publish_tray_icon(&self) {
        if let Some(backend) = &self.tray.backend {
            let enabled = NotificationKind::ALL.map(|kind| self.notification_enabled(kind));
            let pending = self.tray.pending.urgent(enabled);
            let catalog = self.language.catalog();
            backend.set_icon(
                tray_icons::icons(pending, self.tray.activity.frame),
                bounded_text(&self.tray.summary.text, "Radiance", MAX_TOOLTIP_BYTES),
                MenuLabels {
                    open: bounded_tray_text(
                        catalog.desktop_tray_open.as_ref(),
                        Language::English.catalog().desktop_tray_open.as_ref(),
                    ),
                    quit: bounded_tray_text(
                        catalog.desktop_tray_quit.as_ref(),
                        Language::English.catalog().desktop_tray_quit.as_ref(),
                    ),
                },
                self.tray.pending.count(enabled),
            );
        }
    }
}

/// Native tray registration must remain available even when an editable
/// translation exceeds the D-Bus adapter's label budget.
fn bounded_tray_text(text: &str, fallback: &str) -> String {
    bounded_text(text, fallback, MAX_TEXT_BYTES)
}

fn bounded_text(text: &str, fallback: &str, limit: usize) -> String {
    let text = if text.trim().is_empty() || text.contains('\0') {
        fallback
    } else {
        text
    };
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
#[test]
fn tray_text_keeps_utf8_and_fallback_labels() {
    let long = "字".repeat(MAX_TEXT_BYTES);
    let bounded = bounded_tray_text(&long, "Fallback");
    assert!(bounded.len() <= MAX_TEXT_BYTES);
    assert!(long.starts_with(&bounded));
    assert_eq!(bounded_tray_text("  ", "Fallback"), "Fallback");
    assert_eq!(bounded_tray_text("bad\0text", "Fallback"), "Fallback");
}

#[derive(Default)]
struct PendingNotices([u16; NotificationKind::ALL.len()]);

impl PendingNotices {
    fn add(&mut self, kind: NotificationKind) -> bool {
        let count = &mut self.0[kind.index()];
        if let Some(next) = count.checked_add(1) {
            *count = next;
            true
        } else {
            false
        }
    }

    fn clear(&mut self) -> bool {
        if self.0 == [0; NotificationKind::ALL.len()] {
            return false;
        }
        self.0 = [0; NotificationKind::ALL.len()];
        true
    }

    fn count(&self, enabled: [bool; NotificationKind::ALL.len()]) -> u16 {
        self.0
            .into_iter()
            .zip(enabled)
            .filter_map(|(count, on)| on.then_some(count))
            .fold(0, u16::saturating_add)
    }

    fn urgent(&self, enabled: [bool; NotificationKind::ALL.len()]) -> Option<NotificationKind> {
        PRIORITY.into_iter().find(|kind| {
            let index = kind.index();
            enabled[index] && self.0[index] != 0
        })
    }
}
