//! Discover user presentation resources outside the executable, without a watcher.
use super::{App, Message};
use crate::runtime::worker::Engine;
use iced::{Task, futures::channel::oneshot};
use radiance_desktop::{
    i18n::{Language, LanguageId, LocaleResource, MAX_LOCALE_BYTES},
    theme::{Appearance, MAX_THEME_BYTES, ThemeId, ThemeResource},
};
use radiance_platform::{
    appearance::{SystemColorScheme, system_color_scheme},
    dirs, fs as native_fs,
};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Instant,
};

const MAX_RESOURCE_FILES: usize = 128;

enum Discovery {
    Startup {
        language: Option<LanguageId>,
        theme: Option<ThemeId>,
    },
    All,
}

fn system_languages(locale: Option<&str>) -> Vec<LanguageId> {
    let Some(locale) = locale else {
        return Vec::new();
    };
    let code = locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    let underscore = code.replace('-', "_");
    let base = code.split('-').next().unwrap_or("");
    [code.as_str(), underscore.as_str(), base]
        .into_iter()
        .filter_map(|candidate| LanguageId::parse(candidate).ok())
        .collect()
}

#[derive(Clone, Debug)]
pub struct PresentationResources {
    pub languages: Vec<Language>,
    pub themes: Vec<ThemeResource>,
    system_languages: Vec<LanguageId>,
    pub system_base: Appearance,
}

impl PresentationResources {
    pub(super) fn builtin() -> Self {
        Self::with_system(radiance_platform::locale::system_locale(), Appearance::Dark)
    }

    fn with_system(system_locale: Option<String>, system_base: Appearance) -> Self {
        Self {
            languages: vec![Language::English, Language::Spanish],
            themes: vec![
                ThemeResource::builtin(Appearance::Dark),
                ThemeResource::builtin(Appearance::Light),
            ],
            system_languages: system_languages(system_locale.as_deref()),
            system_base,
        }
    }

    fn load(
        root: Option<&Path>,
        system_locale: Option<String>,
        system_base: Appearance,
        discovery: Discovery,
    ) -> Self {
        let mut resources = Self::with_system(system_locale, system_base);
        let Some(root) = root else {
            return resources;
        };
        // The examples and instructions are emitted from the canonical sources.
        // Creation is idempotent; existing user content is never overwritten.
        if crate::presentation_examples::export_to(root).is_err() {
            eprintln!("Radiance: could not create all presentation examples");
        }
        // Do not read through a resource root that the exporter refuses to use.
        if !fs::symlink_metadata(root).is_ok_and(|metadata| metadata.is_dir()) {
            return resources;
        }
        // Keep the same sorted, bounded directory subset in both passes. Only
        // Settings needs the contents of files unrelated to the active choices.
        let mut invalid = 0usize;
        for path in resource_paths(&root.join("locales"), &mut invalid) {
            let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| LanguageId::parse(stem).ok())
            else {
                invalid += 1;
                continue;
            };
            if id.is_builtin() {
                invalid += 1;
                continue;
            }
            // System mode is immediately selectable in Settings, even while the
            // complete refresh is pending. Keep its (possibly regional) fallback
            // alongside the explicit language instead of briefly showing English.
            if let Discovery::Startup { language, .. } = &discovery
                && language.as_ref() != Some(&id)
                && !resources.system_languages.contains(&id)
            {
                continue;
            }
            match read_text(&path, MAX_LOCALE_BYTES)
                .ok()
                .and_then(|text| LocaleResource::parse_custom(id, &text).ok())
            {
                Some(locale) => resources.languages.push(Language::custom(locale)),
                None => invalid += 1,
            }
        }
        for path in resource_paths(&root.join("themes"), &mut invalid) {
            let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| ThemeId::parse(stem).ok())
            else {
                invalid += 1;
                continue;
            };
            if id.is_builtin() {
                invalid += 1;
                continue;
            }
            if let Discovery::Startup { theme, .. } = &discovery
                && theme.as_ref() != Some(&id)
            {
                continue;
            }
            match read_text(&path, MAX_THEME_BYTES)
                .ok()
                .and_then(|text| ThemeResource::parse_custom_with_base(id, &text, system_base).ok())
            {
                Some(theme) => resources.themes.push(theme),
                None => invalid += 1,
            }
        }
        if invalid != 0 {
            eprintln!("Radiance: ignored {invalid} invalid custom presentation resources");
        }
        resources
    }

    fn language_candidates<'a>(&'a self, selected: Option<&'a LanguageId>) -> &'a [LanguageId] {
        selected.map_or(self.system_languages.as_slice(), std::slice::from_ref)
    }

    pub(super) fn language(&self, selected: Option<&LanguageId>) -> Language {
        self.language_candidates(selected)
            .iter()
            .find_map(|id| self.languages.iter().find(|language| &language.id() == id))
            .cloned()
            .unwrap_or(Language::English)
    }

    pub(super) fn theme(&self, selected: Option<&ThemeId>) -> ThemeResource {
        selected
            .and_then(|id| self.themes.iter().find(|theme| &theme.id == id))
            .cloned()
            .unwrap_or_else(|| ThemeResource::builtin(self.system_base))
    }
}

