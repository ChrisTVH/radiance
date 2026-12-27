use super::*;

impl App {
    pub(super) fn download_settings_open(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|editor| editor.page == SettingsPage::DownloadFiles)
    }

    pub(super) fn edit_preferences(&mut self, change: impl Fn(&mut Preferences, Category)) {
        self.edit_preferences_checked(change);
    }

    pub(super) fn edit_preferences_checked(
        &mut self,
        change: impl Fn(&mut Preferences, Category),
    ) -> bool {
        let Some(editor) = self.settings.as_mut().filter(|_| self.picker.is_none()) else {
            return false;
        };
        // Keep invalid intermediate text visible for correction, but never
        // block an independent edit or persist an invalid setting.
        let mut updated = self.preferences.clone();
        change(&mut editor.values, editor.active);
        editor.refresh_validation();
        change(&mut updated, editor.active);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if !self.native_active.is_empty() && (updated.speed_limit_enabled || updated.quota_enabled)
        {
            editor.values = self.preferences.clone();
            editor.refresh_validation();
            return false;
        }
        if !updated.valid() {
            return false;
        }
        if updated != self.preferences
            && self
                .profile
                .as_ref()
                .is_some_and(|profile| updated.save(profile).is_err())
        {
            editor.write_error = true;
            return false;
        }

        if self.preferences.language != updated.language {
            self.language = self.presentation.language(updated.language.as_ref());
        }
        if self.preferences.theme != updated.theme {
            self.appearance.set_resource(
                self.presentation.theme(updated.theme.as_ref()),
                Instant::now(),
            );
        }
        if self.preferences.default != updated.default
            || self
                .preferences
                .rules
                .iter()
                .zip(&updated.rules)
                .any(|(previous, next)| previous.extensions != next.extensions)
        {
            for entry in &mut self.entries {
                entry.category = entry.category_override.unwrap_or_else(|| {
                    updated.classify(
                        entry
                            .path
                            .as_deref()
                            .unwrap_or_else(|| Path::new(&entry.name)),
                    )
                });
            }
        }
        let tray_changed = self.preferences.language != updated.language
            || self.preferences.notifications != updated.notifications
            || self.preferences.notification_started != updated.notification_started;
        self.preferences = updated;
        if editor.values == self.preferences {
            editor.write_error = false;
        }
        self.configure_connection();
        if tray_changed {
            self.refresh_tray_icon();
        }
        true
    }
}
