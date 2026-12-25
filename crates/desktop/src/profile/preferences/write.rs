//! Serialize preferences and publish the record durably in the private profile.

use crate::{app::schedule_time::ClockFormat, profile::proxy::ProxySettings};
use radiance_browser::ShortcutAction;
use radiance_desktop::{i18n::ByteUnits, resume::Profile};
use radiance_platform::fs as native_fs;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use super::{
    BrowserMemoryMode, DEFAULT_MAX_ACTIVE_DOWNLOADS, DEFAULT_MAX_ACTIVE_PER_HOST, FILE_NAME,
    Preferences, model::DEFAULT_MAX_ACTIVE_QUEUED,
};

static SERIAL: AtomicU64 = AtomicU64::new(0);

impl Preferences {
    pub fn save(&self, profile: &Profile) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid preferences",
            ));
        }
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = profile
            .directory()
            .join(format!(".categories-{}-{serial}", std::process::id()));
        let mut temp = native_fs::create_new_private(&path)?;
        let result = (|| {
            // Keep the older record layouts when the new setting is at its default.
            let version = if self.storage_mode == radiance_storage::StorageMode::Parts {
                23
            } else if !self.browser_gpu {
                22
            } else if !self.browser_shortcuts.is_default() {
                21
            } else if self.theme.as_ref().is_none_or(|id| !id.is_builtin())
                || self.language.as_ref().is_some_and(|id| !id.is_builtin())
            {
                20
            } else if !self.browser_memory_saver
                || self.browser_memory_mode != BrowserMemoryMode::Balanced
            {
                19
            } else if !self.browser_enabled {
                18
            } else if matches!(
                self.proxy,
                ProxySettings::Manual(_) | ProxySettings::Advanced(_) | ProxySettings::Pac(_)
            ) {
                17
            } else if self.proxy != ProxySettings::Direct {
                16
            } else if self.max_active_queued != DEFAULT_MAX_ACTIVE_QUEUED {
                15
            } else if self.max_active_downloads != DEFAULT_MAX_ACTIVE_DOWNLOADS
                || self.max_active_per_host != DEFAULT_MAX_ACTIVE_PER_HOST
            {
                14
            } else {
                match (self.notification_started, self.clock_format) {
                    (false, _) => 13,
                    (true, ClockFormat::System) => 11,
                    (true, _) => 12,
                }
            };
            writeln!(temp, "{version}")?;
            if version >= 18 {
                writeln!(temp, "{}", u8::from(self.browser_enabled))?;
            }
            if version >= 19 {
                writeln!(
                    temp,
                    "{}\n{}",
                    u8::from(self.browser_memory_saver),
                    self.browser_memory_mode.id(),
                )?;
            }
            if version >= 21 {
                let bindings =
                    ShortcutAction::ALL.map(|action| self.browser_shortcuts.binding(action));
                writeln!(temp, "{}", bindings.join("|"))?;
            }
            if version >= 22 {
                writeln!(temp, "{}", u8::from(self.browser_gpu))?;
            }
            if version >= 23 {
                let storage_mode = match self.storage_mode {
                    radiance_storage::StorageMode::Continuous => "continuous",
                    radiance_storage::StorageMode::Parts => "parts",
                };
                writeln!(temp, "{storage_mode}")?;
            }
            writeln!(
                temp,
                "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
                self.theme.as_ref().map_or("system", |id| id.as_str()),
                self.language.as_ref().map_or("system", |id| id.as_str()),
                self.max_connections,
                match self.units {
                    ByteUnits::Iec => "iec",
                    ByteUnits::Si => "si",
                },
                self.graphics.id(),
                self.user_agent,
                u8::from(self.clipboard_autofill),
                self.default.index(),
                u8::from(self.remember),
                self.last_folder
            )?;
            for rule in &self.rules {
                writeln!(temp, "{}\n{}\n{}", rule.name, rule.extensions, rule.folder)?;
            }
            writeln!(
                temp,
                "{}\n{}\n{}\n{}\n{}\n{}",
                u8::from(self.speed_limit_enabled),
                self.speed_limit_kbps,
                u8::from(self.quota_enabled),
                self.quota_mb,
                self.quota_hours,
                u8::from(self.quota_warn),
            )?;
            for enabled in self.notifications {
                writeln!(temp, "{}", u8::from(enabled))?;
            }
            writeln!(temp, "{}", u8::from(self.minimize_to_tray))?;
            writeln!(temp, "{}", self.text_size.id())?;
            writeln!(
                temp,
                "{}\n{}\n{}\n{}",
                self.history_layout.columns,
                self.history_layout.actions,
                self.partial_directory
                    .as_deref()
                    .and_then(Path::to_str)
                    .unwrap_or(""),
                u8::from(self.preserve_remote_modified)
            )?;
            if version >= 12 {
                writeln!(temp, "{}", self.clock_format.id())?;
            }
            if version >= 13 {
                writeln!(temp, "{}", u8::from(self.notification_started))?;
            }
            if version >= 14 {
                writeln!(
                    temp,
                    "{}\n{}",
                    self.max_active_downloads, self.max_active_per_host
                )?;
            }
            if version >= 15 {
                writeln!(temp, "{}", self.max_active_queued)?;
            }
            if version >= 16 {
                match &self.proxy {
                    ProxySettings::Direct => writeln!(temp, "direct")?,
                    ProxySettings::System => writeln!(temp, "system")?,
                    ProxySettings::Manual(manual) => writeln!(
                        temp,
                        "manual\n{}\n{}\n{}\n{}",
                        manual.endpoint,
                        u8::from(manual.http),
                        u8::from(manual.https),
                        u8::from(manual.requires_auth),
                    )?,
                    ProxySettings::Advanced(advanced) => {
                        writeln!(temp, "advanced")?;
                        for route in [&advanced.http, &advanced.https] {
                            if let Some(route) = route {
                                let mode = if route.requires_auth {
                                    "authenticated"
                                } else {
                                    "anonymous"
                                };
                                writeln!(temp, "{mode}\n{}", route.endpoint)?;
                            } else {
                                writeln!(temp, "off")?;
                            }
                        }
                    }
                    ProxySettings::Pac(url) => writeln!(temp, "pac\n{url}")?,
                    ProxySettings::Unavailable => writeln!(temp, "unavailable")?,
                }
            }
            temp.sync_all()?;
            fs::rename(&path, profile.directory().join(FILE_NAME))?;
            native_fs::sync_directory(profile.directory())
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }
}
