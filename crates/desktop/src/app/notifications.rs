use super::{
    App, AttemptId, Diagnostic, DownloadId, Engine, Entry, Failure, Language, Message,
    SettingsPage, Task,
};
#[cfg(not(test))]
use crate::profile::notification_sounds::NotificationSounds;
use crate::runtime::notifications::{self, NotificationKind, PreviewResult};
#[cfg(not(test))]
use radiance_desktop::resume::Profile;
use radiance_platform::notifications::Delivery;
#[cfg(not(test))]
use std::sync::Arc;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};

struct Dispatch {
    generation: u64,
    kind: NotificationKind,
    title: &'static str,
    body: &'static str,
    #[cfg(not(test))]
    sounds: NotificationSounds,
    #[cfg(not(test))]
    profile: Option<Profile>,
}

const BACKGROUND_QUEUE: usize = 16;

fn dispatch_current(
    notices: mpsc::Receiver<Dispatch>,
    generation: &AtomicU64,
    mut send: impl FnMut(Dispatch),
) {
    while let Ok(notice) = notices.recv() {
        if notice.generation == generation.load(Ordering::Acquire) {
            send(notice);
        }
    }
}

pub(super) struct State {
    focused: bool,
    #[cfg(not(test))]
    generation: Arc<AtomicU64>,
    #[cfg(not(test))]
    worker: Option<mpsc::SyncSender<Dispatch>>,
    test_serial: u64,
    test_pending: Option<u64>,
    last_restart: std::collections::HashMap<DownloadId, AttemptId>,
    #[cfg(test)]
    pub(super) observed: Vec<NotificationKind>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            // Neither startup nor a restored history row is a background event.
            focused: true,
            #[cfg(not(test))]
            generation: Arc::new(AtomicU64::new(0)),
            #[cfg(not(test))]
            worker: None,
            test_serial: 0,
            test_pending: None,
            last_restart: Default::default(),
            #[cfg(test)]
            observed: Vec::new(),
        }
    }
}

pub(super) fn network_failure(entry: &Entry) -> bool {
    matches!(entry.transfer.state(), super::State::Failed(reason)
        if transport_failure(reason, entry.telemetry.diagnostic))
}

pub(super) fn transport_failure(reason: Failure, diagnostic: Option<Diagnostic>) -> bool {
    reason == Failure::TransientNetwork
        && matches!(
            diagnostic,
            Some(Diagnostic::Timeout | Diagnostic::ConnectionInterrupted)
        )
}

impl App {
    pub(super) fn notification_focus(&mut self, focused: bool) {
        if self.notifications.focused != focused {
            self.notifications.focused = focused;
            #[cfg(not(test))]
            self.notifications
                .generation
                .fetch_add(1, Ordering::Release);
        }
        if focused {
            self.clear_tray_alerts();
        }
    }

    pub(super) fn notify_restart(&mut self, id: DownloadId, attempt: AttemptId) {
        if self.notifications.last_restart.insert(id, attempt) != Some(attempt) {
            self.notify_background(NotificationKind::Restarted);
        }
    }

    pub(super) fn notification_enabled(&self, kind: NotificationKind) -> bool {
        if kind == NotificationKind::Started {
            self.preferences.notification_started
        } else {
            self.preferences.notifications[kind.index()]
        }
    }

    pub(super) fn notify_background(&mut self, kind: NotificationKind) {
        if self.engine != Engine::Real
            || self.notifications.focused
            || !self.notification_enabled(kind)
        {
            return;
        }
        self.tray_alert(kind);
        #[cfg(test)]
        self.notifications.observed.push(kind);
        #[cfg(not(test))]
        self.dispatch_background(kind);
    }

    #[cfg(not(test))]
    fn dispatch_background(&mut self, kind: NotificationKind) {
        let state = &mut self.notifications;
        if state.worker.is_none() {
            // Bursts still update the tray count, but cannot spawn unbounded
            // senders or queue arbitrarily old desktop popups.
            let (send, recv) = mpsc::sync_channel::<Dispatch>(BACKGROUND_QUEUE);
            let generation = Arc::clone(&state.generation);
            if std::thread::Builder::new()
                .name("radiance-notifications".into())
                .spawn(move || {
                    dispatch_current(recv, &generation, |notice| {
                        notifications::send(
                            Some(notice.kind),
                            notice.title,
                            notice.body,
                            &notice.sounds,
                            notice.profile.as_ref(),
                        );
                    });
                })
                .is_ok()
            {
                state.worker = Some(send);
            }
        }
        if let Some(worker) = &state.worker {
            let (title, body) = message(kind, self.language);
            let _ = worker.try_send(Dispatch {
                generation: state.generation.load(Ordering::Relaxed),
                kind,
                title,
                body,
                sounds: self.notification_sounds.clone(),
                profile: self.profile.clone(),
            });
        }
    }

