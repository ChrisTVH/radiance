//! Apply notification sound settings and coordinate private-profile imports.

use super::{App, Engine, Message, SettingsPage, Task};
use crate::{
    profile::notification_sounds::{Choice, NotificationSounds},
    runtime::notifications::NotificationKind,
    ui::{
        dialogs::settings::{SOUND_CHOICES, SOUND_EDITOR, reveal_form},
        picker::Purpose,
    },
};
use iced::futures::channel::oneshot;
use std::{path::PathBuf, thread};

#[derive(Default)]
pub(super) struct ImportState {
    serial: u64,
    pending: Option<u64>,
}

impl ImportState {
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
}

impl App {
    fn sound_settings_ready(&self) -> bool {
        self.engine == Engine::Real
            && self.profile.is_some()
            && self.picker.is_none()
            && !self.sound_import.is_pending()
            && self
                .settings
                .as_ref()
                .is_some_and(|editor| editor.page == SettingsPage::Notifications)
    }

    pub(super) fn toggle_notification_sound_editor(
        &mut self,
        kind: NotificationKind,
    ) -> Task<Message> {
        if !self.sound_settings_ready() {
            return Task::none();
        }
        let Some(editor) = &mut self.settings else {
            return Task::none();
        };
        if editor.sound_editor.toggle(kind) {
            reveal_form(SOUND_EDITOR)
        } else {
            Task::none()
        }
    }

    pub(super) fn toggle_notification_sound_choices(
        &mut self,
        kind: NotificationKind,
    ) -> Task<Message> {
        if !self.sound_settings_ready() {
            return Task::none();
        }
        let Some(editor) = &mut self.settings else {
            return Task::none();
        };
        if editor.sound_editor.toggle_choices(kind) {
            reveal_form(SOUND_CHOICES)
        } else {
            Task::none()
        }
    }

    pub(super) fn browse_notification_sound(&mut self, kind: NotificationKind) -> Task<Message> {
        if self.sound_settings_ready()
            && self
                .settings
                .as_ref()
                .is_some_and(|editor| editor.sound_editor.choices_visible(kind))
        {
            self.open_picker(Purpose::NotificationSound(kind))
        } else {
            Task::none()
        }
    }

    pub(super) fn set_notification_sound(&mut self, kind: NotificationKind, choice: Choice) {
        if !self.sound_settings_ready()
            || matches!(choice, Choice::Bundled(sound) if kind.bundled_bytes(sound).is_none())
            || (choice == Choice::Custom
                && self.notification_sounds.custom_name(kind.index()).is_none())
        {
            return;
        }
        if !self
            .settings
            .as_mut()
            .is_some_and(|editor| editor.sound_editor.close_choices(kind))
        {
            return;
        }
        if self.notification_sounds.get(kind.index()) == choice {
            return;
        }
        let Some(profile) = self.profile.as_ref() else {
            return;
        };
        let mut updated = self.notification_sounds.clone();
        updated.set(kind.index(), choice);
        let failed = updated.save(profile).is_err();
        if failed {
            self.notification_sounds = NotificationSounds::load(profile);
        } else {
            self.notification_sounds = updated;
        }
        if let Some(editor) = self.settings.as_mut() {
            editor.notification_sounds = self.notification_sounds.clone();
            editor.notification_sound_failed = failed;
        }
    }

    pub(super) fn apply_notification_sound_file(
        &mut self,
        kind: NotificationKind,
        path: PathBuf,
    ) -> Task<Message> {
        if !self.sound_settings_ready()
            || !self
                .settings
                .as_ref()
                .is_some_and(|editor| editor.sound_editor.choices_visible(kind))
        {
            return Task::none();
        }
        let Some(profile) = self.profile.clone() else {
            return Task::none();
        };
        self.sound_import.serial = self.sound_import.serial.wrapping_add(1);
        let serial = self.sound_import.serial;
        self.sound_import.pending = Some(serial);
        if let Some(editor) = self.settings.as_mut() {
            editor.notification_sound_busy = true;
            editor.notification_sound_failed = false;
        }
        let mut updated = self.notification_sounds.clone();
        let (sender, receiver) = oneshot::channel();
        let _ = thread::Builder::new()
            .name("radiance-sound-import".into())
            .spawn(move || {
                let imported = updated
                    .select_custom(&profile, kind.index(), &path)
                    .ok()
                    .map(|()| updated);
                let _ = sender.send(imported);
            });
        Task::perform(receiver, move |result| {
            Message::NotificationSoundImported(serial, result.ok().flatten().map(Box::new))
        })
    }

    pub(super) fn finish_notification_sound_import(
        &mut self,
        serial: u64,
        imported: Option<Box<NotificationSounds>>,
    ) {
        if self.sound_import.pending != Some(serial) {
            return;
        }
        self.sound_import.pending = None;
        let failed = imported.is_none();
        if let Some(settings) = imported {
            self.notification_sounds = *settings;
        } else if let Some(profile) = self.profile.as_ref() {
            self.notification_sounds = NotificationSounds::load(profile);
        }
        if let Some(editor) = self.settings.as_mut() {
            editor.notification_sounds = self.notification_sounds.clone();
            editor.notification_sound_busy = false;
            editor.notification_sound_failed = failed;
        }
    }
}
