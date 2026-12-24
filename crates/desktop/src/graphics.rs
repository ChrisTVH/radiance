//! Graphics backend selection and process startup.
use std::{ffi::OsStr, io, path::Path, process::Command};

pub const WORKER_ARG: &str = "--renderer-worker";

/// Additional, per-application scale applied on top of the compositor's DPI.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TextSize {
    #[default]
    Default,
    P110,
    P125,
    P150,
    P175,
    P200,
}

impl TextSize {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::P110,
        Self::P125,
        Self::P150,
        Self::P175,
        Self::P200,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.id() == value)
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Default => "100",
            Self::P110 => "110",
            Self::P125 => "125",
            Self::P150 => "150",
            Self::P175 => "175",
            Self::P200 => "200",
        }
    }

    pub const fn factor(self) -> f32 {
        match self {
            Self::Default => 1.0,
            Self::P110 => 1.10,
            Self::P125 => 1.25,
            Self::P150 => 1.50,
            Self::P175 => 1.75,
            Self::P200 => 2.0,
        }
    }

    pub fn label(
        self,
        catalog: &radiance_desktop::i18n::Catalog,
    ) -> radiance_desktop::i18n::LocalizedText {
        match self {
            Self::Default => catalog.text_size_default.clone(),
            Self::P110 => "110%".into(),
            Self::P125 => "125%".into(),
            Self::P150 => "150%".into(),
            Self::P175 => "175%".into(),
            Self::P200 => "200%".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Backend {
    #[default]
    Vulkan,
    OpenGl,
    Software,
}

impl Backend {
    pub const ALL: [Self; 3] = [Self::Vulkan, Self::OpenGl, Self::Software];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.id() == value)
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::OpenGl => "opengl",
            Self::Software => "software",
        }
    }

    pub const fn fallback(self) -> Option<Self> {
        match self {
            Self::Vulkan => Some(Self::OpenGl),
            Self::OpenGl => Some(Self::Software),
            Self::Software => None,
        }
    }

    pub fn label(
        self,
        catalog: &radiance_desktop::i18n::Catalog,
    ) -> radiance_desktop::i18n::LocalizedText {
        match self {
            Self::Vulkan => "Vulkan".into(),
            Self::OpenGl => "OpenGL".into(),
            Self::Software => catalog.graphics_software.clone(),
        }
    }

    fn command(self, program: &Path, mode: Option<&OsStr>) -> Command {
        let mut command = Command::new(program);
        command.arg(WORKER_ARG).arg(self.id()).args(mode);
        // Each attempt initializes a fresh Iced event loop. The environment
        // belongs to the new process; no mutation of the current one is needed.
        match self {
            Self::Vulkan => {
                command
                    .env("ICED_BACKEND", "wgpu")
                    .env("WGPU_BACKEND", "vulkan");
            }
            Self::OpenGl => {
                command
                    .env("ICED_BACKEND", "wgpu")
                    .env("WGPU_BACKEND", "gl");
            }
            Self::Software => {
                command
                    .env("ICED_BACKEND", "tiny-skia")
                    .env_remove("WGPU_BACKEND");
            }
        }
        command
    }

    pub fn launch(self, mode: Option<&OsStr>) -> io::Error {
        radiance_platform::process::exec_current(|program| self.command(program, mode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backends_are_strict_and_fallback_never_cycles() {
        assert_eq!(Backend::default(), Backend::Vulkan);
        assert_eq!(Backend::Vulkan.fallback(), Some(Backend::OpenGl));
        assert_eq!(Backend::OpenGl.fallback(), Some(Backend::Software));
        assert_eq!(Backend::Software.fallback(), None);
        for backend in Backend::ALL {
            assert_eq!(Backend::parse(backend.id()), Some(backend));
        }
        assert_eq!(Backend::parse("unknown"), None);
    }

    #[test]
    fn each_launch_forces_only_the_requested_backend_and_keeps_demo_mode() {
        for (backend, iced, wgpu) in [
            (Backend::Vulkan, "wgpu", Some("vulkan")),
            (Backend::OpenGl, "wgpu", Some("gl")),
            (Backend::Software, "tiny-skia", None),
        ] {
            let mode = OsStr::new("--demo=error");
            let command = backend.command(Path::new("/opt/radiance"), Some(mode));
            let environment = command
                .get_envs()
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(
                environment[OsStr::new("ICED_BACKEND")],
                Some(OsStr::new(iced))
            );
            assert_eq!(
                environment[OsStr::new("WGPU_BACKEND")],
                wgpu.map(OsStr::new)
            );
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [OsStr::new(WORKER_ARG), OsStr::new(backend.id()), mode]
            );
        }
    }
}