fn resource_paths(dir: &Path, invalid: &mut usize) -> Vec<PathBuf> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        _ => {
            *invalid += 1;
            return Vec::new();
        }
    }
    let Ok(entries) = fs::read_dir(dir) else {
        *invalid += 1;
        return Vec::new();
    };
    let mut files = BTreeSet::new();
    for item in entries {
        let Ok(entry) = item else {
            *invalid += 1;
            continue;
        };
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                *invalid += 1;
                continue;
            }
            files.insert(path);
            if files.len() > MAX_RESOURCE_FILES {
                // Keep a deterministic bounded subset instead of dropping every resource.
                files.pop_last();
                *invalid += 1;
            }
        }
    }
    files.into_iter().collect()
}
fn read_text(path: &Path, limit: usize) -> io::Result<String> {
    let file = native_fs::open_regular_readonly(path)?;
    let mut source = String::new();
    file.take((limit + 1) as u64).read_to_string(&mut source)?;
    if source.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "presentation resource too large",
        ));
    }
    Ok(source)
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum RefreshState {
    #[default]
    Idle,
    Loading,
    ReloadAfter,
}

impl App {
    pub(super) fn load_initial_presentation(&mut self) -> Task<Message> {
        self.load_presentation(Discovery::Startup {
            language: self.preferences.language.clone(),
            theme: self.preferences.theme.clone(),
        })
    }

    pub(super) fn refresh_presentation(&mut self) -> Task<Message> {
        self.load_presentation(Discovery::All)
    }

    fn load_presentation(&mut self, discovery: Discovery) -> Task<Message> {
        if self.engine != Engine::Real || self.shutdown_requested {
            return Task::none();
        }
        if self.presentation_refresh != RefreshState::Idle {
            self.presentation_refresh = RefreshState::ReloadAfter;
            return Task::none();
        }
        self.presentation_refresh = RefreshState::Loading;
        self.presentation_generation = self.presentation_generation.wrapping_add(1);
        let generation = self.presentation_generation;
        Task::future(async move {
            let base = match system_color_scheme().await {
                SystemColorScheme::Dark => Appearance::Dark,
                SystemColorScheme::Light => Appearance::Light,
            };
            let root = dirs::config_dir().map(|p| p.join("radiance"));
            let system_locale = radiance_platform::locale::system_locale();
            let fallback = system_locale.clone();
            let (send, recv) = oneshot::channel();
            let _ = std::thread::Builder::new()
                .name("radiance-presentation".into())
                .spawn(move || {
                    let _ = send.send(PresentationResources::load(
                        root.as_deref(),
                        system_locale,
                        base,
                        discovery,
                    ));
                });
            let resources = recv
                .await
                .unwrap_or_else(|_| PresentationResources::with_system(fallback, base));
            Message::PresentationLoaded(generation, resources)
        })
    }

    pub(super) fn apply_presentation(
        &mut self,
        generation: u64,
        resources: PresentationResources,
    ) -> Task<Message> {
        if generation != self.presentation_generation {
            return Task::none();
        }
        let state = std::mem::take(&mut self.presentation_refresh);
        if state == RefreshState::Idle || self.shutdown_requested {
            return Task::none();
        }
        let language = resources.language(self.preferences.language.as_ref());
        let changed = self.language != language;
        self.language = language;
        self.appearance.set_resource(
            resources.theme(self.preferences.theme.as_ref()),
            Instant::now(),
        );
        if let Some(editor) = &mut self.settings {
            editor
                .set_presentation_resources(resources.languages.clone(), resources.themes.clone());
        }
        self.presentation = resources;
        if changed {
            self.refresh_tray_icon();
        }
        if state == RefreshState::ReloadAfter {
            self.refresh_presentation()
        } else {
            Task::none()
        }
    }
}

#[cfg(test)]
mod tests;