    pub(super) fn test_notification(&mut self, kind: Option<NotificationKind>) -> Task<Message> {
        let Some(editor) = self
            .settings
            .as_mut()
            .filter(|editor| editor.page == SettingsPage::Notifications)
        else {
            return Task::none();
        };
        if self.picker.is_some()
            || self.notifications.test_pending.is_some()
            || kind.is_some_and(|kind| {
                !editor.notification_sounds_available
                    || editor.notification_sound_busy
                    || !editor.sound_editor.is_expanded(kind)
                    || editor.notification_sounds.get(kind.index())
                        == crate::profile::notification_sounds::Choice::Silent
            })
        {
            return Task::none();
        }
        editor.notification_test_feedback = None;
        self.notifications.test_serial = self.notifications.test_serial.wrapping_add(1);
        let serial = self.notifications.test_serial;
        self.notifications.test_pending = Some(serial);
        let (title, body) = test_message(self.language);
        let sounds = self.notification_sounds.clone();
        let profile = self.profile.clone();
        let (sender, receiver) = iced::futures::channel::oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("radiance-notification-test".into())
            .spawn(move || {
                let _ = sender.send(notifications::preview(
                    kind,
                    title,
                    body,
                    &sounds,
                    profile.as_ref(),
                ));
            });
        Task::perform(receiver, move |sent| {
            Message::TestNotificationFinished(
                serial,
                sent.unwrap_or(PreviewResult::Delivery(Delivery::Unconfirmed)),
            )
        })
    }

    pub(super) fn finish_notification_test(&mut self, serial: u64, result: PreviewResult) {
        if self.notifications.test_pending == Some(serial) {
            self.notifications.test_pending = None;
            if let Some(editor) = &mut self.settings {
                editor.notification_test_feedback =
                    (result != PreviewResult::Delivery(Delivery::Accepted)).then_some(result);
            }
        }
    }

    pub(super) fn reset_notification_test(&mut self) {
        self.notifications.test_pending = None;
    }
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn message(kind: NotificationKind, language: Language) -> (&'static str, &'static str) {
    use NotificationKind::*;
    match (language, kind) {
        (_, Started) => {
            let catalog = language.catalog();
            (
                catalog.notification_started_title,
                catalog.notification_started_body,
            )
        }
        (Language::Spanish, Completed) => (
            "Descarga completa",
            "El archivo está listo en la ubicación que elegiste.",
        ),
        (Language::Spanish, NetworkFailed) => (
            "Descarga fallida",
            "No se pudo recuperar la conexión. Puedes reintentar en Radiance.",
        ),
        (Language::Spanish, Restarted) => (
            "Descarga reiniciada",
            "No se pudo reanudar. La descarga ha empezado desde cero.",
        ),
        (Language::Spanish, ActionRequired) => (
            "Requiere intervención",
            "Abre Radiance para agregar un enlace nuevo.",
        ),
        (Language::English, Completed) => (
            "Download complete",
            "Your file is ready in the location you selected.",
        ),
        (Language::English, NetworkFailed) => (
            "Download failed",
            "The connection could not be restored. You can retry in Radiance.",
        ),
        (Language::English, Restarted) => (
            "Download restarted",
            "The download could not be resumed and has restarted from the beginning.",
        ),
        (Language::English, ActionRequired) => (
            "Action required",
            "Open Radiance to enter a new download link.",
        ),
    }
}

fn test_message(language: Language) -> (&'static str, &'static str) {
    match language {
        Language::Spanish => (
            "Notificación de prueba",
            "Así se verán los avisos de Radiance.",
        ),
        Language::English => (
            "Test notification",
            "This is how Radiance notifications will appear.",
        ),
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    #[test]
    fn background_dispatch_is_bounded_and_discards_old_focus_generations() {
        let (send, recv) = mpsc::sync_channel(BACKGROUND_QUEUE);
        let notice = |generation| Dispatch {
            generation,
            kind: NotificationKind::Completed,
            title: "test title",
            body: "test body",
        };
        for _ in 1..BACKGROUND_QUEUE {
            assert!(send.try_send(notice(1)).is_ok());
        }
        assert!(send.try_send(notice(3)).is_ok());
        assert!(matches!(
            send.try_send(notice(3)),
            Err(mpsc::TrySendError::Full(_))
        ));
        drop(send);
        let mut seen = Vec::new();
        dispatch_current(recv, &AtomicU64::new(3), |item| {
            seen.push((item.kind, item.title, item.body));
        });
        assert_eq!(
            seen,
            vec![(NotificationKind::Completed, "test title", "test body")]
        );
    }
}
